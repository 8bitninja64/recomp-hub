//! Placeholders in message text: `{name}` (Rust `tr!`/`trn!`), `{}`, `{0}` and `{n}` (Slint
//! `@tr`). `{{` and `}}` are literal braces.

use std::fmt::Display;

/// The placeholders of a text in order (`"{}"` gives an empty name). Fails on a lone brace.
pub fn placeholders(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' if b.get(i + 1) == Some(&b'{') => i += 2,
            b'}' if b.get(i + 1) == Some(&b'}') => i += 2,
            b'{' => {
                let end = text[i..].find('}').map(|e| e + i).ok_or("a `{` without `}`")?;
                let name = &text[i + 1..end];
                if name.contains('{') {
                    return Err("a `{` inside a placeholder".into());
                }
                out.push(name.to_string());
                i = end + 1;
            }
            b'}' => return Err("a `}` without `{` (write `}}` for a brace)".into()),
            _ => i += 1,
        }
    }
    Ok(out)
}

/// The placeholders a translation must have, sorted: those of the source text (the plural
/// text for a plural message). For a plural message the count `{n}` is left out: a form may
/// leave it out (German "Ein Mod" for 1), which `hub-i18n-tool check` rules on per form.
pub fn expected(msgid: &str, msgid_plural: Option<&str>) -> Result<Vec<String>, String> {
    let mut p = placeholders(msgid_plural.unwrap_or(msgid))?;
    if msgid_plural.is_some() {
        p.retain(|n| n != "n");
    }
    p.sort();
    Ok(p)
}

/// True when a translation has the placeholders of its source (see [`expected`]), so filling
/// it in neither loses a value nor shows a raw `{name}`. A plural form may only add `{n}` when
/// the source uses `{n}`.
pub fn translation_fits(msgid: &str, msgid_plural: Option<&str>, msgstr: &str) -> bool {
    let (Ok(want), Ok(mut have)) = (expected(msgid, msgid_plural), placeholders(msgstr)) else {
        return false;
    };
    if let Some(plural) = msgid_plural {
        let source_has_n = [msgid, plural].iter().any(|t| placeholders(t).unwrap_or_default().iter().any(|p| p == "n"));
        let len = have.len();
        have.retain(|n| n != "n");
        if have.len() != len && !source_has_n {
            return false;
        }
    }
    have.sort();
    have == want
}

