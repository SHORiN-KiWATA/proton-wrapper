//! What runs in a prefix.

use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};

use crate::paths::real;
use crate::text::span;
use crate::prefix::{is_proton, is_steams_own, is_wine};

#[derive(Clone, PartialEq, Debug)]
pub struct Proc { pub pid: i32, /** When it started, in the kernel's ticks. */ start: u64, parent: i32, /** What the kernel calls it. */ comm: String, exe: String, /** What to call it. */ pub name: String, /** How long it has been running. */ pub since: String, pub command: String, /** Which app it belongs to. */ pub app: String }

/// Wine's own, which serve every program of the prefix but carry the number of the one that came first.
const SHARED: [&str; 9] = ["services.exe", "winedevice.exe", "explorer.exe", "plugplay.exe", "svchost.exe", "rpcss.exe", "tabtip.exe", "csrss.exe", "lsass.exe"];
impl Proc {
    /// What tells it from every other one, before and after.
    pub fn id(&self) -> String { format!("{}-{}", self.pid, self.start) }
    pub fn is_shared(&self) -> bool { self.is_server() || SHARED.contains(&&*self.comm.to_lowercase()) || SHARED.contains(&&*self.name.to_lowercase()) }
    /// A Windows program, which Wine's loader runs.
    fn is_windows(&self) -> bool { self.exe.rsplit('/').next().is_some_and(|n| n.starts_with("wine")) && !self.is_server() }
    /// Debian calls it wineserver64 or 32.
    fn is_server(&self) -> bool { self.comm.starts_with("wineserver") }
    /// Whether this is what it runs, as Windows names it.
    pub fn is_program(&self, shown: &str) -> bool { !shown.is_empty() && self.command.to_lowercase().starts_with(&shown.to_lowercase()) }
    /// The command, without most of the way to a runner's own programs.
    pub fn short(&self) -> String { let c = &self.command; match c.split_once("/files/bin/").and_then(|(a, b)| Some((a.rsplit_once('/')?.1, b))) { Some((runner, rest)) if c.starts_with('/') => format!("…/{runner}/files/bin/{rest}"), _ => c.clone() } }
}

/// What `/proc/<pid>/stat` says: the name, the parent, the start, and where its environment is, which tells one program from the next. None for what has ended, even if nobody has asked how yet.
fn stat(pid: i32) -> Option<(String, i32, u64, u64)> {
    let b = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let s = String::from_utf8_lossy(&b);
    let (a, z) = (s.find('(')?, s.rfind(')')?);
    let v: Vec<&str> = s.get(z + 2..)?.split(' ').collect();
    if matches!(v[0], "Z" | "X") { return None; }
    Some((s.get(a + 1..z)?.into(), v.get(1)?.parse().ok()?, v.get(19)?.parse().ok()?, v.get(47).and_then(|n| n.trim().parse().ok()).unwrap_or(0)))
}

