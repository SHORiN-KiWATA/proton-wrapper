//! Deletes a folder with everything in it, but nothing that only shows up there from somewhere else.

use std::ffi::{CStr, CString, OsStr};
use std::io::{self, Error};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::text::zh;

/// A folder as it was when somebody was asked about it: where, and which one.
#[derive(Clone, PartialEq, Debug)]
pub struct Folder { pub path: PathBuf, id: (u64, u64) }
impl Folder {
    /// None if there's no folder, or only a link to one.
    pub fn at(path: &Path) -> Option<Self> { let m = path.symlink_metadata().ok().filter(|m| m.is_dir())?; Some(Folder { path: path.into(), id: (m.dev(), m.ino()) }) }
    /// Why it can't be deleted, as far as that's known at once.
    pub fn hindrance(&self) -> Option<String> {
        if Folder::at(&self.path).as_ref() != Some(self) { return Some(changed(&self.path)); }
        match self.path.canonicalize().and_then(|p| Ok(mounted(&std::fs::read("/proc/self/mountinfo")?, &p))) {
            Ok(None) => None,
            Ok(Some(p)) => Some(mount_point(&p)),
            Err(e) => Some(why(&self.path, &e)),
        }
    }
}
fn changed(p: &Path) -> String { if zh() { format!("{} 已不是原来的目录", p.display()) } else { format!("{} isn't the same folder any more", p.display()) } }
fn mount_point(p: &Path) -> String { if zh() { format!("{} 是挂载点，请先卸载", p.display()) } else { format!("Something is mounted on {}. Unmount it first", p.display()) } }
/// An error, and the path it's about.
fn why(p: &Path, e: &Error) -> String { if e.raw_os_error() == Some(libc::EXDEV) { mount_point(p) } else { format!("{}\n{e}", p.display()) } }

/// The first place at or below a folder where something is mounted. Odd letters are written as `\040` there.
fn mounted(all: &[u8], dir: &Path) -> Option<PathBuf> {
    let plain = |b: &[u8]| {
        let (mut out, mut i) = (vec![], 0);
        while i < b.len() {
            let n = b.get(i + 1..i + 4).filter(|n| b[i] == b'\\' && n.iter().all(|d| (b'0'..=b'7').contains(d))).map(|n| n.iter().fold(0u32, |a, d| a * 8 + (d - b'0') as u32));
            if let Some(n) = n { out.push(n as u8); i += 4; } else { out.push(b[i]); i += 1; }
        }
        PathBuf::from(OsStr::from_bytes(&out))
    };
    all.split(|c| *c == b'\n').filter_map(|l| l.split(|c| *c == b' ').nth(4)).map(plain).find(|p| p.starts_with(dir))
}

