//! How a program runs, as both windows let it be set.

use std::path::{Path, PathBuf};

use bowu_core::find_program;
use bowu_ui::edit::TextEdit;
use bowu_ui::el::{Cut, col, row};
use bowu_ui::screens::Screen as Monitor;
use bowu_ui::window::Window;

use crate::conf::Conf;
use crate::paths;
use crate::portal::{self, Answer, Asked, What};
use crate::runners::{Runner, pick};
use crate::text::t;
use crate::ui::{Act, El, Field, Item, Kind, Part, Ui, item};
use crate::words;

pub struct Form {
    /** What was saved before, of which what's not in the form stays. */ base: Conf,
    exe: TextEdit, prefix: TextEdit, args: TextEdit, env: TextEdit, size: TextEdit, rate: TextEdit, more: TextEdit,
    hud: bool, wayland: bool, gamescope: bool, full: bool, fsr: bool,
    /** None until they're known. */ pub runners: Option<Vec<Runner>>, runner: Option<usize>, has_hud: bool, pub monitors: Vec<Monitor>,
    asked: Option<(Part, Asked)>, /** The program is known by where links lead. */ pub real: bool, pub wrong: Option<&'static str>,
}

const SIZES: [(i32, i32); 5] = [(1280, 720), (1600, 900), (1920, 1080), (2560, 1440), (3840, 2160)];
const RATES: [i32; 9] = [30, 40, 45, 60, 90, 120, 144, 165, 240];
/// The screens' own sizes first, then the usual ones that fit.
fn sizes(v: &[Monitor]) -> Vec<String> {
    let most = v.iter().map(|s| s.size).reduce(|a, b| (a.0.max(b.0), a.1.max(b.1))).unwrap_or((3840, 2160));
    let mut out = vec![];
    for (w, h) in v.iter().map(|s| s.size).chain(SIZES.into_iter().filter(|s| s.0 <= most.0 && s.1 <= most.1)) { let s = format!("{w}x{h}"); if !out.contains(&s) { out.push(s); } }
    out
}
fn rates(v: &[Monitor]) -> Vec<String> {
    let own: Vec<i32> = v.iter().map(|s| s.rate).filter(|r| *r > 0).collect();
    let most = own.iter().copied().max().unwrap_or(144);
    let mut out = vec![];
    for r in own.into_iter().chain(RATES.into_iter().filter(|r| *r <= most)) { let r = r.to_string(); if !out.contains(&r) { out.push(r); } }
    out
}
/// Any way of writing two numbers with a cross between them.
fn size_of(s: &str) -> Option<String> {
    let v: Vec<&str> = s.split(['x', 'X', '*', '×']).map(str::trim).collect();
    let good = |n: &str| (1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()) && n.bytes().any(|b| b != b'0');
    (v.len() == 2 && v.iter().all(|n| good(n))).then(|| format!("{}x{}", v[0], v[1]))
}

impl Form {
    pub fn new(base: Conf) -> Self {
        let e = |k: &str| TextEdit::new(base.get(k));
        Form { exe: e("exe"), prefix: e("prefix"), args: e("program_args"), env: e("env_vars"), size: e("gamescope_res"), rate: e("gamescope_fps"), more: e("gamescope_args"), hud: base.on("mangohud"), wayland: base.on("wayland"), gamescope: base.on("gamescope"), full: base.on("gamescope_fullscreen"), fsr: base.on("gamescope_fsr"), runners: None, runner: None, has_hud: find_program("mangohud").is_some(), monitors: vec![], asked: None, real: false, wrong: None, base }
    }
    /// The ones there are, of which the saved one is chosen, or that of the prefix.
    pub fn set_runners(&mut self, mut v: Vec<Runner>) {
        let old = self.runner().map(|r| (r.path.clone(), r.install));
        self.runner = match old.and_then(|o| v.iter().position(|r| (&r.path, r.install) == (&o.0, o.1))) { Some(i) => Some(i), None => pick(&mut v, Path::new(self.base.get("runner")), &self.prefix_path()) };
        self.runners = Some(v);
    }
    pub fn choose_runner(&mut self, path: &Path) { if let Some(v) = &self.runners { self.runner = v.iter().position(|r| r.path == path).or(self.runner); } }
    pub fn runner(&self) -> Option<&Runner> { self.runners.as_ref()?.get(self.runner?) }
    pub fn exe_path(&self) -> PathBuf { let p = path_of(&self.exe.text); if self.real { paths::real(&p) } else { p } }
    pub fn prefix_path(&self) -> PathBuf { path_of(&self.prefix.text) }

