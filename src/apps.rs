//! The programs of a prefix: its shortcuts, and what else has settings.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::path::{Path, PathBuf};

use crate::conf::{self, Conf, Saved};
use crate::lnk;
use crate::paths::{self, app_id, expand, has_ext, lower, mtime, name, real, stem};
use crate::prefix::{roots, users};

#[derive(Clone, PartialEq, Debug)]
pub struct App {
    pub id: String,
    /** The shortcut's or the program's file name. */ pub name: String, /** What it's called here. */ pub title: String,
    /** The shortcut, or the program itself. */ pub path: PathBuf, /** What a shortcut starts. */ pub target: Option<PathBuf>, args: String,
    pub missing: bool, pub uninstaller: bool, /** In seconds, or 0. */ pub used: f64,
    /** Its settings, and where they are. */ pub conf: Conf, pub file: Option<PathBuf>,
    /** Where it is, as Windows names it. */ pub place: String,
}
impl App {
    pub fn is_shortcut(&self) -> bool { self.target.is_some() || has_ext(&self.path, "lnk") }
    /// The prefix it runs in, which its settings may say is another one.
    pub fn prefix(&self, here: &Path) -> PathBuf { match self.conf.get("prefix") { "" => here.into(), p => expand(Path::new(p)) } }
    pub fn steam(&self) -> Option<&str> { Some(self.conf.get("steam_appid")).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) }
    fn new(prefix: &Path, path: PathBuf, title: String, target: Option<PathBuf>, args: String, conf: Conf, file: Option<PathBuf>) -> Self {
        let title: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let exe = target.as_deref().unwrap_or(&path);
        let name = stem(&path);
        let gone = ["unins", "卸载"];
        let uninstaller = [&name, &title, &stem(exe)].iter().any(|n| { let n = n.to_lowercase(); gone.iter().any(|w| n.contains(w)) });
        let mut a = App { id: app_id(prefix, &path), uninstaller, missing: !exe.exists(), used: mtime(&paths::logs().join(app_id(prefix, &path))), place: paths::shown(prefix, exe), name, title, target, args, conf, file, path };
        // Starting the program itself is using it, too.
        if let Some(t) = &a.target { a.used = a.used.max(mtime(&paths::logs().join(app_id(prefix, t)))); }
        a
    }
}

const GENERIC: [&str; 9] = ["app", "bootstrap", "client", "game", "launcher", "launcher_main", "main", "run", "start"];
const GENERIC_DIRS: [&str; 13] = ["bin", "build", "debug", "dist", "files", "release", "runtime", "runtimes", "win32", "win64", "x64", "x86", ""];
fn like_a_version(s: &str) -> bool { let s = s.replace(['_', '-'], "."); s.contains('.') && s.split('.').all(|p| p.bytes().all(|b| b.is_ascii_digit())) }
/// What a program is called: its file, or the folder it's in if that says nothing.
pub fn title_of(exe: &Path, prefix: &Path) -> String {
    let own = stem(exe);
    if !GENERIC.contains(&&*own.to_lowercase()) || !roots(prefix).iter().any(|r| exe.starts_with(real(r)) || exe.starts_with(r)) { return own; }
    for d in exe.ancestors().skip(1).map(name) {
        let l = d.to_lowercase();
        if ["program files", "program files (x86)", "drive_c", "pfx"].contains(&&*l) { break; }
        if !GENERIC_DIRS.contains(&&*l) && !like_a_version(&d) { return d; }
    }
    own
}

/// Where installers put shortcuts. Of two to the same program, the first found is the one that's listed.
pub fn shortcut_dirs(prefix: &Path) -> Vec<PathBuf> {
    let c = prefix.join("pfx/drive_c");
    let (u, menu) = (users(&c), "Microsoft/Windows/Start Menu/Programs");
    let mut v: Vec<PathBuf> = u.iter().map(|u| u.join("AppData/Roaming").join(menu)).collect();
    v.push(c.join("ProgramData").join(menu));
    v.extend(u.iter().map(|u| u.join("Desktop")));
    v.push(c.join("users/Public/Desktop"));
    v
}

