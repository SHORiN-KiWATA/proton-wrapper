//! As much of D-Bus as it takes to call another program and hear its answer, and to be called.

use std::io::{self, Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::time::Duration;

/// No message for us is longer.
const MOST: usize = 4 << 20;

/// Values as they're sent. Each kind starts at a multiple of its size.
#[derive(Default)]
pub struct Out(Vec<u8>);
impl Out {
    fn pad(&mut self, n: usize) { while !self.0.len().is_multiple_of(n) { self.0.push(0); } }
    pub fn int(&mut self, v: u32) -> &mut Self { self.pad(4); self.0.extend(v.to_le_bytes()); self }
    pub fn text(&mut self, s: &str) -> &mut Self { self.int(s.len() as u32); self.0.extend(s.as_bytes()); self.0.push(0); self }
    pub fn kind(&mut self, s: &str) -> &mut Self { self.0.push(s.len() as u8); self.0.extend(s.as_bytes()); self.0.push(0); self }
    /// Things that begin at a multiple of `n`.
    pub fn list(&mut self, n: usize, f: impl FnOnce(&mut Self)) -> &mut Self {
        self.int(0);
        let at = self.0.len();
        self.pad(n);
        let from = self.0.len();
        f(self);
        let len = (self.0.len() - from) as u32;
        self.0[at - 4..at].copy_from_slice(&len.to_le_bytes());
        self
    }
    pub fn group(&mut self) -> &mut Self { self.pad(8); self }
    #[cfg(test)]
    pub fn done(self) -> Vec<u8> { self.0 }
    pub fn bytes(&mut self, b: &[u8]) -> &mut Self { self.list(1, |o| o.0.extend(b)) }
}

/// Values as they came.
pub struct In<'a> { b: &'a [u8], at: usize }
impl<'a> In<'a> {
    pub fn new(b: &'a [u8]) -> Self { In { b, at: 0 } }
    fn pad(&mut self, n: usize) { self.at = self.at.next_multiple_of(n); }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> { let v = self.b.get(self.at..self.at.checked_add(n)?)?; self.at += n; Some(v) }
    pub fn int(&mut self) -> Option<u32> { self.pad(4); Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    pub fn text(&mut self) -> Option<&'a str> { let n = self.int()? as usize; let s = self.take(n)?; self.take(1)?; std::str::from_utf8(s).ok() }
    pub fn kind(&mut self) -> Option<&'a str> { let n = self.take(1)?[0] as usize; let s = self.take(n)?; self.take(1)?; std::str::from_utf8(s).ok() }
    pub fn group(&mut self) { self.pad(8); }
    /// Where a list ends. Its things begin at a multiple of `n`.
    pub fn list(&mut self, n: usize) -> Option<usize> { let len = self.int()? as usize; self.pad(n); Some(self.at.checked_add(len)?.min(self.b.len())) }
    pub fn before(&self, end: usize) -> bool { self.at < end }
    /// Goes past the first value of this kind. What's left of the kind.
    pub fn skip<'k>(&mut self, k: &'k str, depth: u8) -> Option<&'k str> {
        if depth > 32 { return None; }
        let rest = k.get(1..)?;
        match k.as_bytes()[0] {
            b'y' => { self.take(1)?; }
            b'n' | b'q' => { self.pad(2); self.take(2)?; }
            b'b' | b'i' | b'u' | b'h' => { self.int()?; }
            b'x' | b't' | b'd' => { self.pad(8); self.take(8)?; }
            b's' | b'o' => { self.text()?; }
            b'g' => { self.kind()?; }
            b'v' => { let k = self.kind()?; self.skip(k, depth + 1)?; }
            b'a' => {
                let n = match rest.as_bytes().first()? { b'(' | b'{' | b'x' | b't' | b'd' => 8, b'y' | b'g' | b'v' => 1, b'n' | b'q' => 2, _ => 4 };
                let end = self.list(n)?;
                self.at = end;
                return Self::past(rest, depth);
            }
            b'(' | b'{' => { self.pad(8); let mut k = rest; while !k.starts_with([')', '}']) { k = self.skip(k, depth + 1)?; } return k.get(1..); }
            _ => return None,
        }
        Some(rest)
    }
    /// What's after the first of these kinds.
    fn past(k: &str, depth: u8) -> Option<&str> {
        if depth > 32 { return None; }
        let rest = k.get(1..)?;
        match k.as_bytes()[0] { b'a' => Self::past(rest, depth + 1), b'(' | b'{' => { let mut k = rest; while !k.starts_with([')', '}']) { k = Self::past(k, depth + 1)?; } k.get(1..) } _ => Some(rest) }
    }
}