    pub fn fields(&mut self) -> Vec<(Field, &mut TextEdit)> {
        let mut v = vec![(Field::Exe, &mut self.exe), (Field::Prefix, &mut self.prefix), (Field::Args, &mut self.args), (Field::Env, &mut self.env)];
        if self.gamescope { v.extend([(Field::Size, &mut self.size), (Field::Rate, &mut self.rate), (Field::More, &mut self.more)]); }
        v
    }
    fn fail<T>(&mut self, f: Option<Field>, why: &'static str) -> Option<T> {
        self.wrong = Some(why);
        if let Some(f) = f { for (g, e) in self.fields() { e.focused = f == g; } }
        None
    }
    /// The settings as they're in the form. None if something is wrong with them, which it then says.
    pub fn finish(&mut self, need_runner: bool) -> Option<Conf> {
        self.wrong = None;
        let (exe, prefix) = (self.exe_path(), self.prefix_path());
        if self.exe.text.trim().is_empty() { return self.fail(Some(Field::Exe), t("请选择执行文件", "Choose an executable")); }
        if !exe.is_file() { return self.fail(Some(Field::Exe), t("执行文件不存在", "The executable doesn't exist")); }
        if self.prefix.text.trim().is_empty() { return self.fail(Some(Field::Prefix), t("请选择前置环境目录", "Choose a prefix folder")); }
        if prefix.exists() && !prefix.is_dir() { return self.fail(Some(Field::Prefix), t("前置环境不是目录", "The prefix isn't a folder")); }
        // Each setting is a line of its own.
        if [&exe, &prefix].iter().any(|p| p.to_string_lossy().contains(['\n', '\r'])) { return self.fail(None, t("路径不能包含换行", "Paths can't contain line breaks")); }
        if [&exe, &prefix].iter().any(|p| p.to_str().is_none()) { return self.fail(None, t("路径不是有效的文字", "The path isn't valid text")); }
        if self.runners.is_none() { return self.fail(None, t("正在查找运行器…", "Looking for runners…")); }
        let runner = self.runner().map(|r| (r.path.clone(), r.install));
        if need_runner && runner.is_none() { return self.fail(None, t("没有找到 Proton 或 Wine 运行器", "No Proton or Wine runner found")); }
        let quotes = t("引号不成对", "A quote isn't closed");
        if words::split(&self.args.text).is_none() { return self.fail(Some(Field::Args), quotes); }
        let Some(env) = words::split(&self.env.text) else { return self.fail(Some(Field::Env), quotes) };
        if env.iter().any(|v| v.split_once('=').is_none_or(|v| v.0.is_empty())) { return self.fail(Some(Field::Env), t("环境变量格式应为 名称=值", "Environment variables are NAME=VALUE")); }
        let (mut size, mut rate) = (self.size.text.trim().to_owned(), self.rate.text.trim().to_owned());
        if self.gamescope {
            if !size.is_empty() { match size_of(&size) { Some(s) => size = s, None => return self.fail(Some(Field::Size), t("分辨率格式应为 宽x高", "The resolution is WIDTHxHEIGHT")) } }
            if !rate.is_empty() && !(rate.len() <= 4 && rate.bytes().all(|b| b.is_ascii_digit()) && rate.bytes().any(|b| b != b'0')) { return self.fail(Some(Field::Rate), t("帧率必须是数字", "The frame rate is a number")); }
            if words::split(&self.more.text).is_none() { return self.fail(Some(Field::More), quotes); }
        } else {
            // Out of sight, so it's put right rather than asked about.
            size = size_of(&size).unwrap_or_default();
            if !rate.bytes().all(|b| b.is_ascii_digit()) { rate.clear(); }
        }
        let mut c = self.base.clone();
        let flag = |v: bool| if v { "1" } else { "0" };
        for (k, v) in [
            ("exe", exe.to_string_lossy().as_ref()), ("prefix", &prefix.to_string_lossy()), ("runner", &runner.filter(|r| r.1.is_none()).map(|r| r.0).unwrap_or_default().to_string_lossy()), ("program_args", self.args.text.trim()), ("env_vars", self.env.text.trim()),
            ("gamescope", flag(self.gamescope)), ("gamescope_fullscreen", flag(self.full || !self.gamescope)), ("gamescope_res", &size), ("gamescope_fps", &rate), ("gamescope_fsr", flag(self.fsr)), ("gamescope_args", self.more.text.trim()),
            ("mangohud", flag(self.hud && self.has_hud)), ("wayland", flag(self.wayland && !self.gamescope)), ("source", "configured"),
        ] { c.set(k, v); }
        Some(c)
    }

