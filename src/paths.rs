//! Where things are, and paths as Linux and Windows write them.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{SystemTime, UNIX_EPOCH};

use qingqi::{cache_dir, data_dir, find_program, home, is_executable};

use crate::hash::sha256;

fn own() -> PathBuf { cache_dir().join("shorin-proton-wrapper") }
pub fn associations() -> PathBuf { own().join("associations") }
pub fn icon_cache() -> PathBuf { own().join("icons") }
pub fn logs() -> PathBuf { own().join("logs") }
pub fn exported_icons() -> PathBuf { data_dir().join("icons/shorin-proton-wrapper/apps") }
pub fn exported_apps() -> PathBuf { data_dir().join("applications/shorin-proton-wrapper") }
pub fn default_prefix() -> PathBuf {
    let Some(p) = std::env::var_os("PROTON_PREFIX").filter(|p| !p.is_empty()) else { return home().join(".proton") };
    // Earlier launchers made a folder called ~, and what is there stays in use.
    let old = home().join(&p);
    if Path::new(&p).starts_with("~") && p != "~" && old.symlink_metadata().is_ok() { old } else { expand(Path::new(&p)) }
}

/// The launcher: the one beside this program, or whichever is found.
pub fn wrapper() -> PathBuf {
    if let Some(p) = std::env::var_os("SHORIN_PROTON_WRAPPER").filter(|p| !p.is_empty()) { return p.into(); }
    let name = "shorin-proton-wrapper";
    std::env::current_exe().ok().map(|p| p.with_file_name(name)).filter(|p| is_executable(p)).unwrap_or_else(|| name.into())
}

/// What starts programs with it: this program, which shows how far the preparations are. It's the launcher itself if one of the two isn't there.
pub fn starter(wrapper: &Path) -> Command {
    let there = is_executable(wrapper) || wrapper.components().count() == 1 && find_program(&wrapper.to_string_lossy()).is_some();
    match std::env::current_exe().ok().map(|p| p.with_file_name("shorin-proton-wrapper-manager")).filter(|p| there && is_executable(p)) {
        Some(p) => { let mut c = Command::new(p); c.arg("--run"); c }
        None => Command::new(wrapper),
    }
}

/// With the home folder for a leading `~`, and from the root.
pub fn expand(p: &Path) -> PathBuf {
    let mut c = p.components();
    let p = if c.next() == Some(Component::Normal(OsStr::new("~"))) { home().join(c.as_path()) } else { p.into() };
    std::path::absolute(&p).unwrap_or(p)
}

/// Where a path really leads, through every link, whether there's anything there or not.
pub fn real(p: &Path) -> PathBuf {
    let p = expand(p);
    if let Ok(c) = p.canonicalize() { return c; }
    let parts = |p: &Path| p.components().rev().filter_map(|c| match c { Component::Normal(n) => Some(n.to_owned()), Component::ParentDir => Some("..".into()), _ => None }).collect::<Vec<OsString>>();
    let (mut todo, mut out, mut links) = (parts(&p), PathBuf::from("/"), 0);
    while let Some(c) = todo.pop() {
        if c == ".." { out.pop(); continue; }
        let q = out.join(&c);
        match q.read_link() {
            Ok(t) if links < 40 => { links += 1; if t.is_absolute() { out = "/".into(); } todo.extend(parts(&t)); }
            _ => out = q,
        }
    }
    out
}

/// The path in lower case, for comparing and sorting as Windows would.
pub fn lower(p: &Path) -> String { p.to_string_lossy().to_lowercase() }
pub fn stem(p: &Path) -> String { p.file_stem().unwrap_or_default().to_string_lossy().into_owned() }
pub fn name(p: &Path) -> String { p.file_name().unwrap_or_default().to_string_lossy().into_owned() }
pub fn has_ext(p: &Path, ext: &str) -> bool { p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) }

/// When something was last changed, in seconds. 0 if it isn't there.
pub fn mtime(p: &Path) -> f64 { p.metadata().and_then(|m| m.modified()).map_or(0.0, seconds) }
pub fn seconds(t: SystemTime) -> f64 { t.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) }

/// A path as people read it: with `~`, unless it's shown the way Windows names it.
pub fn short(p: &Path) -> String {
    match p.strip_prefix(home()) { Ok(r) if home() != Path::new("/") && !r.as_os_str().is_empty() => format!("~/{}", r.display()), _ => p.display().to_string() }
}
/// As Windows names it when it's on the prefix's drive C.
pub fn shown(prefix: &Path, p: &Path) -> String {
    let p = expand(p);
    match p.strip_prefix(prefix.join("pfx/drive_c")) { Ok(r) => format!("C:\\{}", r.to_string_lossy().replace('/', "\\")), Err(_) => short(&p) }
}

/// The number the launcher and we know a program of a prefix by.
pub fn app_id(prefix: &Path, path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    sha256(&[prefix.as_os_str().as_bytes(), b"\0", path.as_os_str().as_bytes()].concat())[..10].into()
}
/// A program's newest log.
pub fn log_of(id: &str) -> Option<PathBuf> {
    let dir = logs().join(id);
    let latest = dir.join("latest.log");
    if latest.is_file() { return Some(latest); }
    let logs = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| has_ext(p, "log") && p.is_file());
    logs.max_by(|a, b| mtime(a).total_cmp(&mtime(b)))
}