/// What came: 1 is a call, 2 an answer, 3 a failure and 4 news.
#[derive(Default, Debug)]
pub struct Message { pub kind: u8, pub answers: u32, pub path: String, pub part: String, pub member: String, pub body: Vec<u8>, from: String, serial: u32, /** Nobody waits for an answer. */ quiet: bool }

pub struct Bus { s: UnixStream, serial: u32, /** What we're called there. */ pub name: String }
fn odd(s: &str) -> io::Error { io::Error::other(s.to_owned()) }

fn connect() -> io::Result<UnixStream> {
    let usual = || std::env::var("XDG_RUNTIME_DIR").map(|d| format!("unix:path={d}/bus")).unwrap_or_default();
    let all = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().filter(|a| !a.is_empty()).unwrap_or_else(usual);
    let mut last = odd("no session bus");
    for a in all.split(';') {
        let Some(parts) = a.strip_prefix("unix:") else { continue };
        let get = |k: &str| parts.split(',').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(|v| percent_encoding::percent_decode_str(v).collect::<Vec<u8>>());
        let r = if let Some(p) = get("path") { UnixStream::connect(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&p)) } else if let Some(n) = get("abstract") { SocketAddr::from_abstract_name(n).and_then(|a| UnixStream::connect_addr(&a)) } else { continue };
        match r { Ok(s) => return Ok(s), Err(e) => last = e }
    }
    Err(last)
}

impl Bus {
    /// The user's session.
    pub fn session() -> io::Result<Self> {
        let mut s = connect()?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        // SAFETY: only asks.
        let uid = unsafe { libc::getuid() }.to_string();
        let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
        s.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let mut line = vec![];
        while !line.ends_with(b"\r\n") { let mut b = [0]; s.read_exact(&mut b)?; line.push(b[0]); if line.len() > 512 { return Err(odd("no bus")); } }
        if !line.starts_with(b"OK ") { return Err(odd("not let in")); }
        s.write_all(b"BEGIN\r\n")?;
        let mut b = Bus { s, serial: 0, name: String::new() };
        let r = b.call(DBUS, "Hello", "", Out::default())?;
        b.name = In::new(&r.body).text().unwrap_or("").into();
        b.patience(Some(Duration::from_secs(25)));
        Ok(b)
    }
    pub fn stream(&self) -> io::Result<UnixStream> { self.s.try_clone() }
    /// How long to wait for a message. None is for ever.
    pub fn patience(&self, d: Option<Duration>) { self.s.set_read_timeout(d).ok(); }

    fn send(&mut self, kind: u8, fields: &[(u8, &str, &str)], answers: Option<u32>, kinds: &str, body: Out) -> io::Result<()> {
        self.serial += 1;
        // Neither an answer nor a failure is answered.
        let mut o = Out(vec![b'l', kind, (kind != 1) as u8, 1]);
        o.int(body.0.len() as u32).int(self.serial).list(8, |o| {
            for (id, kind, v) in fields { o.group(); o.0.push(*id); o.kind(kind).text(v); }
            if let Some(n) = answers { o.group(); o.0.push(5); o.kind("u").int(n); }
            if !kinds.is_empty() { o.group(); o.0.push(8); o.kind("g").kind(kinds); }
        });
        o.group();
        o.0.extend(body.0);
        self.s.write_all(&o.0)
    }
    /// Answers a call with nothing but that it was heard, or that there's no such thing here.
    pub fn answer(&mut self, m: &Message, known: bool) -> io::Result<()> {
        if m.quiet { return Ok(()); }
        if known { return self.send(2, &[(6, "s", &m.from)], Some(m.serial), "", Out::default()); }
        self.send(3, &[(6, "s", &m.from), (4, "s", "org.freedesktop.DBus.Error.UnknownMethod")], Some(m.serial), "", Out::default())
    }
    /// Takes a name others can call. False if somebody else has it.
    pub fn own(&mut self, name: &str) -> io::Result<bool> {
        let mut o = Out::default();
        // Not to wait for it.
        o.text(name).int(4);
        let r = self.call(DBUS, "RequestName", "su", o)?;
        Ok(matches!(In::new(&r.body).int(), Some(1 | 4)))
    }

    /// Calls something and waits for the answer. News in between is dropped. `at` is who, where and which part of it.
    pub fn call(&mut self, at: (&str, &str, &str), member: &str, kinds: &str, body: Out) -> io::Result<Message> {
        self.send(1, &[(1, "o", at.1), (2, "s", at.2), (3, "s", member), (6, "s", at.0)], None, kinds, body)?;
        loop {
            let m = self.next()?;
            if m.answers != self.serial { continue; }
            return match m.kind { 2 => Ok(m), _ => Err(odd(In::new(&m.body).text().unwrap_or("failed"))) };
        }
    }
    pub fn listen(&mut self, rule: &str) -> io::Result<()> { let mut o = Out::default(); o.text(rule); self.call(DBUS, "AddMatch", "s", o).map(|_| ()) }