    /// The cards. `offer` is for the one that can also install what isn't there.
    pub fn view(&self, ui: &Ui) -> Vec<El> {
        let l = &ui.l;
        let wide = t(92.0, 158.0);
        let line = |label: &str, e: El| row().w_full().gap(9.0).center_y().child(l.t(label).w(wide).cut(Cut::End)).child(row().grow(1.0).gap(9.0).children([e.grow(1.0)]));
        let browse = |e: El, key: &str, p: Part| row().gap(9.0).child(e.grow(1.0)).child(ui.button(key, t("浏览", "Browse"), Kind::Plain, Act::Form(p)));
        let card = || l.card().radius(14.0).px(15.0).py(13.0).gap(8.0);
        let runner = match (&self.runners, self.runner()) { (None, _) => String::new(), (_, Some(r)) => r.label(), _ => t("没有找到运行器", "No runner found").into() };
        let first = card().child(line(t("执行文件", "Executable"), browse(ui.input(&self.exe, Field::Exe, ""), "browse-exe", Part::Exe)))
            .child(line(t("前置环境", "Prefix"), browse(ui.input(&self.prefix, Field::Prefix, ""), "browse-prefix", Part::Prefix)))
            .child(line(t("运行器", "Runner"), ui.combo("runner", &runner, Act::Form(Part::Runners))))
            .child(line(t("启动参数", "Launch arguments"), ui.input(&self.args, Field::Args, "-krqlv=hd")))
            .child(line(t("环境变量", "Environment variables"), ui.input(&self.env, Field::Env, "DXVK_ASYNC=1")));
        let tick = |key: &str, label: &str, on: bool, but, p: Part| ui.check(key, label, on, but, Act::Form(p));
        let no_hud = (!self.has_hud).then(|| t("未安装 MangoHud", "MangoHud is not installed"));
        let mut second = card().child(row().w_full().gap(24.0).child(tick("hud", "MangoHud", self.hud, no_hud, Part::Hud))
            .child(tick("wayland", t("以 Wayland 运行", "Run on Wayland"), self.wayland && !self.gamescope, self.gamescope.then(|| t("不能与 Gamescope 同时使用", "Not with Gamescope")), Part::Wayland)).child(tick("gamescope", t("使用 Gamescope", "Use Gamescope"), self.gamescope, None, Part::Gamescope)));
        if self.gamescope {
            second = second.child(line(t("游戏分辨率", "Game resolution"), ui.entry(&self.size, Field::Size, t("不指定", "Unset"), "sizes", t("游戏分辨率", "Game resolution"), Act::Form(Part::Sizes))))
                .child(line(t("帧率限制", "Frame-rate limit"), ui.entry(&self.rate, Field::Rate, t("不限制", "Unlimited"), "rates", t("帧率限制", "Frame-rate limit"), Act::Form(Part::Rates))))
                .child(line(t("额外参数", "Extra arguments"), ui.input(&self.more, Field::More, "")))
                .child(row().w_full().gap(24.0).child(tick("full", t("全屏运行", "Fullscreen"), self.full, None, Part::Full)).child(tick("fsr", "FSR", self.fsr, None, Part::Fsr)));
        }
        vec![first, second]
    }
    /// How high the cards are.
    pub fn height(&self) -> f32 { let card = |n: f32, rows: f32| n + (rows - 1.0) * 8.0 + 26.0; card(5.0 * 36.0, 5.0) + 14.0 + if self.gamescope { card(3.0 * 36.0 + 2.0 * 24.0, 5.0) } else { card(24.0, 1.0) } }
    /// What's wrong, for beside the buttons.
    pub fn note(&self, ui: &Ui) -> Option<El> { self.wrong.map(|s| bowu_ui::el::text(s, ui.l.size, ui.l.red).cut(Cut::Wrap(2))) }

