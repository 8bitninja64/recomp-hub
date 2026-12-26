//! Finds translatable strings in sources.
//!
//! Slint: `@tr("text")`, `@tr("context" => "text")`, `@tr("{n} file" | "{n} files" % count)`,
//! the syntax of slint 1.19's `@tr` (plain string literals only; escapes `\"`, `\\`, `\n`,
//! `\u{...}`). Rust: `tr!("text", name = value)`, `tr!("context" => "text")`,
//! `trn!("{n} mod", "{n} mods", count)`, `trn!("context" => "one", "many", count)`.
//! Comments and other string literals are skipped, so a `tr!` inside a comment or a string is
//! not a message.

use std::fmt;

/// One use of a message in a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub msgctxt: Option<String>,
    pub msgid: String,
    pub msgid_plural: Option<String>,
    pub file: String,
    pub line: usize,
    /// Translator notes: a `// TRANSLATORS: ...` comment (and `//` lines right under it) that
    /// ends at most [`NOTE_REACH`] lines above the message. Written to the template as `#.`.
    pub notes: Vec<String>,
}

/// How many lines above a message a translator note may end.
pub const NOTE_REACH: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.message)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Slint,
    Rust,
}

struct Scanner<'a> {
    src: &'a str,
    b: &'a [u8],
    pos: usize,
    file: &'a str,
    lang: Lang,
    out: Vec<Found>,
    /// The last translator note seen: its text and the line it ends on.
    note: Option<(String, usize)>,
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

impl<'a> Scanner<'a> {
    fn new(file: &'a str, src: &'a str, lang: Lang) -> Self {
        Scanner { src, b: src.as_bytes(), pos: 0, file, lang, out: Vec::new(), note: None }
    }

    /// Records a message found at `at`, with the translator note right above it (if any).
    fn push(&mut self, msgctxt: Option<String>, msgid: String, msgid_plural: Option<String>, at: usize) {
        let line = self.line_at(at);
        let notes = match self.note.take() {
            Some((text, end)) if end <= line && line - end <= NOTE_REACH => vec![text],
            _ => Vec::new(),
        };
        self.out.push(Found { msgctxt, msgid, msgid_plural, file: self.file.to_string(), line, notes });
    }

    /// A line comment: starts a translator note (`TRANSLATORS:`) or continues one on the next
    /// line.
    fn line_comment(&mut self, start: usize, end: usize) {
        let line = self.line_at(start);
        let text = self.src[start + 2..end].trim();
        if let Some(rest) = text.strip_prefix("TRANSLATORS:") {
            self.note = Some((rest.trim().to_string(), line));
        } else if let Some((note, last)) = &mut self.note
            && *last + 1 == line
            && !text.is_empty()
        {
            note.push(' ');
            note.push_str(text);
            *last = line;
        }
    }

    fn line_at(&self, pos: usize) -> usize {
        self.b[..pos.min(self.b.len())].iter().filter(|c| **c == b'\n').count() + 1
    }

    fn error(&self, pos: usize, message: impl Into<String>) -> ScanError {
        ScanError { file: self.file.to_string(), line: self.line_at(pos), message: message.into() }
    }

    fn starts(&self, s: &str) -> bool {
        self.b[self.pos..].starts_with(s.as_bytes())
    }

    fn peek(&self, offset: usize) -> Option<u8> {
        self.b.get(self.pos + offset).copied()
    }

    /// Skips a comment at the position, if there is one.
    fn comment(&mut self) -> Result<bool, ScanError> {
        if self.starts("//") {
            let start = self.pos;
            self.pos = self.src[self.pos..].find('\n').map_or(self.b.len(), |i| self.pos + i);
            self.line_comment(start, self.pos);
            return Ok(true);
        }
        if self.starts("/*") {
            let start = self.pos;
            let mut depth = 0usize;
            while self.pos < self.b.len() {
                if self.starts("/*") {
                    depth += 1;
                    self.pos += 2;
                } else if self.starts("*/") {
                    depth -= 1;
                    self.pos += 2;
                    if depth == 0 {
                        return Ok(true);
                    }
                } else {
                    self.pos += 1;
                }
            }
            return Err(self.error(start, "unterminated comment"));
        }
        Ok(false)
    }

    fn skip_space(&mut self) -> Result<(), ScanError> {
        loop {
            while self.peek(0).is_some_and(|c| c.is_ascii_whitespace()) {
                self.pos += 1;
            }
            if !self.comment()? {
                return Ok(());
            }
        }
    }