    pub fn next(&mut self) -> io::Result<Message> {
        let mut h = [0u8; 16];
        self.s.read_exact(&mut h)?;
        // Everybody here has the same order of bytes.
        if h[0] != b'l' { return Err(odd("unknown order")); }
        let at = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap()) as usize;
        let (body, fields) = (at(4), at(12));
        if body > MOST || fields > MOST { return Err(odd("too long")); }
        let mut b = h.to_vec();
        let head = (16 + fields).next_multiple_of(8);
        b.resize(head + body, 0);
        self.s.read_exact(&mut b[16..])?;
        Ok(Message { serial: at(8) as u32, quiet: h[2] & 1 != 0, ..head_of(&b, h[1], 16 + fields, head) })
    }
}
pub const DBUS: (&str, &str, &str) = ("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus");

fn head_of(b: &[u8], kind: u8, end: usize, head: usize) -> Message {
    let (mut m, mut i) = (Message { kind, body: b[head..].to_vec(), ..Message::default() }, In { b: &b[..end], at: 16 });
    let mut one = || -> Option<()> {
        while i.before(end) {
            i.group();
            let id = i.take(1)?[0];
            match (id, i.kind()?) { (1, "o") => m.path = i.text()?.into(), (2, "s") => m.part = i.text()?.into(), (3, "s") => m.member = i.text()?.into(), (7, "s") => m.from = i.text()?.into(), (5, "u") => m.answers = i.int()?, (_, k) => { i.skip(k, 0)?; } }
        }
        Some(())
    };
    one();
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn values_come_back() {
        let mut o = Out::default();
        o.int(7).text("中文").list(8, |o| { o.group().text("a").kind("v").kind("as").list(4, |o| { o.text("x").text("yz"); }); o.group().text("b").kind("(ybd)"); o.group(); o.0.push(1); o.int(1); o.group(); o.0.extend([0; 8]); }).text("end");
        let mut i = In::new(&o.0);
        assert_eq!((i.int(), i.text()), (Some(7), Some("中文")));
        assert_eq!(i.skip("a{sv}s", 0), Some("s"));
        assert_eq!(i.text(), Some("end"));
        let mut i = In::new(&o.0);
        i.int();
        i.text();
        let end = i.list(8).unwrap();
        for k in ["a", "b"] { i.group(); assert_eq!(i.text(), Some(k)); assert_eq!(i.skip("v", 0), Some("")); }
        assert!(!i.before(end));
        assert_eq!((In::past("a{s(iv)}u", 0), In::past("(", 0), In::past("a", 0)), (Some("u"), None, None));
    }
    #[test]
    fn calls_are_answered() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let new = |s| Bus { s, serial: 0, name: String::new() };
        let (mut a, mut b) = (new(ours), new(theirs));
        let t = std::thread::spawn(move || {
            let mut seen = vec![];
            for known in [true, false] { let m = b.next().unwrap(); seen.push((m.kind, m.path.clone(), m.part.clone(), m.member.clone(), In::new(&m.body).text().unwrap().to_owned())); b.answer(&m, known).unwrap(); }
            seen
        });
        let mut ask = |s: &str| { let mut o = Out::default(); o.text(s); a.call(("some.one", "/some/where", "some.part"), "Do", "s", o) };
        assert!(ask("x").is_ok_and(|m| m.kind == 2 && m.quiet) && ask("y").is_err());
        assert_eq!(t.join().unwrap(), ["x", "y"].map(|s| (1, "/some/where".into(), "some.part".into(), "Do".into(), s.into())));
    }
    #[test]
    fn damaged_messages_do_no_harm() {
        let mut seed = 9u32;
        for n in 0..40000usize {
            let b: Vec<u8> = (0..n % 90).map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); let v = (seed >> 13) as u8; if v & 3 == 0 { b"asv({y"[v as usize % 6] } else { v % 9 } }).collect();
            for k in ["a{sv}", "v", "(asv)", "av", "ua(sa(us))"] { let mut i = In::new(&b); let mut k = k; while !k.is_empty() { match i.skip(k, 0) { Some(r) => k = r, None => break } } }
            if b.len() > 16 { head_of(&b, 4, b.len(), b.len()); }
        }
        In::new(&[1; 64]).skip(&"(".repeat(200), 0);
    }
}
