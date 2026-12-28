//! The Protons and Wines the launcher knows.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::text::t;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Runner { pub name: String, pub kind: String, pub source: String, pub path: PathBuf, /** It isn't there yet, and this is what the launcher installs it by. */ pub install: Option<&'static str> }

/// What the launcher can install: its name for it, ours, and the folder it's in then. The first is what's used when nothing else is chosen.
const OFFERED: [(&str, &str, &str); 3] = [("we", "WE-Proton", "WE-Proton Latest"), ("dw", "DW-Proton", "DW-Proton Latest"), ("ge", "Proton-GE", "Proton-GE Latest")];

impl Runner {
    pub fn label(&self) -> String {
        let more = if self.install.is_some() { t("未安装", "not installed") } else if self.source.is_empty() { &self.kind } else { &self.source };
        if more.is_empty() { self.name.clone() } else { format!("{} · {more}", self.name) }
    }
    /// Which of those on offer it is.
    fn offered(&self) -> Option<&'static str> { OFFERED.iter().find(|o| self.name == o.2 || self.path.to_string_lossy().contains(&format!("/{}/", o.2))).map(|o| o.0) }
}

fn parse(out: &str) -> Vec<Runner> {
    let (mut v, mut now) = (vec![], Runner::default());
    for l in out.lines() {
        if let Some(k) = l.strip_prefix("      type:   ") { now.kind = k.into(); }
        else if let Some(s) = l.strip_prefix("      source: ") { now.source = s.into(); }
        else if let Some(p) = l.strip_prefix("      path:   ") { v.push(Runner { path: p.into(), ..now.clone() }); }
        else if let Some(n) = l.strip_prefix("  * ").or_else(|| l.strip_prefix("    ")).filter(|n| !n.trim().is_empty()) { now = Runner { name: n.trim().into(), ..Runner::default() }; }
    }
    v
}

/// Asks the launcher, which takes a moment. With `offer`, those it can install are listed as well.
pub fn load(wrapper: &Path, offer: bool) -> Vec<Runner> {
    let mut v = Command::new(wrapper).arg("--list-runner").stdin(std::process::Stdio::null()).output().map(|o| parse(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default();
    if offer { add_offered(&mut v); }
    v
}
fn add_offered(v: &mut Vec<Runner>) {
    let mut seen = vec![];
    v.retain(|r| { let new = !seen.contains(&r.path); if new { seen.push(r.path.clone()); } new });
    for (id, name, _) in OFFERED { if !v.iter().any(|r| r.offered() == Some(id)) { v.push(Runner { name: name.into(), kind: "proton".into(), install: Some(id), ..Runner::default() }); } }
}

/// The one to begin with: the one asked for, that of the prefix, or the usual one. One that isn't listed is added.
pub fn pick(v: &mut Vec<Runner>, asked: &Path, prefix: &Path) -> Option<usize> {
    for p in [Some(asked.to_owned()).filter(|p| !p.as_os_str().is_empty()), crate::prefix::runner(prefix)].into_iter().flatten() {
        if let Some(i) = v.iter().position(|r| r.install.is_none() && (r.path == p || crate::paths::real(&r.path) == crate::paths::real(&p))) { return Some(i); }
        if bowu_core::is_executable(&p) {
            let name = p.parent().map(crate::paths::name).filter(|n| !n.is_empty()).unwrap_or_else(|| crate::paths::name(&p));
            v.push(Runner { name, source: "custom".into(), path: p, ..Runner::default() });
            return Some(v.len() - 1);
        }
    }
    v.iter().position(|r| r.offered() == Some(OFFERED[0].0) || r.install == Some(OFFERED[0].0)).or((!v.is_empty()).then_some(0))
}
/// The one that has just been installed.
pub fn installed<'a>(v: &'a [Runner], id: &str) -> Option<&'a Runner> { v.iter().find(|r| r.install.is_none() && r.offered() == Some(id)) }

/// How to ask the launcher for a saved one, which may have moved or be gone.
pub fn argument(runner: &str) -> Option<&str> {
    if runner.is_empty() { return None; }
    if bowu_core::is_executable(Path::new(runner)) { return Some(runner); }
    let l = runner.to_lowercase();
    [("ge", ["proton-ge", "ge-proton"]), ("dw", ["dw-proton", "dwproton"]), ("we", ["we-proton", "weproton"])].iter().find(|k| k.1.iter().any(|n| l.contains(n))).map(|k| k.0)
}

/// What `--check-update` prints, a line for each: product, version, ->, new version and (where), between tabs.
pub fn updates(out: &str) -> Vec<String> {
    out.lines().filter(|l| !l.trim().is_empty()).map(|l| {
        let v: Vec<&str> = l.split('\t').collect();
        let [product, now, _, new, at] = v[..] else { return l.trim().into() };
        let product = match product { "ge" => "GE-Proton", "dw" => "DW-Proton", "we" => "WE-Proton", p => p };
        let at = at.trim_matches(['(', ')']);
        let at = if at == "local" { t("本地", "local").to_owned() } else { let mut c = at.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() };
        format!("{product} ({at}): {now} → {new}")
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const OUT: &str = "  * WE-Proton Latest\n      type:   proton\n      source: steam\n      path:   /s/WE-Proton Latest/proton\n    A: b\n      type:   wine\n      source: \n      path:   /usr/bin/wine\n\n";
    #[test]
    fn the_launchers_list() {
        let v = parse(OUT);
        assert_eq!(v.iter().map(Runner::label).collect::<Vec<_>>(), ["WE-Proton Latest · steam", "A: b · wine"]);
        assert!(parse("No runners found.\n").is_empty());
        let mut v = parse(OUT);
        add_offered(&mut v);
        assert_eq!(v.iter().map(|r| r.install).collect::<Vec<_>>(), [None, None, Some("dw"), Some("ge")]);
        assert_eq!(installed(&v, "we").unwrap().path, Path::new("/s/WE-Proton Latest/proton"));
        assert_eq!(pick(&mut v, Path::new("/usr/bin/wine"), Path::new("/none")), Some(1));
        assert_eq!(pick(&mut v, Path::new("/gone"), Path::new("/none")), Some(0));
        assert_eq!((pick(&mut v, Path::new("/bin/sh"), Path::new("/none")), v[4].label()), (Some(4), "bin · custom".into()));
        assert_eq!(pick(&mut vec![], Path::new(""), Path::new("/none")), None);
    }
    #[test]
    fn saved_runners_that_are_gone() {
        assert_eq!(["", "/bin/sh", "/x/GE-Proton9/proton", "/x/DWProton/proton", "/x/WE-Proton Latest/proton", "/x/wine"].map(argument), [None, Some("/bin/sh"), Some("ge"), Some("dw"), Some("we"), None]);
    }
    #[test]
    fn what_can_be_updated() {
        assert_eq!(updates("we\t1.0\t->\t1.1\t(steam)\nodd line\n\n"), ["WE-Proton (Steam): 1.0 → 1.1", "odd line"]);
    }
}
