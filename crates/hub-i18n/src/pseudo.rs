//! The pseudo-locale: English with accented letters, 40% longer, in brackets
//! (`Play Game` → `[Ƥŀåý Ĝåɱé ~~~~]`). It shows untranslated text and tight layouts in tests
//! and snapshots. It is never offered in the language list.

use crate::po::{self, Entry, ParseError, PoFile};
use crate::plural::PluralRule;

/// The language code of the pseudo-locale (also its folder name in a generated catalog).
pub const PSEUDO_LOCALE: &str = "x-pseudo";

/// The longest run of padding tildes.
const PAD_RUN: usize = 10;

fn accent(c: char) -> char {
    const LOWER: [char; 26] = [
        'å', 'ƀ', 'ç', 'ð', 'é', 'ƒ', 'ĝ', 'ĥ', 'î', 'ĵ', 'ķ', 'ŀ', 'ɱ', 'ñ', 'ö', 'þ', 'ǫ', 'ŕ', 'š', 'ţ', 'û',
        'ṽ', 'ŵ', 'ẋ', 'ý', 'ž',
    ];
    const UPPER: [char; 26] = [
        'Å', 'Ɓ', 'Ç', 'Ð', 'É', 'Ƒ', 'Ĝ', 'Ĥ', 'Î', 'Ĵ', 'Ķ', 'Ļ', 'Ṁ', 'Ñ', 'Ö', 'Ƥ', 'Ǫ', 'Ŕ', 'Š', 'Ţ', 'Û',
        'Ṽ', 'Ŵ', 'Ẋ', 'Ý', 'Ž',
    ];
    match c {
        'a'..='z' => LOWER[(c as u8 - b'a') as usize],
        'A'..='Z' => UPPER[(c as u8 - b'A') as usize],
        c => c,
    }
}

/// The pseudo-locale form of a text. Placeholders (`{name}`, `{}`) and escaped braces are kept
/// as they are so the text can still be filled in. An empty text stays empty.
pub fn pseudo(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(text.len() * 2 + 4);
    out.push('[');
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push_str("{{");
            }
            '{' => {
                out.push('{');
                for inner in chars.by_ref() {
                    out.push(inner);
                    if inner == '}' {
                        break;
                    }
                }
            }
            c => out.push(accent(c)),
        }
    }
    // The padding comes in "words" of at most 10 tildes, so a long text can still wrap like a
    // real translation (one unbreakable run of 30 tildes would be wider than any real word).
    let len = text.chars().count();
    let mut padding = (len * 2).div_ceil(5);
    while padding > 0 {
        let run = padding.min(PAD_RUN);
        out.push(' ');
        out.extend(std::iter::repeat_n('~', run));
        padding -= run;
    }
    out.push(']');
    out
}

/// A complete pseudo-locale `.po` made from the template (`.pot`): every entry "translated".
/// Lets the Slint side be compiled with the pseudo-locale as one more bundled language.
pub fn pseudo_po(pot: &str) -> Result<String, ParseError> {
    let template = po::parse(pot)?;
    let header = Entry {
        msgstr: vec![format!(
            "Language: {PSEUDO_LOCALE}\nMIME-Version: 1.0\nContent-Type: text/plain; charset=UTF-8\n\
             Content-Transfer-Encoding: 8bit\nPlural-Forms: {}\n",
            PluralRule::NotOne.header()
        )],
        comments: vec!["# Generated pseudo-locale for layout tests. Not a translation.".into()],
        ..Default::default()
    };
    let entries = template
        .active()
        .map(|e| {
            let msgstr = match &e.msgid_plural {
                Some(plural) => vec![pseudo(&e.msgid), pseudo(plural)],
                None => vec![pseudo(&e.msgid)],
            };
            Entry { comments: Vec::new(), fuzzy: false, msgstr, ..e.clone() }
        })
        .collect();
    Ok(po::write(&PoFile { header: Some(header), entries }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_and_lengthens() {
        assert_eq!(pseudo("Play Game"), "[Ƥŀåý Ĝåɱé ~~~~]");
        assert_eq!(pseudo("Hello {name}, {{x}} {}"), "[Ĥéŀŀö {name}, {{ẋ}} {} ~~~~~~~~~]");
        assert_eq!(pseudo(""), "");
        assert_eq!(pseudo("Ok"), "[Öķ ~]");
        // Long padding is split into words of at most 10 tildes, so it can wrap.
        let long = pseudo("Deletes the game's temporary files.");
        assert!(long.ends_with(". ~~~~~~~~~~ ~~~~]"), "{long}");
        assert!(!long.contains("~~~~~~~~~~~"), "{long}");
        // At least 40% longer than the original, plus brackets.
        for text in ["A", "Settings", "Check for updates when Recomp Hub opens"] {
            let original = text.chars().count();
            let p = pseudo(text).chars().count();
            assert!(p as f64 >= original as f64 * 1.4 + 2.0, "{text}");
        }
    }

    #[test]
    fn pseudo_catalog_translates_every_entry() {
        let pot = "msgid \"\"\nmsgstr \"\"\n\"Content-Type: text/plain; charset=UTF-8\\n\"\n\n\
                   #: a.rs:1\nmsgid \"Play\"\nmsgstr \"\"\n\n\
                   msgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n";
        let text = pseudo_po(pot).unwrap();
        let file = po::parse(&text).unwrap();
        assert_eq!(file.header_field("Language"), Some(PSEUDO_LOCALE));
        assert_eq!(file.find(None, "Play").unwrap().msgstr, vec!["[Ƥŀåý ~~]"]);
        assert_eq!(file.find(None, "{n} mod").unwrap().msgstr, vec!["[{n} ɱöð ~~~]", "[{n} ɱöðš ~~~~]"]);
        assert!(file.active().all(|e| e.is_translated()));
    }
}
