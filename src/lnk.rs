//! Windows shortcuts. They come with programs from anywhere, so nothing in them is taken for granted.

use std::ffi::CStr;
use std::path::{Path, PathBuf};

use crate::paths::{expand, name};
use crate::prefix::users;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Link { pub target: String, pub args: String, pub icon: String, /** Which icon of that file: its place, or if negative its number there. */ pub index: i32 }

fn u16_at(b: &[u8], i: usize) -> Option<usize> { Some(u16::from_le_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?) as usize) }
fn u32_at(b: &[u8], i: usize) -> Option<usize> { Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize) }
fn upto_zero(b: &[u8]) -> &[u8] { b.split(|c| *c == 0).next().unwrap_or(b) }
fn wide(b: &[u8]) -> String { let v: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect(); char::decode_utf16(v).filter_map(Result::ok).collect() }
fn wide_upto_zero(b: &[u8]) -> String { wide(&b[..b.chunks_exact(2).position(|c| c == [0, 0]).map_or(b.len() / 2, |i| i) * 2]) }

/// What strings that aren't Unicode are in. Wine picks it by the locale, as Windows does by the system's language.
fn codepage(lang: &str) -> &'static CStr {
    let l = lang.to_lowercase();
    [("zh_tw", c"CP950"), ("zh_hk", c"CP950"), ("zh", c"CP936"), ("ja", c"CP932"), ("ko", c"CP949")].iter().find(|c| l.starts_with(c.0)).map_or(c"CP1252", |c| c.1)
}
fn ansi(b: &[u8]) -> String {
    if b.is_ascii() { return String::from_utf8_lossy(b).into_owned(); }
    let lang = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty())).unwrap_or_default();
    decode(b, codepage(&lang))
}
/// By the C library, with a mark for each byte that makes no sense.
fn decode(b: &[u8], from: &CStr) -> String {
    let mut out = vec![0u8; b.len() * 4 + 16];
    // SAFETY: both buffers outlive the calls, which are told how long they are.
    unsafe {
        let c = libc::iconv_open(c"UTF-8".as_ptr(), from.as_ptr());
        if c as isize == -1 { return String::from_utf8_lossy(b).into_owned(); }
        let (mut i, mut n, mut o, mut left) = (b.as_ptr() as *mut libc::c_char, b.len(), out.as_mut_ptr().cast::<libc::c_char>(), out.len());
        while n > 0 && libc::iconv(c, &mut i, &mut n, &mut o, &mut left) == usize::MAX && n > 0 && left > 8 {
            for m in "\u{fffd}".bytes() { *o = m as libc::c_char; o = o.add(1); left -= 1; }
            i = i.add(1);
            n -= 1;
        }
        libc::iconv_close(c);
        let used = out.len() - left;
        out.truncate(used);
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The end of a path, put on it unless it's there already.
fn join(base: Vec<u8>, end: &[u8]) -> Vec<u8> {
    let low = |b: &[u8]| b.to_ascii_lowercase();
    if end.is_empty() || base.is_empty() || low(&base).ends_with(&low(end)) { return base; }
    let cut = |b: &u8| b"\\/".contains(b);
    let n = base.iter().rposition(|b| !cut(b)).map_or(0, |i| i + 1);
    [&base[..n], b"\\", &end[end.iter().position(|b| !cut(b)).unwrap_or(end.len())..]].concat()
}

/// The Unicode name a file has in the block at its item's end: the last string there.
fn long_name(item: &[u8]) -> String {
    let find = || {
        if item.len() < 20 { return None; }
        let (start, end) = (u16_at(item, item.len() - 2)?, item.len() - 4);
        if start < 14 || start >= end || start + u16_at(item, start)? != item.len() || item[end..end + 2] != [0, 0] { return None; }
        let mut from = end;
        while from >= start + 10 && item[from - 2..from] != [0, 0] { from -= 2; }
        Some(wide(&item[from..end]))
    };
    find().unwrap_or_default()
}
/// The target as the list of items spells it: a drive, then each folder and the file.
fn from_items(mut b: &[u8]) -> String {
    let mut parts: Vec<String> = vec![];
    while let Some(size) = u16_at(b, 0).filter(|s| *s >= 3 && *s <= b.len()) {
        let (item, rest) = b.split_at(size);
        b = rest;
        match (item[2] & 0x70, parts.is_empty()) {
            // The computer itself.
            (0x10, true) => {}
            (0x20, true) => parts.push(String::from_utf8_lossy(upto_zero(&item[3..])).trim_end_matches('\\').into()),
            (0x30, false) => { let n = Some(long_name(item)).filter(|n| !n.is_empty()).unwrap_or_else(|| ansi(upto_zero(item.get(14..).unwrap_or_default()))); if n.is_empty() { return n; } parts.push(n); }
            _ => return String::new(),
        }
    }
    if parts.len() > 1 { parts.join("\\") } else { String::new() }
}

pub fn parse(b: &[u8]) -> Link {
    let mut out = Link::default();
    if b.len() < 0x4c || b[..4] != *b"L\0\0\0" { return out; }
    let flags = u32_at(b, 0x14).unwrap_or(0);
    out.index = u32_at(b, 0x38).unwrap_or(0) as u32 as i32;
    parse_rest(b, flags, &mut out);
    out
}
fn parse_rest(b: &[u8], flags: usize, out: &mut Link) -> Option<()> {
    let mut at = 0x4c;
    let rest = |at: usize, len: usize| b.get(at..).map(|r| &r[..len.min(r.len())]);
    let mut items: &[u8] = &[];
    if flags & 1 != 0 { let n = u16_at(b, at)?; items = rest(at + 2, n)?; at += 2 + n; }
    let (mut plain, mut unicode) = (vec![], String::new());
    if flags & 2 != 0 {
        let n = u32_at(b, at)?;
        let info = rest(at, n)?;
        let part = |i: usize| u32_at(info, i).filter(|o| *o > 0).and_then(|o| info.get(o..)).unwrap_or_default();
        if info.len() >= 0x1c {
            plain = join(upto_zero(part(16)).to_vec(), upto_zero(part(24)));
            if u32_at(info, 4)? >= 0x24 && info.len() >= 0x24 { unicode = String::from_utf8_lossy(&join(wide_upto_zero(part(28)).into(), wide_upto_zero(part(32)).as_bytes())).into_owned(); }
        }
        at = at.checked_add(n)?;
    }
    // Wine writes this path only in a code page, which needn't be the locale's, while the items have every name in Unicode.
    out.target = if !unicode.is_empty() { unicode } else if !plain.is_empty() && plain.is_ascii() { ansi(&plain) } else { Some(from_items(items)).filter(|t| !t.is_empty()).unwrap_or_else(|| ansi(&plain)) };
    for flag in [4, 8, 0x10, 0x20, 0x40] {
        if flags & flag == 0 { continue; }
        let n = u16_at(b, at)?;
        let size = if flags & 0x80 != 0 { n * 2 } else { n };
        let raw = rest(at + 2, size)?;
        at += 2 + size;
        let s = if flags & 0x80 != 0 { wide(raw) } else { ansi(raw) };
        let s = s.trim_end_matches('\0');
        if flag == 0x20 { out.args = s.into(); } else if flag == 0x40 { out.icon = s.into(); }
    }
    Some(())
}

/// What a shortcut says, if it can be read. Real ones have a few kilobytes at most.
pub fn read(p: &Path) -> Link {
    use std::io::Read;
    let mut b = vec![];
    if std::fs::File::open(p).and_then(|f| f.take(1 << 20).read_to_end(&mut b)).is_err() { return Link::default(); }
    parse(&b)
}

/// The path as the disk spells it, since Windows doesn't mind the case.
pub fn on_disk(p: &Path) -> PathBuf {
    if p.exists() { return p.into(); }
    let mut now = PathBuf::from("/");
    for c in p.components().skip(1) {
        let next = now.join(c);
        now = if next.exists() { next } else {
            let want = c.as_os_str().to_string_lossy().to_lowercase();
            match std::fs::read_dir(&now).into_iter().flatten().flatten().find(|e| e.file_name().to_string_lossy().to_lowercase() == want) { Some(e) => e.path(), None => return p.into() }
        };
    }
    now
}

/// Where a Windows path is on this disk.
pub fn to_linux(prefix: &Path, path: &str) -> Option<PathBuf> {
    let path = path.trim().trim_matches('"');
    if path.is_empty() || path.contains('\0') { return None; }
    let c = prefix.join("pfx/drive_c");
    let mut path = path.to_owned();
    if path.contains('%') {
        let user = users(&c).first().map_or("steamuser".into(), |u| name(u));
        path = with_variables(&path, &format!("C:\\users\\{user}"));
    }
    let path = path.replace('/', "\\");
    if let [drive, b':', b'\\', ..] = *path.as_bytes() && drive.is_ascii() {
        let rest = path[3..].replace('\\', "/");
        let rest = rest.trim_start_matches('/');
        return Some(on_disk(&if drive.eq_ignore_ascii_case(&b'c') { c.join(rest) } else { prefix.join("pfx/dosdevices").join(format!("{}:", drive.to_ascii_lowercase() as char)).join(rest) }));
    }
    // One of ours, which has no backslashes.
    let path = path.replace('\\', "/");
    (path.starts_with('/') && !path.starts_with("//") || path.starts_with("~/")).then(|| expand(Path::new(&path)))
}
fn with_variables(s: &str, profile: &str) -> String {
    let of = |n: &str| Some(match n.to_lowercase().as_str() {
        "systemroot" | "windir" => "C:\\windows".into(), "systemdrive" => "C:".into(), "programfiles" | "programw6432" => "C:\\Program Files".into(), "programfiles(x86)" => "C:\\Program Files (x86)".into(),
        "programdata" | "allusersprofile" => "C:\\ProgramData".into(), "public" => "C:\\users\\Public".into(), "userprofile" => profile.to_owned(), "appdata" => format!("{profile}\\AppData\\Roaming"), "localappdata" => format!("{profile}\\AppData\\Local"),
        _ => return None,
    });
    let (mut out, mut rest) = (String::new(), s);
    while let Some((a, b)) = rest.split_once('%') {
        out += a;
        match b.split_once('%').filter(|n| !n.0.is_empty()) {
            Some((n, after)) => { match of(n) { Some(v) => out += &v, None => { out += "%"; out += n; out += "%"; } } rest = after; }
            None => { out += "%"; rest = b; }
        }
    }
    out + rest
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A shortcut as Wine writes it.
    pub fn make(target: &str, args: &str, icon: &str, index: i32) -> Vec<u8> {
        let mut b = vec![0; 0x4c];
        b[0] = b'L';
        b[0x14..0x18].copy_from_slice(&(0x82u32 | if args.is_empty() { 0 } else { 0x20 } | if icon.is_empty() { 0 } else { 0x40 }).to_le_bytes());
        b[0x38..0x3c].copy_from_slice(&index.to_le_bytes());
        let w = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let path = [w(target), vec![0, 0]].concat();
        let info: Vec<u32> = vec![0x24 + 2 + path.len() as u32, 0x24, 1, 0, 0x24, 0, 0x25, 0x26, 0x24 + path.len() as u32];
        b.extend(info.iter().flat_map(|v| v.to_le_bytes()));
        b.extend([0, 0]);
        b.extend(path);
        for s in [args, icon] { if !s.is_empty() { b.extend((s.encode_utf16().count() as u16).to_le_bytes()); b.extend(w(s)); } }
        b
    }

    #[test]
    fn shortcuts() {
        let b = make("C:\\Program Files\\极速\\a.exe", "-w \"x y\"", "%SystemRoot%\\x.dll", -7);
        assert_eq!(parse(&b), Link { target: "C:\\Program Files\\极速\\a.exe".into(), args: "-w \"x y\"".into(), icon: "%SystemRoot%\\x.dll".into(), index: -7 });
    }
    #[test]
    fn damaged_ones_do_no_harm() {
        let b = make("C:\\a.exe", "-x", "C:\\i.ico", 0);
        for n in 0..b.len() { parse(&b[..n]); }
        // Every size and offset there is, turned into the worst it can be.
        for i in 0..b.len() { for v in [0, 0x7f, 0x80, 0xff] { let mut c = b.clone(); c[i] = v; parse(&c); let n = c.len(); if i + 4 <= n { c[i..i + 4].fill(v); parse(&c); } } }
        let mut seed = 7u32;
        for _ in 0..20000 { let mut c = b.clone(); for _ in 0..6 { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); let i = seed as usize >> 8; let n = c.len(); c[i % n] = seed as u8; } c[0x14] |= 0x7f; parse(&c); }
    }
    #[test]
    fn code_pages() {
        assert_eq!((decode(b"\xbc\xab\xcb\xd9", codepage("zh_CN.UTF-8")), decode(b"caf\xe9", codepage("fr_FR"))), ("极速".into(), "café".into()));
        assert_eq!(decode(b"a\xff\xffb", c"CP936").chars().filter(|c| *c == '\u{fffd}').count(), 2);
    }
    #[test]
    fn windows_paths() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let c = p.join("pfx/drive_c");
        std::fs::create_dir_all(c.join("Program Files/Game")).unwrap();
        std::fs::create_dir_all(c.join("users/me/AppData")).unwrap();
        std::fs::write(c.join("Program Files/Game/Run.EXE"), "").unwrap();
        let l = |s: &str| to_linux(p, s);
        assert_eq!(l("\"c:\\program files/GAME\\run.exe\""), Some(c.join("Program Files/Game/Run.EXE")));
        assert_eq!(l("%ProgramFiles%\\Game\\none.exe"), Some(c.join("Program Files/Game/none.exe")));
        assert_eq!(l("%APPDATA%\\x %no% 5%"), Some(c.join("users/me/AppData/Roaming/x %no% 5%")));
        assert_eq!(l("Z:\\a\\b"), Some(p.join("pfx/dosdevices/z:/a/b")));
        assert_eq!((l("/usr/x"), l(""), l("relative\\x"), l("::{645FF040}"), l("\\\\server\\x")), (Some("/usr/x".into()), None, None, None, None));
    }
}
