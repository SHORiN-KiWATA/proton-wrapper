//! The window with everything that's in a prefix.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use qingqi::apps::{Busy, Focus};
use qingqi::theme::Theme;
use qingqi::watch::Watcher;
use qingqi::{find_program, icons as themes};
use qingqi::edit::TextEdit;
use qingqi::el::{Cut, col, el, picture, row, text};
use qingqi::font::Style;
use qingqi::keys::Key;
use qingqi::paint::Painter;
use qingqi::screens::{Screen as Monitor, screens};
use qingqi::window::{Waker, Window};

use crate::apps::{self, App, Trace};
use crate::bus::Bus;
use crate::conf::{self, Conf};
use crate::dirs::{self, Dir, Exe};
use crate::form::{Form, cards};
use crate::icons::{Icons, want, want_exe};
use crate::portal::{self, Answer, Asked, What};
use crate::prefix::{self, Choice};
use crate::procs::{self, Proc, Procs};
use crate::remove::{Folder, remove};
use crate::runners::{self, Runner};
use crate::text::t;
use crate::ui::{Act, Do, El, Field, Item, Kind, Place, ROW, Rows, Screen, Sign, Ui, a, cancel, item};
use crate::{export, notify, paths, single};

/// What it's called.
pub fn title() -> &'static str { t("Windows 程序管理器", "Proton Wrapper Manager") }
/// What others know this window by.
pub const NAME: &str = "io.github.shorin.proton_wrapper_manager";
const APPS: usize = 0;
const DIRS: usize = 1;
const PROCS: usize = 2;
/// How often to look for what nothing tells of, while somebody can see it.
const TICK: Duration = Duration::from_secs(2);
/// How often to ask for new runners.
const UPDATES: Duration = Duration::from_secs(600);

enum Msg {
    Apps(PathBuf, Vec<App>), Dirs(PathBuf, Vec<Dir>), Choices([Vec<Choice>; 2]), Procs(PathBuf, Vec<Proc>, Vec<PathBuf>), Look,
    Runners(Vec<Runner>), Monitors(Vec<Monitor>), Updates(Vec<String>), Updated(bool), Exes(PathBuf, Vec<Exe>), Log(PathBuf, String),
    /** Said for a moment. */ Say(String), /** A folder has been deleted, or could not be. */ Gone(PathBuf),
    /** The settings of the dialog with this number are saved, or why not. */ Saved(u64, Result<(), String>), /** The network has been changed, or why not. */ Net(Option<String>), /** This program hasn't started. */ Idle(PathBuf), /** It was started once more, with this. */ Raise(Option<String>),
}

/// What has to be finished even if the window is closed meanwhile.
#[derive(Clone, Default)]
pub struct Last { work: Arc<Mutex<Vec<JoinHandle<()>>>>, /** What went wrong, and hasn't been said yet. */ failed: Arc<Mutex<VecDeque<(String, String)>>> }
impl Last {
    fn add(&self, h: JoinHandle<()>) { self.work.lock().unwrap().push(h); }
    fn fail(&self, title: &str, why: impl Into<String>) { self.failed.lock().unwrap().push_back((title.into(), why.into())); }
    fn failed(&self) -> Option<(String, String)> { self.failed.lock().unwrap().pop_front() }
    /// The window is gone. What it can't say any more is said by the desktop.
    pub fn wait(self) {
        let v = std::mem::take(&mut *self.work.lock().unwrap());
        for h in v { h.join().ok(); }
        while let Some((a, b)) = self.failed() { if notify::notify([title(), "shorin-proton-wrapper-manager"], &a, &b).is_err() { eprintln!("{a}: {b}"); } }
    }
}

/// What's done once it has been agreed to: to exactly this, whatever has changed since it was asked.
enum Deed { Update, Prefix(Folder), /** An installed program of this prefix. */ Folder(PathBuf, Folder) }
impl Deed {
    fn title(&self) -> &'static str { match self { Deed::Update => t("更新运行器", "Update Runners"), Deed::Prefix(_) => t("删除前置环境", "Delete Prefix"), Deed::Folder(..) => t("删除安装目录", "Delete Install Folder") } }
    /// Why it can't be done, if it can't.
    fn hindrance(&self) -> Option<String> {
        match self {
            Deed::Update => None,
            Deed::Prefix(f) if !Procs::default().scan(&f.path).is_empty() => Some(t("此前置环境仍有运行中的进程，请先关闭", "This prefix still has running processes, close them first").into()),
            Deed::Prefix(f) if !prefix::may_delete(&f.path) => Some(t("出于安全原因，不能删除此前置环境", "This prefix can't be deleted for safety reasons").into()),
            Deed::Folder(p, f) if !dirs::may_delete(p, &f.path) => Some(unsafe_dir().into()),
            Deed::Prefix(f) | Deed::Folder(_, f) => f.hindrance(),
        }
    }
}