fn exe(pid: i32) -> String { std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.display().to_string()).unwrap_or_default() }
fn line(pid: i32) -> Vec<String> { std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default().split(|c| *c == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect() }

/// This program and all that it runs below, up to the session itself.
fn above() -> HashSet<i32> {
    let (mut v, mut up) = (HashSet::from([0, 1]), std::process::id() as i32);
    while v.insert(up) { up = stat(up).map_or(1, |s| s.1); }
    v
}

/// What a process says of itself in its environment.
#[derive(Clone, Default, Debug)]
struct Env { wine: String, steam: String, own: String, app: String }
impl Env {
    fn read(pid: i32) -> Option<Self> {
        let b = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let mut e = Env::default();
        // From before it was called jieqiao.
        let mut old = Env::default();
        for v in b.split(|c| *c == 0) {
            for (k, to) in [("WINEPREFIX=", &mut e.wine), ("STEAM_COMPAT_DATA_PATH=", &mut e.steam), ("JIEQIAO_PREFIX=", &mut e.own), ("JIEQIAO_APP_ID=", &mut e.app), ("SHORIN_PROTON_WRAPPER_PREFIX=", &mut old.own), ("SHORIN_PROTON_WRAPPER_APP_ID=", &mut old.app)] { if let Some(r) = v.strip_prefix(k.as_bytes()) { *to = String::from_utf8_lossy(r).into_owned(); } }
        }
        if e.own.is_empty() && e.app.is_empty() { (e.own, e.app) = (old.own, old.app); }
        // WINEPREFIX may be set for a whole shell or session, all of which would be the prefix's then: it only says something about Wine's own.
        if !e.wine.is_empty() && !is_wines(&stat(pid)?.0, &exe(pid), &line(pid)) { e.wine.clear(); }
        Some(e)
    }
    fn is_empty(&self) -> bool { self.wine.is_empty() && self.steam.is_empty() && self.own.is_empty() }
    fn prefixes(&self) -> HashSet<PathBuf> {
        let mut v = HashSet::new();
        let trim = |s: &str| (!s.is_empty()).then(|| real(Path::new(s)));
        if let Some(p) = trim(&self.wine) { if p.file_name().is_some_and(|n| n == "pfx") && is_wine(&p) { v.extend(p.parent().map(Into::into)); } else if is_wine(&p) { v.insert(p); } }
        v.extend(trim(&self.steam).filter(|p| is_proton(p)));
        v.extend(trim(&self.own));
        v.retain(|p| !is_steams_own(p));
        v
    }
    fn is_in(&self, prefix: &Path) -> bool {
        let same = |s: &str, p: &Path| !s.is_empty() && (Path::new(s) == p || real(Path::new(s)) == real(p));
        same(&self.wine, &prefix.join("pfx")) || same(&self.wine, prefix) && is_wine(prefix) || same(&self.steam, prefix) || same(&self.own, prefix)
    }
}

/// Whether Wine runs it, or it is Wine's server.
fn is_wines(comm: &str, exe: &str, line: &[String]) -> bool { comm.starts_with("wine") || exe.rsplit('/').next().is_some_and(|n| n.starts_with("wine")) || comm.to_lowercase().ends_with(".exe") || line.first().is_some_and(|a| a.contains('\\')) }

/// Knows what it has seen already, so that looking again and again costs little.
#[derive(Default)]
pub struct Procs { seen: HashMap<i32, Seen>, round: u32 }
#[derive(Default)]
struct Seen { start: u64, place: u64, env: Env, /** How often it had nothing to do with any prefix. */ dull: u8 }
impl Procs {
    fn look(&mut self) -> Vec<(i32, (String, i32, u64, u64))> {
        use std::os::unix::fs::MetadataExt;
        self.round = self.round.wrapping_add(1);
        // SAFETY: only asks.
        let (me, not) = (unsafe { libc::getuid() }, above());
        let all: Vec<_> = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| Some((e.file_name().to_str()?.parse::<i32>().ok()?, e))).collect();
        let there: HashSet<i32> = all.iter().map(|p| p.0).collect();
        self.seen.retain(|p, _| there.contains(p));
        let mut out = vec![];
        for (pid, e) in all {
            // Those are most, and hardly ever turn into something else: a fifth of them each time will do.
            if not.contains(&pid) || self.seen.get(&pid).is_some_and(|k| k.dull > 4 && !(pid as u32).wrapping_add(self.round).is_multiple_of(5)) { continue; }
            if e.metadata().is_ok_and(|m| m.uid() != me) { self.seen.insert(pid, Seen { dull: u8::MAX, ..Seen::default() }); continue; }
            let Some(s) = stat(pid) else { self.seen.remove(&pid); continue };
            let k = self.seen.entry(pid).or_default();
            if (k.start, k.place) != (s.2, s.3) { *k = Seen { start: s.2, place: s.3, env: Env::read(pid).unwrap_or_default(), dull: 0 }; }
            k.dull = if k.env.is_empty() { k.dull.saturating_add(1) } else { 0 };
            out.push((pid, s));
        }
        out
    }
    /// The prefixes something runs in, those with the most first.
    pub fn prefixes(&mut self) -> Vec<PathBuf> {
        self.look();
        let mut n: HashMap<PathBuf, i32> = HashMap::new();
        for e in self.seen.values().filter(|e| !e.env.is_empty()) { for p in e.env.prefixes() { *n.entry(p).or_default() += 1; } }
        let mut v: Vec<_> = n.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.into_iter().map(|p| p.0).collect()
    }
    pub fn scan(&mut self, prefix: &Path) -> Vec<Proc> {
        let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split('.').next()?.parse::<u64>().ok()).unwrap_or(0);
        // SAFETY: only asks.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
        let mut v: Vec<Proc> = self.look().into_iter().filter_map(|(pid, (comm, parent, start, _))| {
            let e = &self.seen.get(&pid)?.env;
            if e.is_empty() || !e.is_in(prefix) { return None; }
            let (line, exe) = (line(pid), exe(pid));
            let command = line.join(" ").trim().to_owned();
            Some(Proc { pid, start, parent, since: span(up.saturating_sub(start / ticks)), name: called(&comm, &exe, &line), command: if command.is_empty() { comm.clone() } else { command }, exe, comm, app: e.app.clone() })
        }).collect();
        v.sort_by_key(|p| p.pid);
        v
    }
}
/// A Windows program by its file, of which the kernel only keeps the beginning.
fn called(comm: &str, exe: &str, line: &[String]) -> String {
    let wine = exe.rsplit('/').next().is_some_and(|n| n.starts_with("wine"));
    let windows = |a: &&String| a.contains('\\') || wine && a.to_lowercase().ends_with(".exe");
    line.iter().take(if wine { 3 } else { 1 }).find(windows).and_then(|a| {
        // Wine may give the whole line as one.
        let l = a.to_lowercase();
        let end = l.find(".exe").map_or(a.len(), |i| i + 4);
        a.get(..end)?.rsplit(['\\', '/']).next().map(str::to_owned)
    }).filter(|n| !n.is_empty()).unwrap_or_else(|| comm.into())
}