    /// Scans code. `nested`: inside a Slint string template `\{ ... }`, stops at its `}`.
    fn code(&mut self, nested: bool) -> Result<(), ScanError> {
        let start = self.pos;
        let mut depth = 0usize;
        while self.pos < self.b.len() {
            if self.comment()? {
                continue;
            }
            let c = self.b[self.pos];
            let prev_ident = self.pos > 0 && is_ident(self.b[self.pos - 1]);
            match c {
                b'"' => self.skip_string()?,
                b'{' => {
                    depth += 1;
                    self.pos += 1;
                }
                b'}' => {
                    if nested && depth == 0 {
                        return Ok(());
                    }
                    depth = depth.saturating_sub(1);
                    self.pos += 1;
                }
                b'@' if self.lang == Lang::Slint
                    && self.starts("@tr")
                    && !self.peek(3).is_some_and(is_ident) =>
                {
                    self.slint_tr()?
                }
                b'\'' if self.lang == Lang::Rust => self.skip_char_or_lifetime(),
                b'r' if self.lang == Lang::Rust && !prev_ident && self.raw_string_ahead(1) => {
                    self.pos += 1;
                    self.raw_string()?;
                }
                b'b' if self.lang == Lang::Rust && !prev_ident && self.peek(1) == Some(b'r') && self.raw_string_ahead(2) => {
                    self.pos += 2;
                    self.raw_string()?;
                }
                c if self.lang == Lang::Rust && is_ident(c) && !prev_ident => {
                    let ident_start = self.pos;
                    while self.peek(0).is_some_and(is_ident) {
                        self.pos += 1;
                    }
                    let ident = &self.src[ident_start..self.pos];
                    if (ident == "tr" || ident == "trn") && self.peek(0) == Some(b'!') {
                        self.pos += 1;
                        self.rust_macro(ident == "trn", ident_start)?;
                    }
                }
                _ => self.pos += 1,
            }
        }
        if nested {
            return Err(self.error(start, "unterminated string template"));
        }
        Ok(())
    }

    /// Skips a string literal at `"` (Slint templates scanned for nested `@tr`).
    fn skip_string(&mut self) -> Result<(), ScanError> {
        let start = self.pos;
        self.pos += 1;
        while self.pos < self.b.len() {
            match self.b[self.pos] {
                b'\\' if self.lang == Lang::Slint && self.peek(1) == Some(b'{') => {
                    self.pos += 2;
                    self.code(true)?;
                    self.pos += 1;
                }
                b'\\' => self.pos += 2,
                b'"' => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => self.pos += 1,
            }
        }
        Err(self.error(start, "unterminated string"))
    }

    fn raw_string_ahead(&self, offset: usize) -> bool {
        let mut i = offset;
        while self.peek(i) == Some(b'#') {
            i += 1;
        }
        self.peek(i) == Some(b'"')
    }

    /// Reads a raw string starting at its `#`s or `"`; returns its text.
    fn raw_string(&mut self) -> Result<String, ScanError> {
        let start = self.pos;
        let mut hashes = 0;
        while self.peek(0) == Some(b'#') {
            hashes += 1;
            self.pos += 1;
        }
        self.pos += 1; // the quote
        let close = format!("\"{}", "#".repeat(hashes));
        let end = self.src[self.pos..].find(&close).ok_or_else(|| self.error(start, "unterminated raw string"))?;
        let text = self.src[self.pos..self.pos + end].to_string();
        self.pos += end + close.len();
        Ok(text)
    }

    fn skip_char_or_lifetime(&mut self) {
        if self.peek(1) == Some(b'\\') {
            // An escaped char literal: up to the quote after the escaped character.
            if let Some(end) = self.src.get(self.pos + 3..).and_then(|rest| rest.find('\'')) {
                self.pos += 3 + end + 1;
                return;
            }
        } else if let Some(c) = self.src[self.pos + 1..].chars().next() {
            let after = self.pos + 1 + c.len_utf8();
            if self.b.get(after) == Some(&b'\'') {
                self.pos = after + 1;
                return;
            }
        }
        // A lifetime or label.
        self.pos += 1;
    }

