//! Starts a program the way the launcher does, and shows what has to be prepared for it first, if that takes a moment.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use qingqi::el::{Color, Cut, El as Of, Grip, col, el, picture, row, text};
use qingqi::keys::Key;
use qingqi::paint::{Kind, Painter, Pixels, Quad};
use qingqi::theme::{Rgba, Theme};
use qingqi::watch::Watcher;
use qingqi::widgets::symbol;
use qingqi::window::{Button, Cursor, Event, Program, Waker, Window, run as open};

use crate::icons::{self, Icons, Want};
use crate::procs::Group;
use crate::progress::{self, Progress, Row, Said, State};
use crate::paths;
use crate::text::{t, zh};
use crate::ui::restyles;

/// What takes no longer than this is over before anybody could read it.
const PATIENCE: Duration = Duration::from_millis(500);
/// How long the launcher may take to put things away when it's stopped.
const GRACE: Duration = Duration::from_secs(12);
/// How long it stays for a program that has been started and shows nothing.
const LINGER: Duration = Duration::from_secs(10);
/// Between two pictures of what moves.
const TICK: Duration = Duration::from_millis(14);
const TURN: f32 = 0.9;
const SWEEP: f32 = 1.8;
const POP: f32 = 0.3;

const SIZE: (f32, f32) = (500.0, 340.0);
const PAD: f32 = 24.0;
/// Where the head's text begins, and the card.
const TEXT: f32 = 100.0;
const UNDER: f32 = 100.0;
/// How high a row of the card is, and how many fit into the window at its usual size.
const ROW: f32 = 31.0;
const ROWS: f32 = 5.0;
const FACE: f32 = 60.0;
const BUTTON: f32 = 36.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act { Log, Leave, Again }
type El = Of<Act>;

struct Look { /** The background at the top. */ a: Color, /** And at the bottom. */ b: Color, ink: Color, dim: Color, card: Color, bad: Color, accent: Color, /** What's written on that. */ on: Color, soft: Color, over: Color }
const WHITE: Color = [255; 4];
const LIGHT: Look = Look { a: [0xfb, 0xfd, 0xff, 255], b: [0xdf, 0xea, 0xf4, 255], ink: [0x1c, 0x24, 0x2c, 255], dim: [0x65, 0x71, 0x7d, 255], card: [255, 255, 255, 0xb0], bad: [0xc4, 0x37, 0x2c, 255], accent: [0x1c, 0x71, 0xd8, 255], on: WHITE, soft: [0x1c, 0x24, 0x2c, 0x1f], over: [0x1c, 0x24, 0x2c, 0x0e] };

fn a(c: Color, k: f32) -> Color { [c[0], c[1], c[2], (f32::from(c[3]) * k).round() as u8] }
fn mix(a: Color, b: Color, t: f32) -> Color { std::array::from_fn(|i| if i == 3 { 255 } else { (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8 }) }
/// How well one colour can be told from the other, from 1 to 21.
fn apart(a: Color, b: Color) -> f32 { let (x, y) = (light(a), light(b)); (x.max(y) + 0.05) / (x.min(y) + 0.05) }
fn light(c: Color) -> f32 { let f = |i: usize| { let v = f32::from(c[i]) / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }; 0.2126 * f(0) + 0.7152 * f(1) + 0.0722 * f(2) }
fn look(t: &Theme) -> Look {
    if t.airy { return LIGHT; }
    let c = |v: Rgba| -> Color { v.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8) };
    let (view, chrome, ink, accent, on) = (c(t.view), c(t.chrome), c(t.text), c(t.accent), c(t.accent_text));
    // Some have a dark bar over light windows, and the texts are for those.
    let far = (0..3).map(|i| view[i].abs_diff(chrome[i])).max().unwrap_or(0);
    let bar = mix(view, chrome, (36.0 / f32::from(far.max(1))).min(1.0));
    let (upper, lower) = if light(view) > light(bar) { (view, bar) } else { (bar, view) };
    let (upper, lower) = (mix(upper, WHITE, 0.03), mix(lower, [0; 4], 0.06));
    // Nobody has checked whether they go together. Then there's as much of the text's colour in it as it takes.
    let seen = |from: Color, least: f32| (0..=10).map(|i| mix(from, ink, i as f32 / 10.0)).find(|&c| apart(c, upper).min(apart(c, lower)) >= least).unwrap_or(ink);
    let accent = seen(accent, 2.5);
    let on = if apart(on, accent) >= 3.0 { on } else { [ink, upper, lower, WHITE, [0, 0, 0, 255]].into_iter().max_by(|a, b| apart(*a, accent).total_cmp(&apart(*b, accent))).unwrap_or(ink) };
    let (card, bad) = if light(ink) > light(upper) { ([0, 0, 0, 0x2e], [0xff, 0x93, 0x8a, 255]) } else { ([255, 255, 255, 0xb0], LIGHT.bad) };
    let dim = [0.6, 0.7, 0.8].into_iter().find(|&k| [upper, lower].iter().all(|&g| apart(mix(g, ink, k), g) >= 4.5)).unwrap_or(0.9);
    Look { a: upper, b: lower, ink, dim: a(ink, dim), card, bad: seen(bad, 4.5), accent, on, soft: a(ink, 0.13), over: a(ink, 0.07) }
}