/// What a scan was made from. When that has changed, so may have what it found.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Trace(Vec<(PathBuf, f64)>);
impl Trace {
    pub fn add(&mut self, p: &Path) { self.0.push((p.into(), mtime(p))); }
    pub fn changed(&self) -> bool { self.0.iter().any(|(p, t)| mtime(p) != *t) }
    pub fn paths(&self) -> impl Iterator<Item = &Path> { self.0.iter().map(|e| e.0.as_path()) }
}

/// How the user's language sorts names, Chinese ones by sound.
fn sort_key(s: &str) -> Vec<u8> {
    let s = s.to_lowercase();
    let Ok(c) = CString::new(s.clone()) else { return s.into() };
    // SAFETY: it's told how much room there is, and asked first how much it needs.
    unsafe {
        let n = libc::strxfrm(std::ptr::null_mut(), c.as_ptr(), 0);
        if n > s.len() * 40 + 1000 { return s.into(); }
        let mut b = vec![0u8; n + 1];
        libc::strxfrm(b.as_mut_ptr().cast(), c.as_ptr(), n + 1);
        b.truncate(n);
        b
    }
}
/// Has names sorted by the user's language.
pub fn use_language() { unsafe { libc::setlocale(libc::LC_COLLATE, c"".as_ptr()); } }

/// Those used last at the top, then the others by name, then what uninstalls something, and what's gone.
pub fn sort(v: &mut Vec<App>) {
    let mut keyed: Vec<(Vec<u8>, App)> = std::mem::take(v).into_iter().map(|a| (sort_key(&a.title), a)).collect();
    keyed.sort_by(|(m, a), (n, b)| (a.missing, a.uninstaller).cmp(&(b.missing, b.uninstaller)).then(b.used.total_cmp(&a.used)).then((!a.is_shortcut()).cmp(&!b.is_shortcut())).then_with(|| m.cmp(n)));
    v.extend(keyed.into_iter().map(|k| k.1));
}

pub fn scan(prefix: &Path) -> (Vec<App>, Trace) { scan_of(prefix, conf::all()) }
/// The programs of a prefix there are, of which these have settings. Those of others stay as they are: the disk they're on may be away.
fn scan_of(prefix: &Path, saved: Vec<Saved>) -> (Vec<App>, Trace) {
    let (mut trace, mut apps) = (Trace::default(), Vec::<App>::new());
    trace.add(&paths::associations());
    trace.add(&paths::logs());
    // They may be written anew without their folder noticing.
    for s in &saved { trace.add(&s.file); }
    let (mut seen, mut targets, mut places) = (HashSet::new(), HashSet::new(), HashMap::new());
    for dir in shortcut_dirs(prefix) {
        // What isn't there yet may come.
        trace.add(&dir);
        let mut found = vec![];
        let mut n = 0;
        paths::walk(&dir, &mut |p, is_dir| { if is_dir { trace.add(p); } else if has_ext(p, "lnk") { found.push(p.to_owned()); } n += 1; n < 20000 });
        found.sort_by_cached_key(|p| lower(p));
        for p in found {
            let own = real(&p);
            if !seen.insert(own.clone()) { continue; }
            trace.add(&p);
            let l = lnk::read(&p);
            let target = lnk::to_linux(prefix, &l.target);
            if let Some(t) = &target { targets.insert(real(t)); trace.add(t); }
            let file = conf::file_for(&p);
            let conf = saved.iter().find(|s| s.file == file).map(|s| s.conf.clone());
            // Installers put the same one on the desktop and in the start menu. It's listed once, as the one that has settings.
            let key = target.as_ref().map_or_else(|| own.to_string_lossy().into_owned(), |t| format!("{}\0{}", lower(t), l.args));
            let title = conf.as_ref().filter(|c| c.has("name")).map_or_else(|| stem(&p), |c| c.get("name").into());
            let app = App::new(prefix, p, title, target, l.args, conf.clone().unwrap_or_default(), conf.map(|_| file));
            match places.get(&key) {
                None => { places.insert(key, apps.len()); apps.push(app); }
                Some(&i) => {
                    let old: &mut App = &mut apps[i];
                    let used = old.used.max(app.used);
                    if app.file.is_some() && old.file.is_none() { *old = app; }
                    old.used = used;
                }
            }
        }
    }
    for s in saved {
        if s.prefix != prefix { continue; }
        trace.add(&s.exe);
        let exe = real(&s.exe);
        if !exe.exists() || targets.contains(&exe) || !seen.insert(exe) { continue; }
        let title = if s.conf.has("name") { s.conf.get("name").into() } else { title_of(&s.exe, prefix) };
        apps.push(App::new(prefix, s.exe, title, None, String::new(), s.conf, Some(s.file)));
    }
    for a in &apps { trace.add(&paths::logs().join(&a.id)); }
    sort(&mut apps);
    (apps, trace)
}

