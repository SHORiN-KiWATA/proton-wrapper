//! Pictures as programs carry them: PNG, and the older kind in icon files. What's read may be damaged or made to do harm.

use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;

/// No icon is larger than this.
const MOST: usize = 2048;

/// Red, green, blue and how solid it is, for each pixel.
#[derive(Clone, PartialEq, Debug)]
pub struct Image { pub w: usize, pub h: usize, pub data: Vec<u8> }

fn be(b: &[u8], i: usize) -> Option<usize> { Some(u32::from_be_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize) }
fn le16(b: &[u8], i: usize) -> Option<usize> { Some(u16::from_le_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?) as usize) }
fn le32(b: &[u8], i: usize) -> Option<usize> { Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize) }
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

impl Image {
    /// A PNG, or the largest picture of an icon file.
    pub fn read(b: &[u8]) -> Option<Image> { if b.starts_with(PNG) { png(b) } else { ico(b) } }

    /// At most this many pixels wide and high.
    pub fn within(self, most: usize) -> Image {
        let side = self.w.max(self.h);
        if side <= most { return self; }
        let of = |v: usize| (v * most).div_ceil(side).clamp(1, most);
        self.scaled(of(self.w), of(self.h))
    }

    /// At another size, smoothly.
    pub fn scaled(&self, w: usize, h: usize) -> Image {
        if (w, h) == (self.w, self.h) || self.w == 0 || self.h == 0 { return self.clone(); }
        // What's behind see-through pixels doesn't count.
        let from: Vec<[f32; 4]> = self.data.as_chunks::<4>().0.iter().map(|p| { let a = p[3] as f32; [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a] }).collect();
        let across = along(&from, self.w, self.h, w);
        let down = along(&across, self.h, w, h);
        let data = down.iter().flat_map(|p| { let c = |v: f32| if p[3] > 0.0 { (v / p[3]).round().clamp(0.0, 255.0) as u8 } else { 0 }; [c(p[0]), c(p[1]), c(p[2]), p[3].round().clamp(0.0, 255.0) as u8] }).collect();
        Image { w, h, data }
    }

    pub fn png(&self) -> Vec<u8> {
        let mut raw = Vec::with_capacity(self.data.len() + self.h);
        for r in self.data.chunks_exact(self.w.max(1) * 4) { raw.push(1); raw.extend(r.iter().enumerate().map(|(i, v)| v.wrapping_sub(if i < 4 { 0 } else { r[i - 4] }))); }
        let mut out = PNG.to_vec();
        let mut put = |kind: &[u8], data: &[u8]| { let part = [kind, data].concat(); out.extend((data.len() as u32).to_be_bytes()); out.extend(&part); out.extend(crc(&part).to_be_bytes()); };
        put(b"IHDR", &[&(self.w as u32).to_be_bytes()[..], &(self.h as u32).to_be_bytes(), &[8, 6, 0, 0, 0]].concat());
        put(b"IDAT", &compress_to_vec_zlib(&raw, 6));
        put(b"IEND", &[]);
        out
    }
}

/// Rows of `n` pixels turned into rows of `to`, and those into columns, so that doing it twice does both ways.
fn along(v: &[[f32; 4]], n: usize, rows: usize, to: usize) -> Vec<[f32; 4]> {
    let (step, mut out) = (n as f32 / to as f32, vec![[0.0; 4]; to * rows]);
    let reach = step.max(1.0);
    for x in 0..to {
        let mid = (x as f32 + 0.5) * step - 0.5;
        let (a, z) = ((mid - reach).ceil().max(0.0) as usize, ((mid + reach).floor() as usize).min(n - 1));
        let share: Vec<f32> = (a..=z).map(|i| (1.0 - (i as f32 - mid).abs() / reach).max(0.0)).collect();
        let all: f32 = share.iter().sum::<f32>().max(1e-6);
        for y in 0..rows { let o = &mut out[x * rows + y]; for (i, s) in share.iter().enumerate() { let p = &v[y * n + a + i]; for c in 0..4 { o[c] += p[c] * s / all; } } }
    }
    out
}

fn crc(b: &[u8]) -> u32 { !b.iter().fold(!0u32, |c, v| (0..8).fold(c ^ *v as u32, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xedb88320 } else { c >> 1 })) }

