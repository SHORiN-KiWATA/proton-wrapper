//! A program's saved settings: one file for each, named after its path, of `key=value` lines the launcher reads too.

use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use crate::hash::sha256;
use crate::paths::{self, expand};

/// The order things are written in. What else a file has comes after them.
const ORDER: [&str; 16] = ["name", "exe", "prefix", "runner", "program_args", "gamescope", "gamescope_fullscreen", "gamescope_res", "gamescope_fps", "gamescope_fsr", "gamescope_args", "mangohud", "wayland", "env_vars", "steam_appid", "source"];
/// What's as it is when nobody has said anything.
const USUAL: [(&str, &str); 5] = [("gamescope", "0"), ("gamescope_fullscreen", "1"), ("gamescope_fsr", "0"), ("mangohud", "0"), ("wayland", "0")];
/// More than any real one has.
const MOST: u64 = 64 << 10;
/// What `urllib.parse.quote` leaves alone.
const PLAIN: &AsciiSet = &NON_ALPHANUMERIC.remove(b'_').remove(b'.').remove(b'-').remove(b'~').remove(b'/');

/// `env_vars` is kept as it's typed, and only written percent-encoded.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Conf(Vec<(String, String)>);

impl Conf {
    pub fn parse(b: &[u8]) -> Self {
        let mut c = Conf::default();
        for l in String::from_utf8_lossy(b).lines() {
            if let Some((k, v)) = l.split_once('=') { c.set(k, if k == "env_vars" { percent_decode_str(v).decode_utf8_lossy().into_owned() } else { v.into() }); }
        }
        c
    }
    pub fn read(p: &Path) -> Option<Self> { paths::read(p, MOST + 1).filter(|b| b.len() as u64 <= MOST).map(|b| Conf::parse(&b)) }
    pub fn has(&self, k: &str) -> bool { self.0.iter().any(|e| e.0 == k) }
    pub fn get(&self, k: &str) -> &str { self.0.iter().find(|e| e.0 == k).map(|e| e.1.as_str()).or_else(|| USUAL.iter().find(|u| u.0 == k).map(|u| u.1)).unwrap_or("") }
    pub fn on(&self, k: &str) -> bool { self.get(k) == "1" }
    pub fn set(&mut self, k: &str, v: impl Into<String>) { let v = v.into(); match self.0.iter_mut().find(|e| e.0 == k) { Some(e) => e.1 = v, None => self.0.push((k.into(), v)) } }
    pub fn text(&self) -> String {
        let line = |k: &str, v: &str| format!("{k}={}\n", if k == "env_vars" { utf8_percent_encode(v, PLAIN).to_string() } else { v.replace(['\n', '\r'], " ") });
        let known = ORDER.iter().filter(|k| !matches!(**k, "steam_appid" | "name") || !self.get(k).is_empty()).map(|k| line(k, self.get(k)));
        known.chain(self.0.iter().filter(|e| !ORDER.contains(&&*e.0)).map(|(k, v)| line(k, v))).collect()
    }
    pub fn write(&self, p: &Path) -> std::io::Result<()> { paths::write_safely(p, self.text().as_bytes()) }
    /// Writes them where they belong now, and only then takes away where they were.
    pub fn move_to(&self, p: &Path, old: Option<&Path>) -> std::io::Result<()> { self.write(p)?; if let Some(o) = old.filter(|o| *o != p) { paths::delete(o)?; } Ok(()) }
}

/// Where the settings of the program at this path are. The launcher looks for them by where links lead, so that's what they're saved by.
pub fn file_for(exe: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    paths::associations().join(sha256(exe.as_os_str().as_bytes()) + ".conf")
}

