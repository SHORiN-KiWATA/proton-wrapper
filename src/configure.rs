//! The window that asks how to run a program, or whether to run it as before.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use qingqi::apps::Busy;
use qingqi::edit::TextEdit;
use qingqi::el::{Cut, col, el, row, text};
use qingqi::keys::Key;
use qingqi::paint::Painter;
use qingqi::screens::Screen as Monitor;
use qingqi::window::{Waker, Window};

use crate::conf::{self, Conf};
use crate::form::{Form, cards};
use crate::paths;
use crate::procs::Group;
use crate::progress::{self, Progress, Said};
use crate::runners::{self, Runner};
use crate::text::{t, zh};
use crate::ui::{Act, El, Field, Kind, Screen, Ui, a, cancel};
use crate::words;

enum Msg { /** The launcher, or that it can't be. */ Ran(Result<(), String>), Runners(Vec<Runner>), /** Whether the launcher takes the file, or else has said why not; what was asked for, and the runner that has to be installed for it. */ Checked(bool, Conf, Option<(String, &'static str)>), /** The settings are saved, or why not. */ Saved(Conf, Result<(), String>), /** For which dialog that is, and what the launcher says of it. */ Said(u64, Said), /** The same, and all runners if it's there now. */ Installed(u64, Option<Vec<Runner>>) }
enum Dialog { /** Whether to install this runner: its name and what the launcher calls it. */ Install(String, &'static str), Loading { name: String, id: &'static str, group: Group, p: Progress }, Say(String, String) }

pub struct Configure {
    wrapper: PathBuf, /** Settings that can be used as they are. */ saved: Option<Conf>, /** Whether those are what's asked about. */ asking: bool, form: Form, file: PathBuf,
    dialog: Option<Dialog>, dialogs: u64, saving: bool, tell: mpsc::Sender<Msg>, got: mpsc::Receiver<Msg>, waker: Waker, most: (f32, f32),
}
/// How wide the window is.
pub const WIDE: f32 = 760.0;
const PAD: f32 = 18.0;

/// What the launcher is told about it.
fn arguments(c: &Conf) -> Vec<String> {
    let mut v: Vec<String> = ["-p", c.get("prefix"), "--runner", c.get("runner")].map(Into::into).into();
    let mut put = |s: &[&str]| v.extend(s.iter().map(|s| s.to_string()));
    if c.on("gamescope") {
        // Said either way, as the launcher takes full screen for granted.
        put(&["--gamescope", if c.on("gamescope_fullscreen") { "--fullscreen" } else { "--windowed" }]);
        for (k, name) in [("gamescope_res", "--res"), ("gamescope_fps", "--fps")] { if !c.get(k).is_empty() { put(&[name, c.get(k)]); } }
        if c.on("gamescope_fsr") { put(&["--fsr"]); }
        if !c.get("gamescope_args").is_empty() { put(&["--args", c.get("gamescope_args")]); }
    }
    if c.on("mangohud") { put(&["--mangohud"]); }
    if c.on("wayland") && !c.on("gamescope") { put(&["--wayland"]); }
    v.push(c.get("exe").into());
    v
}
/// The settings beside the prefix and the runner, in a few words.
fn others(c: &Conf) -> String {
    let mut v: Vec<String> = vec![];
    if c.on("gamescope") {
        let mut g = vec!["Gamescope".to_owned()];
        if !c.get("gamescope_res").is_empty() { g.push(c.get("gamescope_res").into()); }
        if !c.get("gamescope_fps").is_empty() { g.push(format!("{} FPS", c.get("gamescope_fps"))); }
        if !c.on("gamescope_fullscreen") { g.push(t("窗口", "windowed").into()); }
        if c.on("gamescope_fsr") { g.push("FSR".into()); }
        if !c.get("gamescope_args").is_empty() { g.push(c.get("gamescope_args").into()); }
        v.push(g.join(" "));
    }
    if c.on("mangohud") { v.push("MangoHud".into()); }
    if c.on("wayland") && !c.on("gamescope") { v.push("Wayland".into()); }
    v.extend(["program_args", "env_vars"].iter().map(|k| c.get(k)).filter(|s| !s.is_empty()).map(Into::into));
    if v.is_empty() { t("无", "None").into() } else { v.join(if zh() { "、" } else { ", " }) }
}
/// What a runner is called, by where it is.
fn runner_name(p: &Path) -> String { if paths::name(p) == "proton" { p.parent().map(paths::name).unwrap_or_default() } else { paths::name(p) } }

impl Configure {
    pub fn new(exe: &Path, waker: Waker, monitors: Vec<Monitor>) -> Self {
        let (tell, got) = mpsc::channel();
        let (file, mut c) = conf::of(exe).unwrap_or_else(|| (conf::file_for(&paths::real(exe)), Conf::default()));
        let exe = paths::real(exe);
        // The launcher doesn't start anything with one that isn't there.
        if qingqi::find_program("mangohud").is_none() { c.set("mangohud", "0"); }
        let usable = Path::new(c.get("prefix")).is_dir() && qingqi::is_executable(Path::new(c.get("runner")));
        c.set("exe", exe.to_string_lossy());
        let saved = usable.then(|| c.clone());
        if c.get("prefix").is_empty() { c.set("prefix", paths::default_prefix().to_string_lossy()); }
        let mut form = Form::new(c);
        let most = monitors.iter().map(|m| m.points).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1))).unwrap_or((i32::MAX, i32::MAX));
        form.monitors = monitors;
        let s = Configure { wrapper: paths::wrapper(), asking: saved.is_some(), saved, form, file, dialog: None, dialogs: 0, saving: false, tell, got, waker, most: (most.0 as f32 - 20.0, most.1 as f32 - 70.0) };
        let (wrapper, w) = (s.wrapper.clone(), s.waker.clone());
        let t1 = s.tell.clone();
        std::thread::spawn(move || { t1.send(Msg::Runners(runners::load(&wrapper, true))).ok(); w.wake(); });
        s
    }
    pub fn size(&self) -> (i32, i32) {
        let high = if self.asking { 2.0 * PAD + 30.0 + 12.0 + (26.0 * 3.0 + 26.0) + 12.0 + 24.0 + 12.0 + 36.0 } else { 2.0 * PAD + self.form.height() + 14.0 + 36.0 };
        (WIDE.min(self.most.0).max(300.0).round() as i32, high.min(self.most.1).max(200.0).round() as i32)
    }
    fn fit(&self, w: &mut Window) { let (x, y) = self.size(); w.resize(x, y); }
    fn show(&mut self, d: Dialog) { self.dialogs += 1; self.dialog = Some(d); }

    fn run(&mut self, c: &Conf, w: &mut Window) {
        let mut p = paths::starter(&self.wrapper);
        p.args(arguments(c)).envs(words::variables(c.get("env_vars")));
        let (focus, busy, tell, waker) = (w.focus(), Busy::new(), self.tell.clone(), self.waker.clone());
        self.saving = true;
        std::thread::spawn(move || { let r = focus.spawn(&mut p, "").map(drop); drop(busy); tell.send(Msg::Ran(r)).ok(); waker.wake(); });
    }
    fn start(&mut self) {
        if self.saving { return; }
        let Some(c) = (if self.asking { self.saved.clone() } else { self.form.finish(true) }) else { return };
        let missing = self.form.runner().filter(|_| !self.asking).and_then(|r| Some((r.name.clone(), r.install?)));
        let (mut check, tell, w) = (Command::new(&self.wrapper), self.tell.clone(), self.waker.clone());
        check.args(["--check", "--", c.get("exe")]).stdin(Stdio::null()).stdout(Stdio::null());
        self.saving = true;
        std::thread::spawn(move || { let ok = check.status().map_or(true, |s| s.success()); tell.send(Msg::Checked(ok, c, missing)).ok(); w.wake(); });
    }
    /// The same, with a file the launcher takes.
    fn go_on(&mut self, c: Conf, missing: Option<(String, &'static str)>, w: &mut Window) {
        if self.asking { return self.run(&c, w); }
        if let Some((name, id)) = missing { return self.show(Dialog::Install(name, id)); }
        let new = conf::file_for(Path::new(c.get("exe")));
        let (old, tell, w) = (self.file.clone(), self.tell.clone(), self.waker.clone());
        self.saving = true;
        std::thread::spawn(move || { let r = c.move_to(&new, Some(&old)).map_err(|e| e.to_string()); tell.send(Msg::Saved(c, r)).ok(); w.wake(); });
    }

    fn install(&mut self, name: String, id: &'static str) {
        let (group, from) = match progress::start(Command::new(&self.wrapper).args(["--install", id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())) { Ok(c) => c, Err(e) => return self.show(Dialog::Say(failed().into(), e.to_string())) };
        self.show(Dialog::Loading { name, id, group: group.clone(), p: Progress::default() });
        let (tell, w, wrapper, n) = (self.tell.clone(), self.waker.clone(), self.wrapper.clone(), self.dialogs);
        std::thread::spawn(move || {
            progress::listen(from, |s| { let ok = tell.send(Msg::Said(n, s)).is_ok(); w.wake(); ok });
            tell.send(Msg::Installed(n, group.wait().then(|| runners::load(&wrapper, true)))).ok();
            w.wake();
        });
    }
    /// Ends a download that isn't wanted any more.
    fn stop(&mut self) {
        if let Some(Dialog::Loading { group, .. }) = &self.dialog { group.stop(); self.dialog = None; }
    }
    fn take(&mut self, m: Msg, w: &mut Window) {
        match m {
            Msg::Runners(v) => self.form.set_runners(v),
            Msg::Checked(ok, c, missing) => { self.saving = false; if ok { self.go_on(c, missing, w); } }
            Msg::Ran(Ok(())) => w.close(),
            Msg::Ran(Err(e)) => { self.saving = false; self.show(Dialog::Say(t("无法运行", "Can't run it").into(), format!("{}\n{e}", self.wrapper.display()))) }
            Msg::Saved(c, r) => { self.saving = false; match r { Ok(()) => { self.file = conf::file_for(Path::new(c.get("exe"))); self.run(&c, w); } Err(e) => self.show(Dialog::Say(t("无法保存配置", "Can't save the settings").into(), e)) } }
            // What was taken back has nothing more to say.
            Msg::Said(n, s) => if n == self.dialogs && let Some(Dialog::Loading { p, .. }) = &mut self.dialog { p.take(s); },
            Msg::Installed(n, r) => if n == self.dialogs && let Some(Dialog::Loading { id, p, .. }) = &self.dialog {
                let (id, why) = (*id, p.bad.map(|b| b.1.words()).into_iter().map(str::to_owned).chain(p.log.iter().map(|l| paths::short(l))).collect::<Vec<_>>().join("\n"));
                self.dialog = None;
                match r {
                    Some(v) => { let p = runners::installed(&v, id).map(|r| r.path.clone()); self.form.set_runners(v); if let Some(p) = p { self.form.choose_runner(&p); self.start(); } else { self.show(Dialog::Say(failed().into(), String::new())); } }
                    None => self.show(Dialog::Say(failed().into(), why)),
                }
            },
        }
    }
}
fn failed() -> &'static str { t("下载或安装运行器失败", "Failed to download or install the runner") }

impl Screen for Configure {
    fn view(&mut self, ui: &Ui, _: &mut Painter, _: f32, _: f32) -> El {
        let l = &ui.l;
        let page = col().w_full().h_full().padding(PAD).fill(l.back);
        let foot = |left: Option<El>, v: Vec<El>| row().w_full().h(36.0).gap(9.0).center_y().children(left).child(el().grow(1.0)).children(v);
        let (no, go) = (ui.choice("cancel", cancel(), Kind::Plain, Act::Cancel), ui.choice("start", t("开始运行", "Start"), Kind::Main, Act::Start));
        let Some(c) = self.saved.as_ref().filter(|_| self.asking) else {
            return page.gap(14.0).child(ui.scrolled("form", cards(self.form.view(ui))).grow(1.0)).child(foot(self.form.note(ui), vec![no, go]));
        };
        let line = |k: &str, v: String| row().h(26.0).w_full().center_y().child(text(k, l.size, l.dim).w(t(94.0, 130.0))).child(l.t(v).grow(1.0).cut(Cut::Middle));
        let card = l.card().radius(14.0).px(15.0).py(13.0).child(line(t("前置环境", "Prefix"), c.get("prefix").into())).child(line(t("运行器", "Runner"), runner_name(Path::new(c.get("runner"))))).child(line(t("其他设置", "Other Settings"), others(c)));
        page.gap(12.0).child(row().h(30.0).center_y().child(text(t("已保存的运行环境", "Cached environment"), l.size * 1.4, l.text).bold())).child(card)
            .child(row().h(24.0).center_y().child(l.t(t("是否直接使用此环境运行？", "Run with this environment?")))).child(foot(None, vec![no, ui.choice("change", t("修改配置", "Edit Config"), Kind::Plain, Act::Change), go]))
    }

    fn dialog(&self) -> Option<u64> { self.dialog.as_ref().map(|_| self.dialogs) }
    fn dialog_view(&mut self, ui: &Ui, _: &mut Painter, w: f32, h: f32) -> El {
        let (l, wide) = (&ui.l, (w - 40.0).min(440.0));
        let no = || ui.choice("cancel", cancel(), Kind::Plain, Act::Cancel);
        match self.dialog.as_ref().unwrap() {
            Dialog::Install(n, _) => ui.sheet(wide, t("安装运行器", "Install Runner"), vec![l.t(if zh() { format!("{n} 尚未安装，是否下载并安装？") } else { format!("{n} is not installed. Download and install it?") }).w_full().cut(Cut::Wrap(3))], vec![], vec![no(), ui.choice("ok", t("下载并安装", "Install"), Kind::Main, Act::Ok)]),
            Dialog::Loading { name, p, .. } => {
                let bar = el().w_full().h(6.0).radius(3.0).fill(a(l.text, 0.1)).children((p.whole() > 0.0).then(|| el().pin(Some(0.0), Some(0.0), None, None).size(((wide - 40.0) * p.whole()).max(6.0), 6.0).radius(3.0).fill(l.accent)));
                let (what, value) = p.now().map_or_else(Default::default, |r| (r.label, r.value));
                let line = row().w_full().gap(12.0).child(text(what, l.size, l.dim).grow(1.0).cut(Cut::End)).child(text(value, l.size, l.dim));
                ui.sheet(wide, &if zh() { format!("正在下载并安装 {name}…") } else { format!("Downloading and installing {name}…") }, vec![bar, line], vec![], vec![no()])
            }
            Dialog::Say(title, body) => ui.sheet(wide, title, vec![ui.scrolled("words", col().gap(6.0).children(body.lines().map(|s| text(s, l.size, l.dim).w_full().cut(Cut::Wrap(20))))).max_h(h - 160.0)], vec![], vec![ui.choice("cancel", t("关闭", "Close"), Kind::Main, Act::Cancel)]),
        }
    }

    fn fields(&mut self) -> Vec<(Field, &mut TextEdit)> { if self.dialog.is_some() || self.asking { vec![] } else { self.form.fields() } }
    fn typed(&mut self, _: Field, _: &mut Ui) { self.form.wrong = None; }

    fn act(&mut self, a: Act, ui: &mut Ui, w: &mut Window) {
        match a {
            Act::Cancel => match self.dialog { Some(Dialog::Loading { .. }) => self.stop(), Some(_) => self.dialog = None, None => w.close() },
            Act::Ok => if let Some(Dialog::Install(n, id)) = self.dialog.take() { self.install(n, id); },
            Act::Start => self.start(),
            Act::Change => { self.asking = false; ui.focus.clear(); ui.ring = false; self.fit(w); }
            Act::Form(p) => { self.form.act(p, ui, w); self.fit(w); }
            _ => {}
        }
    }
    fn key(&mut self, k: &Key, ui: &mut Ui, w: &mut Window) -> bool {
        match k {
            Key::Command('q') | Key::Command('w') => self.close(ui, w),
            Key::Escape => self.act(Act::Cancel, ui, w),
            Key::Enter if !w.key_repeats() => match self.dialog { None => self.start(), Some(Dialog::Install(..)) => self.act(Act::Ok, ui, w), Some(Dialog::Say(..)) => self.dialog = None, _ => {} },
            _ => return false,
        }
        true
    }
    fn poll(&mut self, ui: &mut Ui, w: &mut Window) -> bool {
        let mut any = self.form.poll(ui);
        while let Ok(m) = self.got.try_recv() { self.take(m, w); any = true; }
        // Some of what it says changes with time alone.
        if matches!(self.dialog, Some(Dialog::Loading { .. })) { w.wake_after(Duration::from_secs(1)); any = true; }
        any
    }
    fn close(&mut self, _: &mut Ui, w: &mut Window) { self.stop(); w.close(); }
    fn wait(&mut self, long: Duration) -> bool {
        if self.asking || self.form.runners.is_some() { return false; }
        // The launcher takes a moment to look for its runners.
        match self.got.recv_timeout(long * 3) { Ok(Msg::Runners(v)) => { self.form.set_runners(v); true } Ok(m) => { self.tell.send(m).ok(); false } Err(_) => false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn conf(s: &str) -> Conf { Conf::parse(format!("exe=/a b.exe\nprefix=/p\nrunner=/r/proton\n{}", s.replace(' ', "\n")).as_bytes()) }
    #[test]
    fn what_the_launcher_is_told() {
        let a = |s: &str| arguments(&conf(s)).join("|");
        assert_eq!(a(""), "-p|/p|--runner|/r/proton|/a b.exe");
        assert_eq!(a("gamescope=1 gamescope_res=1x2 gamescope_fps=60 gamescope_fsr=1 gamescope_args=--x mangohud=1 wayland=1"), "-p|/p|--runner|/r/proton|--gamescope|--fullscreen|--res|1x2|--fps|60|--fsr|--args|--x|--mangohud|/a b.exe");
        assert_eq!(a("gamescope=1 gamescope_fullscreen=0"), "-p|/p|--runner|/r/proton|--gamescope|--windowed|/a b.exe");
        assert_eq!(a("wayland=1 gamescope_res=1x2"), "-p|/p|--runner|/r/proton|--wayland|/a b.exe");
    }
    #[test]
    fn what_was_saved_in_words() {
        let of = |s: &str| others(&conf(s)).replace('、', ", ");
        assert_eq!(of("gamescope=1 gamescope_res=1920x1080 mangohud=1 program_args=-x"), "Gamescope 1920x1080, MangoHud, -x");
        assert_eq!([runner_name(Path::new("/s/WE-Proton Latest/proton")), runner_name(Path::new("/usr/bin/wine"))], ["WE-Proton Latest", "wine"]);
    }
}
