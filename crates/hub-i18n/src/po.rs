//! A small gettext `.po` / `.pot` reader and writer.
//!
//! Handles what Recomp Hub's catalogs use: `msgctxt`, `msgid`, `msgid_plural`, `msgstr` and
//! `msgstr[n]`, C escapes, strings continued over several lines, comments, the `fuzzy` flag and
//! obsolete `#~` entries (kept apart and never used for translation).

use std::fmt;

/// One catalog entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub msgctxt: Option<String>,
    pub msgid: String,
    pub msgid_plural: Option<String>,
    /// `msgstr`, or `msgstr[0]`, `msgstr[1]`, ... in order.
    pub msgstr: Vec<String>,
    /// The entry used the indexed form `msgstr[n]`.
    pub indexed: bool,
    pub fuzzy: bool,
    pub obsolete: bool,
    /// Comment lines as written (`# ...`, `#. ...`, `#: ...`, `#, ...`, `#| ...`).
    pub comments: Vec<String>,
    /// Line of the entry's first keyword, from 1.
    pub line: usize,
}

impl Entry {
    /// Translated: not fuzzy, not obsolete, and every form filled in.
    pub fn is_translated(&self) -> bool {
        !self.fuzzy && !self.obsolete && !self.msgstr.is_empty() && self.msgstr.iter().all(|s| !s.is_empty())
    }

    /// The lookup key: context and msgid.
    pub fn key(&self) -> (Option<&str>, &str) {
        (self.msgctxt.as_deref(), self.msgid.as_str())
    }
}

/// A parsed `.po` or `.pot` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PoFile {
    /// The header entry (`msgid ""`), with the comments above it.
    pub header: Option<Entry>,
    /// The other entries in file order, obsolete ones included (see `Entry::obsolete`).
    pub entries: Vec<Entry>,
}

impl PoFile {
    /// A header field such as `Plural-Forms` or `Language`.
    pub fn header_field(&self, name: &str) -> Option<&str> {
        let header = self.header.as_ref()?;
        header.msgstr.first()?.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    /// The entries that count: not obsolete.
    pub fn active(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| !e.obsolete)
    }

