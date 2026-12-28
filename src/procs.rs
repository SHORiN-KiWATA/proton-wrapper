//! What runs in a prefix.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::paths::real;
use crate::prefix::{is_proton, is_steams_own, is_wine};

#[derive(Clone, PartialEq, Debug)]
pub struct Proc { pub pid: i32, /** When it started, in the kernel's ticks. */ start: u64, parent: i32, /** What the kernel calls it. */ comm: String, exe: String, /** What to call it. */ pub name: String, pub command: String, /** Which app it belongs to. */ pub app: String }

/// Wine's own, which serve every program of the prefix but carry the number of the one that came first.
const SHARED: [&str; 10] = ["wineserver", "services.exe", "winedevice.exe", "explorer.exe", "plugplay.exe", "svchost.exe", "rpcss.exe", "tabtip.exe", "csrss.exe", "lsass.exe"];
impl Proc {
    fn is_shared(&self) -> bool { SHARED.contains(&&*self.comm.to_lowercase()) || SHARED.contains(&&*self.name.to_lowercase()) }
    /// A Windows program, which Wine's loader runs.
    fn is_windows(&self) -> bool { self.exe.rsplit('/').next().is_some_and(|n| n.starts_with("wine")) && self.comm != "wineserver" }
    /// How long it has been running, in seconds.
    pub fn age(&self) -> u64 {
        let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split('.').next()?.parse::<u64>().ok()).unwrap_or(0);
        // SAFETY: only asks.
        up.saturating_sub(self.start / unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64)
    }
    /// The path of the program, if Wine says so.
    pub fn is_program(&self, shown: &str) -> bool { !shown.is_empty() && self.command.to_lowercase().starts_with(&shown.to_lowercase()) }
}

/// What `/proc/<pid>/stat` says: the name, the parent, the start, and where its environment is, which tells one program from the next.
fn stat(pid: i32) -> Option<(String, i32, u64, u64)> {
    let b = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let s = String::from_utf8_lossy(&b);
    let (a, z) = (s.find('(')?, s.rfind(')')?);
    let v: Vec<&str> = s.get(z + 2..)?.split(' ').collect();
    Some((s.get(a + 1..z)?.into(), v.get(1)?.parse().ok()?, v.get(19)?.parse().ok()?, v.get(47).and_then(|n| n.trim().parse().ok()).unwrap_or(0)))
}

