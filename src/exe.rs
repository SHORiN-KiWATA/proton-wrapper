//! Icons out of Windows programs and libraries.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

use crate::image::{Image, best, inside};

/// The largest piece that's read at once. No icon needs more.
const MOST: usize = 16 << 20;

/// A program's file, and where the parts of its memory are in it: address, size and place.
struct Exe { file: File, parts: Vec<(usize, usize, u64)>, resources: usize }

fn u16_at(b: &[u8], i: usize) -> Option<usize> { Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize) }
fn u32_at(b: &[u8], i: usize) -> Option<usize> { Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize) }
fn piece(f: &File, at: u64, n: usize) -> Option<Vec<u8>> {
    // Before making room for it, as what's said of its size may be anything.
    if n > MOST || at.checked_add(n as u64)? > f.metadata().ok()?.len() { return None; }
    let mut b = vec![0; n];
    f.read_exact_at(&mut b, at).ok()?;
    Some(b)
}

impl Exe {
    fn open(p: &Path) -> Option<Self> {
        let file = crate::paths::open(p)?;
        let start = piece(&file, 0, 64)?;
        if !start.starts_with(b"MZ") { return None; }
        let at = u32_at(&start, 0x3c)? as u64;
        let head = piece(&file, at, 24)?;
        if !head.starts_with(b"PE\0\0") { return None; }
        let (count, size) = (u16_at(&head, 6)?.min(96), u16_at(&head, 20)?);
        let more = piece(&file, at + 24, size)?;
        let dirs = match u16_at(&more, 0)? { 0x10b => 96, 0x20b => 112, _ => return None };
        let resources = u32_at(&more, dirs + 16)?;
        if resources == 0 { return None; }
        let table = piece(&file, at + 24 + size as u64, count * 40)?;
        // Some are cut short, and only as much as there is can be read.
        let parts = table.as_chunks::<40>().0.iter().filter_map(|s| Some((u32_at(s, 12)?, u32_at(s, 16)?, u32_at(s, 20)? as u64))).collect();
        Some(Exe { file, parts, resources })
    }
    fn at(&self, address: usize, n: usize) -> Option<Vec<u8>> {
        let (start, _, place) = self.parts.iter().find(|p| address >= p.0 && address - p.0 < p.1)?;
        piece(&self.file, place + (address - start) as u64, n)
    }
    /// What's in a folder of the resources: the number of each, or none if it has a name, and where it is.
    fn list(&self, at: usize) -> Option<Vec<(Option<usize>, usize)>> {
        let h = self.at(self.resources.checked_add(at)?, 16)?;
        let n = (u16_at(&h, 12)? + u16_at(&h, 14)?).min(8192);
        let b = self.at(self.resources + at + 16, n * 8)?;
        Some(b.as_chunks::<8>().0.iter().filter_map(|e| { let id = u32_at(e, 0)?; Some(((id >> 31 == 0).then_some(id), u32_at(e, 4)?)) }).collect())
    }
    fn dir(at: usize) -> Option<usize> { (at >> 31 == 1).then_some(at & 0x7fff_ffff) }
    fn kind(&self, id: usize) -> Option<Vec<(Option<usize>, usize)>> { self.list(Self::dir(self.list(0)?.iter().find(|e| e.0 == Some(id))?.1)?) }
    /// The first of a thing's languages.
    fn data(&self, at: usize) -> Option<Vec<u8>> {
        let leaf = match Self::dir(at) { Some(d) => self.list(d)?.first()?.1, None => at };
        let e = self.at(self.resources.checked_add(leaf)?, 16)?;
        self.at(u32_at(&e, 0)?, u32_at(&e, 4)?)
    }
    /// `index` counts from the first icon, and if it's negative it's the icon's own number.
    fn icon(&self, index: i32) -> Option<Image> {
        let groups = self.kind(14)?;
        let at = if index < 0 { groups.iter().find(|g| g.0 == Some(index.unsigned_abs() as usize)) } else { groups.get(index as usize) }?.1;
        let (group, icons) = (self.data(at)?, self.kind(3)?);
        best(&group, 14).into_iter().find_map(|e| { let id = u16_at(e, 12)?; inside(&self.data(icons.iter().find(|i| i.0 == Some(id))?.1)?) })
    }
}

