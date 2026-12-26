//! The game's per-mod ini file (`toggle = "ini"`, design "Enabled state" and rule 2).
//!
//! Parsing follows the game's own reader of this file (design "Enabled state"), not a general
//! INI reader:
//! - lines are split at `\n` (a final line without `\n` counts); trailing `\r` and spaces are
//!   trimmed (leading spaces are not, and tabs are not trimmed);
//! - empty lines and lines whose first byte is `#` or `;` are comments;
//! - a line whose first byte is `[` and last byte (after trimming) is `]` starts the section
//!   between them (compared exactly, byte for byte, case-sensitive);
//! - any other line is a key line when a section has started and it contains `" = "`: it is
//!   split at the **last** `" = "`; the key is compared exactly; a later line for the same key
//!   wins, also across repeated `[name]` sections (the game merges them);
//! - a missing file, section or key means **on**; otherwise on exactly when the value equals
//!   `IniToggle::on` ignoring ASCII case.
//!
//! On Windows ([`CTRL_Z_ENDS_TEXT`]) the text ends at the first Ctrl+Z byte (0x1A), because the
//! game reads the file through its C runtime in text mode, which stops there; bytes after it are
//! kept on writing but never read.
//!
//! A UTF-8 byte order mark is **not** stripped, because the game does not strip it: a first line
//! `\u{feff}[name]` does not start a section for the game, so it does not here either (its key
//! lines are then outside any section and ignored). Writing keeps the BOM bytes as they are.
//!
//! Writing changes only the one value (or inserts one line / appends one section) and keeps
//! every other byte: part lines, comments, other sections, line endings, unknown keys, a BOM.
//! The text is handled as bytes, so a file that is not UTF-8 is still preserved.

use crate::ModError;
use hub_manifest::IniToggle;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The temporary file a write goes to before it is renamed over the ini file.
pub const TMP_SUFFIX: &str = ".recomp-hub-tmp";
/// The copy of the file kept the first time Recomp Hub changes it (never overwritten later).
pub const BACKUP_SUFFIX: &str = ".recomp-hub-backup";

/// What the ini file says about one mod.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SectionInfo {
    /// A `[name]` header exists.
    pub present: bool,
    /// The value of the managed key in that section (last occurrence), as written.
    pub value: Option<String>,
    /// Key lines in the section other than the managed key (the game's part switches).
    pub other_lines: usize,
}

impl SectionInfo {
    /// On or off by the game's rule: missing section or key is on; otherwise the value equals
    /// `toggle.on` ignoring ASCII case.
    pub fn is_on(&self, toggle: &IniToggle) -> bool {
        match &self.value {
            None => true,
            Some(value) => value.as_bytes().eq_ignore_ascii_case(toggle.on.as_bytes()),
        }
    }
}

/// One line of the file, as byte offsets into the text.
#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    /// End of the line's content (the `\n` excluded).
    end: usize,
    /// `end` minus the trailing `\r` and spaces the game trims.
    trimmed: usize,
    /// The line is followed by `\n`.
    newline: bool,
}

fn lines(text: &[u8]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let (end, newline) = match text[start..].iter().position(|&b| b == b'\n') {
            Some(i) => (start + i, true),
            None => (text.len(), false),
        };
        let mut trimmed = end;
        while trimmed > start && (text[trimmed - 1] == b'\r' || text[trimmed - 1] == b' ') {
            trimmed -= 1;
        }
        out.push(Line { start, end, trimmed, newline });
        start = end + 1;
    }
    out
}

/// What a line means to the game (private; not [`crate::Kind`]).
enum Kind<'a> {
    /// Empty or comment, or a non-key line, or a key line before any section.
    Ignored,
    Header(&'a [u8]),
    /// Key line inside the current section: key bytes, value byte range in the text.
    Key(&'a [u8], usize, usize),
}

fn find_last(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).rev().find(|&i| &hay[i..i + needle.len()] == needle)
}

