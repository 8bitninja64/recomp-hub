//! Reading and changing values in a game's own INI settings file (graphics presets, Safe Mode,
//! the mods master switch). The game owns the file; Recomp Hub only edits single values and
//! leaves every other byte as it was.
//!
//! # How the file is read (strict, like a plain INI reader with no extras)
//!
//! Games parse their settings in many small ways; Recomp Hub reads the way the simplest reader
//! does, and refuses to write where a different reader could see something else:
//!
//! - lines end at `\n`; spaces, tabs and `\r` around a line, key or value are trimmed (nothing
//!   else: no Unicode spaces);
//! - a trimmed line starting with `;` or `#` is a comment; there are no inline comments, so in
//!   `key = false ; note` the value is `false ; note`;
//! - a trimmed line `[name]` starts section `name`, matched exactly: no trimming inside the
//!   brackets, no case folding (`[MODS]` and `[ mods ]` are not `[mods]`);
//! - a UTF-8 byte order mark (BOM) is not stripped: it is part of the first line, so a first line
//!   `<BOM>[mods]` is not a section header;
//! - other lines are `key = value`, split at the first `=`; the key is matched exactly;
//! - when a key appears more than once in a section (also across repeated sections) the last
//!   one wins.
//!
//! [`get`] returns the raw last value. Callers that interpret it as on/off accept only exact
//! words: the manifest's declared `on`/`off` values ([`word_state`]) or the classic lower-case
//! set `true`/`1`/`yes`/`on` and `false`/`0`/`no`/`off` ([`classic_bool`]); `TRUE` is neither.
//!
//! # How a value is written
//!
//! A write refuses (with a clear [`IniError::Refused`], never a guess, and without touching the
//! file) when the file is ambiguous for the target `section/key`:
//!
//! - the key's (last) line has text after the value that starts with `;` or `#` after a space,
//!   or the value starts with `;` (an inline comment to some readers, part of the value to
//!   others);
//! - a section header differs from the target only by case or spaces (`[MODS]`, `[ mods ]`) or
//!   has text after its `]`;
//! - a BOM precedes the target section's header on the first line;
//! - a key in the target section differs from the target key only by case (a reader that
//!   lower-cases keys takes it as the target key);
//! - the file holds a Ctrl+Z byte (0x1A), where a C runtime reading in text mode on Windows
//!   stops reading.
//!
//! # Files without sections (flat files)
//!
//! A key without a `/` (`video.fullscreen`, `master_volume`) names a key in a flat file: a file
//! of `key=value` lines and no `[section]` headers, read the way the simplest such readers do
//! (one splits at the first `=` without trimming spaces, one trims; both let the last occurrence
//! win). So, on top of the rules above, a flat key is refused when:
//!
//! - the file has a line that looks like a section header (readers differ on what follows it);
//! - the key's last line is not exactly `key=value`: a space or tab before or after the key, the
//!   `=` or the value makes a reader that does not trim see another key or value.
//!
//! A missing flat key is added at the end of the file as `key=value`, without spaces.
//!
//! [`read`] applies the same rules to reading: it returns the value only when the file is not
//! ambiguous for that key, so a caller never shows a state a different reader would not see.
//!
//! Values containing a line break, or that look like an inline comment, are refused too; values
//! are written trimmed. Otherwise only the bytes of the LAST occurrence's value change; a missing
//! key is added after the last line of the last matching section, a missing section at the end
//! of the file, both with the file's dominant line ending (and no final line ending is added
//! where the file had none). [`apply_file`] writes a temporary file, syncs it, renames it over
//! the original, reads it back and succeeds only when every key's last value equals the written
//! value exactly.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `section/key` -> value, as in `[graphics.presets] set`.
pub type Values = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IniError {
    /// The file (or the value) is ambiguous for this key; nothing was written.
    #[error("{key} was not changed: {reason}")]
    Refused { key: String, reason: String },
    /// After writing, the file does not hold the value.
    #[error("{key} reads {found:?} after writing {wanted:?}.")]
    NotVerified { key: String, wanted: String, found: Option<String> },
}

impl From<IniError> for std::io::Error {
    fn from(e: IniError) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e)
    }
}

const BOM: char = '\u{feff}';
/// Ends a text-mode read in the Windows C runtime.
const CTRL_Z: char = '\u{1a}';

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r')
}

fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Section names compared the loose way some readers do (for detecting ambiguity only).
fn loose(name: &str) -> String {
    trim(name).to_ascii_lowercase()
}

enum Line<'a> {
    Blank,
    Comment,
    Header(&'a str),
    Key { key: &'a str, value: &'a str },
    Other,
}

