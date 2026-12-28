//! What the windows say, in Chinese or English.

use std::sync::OnceLock;

/// Whether this is a Chinese desktop, decided as the launcher does.
pub fn zh() -> bool {
    static ZH: OnceLock<bool> = OnceLock::new();
    *ZH.get_or_init(|| chinese(["PROTON_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty())).as_deref()))
}
fn chinese(lang: Option<&str>) -> bool { lang.is_some_and(|l| l.to_lowercase().starts_with("zh")) }

pub fn t<T>(zh_text: T, en: T) -> T { if zh() { zh_text } else { en } }

/// How long something has been going on.
pub fn span(seconds: u64) -> String {
    let (m, h, d) = (seconds / 60, seconds / 3600, seconds / 86400);
    if m == 0 { return t("<1 分钟", "<1 min").into(); }
    if h == 0 { return if zh() { format!("{m} 分钟") } else { format!("{m} min") }; }
    if d == 0 { return if zh() { format!("{h} 小时") } else { format!("{h} h {} min", m % 60) }; }
    if zh() { format!("{d} 天") } else { format!("{d} d {} h", h % 24) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn languages() {
        for l in ["zh_CN.UTF-8", "zh", "ZH-TW"] { assert!(super::chinese(Some(l))); }
        for l in [Some("en_US.UTF-8"), Some("C"), None] { assert!(!super::chinese(l)); }
    }
}