/// What goes on besides the launcher, for the window and before there is one.
enum Msg { Said(Said), /** The launcher is gone, and which try it was. */ Gone(u32) }

/// The launcher with what it's told, and what it says.
struct Launch { command: Vec<OsString>, group: Group, to: mpsc::Sender<(u32, Msg)>, tries: u32, waker: std::sync::Arc<std::sync::Mutex<Option<Waker>>> }
impl Launch {
    /// `env` is only for the first try.
    fn new(command: Vec<OsString>, env: Vec<(&str, OsString)>, to: mpsc::Sender<(u32, Msg)>) -> std::io::Result<Self> {
        let waker = std::sync::Arc::default();
        let group = Self::start(&command, env, &to, 0, &waker)?;
        Ok(Launch { command, group, to, tries: 0, waker })
    }
    fn start(command: &[OsString], env: Vec<(&str, OsString)>, to: &mpsc::Sender<(u32, Msg)>, n: u32, waker: &std::sync::Arc<std::sync::Mutex<Option<Waker>>>) -> std::io::Result<Group> {
        let (group, from) = progress::start(Command::new(&command[0]).args(&command[1..]).envs(env))?;
        let (waits, to, waker) = (group.clone(), to.clone(), waker.clone());
        let tell = move |m| { let ok = to.send((n, m)).is_ok(); if let Some(w) = &*waker.lock().unwrap() { w.wake(); } ok };
        let ((ended, over), said) = (mpsc::channel::<()>(), tell.clone());
        std::thread::spawn(move || { progress::listen(from, |s| { let ready = s == Said::Ready; said(Msg::Said(s)) && !ready }); drop(ended); });
        std::thread::spawn(move || {
            waits.wait();
            // What it has started may still have the other end of the pipe, so that doesn't say when it's gone.
            over.recv_timeout(Duration::from_millis(200)).ok();
            tell(Msg::Gone(n));
        });
        Ok(group)
    }
    fn again(&mut self) -> std::io::Result<()> { self.tries += 1; self.group = Self::start(&self.command, vec![], &self.to, self.tries, &self.waker)?; Ok(()) }
}

/// Whether there's a desktop of its own to show a window on. Steam and Gamescope show the program and nothing else.
fn desktop(var: impl Fn(&str) -> Option<OsString>) -> bool {
    let has = |n: &str| var(n).is_some_and(|v| !v.is_empty() && v != *"0");
    has("WAYLAND_DISPLAY") && !["GAMESCOPE_WAYLAND_DISPLAY", "SteamAppId", "SteamGameId", "SteamGamepadUI"].iter().any(|n| has(n))
}

/// The program among what the launcher is told. Only what's shown depends on it.
fn program(args: &[OsString]) -> Option<&Path> { args.iter().map(Path::new).find(|p| ["exe", "lnk", "msi", "bat", "cmd", "com"].iter().any(|e| paths::has_ext(p, e))) }

/// Runs the launcher with these arguments, and returns when the program has been started or won't be. The number is how this program ends.
pub fn run(args: Vec<OsString>) -> i32 {
    let wrapper = paths::wrapper();
    if !desktop(|n| std::env::var_os(n)) {
        let e = std::os::unix::process::CommandExt::exec(Command::new(&wrapper).args(&args));
        eprintln!("{}: {e}", wrapper.display());
        return 1;
    }
    // For our window, if there's one, and nobody can use it again. Else for the program, as if we weren't there.
    let env = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].into_iter().filter_map(|k| Some((k, std::env::var_os(k)?))).collect();
    let token = qingqi::apps::own_token();
    let shown = program(&args).map(Path::to_owned);
    let (to, from) = mpsc::channel();
    let launch = match Launch::new([wrapper.clone().into_os_string()].into_iter().chain(args).collect(), env, to) { Ok(l) => l, Err(e) => { eprintln!("{}: {e}", wrapper.display()); return 1; } };
    let (mut p, mut due) = (Progress::default(), None::<Instant>);
    loop {
        // With nothing to prepare there's nothing to do but to wait for that to be said.
        let m = match due { None => from.recv().map_err(|_| RecvTimeoutError::Disconnected), Some(d) => from.recv_timeout(d.saturating_duration_since(Instant::now())) };
        match m {
            Ok((_, Msg::Said(s))) => p.take(s),
            Ok((_, Msg::Gone(_))) => if !p.gone() { return 1; },
            Err(RecvTimeoutError::Timeout) => break,
            Err(_) => return 1,
        }
        if p.ready { return 0; }
        if p.bad.is_some() { break; }
        // Also when a wait is over and nothing is left to do.
        if p.is_empty() { due = None; } else if due.is_none() { due = Some(Instant::now() + PATIENCE); }
    }
    show(launch, p, from, shown, token)
}