/// The launchers of whichever program came first: the Steam runtime has the wineserver below them, and they stay until all is over.
fn hosts(v: &[Proc]) -> HashSet<i32> {
    let mut out = HashSet::new();
    for p in v.iter().filter(|p| p.is_server()) {
        let mut up = p.parent;
        for _ in 0..64 { if up <= 1 || !out.insert(up) { break; } up = v.iter().find(|q| q.pid == up).map(|q| q.parent).or_else(|| stat(up).map(|s| s.1)).unwrap_or(0); }
    }
    out
}
fn own<'a>(v: &'a [Proc], hosts: &'a HashSet<i32>) -> impl Iterator<Item = &'a Proc> { v.iter().filter(|p| !p.app.is_empty() && !p.is_shared() && !hosts.contains(&p.pid)) }
/// The apps that run now.
pub fn running(v: &[Proc]) -> HashSet<String> { let h = hosts(v); own(v, &h).map(|p| p.app.clone()).collect() }
/// What to end when an app is closed: its Windows programs, after which its launcher goes by itself, or that if there are none yet.
pub fn of_app(v: &[Proc], app: &str) -> Vec<Proc> {
    let h = hosts(v);
    let all: Vec<Proc> = own(v, &h).filter(|p| p.app == app).cloned().collect();
    let windows: Vec<Proc> = all.iter().filter(|p| p.is_windows()).cloned().collect();
    if windows.is_empty() { all } else { windows }
}

