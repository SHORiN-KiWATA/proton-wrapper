//! Tells of something by the desktop's notifications, for when there's no window to do it.

use std::time::Duration;

#[cfg(test)]
use crate::bus::In;
use crate::bus::{Bus, Out};

const WHO: &str = "org.freedesktop.Notifications";

/// `from` is who says it, by name and by desktop entry.
pub fn notify(from: [&str; 2], title: &str, body: &str) -> std::io::Result<()> {
    let mut bus = Bus::session()?;
    bus.patience(Some(Duration::from_secs(5)));
    bus.call((WHO, "/org/freedesktop/Notifications", WHO), "Notify", "susssasa{sv}i", message(from, title, body)).map(|_| ())
}
fn message([name, entry]: [&str; 2], title: &str, body: &str) -> Out {
    // Some take it for markup.
    let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut o = Out::default();
    o.text(name).int(0).text("shorin-proton").text(title).text(&body).list(4, |_| {}).list(8, |o| { o.group().text("desktop-entry").kind("s").text(entry); });
    // For as long as others stay.
    o.int(-1i32 as u32);
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_is_said() {
        let b = message(["程序", "x.y"], "a", "/b <&> c\nd").done();
        let mut i = In::new(&b);
        assert_eq!((i.text(), i.int(), i.text(), i.text(), i.text()), (Some("程序"), Some(0), Some("shorin-proton"), Some("a"), Some("/b &lt;&amp;&gt; c\nd")));
        assert_eq!((i.skip("as", 0), i.skip("a{sv}", 0), i.int()), (Some(""), Some(""), Some(u32::MAX)));
        assert!(!i.before(b.len()));
    }
}