/// Classifies every line, tracking the current section like the game does.
fn parse(text: &[u8]) -> Vec<(Line, Kind<'_>, Option<&[u8]>)> {
    let mut current: Option<&[u8]> = None;
    let mut out = Vec::new();
    for line in lines(text) {
        let content = &text[line.start..line.trimmed];
        let kind = if content.is_empty() || content[0] == b'#' || content[0] == b';' {
            Kind::Ignored
        } else if content[0] == b'[' && content[content.len() - 1] == b']' && content.len() >= 2 {
            let name = &content[1..content.len() - 1];
            current = Some(name);
            Kind::Header(name)
        } else if let (Some(_), Some(eq)) = (current, find_last(content, b" = ")) {
            Kind::Key(&content[..eq], line.start + eq + 3, line.trimmed)
        } else {
            Kind::Ignored
        };
        out.push((line, kind, current));
    }
    out
}

/// The byte that ends a text-mode read on Windows (Ctrl+Z).
const CTRL_Z: u8 = 0x1a;

/// Whether the game stops reading at the first Ctrl+Z byte: true on Windows, where its C
/// runtime opens the file in text mode (CRLF is turned into LF, which the trimming above already
/// covers, and Ctrl+Z means end of file). Elsewhere it is an ordinary byte.
pub const CTRL_Z_ENDS_TEXT: bool = cfg!(windows);

/// The part of `text` the game reads (all of it, or up to the first Ctrl+Z when `ctrl_z`).
fn visible(text: &[u8], ctrl_z: bool) -> &[u8] {
    match text.iter().position(|&b| b == CTRL_Z) {
        Some(cut) if ctrl_z => &text[..cut],
        _ => text,
    }
}

/// Reads section `[name]` and key `key` from the file's bytes (game's parsing rules above,
/// including [`CTRL_Z_ENDS_TEXT`]).
pub fn section(text: &[u8], name: &str, key: &str) -> SectionInfo {
    section_in(text, name, key, CTRL_Z_ENDS_TEXT)
}

fn section_in(text: &[u8], name: &str, key: &str, ctrl_z: bool) -> SectionInfo {
    let text = visible(text, ctrl_z);
    let mut info = SectionInfo::default();
    for (_, kind, current) in parse(text) {
        match kind {
            Kind::Header(n) if n == name.as_bytes() => info.present = true,
            Kind::Key(k, from, to) if current == Some(name.as_bytes()) => {
                if k == key.as_bytes() {
                    info.value = Some(String::from_utf8_lossy(&text[from..to]).into_owned());
                } else {
                    info.other_lines += 1;
                }
            }
            _ => {}
        }
    }
    info
}

/// Reads the file at `path`; a missing file gives the default (absent) [`SectionInfo`].
pub fn read(path: &Path, name: &str, key: &str) -> Result<SectionInfo, ModError> {
    match std::fs::read(path) {
        Ok(text) => Ok(section(&text, name, key)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SectionInfo::default()),
        Err(e) => Err(ModError::Io(e)),
    }
}

/// A mod name can be an ini section (design rule 2): not empty, no `]`, no newline or other
/// control characters. [`ModError::BadName`] otherwise.
///
/// The game's parser would accept more (`[a]b]` is section `a]b` to it), but the design refuses
/// `]` so a section header never looks ambiguous. A leading `[`, `#` or `;` and trailing spaces
/// are fine for the game's parser (the line starts with `[` and ends with `]`), so they are
/// allowed here; the file-name rules of `check::check_mod_name` apply separately.
pub fn check_section_name(name: &str) -> Result<(), ModError> {
    let bad = |reason: &str| Err(ModError::BadName { name: name.to_string(), reason: reason.to_string() });
    if name.is_empty() {
        return bad("it is empty");
    }
    if name.contains(']') {
        return bad("the game's mod settings file cannot hold a name with \"]\"");
    }
    if name.chars().any(char::is_control) {
        return bad("it contains a line break or another control character");
    }
    Ok(())
}

