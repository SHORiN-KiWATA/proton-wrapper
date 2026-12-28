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
    #[cfg(test)]
    pub fn of(prefix: &Path, path: &Path) -> Self { App::new(prefix, [path, &real(path), &real(path)], stem(path), None, String::new(), Conf::default(), None) }
    /// `at` is where it was found, where that really is, and where what it starts really is.
    fn new(prefix: &Path, at: [&Path; 3], title: String, target: Option<PathBuf>, args: String, conf: Conf, file: Option<PathBuf>) -> Self {
        let title: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let path = at[0].to_owned();
        let exe = target.as_deref().unwrap_or(&path);
        let name = stem(&path);
        let gone = ["unins", "卸载"];
        let uninstaller = [&name, &title, &stem(exe)].iter().any(|n| { let n = n.to_lowercase(); gone.iter().any(|w| n.contains(w)) });
        let id = app_id(prefix, at[1]);
        let mut a = App { uninstaller, missing: !exe.exists(), used: used(prefix, &path, at[1]), id, place: paths::shown(prefix, exe), name, title, target, args, conf, file, path };
        // Starting the program itself is using it, too.
        if let Some(t) = &a.target { a.used = a.used.max(used(prefix, t, at[2])); }
        a
    }
}

/// What the launcher knows it by, which looks where links lead first.
pub fn id_of(prefix: &Path, path: &Path) -> String { app_id(prefix, &real(path)) }
/// When it last ran. It once went by its path as it was found.
fn used(prefix: &Path, path: &Path, real: &Path) -> f64 { let at = |p: &Path| mtime(&paths::logs().join(app_id(prefix, p))); let t = at(real); if real == path { t } else { t.max(at(path)) } }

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
    // There may be two for one program: what somebody has set counts, then what the launcher reads.
    let rank = |s: &Saved, exe: &Path| (s.conf.get("source") == "auto", paths::name(&s.file) != paths::name(&conf::file_for(exe)));
    // They may be written anew without their folder noticing.
    for s in &saved { trace.add(&s.file); }
    let by_name: HashMap<_, usize> = saved.iter().enumerate().filter_map(|(i, s)| Some((s.file.file_name()?.to_owned(), i))).collect();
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
            let starts = target.as_deref().map_or_else(|| own.clone(), real);
            if let Some(t) = &target { targets.insert(starts.clone()); trace.add(t); }
            let set = [&own, &p].into_iter().filter_map(|p| Some(&saved[*by_name.get(conf::file_for(p).file_name()?)?])).min_by_key(|s| rank(s, &own));
            // Installers put the same one on the desktop and in the start menu. It's listed once, as the one that has settings.
            let key = target.as_ref().map_or_else(|| own.to_string_lossy().into_owned(), |t| format!("{}\0{}", lower(t), l.args));
            let title = set.filter(|s| s.conf.has("name")).map_or_else(|| stem(&p), |s| s.conf.get("name").into());
            let app = App::new(prefix, [&p, &own, &starts], title, target, l.args, set.map(|s| s.conf.clone()).unwrap_or_default(), set.map(|s| s.file.clone()));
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
    let mut own: Vec<(PathBuf, Saved)> = saved.into_iter().filter(|s| s.prefix == prefix).map(|s| (real(&s.exe), s)).collect();
    let mut best: HashMap<PathBuf, (bool, bool)> = HashMap::new();
    for (exe, s) in &own { let r = rank(s, exe); best.entry(exe.clone()).and_modify(|b| *b = r.min(*b)).or_insert(r); }
    own.retain(|(exe, s)| { trace.add(&s.exe); best[exe] == rank(s, exe) });
    for (exe, s) in own {
        if !exe.exists() || targets.contains(&exe) || !seen.insert(exe.clone()) { continue; }
        let title = if s.conf.has("name") { s.conf.get("name").into() } else { title_of(&s.exe, prefix) };
        apps.push(App::new(prefix, [&s.exe, &exe, &exe], title, None, String::new(), s.conf, Some(s.file)));
    }
    for a in &apps { trace.add(&paths::logs().join(&a.id)); }
    sort(&mut apps);
    (apps, trace)
}

/// Every settings file of an app: its own, its program's, and those of the same program by another way to it.
pub fn files_of(prefix: &Path, a: &App) -> Vec<PathBuf> { files_of_these(prefix, a, conf::all()) }
fn files_of_these(prefix: &Path, a: &App, all: Vec<Saved>) -> Vec<PathBuf> {
    let own: Vec<&Path> = std::iter::once(&*a.path).chain(a.target.as_deref()).collect();
    let mut v: Vec<PathBuf> = a.file.iter().cloned().chain(own.iter().flat_map(|p| [conf::file_for(p), conf::file_for(&real(p))])).collect();
    let own: Vec<PathBuf> = own.into_iter().map(real).collect();
    v.extend(all.into_iter().filter(|s| s.prefix == prefix && own.contains(&real(&s.exe))).map(|s| s.file));
    v.sort();
    v.dedup();
    v
}

/// Notes that it was started now, as the launcher does a moment later, so that it's at the top at once.
pub fn started(prefix: &Path, path: &Path) {
    let dir = paths::logs().join(id_of(prefix, path));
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
    fn known_by_where_links_lead() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let (p, set, desk) = (root.join("p"), root.join("set"), root.join("p/pfx/drive_c/users/me/Desktop"));
        for n in [&set, desk.parent().unwrap(), &root.join("desk"), &root.join("games")] { std::fs::create_dir_all(n).unwrap(); }
        for f in ["desk/s.lnk", "games/g.exe"] { std::fs::write(root.join(f), "").unwrap(); }
        symlink(root.join("desk"), &desk).unwrap();
        symlink("games", root.join("disk")).unwrap();
        let find = |v: Vec<Saved>, n: &str| scan_of(&p, v).0.into_iter().find(|a| a.name == n).unwrap();
        // The launcher's name for them, whichever way they were found.
        let (lnk, exe) = (root.join("desk/s.lnk"), root.join("games/g.exe"));
        assert_eq!(find(vec![], "s").id, app_id(&p, &lnk));
        let old = |n: &str| [saved(&set, &desk.join("s.lnk"), &p, n), saved(&set, &root.join("disk/g.exe"), &p, n)];
        for a in [find(old("name=A\nsource=configured").into(), "s"), find(old("name=A\nsource=configured").into(), "g")] {
            assert_eq!((&*a.title, a.id == app_id(&p, &real(&a.path)), a.file.is_some()), ("A", true, true));
        }
        // What somebody has set comes before what the launcher only noted, whatever that's called, and what it reads itself before older names.
        let new = |n: &str| [saved(&set, &lnk, &p, n), saved(&set, &exe, &p, n)];
        for n in ["s", "g"] {
            let both = |a: &str, b: &str| find(new(a).into_iter().chain(old(b)).collect(), n).title;
            assert_eq!(both("name=B\nsource=auto", "name=A\nsource=configured"), "A");
            assert_eq!(both("name=B\nsource=configured", "name=A\nsource=configured"), "B");
            let a = find(new("name=B").into_iter().chain(old("name=A")).collect(), n);
            assert_eq!(files_of_these(&p, &a, new("").into_iter().chain(old("")).collect()).iter().filter(|f| f.starts_with(&set)).count(), 2);
        }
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
