//! Entries in the desktop's application menu.

use std::path::{Path, PathBuf};

use crate::apps::App;
use crate::icons;
use crate::paths::{self, safe_name};

/// A value of a desktop entry, kept to one line.
fn value(s: &str) -> String { s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t") }
fn unvalue(s: &str) -> String {
    let (mut out, mut it) = (String::new(), s.chars());
    while let Some(c) = it.next() { out.push(if c != '\\' { c } else { match it.next() { Some('n') => '\n', Some('r') => '\r', Some('t') => '\t', Some('s') => ' ', Some(c) => c, None => '\\' } }); }
    out
}
/// One argument on an Exec line, whatever is in it.
fn argument(s: &str) -> String {
    let quoted: String = s.chars().flat_map(|c| match c { '"' | '`' | '$' | '\\' => vec!['\\', c], '%' => vec!['%', '%'], c => vec![c] }).collect();
    value(&format!("\"{quoted}\""))
}

fn get<'a>(text: &'a str, key: &str) -> Option<&'a str> { text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')) }
/// What is noted for the manager. Entries from before it was called jieqiao have it by the old name.
fn note<'a>(text: &'a str, key: &str) -> Option<&'a str> { ["X-Jieqiao", "X-Shorin-Proton-Wrapper"].iter().find_map(|n| get(text, &format!("{n}-{key}"))) }
/// Whether an entry is this app's. Older ones have the path as it is.
fn is_of(text: &str, prefix: &Path, a: &App) -> bool {
    let same = |k: &str, p: &Path| note(text, k).is_some_and(|v| [v, &unvalue(v)].iter().any(|v| Path::new(v) == p || paths::real(Path::new(v)) == paths::real(p)));
    note(text, "ID") == Some(&a.id) || same("Prefix", prefix) && same("Path", &a.path)
}
/// An app's entries, whatever it was called when they were made.
fn entries(prefix: &Path, a: &App) -> Vec<(PathBuf, String)> {
    paths::all_exported().iter().filter_map(|d| std::fs::read_dir(&d.0).ok()).flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "desktop")).filter_map(|p| { let t = String::from_utf8_lossy(&paths::read(&p, 1 << 20)?).into_owned(); is_of(&t, prefix, a).then_some((p, t)) }).collect()
}

/// Puts an app in the menu, in place of any entry it has already.
pub fn add(prefix: &Path, a: &App, wrapper: &Path) -> std::io::Result<PathBuf> {
    let dir = paths::exported_apps();
    let old = entries(prefix, a);
    let base = safe_name(&a.title);
    // Two folders of entries may share one of pictures, where each needs a name of its own.
    let free = |p: &PathBuf| paths::all_exported().iter().map(|d| d.0.join(p.file_name().unwrap())).all(|p| !p.exists() || old.iter().any(|o| o.0 == p));
    let file = Some(dir.join(format!("{base}.desktop"))).filter(free).unwrap_or_else(|| dir.join(format!("{base}-{}.desktop", a.id)));
    let icon = icons::picture(&icons::want(prefix, a)).and_then(|i| { let p = paths::exported_icons().join(format!("{}.png", paths::stem(&file))); paths::write(&p, &i.png()).ok().map(|()| p) });
    let mut text = String::from("[Desktop Entry]\nType=Application\n");
    let mut put = |k: &str, v: &str| { text += k; text.push('='); text += v; text.push('\n'); };
    put("Name", &value(&a.title));
    put("Comment", &value(&comment(&a.title)));
    let start = paths::starter(wrapper);
    let start = [start.get_program()].into_iter().chain(start.get_args()).map(|a| argument(&a.to_string_lossy())).collect::<Vec<_>>().join(" ");
    put("Exec", &format!("{start} -p {} {}", argument(&prefix.to_string_lossy()), argument(&a.path.to_string_lossy())));
    put("Icon", &icon.as_ref().map_or_else(|| "jieqiao".into(), |p| value(&p.to_string_lossy())));
    put("Terminal", "false");
    put("Categories", "Utility;X-Wine;");
    put("X-Jieqiao-ID", &a.id);
    put("X-Jieqiao-Prefix", &value(&prefix.to_string_lossy()));
    put("X-Jieqiao-Path", &value(&a.path.to_string_lossy()));
    paths::write(&file, text.as_bytes())?;
    for (p, t) in old { if paths::real(&p) != paths::real(&file) { forget(&p, &t, icon.as_deref())?; } }
    changed();
    Ok(file)
}
fn comment(title: &str) -> String { format!("Run {title} with jieqiao") }