/// The key and on/off values follow the manifest's rules (no `=`, `[`, `]`, `;`, `#`, control
/// characters, no leading or trailing space, not empty): anything else could not be read back
/// the way it was written.
fn check_token(what: &str, text: &str) -> Result<(), ModError> {
    let bad = text.is_empty()
        || text.starts_with(' ')
        || text.ends_with(' ')
        || text.chars().any(|c| c.is_control() || matches!(c, '=' | '[' | ']' | ';' | '#'));
    if bad {
        return Err(ModError::IniWrite(format!("the {what} \"{}\" cannot be written to the file", text.escape_debug())));
    }
    Ok(())
}

/// Returns `text` with `[name] key` set to `value`, changing nothing else:
/// - `[name]` with the key: the bytes after the last `" = "` of the (last) key line, up to its
///   line ending (trailing `\r`/spaces kept as they were), are replaced by `value`;
/// - `[name]` without the key: `key = value` plus the header line's own line ending is inserted
///   right after the (first) header line (when the header is the last line and has no line
///   ending, a line ending is added before and after the new line);
/// - no `[name]`: `\n[name]\nkey = value\n` is appended (a missing final newline is supplied
///   first; `\r\n` is used instead when the file's first line ends in `\r\n`).
///
/// When the last line ends in a bare `\r` (no `\n`), only `\n` is added to complete it.
///
/// With [`CTRL_Z_ENDS_TEXT`], all of this applies to the part before the first Ctrl+Z (what the
/// game reads): an appended section goes right before the Ctrl+Z, and the bytes from it on are
/// kept as they are.
///
/// Sections are never deleted. Refuses names that fail [`check_section_name`] and keys or values
/// that break the manifest's rules for them ([`ModError::IniWrite`]).
pub fn edit(text: &[u8], name: &str, key: &str, value: &str) -> Result<Vec<u8>, ModError> {
    edit_in(text, name, key, value, CTRL_Z_ENDS_TEXT)
}

fn edit_in(text: &[u8], name: &str, key: &str, value: &str, ctrl_z: bool) -> Result<Vec<u8>, ModError> {
    check_section_name(name)?;
    check_token("key", key)?;
    check_token("value", value)?;
    let seen = visible(text, ctrl_z);
    let mut out = edit_visible(seen, name, key, value);
    out.extend_from_slice(&text[seen.len()..]);
    Ok(out)
}