/// Opens a folder in an open one, unless it's a link or something is mounted there, however lately and from whichever disk. A subvolume of btrfs is a folder like any other.
fn open(dir: RawFd, name: &CStr) -> io::Result<OwnedFd> {
    // SAFETY: nothing but zeroes is a valid question, and what comes back is a new descriptor or none.
    unsafe {
        let mut how: libc::open_how = std::mem::zeroed();
        how.flags = (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) as u64;
        how.resolve = libc::RESOLVE_NO_XDEV;
        let fd = libc::syscall(libc::SYS_openat2, dir, name.as_ptr(), &how, size_of::<libc::open_how>()) as RawFd;
        if fd < 0 { Err(Error::last_os_error()) } else { Ok(OwnedFd::from_raw_fd(fd)) }
    }
}
/// Whether what's in an open folder may be taken out of it.
fn may_change(dir: RawFd) -> io::Result<()> {
    // SAFETY: only asks.
    if unsafe { libc::faccessat(dir, c".".as_ptr(), libc::W_OK | libc::X_OK, 0) } == 0 { Ok(()) } else { Err(Error::last_os_error()) }
}
fn unlink(dir: RawFd, name: &CStr, is_dir: bool) -> io::Result<()> {
    // SAFETY: a name in an open folder.
    if unsafe { libc::unlinkat(dir, name.as_ptr(), if is_dir { libc::AT_REMOVEDIR } else { 0 }) } == 0 { Ok(()) } else { Err(Error::last_os_error()) }
}
fn id(fd: &OwnedFd) -> Option<(u64, u64)> {
    // SAFETY: filled in if it says so.
    unsafe { let mut s: libc::stat = std::mem::zeroed(); (libc::fstat(fd.as_raw_fd(), &mut s) == 0).then_some((s.st_dev as u64, s.st_ino as u64)) }
}
/// What's in an open folder, and whether each is a folder.
fn inside(fd: &OwnedFd) -> io::Result<Vec<(CString, bool)>> {
    let mut out = vec![];
    // SAFETY: the list has a descriptor of its own, which goes with it, and each name is copied before the next is asked for.
    unsafe {
        let own = libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
        if own < 0 { return Err(Error::last_os_error()); }
        let d = libc::fdopendir(own);
        if d.is_null() { let e = Error::last_os_error(); libc::close(own); return Err(e); }
        // Both read from one place, where somebody may have been before.
        libc::rewinddir(d);
        let r = loop {
            *libc::__errno_location() = 0;
            let e = libc::readdir(d);
            if e.is_null() { let e = Error::last_os_error(); break if e.raw_os_error() == Some(0) { Ok(()) } else { Err(e) }; }
            let name = CStr::from_ptr((*e).d_name.as_ptr());
            if [&b"."[..], b".."].contains(&name.to_bytes()) { continue; }
            let is_dir = match (*e).d_type {
                libc::DT_UNKNOWN => { let mut s: libc::stat = std::mem::zeroed(); libc::fstatat(fd.as_raw_fd(), name.as_ptr(), &mut s, libc::AT_SYMLINK_NOFOLLOW) == 0 && s.st_mode & libc::S_IFMT == libc::S_IFDIR }
                t => t == libc::DT_DIR,
            };
            out.push((name.to_owned(), is_dir));
        };
        libc::closedir(d);
        r.map(|()| out)
    }
}
/// Goes through all below an open folder, and deletes it unless it's only to be looked at.
fn clear(dir: &OwnedFd, path: &Path, look: bool, depth: u32) -> Result<(), String> {
    if depth > 500 { return Err(why(path, &Error::from_raw_os_error(libc::ENAMETOOLONG))); }
    let gone = |e: &Error| e.raw_os_error() == Some(libc::ENOENT);
    let (fd, v) = (dir.as_raw_fd(), inside(dir).map_err(|e| why(path, &e))?);
    if look && !v.is_empty() { may_change(fd).map_err(|e| why(path, &e))?; }
    for (name, is_dir) in v {
        let own = path.join(OsStr::from_bytes(name.to_bytes()));
        if is_dir { match open(fd, &name) { Ok(d) => clear(&d, &own, look, depth + 1)?, Err(e) if gone(&e) => continue, Err(e) => return Err(why(&own, &e)) } }
        if !look && let Err(e) = unlink(fd, &name, is_dir) && !gone(&e) { return Err(why(&own, &e)); }
    }
    Ok(())
}