    /// Finds an active entry by context and msgid.
    pub fn find(&self, msgctxt: Option<&str>, msgid: &str) -> Option<&Entry> {
        self.active().find(|e| e.key() == (msgctxt, msgid))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Ctxt,
    Id,
    IdPlural,
    Str(usize),
}

#[derive(Default)]
struct Builder {
    entry: Entry,
    last: Option<Field>,
    has_id: bool,
    has_str: bool,
    plain_str: bool,
    started: bool,
}

impl Builder {
    fn field_mut(&mut self, field: Field) -> &mut String {
        match field {
            Field::Ctxt => self.entry.msgctxt.get_or_insert_with(String::new),
            Field::Id => &mut self.entry.msgid,
            Field::IdPlural => self.entry.msgid_plural.get_or_insert_with(String::new),
            Field::Str(i) => &mut self.entry.msgstr[i],
        }
    }
}

fn err(line: usize, message: impl Into<String>) -> ParseError {
    ParseError { line, message: message.into() }
}

/// Parses a `.po` or `.pot` file.
pub fn parse(text: &str) -> Result<PoFile, ParseError> {
    let mut file = PoFile::default();
    let mut b = Builder::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() {
            finish(&mut file, &mut b)?;
            continue;
        }
        let (content, obsolete) = match line.strip_prefix("#~") {
            Some(rest) => {
                let rest = rest.trim_start();
                // `#~|` is the previous msgid of an obsolete entry: only a comment.
                if rest.starts_with('|') || rest.is_empty() {
                    continue;
                }
                (rest, true)
            }
            None => (line, false),
        };

        if content.starts_with('#') {
            // A comment after a complete entry begins the next one.
            if b.has_str {
                finish(&mut file, &mut b)?;
            }
            if let Some(flags) = content.strip_prefix("#,")
                && flags.split(',').any(|f| f.trim() == "fuzzy")
            {
                b.entry.fuzzy = true;
            }
            b.entry.comments.push(content.to_string());
            continue;
        }

        if content.starts_with('"') {
            let Some(field) = b.last else {
                return Err(err(line_no, "a string continuation without a keyword before it"));
            };
            let value = parse_quoted(content).map_err(|m| err(line_no, m))?;
            b.field_mut(field).push_str(&value);
            continue;
        }

        let (keyword, rest) = content.split_once(char::is_whitespace).unwrap_or((content, ""));
        let rest = rest.trim_start();
        let value = parse_quoted(rest).map_err(|m| err(line_no, format!("{keyword}: {m}")))?;

        // msgctxt or msgid after a msgstr starts a new entry, even without a blank line.
        if matches!(keyword, "msgctxt" | "msgid") && b.has_str {
            finish(&mut file, &mut b)?;
        }
        if !b.started {
            b.started = true;
            b.entry.line = line_no;
        }
        if obsolete {
            b.entry.obsolete = true;
        }

        let field = match keyword {
            "msgctxt" => {
                if b.entry.msgctxt.is_some() || b.has_id {
                    return Err(err(line_no, "msgctxt must come once, before msgid"));
                }
                Field::Ctxt
            }
            "msgid" => {
                if b.has_id {
                    return Err(err(line_no, "a second msgid in one entry"));
                }
                b.has_id = true;
                Field::Id
            }
            "msgid_plural" => {
                if !b.has_id || b.entry.msgid_plural.is_some() || b.has_str {
                    return Err(err(line_no, "msgid_plural must follow msgid, once"));
                }
                Field::IdPlural
            }
            "msgstr" => {
                if !b.has_id || b.has_str {
                    return Err(err(line_no, "msgstr must follow msgid, once"));
                }
                b.has_str = true;
                b.plain_str = true;
                b.entry.msgstr.push(String::new());
                Field::Str(0)
            }
            k if k.starts_with("msgstr[") && k.ends_with(']') => {
                let index: usize = k["msgstr[".len()..k.len() - 1]
                    .parse()
                    .map_err(|_| err(line_no, format!("bad plural index in {k}")))?;
                if !b.has_id || b.plain_str {
                    return Err(err(line_no, format!("{k} must follow msgid")));
                }
                if index != b.entry.msgstr.len() {
                    return Err(err(
                        line_no,
                        format!("{k} out of order: expected msgstr[{}]", b.entry.msgstr.len()),
                    ));
                }
                b.has_str = true;
                b.entry.indexed = true;
                b.entry.msgstr.push(String::new());
                Field::Str(index)
            }
            other => return Err(err(line_no, format!("unknown keyword `{other}`"))),
        };
        b.field_mut(field).push_str(&value);
        b.last = Some(field);
    }
    finish(&mut file, &mut b)?;
    Ok(file)
}

fn finish(file: &mut PoFile, b: &mut Builder) -> Result<(), ParseError> {
    let builder = std::mem::take(b);
    if !builder.started {
        // Only comments: keep them with the next entry.
        b.entry.comments = builder.entry.comments;
        b.entry.fuzzy = builder.entry.fuzzy;
        return Ok(());
    }
    let entry = builder.entry;
    if entry.obsolete {
        // Obsolete entries are never used; a damaged one is not an error.
        file.entries.push(entry);
        return Ok(());
    }
    if !builder.has_id {
        return Err(err(entry.line, "an entry without msgid"));
    }
    if !builder.has_str {
        return Err(err(entry.line, format!("msgid {:?} has no msgstr", entry.msgid)));
    }
    if entry.msgid_plural.is_some() && !entry.indexed {
        return Err(err(entry.line, format!("plural msgid {:?} needs msgstr[0], msgstr[1], ...", entry.msgid)));
    }
    if entry.msgid_plural.is_none() && entry.indexed {
        return Err(err(entry.line, format!("msgid {:?} has msgstr[n] but no msgid_plural", entry.msgid)));
    }
    if entry.msgid.is_empty() && entry.msgctxt.is_none() {
        if file.header.is_some() || !file.entries.is_empty() {
            return Err(err(entry.line, "the header (msgid \"\") must be the first entry"));
        }
        file.header = Some(entry);
        return Ok(());
    }
    if file.find(entry.msgctxt.as_deref(), &entry.msgid).is_some() {
        return Err(err(entry.line, format!("duplicate msgid {:?}", entry.msgid)));
    }
    file.entries.push(entry);
    Ok(())
}