/// The line ending that completes a last line without `\n`: `\n` after a bare `\r`, else `eol`.
fn completion(text: &[u8], eol: &'static [u8]) -> &'static [u8] {
    if text.ends_with(b"\r") { b"\n" } else { eol }
}

/// [`edit`] on text the game reads whole (names and tokens already checked).
fn edit_visible(text: &[u8], name: &str, key: &str, value: &str) -> Vec<u8> {
    let parsed = parse(text);
    let in_section = |current: &Option<&[u8]>| *current == Some(name.as_bytes());

    // The last key line wins for the game, so that is the one to change.
    let last_key = parsed.iter().rev().find_map(|(_, kind, current)| match kind {
        Kind::Key(k, from, to) if in_section(current) && *k == key.as_bytes() => Some((*from, *to)),
        _ => None,
    });
    if let Some((from, to)) = last_key {
        let mut out = Vec::with_capacity(text.len() + value.len());
        out.extend_from_slice(&text[..from]);
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(&text[to..]);
        return out;
    }

    let new_line = format!("{key} = {value}");
    let header = parsed.iter().find_map(|(line, kind, _)| match kind {
        Kind::Header(n) if *n == name.as_bytes() => Some(*line),
        _ => None,
    });
    if let Some(line) = header {
        let eol: &[u8] = if line.end > line.start && text[line.end - 1] == b'\r' { b"\r\n" } else { b"\n" };
        let mut out = Vec::with_capacity(text.len() + new_line.len() + 4);
        if line.newline {
            out.extend_from_slice(&text[..=line.end]);
            out.extend_from_slice(new_line.as_bytes());
            out.extend_from_slice(eol);
            out.extend_from_slice(&text[line.end + 1..]);
        } else {
            out.extend_from_slice(text);
            out.extend_from_slice(completion(text, eol));
            out.extend_from_slice(new_line.as_bytes());
            out.extend_from_slice(eol);
        }
        return out;
    }

    let eol: &[u8] = match text.iter().position(|&b| b == b'\n') {
        Some(i) if i > 0 && text[i - 1] == b'\r' => b"\r\n",
        _ => b"\n",
    };
    let mut out = text.to_vec();
    if !text.is_empty() && !text.ends_with(b"\n") {
        out.extend_from_slice(completion(text, eol));
    }
    out.extend_from_slice(eol);
    out.push(b'[');
    out.extend_from_slice(name.as_bytes());
    out.push(b']');
    out.extend_from_slice(eol);
    out.extend_from_slice(new_line.as_bytes());
    out.extend_from_slice(eol);
    out
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut text: OsString = path.as_os_str().to_owned();
    text.push(suffix);
    PathBuf::from(text)
}

/// `<path>.recomp-hub-backup`.
pub fn backup_path(path: &Path) -> PathBuf {
    with_suffix(path, BACKUP_SUFFIX)
}

/// Writes `bytes` to a new file at `path` (which must not exist) and flushes it to disk.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Sets mod `name` on or off in the ini file at `path` (written as `toggle.on` / `toggle.off`).
///
/// Creates the file (and its folder, which must lie inside the mods folder: the caller confines
/// it) when missing. Writes `<path>.recomp-hub-tmp`, flushes it, renames it over `path`. Before
/// the first change ever, copies the existing file to `<path>.recomp-hub-backup` (kept if that
/// already exists; a failed backup stops the write). When the file already holds exactly the
/// requested bytes, nothing is written. Then reads the file back and parses it: success only
/// when [`section`] gives the requested state, else [`ModError::Verify`]. Returns the section as
/// read back. The caller checks that the game is not running.
pub fn write_state(path: &Path, name: &str, toggle: &IniToggle, on: bool) -> Result<SectionInfo, ModError> {
    let old = match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(ModError::IniWrite(format!("{} could not be read: {e}", path.display()))),
    };
    let value = if on { &toggle.on } else { &toggle.off };
    let new = edit(old.as_deref().unwrap_or_default(), name, &toggle.key, value)?;

    if old.as_deref() != Some(new.as_slice()) {
        let fail = |what: &str, e: std::io::Error| ModError::IniWrite(format!("{what} {}: {e}", path.display()));
        if let Some(old) = &old {
            let backup = backup_path(path);
            match std::fs::symlink_metadata(&backup) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    write_new(&backup, old).map_err(|e| fail("could not keep a backup of", e))?;
                }
                Err(e) => return Err(fail("could not check the backup of", e)),
            }
        } else if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| fail("could not create the folder of", e))?;
        }
        let tmp = with_suffix(path, TMP_SUFFIX);
        // A leftover from an interrupted write (never followed if it is a link).
        if std::fs::symlink_metadata(&tmp).is_ok_and(|m| !m.is_dir()) {
            std::fs::remove_file(&tmp).map_err(|e| fail("could not replace the temporary file of", e))?;
        }
        let written = write_new(&tmp, &new).and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(fail("could not write", e));
        }
    }

    let back = std::fs::read(path).map_err(|e| ModError::Verify(format!("{} could not be read back: {e}", path.display())))?;
    let info = section(&back, name, &toggle.key);
    if info.is_on(toggle) != on {
        return Err(ModError::Verify(format!(
            "{} still has \"{name}\" switched {}",
            path.display(),
            if on { "off" } else { "on" }
        )));
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toggle() -> IniToggle {
        IniToggle { file: "mods.ini".into(), key: "enabled".into(), on: "true".into(), off: "false".into() }
    }

    fn on(text: &[u8], name: &str) -> bool {
        section(text, name, "enabled").is_on(&toggle())
    }

    #[test]
    fn missing_file_section_or_key_is_on() {
        assert!(on(b"", "a"));
        assert!(on(b"[b]\nenabled = false\n", "a"));
        assert!(on(b"[a]\npart x|y = false\n", "a"));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(&dir.path().join("none.ini"), "a", "enabled").unwrap(), SectionInfo::default());
    }

    #[test]
    fn value_compared_ignoring_ascii_case_and_anything_else_is_off() {
        assert!(on(b"[a]\nenabled = TRUE\n", "a"));
        assert!(on(b"[a]\nenabled = True\n", "a"));
        assert!(!on(b"[a]\nenabled = false\n", "a"));
        assert!(!on(b"[a]\nenabled = yes\n", "a"));
        assert!(!on(b"[a]\nenabled = 1\n", "a"));
        assert!(!on(b"[a]\nenabled = true;\n", "a"));
    }

    #[test]
    fn trailing_cr_and_spaces_are_trimmed_but_not_tabs_or_leading_spaces() {
        assert!(!on(b"[a]\r\nenabled = false   \r\n", "a"));
        assert!(on(b"[a]  \r\nenabled = true \r \r\n", "a"));
        // A tab is part of the value for the game: "false\t" is not "true", so off.
        assert!(!on(b"[a]\nenabled = true\t\n", "a"));
        // Leading spaces: the key is "  enabled", not the managed key.
        assert!(!on(b"[a]\nenabled = false\n  enabled = true\n", "a"));
        // Header with leading space is not a section: its keys belong to [a] before it.
        assert!(!on(b"[a]\n [b]\nenabled = false\n", "a"));
    }

    #[test]
    fn crlf_file() {
        let text = b"# comment\r\n\r\n[a]\r\nenabled = false\r\npart |x = true\r\n\r\n[b]\r\nenabled = true\r\n";
        let a = section(text, "a", "enabled");
        assert_eq!(a, SectionInfo { present: true, value: Some("false".into()), other_lines: 1 });
        assert!(on(text, "b"));
    }

    #[test]
    fn comments_need_hash_or_semicolon_as_first_byte() {
        assert!(on(b"[a]\n#enabled = false\n;enabled = false\n", "a"));
        // Not a comment for the game (leading space): key " #enabled" is another key.
        let info = section(b"[a]\n #enabled = false\n", "a", "enabled");
        assert_eq!(info.value, None);
        assert_eq!(info.other_lines, 1);
        // A commented header does not start a section.
        assert!(on(b"#[a]\nenabled = false\n", "a"));
    }

    #[test]
    fn split_at_last_space_equals_space() {
        let info = section(b"[a]\nenabled = x = false\n", "a", "enabled");
        // Key is "enabled = x", value "false": not the managed key.
        assert_eq!(info.value, None);
        assert_eq!(info.other_lines, 1);
        let info = section(b"[a]\npart a = b = false\nenabled=false\nenabled =false\n", "a", "enabled");
        // Lines without " = " are not key lines at all.
        assert_eq!(info.value, None);
        assert_eq!(info.other_lines, 1);
        // "enabled = " trims to "enabled =": no " = ", so not a key line.
        assert_eq!(section(b"[a]\nenabled = \n", "a", "enabled").value, None);
    }

    #[test]
    fn later_line_and_repeated_sections_win() {
        let text = b"[a]\nenabled = false\nenabled = true\n";
        assert!(on(text, "a"));
        let text = b"[a]\nenabled = true\n[b]\nenabled = true\n[a]\nenabled = false\npart x = true\n";
        let info = section(text, "a", "enabled");
        assert_eq!(info, SectionInfo { present: true, value: Some("false".into()), other_lines: 1 });
    }

    #[test]
    fn keys_before_any_section_are_ignored() {
        assert!(on(b"enabled = false\n[a]\n", "a"));
        assert_eq!(section(b"enabled = false\n", "a", "enabled"), SectionInfo::default());
    }

    #[test]
    fn section_names_are_exact_bytes() {
        let text = "[My Mod]\nenabled = false\n[Ünïcødé 模组]\nenabled = false\n".as_bytes();
        assert!(!on(text, "My Mod"));
        assert!(on(text, "my mod"));
        assert!(on(text, "My Mod "));
        assert!(!on(text, "Ünïcødé 模组"));
        // The game's parser takes everything between the first '[' and the last ']'.
        assert!(!on(b"[[x]]\nenabled = false\n", "[x]"));
        assert!(!on(b"[]\nenabled = false\n", ""));
        // A lone "[" is not a header.
        assert!(!on(b"[a]\n[\nenabled = false\n", "a"));
    }

    #[test]
    fn bom_is_not_stripped_like_the_game() {
        // For the game the first line is "\u{feff}[a]", not a section, so its key is outside any
        // section and [a] is on.
        let text = b"\xEF\xBB\xBF[a]\nenabled = false\n[b]\nenabled = false\n";
        assert!(on(text, "a"));
        assert!(!section(text, "a", "enabled").present);
        assert!(!on(text, "b"));
        // Writing [a] appends a real section and keeps the BOM bytes.
        let out = edit(text, "a", "enabled", "false").unwrap();
        assert!(out.starts_with(b"\xEF\xBB\xBF[a]\nenabled = false\n[b]\nenabled = false\n"));
        assert!(!on(&out, "a"));
    }

    #[test]
    fn non_utf8_bytes_are_kept() {
        let text = b"; caf\xE9\n[a]\nenabled = false\npart \xFF = true\n";
        let out = edit(text, "a", "enabled", "true").unwrap();
        assert_eq!(out, b"; caf\xE9\n[a]\nenabled = true\npart \xFF = true\n");
    }

    #[test]
    fn edit_replaces_only_the_value_of_the_last_key_line() {
        let text = b"# head\r\n[a]\r\nenabled = true \r\npart |x = false\r\n[b]\r\nenabled = false\r\n[a]\r\nother = 1\r\nenabled = TRUE  \r\n";
        let out = edit(text, "a", "enabled", "false").unwrap();
        assert_eq!(
            out,
            b"# head\r\n[a]\r\nenabled = true \r\npart |x = false\r\n[b]\r\nenabled = false\r\n[a]\r\nother = 1\r\nenabled = false  \r\n"
        );
        assert!(!on(&out, "a"));
        assert!(!on(&out, "b"));
        // Key line split at the last " = ".
        let out = edit(b"[a]\nenabled = x = y\nenabled = false", "a", "enabled", "true").unwrap();
        assert_eq!(out, b"[a]\nenabled = x = y\nenabled = true");
    }

    #[test]
    fn edit_inserts_after_header_when_key_missing() {
        let out = edit(b"[a]\r\npart |x = false\r\n[b]\r\n", "a", "enabled", "false").unwrap();
        assert_eq!(out, b"[a]\r\nenabled = false\r\npart |x = false\r\n[b]\r\n");
        let out = edit(b"[b]\n[a]", "a", "enabled", "false").unwrap();
        assert_eq!(out, b"[b]\n[a]\nenabled = false\n");
        assert!(!on(&out, "a"));
    }

    #[test]
    fn edit_appends_missing_section() {
        assert_eq!(edit(b"", "a", "enabled", "true").unwrap(), b"\n[a]\nenabled = true\n");
        assert_eq!(edit(b"[b]\nenabled = false", "a", "enabled", "false").unwrap(), b"[b]\nenabled = false\n\n[a]\nenabled = false\n");
        assert_eq!(
            edit(b"[b]\r\nenabled = false\r\n", "My Mod", "enabled", "false").unwrap(),
            b"[b]\r\nenabled = false\r\n\r\n[My Mod]\r\nenabled = false\r\n"
        );
    }

    #[test]
    fn edit_refuses_bad_names_and_values() {
        for name in ["", "a]b", "a\nb", "a\rb", "a\tb"] {
            assert!(matches!(edit(b"", name, "enabled", "true"), Err(ModError::BadName { .. })), "{name:?}");
        }
        for value in ["", " true", "true ", "a=b", "a\nb", "#x"] {
            assert!(matches!(edit(b"", "a", "enabled", value), Err(ModError::IniWrite(_))), "{value:?}");
        }
        assert!(matches!(edit(b"", "a", "en abled ", "true"), Err(ModError::IniWrite(_))));
        for name in ["[x", "#x", ";x", "x ", " x", "Ünï 模组"] {
            let out = edit(b"", name, "enabled", "false").unwrap();
            assert!(!on(&out, name), "{name:?}");
        }
    }

    #[test]
    fn write_state_round_trip_with_backup_and_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mods").join("mods.ini");
        let t = toggle();

        // Missing file and folder: created, no backup (nothing to back up).
        let info = write_state(&path, "a", &t, false).unwrap();
        assert_eq!(info.value.as_deref(), Some("false"));
        assert_eq!(std::fs::read(&path).unwrap(), b"\n[a]\nenabled = false\n");
        assert!(!backup_path(&path).exists());

        // First change of an existing file keeps a backup of it.
        let original = b"# game\r\n[a]\r\nenabled = false\r\npart |x = false\r\n".to_vec();
        std::fs::write(&path, &original).unwrap();
        let info = write_state(&path, "a", &t, true).unwrap();
        assert_eq!(info, SectionInfo { present: true, value: Some("true".into()), other_lines: 1 });
        assert_eq!(std::fs::read(&path).unwrap(), b"# game\r\n[a]\r\nenabled = true\r\npart |x = false\r\n");
        assert_eq!(std::fs::read(backup_path(&path)).unwrap(), original);

        // Later changes never overwrite the backup.
        write_state(&path, "b", &t, false).unwrap();
        assert_eq!(std::fs::read(backup_path(&path)).unwrap(), original);
        assert!(!on(&std::fs::read(&path).unwrap(), "b"));
        assert!(!with_suffix(&path, TMP_SUFFIX).exists());

        // Turning on writes the on value (sections are never deleted).
        write_state(&path, "b", &t, true).unwrap();
        let text = std::fs::read(&path).unwrap();
        assert_eq!(section(&text, "b", "enabled").value.as_deref(), Some("true"));

        // Same state again: no change.
        let before = std::fs::read(&path).unwrap();
        write_state(&path, "b", &t, true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn write_state_replaces_a_leftover_tmp_and_refuses_bad_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mods.ini");
        std::fs::write(with_suffix(&path, TMP_SUFFIX), b"half written").unwrap();
        write_state(&path, "a", &toggle(), false).unwrap();
        assert!(!with_suffix(&path, TMP_SUFFIX).exists());
        assert!(matches!(write_state(&path, "a]", &toggle(), false), Err(ModError::BadName { .. })));
    }

    #[test]
    fn write_state_verifies_what_the_game_would_read() {
        // A BOM file whose first line is "[a]": the game never sees that section, and writing
        // must give a state the game reads, which it does by appending a real [a].
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mods.ini");
        std::fs::write(&path, b"\xEF\xBB\xBF[a]\nenabled = true\n").unwrap();
        let info = write_state(&path, "a", &toggle(), false).unwrap();
        assert_eq!(info.value.as_deref(), Some("false"));
        assert!(!on(&std::fs::read(&path).unwrap(), "a"));
    }

    #[test]
    fn a_file_ending_in_a_bare_cr_gets_no_doubled_cr() {
        // The last line ends in "\r" without "\n": completing it must give "\r\n", not "\r\r\n".
        let out = edit(b"[b]\r\n[a]\r", "a", "enabled", "false").unwrap();
        assert_eq!(out, b"[b]\r\n[a]\r\nenabled = false\r\n");
        let out = edit(b"[b]\r\nenabled = false\r", "a", "enabled", "false").unwrap();
        assert_eq!(out, b"[b]\r\nenabled = false\r\n\r\n[a]\r\nenabled = false\r\n");
        let out = edit(b"[b]\nenabled = false\r", "a", "enabled", "false").unwrap();
        assert_eq!(out, b"[b]\nenabled = false\r\n\n[a]\nenabled = false\n");
        assert!(!on(&out, "a") && !on(&out, "b"));
    }

    #[test]
    fn ctrl_z_ends_the_text_when_the_game_reads_in_text_mode() {
        // A C runtime on Windows reading a text-mode stream stops at the first Ctrl+Z byte, so
        // nothing after it exists for the game.
        let text = b"[a]\nenabled = true\n\x1a[a]\nenabled = false\n[b]\nenabled = false\n";
        assert!(section_in(text, "a", "enabled", true).is_on(&toggle()));
        assert!(!section_in(text, "b", "enabled", true).present);
        assert!(!section_in(text, "a", "enabled", false).is_on(&toggle()));
        assert!(!section_in(text, "b", "enabled", false).is_on(&toggle()));

        // Writing changes the value the game sees, before the Ctrl+Z; the rest is kept.
        let out = edit_in(text, "a", "enabled", "false", true).unwrap();
        assert_eq!(out, b"[a]\nenabled = false\n\x1a[a]\nenabled = false\n[b]\nenabled = false\n");
        // A section that exists only after it is added before it.
        let out = edit_in(text, "b", "enabled", "false", true).unwrap();
        assert_eq!(out, b"[a]\nenabled = true\n\n[b]\nenabled = false\n\x1a[a]\nenabled = false\n[b]\nenabled = false\n");
        assert!(!section_in(&out, "b", "enabled", true).is_on(&toggle()));
        let out = edit_in(b"[a]\nx = 1\x1a", "a", "enabled", "false", true).unwrap();
        assert_eq!(out, b"[a]\nenabled = false\nx = 1\x1a");
        let out = edit_in(b"[b]\nx = 1\x1a", "a", "enabled", "false", true).unwrap();
        assert_eq!(out, b"[b]\nx = 1\n\n[a]\nenabled = false\n\x1a");

        // The public functions use the rule of the platform they run on.
        let platform = section(text, "b", "enabled").is_on(&toggle());
        assert_eq!(platform, cfg!(windows));
    }

    #[test]
    fn write_state_checks_what_the_game_sees_before_a_ctrl_z() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mods.ini");
        std::fs::write(&path, b"[x]\nenabled = true\n\x1a\n[a]\nenabled = true\n").unwrap();
        write_state(&path, "a", &toggle(), false).unwrap();
        let back = std::fs::read(&path).unwrap();
        assert!(!on(&back, "a"));
        if cfg!(windows) {
            // The game there never sees the old [a] after the Ctrl+Z: a new one goes before it,
            // and the bytes after it are kept.
            assert!(!section_in(&back, "a", "enabled", true).is_on(&toggle()));
            assert!(back.ends_with(b"\x1a\n[a]\nenabled = true\n"), "{}", String::from_utf8_lossy(&back));
        }
    }

    #[test]
    fn unreadable_path_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        // A folder where the file should be.
        assert!(read(dir.path(), "a", "enabled").is_err());
        assert!(matches!(write_state(dir.path(), "a", &toggle(), false), Err(ModError::IniWrite(_))));
    }
}