    /// Reads a string literal (the message text) after optional space.
    fn literal(&mut self, what: &str) -> Result<String, ScanError> {
        self.skip_space()?;
        let start = self.pos;
        if self.lang == Lang::Rust && self.peek(0) == Some(b'r') && self.raw_string_ahead(1) {
            self.pos += 1;
            return self.raw_string();
        }
        if self.peek(0) != Some(b'"') {
            return Err(self.error(start, format!("{what} needs a plain string literal here so the text can be extracted")));
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.src[self.pos..].chars().next() else {
                return Err(self.error(start, "unterminated string"));
            };
            match c {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\n' if self.lang == Lang::Slint => return Err(self.error(start, "a line break in a Slint string")),
                '\\' => {
                    let e = self.peek(1).ok_or_else(|| self.error(start, "unterminated string"))?;
                    self.pos += 2;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'n' => out.push('\n'),
                        b'u' => {
                            if self.peek(0) != Some(b'{') {
                                return Err(self.error(start, "a bad \\u escape"));
                            }
                            let end = self.src[self.pos..].find('}').ok_or_else(|| self.error(start, "a bad \\u escape"))?;
                            let hex = &self.src[self.pos + 1..self.pos + end];
                            let ch = u32::from_str_radix(hex, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .ok_or_else(|| self.error(start, "a bad \\u escape"))?;
                            out.push(ch);
                            self.pos += end + 1;
                        }
                        b'{' if self.lang == Lang::Slint => {
                            return Err(self.error(start, "@tr needs a plain string literal, not a template"));
                        }
                        b'r' if self.lang == Lang::Rust => out.push('\r'),
                        b't' if self.lang == Lang::Rust => out.push('\t'),
                        b'0' if self.lang == Lang::Rust => out.push('\0'),
                        b'\'' if self.lang == Lang::Rust => out.push('\''),
                        b'x' if self.lang == Lang::Rust => {
                            let hex = self.src.get(self.pos..self.pos + 2).unwrap_or("");
                            let v = u8::from_str_radix(hex, 16).map_err(|_| self.error(start, "a bad \\x escape"))?;
                            out.push(char::from(v));
                            self.pos += 2;
                        }
                        b'\n' | b'\r' if self.lang == Lang::Rust => {
                            // Line continuation: the break and the next line's indent vanish.
                            while self.peek(0).is_some_and(|c| c.is_ascii_whitespace()) {
                                self.pos += 1;
                            }
                        }
                        other => {
                            return Err(self.error(start, format!("unknown escape \\{}", char::from(other))));
                        }
                    }
                }
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn expect(&mut self, token: &str, what: &str) -> Result<(), ScanError> {
        self.skip_space()?;
        if !self.starts(token) {
            return Err(self.error(self.pos, format!("{what}: expected `{token}`")));
        }
        self.pos += token.len();
        Ok(())
    }

    fn slint_tr(&mut self) -> Result<(), ScanError> {
        let at = self.pos;
        self.pos += 3;
        self.expect("(", "@tr")?;
        let first = self.literal("@tr")?;
        self.skip_space()?;
        let (msgctxt, msgid) = if self.starts("=>") {
            self.pos += 2;
            (Some(first), self.literal("@tr")?)
        } else {
            (None, first)
        };
        self.skip_space()?;
        let msgid_plural = if self.peek(0) == Some(b'|') {
            self.pos += 1;
            let plural = self.literal("@tr")?;
            self.expect("%", "@tr plural")?;
            Some(plural)
        } else {
            None
        };
        self.push(msgctxt, msgid, msgid_plural, at);
        Ok(())
    }

    fn rust_macro(&mut self, plural: bool, at: usize) -> Result<(), ScanError> {
        let name = if plural { "trn!" } else { "tr!" };
        self.skip_space()?;
        if !matches!(self.peek(0), Some(b'(' | b'[' | b'{')) {
            return Err(self.error(at, format!("{name}: expected `(`")));
        }
        self.pos += 1;
        let first = self.literal(name)?;
        self.skip_space()?;
        let (msgctxt, msgid) = if self.starts("=>") {
            self.pos += 2;
            (Some(first), self.literal(name)?)
        } else {
            (None, first)
        };
        let msgid_plural = if plural {
            self.expect(",", name)?;
            Some(self.literal(name)?)
        } else {
            None
        };
        self.push(msgctxt, msgid, msgid_plural, at);
        Ok(())
    }
}

/// The `@tr` messages of a `.slint` file.
pub fn scan_slint(file: &str, src: &str) -> Result<Vec<Found>, ScanError> {
    let mut s = Scanner::new(file, src, Lang::Slint);
    s.code(false)?;
    Ok(s.out)
}

/// The `tr!`/`trn!` messages of a `.rs` file.
pub fn scan_rust(file: &str, src: &str) -> Result<Vec<Found>, ScanError> {
    let mut s = Scanner::new(file, src, Lang::Rust);
    s.code(false)?;
    Ok(s.out)
}