/// Parses one `"..."` string with C escapes.
fn parse_quoted(s: &str) -> Result<String, String> {
    let s = s.trim();
    let inner = s
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .filter(|_| s.len() >= 2)
        .ok_or_else(|| format!("expected a quoted string, found `{s}`"))?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Err("an unescaped quote inside a string".into()),
            '\\' => {
                let e = chars.next().ok_or("a backslash at the end of a string")?;
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '\'' => out.push('\''),
                    '?' => out.push('?'),
                    'a' => out.push('\u{7}'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'v' => out.push('\u{b}'),
                    '0'..='7' => {
                        let mut value = e.to_digit(8).unwrap();
                        for _ in 0..2 {
                            match chars.peek().and_then(|c| c.to_digit(8)) {
                                Some(d) => {
                                    value = value * 8 + d;
                                    chars.next();
                                }
                                None => break,
                            }
                        }
                        out.push(char::from_u32(value).ok_or("a bad octal escape")?);
                    }
                    'x' => {
                        let mut value = 0u32;
                        let mut digits = 0;
                        while let Some(d) = chars.peek().and_then(|c| c.to_digit(16)) {
                            value = value * 16 + d;
                            digits += 1;
                            chars.next();
                            if digits == 2 {
                                break;
                            }
                        }
                        if digits == 0 {
                            return Err("\\x without hex digits".into());
                        }
                        out.push(char::from_u32(value).ok_or("a bad hex escape")?);
                    }
                    other => return Err(format!("unknown escape \\{other}")),
                }
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

/// Escapes text for a `.po` string (without the quotes).
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// Writes `keyword "value"`; text with line breaks is split after each `\n` the gettext way.
pub fn write_field(out: &mut String, prefix: &str, keyword: &str, value: &str) {
    let lines: Vec<&str> = value.split_inclusive('\n').collect();
    if lines.len() <= 1 {
        out.push_str(&format!("{prefix}{keyword} \"{}\"\n", escape(value)));
    } else {
        out.push_str(&format!("{prefix}{keyword} \"\"\n"));
        for line in lines {
            out.push_str(&format!("{prefix}\"{}\"\n", escape(line)));
        }
    }
}

/// Writes an entry (comments first). Obsolete entries are written with `#~ `.
pub fn write_entry(out: &mut String, entry: &Entry) {
    for comment in &entry.comments {
        out.push_str(comment);
        out.push('\n');
    }
    let prefix = if entry.obsolete { "#~ " } else { "" };
    if let Some(ctxt) = &entry.msgctxt {
        write_field(out, prefix, "msgctxt", ctxt);
    }
    write_field(out, prefix, "msgid", &entry.msgid);
    if let Some(plural) = &entry.msgid_plural {
        write_field(out, prefix, "msgid_plural", plural);
    }
    if entry.indexed {
        for (i, s) in entry.msgstr.iter().enumerate() {
            write_field(out, prefix, &format!("msgstr[{i}]"), s);
        }
    } else {
        write_field(out, prefix, "msgstr", entry.msgstr.first().map(String::as_str).unwrap_or(""));
    }
}

/// Writes a whole file: header, then entries, separated by blank lines.
pub fn write(file: &PoFile) -> String {
    let mut out = String::new();
    let mut first = true;
    for entry in file.header.iter().chain(file.entries.iter()) {
        if !first {
            out.push('\n');
        }
        first = false;
        write_entry(&mut out, entry);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"# Translator comment
msgid ""
msgstr ""
"Language: de\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"

#. extracted
#: src/main.rs:10
msgid "Play"
msgstr "Spielen"

msgctxt "menu"
msgid "Open"
msgstr "Öffnen"

msgid "Open"
msgstr "Offen"

msgid ""
"Line one\n"
"Line two"
msgstr "Zeile eins\nZeile zwei"

msgid "Quote \" and \\ and \t tab"
msgstr "Zitat \" und \\ und \t Tab \101\x42"

msgid "{n} mod"
msgid_plural "{n} mods"
msgstr[0] "{n} Mod"
msgstr[1] "{n} Mods"

#, fuzzy, rust-format
msgid "Maybe"
msgstr "Vielleicht"

msgid "Empty"
msgstr ""
msgid "Back to back"
msgstr "Direkt danach"

#~ msgid "Old"
#~ msgstr "Alt"
#~| msgid "Older"
"#;

    #[test]
    fn parses_every_form() {
        let file = parse(SAMPLE).unwrap();
        assert_eq!(file.header_field("Language"), Some("de"));
        assert_eq!(file.header_field("plural-forms"), Some("nplurals=2; plural=(n != 1);"));
        assert_eq!(file.header.as_ref().unwrap().comments, vec!["# Translator comment"]);

        let play = file.find(None, "Play").unwrap();
        assert_eq!(play.msgstr, vec!["Spielen"]);
        assert_eq!(play.comments, vec!["#. extracted", "#: src/main.rs:10"]);
        assert_eq!(play.line, 9);

        assert_eq!(file.find(Some("menu"), "Open").unwrap().msgstr, vec!["Öffnen"]);
        assert_eq!(file.find(None, "Open").unwrap().msgstr, vec!["Offen"]);
        assert_eq!(file.find(None, "Line one\nLine two").unwrap().msgstr, vec!["Zeile eins\nZeile zwei"]);
        assert_eq!(
            file.find(None, "Quote \" and \\ and \t tab").unwrap().msgstr,
            vec!["Zitat \" und \\ und \t Tab AB"]
        );

        let plural = file.find(None, "{n} mod").unwrap();
        assert_eq!(plural.msgid_plural.as_deref(), Some("{n} mods"));
        assert!(plural.indexed);
        assert_eq!(plural.msgstr, vec!["{n} Mod", "{n} Mods"]);
        assert!(plural.is_translated());

        let maybe = file.find(None, "Maybe").unwrap();
        assert!(maybe.fuzzy);
        assert!(!maybe.is_translated());
        assert!(!file.find(None, "Empty").unwrap().is_translated());
        assert_eq!(file.find(None, "Back to back").unwrap().msgstr, vec!["Direkt danach"]);

        // Obsolete entries are kept apart and never found.
        assert!(file.find(None, "Old").is_none());
        let old = file.entries.iter().find(|e| e.msgid == "Old").unwrap();
        assert!(old.obsolete);
        assert_eq!(file.active().count(), 9);
    }

    #[test]
    fn crlf_and_bom_are_accepted() {
        let text = "\u{feff}msgid \"\"\r\nmsgstr \"Language: fr\\n\"\r\n\r\nmsgid \"a\"\r\nmsgstr \"b\"\r\n";
        let file = parse(text).unwrap();
        assert_eq!(file.header_field("Language"), Some("fr"));
        assert_eq!(file.find(None, "a").unwrap().msgstr, vec!["b"]);
    }

    #[test]
    fn rejects_damaged_files() {
        let cases = [
            ("msgid \"a\"\n", "has no msgstr"),
            ("msgid \"a\nmsgstr \"\"\n", "quoted"),
            ("msgid \"a\\q\"\nmsgstr \"\"\n", "unknown escape"),
            ("msgid \"a\" b\"\nmsgstr \"\"\n", "unescaped quote"),
            ("msgid \"a\"\nmsgid_plural \"b\"\nmsgstr \"\"\n", "needs msgstr[0]"),
            ("msgid \"a\"\nmsgstr[0] \"\"\n", "no msgid_plural"),
            ("msgid \"a\"\nmsgid_plural \"b\"\nmsgstr[1] \"\"\n", "out of order"),
            ("msgid \"a\"\nmsgstr \"x\"\n\nmsgid \"a\"\nmsgstr \"y\"\n", "duplicate"),
            ("\"orphan\"\n", "continuation"),
            ("msgfoo \"a\"\n", "unknown keyword"),
            ("msgid \"a\"\nmsgstr \"\"\n\nmsgid \"\"\nmsgstr \"\"\n", "header"),
        ];
        for (text, expected) in cases {
            let e = parse(text).expect_err(text);
            assert!(e.message.contains(expected), "{text:?}: {e}");
        }
        assert_eq!(parse("msgid \"a\"\nmsgstr \"\"\nbad\n").unwrap_err().line, 3);
    }

    #[test]
    fn a_damaged_obsolete_entry_is_ignored() {
        let file = parse("#~ msgid \"x\"\n\nmsgid \"a\"\nmsgstr \"b\"\n").unwrap();
        assert_eq!(file.active().count(), 1);
    }

    #[test]
    fn writes_what_it_reads() {
        let file = parse(SAMPLE).unwrap();
        let written = write(&file);
        let again = parse(&written).unwrap();
        let without_lines = |mut f: PoFile| {
            f.header.iter_mut().chain(f.entries.iter_mut()).for_each(|e| e.line = 0);
            f
        };
        assert_eq!(without_lines(file), without_lines(again));
        assert!(written.contains("msgid \"\"\n\"Line one\\n\"\n\"Line two\"\n"));
        assert!(written.contains("#~ msgid \"Old\"\n#~ msgstr \"Alt\"\n"));
    }
}