/// Every settings file of an app: its own, its program's, and those of the same program by another way to it.
pub fn files_of(prefix: &Path, a: &App) -> Vec<PathBuf> {
    let own: Vec<&Path> = std::iter::once(&*a.path).chain(a.target.as_deref()).collect();
    let mut v: Vec<PathBuf> = a.file.iter().cloned().chain(own.iter().map(|p| conf::file_for(p))).collect();
    let own: Vec<PathBuf> = own.into_iter().map(real).collect();
    v.extend(conf::all().into_iter().filter(|s| s.prefix == prefix && own.contains(&real(&s.exe))).map(|s| s.file));
    v.sort();
    v.dedup();
    v
}

/// Notes that it was started now, as the launcher does a moment later, so that it's at the top at once.
pub fn started(prefix: &Path, path: &Path) {
    let dir = paths::logs().join(app_id(prefix, path));
    if std::fs::create_dir_all(&dir).is_ok() && let Ok(d) = std::fs::File::open(&dir) { d.set_modified(std::time::SystemTime::now()).ok(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn saved(d: &Path, exe: &Path, prefix: &Path, more: &str) -> Saved {
        let file = d.join(paths::name(&conf::file_for(exe)));
        std::fs::write(&file, format!("exe={}\nprefix={}\n{more}", exe.display(), prefix.display())).unwrap();
        Saved { exe: exe.into(), prefix: prefix.into(), conf: Conf::read(&file).unwrap(), file }
    }
    #[test]
    fn settings_of_what_isnt_there_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let (p, set) = (d.path().canonicalize().unwrap().join("p"), d.path().join("set"));
        let c = p.join("pfx/drive_c");
        // A disk that belongs there and isn't, a folder whose name can't be written down, a program that's gone, and one elsewhere.
        for n in ["Games/disk", "here"] { std::fs::create_dir_all(c.join(n)).unwrap(); }
        std::fs::create_dir(&set).unwrap();
        std::fs::write(c.join("here/a.exe"), "").unwrap();
        let v = || [c.join("Games/disk/Star/star.exe"), c.join("Games/\u{fffd}/b.exe"), c.join("here/gone.exe"), "/nowhere/c.exe".into(), c.join("here/a.exe")].iter().map(|e| saved(&set, e, &p, "")).collect();
        let (apps, _) = scan_of(&p, v());
        assert_eq!(apps.iter().map(|a| &*a.name).collect::<Vec<_>>(), ["a"]);
        assert_eq!(std::fs::read_dir(&set).unwrap().count(), 5);
        std::fs::create_dir(c.join("Games/disk/Star")).unwrap();
        std::fs::write(c.join("Games/disk/Star/star.exe"), "").unwrap();
        assert_eq!(scan_of(&p, v()).0.len(), 2);
    }
    #[test]
    fn programs_with_names_that_say_nothing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap();
        let c = p.join("pfx/drive_c/Program Files");
        std::fs::create_dir_all(&c).unwrap();
        let t = |s: &str| title_of(&c.join(s), &p);
        assert_eq!([t("Sea/launcher.exe"), t("Sea/1.2.3/bin/Game.exe"), t("Sea/sea.exe"), t("launcher.exe")], ["Sea", "Sea", "sea", "launcher"]);
        assert_eq!(title_of(Path::new("/games/Sea/launcher.exe"), &p), "launcher");
    }
}