/// A name that can be a file's.
pub fn safe_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_alphanumeric() || ".-_".contains(c) { c } else if c.is_whitespace() { '-' } else { '_' }).collect();
    // Longer ones are refused by most disks, and something is still added.
    let mut end = s.len().min(180);
    while !s.is_char_boundary(end) { end -= 1; }
    let s = s[..end].trim_matches(['-', '.', '_']);
    if s.is_empty() { "windows-app".into() } else { s.into() }
}

/// Everything below a folder, not following links to other folders. `f` says whether to go on.
pub fn walk(dir: &Path, f: &mut impl FnMut(&Path, bool) -> bool) -> bool { walk_to(dir, f, 0) }
fn walk_to(dir: &Path, f: &mut impl FnMut(&Path, bool) -> bool, depth: u32) -> bool {
    if depth > 40 { return true; }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, is_dir) = (e.path(), e.file_type().is_ok_and(|t| t.is_dir()));
        if !f(&p, is_dir) || is_dir && !walk_to(&p, f, depth + 1) { return false; }
    }
    true
}

/// Writes a file whole or not at all.
pub fn write(p: &Path, data: &[u8]) -> std::io::Result<()> { put(p, data, false) }
/// The same, and it's on the disk before it takes the place of what was there, so that not even a power cut leaves neither.
pub fn write_safely(p: &Path, data: &[u8]) -> std::io::Result<()> { put(p, data, true) }
fn put(p: &Path, data: &[u8], safely: bool) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; }
    // What a link leads to is written, and not the link replaced.
    let to = p.canonicalize().unwrap_or_else(|_| p.into());
    let new = to.with_file_name(format!(".{}.{}.{}", sha256(name(&to).as_bytes()).split_at(12).0, std::process::id(), NEXT.fetch_add(1, Relaxed)));
    let r = File::create(&new).and_then(|mut f| { f.write_all(data)?; if safely { f.sync_all()?; } Ok(()) }).and_then(|()| { if let Ok(m) = to.metadata() { std::fs::set_permissions(&new, m.permissions())?; } std::fs::rename(&new, &to) });
    if r.is_err() { std::fs::remove_file(&new).ok(); }
    r
}

/// Deletes a file, which may well be gone already.
pub fn delete(p: &Path) -> std::io::Result<()> { std::fs::remove_file(p).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) }
/// Opens a file to read, if it is one: a pipe with its name would never end, or never even begin.
pub fn open(p: &Path) -> Option<File> { File::options().read(true).custom_flags(libc::O_NONBLOCK).open(p).ok().filter(|f| f.metadata().is_ok_and(|m| m.is_file())) }
/// At most this much of a file.
pub fn read(p: &Path, most: u64) -> Option<Vec<u8>> { let mut b = vec![]; open(p)?.take(most).read_to_end(&mut b).ok()?; Some(b) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn only_files_are_read() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a");
        std::fs::write(&p, "abc").unwrap();
        assert_eq!((read(&p, 9).as_deref(), read(&p, 2).as_deref()), (Some(&b"abc"[..]), Some(&b"ab"[..])));
        std::fs::remove_file(&p).unwrap();
        let name = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a path of our own.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        symlink("/dev/zero", d.path().join("b")).unwrap();
        for p in [&p, &d.path().join("b"), &d.path().join("c"), d.path()] { assert_eq!(read(p, 9), None); }
    }

    #[test]
    fn links_are_followed_to_where_nothing_is() {
        let d = tempfile::tempdir().unwrap();
        let d = d.path().canonicalize().unwrap();
        std::fs::create_dir(d.join("a")).unwrap();
        symlink("a", d.join("b")).unwrap();
        symlink("gone/x", d.join("c")).unwrap();
        symlink("loop", d.join("loop")).unwrap();
        assert_eq!(real(&d.join("b/no/../y.exe")), d.join("a/y.exe"));
        assert_eq!(real(&d.join("c/z")), d.join("gone/x/z"));
        assert!(real(&d.join("loop/z")).starts_with(&d));
        assert_eq!(real(Path::new("/no/such/../thing")), Path::new("/no/thing"));
    }
    #[test]
    fn names_for_files() {
        assert_eq!(["极速 弯道", "a/b:c", "..", "", " - ", "x\ny%", "🎮 Game"].map(safe_name), ["极速-弯道", "a_b_c", "windows-app", "windows-app", "windows-app", "x-y", "Game"]);
        assert!(safe_name(&"长".repeat(400)).len() <= 180);
    }
    #[test]
    fn as_windows_names_it() {
        let p = Path::new("/p");
        assert_eq!(shown(p, Path::new("/p/pfx/drive_c/Program Files/a.exe")), "C:\\Program Files\\a.exe");
        assert_eq!(shown(p, Path::new("/games/a.exe")), "/games/a.exe");
    }
    #[test]
    fn a_failed_write_leaves_what_was_there() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("new/x.conf");
        write(&p, b"one").unwrap();
        write_safely(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert!(write(&d.path().join("new/x.conf/y"), b"").is_err());
        assert_eq!(std::fs::read_dir(d.path().join("new")).unwrap().count(), 1);
        // Two at once don't get in each other's way.
        let (a, b) = ("a".repeat(1 << 16), "b".repeat(1 << 16));
        std::thread::scope(|s| for t in [&a, &b] { let p = &p; s.spawn(move || for _ in 0..50 { write(p, t.as_bytes()).unwrap(); }); });
        assert!([a, b].contains(&std::fs::read_to_string(&p).unwrap()));
        assert_eq!(std::fs::read_dir(d.path().join("new")).unwrap().count(), 1);
    }
}