fn classify(content: &str) -> Line<'_> {
    let t = trim(content);
    if t.is_empty() {
        Line::Blank
    } else if t.starts_with([';', '#']) {
        Line::Comment
    } else if t.len() >= 2 && t.starts_with('[') && t.ends_with(']') {
        Line::Header(&t[1..t.len() - 1])
    } else if let Some((k, v)) = t.split_once('=') {
        Line::Key { key: trim(k), value: trim(v) }
    } else {
        Line::Other
    }
}

/// The name in a line that looks like a header but is not one (`[mods] ; note`).
fn header_like(content: &str) -> Option<&str> {
    let t = trim(content).strip_prefix('[')?;
    t.find(']').map(|end| &t[..end])
}

/// Text after a value that some readers take as an inline comment.
fn looks_commented(value: &str) -> bool {
    value.starts_with(';')
        || value
            .char_indices()
            .any(|(i, c)| matches!(c, ';' | '#') && value[..i].ends_with([' ', '\t']))
}

/// `section/key` -> (Some(section), key); a key without `/` -> (None, key), a flat-file key.
fn split_key(full: &str) -> Result<(Option<&str>, &str), IniError> {
    let refused = |reason: &str| IniError::Refused { key: full.to_string(), reason: reason.to_string() };
    let (section, key) = match full.split_once('/') {
        Some((section, key)) => (Some(section), key),
        None => (None, full),
    };
    let bad_key = key.is_empty() || trim(key) != key || key.contains(['=', '\n', '[', ';', '#']);
    let bad_section = section.is_some_and(|s| s.is_empty() || s.contains(['[', ']', '\n']));
    if bad_key || bad_section || (section.is_none() && key.contains(['/', ' ', '\t'])) {
        return Err(refused("not a \"section/key\" or flat \"key\" name"));
    }
    Ok((section, key))
}

/// Reads one value (`section/key`): the raw trimmed value of its last occurrence.
pub fn get(text: &str, full_key: &str) -> Option<String> {
    Doc::parse(text).get(full_key)
}

/// Reads one value (`section/key`) only when every reader would see the same one: the raw
/// trimmed value of its last occurrence (`None` when missing), or [`IniError::Refused`] when the
/// file is ambiguous for this key (the same rules that refuse a write; for example a key that
/// differs only by case, which a reader that lower-cases keys takes as this key).
pub fn read(text: &str, full_key: &str) -> Result<Option<String>, IniError> {
    let doc = Doc::parse(text);
    doc.check(full_key)?;
    Ok(doc.get(full_key))
}

/// `true`/`1`/`yes`/`on` -> on, `false`/`0`/`no`/`off` -> off, exactly (lower case); anything
/// else is neither.
pub fn classic_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// `on` -> on, `off` -> off, compared exactly; anything else is neither.
pub fn word_state(value: &str, on: &str, off: &str) -> Option<bool> {
    if value == on {
        Some(true)
    } else if value == off {
        Some(false)
    } else {
        None
    }
}

/// Returns `text` with every value of `values` set (see the module docs), or the first refusal.
pub fn set(text: &str, values: &Values) -> Result<String, IniError> {
    let mut doc = Doc::parse(text);
    for (key, value) in values {
        doc.set(key, value)?;
    }
    Ok(doc.text())
}

/// Whether the file currently holds every value of `values` exactly, without ambiguity.
pub fn matches(text: &str, values: &Values) -> bool {
    let doc = Doc::parse(text);
    values.iter().all(|(k, v)| doc.check(k).is_ok() && doc.get(k).as_deref() == Some(trim(v)))
}

/// Applies `values` to the settings file at `path` (see the module docs); a missing file is
/// created starting with `header_comment` (one or more comment lines, may be empty). Before the
/// first change Recomp Hub makes, the file is copied to `<name>.recomp-hub-backup` (never
/// overwritten afterwards), so the player's original settings can always be restored. Returns
/// the backup path, if one exists. Errors carry an [`IniError`] when the file was refused or did
/// not read back as written; a refused file is left unchanged.
pub fn apply_file(path: &Path, values: &Values, header_comment: &str) -> std::io::Result<Option<PathBuf>> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let backup = path.with_file_name(format!("{name}.recomp-hub-backup"));
    let (text, existed) = match std::fs::read(path) {
        Ok(bytes) => (String::from_utf8(bytes).map_err(|_| not_text(path))?, true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let header = if values.keys().any(|k| !k.contains('/')) { flat_comment(header_comment) } else { header_comment.to_string() };
            (if header.is_empty() { String::new() } else { format!("{header}\n") }, false)
        }
        Err(e) => return Err(e),
    };
    let updated = set(&text, values)?;
    if !existed || updated != text {
        if existed && !backup.exists() {
            std::fs::copy(path, &backup)?;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_atomic(path, updated.as_bytes())?;
    }
    // Read back: success only when the file on disk holds every value.
    let on_disk = String::from_utf8(std::fs::read(path)?).map_err(|_| not_text(path))?;
    let doc = Doc::parse(&on_disk);
    for (key, value) in values {
        doc.check(key)?;
        let found = doc.get(key);
        if found.as_deref() != Some(trim(value)) {
            return Err(IniError::NotVerified { key: key.clone(), wanted: trim(value).to_string(), found }.into());
        }
    }
    Ok(backup.exists().then_some(backup))
}

