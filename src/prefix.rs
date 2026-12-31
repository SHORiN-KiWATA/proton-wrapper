//! Prefixes: the folders Windows programs live in, and which there are.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use qingqi::home;

use crate::conf;
use crate::paths::{self, mtime, name, real};

pub fn is_wine(p: &Path) -> bool { p.join("drive_c").is_dir() && ["system.reg", "user.reg", "dosdevices"].iter().any(|n| p.join(n).exists()) }
pub fn is_proton(p: &Path) -> bool { is_wine(&p.join("pfx")) }
/// The folder Steam gives an app, by the app's number.
fn steam_id(p: &Path) -> Option<String> {
    let up = |n: usize| p.ancestors().nth(n).map(name);
    (up(1).as_deref() == Some("compatdata") && up(2).as_deref() == Some("steamapps")).then(|| name(p)).filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
/// Steam keeps this one for itself.
pub fn is_steams_own(p: &Path) -> bool { steam_id(p).as_deref() == Some("0") }

/// Those with settings, the usual one first.
fn saved() -> Vec<PathBuf> {
    let mut v = vec![real(&paths::default_prefix())];
    v.extend(conf::all().into_iter().map(|s| s.prefix).filter(|p| p.is_dir()));
    v
}
/// Those where other programs usually put them, the most recently used first.
fn usual() -> Vec<PathBuf> {
    const IN: [&str; 16] = [
        ".local/share/Steam/steamapps/compatdata", ".steam/steam/steamapps/compatdata", ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/compatdata", "Games", "games", "Applications", "Wine", "wine", "Prefixes", "prefixes",
        ".local/share/lutris/prefixes", ".local/share/bottles/bottles", ".var/app/com.usebottles.bottles/data/bottles/bottles", "Games/Heroic", "Games/legendary", "Games/epic",
    ];
    let all = IN.iter().flat_map(|d| std::fs::read_dir(home().join(d)).into_iter().flatten().flatten().map(|e| e.path()));
    let mut v: Vec<(f64, PathBuf)> = std::iter::once(home().join(".wine")).chain(all).filter_map(|p| if is_proton(&p) { Some((mtime(&p.join("pfx")), real(&p))) } else if is_wine(&p) { Some((mtime(&p), real(&p))) } else { None }).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    v.into_iter().map(|p| p.1).collect()
}

/// What Steam calls its apps.
fn steam_names() -> HashMap<String, String> {
    let mut out = HashMap::new();
    for d in [".local/share/Steam/steamapps", ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps"] {
        for e in std::fs::read_dir(home().join(d)).into_iter().flatten().flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let Some(id) = file.strip_prefix("appmanifest_").and_then(|f| f.strip_suffix(".acf")) else { continue };
            let text = paths::read(&e.path(), 1 << 20).unwrap_or_default();
            if let Some(n) = String::from_utf8_lossy(&text).lines().find_map(|l| { let v: Vec<&str> = l.trim().split('"').collect(); (v.len() >= 4 && v[1] == "name" && !v[3].is_empty()).then(|| v[3].to_owned()) }) { out.insert(id.into(), n); }
        }
    }
    out
}

/// One to choose, and what it's called.
#[derive(Clone, PartialEq, Debug)]
pub struct Choice { pub path: PathBuf, pub label: String }

/// The saved ones, and with `all` those where something runs and those of other programs as well.
pub fn choices(all: bool, running: &[PathBuf]) -> Vec<Choice> {
    let mut v: Vec<PathBuf> = vec![];
    let mut add = |p: PathBuf| if !is_steams_own(&p) && !v.contains(&p) { v.push(p) };
    if all { running.iter().cloned().for_each(&mut add); }
    saved().into_iter().for_each(&mut add);
    if all { usual().into_iter().for_each(&mut add); }
    label(v, &if all { steam_names() } else { HashMap::new() }, all)
}
fn label(v: Vec<PathBuf>, names: &HashMap<String, String>, all: bool) -> Vec<Choice> {
    let of = |p: &PathBuf| match steam_id(p).filter(|_| all) { Some(id) => names.get(&id).map_or_else(|| "Steam".into(), |n| format!("{n} · Steam")), None => p.display().to_string() };
    let labels: Vec<String> = v.iter().map(of).collect();
    v.into_iter().zip(&labels).map(|(path, l)| Choice { label: if labels.iter().filter(|o| *o == l).count() > 1 { format!("{l} · {}", path.display()) } else { l.clone() }, path }).collect()
}