/// Deletes an entry and its picture, unless that's the one that stays.
fn forget(p: &Path, text: &str, stays: Option<&Path>) -> std::io::Result<()> {
    paths::delete(p)?;
    let own = get(text, "Icon").map(|i| PathBuf::from(unvalue(i))).filter(|i| paths::all_exported().iter().any(|d| i.parent() == Some(&d.1)) && paths::stem(i) == paths::stem(p));
    if let Some(i) = own.filter(|i| stays.is_none_or(|s| paths::real(s) != paths::real(i))) { paths::delete(&i)?; }
    Ok(())
}
/// Takes an app out of the menu, if it's there.
pub fn remove(prefix: &Path, a: &App) -> std::io::Result<()> {
    let v = entries(prefix, a);
    for (p, t) in &v { forget(p, t, None)?; }
    if !v.is_empty() { changed(); }
    Ok(())
}
/// Changes what an app is called in the menu, if it's there. Its file stays, as the desktop knows it by that.
pub fn rename(prefix: &Path, a: &App, title: &str) -> std::io::Result<()> {
    let v = entries(prefix, a);
    for (p, t) in &v {
        let new: String = t.lines().flat_map(|l| [if l.starts_with("Name=") { format!("Name={}", value(title)) } else if l.starts_with("Comment=") { format!("Comment={}", value(&comment(title))) } else { l.into() }, "\n".into()]).collect();
        paths::write(p, new.as_bytes())?;
    }
    if !v.is_empty() { changed(); }
    Ok(())
}
fn changed() { if qingqi::find_program("update-desktop-database").is_some() { std::process::Command::new("update-desktop-database").arg(qingqi::data_dir().join("applications")).stderr(std::process::Stdio::null()).status().ok(); } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_entries_are_known_by_their_path() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap();
        let c = p.join("pfx/drive_c/Program Files");
        std::fs::create_dir_all(c.join("A")).unwrap();
        std::fs::write(c.join("A/a.exe"), "").unwrap();
        std::os::unix::fs::symlink("A", c.join("B")).unwrap();
        let a = App::of(&p, &c.join("A/a.exe"));
        let text = |id: &str, path: &Path| format!("[Desktop Entry]\nX-Shorin-Proton-Wrapper-ID={id}\nX-Shorin-Proton-Wrapper-Prefix={}\nX-Shorin-Proton-Wrapper-Path={}\n", p.display(), path.display());
        assert!(is_of(&text(&a.id, Path::new("/x")).replace("X-Shorin-Proton-Wrapper", "X-Jieqiao"), &p, &a));
        assert!(is_of(&text(&a.id, Path::new("/x")), &p, &a) && is_of(&text("old", &a.path), &p, &a) && is_of(&text("old", &c.join("B/a.exe")), &p, &a));
        assert!(!is_of(&text("old", &c.join("B/b.exe")), &p, &a) && !is_of(&text("old", &a.path), Path::new("/other"), &a));
    }
    #[test]
    fn arguments_mean_what_they_say() {
        assert_eq!(argument("/a b"), "\"/a b\"");
        assert_eq!(argument("100% \"$x\" `y` \\"), r#""100%% \\"\\$x\\" \\`y\\` \\\\""#);
        for s in ["a\nb", "tab\t\\n", "\\\\s"] { assert_eq!(unvalue(&value(s)), s); assert!(!value(s).contains('\n')); }
    }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn a_picture_just_written_stays() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap();
        let app = |n: &str| { let at = p.join("pfx/drive_c").join(n); std::fs::create_dir_all(&at).unwrap(); std::fs::write(at.join("Twice.exe"), "").unwrap(); std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/icons/jieqiao.png"), at.join("Twice.png")).unwrap(); App::of(&p, &at.join("Twice.exe")) };
        let (a, b) = (app("a"), app("b"));
        let [new, old] = paths::all_exported();
        // Both have entries, but pictures are only by the old name.
        for d in [&new.0, &old.0, &old.1] { std::fs::create_dir_all(d).unwrap(); }
        std::fs::write(new.0.join("another.desktop"), "").unwrap();
        let picture = old.1.join("Twice.png");
        std::fs::write(old.0.join("Twice.desktop"), format!("[Desktop Entry]\nIcon={}\nX-Shorin-Proton-Wrapper-ID={}\n", picture.display(), a.id)).unwrap();
        std::fs::write(&picture, "").unwrap();
        let other = add(&p, &b, Path::new("jieqiao")).unwrap();
        assert!(other.starts_with(&new.0) && other.file_name() != Some("Twice.desktop".as_ref()) && std::fs::read(&picture).unwrap().is_empty());
        let file = add(&p, &a, Path::new("jieqiao")).unwrap();
        assert_eq!((file, old.0.join("Twice.desktop").exists()), (new.0.join("Twice.desktop"), false));
        assert!(std::fs::metadata(&picture).unwrap().len() > 0);
        for a in [&a, &b] { remove(&p, a).unwrap(); }
        assert!(!picture.exists() && !other.exists());
        std::fs::remove_file(new.0.join("another.desktop")).unwrap();
    }
}
