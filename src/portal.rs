//! Asks the desktop's portal for a file or folder.

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use crate::bus::{Bus, In, Out};
use crate::text::t;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What { Program, Folder }
#[derive(PartialEq, Debug)]
pub enum Answer { Path(PathBuf), /** The user changed their mind. */ Nothing, /** Nobody here can ask. */ None }

/// A question that's open. Dropping it takes it back.
pub struct Asked { got: mpsc::Receiver<Answer>, line: Arc<Mutex<Option<UnixStream>>> }
impl Asked { pub fn answer(&self) -> Option<Answer> { match self.got.try_recv() { Ok(a) => Some(a), Err(mpsc::TryRecvError::Empty) => None, Err(_) => Some(Answer::None) } } }
impl Drop for Asked { fn drop(&mut self) { if let Some(s) = self.line.lock().ok().and_then(|mut l| l.take()) { s.shutdown(Shutdown::Both).ok(); } } }

const DESKTOP: &str = "org.freedesktop.portal.Desktop";

/// `from` is where to begin, and `parent` what our window is called for others.
pub fn ask(what: What, title: &str, from: &Path, parent: Option<&str>, wake: impl FnOnce() + Send + 'static) -> Asked {
    let ((tell, got), line) = (mpsc::channel(), Arc::new(Mutex::new(None)));
    let (title, parent, l) = (title.to_owned(), parent.map_or(String::new(), |p| format!("wayland:{p}")), line.clone());
    // The nearest folder that's there.
    let from = from.ancestors().find(|p| p.is_dir()).map(Path::to_owned);
    std::thread::spawn(move || { tell.send(run(what, &title, from.as_deref(), &parent, &l).unwrap_or(Answer::None)).ok(); wake(); });
    Asked { got, line }
}

fn run(what: What, title: &str, from: Option<&Path>, parent: &str, line: &Mutex<Option<UnixStream>>) -> std::io::Result<Answer> {
    let mut bus = Bus::session()?;
    *line.lock().unwrap() = Some(bus.stream()?);
    let token = format!("spw{}_{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let path = format!("/org/freedesktop/portal/desktop/request/{}/{token}", bus.name.trim_start_matches(':').replace('.', "_"));
    let rule = |p: &str| format!("type='signal',interface='org.freedesktop.portal.Request',member='Response',path='{p}'");
    // Before asking, as the answer may come at once.
    bus.listen(&rule(&path))?;
    bus.listen(&format!("type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{DESKTOP}'"))?;
    let r = bus.call((DESKTOP, "/org/freedesktop/portal/desktop", "org.freedesktop.portal.FileChooser"), "OpenFile", "ssa{sv}", question(what, title, from, parent, &token))?;
    // Old portals choose another name for it.
    let own = In::new(&r.body).text().unwrap_or("").to_owned();
    if own != path { bus.listen(&rule(&own))?; }
    // People take their time.
    bus.patience(None);
    loop {
        let m = bus.next()?;
        if m.member == "Response" && (m.path == own || m.path == path) { return Ok(chosen(&m.body).map_or(Answer::Nothing, Answer::Path)); }
        // It's gone, and its window with it.
        if m.member == "NameOwnerChanged" { let mut i = In::new(&m.body); i.text(); i.text(); if i.text() == Some("") { return Ok(Answer::Nothing); } }
    }
}

fn question(what: What, title: &str, from: Option<&Path>, parent: &str, token: &str) -> Out {
    use std::os::unix::ffi::OsStrExt;
    let mut o = Out::default();
    o.text(parent).text(title).list(8, |o| {
        o.group().text("handle_token").kind("s").text(token);
        o.group().text("modal").kind("b").int(1);
        if let Some(p) = from { o.group().text("current_folder").kind("ay").bytes(&[p.as_os_str().as_bytes(), b"\0"].concat()); }
        if what == What::Folder { o.group().text("directory").kind("b").int(1); return; }
        o.group().text("filters").kind("a(sa(us))").list(8, |o| {
            // Whatever the capitals, as nobody is asked to look past them.
            for (name, v) in [(t("Windows 程序", "Windows programs"), &["*.[eE][xX][eE]", "*.[lL][nN][kK]", "*.[mM][sS][iI]", "*.[bB][aA][tT]"][..]), (t("所有文件", "All files"), &["*"])] { o.group().text(name).list(8, |o| for g in v { o.group().int(0).text(g); }); }
        });
    });
    o
}

/// The first of the files in an answer.
fn chosen(body: &[u8]) -> Option<PathBuf> {
    let mut i = In::new(body);
    if i.int()? != 0 { return None; }
    let end = i.list(8)?;
    while i.before(end) {
        i.group();
        if i.text()? == "uris" { if i.kind()? != "as" { return None; } i.list(4)?; return bowu_core::from_uri(i.text()?); }
        i.skip("v", 0)?;
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answers() {
        let say = |code: u32, uris: &[&str]| { let mut o = Out::default(); o.int(code).list(8, |o| { o.group().text("choices").kind("a(ss)").list(8, |_| ()); o.group().text("uris").kind("as").list(4, |o| for u in uris { o.text(u); }); }); o };
        let of = |o: Out| chosen(&o.done());
        assert_eq!(of(say(0, &["file:///a%20b/%E4%B8%AD.exe", "file:///c"])), Some("/a b/中.exe".into()));
        assert_eq!((of(say(1, &["file:///a"])), of(say(0, &[]))), (None, None));
        let q = question(What::Program, "x", Some(Path::new("/tmp")), "", "t").done();
        let mut i = In::new(&q);
        assert_eq!((i.text(), i.text(), i.skip("a{sv}", 0)), (Some(""), Some("x"), Some("")));
    }
}