/// The users' folders on drive C. Proton calls its user steamuser, Wine as the one on Linux.
pub fn users(drive_c: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(drive_c.join("users")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir() && !name(p).eq_ignore_ascii_case("public")).collect();
    let user = std::env::var("USER").unwrap_or_default();
    v.sort_by_key(|p| { let n = name(p); (if n == "steamuser" { 0 } else if n == user { 1 } else { 2 }, n) });
    v
}
/// Where programs install themselves.
pub fn roots(prefix: &Path) -> Vec<PathBuf> {
    let c = prefix.join("pfx/drive_c");
    let mut v = vec![c.join("Program Files"), c.join("Program Files (x86)")];
    for u in users(&c) { v.extend([u.join("AppData/Local"), u.join("AppData/Roaming")]); }
    v
}

/// The Proton it was last set up with, as Proton notes it.
pub fn runner(prefix: &Path) -> Option<PathBuf> {
    let text = paths::read(&prefix.join("config_info"), 1 << 20)?;
    let text = String::from_utf8_lossy(&text);
    let p = Path::new(text.lines().nth(1)?).ancestors().nth(3)?.join("proton");
    p.is_file().then(|| real(&p))
}

/// Whether its programs have a network of their own.
pub fn netns(prefix: &Path) -> bool { paths::read(&paths::kept(prefix, ".jieqiao.conf", ".shorin-proton-wrapper.conf"), 1 << 20).is_some_and(|b| b.split(|c| *c == b'\n').any(|l| l == b"netns=1")) }

/// Whether deleting it can only delete a prefix.
pub fn may_delete(prefix: &Path) -> bool {
    let (p, h) = (real(prefix), real(&home()));
    const NEVER: [&str; 16] = [
        "", ".local", ".local/share", ".local/share/Steam", ".local/share/Steam/steamapps", ".local/share/Steam/steamapps/compatdata", ".steam", ".steam/steam", ".steam/steam/steamapps", ".steam/steam/steamapps/compatdata",
        ".var", ".var/app", ".var/app/com.valvesoftware.Steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps", ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/compatdata",
    ];
    // Nor anything these are in, whatever else it looks like.
    p.is_dir() && !h.starts_with(&p) && !NEVER.iter().any(|n| real(&h.join(n)) == p) && (is_proton(&p) || is_wine(&p))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steam_prefixes_are_called_after_their_game() {
        let at = |n: &str| PathBuf::from("/s/steamapps/compatdata").join(n);
        let names = HashMap::from([("10".to_owned(), "Sea".to_owned()), ("11".to_owned(), "Sea".to_owned())]);
        let l = |all| label(vec![at("10"), at("11"), at("12"), "/h/.proton".into()], &names, all).into_iter().map(|c| c.label).collect::<Vec<_>>();
        assert_eq!(l(true), ["Sea · Steam · /s/steamapps/compatdata/10", "Sea · Steam · /s/steamapps/compatdata/11", "Steam", "/h/.proton"]);
        assert_eq!(l(false)[2], "/s/steamapps/compatdata/12");
        assert!(is_steams_own(&at("0")) && !is_steams_own(&at("10")) && !is_steams_own(Path::new("/x/0")));
    }
    #[test]
    fn only_prefixes_may_be_deleted() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("p");
        std::fs::create_dir_all(p.join("pfx/drive_c")).unwrap();
        assert!(!may_delete(&p));
        std::fs::write(p.join("pfx/user.reg"), "").unwrap();
        assert!(may_delete(&p) && !may_delete(&p.join("pfx/drive_c")) && !may_delete(d.path()) && !may_delete(Path::new("/")) && !may_delete(&home()));
    }
}