/// Fills `{name}` placeholders. `{{`/`}}` become braces. A placeholder without a value stays
/// as written, so a damaged translation shows its mistake instead of losing text.
pub fn format_named(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(pos) = rest.find(['{', '}']) {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if tail.starts_with('{')
            && let Some(end) = tail.find('}')
        {
            let name = &tail[1..end];
            if let Some((_, value)) = args.iter().find(|(n, _)| *n == name) {
                out.push_str(&value.to_string());
            } else {
                out.push_str(&tail[..=end]);
            }
            rest = &tail[end + 1..];
            continue;
        }
        out.push_str(&tail[..1]);
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

const fn same(a: &[u8], start: usize, end: usize, b: &[u8]) -> bool {
    if end - start != b.len() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if a[start + i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn contains(texts: &[&str], name: &[u8]) -> bool {
    let mut t = 0;
    while t < texts.len() {
        let b = texts[t].as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'{' {
                if i + 1 < b.len() && b[i + 1] == b'{' {
                    i += 2;
                    continue;
                }
                let mut end = i + 1;
                while end < b.len() && b[end] != b'}' {
                    end += 1;
                }
                if end < b.len() && same(b, i + 1, end, name) {
                    return true;
                }
                i = end + 1;
            } else {
                i += 1;
            }
        }
        t += 1;
    }
    false
}

/// Checks the placeholders of `tr!`/`trn!` at compile time: every `{name}` has a value, every
/// value is used, names are unique; `{n}` is the count of `trn!` (`plural`). Returns the problem.
pub const fn check(texts: &[&str], names: &[&str], plural: bool) -> Option<&'static str> {
    let mut t = 0;
    while t < texts.len() {
        let b = texts[t].as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'{' {
                if i + 1 < b.len() && b[i + 1] == b'{' {
                    i += 2;
                    continue;
                }
                let mut end = i + 1;
                while end < b.len() && b[end] != b'}' {
                    if b[end] == b'{' {
                        return Some("tr!: a `{` inside a placeholder (write `{{` for a brace)");
                    }
                    end += 1;
                }
                if end == b.len() {
                    return Some("tr!: a `{` without `}` (write `{{` for a brace)");
                }
                if end == i + 1 {
                    return Some("tr!: `{}` has no name; use a named placeholder such as `{name}`");
                }
                let is_n = same(b, i + 1, end, b"n");
                if !(plural && is_n) {
                    let mut found = false;
                    let mut k = 0;
                    while k < names.len() {
                        if same(b, i + 1, end, names[k].as_bytes()) {
                            found = true;
                        }
                        k += 1;
                    }
                    if !found {
                        return Some("tr!: a `{placeholder}` in the text has no value");
                    }
                }
                i = end + 1;
            } else if b[i] == b'}' {
                if i + 1 < b.len() && b[i + 1] == b'}' {
                    i += 2;
                    continue;
                }
                return Some("tr!: a `}` without `{` (write `}}` for a brace)");
            } else {
                i += 1;
            }
        }
        t += 1;
    }
    let mut k = 0;
    while k < names.len() {
        let name = names[k].as_bytes();
        if plural && same(name, 0, name.len(), b"n") {
            return Some("trn!: `n` is the count; give other values other names");
        }
        if !contains(texts, name) {
            return Some("tr!: a value is given that the text does not use");
        }
        let mut j = k + 1;
        while j < names.len() {
            if same(name, 0, name.len(), names[j].as_bytes()) {
                return Some("tr!: a value is given twice");
            }
            j += 1;
        }
        k += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_placeholders() {
        assert_eq!(placeholders("Hello {name}, {{literal}} {} {0} {n}").unwrap(), vec!["name", "", "0", "n"]);
        assert_eq!(placeholders("no braces").unwrap(), Vec::<String>::new());
        assert!(placeholders("open { brace").is_err());
        assert!(placeholders("close } brace").is_err());
        assert!(placeholders("{a{b}").is_err());
    }

    #[test]
    fn formats_named_values() {
        let name = "Ada";
        assert_eq!(format_named("Hello {name}!", &[("name", &name)]), "Hello Ada!");
        assert_eq!(format_named("{n} of {n} {{x}}", &[("n", &3)]), "3 of 3 {x}");
        assert_eq!(format_named("Missing {who}", &[]), "Missing {who}");
        assert_eq!(format_named("lone { and }", &[]), "lone { and }");
        assert_eq!(format_named("Ünïcödé {a}é", &[("a", &"ß")]), "Ünïcödé ßé");
    }

    #[test]
    fn compile_time_check() {
        assert_eq!(check(&["Hello {name}"], &["name"], false), None);
        assert_eq!(check(&["Plain"], &[], false), None);
        assert_eq!(check(&["{{not a placeholder}}"], &[], false), None);
        assert_eq!(check(&["{n} mod", "{n} mods in {game}"], &["game"], true), None);
        assert_eq!(check(&["One mod", "{n} mods"], &[], true), None);

        let fails = [
            check(&["Hello {name}"], &[], false),
            check(&["Hello"], &["name"], false),
            check(&["Hello {}"], &[], false),
            check(&["Hello {name"], &["name"], false),
            check(&["Hello }"], &[], false),
            check(&["{n} items"], &[], false),
            check(&["{n} item", "{n} items"], &["n"], true),
            check(&["{a}"], &["a", "a"], false),
        ];
        for (i, f) in fails.iter().enumerate() {
            assert!(f.is_some(), "case {i} should fail");
        }
    }
}
