//! The folders programs are installed in, and the programs inside.

use std::path::{Path, PathBuf};

use crate::apps::{App, Trace};
use crate::paths::{self, has_ext, lower, mtime, name, real, stem};
use crate::prefix::roots;
use crate::text::t;

#[derive(Clone, PartialEq, Debug)]
pub struct Dir { pub path: PathBuf, pub name: String, pub detail: String, linked: usize, changed: f64 }
#[derive(Clone, PartialEq, Debug)]
pub struct Exe { pub path: PathBuf, pub name: String, pub detail: String, score: i32 }

const NOT: [&str; 25] = [
    "$recycle.bin", "common files", "desktop", "directx", "drivers", "installer", "microsoft", "microsoft shared", "package cache", "packages", "programdata", "redist", "redistributable", "temp", "tmp", "vc", "vcredist", "windows",
    "internet explorer", "microsoft.net", "modifiablewindowsapps", "windows mail", "steam", "windows media player", "windows nt",
];
fn is_ignored(dir: &str) -> bool { let l = dir.trim().to_lowercase(); l.is_empty() || NOT.contains(&&*l) || l.starts_with("windows ") || ["redist", "webview", "crashreport", "uninstall"].iter().any(|w| l.contains(w)) }
/// Programs that serve others.
fn is_minor(exe: &Path) -> bool { let l = stem(exe).to_lowercase().replace(['-', ' '], "_"); ["7z", "cefsubprocess", "crash", "dxsetup", "helper", "install", "patch", "qtwebengineprocess", "redist", "repair", "report", "service", "setup", "unins", "update"].iter().any(|w| l.contains(w)) }
fn plain(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }

fn all_roots(prefix: &Path) -> Vec<PathBuf> { let mut v = roots(prefix); v.push(prefix.join("pfx/drive_c/ProgramData")); v }

/// The programs in a folder, at most `most`, and the folders they were looked for in.
fn find(dir: &Path, most: usize, mut into: impl FnMut(&Path)) -> Vec<PathBuf> {
    let (mut v, mut n) = (vec![], 0);
    paths::walk(dir, &mut |p, is_dir| { if is_dir { into(p); } else if has_ext(p, "exe") && p.is_file() { v.push(p.to_owned()); } n += 1; v.len() < most && n < 200_000 });
    v
}

/// The programs in a folder, those one would want to start first.
pub fn exes(dir: &Path) -> Vec<Exe> {
    let own = plain(&name(dir));
    let mut v: Vec<Exe> = find(dir, 300, |_| ()).into_iter().map(|p| {
        let (s, up, size) = (plain(&stem(&p)), p.parent().unwrap_or(dir), p.metadata().map_or(0, |m| m.len()));
        let mut score = 0;
        if !s.is_empty() && !own.is_empty() && (own.contains(&s) || s.contains(&own)) { score += 80; }
        if up == dir { score += 35; }
        if ["bin", "game", "games", "launcher", "client"].contains(&&*name(up).to_lowercase()) { score += 12; }
        if size >= 1 << 20 { score += 10; }
        if is_minor(&p) { score -= 100; }
        let at = match up.strip_prefix(dir) { Ok(r) if r.as_os_str().is_empty() => t("根目录", "root").to_owned(), Ok(r) => r.display().to_string(), Err(_) => up.display().to_string() };
        Exe { name: name(&p), detail: format!("{at} · {}", bytes(size)), path: p, score }
    }).collect();
    v.sort_by_cached_key(|e| (-e.score, lower(&e.path)));
    v
}
fn bytes(n: u64) -> String { if n >= 1 << 20 { format!("{:.1} MB", n as f64 / 1048576.0) } else if n >= 1024 { format!("{:.0} KB", n as f64 / 1024.0) } else { format!("{n} B") } }

pub fn scan(prefix: &Path, apps: &[App]) -> (Vec<Dir>, Trace) {
    let (mut out, mut trace) = (Vec::<Dir>::new(), Trace::default());
    let used: Vec<Vec<PathBuf>> = apps.iter().map(|a| std::iter::once(&*a.path).chain(a.target.as_deref()).map(real).collect()).collect();
    let mut seen = vec![];
    for root in all_roots(prefix) {
        trace.add(&root);
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let path = real(&e.path());
            if !path.is_dir() || is_ignored(&name(&path)) || seen.contains(&path) { continue; }
            seen.push(path.clone());
            trace.add(&path);
            // Files come and go all the time further down.
            let count = find(&path, 120, |d| if d.strip_prefix(&path).is_ok_and(|r| r.components().count() < 3) { trace.add(d) }).len();
            let linked = used.iter().filter(|p| p.iter().any(|p| p.starts_with(&path))).count();
            if count == 0 && linked == 0 { continue; }
            let n = if crate::text::zh() { format!("{count} 个 exe · 已关联应用 {linked} 个") } else { format!("{count} exe files · {linked} linked apps") };
            out.push(Dir { name: name(&path), detail: format!("{} · {n}", paths::shown(prefix, &path)), changed: mtime(&path), linked, path });
        }
    }
    out.sort_by(|a, b| b.linked.cmp(&a.linked).then(b.changed.total_cmp(&a.changed)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    (out, trace)
}

/// Whether deleting it deletes one installed program and nothing else.
pub fn may_delete(prefix: &Path, dir: &Path) -> bool {
    if dir.is_symlink() || !dir.is_dir() { return false; }
    let dir = real(dir);
    // It has to be inside of one of the places, and have none of them inside.
    let roots: Vec<PathBuf> = all_roots(prefix).iter().map(|r| real(r)).collect();
    roots.iter().any(|r| dir != *r && dir.starts_with(r)) && !roots.iter().chain([&real(prefix)]).any(|r| r.starts_with(&dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_programs() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap();
        let c = p.join("pfx/drive_c");
        for f in ["Program Files/Sea/bin/Sea.exe", "Program Files/Sea/UNINS000.EXE", "Program Files/Sea/tool.exe", "Program Files/Windows NT/a.exe", "Program Files/Empty/x.txt", "users/me/AppData/Local/Tiny/a.exe", "users/me/AppData/Local/Temp/b.exe", "windows/x.exe"] {
            std::fs::create_dir_all(c.join(f).parent().unwrap()).unwrap();
            std::fs::write(c.join(f), "x").unwrap();
        }
        let (v, trace) = scan(&p, &[]);
        let mut names: Vec<&str> = v.iter().map(|d| &*d.name).collect();
        names.sort();
        assert_eq!(names, ["Sea", "Tiny"]);
        assert!(!trace.changed() && v.iter().any(|d| d.detail.starts_with("C:\\Program Files\\Sea · 3 ")));
        assert_eq!(exes(&c.join("Program Files/Sea")).iter().map(|e| &*e.name).collect::<Vec<_>>(), ["Sea.exe", "tool.exe", "UNINS000.EXE"]);
        let may = |s: &str| may_delete(&p, &c.join(s));
        assert!(may("Program Files/Sea") && may("Program Files/Sea/bin") && may("users/me/AppData/Local/Tiny"));
        for s in ["Program Files", "", "users", "users/me", "users/me/AppData", "users/me/AppData/Local", "windows", "Program Files/None", "Program Files/Sea/tool.exe", "ProgramData", ".."] { assert!(!may(s), "{s}"); }
        std::os::unix::fs::symlink("/", c.join("Program Files/Root")).unwrap();
        assert!(!may("Program Files/Root") && !may("Program Files/Root/usr"));
        std::fs::write(c.join("Program Files/new.txt"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(c.join("Program Files/new2.txt"), "").unwrap();
        assert!(trace.changed());
    }
}