/// Why something is still there, and whether some of it is gone already.
#[derive(PartialEq, Debug)]
pub struct Left { pub why: String, pub begun: bool }
/// Deletes this very folder. Everything is looked at first, so that it's either all of it or nothing, unless something fails on the way.
pub fn remove(f: &Folder) -> Result<(), Left> {
    let not = |why| Left { why, begun: false };
    if let Some(why) = f.hindrance() { return Err(not(why)); }
    let (Some(up), Some(name)) = (f.path.parent(), f.path.file_name().and_then(|n| CString::new(n.as_bytes()).ok())) else { return Err(not(changed(&f.path))) };
    let parent = std::fs::File::options().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY).open(up).map_err(|e| not(why(up, &e)))?;
    let parent = parent.as_raw_fd();
    let dir = open(parent, &name).map_err(|e| not(why(&f.path, &e)))?;
    if id(&dir) != Some(f.id) { return Err(not(changed(&f.path))); }
    // Nor would the empty folder be left.
    may_change(parent).map_err(|e| not(why(up, &e)))?;
    clear(&dir, &f.path, true, 0).map_err(not)?;
    let part = |why| Left { why, begun: true };
    clear(&dir, &f.path, false, 0).map_err(part)?;
    unlink(parent, &name, true).map_err(|e| part(why(&f.path, &e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    fn tree() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap().join("p");
        std::fs::create_dir_all(p.join("a/b/c")).unwrap();
        std::fs::create_dir(d.path().join("other")).unwrap();
        for f in ["p/x", "p/a/b/y", "other/kept"] { std::fs::write(d.path().join(f), "").unwrap(); }
        for (to, l) in [("../other", "p/link"), ("/", "p/a/z:"), ("nowhere", "p/a/b/dangling")] { symlink(to, d.path().join(l)).unwrap(); }
        (d, p)
    }
    #[test]
    fn all_of_it_and_nothing_else() {
        let (d, p) = tree();
        // More than one reading of a folder brings.
        for i in 0..3000 { std::fs::write(p.join(format!("a/file with a long name {i}")), "").unwrap(); }
        assert_eq!(remove(&Folder::at(&p).unwrap()), Ok(()));
        assert!(!p.exists() && d.path().join("other/kept").exists());
        assert_eq!(Folder::at(&p), None);
        symlink("other", &p).unwrap();
        assert_eq!(Folder::at(&p), None);
    }
    #[test]
    fn only_the_very_one_that_was_asked_about() {
        let (d, p) = tree();
        let f = Folder::at(&p).unwrap();
        std::fs::rename(&p, d.path().join("away")).unwrap();
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("new"), "").unwrap();
        assert!(!remove(&f).unwrap_err().begun && p.join("new").exists() && d.path().join("away/a/b/y").exists());
        std::fs::remove_dir_all(&p).unwrap();
        symlink("away", &p).unwrap();
        assert!(!remove(&f).unwrap_err().begun && d.path().join("away/a/b/y").exists());
    }
    #[test]
    fn what_is_mounted_is_left_alone() {
        let (_d, p) = tree();
        // Nothing is entered that wasn't there when it began either.
        let root = std::fs::File::open("/").unwrap();
        let e = open(root.as_raw_fd(), c"proc").unwrap_err();
        assert_eq!((e.raw_os_error(), why(&p, &e)), (Some(libc::EXDEV), mount_point(&p)));
        let all = b"22 1 0:21 / / rw - ext4 /dev/a rw\n30 22 0:5 / /h/My\\040Games/p/pfx\\134x rw,nosuid shared:3 - tmpfs t rw\n31 22 0:6 / /h/p2 rw - tmpfs t rw\n";
        let m = |s: &str| mounted(all, Path::new(s));
        assert_eq!((m("/h/My Games"), m("/h/My Games/p"), m("/h/p2")), (Some("/h/My Games/p/pfx\\x".into()), Some("/h/My Games/p/pfx\\x".into()), Some("/h/p2".into())));
        // Only asked about.
        assert!(Folder::at(Path::new("/")).unwrap().hindrance().is_some() && Folder::at(&p).unwrap().hindrance().is_none());
        assert_eq!((m("/h/p"), m("/h/My Games/p/pfx"), m("/h/p2/x")), (None, None, None));
    }
    #[test]
    fn nothing_is_gone_if_something_has_to_stay() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, p) = tree();
        let set = |m| std::fs::set_permissions(p.join("a/b"), std::fs::Permissions::from_mode(m)).unwrap();
        // Whoever may do everything may do this too.
        // SAFETY: only asks.
        if unsafe { libc::geteuid() } != 0 { for m in [0, 0o500] { set(m); let e = remove(&Folder::at(&p).unwrap()).unwrap_err(); assert!(!e.begun && e.why.contains("/a/b") && p.join("x").exists()); }
            // Its own place in the folder above counts as well.
            set(0o755);
            let up = |m| std::fs::set_permissions(p.parent().unwrap(), std::fs::Permissions::from_mode(m)).unwrap();
            up(0o500);
            let e = remove(&Folder::at(&p).unwrap()).unwrap_err();
            up(0o755);
            assert!(!e.begun && p.join("x").exists() && p.join("a/b/y").exists());
        }
        set(0o755);
        assert_eq!(remove(&Folder::at(&p).unwrap()), Ok(()));
    }
}
