//! Text split into arguments the way a shell does it, and the launcher.

/// None if a quote isn't closed or nothing follows a backslash.
pub fn split(s: &str) -> Option<Vec<String>> {
    let (mut out, mut now, mut it) = (vec![], None::<String>, s.chars());
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => out.extend(now.take()),
            '\'' => { let w = now.get_or_insert_default(); loop { match it.next()? { '\'' => break, c => w.push(c) } } }
            '"' => { let w = now.get_or_insert_default(); loop { match it.next()? { '"' => break, '\\' => { let n = it.next()?; if !matches!(n, '"' | '\\') { w.push('\\'); } w.push(n); } c => w.push(c) } } }
            '\\' => { let n = it.next()?; now.get_or_insert_default().push(n); }
            c => now.get_or_insert_default().push(c),
        }
    }
    out.extend(now);
    Some(out)
}

/// The names and values in text like `A=1 B="two words"`. What isn't one is left out.
pub fn variables(s: &str) -> Vec<(String, String)> {
    let v = split(s).unwrap_or_else(|| s.lines().map(|l| l.trim().to_owned()).collect());
    v.into_iter().filter_map(|p| p.split_once('=').filter(|(k, _)| !k.is_empty()).map(|(k, v)| (k.to_owned(), v.to_owned()))).filter(|(k, v)| !k.contains('\0') && !v.contains('\0')).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn like_a_shell() {
        let s = |t| split(t).map(|v| v.join("|"));
        assert_eq!([s("  a  b\tc\n"), s(r#"-x "a b" 'c "d' e\ f"#), s(r#""a\"b\\c\d" '' x"y"z"#), s("")], [Some("a|b|c".into()), Some("-x|a b|c \"d|e f".into()), Some("a\"b\\c\\d||xyz".into()), Some(String::new())]);
        assert_eq!([s("\"a"), s("'a"), s("a\\")], [None, None, None]);
        assert_eq!(variables("A=1 B=\"中 文\" junk =x C="), [("A", "1"), ("B", "中 文"), ("C", "")].map(|(a, b)| (a.to_owned(), b.to_owned())));
        assert_eq!(variables("A=\"1\nB=2").len(), 2);
    }
}