    pub fn act(&mut self, p: Part, ui: &mut Ui, w: &mut Window) {
        self.wrong = None;
        match p {
            Part::Exe | Part::Prefix => {
                let (what, title, e) = if p == Part::Exe { (What::Program, t("执行文件", "Executable"), &self.exe) } else { (What::Folder, t("前置环境", "Prefix"), &self.prefix) };
                let from = match e.text.trim() { "" => bowu_core::home(), s => path_of(s) };
                let waker = ui.waker();
                self.asked = Some((p, portal::ask(what, title, &from, w.name(), move || waker.wake())));
            }
            Part::Runners => if let Some(v) = &self.runners { ui.open_by("runner", None, v.iter().enumerate().map(|(i, r)| item(&r.label(), Act::Form(Part::Runner(i))).ticked(self.runner == Some(i))).collect()); },
            Part::Runner(i) => self.runner = Some(i),
            Part::Sizes => { let v = usual(t("不指定", "Unset"), sizes(&self.monitors), self.size.text.trim(), Part::Size); ui.open_by("sizes", None, v); }
            Part::Rates => { let v = usual(t("不限制", "Unlimited"), rates(&self.monitors), self.rate.text.trim(), Part::Rate); ui.open_by("rates", None, v); }
            Part::Size(s) => self.size = TextEdit::new(&s), Part::Rate(s) => self.rate = TextEdit::new(&s),
            Part::Hud => self.hud = !self.hud, Part::Wayland => self.wayland = !self.wayland, Part::Full => self.full = !self.full, Part::Fsr => self.fsr = !self.fsr,
            Part::Gamescope => { self.gamescope = !self.gamescope; if !self.gamescope { self.full = true; } }
        }
    }
    /// Whether the portal has answered.
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        let Some(a) = self.asked.as_ref().and_then(|a| a.1.answer()) else { return false };
        let part = self.asked.take().map(|a| a.0);
        match a {
            Answer::Path(p) => { let e = TextEdit::new(&p.to_string_lossy()); if part == Some(Part::Exe) { self.exe = e; } else { self.prefix = e; self.prefix_runner(); } }
            Answer::None => ui.say(no_portal()),
            Answer::Nothing => {}
        }
        true
    }
    /// Another prefix brings its own runner, unless one was saved.
    fn prefix_runner(&mut self) { if self.base.get("runner").is_empty() && let Some(mut v) = self.runners.take() { self.runner = pick(&mut v, Path::new(""), &self.prefix_path()); self.runners = Some(v); } }
}
pub fn no_portal() -> &'static str { t("无法打开选择窗口，请直接输入路径", "No file chooser is available, type the path instead") }
fn path_of(s: &str) -> PathBuf {
    let s = s.trim();
    if let Some(p) = s.starts_with("file://").then(|| bowu_core::from_uri(s)).flatten() { return p; }
    if s.is_empty() { PathBuf::new() } else { paths::expand(Path::new(s)) }
}
fn usual(none: &str, v: Vec<String>, now: &str, part: fn(String) -> Part) -> Vec<Item> {
    std::iter::once(item(none, Act::Form(part(String::new()))).ticked(now.is_empty())).chain(v.into_iter().map(|s| item(&s, Act::Form(part(s.clone()))).ticked(s == now))).collect()
}
/// The two cards on top of each other.
pub fn cards(v: Vec<El>) -> El { col().w_full().gap(14.0).children(v) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_screens_can_show() {
        // The toolkit has the rate in Hz.
        let m = |w, h, r| Monitor { size: (w, h), rate: r, points: (w, h) };
        assert_eq!(sizes(&[m(2560, 1600, 165), m(1920, 1080, 60)]), ["2560x1600", "1920x1080", "1280x720", "1600x900", "2560x1440"]);
        assert_eq!(rates(&[m(1, 1, 165), m(1, 1, 60)]), ["165", "60", "30", "40", "45", "90", "120", "144"]);
        assert_eq!(rates(&[m(1, 1, 75), m(1, 1, 0)]), ["75", "30", "40", "45", "60"]);
        assert_eq!((sizes(&[]).len(), rates(&[]).last().unwrap().as_str()), (5, "144"));
    }
    #[test]
    fn sizes_however_they_are_written() {
        assert_eq!(["1920x1080", " 1366 X 768 ", "800×600", "1x", "0x5", "axb", "1x2x3", "123456x1"].map(size_of), [Some("1920x1080".into()), Some("1366x768".into()), Some("800x600".into()), None, None, None, None, None]);
    }
    #[test]
    fn what_was_saved_is_kept_and_what_is_wrong_is_said() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("a.exe");
        std::fs::write(&exe, "").unwrap();
        let text = format!("name=海\nexe={}\nprefix=/p\nrunner=/bin/sh\nprogram_args=-x\ngamescope=0\ngamescope_fullscreen=1\ngamescope_res=\ngamescope_fps=\ngamescope_fsr=0\ngamescope_args=\nmangohud=1\nwayland=1\nenv_vars=A%3D1\nsteam_appid=7\nsource=auto\nlater=9\n", exe.display());
        let mut f = Form::new(Conf::parse(text.as_bytes()));
        f.has_hud = true;
        assert_eq!(f.finish(true), None);
        f.set_runners(vec![]);
        assert_eq!(f.finish(true).unwrap().text(), text.replace("source=auto", "source=configured"));
        // The launcher doesn't start anything with one that isn't there.
        f.has_hud = false;
        assert_eq!(f.finish(true).unwrap().get("mangohud"), "0");
        f.gamescope = true;
        f.full = false;
        f.size = TextEdit::new("10*20");
        let c = f.finish(true).unwrap();
        assert_eq!((c.get("wayland"), c.get("gamescope_fullscreen"), c.get("gamescope_res")), ("0", "0", "10x20"));
        f.rate = TextEdit::new("fast");
        assert!(f.finish(true).is_none() && f.wrong.is_some() && f.rate.focused);
        f.gamescope = false;
        assert_eq!(f.finish(true).unwrap().get("gamescope_fps"), "");
        for bad in ["A", "=1", "A=\"1"] { f.env = TextEdit::new(bad); assert!(f.finish(true).is_none()); }
        f.env = TextEdit::new("");
        f.exe = TextEdit::new("/none.exe");
        assert!(f.finish(true).is_none() && f.exe.focused);
    }
}