/// What others know this window by: the desktop entry with its icon. It has the name from before, as it may be the one that opens programs by default.
const NAME: &str = "shorin-proton-wrapper-run-windows-program";

fn show(launch: Launch, p: Progress, from: mpsc::Receiver<(u32, Msg)>, exe: Option<PathBuf>, token: Option<String>) -> i32 {
    crate::apps::use_language();
    // Only the windows that are opened by themselves have remembered it so far.
    if !qingqi::theme::is_known() { qingqi::theme::refresh_interface(); }
    let theme = qingqi::theme::load();
    let (family, opened, end) = (theme.font.clone(), std::cell::Cell::new(false), Rc::new(std::cell::Cell::new(End::Lost)));
    let group = Rc::new(std::cell::RefCell::new(launch.group.clone()));
    let size = size(theme.font_size, p.rows().len());
    let size = (size.0.round() as i32, size.1.round() as i32);
    let r = open(NAME, t("准备运行环境", "Preparing the runtime environment"), None, size, size, &family, |w| {
        if token.is_some() { w.activate(token.as_deref()); }
        opened.set(true);
        *launch.waker.lock().unwrap() = Some(w.waker());
        // What was said before there was one.
        w.waker().wake();
        Preparing::new(theme, w.waker(), launch, p, from, exe, (end.clone(), group.clone()))
    });
    let group = group.borrow().clone();
    match (end.get(), r) {
        (End::Started, _) => 0,
        // It goes on without a window, and tells the user in its own way as nobody listens any more.
        (_, Err(e)) if !opened.get() => { eprintln!("jieqiao: {}: {e}", t("无法打开窗口", "can't open a window")); 1 }
        // Also when the compositor has gone, as the program couldn't be seen either.
        _ => { group.stop_within(GRACE); 1 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum End { /** The compositor has closed it. */ Lost, Left, Started }

/// Larger with the user's font, and as high as its rows need.
fn grown(font: f32) -> f32 { (font / 14.667).max(1.0) }
fn size(font: f32, rows: usize) -> (f32, f32) { let k = grown(font); (SIZE.0 * k, (SIZE.1 + ROW * (rows.max(1) as f32 - ROWS)) * k) }

struct Preparing {
    theme: Theme, restyled: (Watcher, mpsc::Receiver<()>), launch: Launch, p: Progress, from: mpsc::Receiver<(u32, Msg)>, name: String, want: Want, icons: Icons, end: (Rc<std::cell::Cell<End>>, Rc<std::cell::RefCell<Group>>),
    began: Instant, /** How long the bar is and when it was, so that it glides. */ bar: (f32, Instant), /** When rows were done, by their numbers. */ done: HashMap<usize, Instant>, still: bool, focus: bool, /** Since when the program has been started. */ ready: Option<Instant>,
    tree: Option<El>, hot: String, down: Option<String>, mouse: Option<(f32, f32)>, /** What the keys are on. */ at: Option<Act>, made: u32, slope: Option<Rc<Pixels>>, light: Option<Rc<Pixels>>, tick: Vec<(u32, Rc<Pixels>)>,
}
/// Numbers of pictures made here begin with this. Those of icons are lower.
const OWN: u32 = 1 << 24;

impl Preparing {
    fn new(theme: Theme, waker: Waker, launch: Launch, p: Progress, from: mpsc::Receiver<(u32, Msg)>, exe: Option<PathBuf>, end: (Rc<std::cell::Cell<End>>, Rc<std::cell::RefCell<Group>>)) -> Self {
        let usual = qingqi::icons::Icons::new(&theme.icon_theme).find(&["jieqiao"], 256.0, 256).filter(|p| p.extension().is_some_and(|e| e == "png"));
        let exe = exe.map(|e| paths::real(&e)).unwrap_or_default();
        let name = paths::stem(&exe).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let done = p.rows().iter().filter(|r| r.state == State::Done).map(|r| (r.id, Instant::now() - Duration::from_secs(1))).collect();
        Preparing { still: !qingqi::theme::motion(), focus: false, ready: None, theme, restyled: restyles(waker.clone()), launch, p, from, name, want: icons::want_exe(&paths::default_prefix(), &exe), icons: Icons::new(usual, move || waker.wake()), end, began: Instant::now(), bar: (0.0, Instant::now()), done, tree: None, hot: String::new(), down: None, mouse: None, at: None, made: OWN, slope: None, light: None, tick: vec![] }
    }
    fn restyle(&mut self, t: Theme, w: &mut Window) {
        self.still = !qingqi::theme::motion();
        if t == self.theme { return; }
        if t.font_size != self.theme.font_size { let (x, y) = size(t.font_size, self.p.rows().len()); w.resize(x.round() as i32, y.round() as i32); }
        (self.theme, self.slope) = (t, None);
    }
    fn next(&mut self) -> u32 { self.made = OWN + (self.made - OWN + 1) % OWN; self.made }

    fn take(&mut self, m: Msg, w: &mut Window) {
        let bad = self.p.bad;
        match m {
            Msg::Said(s) => {
                let before = self.p.rows().len();
                self.p.take(s);
                let n = self.p.rows().len();
                // The program's own window is still to come, and takes the keys then. Who looks elsewhere needn't be told.
                if self.p.ready { if self.focus { self.ready = Some(Instant::now()); w.wake_after(LINGER); } else { self.close(End::Started, w); } }
                if n != before { let (x, y) = size(self.theme.font_size, n); w.resize(x.round() as i32, y.round() as i32); }
            }
            // Of what isn't about a step the launcher has told the user itself.
            Msg::Gone(n) => if n == self.launch.tries { if self.p.ready { self.close(End::Started, w); } else if !self.p.gone() { self.close(End::Left, w); } },
        }
        for r in self.p.rows() { if r.state != State::Done { self.done.remove(&r.id); } else { self.done.entry(r.id).or_insert_with(Instant::now); } }
        // The keys were on what there was while it went on.
        if self.p.bad.is_some() && bad.is_none() { self.at = None; }
        if self.at.is_some_and(|a| !self.buttons().iter().any(|b| b.2 == a)) { self.at = None; }
    }
    fn close(&mut self, how: End, w: &mut Window) { self.end.0.set(how); w.close(); }
    /// Doesn't end a program that has been started: for that there's the button.
    fn leave(&mut self, w: &mut Window) { self.close(if self.ready.is_some() { End::Started } else { End::Left }, w); }
    fn act(&mut self, a: Act, w: &mut Window) {
        match a {
            Act::Leave => self.close(End::Left, w),
            Act::Log => if let Some(l) = &self.p.log { show_log(l); },
            Act::Again => {
                self.p.again();
                if self.launch.again().is_err() { self.p.gone(); }
                *self.end.1.borrow_mut() = self.launch.group.clone();
                self.at = None;
            }
        }
    }
    /// Label, whether it's the coloured one, and what it does.
    fn buttons(&self) -> Vec<(&'static str, bool, Act)> {
        let leave = (t("取消", "Cancel"), false, Act::Leave);
        if self.p.bad.is_none() { return vec![leave]; }
        self.p.log.is_some().then_some((t("查看日志", "View log"), false, Act::Log)).into_iter().chain([leave, (t("重试", "Retry"), true, Act::Again)]).collect()
    }
    fn key(&mut self, k: Key, w: &mut Window) {
        let v: Vec<Act> = self.buttons().iter().map(|b| b.2).collect();
        let step = |s: &mut Self, back: bool| { let n = v.len(); let i = s.at.and_then(|a| v.iter().position(|b| *b == a)); s.at = Some(v[match i { None if s.p.bad.is_some() => n - 1, None => if back { n - 1 } else { 0 }, Some(i) => (i + if back { n - 1 } else { 1 }) % n }]); };
        match k {
            Key::Tab => { let back = w.key_mods().shift; step(self, back); }
            Key::Left | Key::Right => step(self, k == Key::Left),
            _ if w.is_repeat() => {}
            // Not what stops it, unless that's what the keys are on.
            Key::Enter => if let Some(a) = self.at.or(self.p.bad.map(|_| Act::Again)) { self.act(a, w); },
            Key::Text(t) if t == " " => if let Some(a) = self.at { self.act(a, w); },
            Key::Escape | Key::Command('w' | 'q') => self.leave(w),
            _ => {}
        }
    }

    fn view(&mut self, l: &Look, scale: f32) -> El {
        let k = grown(self.theme.font_size);
        let line = |t: String, size: f32, c: Color, h: f32| text::<Act>(t, size * k, c).line(h * k);
        let (bad, rows) = (self.p.bad, self.p.rows());
        let px = (FACE * k * scale).round() as usize;
        let face = self.icons.get(self.want.clone(), px);
        let title = if bad.is_some() { t("初始化失败", "Setup failed").into() } else if !self.p.is_done() || self.name.is_empty() { t("正在准备运行环境", "Preparing the runtime environment").to_owned() } else if zh() { join("正在启动", &self.name) } else { format!("Starting {}", self.name) };
        let kept = bad.is_some_and(|b| b.0.loads());
        let head = row().gap(12.0 * k).center_y().h(25.0 * k)
            .child(line(title, 17.0, l.ink, 25.0).bold().grow(1.0).cut(Cut::Middle))
            .children((bad.is_none() && self.p.counts() && !self.p.waits() && !self.p.is_done()).then(|| line(self.p.percent(), 14.0, l.dim, 25.0)));
        let mut v = col().w_full().h_full()
            .child(picture(face, FACE * k, l.ink).pin(Some(PAD * k), Some(PAD * k), None, None))
            .child(head.pin(Some(TEXT * k), Some(if bad.is_some() && !kept { 41.5 } else { 27.0 } * k), Some(PAD * k), None));
        if kept { v = v.child(line(t("已下载的部分会保留", "Downloaded parts are kept").into(), 14.0, l.dim, 21.0).cut(Cut::End).pin(Some(TEXT * k), Some(56.0 * k), Some(PAD * k), None)); }
        else if bad.is_none() { v = v.child(el().key("track").h(5.0 * k).radius(2.5 * k).fill(l.soft).pin(Some(TEXT * k), Some(65.0 * k), Some(PAD * k), None)); }
        let mut card = col().key("card").radius(12.0 * k).fill(l.card).px(14.0 * k).py(5.0 * k);
        for (i, r) in rows.iter().enumerate() {
            let mut e = row().w_full().h(ROW * k).gap(10.0 * k).center_y();
            // The line is part of the row's height.
            if i > 0 { e = e.child(el().h(1.0).fill(l.soft).pin(Some(0.0), Some(0.0), Some(0.0), None)); }
            let (ink, value) = match r.state { State::Bad(_) => (l.bad, l.bad), State::Now | State::Done => (l.ink, l.ink), _ => (l.dim, l.dim) };
            let sign = self.sign(r, l, k, scale);
            card = card.child(e.child(sign).child(line(r.label.clone(), 14.5, ink, 21.0).grow(1.0).cut(Cut::End)).child(line(r.value.clone(), 14.5, value, 21.0)));
        }
        let foot = row().h(BUTTON * k).gap(10.0 * k).center_x().pin(Some(0.0), None, Some(0.0), Some(PAD * k)).children(self.buttons().into_iter().map(|(label, main, act)| {
            let e = row().key(label).label(label).h(BUTTON * k).px(22.0 * k).center().radius(BUTTON / 2.0 * k).fill(if main { l.accent } else { l.soft }).hover(if main { a(l.on, 0.11) } else { l.over }).on_press(act).child(line(label.into(), 14.5, if main { l.on } else { l.ink }, 21.0));
            if self.at == Some(act) { let o = Some(-3.0 * k); e.child(el().pin(o, o, o, o).radius((BUTTON / 2.0 + 3.0) * k).ring(l.accent, 2.0 * k)) } else { e }
        }));
        v.child(card.pin(Some(PAD * k), Some(UNDER * k), Some(PAD * k), None)).child(foot)
    }
    /// What stands before a row.
    fn sign(&mut self, r: &Row, l: &Look, k: f32, scale: f32) -> El {
        let e = el().size(16.0 * k, 16.0 * k);
        match r.state {
            State::Waits | State::Skipped => e.radius(8.0 * k).ring(l.soft, 2.0 * k),
            State::Bad(_) => e.radius(8.0 * k).ring(l.bad, 2.0 * k),
            State::Now => {
                let turn = if self.still { 0.0 } else { self.began.elapsed().as_secs_f32() / TURN };
                let id = self.next();
                picture(Some(Rc::new(spinner(id, (16.0 * k * scale).round() as u32, 2.0 * k * scale, turn, l.soft, l.accent))), 16.0 * k, l.ink)
            }
            State::Done => {
                let s = self.done.get(&r.id).map_or(1.0, |d| if self.still { 1.0 } else { pop(d.elapsed().as_secs_f32() / POP) });
                let px = (16.0 * k * s * scale).round().max(1.0);
                let size = px / scale;
                let tick = self.ticked(px as u32);
                row().size(16.0 * k, 16.0 * k).center().child(row().size(size, size).radius(size / 2.0).fill(l.accent).child(picture(Some(tick), size, l.on)))
            }
        }
    }
    fn ticked(&mut self, px: u32) -> Rc<Pixels> {
        if let Some(t) = self.tick.iter().find(|t| t.0 == px) { return t.1.clone(); }
        let id = self.next();
        let i = Rc::new(symbol(id, px, 16.0, &[(&[[4.8, 8.4], [7.0, 10.6], [11.3, 5.6]], 1.8)]));
        self.tick.push((px, i.clone()));
        i
    }
    fn moves(&self) -> bool { self.p.bad.is_none() && self.bar.0 != self.p.whole() || !self.p.ready && self.p.bad.is_none() && !self.p.is_done() || self.done.values().any(|d| d.elapsed().as_secs_f32() < POP) }
}
/// A Latin name keeps a little distance.
fn join(a: &str, b: &str) -> String { format!("{a}{}{b}", if b.starts_with(|c: char| c.is_ascii()) { " " } else { "" }) }
/// Shows it, or its folder if nothing opens texts.
fn show_log(l: &Path) {
    let l = l.to_owned();
    std::thread::spawn(move || if !Command::new("gio").arg("open").arg(&l).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()) && let Some(d) = l.parent() { qingqi::apps::open(&[d.to_owned()]).ok(); });
}
/// How large a tick is while it comes, from 0 to 1.
fn pop(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); let soft = |t: f32| 1.0 - (1.0 - t) * (1.0 - t); if t < 0.7 { 0.4 + 0.75 * soft(t / 0.7) } else { 1.15 - 0.15 * soft((t - 0.7) / 0.3) } }

/// A ring with a quarter of it in another colour, turned by so many turns.
fn spinner(id: u32, px: u32, line: f32, turn: f32, rest: Color, full: Color) -> Pixels {
    let (n, far) = (px as f32, (px as f32 - line) / 2.0);
    let data = (0..px * px).flat_map(|i| {
        let (x, y) = ((i % px) as f32 + 0.5 - n / 2.0, (i / px) as f32 + 0.5 - n / 2.0);
        let r = x.hypot(y);
        let on = (0.5 + line / 2.0 - (r - far).abs()).clamp(0.0, 1.0);
        // Half of the quarter on either side of the top.
        let off = ((x.atan2(-y) / std::f32::consts::TAU - turn + 0.5).rem_euclid(1.0) - 0.5).abs();
        let k = ((0.125 - off) * std::f32::consts::TAU * far + 0.5).clamp(0.0, 1.0);
        let (s, f) = (f32::from(rest[3]) / 255.0 * (1.0 - k), f32::from(full[3]) / 255.0 * k);
        let c = |c: usize| ((f32::from(rest[c]) * s + f32::from(full[c]) * f) * on).round() as u8;
        [c(2), c(1), c(0), ((s + f) * on * 255.0).round() as u8]
    }).collect();
    Pixels::apart(id, px, px, data)
}
/// One pixel wide, from one colour at the top to another.
fn slope(id: u32, a: Color, b: Color) -> Pixels {
    const N: u32 = 256;
    Pixels::apart(id, 1, N, (0..N).flat_map(|i| { let c = mix(a, b, i as f32 / (N - 1) as f32); [c[2], c[1], c[0], 255] }).collect())
}
/// One pixel high: white that comes and goes.
fn gleam(id: u32) -> Pixels {
    const N: u32 = 256;
    Pixels::apart(id, N, 1, (0..N).flat_map(|i| [((1.0 - (i as f32 / (N - 1) as f32 * 2.0 - 1.0).abs()) * 160.0) as u8; 4]).collect())
}
fn put(p: &mut Painter, i: &Rc<Pixels>, rect: [f32; 4]) {
    if !p.apart.iter().any(|a| a.id == i.id) { p.apart.push(i.clone()); }
    p.push(Quad { rect, clip: [0.0; 4], uv: [0.0, 0.0, i.w as f32, i.h as f32], color: WHITE, radius: 0.0, line: 0.0, kind: Kind::Apart, apart: i.id });
}

impl Program for Preparing {
    fn event(&mut self, e: Event, w: &mut Window) {
        if w.is_closed() { return; }
        match e {
            Event::Wake => { self.icons.poll(); if self.restyled.1.try_iter().last().is_some() { self.restyle(qingqi::theme::load(), w); } while let Ok((_, m)) = self.from.try_recv() { self.take(m, w); if w.is_closed() { return; } } }
            Event::Timer => if let Some(r) = self.ready { match LINGER.checked_sub(r.elapsed()) { Some(d) if !d.is_zero() => w.wake_after(d), _ => self.close(End::Started, w) } },
            Event::Focus(on) => { self.focus = on; if !on && self.ready.is_some() { self.close(End::Started, w); } return; }
            Event::Close => self.leave(w),
            Event::Key(k) => self.key(k, w),
            Event::Motion(x, y) => {
                self.mouse = Some((x, y));
                let hot = self.tree.as_ref().and_then(|t| t.hit(x, y, &|e| e.action.is_some())).map_or(String::new(), |e| e.key.clone());
                w.set_cursor(if hot.is_empty() { Cursor::Default } else { Cursor::Pointer });
                if hot == self.hot { return; }
                self.hot = hot;
            }
            Event::Leave => { self.mouse = None; self.hot.clear(); self.down = None; }
            Event::Down { button, x, y, clicks } => {
                let on = self.tree.as_ref().and_then(|t| t.hit(x, y, &|e| e.action.is_some())).map(|e| e.key.clone());
                if on.is_none() { w.grip(Grip::Free, button, x, y, clicks); return; }
                if button != Button::Left { return; }
                (self.down, self.at) = (on, None);
            }
            Event::Up { button: Button::Left, x, y } => {
                let on = self.tree.as_ref().and_then(|t| t.hit(x, y, &|e| e.action.is_some())).map(|e| (e.key.clone(), e.action));
                if let (Some(d), Some((key, Some(a)))) = (self.down.take(), on) && d == key { self.act(a, w); }
            }
            _ => return,
        }
        w.redraw_briefly();
    }
    fn draw(&mut self, p: &mut Painter, w: &mut Window, (wide, high): (f32, f32), k: f32) {
        let l = look(&self.theme);
        if self.slope.is_none() { let (x, y) = (self.next(), self.next()); (self.slope, self.light) = (Some(Rc::new(slope(x, l.a, l.b))), Some(Rc::new(gleam(y)))); }
        put(p, self.slope.as_ref().unwrap(), [0.0, 0.0, wide, high]);
        // It stays in the middle of a window that somebody else made larger.
        let own = size(self.theme.font_size, self.p.rows().len());
        let mut t = self.view(&l, k);
        t.layout(p, k, [((wide / k - own.0) / 2.0).max(0.0).round(), ((high / k - own.1) / 2.0).max(0.0).round(), own.0, own.1]);
        t.paint(p, k, &self.hot, self.down.is_some());
        let now = Instant::now();
        let to = self.p.whole();
        let near = to + (self.bar.0 - to) * (-(now - self.bar.1).as_secs_f32() / 0.12).exp();
        self.bar = (if self.still || (to - near).abs() < 0.001 { to } else { near }, now);
        if let Some(r) = t.find(&|e| e.key == "track").map(|e| e.rect.map(|v| (v * k).round())) {
            let long = (r[2] * self.bar.0).round();
            // Its end is round, whatever little there is.
            if long > 0.0 { p.rect([r[0], r[1], long.max(r[3]), r[3]], r[3] / 2.0, l.accent); }
            let t = (self.began.elapsed().as_secs_f32() / SWEEP).fract() / 0.6;
            if !self.still && !self.p.is_done() && t < 1.0 && long > r[3] * 2.0 {
                let was = p.clip;
                p.clip = [r[0] + 1.0, r[1], r[0] + long - 1.0, r[1] + r[3]];
                let t = t * t * (3.0 - 2.0 * t);
                put(p, self.light.as_ref().unwrap(), [(r[0] + long * (t * 2.0 - 1.0)).round(), r[1], long, r[3]]);
                p.clip = was;
            }
        }
        if let Some((x, y)) = self.mouse { self.hot = t.hit(x, y, &|e| e.action.is_some()).map_or(String::new(), |e| e.key.clone()); }
        self.tree = Some(t);
        // Without motion the numbers still change with time.
        if self.moves() { if self.still { w.wake_after(Duration::from_secs(1)); } else { w.redraw_briefly_in(TICK); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::tests::told;
    fn theme(font: f32) -> Theme { let v = [0.5, 0.5, 0.5, 1.0]; Theme { airy: true, chrome: v, view: v, text: v, accent: v, accent_text: v, menu: v, border: v, selected: v, icon_theme: "none".into(), font: "Noto Sans CJK SC".into(), font_size: font } }
    fn window(font: f32, p: Progress, exe: &str) -> Preparing {
        let (to, from) = mpsc::channel();
        let launch = Launch::new(vec!["true".into()], vec![], to).unwrap();
        let group = launch.group.clone();
        Preparing::new(theme(font), Waker::idle(), launch, p, from, Some(exe.into()), (Rc::new(std::cell::Cell::new(End::Lost)), Rc::new(std::cell::RefCell::new(group))))
    }
    const ALL: &str = "runner WE-Proton\nsteps download-runner extract-runner download-runtime extract-runtime create-prefix install-vcredist\n";

    #[test]
    fn everything_has_its_room() {
        let mut p = Painter::new("Noto Sans CJK SC");
        let long = format!("/x/{}.exe", "很长的名字 and a long one ".repeat(12));
        for font in [10.0, 14.667, 22.0, 30.0] { for scale in [1.0, 1.25, 2.0] { for (what, more) in [(ALL, ""), (ALL, "step download-runner 999000000 1000000000"), (ALL, "error download-runner permission /l"), (ALL, "wait download"), ("wait prefix", ""), (ALL, "ready"), ("steps create-prefix", "error create-prefix failed "), ("steps create-prefix", "done create-prefix"), ("steps create-prefix install-vcredist", "skip install-vcredist offline")] {
            let mut s = window(font, told(&format!("{what}\n{more}")), &long);
            let (k, n) = (grown(font), s.p.rows().len());
            let (w, h) = size(font, n);
            let l = look(&s.theme);
            p.begin(w * scale, h * scale);
            let mut t = s.view(&l, scale);
            t.layout(&mut p, scale, [0.0, 0.0, w, h]);
            fn leaves<'a>(e: &'a El, v: &mut Vec<&'a El>) { if e.text.as_ref().is_some_and(|t| !t.text.is_empty()) || e.pic.is_some() { v.push(e); } e.kids.iter().for_each(|k| leaves(k, v)); }
            let mut v = vec![];
            leaves(&t, &mut v);
            assert!(v.len() >= n, "{more}");
            for (i, a) in v.iter().enumerate() { for b in &v[i + 1..] {
                let (r, o) = (a.rect, b.rect);
                assert!(r[0] >= 0.0 && r[1] >= 20.0 * k && r[0] + r[2] <= w + 0.1 && r[1] + r[3] <= h - 20.0 * k, "{more}: {r:?}");
                let over = |i: usize| (r[i] + r[i + 2]).min(o[i] + o[i + 2]) - r[i].max(o[i]);
                assert!(over(0) < 0.6 || over(1) < 0.6, "{more} at {font}: {r:?} and {o:?}");
            } }
            let card = t.find(&|e| e.key == "card").unwrap().rect;
            assert!((card[3] / k - (ROW * n as f32 + 10.0)).abs() < 0.1 && card[1] + card[3] < h - (PAD + BUTTON) * k, "{card:?}");
        } } }
    }
    #[test]
    fn what_can_be_pressed() {
        let of = |more: &str| window(14.0, told(&format!("{ALL}{more}")), "/x/a.exe").buttons().iter().map(|b| b.2).collect::<Vec<_>>();
        assert_eq!([of(""), of("error create-prefix failed /l"), of("error create-prefix failed ")], [vec![Act::Leave], vec![Act::Log, Act::Leave, Act::Again], vec![Act::Leave, Act::Again]]);
    }
    #[test]
    fn where_it_shows_nothing() {
        let on = |v: &[(&str, &str)]| desktop(|n| v.iter().find(|i| i.0 == n).map(|i| i.1.into()));
        assert!(on(&[("WAYLAND_DISPLAY", "wayland-1")]) && on(&[("WAYLAND_DISPLAY", "wayland-1"), ("SteamAppId", "0")]));
        for v in [&[][..], &[("WAYLAND_DISPLAY", "")], &[("WAYLAND_DISPLAY", "a"), ("SteamAppId", "570")], &[("WAYLAND_DISPLAY", "a"), ("GAMESCOPE_WAYLAND_DISPLAY", "g")]] { assert!(!on(v), "{v:?}"); }
    }
    #[test]
    fn which_program_it_is() {
        let of = |v: &[&str]| program(&v.iter().map(OsString::from).collect::<Vec<_>>()).map(Path::to_owned);
        assert_eq!(of(&["-p", "/a b", "--runner", "/r/proton", "/x/A.EXE", "b.exe"]), Some("/x/A.EXE".into()));
        assert_eq!(of(&["-p", "/a b", "ls"]), None);
    }
    #[test]
    fn colours_that_can_be_read() {
        let hex = |s: &str| -> Rgba { std::array::from_fn(|i| if i == 3 { 1.0 } else { f32::from(u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap()) / 255.0 }) };
        for s in ["30353b 1e1e1e ffffff 3584e4 ffffff", "e0e5eb fffffe 323232 3584e4 ffffff", "232a31 181c20 e0e3e8 98ccf9 003350", "f3e2d3 fff8f2 221a14 8c4f27 ffffff", "fafafa ffffff 1a1a1a e8f4ff 001d33", "000000 000000 e6e6e6 14203a ffffff", "505050 505050 ffffff 505050 505050", "2f343f ffffff 3b3e45 5294e2 ffffff", ""] {
            let l = if s.is_empty() { LIGHT } else { let v: Vec<Rgba> = s.split(' ').map(hex).collect(); look(&Theme { airy: false, chrome: v[0], view: v[1], text: v[2], accent: v[3], accent_text: v[4], ..theme(14.0) }) };
            let over = |c: Color, g: Color| apart(mix(g, c, f32::from(c[3]) / 255.0), g);
            // Below the card there are only buttons.
            let card = |g| mix(g, l.card, f32::from(l.card[3]) / 255.0);
            for g in [l.a, card(l.a), card(l.b)] { for (c, least) in [(l.ink, 4.5), (l.dim, 4.4), (l.bad, 4.4), (l.accent, 2.4)] { assert!(over(c, g) >= least, "{s}: {c:?} on {g:?} {:.2}", over(c, g)); } }
            assert!(apart(l.on, l.accent) >= 3.0, "{s}");
        }
    }
}
