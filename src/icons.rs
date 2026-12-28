//! Which picture an app has. It's looked for in the background, and kept as a PNG for the next time.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;

use bowu_ui::paint::Pixels;

use crate::exe;
use crate::hash::sha256;
use crate::image::Image;
use crate::lnk;
use crate::paths::{self, has_ext, name, stem};

/// The largest that's kept.
const KEPT: usize = 256;

fn read(p: &Path) -> Option<Image> { Image::read(&crate::paths::read(p, 16 << 20)?) }

/// The kept picture from a program or icon file, which is made if there's none yet. The name has the app's, the file's and its date in it.
fn from_file(source: &Path, index: i32, app: &str) -> Option<Image> {
    let program = ["exe", "dll", "icl"].iter().any(|e| has_ext(source, e));
    if !program && !has_ext(source, "ico") { return None; }
    let m = source.metadata().ok().filter(|m| m.is_file())?;
    let time = m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128;
    let key = sha256(format!("{}\0{time}\0{}\0{}", source.display(), m.len(), if index == 0 { String::new() } else { index.to_string() }).as_bytes());
    let kept = paths::icon_cache().join(format!("{}-{}.png", paths::safe_name(app), &key[..16]));
    if let Some(i) = read(&kept) { return Some(i); }
    let i = if program { exe::icon(source, index) } else { read(source) }?.within(KEPT);
    paths::write(&kept, &i.png()).ok();
    Some(i)
}

/// Pictures some installers leave behind, by their names.
#[derive(Default)]
struct Left { of: PathBuf, all: Vec<(String, PathBuf)> }
fn plain(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }
impl Left {
    fn find(&mut self, prefix: &Path, app: &str) -> Option<Image> {
        if self.of != prefix {
            let mut all = vec![];
            for d in ["windows/Installer", "ProgramData"] {
                let mut n = 0;
                paths::walk(&prefix.join("pfx/drive_c").join(d), &mut |p, dir| { if !dir && (has_ext(p, "png") || has_ext(p, "ico")) { all.push((plain(&stem(p)), p.to_owned())); } n += 1; n < 20000 });
            }
            *self = Left { of: prefix.into(), all };
        }
        let want = plain(app);
        if want.is_empty() { return None; }
        // One letter is in every other name.
        let near = |n: &str| n.chars().count() > 1 && want.chars().count() > 1 && (n.contains(&want) || want.contains(n));
        let p = self.all.iter().find(|i| i.0 == want).or_else(|| self.all.iter().filter(|i| near(&i.0)).max_by_key(|i| i.0.len()))?;
        Some(read(&p.1)?.within(KEPT))
    }
}

/// What an icon is looked for by: the shortcut or program, and what the shortcut starts.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Want { pub prefix: PathBuf, pub path: PathBuf, pub target: Option<PathBuf>, pub name: String }

fn find(w: &Want, left: &mut Left) -> Option<Image> {
    let own = || if has_ext(&w.path, "lnk") {
        let l = lnk::read(&w.path);
        lnk::to_linux(&w.prefix, &l.icon).and_then(|p| from_file(&p, l.index, &w.name)).or_else(|| from_file(w.target.as_deref()?, 0, &w.name))
    } else { from_file(&w.path, 0, &w.name) };
    own().or_else(|| ["png", "ico"].iter().find_map(|e| Some(read(&w.path.with_extension(e))?.within(KEPT)))).or_else(|| left.find(&w.prefix, &w.name))
}
/// The picture itself, for an exported app.
pub fn picture(w: &Want) -> Option<Image> { find(w, &mut Left::default()) }

/// The pictures on screen. What isn't there yet is asked for, and `wake` is called when some have come.
pub struct Icons { ask: mpsc::Sender<(Want, usize)>, got: mpsc::Receiver<(Want, usize, Option<Image>)>, have: HashMap<(Want, usize), Have>, asked: usize, next: u32, clock: u64 }
struct Have { pixels: Option<Rc<Pixels>>, waits: bool, used: u64 }
/// More than fit in a window.
const SOME: usize = 80;