/// What a process says of itself in its environment.
#[derive(Clone, Default, Debug)]
struct Env { wine: String, steam: String, own: String, app: String }
impl Env {
    fn read(pid: i32) -> Option<Self> {
        let b = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let mut e = Env::default();
        for v in b.split(|c| *c == 0) {
            for (k, to) in [("WINEPREFIX=", &mut e.wine), ("STEAM_COMPAT_DATA_PATH=", &mut e.steam), ("SHORIN_PROTON_WRAPPER_PREFIX=", &mut e.own), ("SHORIN_PROTON_WRAPPER_APP_ID=", &mut e.app)] { if let Some(r) = v.strip_prefix(k.as_bytes()) { *to = String::from_utf8_lossy(r).into_owned(); } }
        }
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

/// Knows what it has seen already, so that looking again and again costs little.
#[derive(Default)]
pub struct Procs { seen: HashMap<i32, (u64, u64, Env)> }
impl Procs {
    fn look(&mut self) -> Vec<(i32, (String, i32, u64, u64))> {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: only asks.
        let (me, own) = (unsafe { libc::getuid() }, std::process::id() as i32);
        let all: Vec<i32> = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| { let pid = e.file_name().to_str()?.parse().ok()?; (pid != own && e.metadata().is_ok_and(|m| m.uid() == me)).then_some(pid) }).collect();
        let v: Vec<_> = all.into_iter().filter_map(|pid| Some((pid, stat(pid)?))).collect();
        self.seen.retain(|p, _| v.iter().any(|n| n.0 == *p));
        for (pid, s) in &v {
            if self.seen.get(pid).is_some_and(|k| (k.0, k.1) == (s.2, s.3)) { continue; }
            self.seen.insert(*pid, (s.2, s.3, Env::read(*pid).unwrap_or_default()));
        }
        v
    }
    /// The prefixes something runs in, those with the most first.
    pub fn prefixes(&mut self) -> Vec<PathBuf> {
        self.look();
        let mut n: HashMap<PathBuf, i32> = HashMap::new();
        for e in self.seen.values().filter(|e| !e.2.is_empty()) { for p in e.2.prefixes() { *n.entry(p).or_default() += 1; } }
        let mut v: Vec<_> = n.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.into_iter().map(|p| p.0).collect()
    }
    pub fn scan(&mut self, prefix: &Path) -> Vec<Proc> {
        let mut v: Vec<Proc> = self.look().into_iter().filter_map(|(pid, (comm, parent, start, _))| {
            let e = &self.seen.get(&pid)?.2;
            if e.is_empty() || !e.is_in(prefix) { return None; }
            let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let line: Vec<String> = line.split(|c| *c == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
            let command = line.join(" ").trim().to_owned();
            let exe = std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.display().to_string()).unwrap_or_default();
            Some(Proc { pid, start, parent, name: called(&comm, &exe, &line), command: if command.is_empty() { comm.clone() } else { command }, exe, comm, app: e.app.clone() })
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
    for p in v.iter().filter(|p| p.comm == "wineserver") {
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

/// Ends a process, but never another one that has its number by now. True if it's over or on its way.
pub fn end(p: &Proc, at_once: bool) -> Result<(), String> {
    let signal = if at_once { libc::SIGKILL } else { libc::SIGTERM };
    let last = || Err(std::io::Error::last_os_error().to_string());
    // SAFETY: a new descriptor, closed below.
    unsafe {
        let fd = libc::syscall(libc::SYS_pidfd_open, p.pid, 0) as i32;
        let same = stat(p.pid).is_some_and(|s| s.2 == p.start);
        let r = if !same { Ok(()) } else if fd >= 0 { if libc::syscall(libc::SYS_pidfd_send_signal, fd, signal, std::ptr::null::<libc::c_void>(), 0) == 0 { Ok(()) } else { last() } } else if libc::kill(p.pid, signal) == 0 { Ok(()) } else { last() };
        if fd >= 0 { libc::close(fd); }
        if r.is_err() && stat(p.pid).is_none() { Ok(()) } else { r }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    fn start(name: &str, env: &[(&str, &str)]) -> Child { let mut c = Command::new("sleep"); c.arg0(name).arg("30").envs(env.iter().copied()); c.spawn().unwrap() }

    #[test]
    fn only_those_of_the_prefix_and_ended_only_once() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(p.join("pfx/drive_c")).unwrap();
        std::fs::write(p.join("pfx/user.reg"), "").unwrap();
        let (s, pfx) = (p.to_str().unwrap(), p.join("pfx"));
        let mut all = [start("C:\\Games\\Sea Farer.exe", &[("WINEPREFIX", pfx.to_str().unwrap()), ("SHORIN_PROTON_WRAPPER_APP_ID", "abc")]), start("helper", &[("STEAM_COMPAT_DATA_PATH", s)]), start("other", &[("WINEPREFIX", "/elsewhere/pfx")])];
        let mut procs = Procs::default();
        // The environment is only the new one after the program has replaced the one that started it.
        let mut v = vec![];
        for _ in 0..100 { v = procs.scan(&p); if v.len() == 2 { break; } std::thread::sleep(std::time::Duration::from_millis(20)); }
        assert_eq!(v.iter().map(|p| (&*p.name, &*p.app)).collect::<Vec<_>>(), [("Sea Farer.exe", "abc"), ("sleep", "")]);
        assert_eq!(v[0].command, "C:\\Games\\Sea Farer.exe 30");
        assert!(v[0].age() < 60 && procs.prefixes().contains(&p));
        assert_eq!((running(&v), of_app(&v, "abc").len()), (HashSet::from(["abc".to_owned()]), 1));
        // Another one with the same number is left alone.
        end(&Proc { start: v[0].start + 1, ..v[0].clone() }, true).unwrap();
        assert!(all[0].try_wait().unwrap().is_none());
        for q in &v { end(q, true).unwrap(); }
        for c in &mut all[..2] { assert!(!c.wait().unwrap().success()); }
        assert!(end(&v[0], true).is_ok() && all[2].try_wait().unwrap().is_none());
        all[2].kill().unwrap();
        all[2].wait().unwrap();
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
        let p = |pid, parent, comm: &str, app: &str| Proc { pid, start: 0, parent, comm: comm.into(), exe: if comm.ends_with(".exe") { "/r/wine64-preloader".into() } else { String::new() }, name: comm.into(), command: String::new(), app: app.into() };
        let v = [p(10, 1, "bash", "a"), p(11, 10, "pressure-vessel", "a"), p(12, 11, "wineserver", "a"), p(13, 11, "game.exe", "b"), p(14, 11, "explorer.exe", "a"), p(20, 1, "bash", "b")];
        assert_eq!(running(&v), HashSet::from(["b".to_owned()]));
        assert_eq!(of_app(&v, "b").iter().map(|p| p.pid).collect::<Vec<_>>(), [13]);
    }
}