fn png(b: &[u8]) -> Option<Image> {
    let (mut at, mut data, mut colours, mut clear) = (8, vec![], &[][..], &[][..]);
    let (w, h) = (be(b, 16)?, be(b, 20)?);
    let (&depth, &kind, &laced) = (b.get(24)?, b.get(25)?, b.get(28)?);
    if w == 0 || h == 0 || w > MOST || h > MOST { return None; }
    while let Some(n) = be(b, at) {
        let part = b.get(at + 8..(at + 8).checked_add(n)?.min(b.len()))?;
        match &b[at + 4..at + 8] { b"IDAT" => data.extend_from_slice(part), b"PLTE" => colours = part, b"tRNS" => clear = part, b"IEND" => break, _ => {} }
        at = at + 12 + n;
    }
    let depth = depth as usize;
    let parts = match (kind, depth) { (0, 1 | 2 | 4 | 8 | 16) => 1, (2, 8 | 16) => 3, (3, 1 | 2 | 4 | 8) => 1, (4, 8 | 16) => 2, (6, 8 | 16) => 4, _ => return None };
    let wide = |w: usize| (w * parts * depth).div_ceil(8);
    // From left and top, and how far apart, for each of the passes.
    let passes: &[[usize; 4]] = if laced == 1 { &[[0, 0, 8, 8], [4, 0, 8, 8], [0, 4, 4, 8], [2, 0, 4, 4], [0, 2, 2, 4], [1, 0, 2, 2], [0, 1, 1, 2]] } else { &[[0, 0, 1, 1]] };
    let size = |p: &[usize; 4]| (w.saturating_sub(p[0]).div_ceil(p[2]), h.saturating_sub(p[1]).div_ceil(p[3]));
    let most: usize = passes.iter().map(|p| { let (w, h) = size(p); if w == 0 { 0 } else { (wide(w) + 1) * h } }).sum();
    // One that ends early or goes on for too long still shows what it has.
    let raw = match decompress_to_vec_zlib_with_limit(&data, most) { Ok(v) => v, Err(e) => e.output };
    let mut raw = &raw[..];
    let mut out = vec![0u8; w * h * 4];
    let back = (parts * depth).div_ceil(8);
    for p in passes {
        let (pw, ph) = size(p);
        if pw == 0 { continue; }
        let mut last = vec![0u8; wide(pw)];
        for y in 0..ph {
            if raw.len() < last.len() + 1 { return if y == 0 && p[..2] == [0, 0] { None } else { Some(Image { w, h, data: out }) }; }
            let (line, rest) = raw.split_at(last.len() + 1);
            raw = rest;
            let mut row = line[1..].to_vec();
            for i in 0..row.len() {
                let (a, u, c) = (if i >= back { row[i - back] } else { 0 }, last[i], if i >= back { last[i - back] } else { 0 });
                let add = match line[0] {
                    0 => 0, 1 => a, 2 => u, 3 => ((a as u16 + u as u16) / 2) as u8,
                    4 => { let q = a as i32 + u as i32 - c as i32; let (x, y, z) = ((q - a as i32).abs(), (q - u as i32).abs(), (q - c as i32).abs()); if x <= y && x <= z { a } else if y <= z { u } else { c } }
                    _ => return None,
                };
                row[i] = row[i].wrapping_add(add);
            }
            let get = |i: usize| match depth { 8 => row[i], 16 => row[i * 2], d => (row[i * d / 8] >> (8 - d - i * d % 8)) & ((1 << d) - 1) };
            // The colour that's see-through, for pictures that can't say it of each pixel.
            let none = |v: &[u8]| clear.len() >= v.len() * 2 && v.iter().enumerate().all(|(i, v)| if depth == 16 { clear[i * 2] == *v } else { clear[i * 2 + 1] == *v });
            for x in 0..pw {
                let v: [u8; 4] = match kind {
                    0 => { let v = get(x); let g = if depth < 8 { (v as usize * 255 / ((1 << depth) - 1)) as u8 } else { v }; [g, g, g, if none(&[v]) { 0 } else { 255 }] }
                    2 => { let v = [get(x * 3), get(x * 3 + 1), get(x * 3 + 2)]; [v[0], v[1], v[2], if none(&v) { 0 } else { 255 }] }
                    3 => { let i = get(x) as usize; let c = colours.get(i * 3..i * 3 + 3).unwrap_or(&[0; 3]); [c[0], c[1], c[2], clear.get(i).copied().unwrap_or(255)] }
                    4 => { let g = get(x * 2); [g, g, g, get(x * 2 + 1)] }
                    _ => [get(x * 4), get(x * 4 + 1), get(x * 4 + 2), get(x * 4 + 3)],
                };
                let i = ((p[1] + y * p[3]) * w + p[0] + x * p[2]) * 4;
                out[i..i + 4].copy_from_slice(&v);
            }
            last = row;
        }
    }
    Some(Image { w, h, data: out })
}