/// A program's settings and where they are, be it by an older name.
pub fn of(exe: &Path) -> Option<(PathBuf, Conf)> {
    let mut v: Vec<(PathBuf, Conf)> = [file_for(&paths::real(exe)), file_for(exe)].into_iter().filter_map(|f| { let c = Conf::read(&f)?; Some((f, c)) }).collect();
    // What somebody has set comes before what the launcher only noted.
    v.sort_by_key(|x| x.1.get("source") == "auto");
    v.into_iter().next()
}

/// Before a program starts: has the launcher find its settings, which may have an older name, and nothing in them that would keep it from starting.
pub fn settle(exe: &Path, has_hud: bool) -> std::io::Result<()> {
    let Some((old, mut c)) = of(exe) else { return Ok(()) };
    let real = paths::real(exe);
    let (new, no_hud) = (file_for(&real), c.on("mangohud") && !has_hud);
    if old == new && !no_hud { return Ok(()); }
    c.set("exe", real.to_string_lossy());
    if no_hud { c.set("mangohud", "0"); }
    c.move_to(&new, Some(&old))
}

pub struct Saved { pub file: PathBuf, pub exe: PathBuf, pub prefix: PathBuf, pub conf: Conf }

/// All saved settings, the newest first.
pub fn all() -> Vec<Saved> {
    let mut v: Vec<(f64, PathBuf)> = std::fs::read_dir(paths::associations()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "conf") && !paths::name(p).starts_with('.')).map(|p| (paths::mtime(&p), p)).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    v.into_iter().filter_map(|(_, file)| {
        let conf = Conf::read(&file)?;
        let exe = expand(Path::new(Some(conf.get("exe")).filter(|e| !e.is_empty())?));
        let prefix = match conf.get("prefix") { "" => bowu_core::home().join(".proton"), p => PathBuf::from(p) };
        Some(Saved { file, exe, prefix: paths::real(&prefix), conf })
    }).collect()
}

/// Forgets the settings of programs that were in a folder which has been deleted.
pub fn forget_below(dir: &Path) { let dir = paths::real(dir); for s in all() { if !s.exe.exists() && paths::real(&s.exe).starts_with(&dir) { std::fs::remove_file(s.file).ok(); } } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_come_back_as_they_were() {
        let old = "name=极速 弯道=1\nexe=/a/b.exe\nprefix=/p\nrunner=/r/proton\nprogram_args=-w \"a b\"\ngamescope=1\ngamescope_fullscreen=0\ngamescope_res=1x2\ngamescope_fps=60\ngamescope_fsr=1\ngamescope_args=--x y\nmangohud=1\nwayland=0\nenv_vars=A%3D1%20B%3D%22%E4%B8%AD%20/~%22\nsteam_appid=42\nsource=configured\n";
        let c = Conf::parse(old.as_bytes());
        assert_eq!((c.get("name"), c.get("env_vars"), c.on("gamescope")), ("极速 弯道=1", "A=1 B=\"中 /~\"", true));
        assert_eq!(c.text(), old);
        // What nobody here knows stays, and what's twice counts as the launcher reads it.
        let c = Conf::parse(b"later=x=y\nexe=/a\nexe=/b\nno line\nsource=auto\n");
        assert_eq!(c.text(), "exe=/b\nprefix=\nrunner=\nprogram_args=\ngamescope=0\ngamescope_fullscreen=1\ngamescope_res=\ngamescope_fps=\ngamescope_fsr=0\ngamescope_args=\nmangohud=0\nwayland=0\nenv_vars=\nsource=auto\nlater=x=y\n");
    }
    #[test]
    fn nothing_makes_a_line_of_its_own() {
        let mut c = Conf::default();
        c.set("name", "a\nrunner=/evil\r");
        c.set("env_vars", "A=1\nB=2");
        let c = Conf::parse(c.text().as_bytes());
        assert_eq!((c.get("name"), c.get("runner"), c.get("env_vars")), ("a runner=/evil ", "", "A=1\nB=2"));
        assert_eq!(Conf::parse(b"\xff\xfe=\x00\n==\n").get("exe"), "");
    }
}
