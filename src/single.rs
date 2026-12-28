//! One window is enough: a second start brings the first one to the front, by the desktop's usual way of calling a program.

use std::time::Duration;

use crate::bus::{Bus, In, Out};

const PART: &str = "org.freedesktop.Application";
/// The key by which a program is handed the right to come to the front.
const TOKEN: &str = "activation-token";
fn path(name: &str) -> String { format!("/{}", name.replace('.', "/")) }

pub enum First { /** It's us, and this is where others call. None if there's nowhere to be called. */ Us(Option<Bus>), /** Somebody else is, and has been told. */ Other }

/// Whether a program of this name runs already. `token` is what we were started with.
pub fn first(name: &str, token: Option<&str>) -> First {
    let ask = || -> std::io::Result<First> {
        let mut bus = Bus::session()?;
        // Whoever doesn't answer isn't waited for: then there are two windows.
        bus.patience(Some(Duration::from_secs(2)));
        if bus.own(name)? { return Ok(First::Us(Some(bus))); }
        let mut o = Out::default();
        o.list(8, |o| if let Some(t) = token { o.group().text(TOKEN).kind("s").text(t); });
        if bus.call((name, &path(name), PART), "Activate", "a{sv}", o).is_ok() { return Ok(First::Other); }
        // One that has no window any more lets go of the name instead of answering.
        Ok(First::Us(bus.own(name)?.then_some(bus)))
    };
    ask().unwrap_or(First::Us(None))
}

/// Waits for others to start it once more, each time with what they were started with. `f` says whether there's still a window: whoever hears nothing back opens one.
pub fn listen(mut bus: Bus, name: &str, mut f: impl FnMut(Option<String>) -> bool) {
    bus.patience(None);
    let at = path(name);
    while let Ok(m) = bus.next() {
        if m.kind != 1 { continue; }
        let ours = m.path == at && m.part == PART && m.member == "Activate";
        if ours && !f(token(&m.body)) || bus.answer(&m, ours).is_err() { return; }
    }
}
fn token(body: &[u8]) -> Option<String> {
    let mut i = In::new(body);
    let end = i.list(8)?;
    while i.before(end) {
        i.group();
        if i.text()? != TOKEN { i.skip("v", 0)?; continue; }
        return if i.kind()? == "s" { i.text().filter(|t| !t.is_empty()).map(Into::into) } else { None };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_it_was_started_with() {
        let of = |f: &dyn Fn(&mut Out)| { let mut o = Out::default(); o.list(8, f); token(&o.done()) };
        assert_eq!(of(&|o| { o.group().text("desktop-startup-id").kind("s").text("x"); o.group().text(TOKEN).kind("s").text("abc"); }).as_deref(), Some("abc"));
        assert_eq!((of(&|_| {}), of(&|o| { o.group().text(TOKEN).kind("u").int(1); }), of(&|o| { o.group().text(TOKEN).kind("s").text(""); }), token(&[])), (None, None, None, None));
        assert_eq!(path("io.github.x"), "/io/github/x");
    }
}