impl Icons {
    /// `usual` is the picture for apps without one.
    pub fn new(usual: Option<PathBuf>, wake: impl Fn() + Send + 'static) -> Self {
        let ((ask, asked), (tell, got)) = (mpsc::channel::<(Want, usize)>(), mpsc::channel());
        std::thread::spawn(move || {
            let (mut left, mut plain) = (Left::default(), None);
            while let Ok((w, px)) = asked.recv() {
                let i = find(&w, &mut left).or_else(|| plain.get_or_insert_with(|| read(usual.as_deref()?).map(|i| i.within(KEPT))).clone()).map(|i| { let k = px as f32 / i.w.max(i.h).max(1) as f32; i.scaled(((i.w as f32 * k).round() as usize).max(1), ((i.h as f32 * k).round() as usize).max(1)) });
                if tell.send((w, px, i)).is_err() { return; }
                wake();
            }
        });
        Icons { ask, got, have: HashMap::new(), asked: 0, next: 1 << 16, clock: 0 }
    }
    pub fn get(&mut self, w: Want, px: usize) -> Option<Rc<Pixels>> {
        self.clock += 1;
        let (now, k) = (self.clock, (w, px));
        if let Some(h) = self.have.get_mut(&k) { h.used = now; return h.pixels.clone(); }
        self.ask.send(k.clone()).ok();
        self.asked += 1;
        self.have.insert(k, Have { pixels: None, waits: true, used: now });
        None
    }
    fn take(&mut self, (w, px, i): (Want, usize, Option<Image>)) {
        self.asked = self.asked.saturating_sub(1);
        let Some(h) = self.have.get_mut(&(w, px)) else { return };
        h.waits = false;
        self.next += 1;
        let id = self.next;
        h.pixels = i.map(|i| {
            let part = |v: u8, a: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
            let data: Vec<u8> = i.data.as_chunks::<4>().0.iter().flat_map(|p| [part(p[2], p[3]), part(p[1], p[3]), part(p[0], p[3]), p[3]]).collect();
            Rc::new(Pixels { id, w: i.w as u32, h: i.h as u32, mask: false, data: data.into(), apart: None })
        });
    }
    /// Whether some have come.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok(g) = self.got.try_recv() { self.take(g); any = true; }
        if self.have.len() > SOME * 2 { let mut v: Vec<u64> = self.have.values().map(|h| h.used).collect(); v.sort(); let from = v[v.len() - SOME]; self.have.retain(|_, h| h.used >= from || h.waits); }
        any
    }
    /// Gives those asked for a moment to come.
    pub fn wait(&mut self, long: std::time::Duration) -> bool {
        let (end, mut any) = (std::time::Instant::now() + long, false);
        while self.asked > 0 && let Ok(g) = self.got.recv_timeout(end.saturating_duration_since(std::time::Instant::now())) { self.take(g); any = true; }
        any
    }
    /// Looks for all of them anew. Until then the ones there are stay.
    pub fn renew(&mut self) { for (k, h) in self.have.iter_mut().filter(|h| !h.1.waits) { h.waits = true; self.asked += 1; self.ask.send(k.clone()).ok(); } }
}

pub fn want(prefix: &Path, a: &crate::apps::App) -> Want { Want { prefix: prefix.into(), path: a.path.clone(), target: a.target.clone(), name: a.name.clone() } }
pub fn want_exe(prefix: &Path, exe: &Path) -> Want { Want { prefix: prefix.into(), path: exe.into(), target: None, name: if name(exe).is_empty() { "app".into() } else { stem(exe) } } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pictures_installers_left_behind() {
        let d = tempfile::tempdir().unwrap();
        let c = d.path().join("pfx/drive_c/ProgramData/x");
        std::fs::create_dir_all(&c).unwrap();
        for (n, s) in [("a.png", 10), ("Star Sea.png", 20), ("sea.png", 30)] { std::fs::write(c.join(n), crate::image::tests::sample(s, s).png()).unwrap(); }
        let mut l = Left::default();
        assert_eq!(["Sea", "Star-Sea 2", "Banana", "!"].map(|n| l.find(d.path(), n).map(|i| i.w)), [Some(30), Some(20), None, None]);
    }
}