pub fn icon(p: &Path, index: i32) -> Option<Image> { Exe::open(p)?.icon(index) }

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::image::tests::{dib, sample};

    /// A program with nothing but icons: for each group its number and its pictures.
    pub fn make(groups: &[(u32, Vec<Vec<u8>>)]) -> Vec<u8> {
        let w = |v: &[u32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let all: Vec<&Vec<u8>> = groups.iter().flat_map(|g| &g.1).collect();
        // Three folders deep: the kind, the number and the language.
        let (n, m) = (all.len() as u32, groups.len() as u32);
        let dir = |n: u32| w(&[0, 0, 0, n << 16]);
        let (icons, lists) = (32, 32 + 16 + n * 8);
        let langs = lists + 16 + m * 8;
        let leaves = langs + (n + m) * 24;
        let mut data = leaves + (n + m) * 16;
        let mut res = [dir(2), w(&[3, icons | 1 << 31, 14, lists | 1 << 31])].concat();
        res.extend(dir(n));
        for i in 0..n { res.extend(w(&[i + 1, (langs + i * 24) | 1 << 31])); }
        res.extend(dir(m));
        for (i, g) in groups.iter().enumerate() { res.extend(w(&[g.0, (langs + (n + i as u32) * 24) | 1 << 31])); }
        for i in 0..n + m { res.extend(dir(1)); res.extend(w(&[1033, leaves + i * 16])); }
        let mut id = 0;
        let heads: Vec<Vec<u8>> = groups.iter().map(|g| { let mut b: Vec<u8> = vec![0, 0, 1, 0, g.1.len() as u8, 0]; for d in &g.1 { id += 1; let s = d[4]; b.extend([s, s, 0, 0, 1, 0, 32, 0]); b.extend((d.len() as u32).to_le_bytes()); b.extend([id, 0]); } b }).collect();
        let bodies: Vec<&Vec<u8>> = all.into_iter().chain(&heads).collect();
        for b in &bodies { res.extend(w(&[0x1000 + data, b.len() as u32, 0, 0])); data += b.len() as u32; }
        for b in bodies { res.extend(b); }
        let mut f = b"MZ".to_vec();
        f.resize(0x3c, 0);
        f.extend(w(&[0x40]));
        f.extend(b"PE\0\0");
        f.extend([0x64, 0x86, 1, 0]);
        f.extend(w(&[0, 0, 0]));
        f.extend([240, 0, 0, 0]);
        let mut more = vec![0u8; 240];
        more[..2].copy_from_slice(&[0x0b, 2]);
        more[128..132].copy_from_slice(&0x1000u32.to_le_bytes());
        f.extend(more);
        f.extend(b".rsrc\0\0\0");
        f.extend(w(&[res.len() as u32, 0x1000, res.len() as u32, 0x200, 0, 0, 0, 0]));
        f.resize(0x200, 0);
        f.extend(res);
        f
    }

    #[test]
    fn icons_by_place_and_number() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.exe");
        let (a, b, c) = (sample(16, 16), sample(32, 32), sample(24, 24));
        let f = make(&[(5, vec![dib(&a), dib(&b)]), (9, vec![dib(&c)])]);
        std::fs::write(&p, &f).unwrap();
        assert_eq!([0, 1, 2, -9, -5, -1].map(|i| icon(&p, i).map(|i| i.w)), [Some(32), Some(24), None, Some(24), Some(32), None]);
        assert_eq!(icon(&p, 0), Some(b));
        let mut seed = 5u32;
        for k in 0..3000 {
            let mut c = f.clone();
            for _ in 0..3 { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); c[(seed >> 8) as usize % 0x400] = seed as u8; }
            if k % 4 == 0 { c.truncate((seed >> 8) as usize % f.len()); }
            std::fs::write(&p, &c).unwrap();
            for i in [0, 1, -9] { icon(&p, i); }
        }
    }
}