enum Dialog {
    Form { form: Box<Form>, /** Where the settings were. */ file: Option<PathBuf>, saving: bool },
    /** An app, by its number, which no app of another prefix has. */ Rename(String, TextEdit), /** A folder's path, where nobody can show a window for it. */ Path(TextEdit),
    Log { name: String, path: PathBuf, text: String, lines: Vec<String>, wide: usize },
    Programs { dir: PathBuf, prefix: PathBuf, list: Option<Vec<Exe>> },
    Ask { title: String, body: String, ok: &'static str, kind: Kind, deed: Deed },
    Say { title: String, body: String },
}

/// What the background thread for files is asked. `force` looks even if nothing seems to have changed.
struct Look { prefix: PathBuf, dirs: bool, force: bool }

type Job = Box<dyn FnOnce() -> Option<Msg> + Send>;

pub struct Manager {
    wrapper: PathBuf, prefix: PathBuf, page: usize, choices: [Vec<Choice>; 2], running: Vec<PathBuf>,
    search: TextEdit, /** What's listed of each page's things, by their places. */ shown: Vec<usize>, rows: [Rows; 3], exes: Rows,
    apps: Option<Vec<App>>, dirs: Option<Vec<Dir>>, procs: Option<Vec<Proc>>, on: HashSet<String>, /** What's about to start, or to end. */ soon: HashMap<String, Instant>, /** For what the user's last press or key starts. */ focus: Focus,
    icons: RefCell<Icons>, dialog: Option<Dialog>, dialogs: u64, asked: Option<Asked>, net: bool, /** The network that's being changed, and what's to be done after that. */ net_now: Option<(PathBuf, bool)>, net_next: Vec<(PathBuf, bool)>, /** A prefix that has been deleted, to be left once nothing is open. */ gone: Option<PathBuf>, no_net: Option<&'static str>, updates: Vec<String>, updating: bool, busy: bool, monitors: Vec<Monitor>,
    tell: mpsc::Sender<Msg>, got: mpsc::Receiver<Msg>, waker: Waker, files: mpsc::Sender<Look>, look: mpsc::Sender<PathBuf>, touched: Arc<AtomicBool>, last: Last, /** What's written, one after the other. */ write: mpsc::Sender<Job>,
    /** When to look next. None while nobody can see it. */ tick: Option<Instant>, update: Instant, frames: u32,
}

/// Looks at files, each time for the last thing that was asked. It rests much longer than it works.
fn look_at_files(asked: mpsc::Receiver<Look>, tell: mpsc::Sender<Msg>, waker: Waker, touched: Arc<AtomicBool>) {
    let w = waker.clone();
    let watcher = Watcher::new(move |_| { touched.store(true, Relaxed); w.wake(); });
    let mut watched: HashMap<PathBuf, i32> = HashMap::new();
    let (mut apps, mut all): ((PathBuf, Trace), Vec<App>) = Default::default();
    let mut dirs: (PathBuf, Trace) = Default::default();
    let (mut rest, mut choices) = (Instant::now(), Instant::now());
    let mut first = true;
    while let Ok(mut l) = asked.recv() {
        let left = rest.saturating_duration_since(Instant::now());
        if !l.force && l.prefix == apps.0 && !left.is_zero() { std::thread::sleep(left); }
        while let Ok(n) = asked.try_recv() { l = Look { force: n.force || l.force && l.prefix == n.prefix, dirs: n.dirs, ..n }; }
        let (from, mut any) = (Instant::now(), false);
        if l.force || apps.0 != l.prefix || apps.1.changed() {
            let (v, trace) = apps::scan(&l.prefix);
            apps = (l.prefix.clone(), trace);
            if first || v != all || l.force { tell.send(Msg::Apps(l.prefix.clone(), v.clone())).ok(); }
            (all, any) = (v, true);
        }
        waker.wake();
        if first || any || from >= choices { tell.send(Msg::Choices([prefix::choices(false, &[]), prefix::choices(true, &[])])).ok(); choices = Instant::now() + Duration::from_secs(20); }
        if l.dirs && (any || dirs.0 != l.prefix || dirs.1.changed()) {
            let (v, trace) = dirs::scan(&l.prefix, &all);
            dirs = (l.prefix.clone(), trace);
            any = true;
            tell.send(Msg::Dirs(l.prefix, v)).ok();
        }
        waker.wake();
        first = false;
        if any {
            rest = Instant::now() + (from.elapsed() * 10).min(Duration::from_secs(10));
            let now: HashSet<PathBuf> = apps.1.paths().chain(dirs.1.paths()).filter(|p| p.is_dir()).take(1000).map(Path::to_owned).collect();
            watched.retain(|p, wd| now.contains(p) || { watcher.remove(*wd); false });
            for p in now { if !watched.contains_key(&p) && let Some(wd) = watcher.add(&p) { watched.insert(p, wd); } }
        }
    }
}

/// What a program printed, or none if it failed or took too long.
fn output(mut c: Command, most: Duration) -> Option<String> {
    use std::io::Read;
    let mut child = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let read = std::thread::spawn(move || { let mut s = vec![]; out.read_to_end(&mut s).ok(); String::from_utf8_lossy(&s).into_owned() });
    let end = Instant::now() + most;
    loop {
        if let Some(s) = child.try_wait().ok()? { return s.success().then(|| read.join().ok()).flatten(); }
        if Instant::now() > end { child.kill().ok(); child.wait().ok(); return None; }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The last part of a log, without what's only meant for a terminal.
fn read_log(p: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    const MOST: u64 = 1 << 20;
    let Some(mut f) = paths::open(p) else { return String::new() };
    let n = f.metadata().map_or(0, |m| m.len());
    f.seek(SeekFrom::Start(n.saturating_sub(MOST))).ok();
    let mut b = vec![];
    f.take(MOST).read_to_end(&mut b).ok();
    let s = String::from_utf8_lossy(&b);
    let s = if n > MOST { s.split_once('\n').map_or(&*s, |x| x.1) } else { &s };
    let (mut out, mut it) = (String::with_capacity(s.len()), s.chars().peekable());
    while let Some(c) = it.next() {
        match c {
            // A colour or a movement, the title of a window, or the letters to be used.
            '\x1b' => match it.next() {
                Some('[') => while it.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                Some(']') => while it.next_if(|c| *c != '\n').is_some_and(|c| c != '\x07') {},
                Some('(' | ')' | '#' | '%') => { it.next(); }
                _ => {}
            },
            '\t' => out.push_str("    "),
            c if c == '\n' || !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out
}
/// Lines of at most `wide` letters, of which Chinese ones take two.
fn wrap(s: &str, wide: usize) -> Vec<String> {
    let mut out = vec![];
    for l in s.trim_end().lines() {
        let (mut now, mut n) = (String::new(), 0);
        for c in l.chars() { let w = 1 + (c >= '\u{1100}') as usize; if n + w > wide { out.push(std::mem::take(&mut now)); n = 0; } now.push(c); n += w; }
        out.push(now);
    }
    out
}

impl Manager {
    /// `bus` is where it can be told to come to the front.
    pub fn new(theme: &Theme, waker: Waker, last: Last, bus: Option<Bus>) -> Self {
        let (tell, got) = mpsc::channel();
        let ((files, asked), (look, looked)) = (mpsc::channel(), mpsc::channel::<PathBuf>());
        let touched = Arc::new(AtomicBool::new(false));
        let (t1, w1, f1) = (tell.clone(), waker.clone(), touched.clone());
        std::thread::spawn(move || look_at_files(asked, t1, w1, f1));
        let (t2, w2) = (tell.clone(), waker.clone());
        std::thread::spawn(move || {
            let (mut p, mut last) = (Procs::default(), None);
            while let Ok(mut prefix) = looked.recv() {
                while let Ok(n) = looked.try_recv() { prefix = n; }
                let now = (prefix.clone(), p.scan(&prefix), p.prefixes());
                if last.as_ref() != Some(&now) { t2.send(Msg::Procs(now.0.clone(), now.1.clone(), now.2.clone())).ok(); w2.wake(); last = Some(now); }
            }
        });
        let (write, jobs) = mpsc::channel::<Job>();
        let (t3, w3) = (tell.clone(), waker.clone());
        last.add(std::thread::spawn(move || while let Ok(f) = jobs.recv() { if let Some(m) = f() { t3.send(m).ok(); } w3.wake(); }));
        if let Some(b) = bus { let (t, w) = (tell.clone(), waker.clone()); std::thread::spawn(move || single::listen(b, NAME, |token| { let there = t.send(Msg::Raise(token)).is_ok(); w.wake(); there })); }
        let w = waker.clone();
        let usual = themes::Icons::new(&theme.icon_theme).find(&["shorin-proton"], 256.0, 256).filter(|p| p.extension().is_some_and(|e| e == "png"));
        let s = Manager {
            wrapper: paths::wrapper(), prefix: paths::real(&paths::default_prefix()), page: APPS, choices: Default::default(), running: vec![], search: TextEdit::default(), shown: vec![], rows: [Rows::new("apps", 3), Rows::new("dirs", 3), Rows::new("procs", 1).exact()], exes: Rows::new("exes", 2),
            apps: None, dirs: None, procs: None, on: HashSet::new(), soon: HashMap::new(), focus: Focus::default(), icons: RefCell::new(Icons::new(usual, move || w.wake())), dialog: None, dialogs: 0, asked: None, net: false, net_now: None, net_next: vec![], gone: None, no_net: find_program("pasta").is_none().then(|| t("没有安装 passt", "passt is not installed")), updates: vec![], updating: false, busy: false, monitors: vec![],
            tell, got, waker, files, look, touched, last, write, tick: Some(Instant::now()), update: Instant::now() + Duration::from_secs(1), frames: 0,
        };
        s.ask(true);
        s.spawn(|| Some(Msg::Monitors(screens())));
        s
    }
    /// Does something on another thread, and has what comes of it sent here.
    fn spawn(&self, f: impl FnOnce() -> Option<Msg> + Send + 'static) { let (t, w) = (self.tell.clone(), self.waker.clone()); std::thread::spawn(move || if let Some(m) = f() { t.send(m).ok(); w.wake(); }); }
    /// The same with what changes something: in turn, and to the end.
    fn write(&self, f: impl FnOnce() -> Option<Msg> + Send + 'static) { self.write.send(Box::new(f)).ok(); }
    fn ask(&self, force: bool) { self.files.send(Look { prefix: self.prefix.clone(), dirs: self.page == DIRS, force }).ok(); self.look.send(self.prefix.clone()).ok(); }

    fn go(&mut self, p: PathBuf) {
        if p == self.prefix { return; }
        self.prefix = p;
        (self.apps, self.dirs, self.procs) = (None, None, None);
        self.on.clear();
        self.soon.clear();
        for r in &mut self.rows { r.at = None; }
        self.net = self.net_of(&self.prefix);
        self.filter();
        self.ask(true);
    }
    fn turn(&mut self, page: usize) { if page < 3 && page != self.page { self.page = page; self.search = TextEdit::default(); self.filter(); self.ask(false); } }

    /// Works out what's listed.
    fn filter(&mut self) {
        let q = self.search.text.trim().to_lowercase();
        let has = |v: &[&str]| q.is_empty() || v.iter().any(|s| s.to_lowercase().contains(&q));
        let (mut shown, mut ids) = (vec![], vec![]);
        let mut put = |i, id| { shown.push(i); ids.push(id); };
        match self.page {
            APPS => for (i, x) in self.apps.iter().flatten().enumerate() { if has(&[&x.title, &x.name, &below(x), &x.path.to_string_lossy()]) { put(i, x.id.clone()); } },
            DIRS => for (i, x) in self.dirs.iter().flatten().enumerate() { if has(&[&x.name, &x.detail]) { put(i, x.path.to_string_lossy().into_owned()); } },
            _ => for (i, x) in self.procs.iter().flatten().enumerate() { if has(&[&x.name, &x.pid.to_string(), &x.command]) { put(i, x.id()); } },
        }
        self.shown = shown;
        self.rows[self.page].set(ids);
    }

    fn app(&self, id: &str) -> Option<&App> { self.apps.iter().flatten().find(|a| a.id == id) }
    fn show(&mut self, d: Dialog) { self.dialogs += 1; self.dialog = Some(d); }
    fn fail(&mut self, title: &str, body: impl Into<String>) { self.show(Dialog::Say { title: title.into(), body: body.into() }); }

    /// Starts a program in a prefix.
    fn run(&mut self, path: &Path, prefix: &Path, runner: &str, ui: &mut Ui) {
        let mut c = paths::starter(&self.wrapper);
        c.arg("-p").arg(prefix);
        if let Some(r) = runners::argument(runner) { c.arg("--runner").arg(r); }
        c.arg(path);
        self.start(c, path, prefix, ui);
    }
    fn start(&mut self, mut c: Command, path: &Path, prefix: &Path, ui: &mut Ui) {
        ui.say(format!("{} {}", t("正在启动", "Starting"), self.apps.iter().flatten().find(|a| a.path == path).map_or_else(|| paths::name(path), |a| a.title.clone())));
        let now = paths::seconds(std::time::SystemTime::now());
        if let Some(v) = &mut self.apps { for a in v.iter_mut().filter(|a| a.path == path || a.target.as_deref() == Some(path)) { a.used = now; self.soon.insert(a.id.clone(), Instant::now() + Duration::from_secs(8)); } apps::sort(v); }
        self.filter();
        let (last, path, prefix) = (self.last.clone(), path.to_owned(), prefix.to_owned());
        let (focus, busy) = (self.focus.clone(), Busy::new());
        // After what's still being saved, as the launcher reads that.
        self.write(move || {
            let _busy = busy;
            let r = conf::settle(&path, find_program("mangohud").is_some()).map_err(|e| (t("无法保存配置", "Can't save the settings"), e.to_string()));
            let r = r.and_then(|()| focus.spawn(&mut c, "").map_err(|e| (t("无法运行", "Can't run it"), format!("{}\n{e}", c.get_program().to_string_lossy()))));
            let Err((a, e)) = r else { apps::started(&prefix, &path); return None };
            last.fail(a, e);
            Some(Msg::Idle(path))
        });
    }
    fn close(&mut self, id: &str) {
        self.soon.insert(id.into(), Instant::now() + Duration::from_secs(5));
        let (id, prefix) = (id.to_owned(), self.prefix.clone());
        // Asked first, and made to if that doesn't help.
        self.spawn(move || {
            let v = procs::of_app(&Procs::default().scan(&prefix), &id);
            for p in &v { procs::end(p, &prefix, false).ok(); }
            std::thread::sleep(Duration::from_secs(3));
            for p in &v { procs::end(p, &prefix, true).ok(); }
            Some(Msg::Look)
        });
    }

    /// The settings of an app, or what they'd be.
    fn conf_of(&self, x: &App) -> Conf {
        let mut c = x.conf.clone();
        c.set("exe", paths::real(&x.path).to_string_lossy());
        c.set("prefix", x.prefix(&self.prefix).to_string_lossy());
        c.set("name", x.title.clone());
        if !c.has("source") { c.set("source", "configured"); }
        c
    }
    /// Whether a prefix has a network of its own, or is about to.
    fn net_of(&self, p: &Path) -> bool { self.net_next.iter().chain(&self.net_now).find(|j| j.0 == p).map_or_else(|| prefix::netns(p), |j| j.1) }
    fn turn_net(&mut self) {
        self.net = !self.net;
        let job = (self.prefix.clone(), self.net);
        self.net_next.retain(|j| j.0 != job.0);
        if self.net_now.as_ref() != Some(&job) { self.net_next.push(job); }
        self.next_net();
    }
    /// The launcher does it, one at a time: two at once would write the same file.
    fn next_net(&mut self) {
        if self.net_now.is_some() || self.net_next.is_empty() { return; }
        let (p, on) = self.net_next.remove(0);
        let mut c = Command::new(&self.wrapper);
        c.arg("-p").arg(&p).args(["--netns", if on { "on" } else { "off" }]).stdin(std::process::Stdio::null());
        self.net_now = Some((p, on));
        self.spawn(move || Some(Msg::Net(match c.output() { Ok(o) if o.status.success() => None, Ok(o) => Some(String::from_utf8_lossy(if o.stderr.is_empty() { &o.stdout } else { &o.stderr }).trim().to_owned()), Err(e) => Some(e.to_string()) })));
    }
    fn form(&mut self, c: Conf, file: Option<PathBuf>, w: &mut Window) {
        // Others have to know our window before one of theirs can belong to it.
        w.name();
        let mut form = Box::new(Form::new(c));
        form.monitors = self.monitors.clone();
        self.show(Dialog::Form { form, file, saving: false });
        let wrapper = self.wrapper.clone();
        self.spawn(move || Some(Msg::Runners(runners::load(&wrapper, false))));
    }
    fn fresh(prefix: &Path, exe: &str, name: &str) -> Conf { let mut c = Conf::default(); c.set("exe", exe); c.set("name", name); c.set("prefix", prefix.to_string_lossy()); c }

    fn on(&mut self, id: &str, d: Do, ui: &mut Ui, w: &mut Window) {
        match self.page {
            APPS => {
                let Some(x) = self.app(id).cloned() else { return };
                let here = self.prefix.clone();
                match d {
                    Do::Run => if self.soon.contains_key(id) {} else if let Some(n) = x.steam() { let mut c = Command::new("xdg-open"); c.arg(format!("steam://rungameid/{n}")); self.start(c, &x.path, &x.prefix(&here), ui); } else { self.run(&x.path, &x.prefix(&here), x.conf.get("runner"), ui); },
                    Do::Close => self.close(id),
                    Do::Set => { let c = self.conf_of(&x); self.form(c, x.file, w); }
                    Do::Log => if let Some(path) = paths::log_of(id) { let text = read_log(&path); self.show(Dialog::Log { name: x.title, path, text, lines: vec![], wide: 0 }); },
                    Do::Folder => self.open(x.path.parent().unwrap_or(Path::new("/"))),
                    Do::Rename => { let mut e = TextEdit::new(&x.title); e.set_selection(0, x.title.len()); e.focused = true; self.show(Dialog::Rename(id.into(), e)); }
                    Do::Export => { let (wrapper, last) = (self.wrapper.clone(), self.last.clone()); self.write(move || match export::add(&here, &x, &wrapper) { Ok(_) => Some(Msg::Say(t("已导出", "Exported").into())), Err(e) => { last.fail(t("无法导出", "Can't export it"), e.to_string()); None } }); }
                    Do::Forget => {
                        let (tell, last, stays) = (self.tell.clone(), self.last.clone(), x.is_shortcut());
                        self.write(move || {
                            let mut r = export::remove(&here, &x);
                            for f in apps::files_of(&here, &x) { r = r.and(paths::delete(&f)); }
                            match r { Ok(()) => { tell.send(Msg::Say(if stays { t("已删除，快捷方式仍会列出", "Removed, but its shortcut is still listed") } else { t("已删除", "Removed") }.into())).ok(); } Err(e) => last.fail(t("无法删除", "Can't delete it"), e.to_string()) }
                            Some(Msg::Look)
                        });
                    }
                    _ => {}
                }
            }
            DIRS => {
                let path = PathBuf::from(id);
                match d {
                    Do::Programs => {
                        self.exes = Rows::new("exes", 2);
                        self.show(Dialog::Programs { dir: path.clone(), prefix: self.prefix.clone(), list: None });
                        self.spawn(move || { let v = dirs::exes(&path); Some(Msg::Exes(path, v)) });
                    }
                    Do::Folder => self.open(&path),
                    Do::Delete if self.busy => {}
                    Do::Delete => if let Some(f) = Folder::at(&path) { let p = self.prefix.clone(); self.ask_to_delete(Deed::Folder(p, f), &path, t("删除后无法恢复，不会运行卸载程序", "This can't be undone, and doesn't run the uninstaller")); } else if path.is_dir() { self.fail(t("删除安装目录", "Delete Install Folder"), unsafe_dir()); } else { ui.say(gone()); },
                    _ => {}
                }
            }
            _ => if d == Do::Kill && let Some(p) = self.procs.iter().flatten().find(|p| p.id() == id) { let r = procs::end(p, &self.prefix, true); self.rows[PROCS].at = None; if let Err(e) = r { self.fail(t("无法关闭", "Can't close it"), e); } self.look_soon(); },
        }
    }
    /// What has been changed shows a moment later.
    fn look_soon(&self) { self.spawn(|| { std::thread::sleep(Duration::from_millis(150)); Some(Msg::Look) }); }
    fn open(&self, p: &Path) {
        let (focus, busy, last, p) = (self.focus.clone(), Busy::new(), self.last.clone(), p.to_owned());
        self.spawn(move || {
            let _busy = busy;
            let e = focus.spawn(Command::new("xdg-open").arg(p), "").err()?;
            last.fail(t("无法打开目录", "Can't open the folder"), format!("xdg-open\n{e}"));
            Some(Msg::Look)
        });
    }

    fn ask_to_delete(&mut self, d: Deed, p: &Path, what: &str) {
        if self.busy { return; }
        if let Some(why) = d.hindrance() { return self.fail(d.title(), why); }
        self.show(Dialog::Ask { title: d.title().into(), body: format!("{}\n{what}", p.display()), ok: t("删除", "Delete"), kind: Kind::Alarm, deed: d });
    }
    /// Deletes a folder, however long that takes.
    fn delete(&mut self, d: Deed, ui: &mut Ui) {
        if self.busy { return; }
        if let Some(why) = d.hindrance() { return self.fail(d.title(), why); }
        let (Deed::Prefix(f) | Deed::Folder(_, f)) = d else { return };
        self.busy = true;
        ui.going_on(Some(t("正在删除…", "Deleting…")));
        let (tell, w, last) = (self.tell.clone(), self.waker.clone(), self.last.clone());
        self.last.add(std::thread::spawn(move || {
            match remove(&f) {
                Ok(()) => { conf::forget_below(&f.path); tell.send(Msg::Say(t("已删除", "Removed").into())).ok(); }
                Err(l) => last.fail(if l.begun { t("无法完全删除", "Can't delete all of it") } else { t("无法删除", "Can't delete it") }, l.why),
            }
            tell.send(Msg::Gone(f.path)).ok();
            w.wake();
        }));
    }

    /// Goes to the usual prefix if the one that's shown has been deleted. Somebody may have chosen another one since.
    fn leave(&mut self) -> bool {
        let there = self.gone.take().is_some_and(|p| p == self.prefix && !p.exists());
        if there { self.go(paths::real(&paths::default_prefix())); }
        there
    }

    /// The button at the bottom right of what's open.
    fn ok(&mut self, ui: &mut Ui) {
        match self.dialog.take() {
            Some(Dialog::Form { mut form, file, mut saving }) => {
                if !saving && let Some(c) = form.finish(false) {
                    let (n, new, old) = (self.dialogs, conf::file_for(&form.exe_path()), file.clone());
                    // It stays open until that's done, as it may fail.
                    self.write(move || Some(Msg::Saved(n, c.move_to(&new, old.as_deref()).map_err(|e| e.to_string()))));
                    saving = true;
                }
                self.dialog = Some(Dialog::Form { form, file, saving });
            }
            Some(Dialog::Rename(id, e)) => {
                let name: String = e.text.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                let Some(x) = self.app(&id).cloned() else { return ui.say(gone()) };
                if name.is_empty() || name == x.title { return; }
                let mut c = self.conf_of(&x);
                c.set("name", name.clone());
                let (new, here, last) = (conf::file_for(&paths::real(&x.path)), self.prefix.clone(), self.last.clone());
                // What's opened of it before it has been looked at again has the new name as well.
                if let Some(a) = self.apps.iter_mut().flatten().find(|a| a.id == id) { (a.title, a.conf, a.file) = (name.clone(), c.clone(), Some(new.clone())); }
                self.filter();
                self.write(move || {
                    let r = c.move_to(&new, x.file.as_deref()).map_err(|e| (t("无法重命名", "Can't rename it"), e)).and_then(|()| export::rename(&here, &x, &name).map_err(|e| (t("无法更新应用列表", "Can't update the application menu"), e)));
                    if let Err((a, e)) = r { last.fail(a, e.to_string()); }
                    Some(Msg::Look)
                });
            }
            Some(Dialog::Path(e)) => {
                if e.text.trim().is_empty() { return; }
                let p = paths::real(&paths::expand(Path::new(e.text.trim())));
                if p.is_dir() { self.go(p); } else { ui.say(t("目录不存在", "The folder doesn't exist")); self.dialog = Some(Dialog::Path(e)); }
            }
            Some(Dialog::Ask { deed: Deed::Update, .. }) => { self.updating = true; let mut c = Command::new(&self.wrapper); c.arg("--update"); self.spawn(move || Some(Msg::Updated(c.stdin(std::process::Stdio::null()).output().is_ok_and(|o| o.status.success())))); }
            Some(Dialog::Ask { deed, .. }) => self.delete(deed, ui),
            _ => {}
        }
    }

    fn take(&mut self, m: Msg, ui: &mut Ui) {
        match m {
            Msg::Apps(p, v) if p == self.prefix => { self.apps = Some(v); self.net = self.net_of(&self.prefix); if self.page == APPS { self.filter(); } }
            Msg::Dirs(p, v) if p == self.prefix => { self.dirs = Some(v); if self.page == DIRS { self.filter(); } }
            Msg::Procs(p, v, running) => {
                self.running = running;
                if p != self.prefix { return; }
                let on = procs::running(&v);
                // It has started, or ended.
                self.soon.retain(|id, _| on.contains(id) == self.on.contains(id));
                (self.on, self.procs) = (on, Some(v));
                if self.page == PROCS { self.filter(); }
            }
            Msg::Apps(..) | Msg::Dirs(..) => {}
            Msg::Choices(c) => self.choices = c,
            Msg::Look => self.ask(true),
            Msg::Runners(v) => if let Some(Dialog::Form { form, .. }) = &mut self.dialog {
                // Saved without one, the launcher takes this as well.
                form.set_runners(if v.is_empty() { vec![Runner { name: "WE-Proton".into(), kind: "proton".into(), install: Some("we"), ..Runner::default() }] } else { v });
            },
            Msg::Monitors(v) => { if let Some(Dialog::Form { form, .. }) = &mut self.dialog { form.monitors = v.clone(); } self.monitors = v; }
            Msg::Updates(v) => self.updates = v,
            Msg::Updated(ok) => { self.updating = false; self.update = Instant::now(); if ok { self.updates.clear(); } ui.say(if ok { t("更新完成", "Update complete") } else { t("更新失败", "Update failed") }); }
            Msg::Exes(p, v) => if let Some(Dialog::Programs { dir, list, .. }) = &mut self.dialog && *dir == p { self.exes.set(v.iter().map(|e| e.path.to_string_lossy().into_owned()).collect()); *list = Some(v); },
            Msg::Log(p, s) => if let Some(Dialog::Log { path, text, wide, .. }) = &mut self.dialog && *path == p && *text != s { (*text, *wide) = (s, 0); },
            Msg::Say(s) => ui.say(s),
            Msg::Gone(p) => { self.busy = false; ui.going_on(None); if !p.exists() { self.gone = Some(p); } self.ask(true); }
            Msg::Saved(n, r) => {
                let own = match &mut self.dialog { Some(Dialog::Form { saving, .. }) if n == self.dialogs => Some(saving), _ => None };
                match r {
                    Ok(()) => { if own.is_some() { self.dialog = None; } ui.say(t("已保存", "Saved")); self.ask(true); }
                    Err(e) => { if let Some(s) = own { *s = false; } ui.say(format!("{}{e}", t("无法保存：", "Can't save it: "))); }
                }
            }
            Msg::Net(why) => {
                self.net_now = None;
                self.next_net();
                self.net = self.net_of(&self.prefix);
                if let Some(s) = why { self.last.fail(t("无法更改独立网络", "Can't change the separate network"), s); }
            }
            Msg::Idle(p) => { for a in self.apps.iter().flatten().filter(|a| a.path == p || a.target.as_ref() == Some(&p)) { self.soon.remove(&a.id); } self.ask(true); }
            Msg::Raise(_) => {}
        }
    }
    /// Time has passed, or somebody can see the window again.
    fn tick(&mut self, w: &mut Window) -> bool {
        let now = Instant::now();
        if w.is_hidden() { self.tick = None; return false; }
        let touched = self.touched.swap(false, Relaxed);
        if self.tick.is_some_and(|t| t > now) && !touched { return false; }
        let n = self.soon.len();
        self.soon.retain(|_, t| *t > now);
        if self.frames > 0 { self.ask(false); w.look(); }
        self.tick = Some(now + TICK);
        w.wake_after(TICK);
        if now >= self.update && !self.updating {
            self.update = now + UPDATES;
            let mut c = Command::new(&self.wrapper);
            c.arg("--check-update");
            self.spawn(move || output(c, Duration::from_secs(60)).map(|s| Msg::Updates(runners::updates(&s))));
        }
        if let Some(Dialog::Log { path, .. }) = &self.dialog { let p = path.clone(); self.spawn(move || { let s = read_log(&p); Some(Msg::Log(p, s)) }); }
        n != self.soon.len()
    }

    // How it looks

    fn icon(&self, ui: &Ui, w: crate::icons::Want) -> El { picture(self.icons.borrow_mut().get(w, (38.0 * ui.k).round() as usize), 38.0, [255; 4]) }
    fn icon_box(e: El) -> El { row().w(44.0).child(e) }

    fn top(&self, ui: &Ui, p: &mut Painter, w: f32) -> El {
        let l = &ui.l;
        let tabs = [t("应用", "Apps"), t("目录", "Folders"), t("进程", "Processes")].into_iter().enumerate().map(|(i, s)| {
            let e = row().key(format!("page-{i}")).label(s).h(36.0).px(32.0).center().radius(11.0).on_press(Act::Page(i)).child(l.t(s));
            if i == self.page { e.fill(l.soft) } else { e.hover(l.hover) }
        });
        let mut tabs = row().w_full().gap(8.0).center_x().children(tabs);
        // They're in the middle of what the window's own buttons leave, if they'd be in their way otherwise.
        if let Some(b) = &ui.frame {
            let (from, to) = b.wide();
            if tabs.wide(p, ui.k, w) > w - 2.0 * (from.max(to) + GAP) { tabs = tabs.pl((from - EDGES / 2.0).max(0.0)).pr((to - EDGES / 2.0).max(0.0)); }
        }
        let label = self.choices[1].iter().find(|c| c.path == self.prefix).map_or_else(|| self.prefix.display().to_string(), |c| c.label.clone());
        let update = (self.page == APPS && (self.updating || !self.updates.is_empty())).then(|| if self.updating { row().h(36.0).px(15.0).center().radius(10.0).fill(a(l.soft, 0.5)).child(l.t(t("更新中…", "Updating…"))) } else { ui.button("update", t("有更新可用", "Update Available"), Kind::Soft, Act::Update) });
        let (prefix, network) = (t("前置环境", "Prefix"), t("独立网络", "Separate network"));
        // What's beside the prefix goes below it before too little of its name is left.
        let mut wide = |s: &str| p.line(s, Style { size: (l.size * ui.k * 64.0) as i32, bold: false, mono: false }).width / ui.k;
        let left = w - EDGES - wide(prefix) - wide(network) - 42.0 - 36.0 - 4.0 * GAP - if update.is_some() { wide(if self.updating { t("更新中…", "Updating…") } else { t("有更新可用", "Update Available") }) + 30.0 + GAP } else { 0.0 };
        let line = || row().w_full().gap(GAP).center_y();
        let first = line().child(text(prefix, l.size, l.dim)).child(ui.combo("prefixes", &label, Act::Prefixes).grow(1.0));
        let net = [text(network, l.size, l.dim), ui.switch("net", network, self.net, self.no_net, Act::Net)];
        let more = ui.small("more", t("更多", "More"), Sign::Dots, Kind::Plain, Act::More);
        let lines = if left < NAME_WIDE { vec![first.child(more), line().h(36.0).children(update).child(el().grow(1.0)).children(net)] } else { vec![first.children(update).children(net).child(more)] };
        let hint = [t("搜索应用（Ctrl+F）", "Search apps (Ctrl+F)"), t("搜索目录（Ctrl+F）", "Search folders (Ctrl+F)"), t("搜索进程名、PID 或命令行（Ctrl+F）", "Search name, PID or command line (Ctrl+F)")][self.page];
        let beside = match self.page { APPS => Some(ui.small("new", t("添加配置", "Add Config"), Sign::Plus, Kind::Plain, Act::New)), PROCS => Some(ui.button("kill-all", t("强制关闭所有进程", "Force Close All Processes"), Kind::Alarm, Act::KillAll(self.prefix.clone()))), _ => None };
        col().w_full().gap(12.0).child(tabs).children(lines).child(row().w_full().gap(9.0).center_y().child(ui.search(&self.search, hint).grow(1.0)).children(beside))
    }

    fn app_row(&self, ui: &Ui, i: usize) -> El {
        let x = &self.apps.as_ref().unwrap()[self.shown[i]];
        let (id, soon) = (x.id.clone(), self.soon.contains_key(&x.id));
        let b = |n: usize, s: &str, k, d| ui.button(format!(".on-{}-{n}", x.id), s, k, Act::On(id.clone(), d));
        let first = if self.on.contains(&x.id) { b(0, t("关闭", "Close"), Kind::Red, Do::Close) } else { b(0, t("运行", "Run"), Kind::Soft, Do::Run) };
        let first = if soon { first.shown(0.5) } else { first };
        let more = ui.small(format!(".on-{}-2", x.id), t("更多", "More"), Sign::Lines, Kind::Plain, Act::On(id.clone(), Do::More));
        ui.row(&self.rows[APPS], i, Self::icon_box(self.icon(ui, want(&self.prefix, x))), [&x.title, &below(x)], x.missing || x.uninstaller, vec![first, b(1, t("配置", "Config"), Kind::Plain, Do::Set), more])
    }
    fn dir_row(&self, ui: &Ui, i: usize) -> El {
        let x = &self.dirs.as_ref().unwrap()[self.shown[i]];
        let id = self.rows[DIRS].ids[i].clone();
        let b = |n: usize, s: &str, k, d| ui.button(format!(".on-{id}-{n}"), s, k, Act::On(id.clone(), d));
        let more = ui.small(format!(".on-{id}-2"), t("更多", "More"), Sign::Lines, Kind::Plain, Act::On(id.clone(), Do::More));
        ui.row(&self.rows[DIRS], i, row().w(38.0).pl(4.0).child(ui.sign(Sign::Folder, 26.0, ui.l.dim)), [&x.name, &x.detail], false, vec![b(0, t("应用列表", "App List"), Kind::Soft, Do::Programs), b(1, t("打开目录", "Open Folder"), Kind::Plain, Do::Folder), more])
    }
    /// The app something belongs to: the one that runs this very program, or the one it was started by, if it isn't Wine's own.
    fn app_of(&self, p: &Proc) -> Option<&App> {
        let all = self.apps.as_ref()?;
        all.iter().find(|a| p.is_program(&a.place)).or_else(|| all.iter().find(|a| a.id == p.app && !p.is_shared()))
    }
    fn proc_row(&self, ui: &Ui, i: usize) -> El {
        let (l, x) = (&ui.l, &self.procs.as_ref().unwrap()[self.shown[i]]);
        let icon = self.app_of(x).map_or_else(el, |a| self.icon(ui, want(&self.prefix, a)));
        let id = x.id();
        let cell = |s: String| text(s, l.small, l.dim).w(78.0).cut(Cut::End);
        ui.row(&self.rows[PROCS], i, Self::icon_box(icon), [&x.name, &x.short()], false, vec![cell(format!("PID {}", x.pid)), cell(x.since.clone()), ui.small(format!(".on-{id}-0"), t("强制关闭", "Force Close"), Sign::Cross, Kind::Red, Act::On(id.clone(), Do::Kill))])
    }

    fn row_menu(&self, id: &str) -> Vec<Item> {
        let on = |d| Act::On(id.to_owned(), d);
        match self.page {
            APPS => vec![item(t("日志", "Log"), on(Do::Log)).only_if(paths::log_of(id).is_some()), item(t("打开目录", "Open Folder"), on(Do::Folder)), Item::Line, item(t("重命名", "Rename"), on(Do::Rename)), item(t("导出到应用列表", "Export to App List"), on(Do::Export)), Item::Line, item(t("删除缓存", "Delete Cache"), on(Do::Forget)).red()],
            DIRS => vec![item(t("应用列表", "App List"), on(Do::Programs)), item(t("打开目录", "Open Folder"), on(Do::Folder)), Item::Line, item(t("删除目录", "Delete Folder"), on(Do::Delete)).red()],
            _ => vec![],
        }
    }
}
const MENU: f32 = 236.0;
const EDGES: f32 = 32.0;
const GAP: f32 = 9.0;
/// As much of the prefix's name as has to be seen.
const NAME_WIDE: f32 = 170.0;
fn unsafe_dir() -> &'static str { t("出于安全原因，不能删除此目录", "This folder can't be deleted for safety reasons") }
fn gone() -> &'static str { t("目标不存在", "Target missing") }
fn below(x: &App) -> String { format!("{}{}{}", if x.steam().is_some() { "Steam · " } else { "" }, if x.missing { t("目标不存在 · ", "Target missing · ") } else { "" }, x.place) }

impl Screen for Manager {
    const BARS: bool = true;
    fn view(&mut self, ui: &Ui, p: &mut Painter, w: f32, _: f32) -> El {
        self.frames += 1;
        let s = &*self;
        let n = s.shown.len();
        let list = match s.page {
            APPS if s.apps.is_some() && n > 0 => ui.list("apps", ROW, n, Some(Act::List), |i| s.app_row(ui, i)),
            DIRS if s.dirs.is_some() && n > 0 => ui.list("dirs", ROW, n, Some(Act::List), |i| s.dir_row(ui, i)),
            PROCS if s.procs.is_some() && n > 0 => ui.list("procs", ROW, n, Some(Act::List), |i| s.proc_row(ui, i)),
            p => {
                let known = [s.apps.is_some(), s.dirs.is_some(), s.procs.is_some()][p];
                ui.nothing(if !known { "" } else if !s.search.text.trim().is_empty() { t("没有匹配的结果", "No matches") } else { [t("没有找到 Windows 快捷方式", "No Windows shortcuts found"), t("没有找到包含 exe 的安装目录", "No install folders with executables found"), t("没有运行中的进程", "Nothing is running")][p] })
            }
        };
        // As high as the tabs and what's above and below them.
        let bar = ui.frame.as_ref().map(|b| b.around(el(), ui.l.text, ui.l.hover, Act::Window).h(64.0).pin(Some(0.0), Some(0.0), Some(0.0), None));
        col().w_full().h_full().px(EDGES / 2.0).pt(14.0).pb(16.0).gap(12.0).fill(ui.l.back).children(bar).child(s.top(ui, p, w)).child(ui.l.card().grow(1.0).child(list.grow(1.0)).child(ui.l.edge()))
    }

    fn dialog(&self) -> Option<u64> { self.dialog.as_ref().map(|_| self.dialogs) }
    fn dialog_view(&mut self, ui: &Ui, p: &mut Painter, w: f32, h: f32) -> El {
        let l = &ui.l;
        let (wide, room) = ((w - 40.0).min(760.0), h - 40.0);
        let small = wide.min(460.0);
        let no = || ui.choice("cancel", cancel(), Kind::Plain, Act::Cancel);
        let shut = || ui.choice("cancel", t("关闭", "Close"), Kind::Plain, Act::Cancel);
        let ok = |s: &str| ui.choice("ok", s, Kind::Main, Act::Ok);
        let words = |s: &str, first: bool| s.lines().enumerate().map(|(i, s)| text(s, l.size, if i == 0 && first { l.text } else { l.dim }).w_full().cut(Cut::Wrap(6))).collect::<Vec<_>>();
        match self.dialog.as_mut().unwrap() {
            Dialog::Form { form, .. } => { let body = ui.scrolled("form", cards(form.view(ui))).max_h(room - 100.0); ui.sheet(wide, "", vec![body], form.note(ui).into_iter().collect(), vec![no(), ok(t("保存", "Save"))]) }
            Dialog::Rename(_, e) => ui.sheet(small, t("显示名称", "Display name"), vec![ui.input(e, Field::Name, "")], vec![], vec![no(), ok(t("重命名", "Rename"))]),
            Dialog::Path(e) => ui.sheet(small, t("前置环境", "Prefix"), vec![ui.input(e, Field::Path, "~/.proton")], vec![], vec![no(), ok(t("打开", "Open"))]),
            Dialog::Log { name, text: s, lines, wide: now, .. } => {
                let (wide, size) = ((w - 40.0).min(1000.0), l.small);
                let one = p.line("0", Style { size: (size * ui.k * 64.0) as i32, bold: false, mono: true }).width / ui.k;
                let n = (((wide - 72.0) / one.max(1.0)) as usize).max(10);
                if *now != n { (*lines, *now) = (wrap(s, n), n); }
                let list = ui.list("log", (size * 1.5).round(), lines.len(), None, |i| row().w_full().px(14.0).child(text(lines[i].clone(), size, l.text).mono().line((size * 1.5).round())));
                let left = vec![ui.button("logs", t("打开日志目录", "Open Log Folder"), Kind::Plain, Act::Open(Place::Logs)), ui.button("copy", t("复制", "Copy"), Kind::Plain, Act::Copy)];
                ui.sheet(wide, &format!("{} · {name}", t("日志", "Log")), vec![l.card().h(room - 142.0).py(10.0).child(list.grow(1.0)).child(l.edge())], left, vec![shut()])
            }
            Dialog::Programs { dir, prefix, list } => {
                let (name, place) = (paths::name(dir), paths::shown(prefix, dir));
                let (rows, icons) = (&self.exes, &self.icons);
                let body = match list {
                    Some(v) if !v.is_empty() => ui.list("exes", ROW, v.len(), Some(Act::List), |i| {
                        let id = &rows.ids[i];
                        let b = |n: usize, s: &str, k, d| ui.button(format!(".on-{id}-{n}"), s, k, Act::On(id.clone(), d));
                        let icon = picture(icons.borrow_mut().get(want_exe(prefix, &v[i].path), (38.0 * ui.k).round() as usize), 38.0, [255; 4]);
                        ui.row(rows, i, Self::icon_box(icon), [&v[i].name, &v[i].detail], false, vec![b(0, t("加入应用", "Add App"), Kind::Soft, Do::Add), b(1, t("运行", "Run"), Kind::Plain, Do::Run)])
                    }),
                    Some(_) => ui.nothing(t("没有找到 exe", "No executables found")),
                    None => ui.nothing(""),
                };
                ui.sheet(wide, &name, vec![l.s(place).w_full().cut(Cut::Middle), l.card().h(room - 170.0).child(body.grow(1.0)).child(l.edge())], vec![], vec![shut()])
            }
            Dialog::Ask { title, body, ok, kind, deed } => ui.sheet(small, title, words(body, !matches!(deed, Deed::Update)), vec![], vec![no(), ui.choice("ok", ok, *kind, Act::Ok)]),
            Dialog::Say { title, body } => { let body = ui.scrolled("words", col().gap(6.0).children(body.lines().map(|s| text(s, l.size, l.dim).w_full().cut(Cut::Wrap(40))))).max_h(room - 140.0); ui.sheet(small, title, vec![body], vec![], vec![ui.choice("cancel", t("关闭", "Close"), Kind::Main, Act::Cancel)]) }
        }
    }

    fn fields(&mut self) -> Vec<(Field, &mut TextEdit)> {
        match &mut self.dialog { None => vec![(Field::Search, &mut self.search)], Some(Dialog::Form { form, .. }) => form.fields(), Some(Dialog::Rename(_, e)) => vec![(Field::Name, e)], Some(Dialog::Path(e)) => vec![(Field::Path, e)], _ => vec![] }
    }
    fn typing(&self) -> Option<Field> { self.dialog.is_none().then_some(Field::Search) }
    fn typed(&mut self, f: Field, ui: &mut Ui) {
        if let Some(Dialog::Form { form, .. }) = &mut self.dialog { form.wrong = None; }
        if f != Field::Search { return; }
        self.filter();
        // The first one is what Enter starts, but what would end something has to be chosen.
        let r = &mut self.rows[self.page];
        r.at = None;
        r.on = 0;
        if self.page != PROCS && !self.search.text.trim().is_empty() { r.go(0); }
        if let Some(s) = ui.scrolls.get_mut(r.key) { s.to(0.0); }
    }
    fn rows(&mut self) -> Option<&mut Rows> { match &self.dialog { None => Some(&mut self.rows[self.page]), Some(Dialog::Programs { .. }) => Some(&mut self.exes), _ => None } }

    fn act(&mut self, a: Act, ui: &mut Ui, w: &mut Window) {
        self.focus = w.focus();
        match a {
            Act::Cancel => self.dialog = None,
            Act::Ok => self.ok(ui),
            Act::Page(i) => self.turn(i),
            Act::Prefixes => {
                // Those only in use somewhere are of no use for starting something in them.
                let mut v = self.choices[(self.page == PROCS) as usize].clone();
                if self.page == PROCS { let more: Vec<_> = self.running.iter().filter(|p| !v.iter().any(|c| c.path == **p)).map(|p| Choice { path: p.clone(), label: p.display().to_string() }).collect(); v.splice(0..0, more); }
                if !v.iter().any(|c| c.path == self.prefix) { v.insert(0, self.choices[1].iter().find(|c| c.path == self.prefix).cloned().unwrap_or_else(|| Choice { path: self.prefix.clone(), label: self.prefix.display().to_string() })); }
                ui.open_by("prefixes", None, v.into_iter().map(|c| { let full = c.path.display().to_string(); let on = c.path == self.prefix; item(&c.label, Act::Prefix(c.path)).ticked(on).more(if c.label.ends_with(&full) { String::new() } else { paths::short(Path::new(&full)) }) }).collect());
            }
            Act::Prefix(p) => self.go(p),
            Act::Other => { let w2 = ui.waker(); self.asked = Some(portal::ask(What::Folder, t("前置环境", "Prefix"), &self.prefix, w.name(), move || w2.wake())); }
            Act::More => { w.name(); ui.open_by("more", Some(MENU), vec![item(t("选择其他目录…", "Choose Another Folder…"), Act::Other), item(t("打开前置环境目录", "Open Prefix Folder"), Act::Open(Place::Prefix)).only_if(self.prefix.is_dir()), Item::Line, item(t("打开配置缓存目录", "Open Config Cache"), Act::Open(Place::Settings)), item(t("打开图标缓存目录", "Open Icon Cache"), Act::Open(Place::Icons)), item(t("打开快捷方式目录", "Open Shortcuts"), Act::Open(Place::Entries)), Item::Line, item(t("删除前置环境", "Delete Prefix"), Act::DeletePrefix(self.prefix.clone())).red().only_if(self.prefix.is_dir() && !self.busy)]); }
            Act::Open(p) => {
                let p = match p { Place::Prefix => self.prefix.clone(), Place::Settings => paths::associations(), Place::Icons => paths::icon_cache(), Place::Entries => paths::exported_apps(), Place::Logs => match &self.dialog { Some(Dialog::Log { path, .. }) => path.parent().unwrap().into(), _ => paths::logs() } };
                if p != self.prefix { std::fs::create_dir_all(&p).ok(); }
                self.open(&p);
            }
            Act::DeletePrefix(p) => if let Some(f) = Folder::at(&p) { self.ask_to_delete(Deed::Prefix(f), &p, t("其中的存档、配置和用户数据也会删除，无法恢复", "Saves, settings and user data in it are deleted as well, and can't be restored")); } else { ui.say(gone()); },
            Act::Net => self.turn_net(),
            Act::Update => if !self.updating { self.show(Dialog::Ask { title: Deed::Update.title().into(), body: self.updates.join("\n"), ok: t("更新", "Update"), kind: Kind::Main, deed: Deed::Update }); },
            Act::New => { let c = Self::fresh(&self.prefix, "", ""); self.form(c, None, w); }
            Act::KillAll(p) => {
                self.rows[PROCS].at = None;
                self.spawn(move || { for x in Procs::default().scan(&p) { procs::end(&x, &p, true).ok(); } std::thread::sleep(Duration::from_millis(150)); Some(Msg::Look) });
            }
            Act::On(id, d) if self.dialog.is_some() => {
                let Some(Dialog::Programs { prefix, .. }) = &self.dialog else { return };
                let (exe, prefix) = (PathBuf::from(&id), prefix.clone());
                if d == Do::Run { return self.run(&exe, &prefix, "", ui); }
                // It may have been added before.
                let (file, c) = conf::of(&exe).map_or_else(|| (None, Self::fresh(&prefix, &id, &apps::title_of(&exe, &prefix))), |(f, c)| (Some(f), c));
                self.form(c, file, w);
            }
            Act::On(id, Do::More) => { let v = self.row_menu(&id); ui.open_by(&format!(".on-{id}-2"), Some(MENU), v); }
            Act::On(id, d) => self.on(&id, d, ui, w),
            Act::Copy => if let Some(Dialog::Log { text, .. }) = &self.dialog { w.copy_text(text); ui.say(t("已复制", "Copied")); },
            Act::Form(p) => if let Some(Dialog::Form { form, .. }) = &mut self.dialog { form.act(p, ui, w); },
            _ => {}
        }
    }
    fn twice(&mut self, a: &Act, ui: &mut Ui, w: &mut Window) {
        let Act::Row(id) = a else { return };
        self.focus = w.focus();
        if self.dialog.is_some() { return self.act(Act::On(id.clone(), Do::Run), ui, w); }
        match self.page { APPS if !self.on.contains(id) => self.on(id, Do::Run, ui, w), DIRS => self.on(id, Do::Programs, ui, w), _ => {} }
    }
    fn right(&mut self, a: &Act, at: (f32, f32), ui: &mut Ui, _: &mut Window) {
        if let Act::Row(id) | Act::On(id, _) = a && self.dialog.is_none() { let v = self.row_menu(id); if !v.is_empty() { ui.open([at.0, at.1, 1.0, 1.0], MENU, v); } }
    }

    fn key(&mut self, k: &Key, ui: &mut Ui, w: &mut Window) -> bool {
        let m = w.key_mods();
        let at = self.rows().and_then(|r| r.at.clone().map(|a| (a, r.on)));
        match k {
            Key::Command('q') | Key::Command('w') => w.close(),
            Key::Escape if self.dialog.is_some() => self.act(Act::Cancel, ui, w),
            Key::Escape if !self.search.text.is_empty() => { let on = self.search.focused; self.search = TextEdit::default(); self.search.focused = on; self.typed(Field::Search, ui); }
            Key::Enter if !w.key_repeats() => match &self.dialog {
                Some(Dialog::Programs { .. }) => if let Some((id, on)) = at { self.act(Act::On(id, if on == 0 { Do::Add } else { Do::Run }), ui, w); },
                Some(Dialog::Log { .. } | Dialog::Say { .. }) => self.dialog = None,
                Some(_) => self.ok(ui),
                None => if let Some((id, on)) = at {
                    let first = if self.on.contains(&id) { Do::Close } else { Do::Run };
                    let d = match (self.page, on) { (APPS, 0) => first, (APPS, 1) => Do::Set, (DIRS, 0) => Do::Programs, (DIRS, 1) => Do::Folder, (PROCS, _) => Do::Kill, _ => Do::More };
                    // What runs already isn't ended by an Enter meant to start it.
                    if d == Do::Close && !ui.ring { return true; }
                    if d == Do::More { ui.ring = true; }
                    self.act(Act::On(id, d), ui, w);
                },
            },
            Key::Command('c') => match &self.dialog { Some(Dialog::Log { .. }) => self.act(Act::Copy, ui, w), Some(Dialog::Say { body, .. }) => w.copy_text(body), _ => return false },
            _ if self.dialog.is_some() => return false,
            Key::Command('f') => { ui.focus = "Search".into(); self.search.focused = true; let n = self.search.text.len(); self.search.set_selection(0, n); }
            Key::Function(5) => { self.icons.borrow_mut().renew(); self.ask(true); }
            Key::Tab if m.ctrl => self.turn((self.page + if m.shift { 2 } else { 1 }) % 3),
            Key::PageDown if m.ctrl => self.turn((self.page + 1) % 3), Key::PageUp if m.ctrl => self.turn((self.page + 2) % 3),
            Key::Text(n) if m.alt && ["1", "2", "3"].contains(&&**n) => self.turn(n.parse::<usize>().unwrap() - 1),
            Key::Menu | Key::Function(10) => if let Some((id, _)) = at {
                let v = self.row_menu(&id);
                if v.is_empty() { return true; }
                ui.ring = true;
                ui.open_by(&format!(".on-{id}-2"), Some(MENU), v);
            },
            Key::Function(2) => if self.page == APPS && let Some((id, _)) = at { self.on(&id, Do::Rename, ui, w); },
            // One press is for one thing.
            Key::Delete if !w.key_repeats() => if self.page != APPS && let Some((id, _)) = at { self.on(&id, if self.page == DIRS { Do::Delete } else { Do::Kill }, ui, w); },
            _ => return false,
        }
        true
    }

    fn poll(&mut self, ui: &mut Ui, w: &mut Window) -> bool {
        let mut any = self.icons.borrow_mut().poll();
        while let Ok(m) = self.got.try_recv() { if let Msg::Raise(token) = &m { w.activate(token.as_deref()); } self.take(m, ui); any = true; }
        if let Some(Dialog::Form { form, .. }) = &mut self.dialog { any |= form.poll(ui); }
        // What's open or being pressed is about this prefix, so another one has to wait.
        let free = |s: &Self, ui: &Ui| s.dialog.is_none() && ui.is_free();
        // Nor does what went wrong take away what somebody is typing.
        if free(self, ui) && let Some((a, b)) = self.last.failed() { self.fail(&a, b); any = true; }
        if free(self, ui) { any |= self.leave(); }
        if free(self, ui) && let Some(a) = self.asked.as_ref().and_then(Asked::answer) {
            self.asked = None;
            match a { Answer::Path(p) => self.go(paths::real(&p)), Answer::Nothing => {}, Answer::None => { let mut e = TextEdit::new(&self.prefix.to_string_lossy()); e.focused = true; e.set_selection(0, e.text.len()); self.show(Dialog::Path(e)); } }
            any = true;
        }
        self.tick(w) || any
    }
    fn wait(&mut self, long: Duration) -> bool {
        let end = Instant::now() + long;
        let mut any = false;
        while self.apps.is_none() && let Ok(m) = self.got.recv_timeout(end.saturating_duration_since(Instant::now())) { match m { Msg::Apps(..) | Msg::Procs(..) | Msg::Choices(_) => { if let Msg::Apps(p, v) = m { if p == self.prefix { self.apps = Some(v); self.net = prefix::netns(&self.prefix); self.filter(); any = true; } } else if let Msg::Choices(c) = m { self.choices = c; } else if let Msg::Procs(p, v, r) = m { self.running = r; if p == self.prefix { self.on = procs::running(&v); self.procs = Some(v); } } } m => { self.tell.send(m).ok(); break; } } }
        any | self.icons.borrow_mut().wait(end.saturating_duration_since(Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn open() -> (Manager, Ui) { let u = Ui::new(qingqi::theme::load(), Waker::idle()); (Manager::new(&qingqi::theme::load(), Waker::idle(), Last::default(), None), u) }
    /// Takes what comes until it's this.
    fn until(m: &mut Manager, ui: &mut Ui, f: impl Fn(&Msg) -> bool) { loop { let x = m.got.recv_timeout(Duration::from_secs(20)).expect("nothing came"); let is = f(&x); m.take(x, ui); if is { return; } } }
    fn prefix(p: PathBuf) -> PathBuf { let c = p.join("pfx/drive_c"); std::fs::create_dir_all(c.join("Program Files/Sea")).unwrap(); std::fs::write(p.join("pfx/user.reg"), "").unwrap(); std::fs::write(c.join("Program Files/Sea/sea.exe"), "").unwrap(); p }
    fn ask(m: &mut Manager, p: &Path) { m.ask_to_delete(Deed::Prefix(Folder::at(p).unwrap()), p, ""); }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn tabs_over_the_bar_can_be_pressed() {
        use qingqi::el::Grip::{Covered, Free, No};
        let (s, ui) = open();
        let mut h = crate::ui::Host { ui, s };
        h.ui.k = 1.0;
        let mut p = Painter::new("sans-serif");
        for (layout, w) in [(":minimize,maximize,close", 1000.0), (":minimize,maximize,close", 560.0), ("close:", 560.0)] {
            h.ui.frame = Some(qingqi::bar::Bar::like(layout));
            h.s.dialog = None;
            let mut e = h.build(&mut p, w, 680.0);
            e.layout(&mut p, 1.0, [0.0, 0.0, w, 680.0]);
            let at = |e: &El, x: f32, y: f32| e.grip_at(x, y, &crate::ui::is_ground);
            let tabs = [0, 1, 2].map(|i| e.find(&|e| e.key == format!("page-{i}")).unwrap().rect);
            for r in tabs { assert_eq!([at(&e, r[0] + 2.0, r[1] + 2.0), at(&e, r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)], [No, No], "{layout} {w} {r:?}"); }
            let r = e.find(&|e| e.key == "bar-close").unwrap().rect;
            // Beside them, between them and above them the window can be held.
            assert_eq!([at(&e, r[0] + 16.0, r[1] + 16.0), at(&e, tabs[1][0] - 4.0, tabs[1][1] + 9.0), at(&e, w / 2.0, 4.0), at(&e, w / 2.0, 90.0)], [No, Free, Free, No], "{layout} {w}");
            // Under a dialog it's all covered, and only holds the window.
            h.s.dialog = Some(Dialog::Path(TextEdit::default()));
            let mut e = h.build(&mut p, w, 680.0);
            e.layout(&mut p, 1.0, [0.0, 0.0, w, 680.0]);
            assert_eq!([at(&e, w / 2.0, 4.0), at(&e, tabs[1][0] + 9.0, tabs[1][1] + 9.0)], [Covered, Covered]);
        }
    }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn what_is_deleted_is_what_was_asked_about() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let [a, b] = ["a", "b"].map(|n| prefix(root.join(n)));
        let (mut m, mut ui) = open();
        m.go(a.clone());
        ask(&mut m, &a);
        assert!(matches!(&m.dialog, Some(Dialog::Ask { body, .. }) if body.contains(&a.display().to_string())));
        // However it may come about that another one is shown now.
        m.go(b.clone());
        m.ok(&mut ui);
        until(&mut m, &mut ui, |x| matches!(x, Msg::Gone(_)));
        assert!(!a.exists() && b.join("pfx/user.reg").exists() && m.prefix == b);
        // Another one is at its place by now.
        ask(&mut m, &b);
        std::fs::rename(&b, root.join("c")).unwrap();
        prefix(b.clone());
        m.ok(&mut ui);
        assert!(matches!(m.dialog, Some(Dialog::Say { .. })) && !m.busy && b.join("pfx/user.reg").exists() && root.join("c/pfx/user.reg").exists());
        // The same for one program.
        let dir = |p: &Path| p.join("pfx/drive_c/Program Files/Sea");
        m.ask_to_delete(Deed::Folder(b.clone(), Folder::at(&dir(&b)).unwrap()), &dir(&b), "");
        m.go(root.join("c"));
        m.ok(&mut ui);
        until(&mut m, &mut ui, |x| matches!(x, Msg::Gone(_)));
        assert!(!dir(&b).exists() && dir(&root.join("c")).exists() && b.join("pfx/user.reg").exists());
    }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn a_prefix_that_is_gone_is_left_once_nothing_is_open() {
        let d = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|n| prefix(d.path().canonicalize().unwrap().join(n)));
        let (mut m, mut ui) = open();
        m.go(a.clone());
        ask(&mut m, &a);
        m.ok(&mut ui);
        m.show(Dialog::Path(TextEdit::new("/x")));
        until(&mut m, &mut ui, |x| matches!(x, Msg::Gone(_)));
        assert!(m.prefix == a && m.gone.is_some() && !m.busy);
        assert!(matches!(m.dialog, Some(Dialog::Path(_))));
        // Another one has been chosen before that.
        m.go(b.clone());
        assert!(!m.leave() && m.prefix == b && m.gone.is_none());
        (m.dialog, m.busy) = (None, false);
        ask(&mut m, &b);
        m.ok(&mut ui);
        until(&mut m, &mut ui, |x| matches!(x, Msg::Gone(_)));
        assert!(m.leave() && m.prefix == paths::real(&paths::default_prefix()));
    }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn what_goes_wrong_is_kept_until_somebody_hears_it() {
        // SAFETY: only asks.
        if unsafe { libc::geteuid() } == 0 { return; }
        let d = tempfile::tempdir().unwrap();
        let a = prefix(d.path().canonicalize().unwrap().join("a"));
        let (mut m, mut ui) = open();
        m.go(a.clone());
        ask(&mut m, &a);
        let set = |m| std::fs::set_permissions(a.join("pfx/drive_c/Program Files/Sea"), std::fs::Permissions::from_mode(m)).unwrap();
        set(0o500);
        m.ok(&mut ui);
        // The window is closed while it's still at it.
        let last = m.last.clone();
        drop(m);
        let v = std::mem::take(&mut *last.work.lock().unwrap());
        for h in v { h.join().unwrap(); }
        set(0o755);
        assert!(last.failed().is_some_and(|f| f.1.contains("Sea")) && last.failed().is_none() && a.join("pfx/user.reg").exists());
    }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn the_network_is_changed_one_at_a_time() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let (log, w) = (root.join("log"), root.join("w"));
        std::fs::write(&w, format!("#!/bin/sh\necho \"in $2 $4\" >> '{0}'; sleep 0.1; [ \"$4\" = on ] && echo netns=1 > \"$2/.shorin-proton-wrapper.conf\" || : > \"$2/.shorin-proton-wrapper.conf\"; echo \"out $2 $4\" >> '{0}'\n", log.display())).unwrap();
        std::fs::set_permissions(&w, std::fs::Permissions::from_mode(0o755)).unwrap();
        let [a, b] = ["a", "b"].map(|n| prefix(root.join(n)));
        let (mut m, mut ui) = open();
        m.wrapper = w;
        m.go(a.clone());
        for _ in 0..4 { m.turn_net(); }
        assert!(!m.net);
        m.turn_net();
        m.go(b.clone());
        assert!(!m.net);
        m.turn_net();
        m.go(a.clone());
        // It shows what's wanted all the while.
        assert!(m.net);
        while m.net_now.is_some() { m.take(Msg::Apps(a.clone(), vec![]), &mut ui); assert!(m.net); until(&mut m, &mut ui, |x| matches!(x, Msg::Net(_))); }
        assert!(m.net && prefix::netns(&a) && prefix::netns(&b));
        let (a, b) = (a.display(), b.display());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), format!("in {a} on\nout {a} on\nin {b} on\nout {b} on\n"));
        m.wrapper = "/none".into();
        m.turn_net();
        until(&mut m, &mut ui, |x| matches!(x, Msg::Net(_)));
        assert!(m.net && m.last.failed().is_some() && m.last.failed().is_none());
    }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn saved_by_the_name_the_launcher_looks_for() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let a = prefix(root.join("a"));
        std::fs::create_dir(root.join("games")).unwrap();
        std::fs::write(root.join("games/g.exe"), "").unwrap();
        std::os::unix::fs::symlink("games", root.join("disk")).unwrap();
        let (typed, own) = (root.join("disk/g.exe"), root.join("games/g.exe"));
        let mut c = Manager::fresh(&a, &typed.to_string_lossy(), "G");
        c.set("later", "1");
        c.write(&conf::file_for(&typed)).unwrap();
        assert_eq!(conf::of(&typed).unwrap().0, conf::file_for(&typed));
        let (mut m, mut ui) = open();
        m.go(a.clone());
        until(&mut m, &mut ui, |x| matches!(x, Msg::Apps(p, _) if *p == a));
        let id = m.apps.as_ref().unwrap()[0].id.clone();
        assert_eq!(id, paths::app_id(&a, &own));
        m.show(Dialog::Rename(id.clone(), TextEdit::new("H")));
        m.ok(&mut ui);
        assert_eq!(m.app(&id).unwrap().title, "H");
        until(&mut m, &mut ui, |x| matches!(x, Msg::Look));
        // What was read of the files before they're moved below isn't to come after that.
        until(&mut m, &mut ui, |x| matches!(x, Msg::Apps(p, _) if *p == a));
        let c = Conf::read(&conf::file_for(&own)).unwrap();
        assert_eq!((c.get("name"), c.get("exe"), c.get("later"), conf::file_for(&typed).exists()), ("H", &*own.to_string_lossy(), "1", false));
        // By an older name again, which the launcher doesn't know: it starts with them all the same.
        let c = Conf::read(&conf::file_for(&own)).unwrap();
        c.move_to(&conf::file_for(&typed), Some(&conf::file_for(&own))).unwrap();
        let (w, seen) = (root.join("w"), root.join("seen"));
        std::fs::write(&w, format!("#!/bin/sh\n[ -e '{}' ] && echo \"$3\" > '{}'\n", conf::file_for(&own).display(), seen.display())).unwrap();
        std::fs::set_permissions(&w, std::fs::Permissions::from_mode(0o755)).unwrap();
        m.wrapper = w;
        m.run(&typed, &a, "", &mut ui);
        let end = Instant::now() + Duration::from_secs(10);
        while std::fs::read_to_string(&seen).unwrap_or_default().is_empty() { assert!(Instant::now() < end); std::thread::sleep(Duration::from_millis(10)); }
        assert_eq!((std::fs::read_to_string(&seen).unwrap(), conf::file_for(&typed).exists(), conf::of(&own)), (format!("{}\n", typed.display()), false, Some((conf::file_for(&own), c.clone()))));
        // Nor does it start with a MangoHud that's gone.
        let mut hud = c.clone();
        hud.set("mangohud", "1");
        hud.write(&conf::file_for(&own)).unwrap();
        conf::settle(&typed, true).unwrap();
        assert_eq!(conf::of(&own).unwrap().1, hud);
        conf::settle(&typed, false).unwrap();
        assert_eq!(conf::of(&own).unwrap().1, c);
        // What can't start can be tried again.
        m.wrapper = "/none".into();
        m.go(root.join("none"));
        m.go(a.clone());
        until(&mut m, &mut ui, |x| matches!(x, Msg::Apps(p, _) if *p == a));
        m.run(&own, &a, "", &mut ui);
        assert_eq!(m.soon.len(), 1);
        until(&mut m, &mut ui, |x| matches!(x, Msg::Idle(_)));
        assert!(m.soon.is_empty() && m.last.failed().is_some_and(|f| f.1.contains("/none")));
        // The form stays open until it's saved, and is saved but once.
        let c = m.conf_of(m.app(&id).unwrap());
        let mut form = Box::new(Form::new(c));
        form.set_runners(vec![]);
        m.show(Dialog::Form { form, file: Some(conf::file_for(&own)), saving: false });
        m.ok(&mut ui);
        m.ok(&mut ui);
        assert!(matches!(m.dialog, Some(Dialog::Form { saving: true, .. })));
        until(&mut m, &mut ui, |x| matches!(x, Msg::Saved(_, Ok(()))));
        assert!(m.dialog.is_none() && conf::file_for(&own).exists());
        conf::forget_below(&root.join("disk"));
        assert!(conf::file_for(&own).exists());
        std::fs::remove_dir_all(root.join("games")).unwrap();
        conf::forget_below(&root.join("games"));
        assert!(!conf::file_for(&own).exists());
    }
    #[test]
    fn logs_are_plain_text_of_a_width() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("l");
        std::fs::write(&p, "a\x1b[31mred\x1b[0m\tb\r\n\x1b(B中文中文中文\n\n\x07\x1b]0;title\x07end\n\n").unwrap();
        let s = read_log(&p);
        assert_eq!(s, "ared    b\n中文中文中文\n\nend\n\n");
        assert_eq!(wrap(&s, 5), ["ared ", "   b", "中文", "中文", "中文", "", "end"]);
        std::fs::write(&p, "x".repeat(1 << 20) + "\nlast\n").unwrap();
        assert_eq!(read_log(&p), "last\n");
        assert_eq!(wrap("", 5), Vec::<String>::new());
    }
    #[test]
    fn programs_that_take_too_long_are_ended() {
        let c = |s: &str| { let mut c = Command::new("sh"); c.args(["-c", s]); c };
        assert_eq!(output(c("echo a"), Duration::from_secs(5)).as_deref(), Some("a\n"));
        assert_eq!((output(c("echo a; exit 3"), Duration::from_secs(5)), output(Command::new("/none"), Duration::from_secs(5))), (None, None));
        let from = Instant::now();
        assert_eq!(output(c("exec sleep 9"), Duration::from_millis(200)), None);
        assert!(from.elapsed() < Duration::from_secs(3));
    }
}