#[derive(PartialEq, Debug)]
enum May { Yes, Gone, No }
/// Whether it is still the one that was seen, still of the prefix, and nothing this program stands on.
fn may_end(p: &Proc, prefix: &Path) -> May {
    use std::os::unix::fs::MetadataExt;
    if p.pid <= 1 || above().contains(&p.pid) { return May::No; }
    if stat(p.pid).is_none_or(|s| s.2 != p.start) { return May::Gone; }
    // SAFETY: only asks.
    let mine = std::fs::metadata(format!("/proc/{}", p.pid)).is_ok_and(|m| m.uid() == unsafe { libc::getuid() });
    if mine && Env::read(p.pid).is_some_and(|e| !e.is_empty() && e.is_in(prefix)) { May::Yes } else if stat(p.pid).is_none() { May::Gone } else { May::No }
}
/// Ends a process of a prefix. True if it's over or on its way.
pub fn end(p: &Proc, prefix: &Path, at_once: bool) -> Result<(), String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let refused = || Err(crate::text::t("不属于这个前置环境", "Not part of this prefix").to_owned());
    if p.pid <= 1 { return refused(); }
    // SAFETY: a new descriptor. It stays with this process, so a later one with the same number is never meant: first held, then looked at, then ended.
    let held = unsafe { let fd = libc::syscall(libc::SYS_pidfd_open, p.pid, 0) as i32; (fd >= 0).then(|| OwnedFd::from_raw_fd(fd)) };
    let Some(held) = held else { let e = std::io::Error::last_os_error(); return if e.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(e.to_string()) } };
    match may_end(p, prefix) { May::Yes => {} May::Gone => return Ok(()), May::No => return refused() }
    let signal = if at_once { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: the descriptor is open.
    if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, held.as_raw_fd(), signal, std::ptr::null::<libc::c_void>(), 0) } == 0 { return Ok(()); }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(e.to_string()) }
}