/// Comment lines for a flat file: `#`, which every flat reader skips (some read `;` as a key).
fn flat_comment(header: &str) -> String {
    header.lines().map(|l| l.strip_prefix(';').map_or_else(|| l.to_string(), |rest| format!("#{rest}"))).collect::<Vec<_>>().join("\n")
}

fn not_text(path: &Path) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{} is not a text settings file.", path.display()))
}

/// Writes `<name>.recomp-hub-tmp` next to `path`, syncs it to disk, then renames it over `path`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.recomp-hub-tmp"));
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    written.and_then(|()| std::fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// What a scan of the file found for one `section/key`.
struct Scan {
    /// Line of the key's last occurrence in the section.
    last: Option<usize>,
    /// Index after the last non-blank line of the last matching section.
    section_end: Option<usize>,
    /// Why writing this key would be ambiguous.
    problem: Option<String>,
}

/// An INI text as lines that keep their own terminators, so unchanged lines stay byte for byte.
/// Each edit has an exact inverse: changing a value only replaces the value's characters,
/// inserting a line is undone by [`Doc::remove`]. The rules are those of the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    /// (content without terminator, terminator: "", "\n" or "\r\n").
    lines: Vec<(String, &'static str)>,
    /// The dominant line ending, for added lines.
    newline: &'static str,
}

impl Doc {
    pub fn parse(text: &str) -> Doc {
        let lines: Vec<(String, &'static str)> = text
            .split_inclusive('\n')
            .map(|l| {
                if let Some(c) = l.strip_suffix("\r\n") {
                    (c.to_string(), "\r\n")
                } else if let Some(c) = l.strip_suffix('\n') {
                    (c.to_string(), "\n")
                } else {
                    (l.to_string(), "")
                }
            })
            .collect();
        let crlf = lines.iter().filter(|(_, t)| *t == "\r\n").count();
        let lf = lines.iter().filter(|(_, t)| *t == "\n").count();
        Doc { lines, newline: if crlf > lf { "\r\n" } else { "\n" } }
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|(c, t)| format!("{c}{t}")).collect()
    }

    fn scan(&self, section: Option<&str>, key: &str) -> Scan {
        match section {
            Some(section) => self.scan_section(section, key),
            None => self.scan_flat(key),
        }
    }

    /// A key in a file without sections (see the module docs).
    fn scan_flat(&self, key: &str) -> Scan {
        let mut scan = Scan { last: None, section_end: None, problem: None };
        let mut problems = Vec::new();
        for (i, (content, _)) in self.lines.iter().enumerate() {
            if content.contains(CTRL_Z) {
                problems.push(format!(
                    "line {} holds a Ctrl+Z byte (0x1A), where a game reading in text mode on Windows stops reading",
                    i + 1
                ));
            }
            let line = classify(content);
            if matches!(line, Line::Header(_)) || header_like(content).is_some() {
                problems.push(format!(
                    "line {} \"{}\" looks like a section header, but this file is read without sections",
                    i + 1,
                    trim(content)
                ));
            }
            if let Line::Key { key: k, .. } = line {
                if k == key {
                    scan.last = Some(i);
                } else if k.eq_ignore_ascii_case(key) {
                    problems.push(format!("the key \"{k}\" differs from \"{key}\" only by case"));
                }
            }
        }
        if let Some(i) = scan.last {
            let content = &self.lines[i].0;
            let exact = content.split_once('=').is_some_and(|(k, v)| k == key && trim(v) == v);
            if !exact {
                problems.push(format!(
                    "its line \"{}\" has spaces around the key, the = or the value, which some games keep as part of the name or value",
                    trim(content)
                ));
            } else if let Line::Key { value, .. } = classify(content)
                && looks_commented(value)
            {
                problems.push(format!(
                    "its line \"{}\" has text after the value that some games read as part of the value",
                    trim(content)
                ));
            }
        }
        scan.problem = problems.into_iter().next();
        scan
    }

    fn scan_section(&self, section: &str, key: &str) -> Scan {
        let mut scan = Scan { last: None, section_end: None, problem: None };
        let mut problems = Vec::new();
        let mut inside = false;
        for (i, (content, _)) in self.lines.iter().enumerate() {
            if content.contains(CTRL_Z) {
                problems.push(format!(
                    "line {} holds a Ctrl+Z byte (0x1A), where a game reading in text mode on Windows stops reading",
                    i + 1
                ));
            }
            if i == 0
                && let Some(rest) = content.strip_prefix(BOM)
                && header_like(rest).is_some_and(|n| loose(n) == loose(section))
            {
                problems.push(format!(
                    "the file starts with a byte order mark (BOM) right before [{section}], so a game may not see that section"
                ));
            }
            let line = classify(content);
            if !matches!(line, Line::Header(_))
                && let Some(n) = header_like(content)
                && loose(n) == loose(section)
            {
                problems.push(format!("the line \"{}\" is not a clean [{section}] header", trim(content)));
            }
            match line {
                Line::Header(name) => {
                    inside = name == section;
                    if inside {
                        scan.section_end = Some(i + 1);
                    } else if loose(name) == loose(section) {
                        problems.push(format!("the section [{name}] differs from [{section}] only by case or spaces"));
                    }
                }
                Line::Key { key: k, .. } if inside => {
                    if k == key {
                        scan.last = Some(i);
                    } else if k.eq_ignore_ascii_case(key) {
                        problems.push(format!("the key \"{k}\" differs from \"{key}\" only by case"));
                    }
                    scan.section_end = Some(i + 1);
                }
                Line::Blank => {}
                _ if inside => scan.section_end = Some(i + 1),
                _ => {}
            }
        }
        if let Some(i) = scan.last
            && let Line::Key { value, .. } = classify(&self.lines[i].0)
            && looks_commented(value)
        {
            problems.push(format!(
                "its line \"{}\" has text after the value that some games read as part of the value",
                trim(&self.lines[i].0)
            ));
        }
        scan.problem = problems.into_iter().next();
        scan
    }

    /// The raw trimmed value of the key's last occurrence.
    pub fn get(&self, full: &str) -> Option<String> {
        let i = self.line_of(full)?;
        match classify(&self.lines[i].0) {
            Line::Key { value, .. } => Some(value.to_string()),
            _ => None,
        }
    }

    /// Index of the line holding the key's last occurrence.
    pub fn line_of(&self, full: &str) -> Option<usize> {
        let (section, key) = split_key(full).ok()?;
        self.scan(section, key).last
    }

    /// Whether writing this key is allowed (see the module docs).
    pub fn check(&self, full: &str) -> Result<(), IniError> {
        let (section, key) = split_key(full)?;
        match self.scan(section, key).problem {
            Some(reason) => Err(IniError::Refused { key: full.to_string(), reason }),
            None => Ok(()),
        }
    }

    /// Sets the key's last occurrence to `value` (trimmed), or adds it.
    pub fn set(&mut self, full: &str, value: &str) -> Result<(), IniError> {
        let (section, key) = split_key(full)?;
        if value.contains(['\n', '\r']) || looks_commented(trim(value)) {
            return Err(IniError::Refused {
                key: full.to_string(),
                reason: format!("the value {value:?} has a line break or looks like a comment"),
            });
        }
        let value = trim(value);
        let scan = self.scan(section, key);
        if let Some(reason) = scan.problem {
            return Err(IniError::Refused { key: full.to_string(), reason });
        }
        if let Some(i) = scan.last {
            let line = &mut self.lines[i].0;
            let range = value_range(line);
            line.replace_range(range, value);
        } else if section.is_none() {
            self.insert(self.lines.len(), format!("{key}={value}"));
        } else if let Some(at) = scan.section_end {
            self.insert(at, format!("{key} = {value}"));
        } else {
            self.insert(self.lines.len(), format!("[{}]", section.unwrap_or_default()));
            self.insert(self.lines.len(), format!("{key} = {value}"));
        }
        Ok(())
    }

    /// Inserts a line before `at`. At the end of a file without a final newline, the new line
    /// becomes the unterminated last line (so removing it restores the file exactly).
    fn insert(&mut self, at: usize, content: String) {
        let nl = self.newline;
        if at == self.lines.len() && self.lines.last().is_some_and(|(_, t)| t.is_empty()) {
            self.lines.last_mut().unwrap().1 = nl;
            self.lines.push((content, ""));
        } else {
            self.lines.insert(at, (content, nl));
        }
    }

    /// Removes a line (the exact inverse of `insert`).
    fn remove_line(&mut self, at: usize) {
        let (_, terminator) = self.lines.remove(at);
        if terminator.is_empty()
            && at == self.lines.len()
            && let Some(last) = self.lines.last_mut()
        {
            last.1 = "";
        }
    }

    /// Removes the key's last occurrence; a section header left with nothing after it at the end
    /// of the file (as [`Doc::set`] adds a new section) is removed too.
    pub fn remove(&mut self, full: &str) {
        let Some(i) = self.line_of(full) else { return };
        self.remove_line(i);
        let Ok((Some(section), _)) = split_key(full) else { return };
        if i > 0 && i == self.lines.len() && matches!(classify(&self.lines[i - 1].0), Line::Header(h) if h == section) {
            self.remove_line(i - 1);
        }
    }
}

/// Byte range of the value in a `key = value` line (empty, after the spaces, when there is none).
fn value_range(line: &str) -> std::ops::Range<usize> {
    let eq = line.find('=').map_or(line.len(), |e| e + 1);
    let after = &line[eq..];
    let core = trim(after);
    if core.is_empty() {
        let at = eq + after.len() - after.trim_start_matches([' ', '\t']).len();
        at..at
    } else {
        let start = eq + after.len() - after.trim_start_matches(is_space).len();
        start..start + core.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> Values {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    const FILE: &str = "; Settings\n[display]\n; Fullscreen\nfullscreen = false\nresolution_scale = 1  ; 1 = 720p\n\n[audio]\nvolume = 100\n";

    #[test]
    fn changes_in_place_and_keeps_comments() {
        let out = set(FILE, &values(&[("display/fullscreen", "true"), ("audio/volume", "50")])).unwrap();
        assert_eq!(out, FILE.replace("fullscreen = false", "fullscreen = true").replace("volume = 100", "volume = 50"));
        assert_eq!(get(&out, "display/fullscreen").as_deref(), Some("true"));
        // Keys and sections are matched exactly: a differently cased name is another key.
        assert_eq!(get(&out, "Display/FULLSCREEN"), None);
        // A line with an inline comment is refused rather than guessed.
        let refused = set(FILE, &values(&[("display/resolution_scale", "2")])).unwrap_err();
        assert!(matches!(refused, IniError::Refused { .. }), "{refused}");
        assert_eq!(get(FILE, "display/resolution_scale").as_deref(), Some("1  ; 1 = 720p"));
    }

    #[test]
    fn adds_missing_keys_and_sections() {
        let out = set(FILE, &values(&[("display/vsync", "true"), ("graphics/msaa", "4")])).unwrap();
        let display = out.find("[display]").unwrap();
        let audio = out.find("[audio]").unwrap();
        let vsync = out.find("vsync = true").unwrap();
        assert!(display < vsync && vsync < audio, "{out}");
        assert!(out.ends_with("[graphics]\nmsaa = 4\n"), "{out}");
        assert!(matches(&out, &values(&[("display/vsync", "true"), ("graphics/msaa", "4")])));
    }

    #[test]
    fn keeps_windows_line_endings() {
        let out = set("[a]\r\nb = 1\r\n", &values(&[("a/b", "2")])).unwrap();
        assert_eq!(out, "[a]\r\nb = 2\r\n");
    }

    fn write_and_apply(text: &[u8], key: &str, value: &str) -> (std::io::Result<Option<PathBuf>>, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.ini");
        std::fs::write(&path, text).unwrap();
        let result = apply_file(&path, &values(&[(key, value)]), "");
        (result, std::fs::read(&path).unwrap())
    }

    #[test]
    fn a_inline_comment_is_refused_and_file_unchanged() {
        let text = b"[mods]\nfile_mods = false ; note\n";
        let (result, after) = write_and_apply(text, "mods/file_mods", "true");
        assert!(result.is_err(), "{:?}", String::from_utf8_lossy(&after));
        assert_eq!(after, text);
        // Read as the game reads it: the whole rest of the line.
        assert_eq!(get("[mods]\nfile_mods = false ; note\n", "mods/file_mods").as_deref(), Some("false ; note"));
    }

    #[test]
    fn b_duplicate_key_last_one_wins() {
        let text = "[mods]\nfile_mods = false\nfile_mods = false\n";
        assert_eq!(get("[mods]\nk = 1\nk = 2\n", "mods/k").as_deref(), Some("2"));
        assert_eq!(get("[mods]\nk = 1\n[other]\nk = 3\n[mods]\nk = 2\n", "mods/k").as_deref(), Some("2"));
        let (result, after) = write_and_apply(text.as_bytes(), "mods/file_mods", "true");
        result.unwrap();
        assert_eq!(String::from_utf8(after).unwrap(), "[mods]\nfile_mods = false\nfile_mods = true\n");
    }

    #[test]
    fn c_section_names_match_exactly() {
        assert_eq!(get("[MODS]\nk = 1\n", "mods/k"), None);
        assert_eq!(get("[ mods ]\nk = 1\n", "mods/k"), None);
        assert_eq!(get("  [mods]  \nk = 1\n", "mods/k").as_deref(), Some("1"));
        for text in ["[MODS]\nk = 1\n", "[ mods ]\nk = 1\n", "[mods] ; c\nk = 1\n"] {
            let (result, after) = write_and_apply(text.as_bytes(), "mods/k", "2");
            assert!(result.is_err(), "{text:?} -> {:?}", String::from_utf8_lossy(&after));
            assert_eq!(after, text.as_bytes());
        }
    }

    #[test]
    fn d_booleans_are_exact_lower_case_words() {
        for v in ["true", "1", "yes", "on"] {
            assert_eq!(classic_bool(v), Some(true), "{v}");
        }
        for v in ["false", "0", "no", "off"] {
            assert_eq!(classic_bool(v), Some(false), "{v}");
        }
        for v in ["TRUE", "Yes", "ON", "True", " true", "true ; c", ""] {
            assert_eq!(classic_bool(v), None, "{v}");
        }
        assert_eq!(word_state("enabled", "enabled", "disabled"), Some(true));
        assert_eq!(word_state("Enabled", "enabled", "disabled"), None);
        assert_eq!(word_state("disabled", "enabled", "disabled"), Some(false));
        // Matching a preset compares values exactly.
        assert!(!matches("[a]\nb = TRUE\n", &values(&[("a/b", "true")])));
    }

    #[test]
    fn e_bom_is_not_stripped() {
        let text = b"\xEF\xBB\xBF[mods]\nfile_mods = false\n";
        assert_eq!(get(std::str::from_utf8(text).unwrap(), "mods/file_mods"), None);
        let (result, after) = write_and_apply(text, "mods/file_mods", "true");
        assert!(result.is_err(), "{:?}", String::from_utf8_lossy(&after));
        assert_eq!(after, text);
        // A BOM before another section does not matter.
        let text = b"\xEF\xBB\xBF; c\n[mods]\nfile_mods = false\n";
        let (result, after) = write_and_apply(text, "mods/file_mods", "true");
        result.unwrap();
        assert_eq!(after, b"\xEF\xBB\xBF; c\n[mods]\nfile_mods = true\n");
    }

    #[test]
    fn f_edits_are_byte_preserving() {
        // Mixed line endings, no final newline, odd spacing: only the value bytes change.
        let text = b"; c\r\n[a]\nb=1\r\n  x =  y  \r\n[c]\nd = 2";
        let (result, after) = write_and_apply(text, "a/x", "z");
        result.unwrap();
        assert_eq!(after, b"; c\r\n[a]\nb=1\r\n  x =  z  \r\n[c]\nd = 2");
        // A new key goes after the section's last line; a new section at the end, both with the
        // dominant line ending, and no final newline is added where there was none.
        let (result, after) = write_and_apply(text, "a/new", "v");
        result.unwrap();
        assert_eq!(after, b"; c\r\n[a]\nb=1\r\n  x =  y  \r\nnew = v\r\n[c]\nd = 2");
        let (result, after) = write_and_apply(text, "e/f", "g");
        result.unwrap();
        assert_eq!(after, b"; c\r\n[a]\nb=1\r\n  x =  y  \r\n[c]\nd = 2\r\n[e]\r\nf = g");
        // No temporary file is left.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.ini");
        apply_file(&path, &values(&[("a/b", "c")]), "; h").unwrap();
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [std::ffi::OsString::from("Game.ini")]);
    }

    #[test]
    fn key_case_variant_is_refused() {
        let text = b"[mods]\nFile_Mods = false\n";
        let (result, after) = write_and_apply(text, "mods/file_mods", "true");
        assert!(result.is_err());
        assert_eq!(after, text);
    }

    #[test]
    fn ambiguous_keys_cannot_be_read() {
        // A reader that lower-cases keys reads `File_Mods` as file_mods = false.
        assert_eq!(read("[mods]\nfile_mods = true\nFILE_MODS = false\n", "mods/file_mods").map_err(|_| ()), Err(()));
        assert_eq!(read("[mods]\nFile_Mods = false\n", "mods/file_mods").map_err(|_| ()), Err(()));
        assert_eq!(read("[MODS]\nfile_mods = false\n", "mods/file_mods").map_err(|_| ()), Err(()));
        assert_eq!(read("[mods]\nfile_mods = true ; x\n", "mods/file_mods").map_err(|_| ()), Err(()));
        // Clean files read as before; other keys of the same file are not affected.
        assert_eq!(read("[mods]\nfile_mods = 0\n", "mods/file_mods"), Ok(Some("0".into())));
        assert_eq!(read("[mods]\nOther = 1\nfile_mods = 0\n", "mods/file_mods"), Ok(Some("0".into())));
        assert_eq!(read("", "mods/file_mods"), Ok(None));
    }

    #[test]
    fn ctrl_z_is_refused() {
        // A C runtime reading in text mode on Windows stops at Ctrl+Z (0x1A): the game would read
        // `false` here while a full reader sees `true`.
        let text = b"[mods]\nfile_mods = false\n\x1a\n[mods]\nfile_mods = true\n";
        assert!(read(std::str::from_utf8(text).unwrap(), "mods/file_mods").is_err());
        let (result, after) = write_and_apply(text, "mods/file_mods", "false");
        assert!(result.is_err());
        assert_eq!(after, text);
        assert!(!matches(std::str::from_utf8(text).unwrap(), &values(&[("mods/file_mods", "true")])));
    }

    #[test]
    fn values_that_cannot_be_written_are_refused() {
        for bad in ["a\nb", "x ; y", "x\r"] {
            let (result, after) = write_and_apply(b"[a]\nb = 1\n", "a/b", bad);
            assert!(result.is_err(), "{bad:?}");
            assert_eq!(after, b"[a]\nb = 1\n");
        }
        // A colour value is fine.
        let (result, after) = write_and_apply(b"[a]\nb = #ffffff\n", "a/b", "#000000");
        result.unwrap();
        assert_eq!(after, b"[a]\nb = #000000\n");
    }

    #[test]
    fn doc_set_then_restore_is_byte_exact() {
        // What Safe Mode does: set values, later put the old ones back or remove added lines.
        for text in [
            "",
            "a",
            "[t]\n",
            "[s]\na = 1",
            "[s]\nk=1",
            "[s]\nk =\n",
            "[s]\nk = \r\n",
            "[x]\r\nk = v\r\n",
            "\u{feff}; c\r\n[s]\r\nk = true\r\nl=a,b\r\n\r\n[t]\r\nv = 80",
            "[s]\nk = 1\n[s]\nk = 2\n",
        ] {
            let mut d = Doc::parse(text);
            let before = d.get("s/k");
            d.set("s/k", "new").unwrap();
            assert_eq!(d.get("s/k").as_deref(), Some("new"), "{text:?}");
            match before {
                Some(old) => d.set("s/k", &old).unwrap(),
                None => d.remove("s/k"),
            }
            assert_eq!(d.text(), text);
        }
    }

    #[test]
    fn backs_up_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.ini");
        std::fs::write(&path, FILE).unwrap();
        let backup = apply_file(&path, &values(&[("audio/volume", "50")]), "").unwrap().unwrap();
        apply_file(&path, &values(&[("audio/volume", "10")]), "").unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), FILE);
        assert_eq!(get(&std::fs::read_to_string(&path).unwrap(), "audio/volume").as_deref(), Some("10"));

        let fresh = dir.path().join("New.ini");
        assert!(apply_file(&fresh, &values(&[("a/b", "c")]), "; made by test").unwrap().is_none());
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "; made by test\n[a]\nb = c\n");
        // Applying the same values again changes nothing and makes no backup.
        let bytes = std::fs::read(&fresh).unwrap();
        assert!(apply_file(&fresh, &values(&[("a/b", "c")]), "").unwrap().is_none());
        assert_eq!(std::fs::read(&fresh).unwrap(), bytes);
    }


    // Flat files (no sections). The two readers below model the flat readers games use: one
    // splits at the first `=` and keeps spaces (only a trailing `\r` goes, `#` or `;` in column 0
    // is a comment); one trims the line, key and value (`#` after trimming is a comment). Both
    // let the last occurrence win and skip lines without `=`.
    fn untrimmed_reader(text: &str, key: &str) -> Option<String> {
        let mut found = None;
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let Some(eq) = line.find('=') else { continue };
            if line.starts_with(['#', ';']) {
                continue;
            }
            if &line[..eq] == key {
                found = Some(line[eq + 1..].to_string());
            }
        }
        found
    }

    fn trimming_reader(text: &str, key: &str) -> Option<String> {
        let t = |s: &str| s.trim_matches([' ', '\t', '\r', '\n']).to_string();
        let mut found = None;
        for line in text.split('\n') {
            let line = t(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some(eq) = line.find('=') else { continue };
            if t(&line[..eq]) == key {
                found = Some(t(&line[eq + 1..]));
            }
        }
        found
    }

    #[test]
    fn flat_keys_change_in_place_and_are_added_without_spaces() {
        let text = "# written by the game\nrom=C:/games/x.zip\nmsaa=0\r\nmaster_volume=80\n";
        let out = set(text, &values(&[("msaa", "4"), ("video.fullscreen", "1")])).unwrap();
        assert_eq!(out, "# written by the game\nrom=C:/games/x.zip\nmsaa=4\r\nmaster_volume=80\nvideo.fullscreen=1\n");
        assert_eq!(read(&out, "video.fullscreen").unwrap().as_deref(), Some("1"));
        assert_eq!(set("", &values(&[("a", "1")])).unwrap(), "a=1\n");
        assert_eq!(set("a=1", &values(&[("b", "2")])).unwrap(), "a=1\nb=2");
        // The last occurrence wins and is the one changed.
        assert_eq!(set("msaa=0\nmsaa=2\n", &values(&[("msaa", "8")])).unwrap(), "msaa=0\nmsaa=8\n");
        assert_eq!(read("msaa=0\nmsaa=2\n", "msaa").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn flat_keys_refuse_what_a_flat_reader_could_read_differently() {
        let refused = |text: &str| {
            assert!(matches!(set(text, &values(&[("msaa", "4")])), Err(IniError::Refused { .. })), "{text:?}");
            assert!(read(text, "msaa").is_err(), "{text:?}");
        };
        refused("msaa = 0\n");
        refused("msaa =0\n");
        refused("msaa= 0\n");
        refused("msaa=0 \n");
        refused("msaa=0\t\n");
        refused(" msaa=0\n");
        refused("msaa=0\n msaa=2\n");
        refused("[video]\nmsaa=0\n");
        refused("msaa=0\n[video]\n");
        refused("[video] ; note\n");
        refused("MSAA=1\n");
        refused("msaa=0 # 4x\n");
        refused("msaa=0\n\u{1a}\n");
        // Clean lines elsewhere do not matter; a clean last line wins.
        assert_eq!(read("msaa = 9\nmsaa=2\n", "msaa").unwrap().as_deref(), Some("2"));
        assert_eq!(read("other = 1\nmsaa=2\n", "msaa").unwrap().as_deref(), Some("2"));
        // Names that cannot be flat keys.
        for bad in ["", " msaa", "a b", "a=b", "#a", ";a", "[a"] {
            assert!(set("", &values(&[(bad, "1")])).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn flat_reads_agree_with_both_flat_readers() {
        let files = [
            "msaa=4\n",
            "msaa=4",
            "msaa=4\r\n",
            "# msaa=1\nmsaa=4\n",
            ";msaa=1\nmsaa=4\n",
            "msaa=1\nmsaa=4\n",
            "msaa = 1\nmsaa=4\n",
            "msaa=\n",
            "msaa=a=b\n",
            "\u{feff}msaa=1\n",
            "\u{feff}# head\nmsaa=4\n",
            "x=1\n  # msaa=2\nmsaa=4\n",
            "nothing here\n",
            "msaa_extra=1\n",
        ];
        for text in files {
            let Ok(ours) = read(text, "msaa") else { continue };
            assert_eq!(ours, untrimmed_reader(text, "msaa"), "{text:?}");
            assert_eq!(ours, trimming_reader(text, "msaa"), "{text:?}");
            // And after writing, both readers see the written value.
            let Ok(out) = set(text, &values(&[("msaa", "8")])) else { continue };
            assert_eq!(untrimmed_reader(&out, "msaa").as_deref(), Some("8"), "{text:?}");
            assert_eq!(trimming_reader(&out, "msaa").as_deref(), Some("8"), "{text:?}");
        }
    }

    #[test]
    fn a_new_flat_file_gets_hash_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        apply_file(&path, &values(&[("video.fullscreen", "1")]), "; Settings file created by Recomp Hub.").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Settings file created by Recomp Hub.\nvideo.fullscreen=1\n");
        assert_eq!(trimming_reader(&std::fs::read_to_string(&path).unwrap(), "video.fullscreen").as_deref(), Some("1"));
    }
}