/// Orders the pictures of an icon, best first: the largest, then the one with the most colours. `size` is how long each one's description is.
pub fn best(list: &[u8], size: usize) -> Vec<&[u8]> {
    let side = |b: u8| if b == 0 { 256 } else { b as usize };
    let n = le16(list, 4).unwrap_or(0).min(256);
    let mut v: Vec<&[u8]> = list.get(6..).unwrap_or_default().chunks_exact(size).take(n).collect();
    v.sort_by_key(|e| std::cmp::Reverse((side(e[0]) * side(e[1]), u16::from_le_bytes([e[6], e[7]]))));
    v
}
fn ico(b: &[u8]) -> Option<Image> {
    if le16(b, 0)? != 0 || le16(b, 2)? != 1 { return None; }
    best(b, 16).into_iter().find_map(|e| { let (n, at) = (le32(e, 8)?, le32(e, 12)?); inside(b.get(at..at.checked_add(n)?.min(b.len()))?) })
}
/// One picture as it is in an icon file or a program: a PNG, or a bitmap with a mask below it.
pub fn inside(b: &[u8]) -> Option<Image> {
    if b.starts_with(PNG) { return png(b); }
    let (head, w, h, depth, packed) = (le32(b, 0)?, le32(b, 4)?, le32(b, 8)? / 2, le16(b, 14)?, le32(b, 16)?);
    if head < 40 || w == 0 || h == 0 || w > MOST || h > MOST || !matches!(packed, 0 | 3) || !matches!(depth, 1 | 4 | 8 | 16 | 24 | 32) { return None; }
    let count = if depth > 8 { 0 } else { match le32(b, 32)? { 0 => 1 << depth, n => n.min(1 << depth) } };
    let from = head.checked_add(if packed == 3 && head == 40 { 12 } else { 0 })?;
    let colours = b.get(from..from + count * 4)?;
    let row = |bits: usize| (w * bits).div_ceil(32) * 4;
    let (at, wide) = (from + count * 4, row(depth));
    let px = b.get(at..at.checked_add(wide * h)?)?;
    let mask = b.get(at + wide * h..).unwrap_or_default();
    let solid = depth == 32 && px.chunks_exact(wide).any(|r| r[..w * 4].as_chunks::<4>().0.iter().any(|p| p[3] != 0));
    let mut data = Vec::with_capacity(w * h * 4);
    for y in (0..h).rev() {
        let r = &px[y * wide..][..wide];
        for x in 0..w {
            let hidden = mask.get(y * row(1) + x / 8).is_some_and(|m| m >> (7 - x % 8) & 1 != 0);
            let (c, a) = match depth {
                32 => ([r[x * 4 + 2], r[x * 4 + 1], r[x * 4]], solid.then_some(r[x * 4 + 3])),
                24 => ([r[x * 3 + 2], r[x * 3 + 1], r[x * 3]], None),
                16 => { let v = r[x * 2] as usize | (r[x * 2 + 1] as usize) << 8; ([10, 5, 0].map(|s| ((v >> s & 31) * 255 / 31) as u8), None) }
                d => { let i = (r[x * d / 8] >> (8 - d - x * d % 8)) as usize & ((1 << d) - 1); let c = colours.get(i * 4..i * 4 + 3).unwrap_or(&[0; 3]); ([c[2], c[1], c[0]], None) }
            };
            data.extend([c[0], c[1], c[2], a.unwrap_or(if hidden { 0 } else { 255 })]);
        }
    }
    Some(Image { w, h, data })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn sample(w: usize, h: usize) -> Image { Image { w, h, data: (0..w * h).flat_map(|i| [(i % w * 7) as u8, (i / w * 5) as u8, 90, if i % 5 == 0 { 0 } else { 255 }]).collect() } }
    /// A bitmap as icons have them.
    pub fn dib(i: &Image) -> Vec<u8> {
        let mut b: Vec<u8> = [40u32, i.w as u32, i.h as u32 * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        for r in i.data.chunks_exact(i.w * 4).rev() { for p in r.as_chunks::<4>().0 { b.extend([p[2], p[1], p[0], p[3]]); } }
        b.extend(vec![0; i.w.div_ceil(32) * 4 * i.h]);
        b
    }
    pub fn icon(v: &[Vec<u8>], sides: &[u8]) -> Vec<u8> {
        let (mut b, mut at) = ([0u16, 1, v.len() as u16].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(), 6 + 16 * v.len());
        for (d, s) in v.iter().zip(sides) { b.extend([*s, *s, 0, 0, 1, 0, 32, 0]); b.extend((d.len() as u32).to_le_bytes()); b.extend((at as u32).to_le_bytes()); at += d.len(); }
        b.extend(v.concat());
        b
    }

    #[test]
    fn pictures_come_back() {
        let i = sample(40, 33);
        assert_eq!(Image::read(&i.png()), Some(i.clone()));
        assert_eq!(inside(&dib(&i)), Some(i.clone()));
        let small = sample(16, 16);
        assert_eq!(Image::read(&icon(&[dib(&small), i.png()], &[16, 40])), Some(i.clone()));
        // The best one is damaged, so it's the next.
        assert_eq!(Image::read(&icon(&[dib(&small), i.png()[..60].into()], &[16, 40])), Some(small));
    }
    #[test]
    fn few_colours_and_a_mask() {
        let mut b: Vec<u8> = [40u32, 2, 4, 1 | 1 << 16, 0, 0, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        b.extend([0, 0, 200, 0, 9, 8, 7, 0]);
        b.extend([0b0100_0000, 0, 0, 0, 0b1000_0000, 0, 0, 0]);
        b.extend([0b1000_0000, 0, 0, 0, 0, 0, 0, 0]);
        let i = inside(&b).unwrap();
        assert_eq!(i.data, [[7, 8, 9, 255], [200, 0, 0, 255], [200, 0, 0, 0], [7, 8, 9, 255]].concat());
    }
    #[test]
    fn sizes() {
        let i = Image { w: 256, h: 256, data: [10, 200, 30, 255].repeat(65536) };
        for (w, h) in [(76, 76), (1, 1), (300, 20)] { let s = i.scaled(w, h); assert!(s.data.len() == w * h * 4 && s.data.chunks(4).all(|p| p == [10, 200, 30, 255])); }
        assert_eq!((sample(600, 300).within(256).w, sample(600, 300).within(256).h, sample(9, 9).within(256).w), (256, 128, 9));
        // Nothing of what's hidden shines through at the edge.
        let mut half = Image { w: 4, h: 1, data: [[0, 0, 0, 0], [0, 0, 0, 0], [255, 0, 0, 255], [255, 0, 0, 255]].concat() };
        half = half.scaled(3, 1);
        assert!(half.data.chunks(4).all(|p| p[3] == 0 || p[0] == 255), "{half:?}");
    }
    #[test]
    fn damaged_ones_do_no_harm() {
        let i = sample(17, 9);
        let mut seed = 3u32;
        for b in [i.png(), dib(&i), icon(&[dib(&i), i.png()], &[17, 9])] {
            for n in 0..b.len() { Image::read(&b[..n]); inside(&b[..n]); }
            for k in 0..b.len().min(80) { for v in [0, 1, 0x7f, 0xff] { let mut c = b.clone(); c[k] = v; Image::read(&c); inside(&c); } }
            for _ in 0..5000 { let mut c = b.clone(); for _ in 0..4 { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); let n = c.len(); c[(seed >> 8) as usize % n] = seed as u8; } Image::read(&c); inside(&c); }
        }
    }
}