/// A program of our own that starts others, to be ended with them.
#[derive(Clone)]
pub struct Group(Arc<Mutex<Option<Child>>>);
impl Group {
    pub fn start(c: &mut Command) -> std::io::Result<Self> { Ok(Self(Arc::new(Mutex::new(Some(c.process_group(0).spawn()?))))) }
    /// Waits for it. True if all went well.
    pub fn wait(&self) -> bool {
        let Some(pid) = self.0.lock().unwrap().as_ref().map(Child::id) else { return false };
        // SAFETY: only waits, and leaves it as it is: its number stays its own until it is taken away below.
        unsafe { let mut i = std::mem::zeroed(); while libc::waitid(libc::P_PID, pid, &mut i, libc::WEXITED | libc::WNOWAIT) != 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {} }
        let child = &mut *self.0.lock().unwrap();
        let ok = child.as_mut().is_some_and(|c| c.wait().is_ok_and(|s| s.success()));
        *child = None;
        ok
    }
    pub fn stop(&self) { self.signal(libc::SIGTERM); }
    /// Asked first, and made to if it's still there after a while. Somebody else has to be waiting for it.
    pub fn stop_within(&self, long: std::time::Duration) {
        self.stop();
        let end = std::time::Instant::now() + long;
        while self.0.lock().unwrap().is_some() { if std::time::Instant::now() > end { return self.signal(libc::SIGKILL); } std::thread::sleep(std::time::Duration::from_millis(20)); }
    }
    fn signal(&self, n: i32) {
        let child = self.0.lock().unwrap();
        let Some(pid) = child.as_ref().map(|c| c.id() as i32) else { return };
        // SAFETY: the lock keeps it from being taken away, so the number is that of the group made for it. Anything else is left alone.
        unsafe { if pid > 1 && pid != libc::getpgrp() && libc::getpgid(pid) == pid { libc::killpg(pid, n); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(name: &str, env: &[(&str, &str)]) -> Child { let mut c = Command::new("sleep"); c.arg0(name).arg("30").envs(env.iter().copied()); c.spawn().unwrap() }

    fn prefix(d: &tempfile::TempDir) -> (PathBuf, String) {
        let p = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(p.join("pfx/drive_c")).unwrap();
        std::fs::write(p.join("pfx/user.reg"), "").unwrap();
        let w = p.join("pfx").to_str().unwrap().to_owned();
        (p, w)
    }
    /// The environment is only the new one after the program has replaced the one that started it.
    fn scan(p: &Path, n: usize) -> Vec<Proc> { let mut v = vec![]; for _ in 0..100 { v = Procs::default().scan(p); if v.len() == n { break; } std::thread::sleep(std::time::Duration::from_millis(20)); } v }
    /// Only the test's own, which it has not waited for, so the number is still theirs.
    fn over(all: impl IntoIterator<Item = Child>) { for mut c in all { c.kill().unwrap(); c.wait().unwrap(); } }

    #[test]
    fn only_those_of_the_prefix() {
        let d = tempfile::tempdir().unwrap();
        let (p, pfx) = prefix(&d);
        let all = [start("C:\\Games\\Sea Farer.exe", &[("WINEPREFIX", &pfx), ("JIEQIAO_APP_ID", "abc"), ("SHORIN_PROTON_WRAPPER_APP_ID", "old")]), start("helper", &[("STEAM_COMPAT_DATA_PATH", p.to_str().unwrap()), ("SHORIN_PROTON_WRAPPER_APP_ID", "def")]), start("C:\\other.exe", &[("WINEPREFIX", "/elsewhere/pfx")]), start("a shell with it set", &[("WINEPREFIX", &pfx)])];
        let v = scan(&p, 2);
        assert_eq!(v.iter().map(|p| (&*p.name, &*p.app)).collect::<Vec<_>>(), [("Sea Farer.exe", "abc"), ("sleep", "def")]);
        assert_eq!(v[0].command, "C:\\Games\\Sea Farer.exe 30");
        assert!(v[0].since == span(0) && Procs::default().prefixes().contains(&p));
        assert_eq!((running(&v), of_app(&v, "abc").len()), (HashSet::from(["abc".to_owned(), "def".to_owned()]), 1));

        // What may be ended: only these, as long as they are the same and of this prefix.
        let own = |pid: i32| Proc { pid, start: stat(pid).map_or(0, |s| s.2), ..v[0].clone() };
        assert_eq!((may_end(&v[0], &p), may_end(&v[1], &p)), (May::Yes, May::Yes));
        assert_eq!(may_end(&Proc { start: v[0].start + 1, ..v[0].clone() }, &p), May::Gone);
        assert_eq!(may_end(&v[0], Path::new("/elsewhere")), May::No);
        assert_eq!((may_end(&own(all[2].id() as i32), &p), may_end(&own(all[3].id() as i32), &p)), (May::No, May::No));
        for pid in [i32::MIN, -1, 0, 1, std::process::id() as i32, stat(std::process::id() as i32).unwrap().1] { assert_eq!(may_end(&own(pid), &p), May::No, "{pid}"); }
        over(all);
        assert_eq!(may_end(&v[0], &p), May::Gone);
    }
    #[test]
    fn what_turns_into_a_windows_program_later_is_seen() {
        let d = tempfile::tempdir().unwrap();
        let (p, pfx) = prefix(&d);
        let go = p.join("go");
        let all = [Command::new("sh").arg("-c").arg(format!("until [ -e '{}' ]; do sleep .01; done; WINEPREFIX='{pfx}' STEAM_COMPAT_DATA_PATH='{}' exec sleep 30", go.display(), p.display())).spawn().unwrap()];
        let mut procs = Procs::default();
        for _ in 0..20 { assert!(procs.scan(&p).is_empty()); }
        std::fs::write(&go, "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!((0..5).any(|_| procs.scan(&p).len() == 1));
        over(all);
        assert!(procs.scan(&p).is_empty());
    }
    #[test]
    fn nothing_this_program_stands_on() {
        let v = above();
        let me = std::process::id() as i32;
        assert!(v.is_superset(&HashSet::from([0, 1, me, stat(me).unwrap().1])));
        assert!(Procs::default().look().iter().all(|p| !v.contains(&p.0)));
    }
    /// Sends real signals, so it only runs when asked for, in a box with processes of its own (bwrap --unshare-pid --proc /proc --new-session --die-with-parent).
    #[test]
    #[ignore = "ends processes: only in a box of its own"]
    fn ended_only_once_and_only_the_right_ones() {
        assert!(stat(2).is_none() || std::fs::read_to_string("/proc/2/comm").is_ok_and(|c| c.trim() != "kthreadd"), "not in a box");
        let d = tempfile::tempdir().unwrap();
        let (p, pfx) = prefix(&d);
        let mut all = [start("C:\\a.exe", &[("WINEPREFIX", &pfx)]), start("C:\\b.exe", &[("WINEPREFIX", &pfx)]), start("C:\\other.exe", &[("WINEPREFIX", "/elsewhere/pfx")])];
        let v = scan(&p, 2);
        let lives = |c: &mut Child| c.try_wait().unwrap().is_none();
        // Another one with the same number, another prefix, and numbers that mean everybody.
        end(&Proc { start: v[0].start + 1, ..v[0].clone() }, &p, true).unwrap();
        assert!(end(&v[0], Path::new("/elsewhere"), true).is_err());
        for pid in [i32::MIN, -1, 0, 1, std::process::id() as i32] { assert!(end(&Proc { pid, start: stat(pid).map_or(0, |s| s.2), ..v[0].clone() }, &p, true).is_err(), "{pid}"); }
        assert!(all.iter_mut().all(lives));
        end(&v[0], &p, false).unwrap();
        end(&v[1], &p, true).unwrap();
        for c in &mut all[..2] { assert!(!c.wait().unwrap().success()); }
        assert!(end(&v[0], &p, true).is_ok() && lives(&mut all[2]));
        all[2].kill().unwrap();
        all[2].wait().unwrap();

        // A group goes with all in it, but only while it is there.
        let g = Group::start(Command::new("sh").args(["-c", "sleep 30 & wait"])).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let pid = g.0.lock().unwrap().as_ref().unwrap().id() as i32;
        // SAFETY: only asks.
        let of_it = || Procs::default().look().iter().filter(|p| unsafe { libc::getpgid(p.0) } == pid).count();
        assert_eq!(of_it(), 2);
        let h = g.clone();
        let w = std::thread::spawn(move || h.wait());
        g.stop();
        assert!(!w.join().unwrap());
        g.stop();
        for _ in 0..100 { if of_it() == 0 { break; } std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert_eq!(of_it(), 0);
        let g = Group::start(&mut Command::new("true")).unwrap();
        assert!(g.wait() && !g.wait());
    }
    #[test]
    fn what_windows_programs_are_called() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(called("wine64-preloade", "/r/bin/wine64-preloader", &l(&["/r/bin/wine64", "Z:\\g\\a b.exe", "-x"])), "a b.exe");
        assert_eq!(called("UnityCrashHandl", "/r/wine64-preloader", &l(&["C:\\g\\UnityCrashHandler64.exe --a C:\\b.exe"])), "UnityCrashHandler64.exe");
        assert_eq!(called("wineserver", "/r/bin/wineserver", &l(&["/r/bin/wineserver"])), "wineserver");
        assert_eq!(called("python3", "/usr/bin/python3", &l(&["python3", "/r/proton", "run", "/g/a.exe"])), "python3");
    }
    #[test]
    fn the_first_programs_launcher_stays() {
        let p = |pid, parent, comm: &str, app: &str| Proc { pid, start: 0, parent, comm: comm.into(), since: String::new(), exe: if comm.ends_with(".exe") { "/r/wine64-preloader".into() } else { String::new() }, name: comm.into(), command: String::new(), app: app.into() };
        let v = [p(10, 1, "bash", "a"), p(11, 10, "pressure-vessel", "a"), p(12, 11, "wineserver", "a"), p(13, 11, "game.exe", "b"), p(14, 11, "explorer.exe", "a"), p(20, 1, "bash", "b")];
        assert_eq!(running(&v), HashSet::from(["b".to_owned()]));
        let v: Vec<Proc> = v.into_iter().map(|p| if p.is_server() { Proc { comm: "wineserver64".into(), ..p } } else { p }).collect();
        assert_eq!(running(&v), HashSet::from(["b".to_owned()]));
        assert_eq!(of_app(&v, "b").iter().map(|p| p.pid).collect::<Vec<_>>(), [13]);
    }
}
