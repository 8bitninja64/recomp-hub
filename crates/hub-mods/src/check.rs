//! Checks a mod the player wants to add, before anything is copied (design rule 4). A source is
//! untrusted data; it is read, never modified, never extracted.
//!
//! - zip: opens as a zip; no entry encrypted; at most [`Limits::max_entries`] entries; total
//!   uncompressed size at most [`Limits::max_total`]; every entry name passes
//!   `hub_update::archive::check_name` (and has no control characters); no entry is a link (unix
//!   mode `S_IFLNK`); no entry has an [`EXECUTABLE_EXTENSIONS`] extension. The game's own limits
//!   (no ZIP64, stored/deflate only) are returned as warnings, not refusals.
//! - folder: walked without following links; regular files and folders only (a link anywhere is
//!   a refusal); same count/size limits and depth [`Limits::max_depth`]; every relative path
//!   passes `check_name`; any file with an [`EXECUTABLE_EXTENSIONS`] extension or whose first
//!   bytes are `MZ`, `\x7fELF` or `#!` (a script) is refused, for every kind.
//! - file: the extension is one of the kind's `extensions` (ignoring ASCII case), it is a
//!   regular file (not a link), not executable by the same content test.
//! - the mod name (from the source's file name) passes [`check_mod_name`] and
//!   [`crate::ini::check_section_name`] for `toggle = "ini"` kinds.
//! - the source does not lie inside the kind's folder, the mods folder or Recomp Hub's store
//!   (as written, or as resolved through links, junctions, letter case and short names), and
//!   none of those lies inside the source; its name is not a `skip` name of the kind.

use crate::{Kind, ModError, Source};
use hub_manifest::{EntryKind, Toggle};
use sha2::{Digest, Sha256};
use std::fs::Metadata;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub const MAX_ENTRIES: u64 = 100_000;
pub const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const MAX_DEPTH: u32 = 32;
/// Longest accepted mod name, in bytes (rule 7).
pub const MAX_NAME_BYTES: usize = 200;

/// Extensions of programs and scripts: never installed as (part of) a mod. Lower case, with dot.
/// The same list the manifest refuses in a kind's `extensions`.
pub const EXECUTABLE_EXTENSIONS: &[&str] = hub_manifest::MOD_REFUSED_EXTENSIONS;

/// Count and size limits for walking a folder or reading a zip's directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Files plus folders (zip: entries).
    pub max_entries: u64,
    /// Total bytes of files (zip: uncompressed sizes from the central directory).
    pub max_total: u64,
    /// Folder nesting below the mod's root.
    pub max_depth: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { max_entries: MAX_ENTRIES, max_total: MAX_TOTAL_BYTES, max_depth: MAX_DEPTH }
    }
}

/// A source that passed every check.
#[derive(Debug, Clone)]
pub struct Checked {
    pub source: Source,
    /// The mod name the game will see (see [`Source`]).
    pub name: String,
    /// Regular files (zip: file entries).
    pub files: u64,
    /// Bytes on disk of the source as it will be copied (zip: the zip file's size; folder: sum
    /// of file sizes; file: its size). Used for the free-space check and the copy check.
    pub size: u64,
    /// SHA-256 of the zip file (compared after copying); `None` for folders and files.
    pub sha256: Option<[u8; 32]>,
    /// Things the game may not accept (shown, not refused).
    pub warnings: Vec<String>,
}

fn bad_name(name: &str, reason: &str) -> ModError {
    ModError::BadName { name: name.to_string(), reason: reason.to_string() }
}

/// Rule 7 names: passes `hub_update::archive::check_name` as a single component (no `/`), not
/// `.` or `..`, not starting with `.` (hidden names are never mods), at most
/// [`MAX_NAME_BYTES`] bytes, no trailing dot or space, no control characters.
/// [`ModError::BadName`] otherwise.
pub fn check_mod_name(name: &str) -> Result<(), ModError> {
    if name.is_empty() {
        return Err(bad_name(name, "it is empty"));
    }
    if name == "." || name == ".." {
        return Err(bad_name(name, "it is reserved for folders"));
    }
    if name.starts_with('.') {
        return Err(bad_name(name, "names starting with a dot are hidden and never mods"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(bad_name(name, &format!("it is longer than {MAX_NAME_BYTES} bytes")));
    }
    if name.contains('/') || name.contains('\\') {
        return Err(bad_name(name, "it contains a folder separator"));
    }
    if name.chars().any(char::is_control) {
        return Err(bad_name(name, "it contains control characters"));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(bad_name(name, "it ends with a dot or a space"));
    }
    if is_store_name(name) {
        return Err(bad_name(name, "Recomp Hub uses that name for its own records"));
    }
    match hub_update::archive::check_name(name) {
        Ok(Some(n)) if n == name => Ok(()),
        Ok(_) => Err(bad_name(name, "it is not a plain file name")),
        Err(_) => Err(bad_name(name, "Windows cannot use it as a file name (reserved or unsafe)")),
    }
}

/// `removed.json` (and its temporary names): it sits next to a removed mod in its store entry,
/// so a mod of that name could not be stored there.
fn is_store_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower == crate::store::REMOVED_JSON || lower.starts_with(&format!("{}.", crate::store::REMOVED_JSON))
}

/// Checks the on-disk file name of a mod that is already there (in the kind's folder, the
/// disabled store or the removed store) before Recomp Hub moves it:
/// - a name Recomp Hub uses for its own records ([`is_store_name`]) cannot be stored;
/// - on Windows, a name ending in a dot or a space (made by another system or a tool using
///   `\\?\` paths) is opened by Windows as a different name (`Foo.` as `Foo`), so moving it
///   would move another mod. Such names are left where they are.
///
/// Other names are accepted as they are: the game may use names [`check_mod_name`] would not
/// accept for a new mod.
pub(crate) fn check_existing_name(file_name: &str) -> Result<(), ModError> {
    if is_store_name(file_name) {
        return Err(bad_name(file_name, "Recomp Hub uses that name for its own records; rename it first"));
    }
    if let Some(reason) = windows_name_problem(file_name) {
        return Err(bad_name(file_name, &format!("{reason}; rename it first")));
    }
    Ok(())
}

/// On Windows, a name ending in a dot or a space (made by another system or a tool using `\\?\`
/// paths) is opened as a different name (`Foo.` as `Foo`): the reason, else `None`. Always
/// `None` on other systems, where such names are ordinary.
pub(crate) fn windows_name_problem(file_name: &str) -> Option<&'static str> {
    (cfg!(windows) && ends_in_dot_or_space(file_name))
        .then_some("it ends with a dot or a space, so Windows would open another entry in its place")
}

fn ends_in_dot_or_space(name: &str) -> bool {
    name.ends_with('.') || name.ends_with(' ')
}

/// A relative path inside a mod (zip entry or folder content): `check_name` plus no control
/// characters. Returns the normalised name, `None` for the root itself.
fn check_entry_path(name: &str) -> Result<Option<String>, ModError> {
    if name.chars().any(char::is_control) {
        return Err(ModError::Refused(format!("The mod contains a file name with control characters: {:?}.", name)));
    }
    hub_update::archive::check_name(name).map_err(|e| ModError::Refused(e.to_string().replace("The package", "The mod")))
}

/// Whether a file name has one of [`EXECUTABLE_EXTENSIONS`] (ignoring ASCII case).
pub fn is_executable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    EXECUTABLE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

/// Whether the file starts with `MZ` (Windows program), `\x7fELF` (Linux program) or `#!` (a
/// script any unix system runs when its executable bit is set). Reads at most 4 bytes.
pub fn looks_executable(path: &Path) -> std::io::Result<bool> {
    let mut head = [0u8; 4];
    let mut file = std::fs::File::open(path)?;
    let mut got = 0;
    while got < head.len() {
        let n = file.read(&mut head[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    let head = &head[..got];
    Ok(head.starts_with(b"MZ") || head.starts_with(b"\x7fELF") || head.starts_with(b"#!"))
}

/// A symlink, or (Windows) any reparse point such as a junction: never followed.
pub(crate) fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn ext_matches(file_name: &str, ext: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.len() > ext.len() && lower.ends_with(&ext.to_ascii_lowercase())
}

fn accepts(kind: &Kind, entry: EntryKind) -> bool {
    kind.def.entries.contains(&entry)
}

fn accepted_text(kind: &Kind) -> String {
    let mut parts = Vec::new();
    if accepts(kind, EntryKind::Folder) {
        parts.push("folders".to_string());
    }
    if accepts(kind, EntryKind::Zip) {
        parts.push(".zip files".to_string());
    }
    if accepts(kind, EntryKind::File) && !kind.def.extensions.is_empty() {
        parts.push(format!("{} files", kind.def.extensions.join(" / ")));
    }
    match parts.len() {
        0 => "nothing".to_string(),
        1 => parts.remove(0),
        _ => {
            let last = parts.pop().unwrap_or_default();
            format!("{} and {last}", parts.join(", "))
        }
    }
}

/// What `path` would be as a mod of `kind` (by its type on disk without following links, and
/// its name/extension), and the mod name. [`ModError::Refused`] with the reason when the kind
/// does not accept it (e.g. "File mods takes folders and .zip files, not this .rar file.").
pub fn classify(kind: &Kind, path: &Path) -> Result<(Source, String), ModError> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| ModError::Refused(format!("Cannot read {}: {e}", path.display())))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| ModError::Refused(format!("{} has no file name.", path.display())))?
        .to_str()
        .ok_or_else(|| ModError::Refused(format!("The name of {} is not valid Unicode.", path.display())))?
        .to_string();
    let takes = accepted_text(kind);
    let label = &kind.def.label;
    if is_link(&meta) {
        return Err(ModError::Refused(format!("\"{file_name}\" is a link; links are never followed or installed.")));
    }
    if meta.is_dir() {
        if accepts(kind, EntryKind::Folder) {
            return Ok((Source::Folder, file_name));
        }
        return Err(ModError::Refused(format!("{label} takes {takes}, not folders.")));
    }
    if !meta.is_file() {
        return Err(ModError::Refused(format!("\"{file_name}\" is not a regular file or folder.")));
    }
    if ext_matches(&file_name, ".zip") && accepts(kind, EntryKind::Zip) {
        let name = file_name[..file_name.len() - 4].to_string();
        return Ok((Source::Zip, name));
    }
    if accepts(kind, EntryKind::File) && kind.def.extensions.iter().any(|ext| ext_matches(&file_name, ext)) {
        return Ok((Source::File, file_name));
    }
    let what = match file_name.rfind('.') {
        Some(i) if i > 0 => format!("this {} file", file_name[i..].to_ascii_lowercase()),
        _ => "this file".to_string(),
    };
    Err(ModError::Refused(format!("{label} takes {takes}, not {what}.")))
}

/// What a strict walk found.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Walked {
    pub files: u64,
    pub size: u64,
    pub folders: u64,
}

/// Walks a folder without following links: a link, a special file, a name that is not UTF-8,
/// or a limit reached is an error. `visit(relative path, path, metadata)` sees every entry
/// below the root (not the root itself). The root must be a real folder.
pub(crate) fn walk_strict(
    root: &Path,
    limits: Limits,
    cancel: &AtomicBool,
    visit: &mut dyn FnMut(&str, &Path, &Metadata) -> Result<(), ModError>,
) -> Result<Walked, ModError> {
    let meta = std::fs::symlink_metadata(root)?;
    if is_link(&meta) || !meta.is_dir() {
        return Err(ModError::Refused(format!("{} is not a plain folder.", root.display())));
    }
    let mut out = Walked::default();
    let mut entries: u64 = 0;
    // (folder, its relative path, its depth below the root)
    let mut stack: Vec<(std::path::PathBuf, String, u32)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = stack.pop() {
        // Checked again when entered: a folder replaced by a link since it was seen is refused,
        // not followed.
        if depth > 0 {
            let meta = std::fs::symlink_metadata(&dir)?;
            if is_link(&meta) || !meta.is_dir() {
                return Err(ModError::Refused(format!("The mod changed while it was read ({rel} is no longer a plain folder).")));
            }
        }
        let mut children: Vec<std::fs::DirEntry> = std::fs::read_dir(&dir)?.collect::<Result<_, _>>()?;
        children.sort_by_key(|e| e.file_name());
        for child in children {
            if cancel.load(Ordering::Relaxed) {
                return Err(ModError::Cancelled);
            }
            let path = child.path();
            let name = child.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| ModError::Refused(format!("The mod contains a name that is not valid Unicode: {}.", path.display())))?;
            let child_rel = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
            let meta = std::fs::symlink_metadata(&path)?;
            if is_link(&meta) {
                return Err(ModError::Refused(format!(
                    "The mod contains a link ({child_rel}); links are never followed or installed."
                )));
            }
            entries += 1;
            if entries > limits.max_entries {
                return Err(ModError::Refused(format!("The mod has more than {} files and folders.", limits.max_entries)));
            }
            if meta.is_dir() {
                if depth + 1 > limits.max_depth {
                    return Err(ModError::Refused(format!("The mod's folders are nested deeper than {} levels.", limits.max_depth)));
                }
                visit(&child_rel, &path, &meta)?;
                out.folders += 1;
                stack.push((path, child_rel, depth + 1));
            } else if meta.is_file() {
                visit(&child_rel, &path, &meta)?;
                out.files += 1;
                out.size = out.size.saturating_add(meta.len());
                if out.size > limits.max_total {
                    return Err(ModError::Refused(format!(
                        "The mod is larger than {} MB.",
                        limits.max_total / (1024 * 1024)
                    )));
                }
            } else {
                return Err(ModError::Refused(format!("The mod contains {child_rel}, which is not a regular file or folder.")));
            }
        }
    }
    Ok(out)
}

/// SHA-256 of a file, checking `cancel` between blocks.
pub(crate) fn sha256_file(path: &Path, cancel: &AtomicBool) -> Result<[u8; 32], ModError> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ModError::Cancelled);
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    Ok(out)
}

/// Whether a game that reads only the classic zip records (as some games' readers do:
/// end of central directory, then 32-bit sizes and offsets in each central directory entry)
/// would meet a ZIP64 marker (`0xFFFF` / `0xFFFFFFFF`). Unreadable structure counts as ZIP64
/// only when a marker is seen; the zip crate already accepted the file.
fn needs_zip64(file: &mut std::fs::File) -> std::io::Result<bool> {
    let le16 = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let le32 = |b: &[u8], at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    let len = file.metadata()?.len();
    let tail = len.min(0xFFFF + 22);
    if tail < 22 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(len - tail))?;
    let mut buf = vec![0u8; tail as usize];
    file.read_exact(&mut buf)?;
    let Some(eocd) = (0..=buf.len() - 22).rev().find(|&i| buf[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]) else {
        return Ok(false);
    };
    let count = le16(&buf, eocd + 10);
    let dir_size = le32(&buf, eocd + 12);
    let dir_offset = le32(&buf, eocd + 16);
    if count == 0xFFFF || dir_size == 0xFFFF_FFFF || dir_offset == 0xFFFF_FFFF {
        return Ok(true);
    }
    if u64::from(dir_offset) + u64::from(dir_size) > len {
        return Ok(false);
    }
    let mut dir = vec![0u8; dir_size as usize];
    file.seek(SeekFrom::Start(u64::from(dir_offset)))?;
    file.read_exact(&mut dir)?;
    let mut at = 0usize;
    for _ in 0..count {
        if at + 46 > dir.len() || dir[at..at + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        if le32(&dir, at + 20) == 0xFFFF_FFFF || le32(&dir, at + 24) == 0xFFFF_FFFF || le32(&dir, at + 42) == 0xFFFF_FFFF {
            return Ok(true);
        }
        at += 46 + le16(&dir, at + 28) as usize + le16(&dir, at + 30) as usize + le16(&dir, at + 32) as usize;
    }
    Ok(false)
}

/// The mod name of a zip path: its file name without `.zip`.
fn zip_mod_name(path: &Path) -> Result<String, ModError> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ModError::Refused(format!("The name of {} is not valid Unicode.", path.display())))?;
    if !ext_matches(file_name, ".zip") {
        return Err(ModError::Refused(format!("\"{file_name}\" is not a .zip file.")));
    }
    Ok(file_name[..file_name.len() - 4].to_string())
}

/// Checks a zip without extracting it (rules above). `game_limit_warnings`: add warnings for
/// ZIP64 and compression other than stored/deflate.
pub fn check_zip(path: &Path, limits: Limits, game_limit_warnings: bool, cancel: &AtomicBool) -> Result<Checked, ModError> {
    let name = zip_mod_name(path)?;
    let meta = std::fs::symlink_metadata(path)?;
    if is_link(&meta) || !meta.is_file() {
        return Err(ModError::Refused(format!("\"{name}.zip\" is not a regular file.")));
    }
    let not_zip = |e: zip::result::ZipError| ModError::Refused(format!("\"{name}.zip\" cannot be read as a zip file: {e}."));
    let file = std::fs::File::open(path)?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(not_zip)?;
    let count = archive.len() as u64;
    if count > limits.max_entries {
        return Err(ModError::Refused(format!("\"{name}.zip\" has more than {} entries.", limits.max_entries)));
    }
    let mut total: u64 = 0;
    let mut files: u64 = 0;
    let mut zip64 = count >= 0xFFFF;
    let mut methods: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ModError::Cancelled);
        }
        let entry = archive.by_index_raw(i).map_err(not_zip)?;
        let entry_name = entry.name().map_err(not_zip)?.to_string();
        if entry.encrypted() {
            return Err(ModError::Refused(format!("\"{name}.zip\" is encrypted ({entry_name}); encrypted zips are refused.")));
        }
        check_entry_path(&entry_name)?;
        let mode = entry.unix_mode().unwrap_or(0);
        if entry.is_symlink() || mode & 0o170000 == 0o120000 {
            return Err(ModError::Refused(format!("\"{name}.zip\" contains a link ({entry_name}); links are refused.")));
        }
        if !entry.is_dir() {
            files += 1;
            if is_executable_name(&entry_name) {
                return Err(ModError::Refused(format!(
                    "\"{name}.zip\" contains a program or script ({entry_name}); Recomp Hub never installs programs as mods."
                )));
            }
        }
        total = total.saturating_add(entry.size());
        if total > limits.max_total {
            return Err(ModError::Refused(format!(
                "\"{name}.zip\" unpacks to more than {} MB.",
                limits.max_total / (1024 * 1024)
            )));
        }
        if entry.size() >= 0xFFFF_FFFF || entry.compressed_size() >= 0xFFFF_FFFF || entry.header_start() >= 0xFFFF_FFFF {
            zip64 = true;
        }
        let method = entry.compression();
        if method != zip::CompressionMethod::Stored && method != zip::CompressionMethod::Deflated {
            let text = method.to_string();
            if !methods.contains(&text) {
                methods.push(text);
            }
        }
    }
    drop(archive);
    let mut warnings = Vec::new();
    if game_limit_warnings {
        let mut file = std::fs::File::open(path)?;
        if zip64 || needs_zip64(&mut file)? {
            warnings.push(format!(
                "\"{name}.zip\" is a ZIP64 archive; the game may not install it (repack it as a normal zip)."
            ));
        }
        if !methods.is_empty() {
            warnings.push(format!(
                "\"{name}.zip\" uses compression the game may not read ({}); stored and deflate always work.",
                methods.join(", ")
            ));
        }
    }
    let sha256 = sha256_file(path, cancel)?;
    Ok(Checked { source: Source::Zip, name, files, size: meta.len(), sha256: Some(sha256), warnings })
}

/// Checks a folder (rules above); the mod name is the folder's own name.
pub fn check_folder(path: &Path, limits: Limits, cancel: &AtomicBool) -> Result<Checked, ModError> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ModError::Refused(format!("The name of {} is not valid Unicode.", path.display())))?
        .to_string();
    let walked = walk_strict(path, limits, cancel, &mut |rel, child, meta| {
        check_entry_path(rel)?;
        if meta.is_file() {
            let file_name = rel.rsplit('/').next().unwrap_or(rel);
            if is_executable_name(file_name) || looks_executable(child)? {
                return Err(ModError::Refused(format!(
                    "The folder contains a program or script ({rel}); Recomp Hub never installs programs as mods."
                )));
            }
        }
        Ok(())
    })?;
    Ok(Checked { source: Source::Folder, name, files: walked.files, size: walked.size, sha256: None, warnings: Vec::new() })
}

/// Checks a single file against the kind's `extensions` and the executable test.
pub fn check_file(kind: &Kind, path: &Path) -> Result<Checked, ModError> {
    let meta = std::fs::symlink_metadata(path)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ModError::Refused(format!("The name of {} is not valid Unicode.", path.display())))?
        .to_string();
    if is_link(&meta) || !meta.is_file() {
        return Err(ModError::Refused(format!("\"{name}\" is not a regular file.")));
    }
    if !kind.def.extensions.iter().any(|ext| ext_matches(&name, ext)) {
        return Err(ModError::Refused(format!("{} takes {}, not \"{name}\".", kind.def.label, accepted_text(kind))));
    }
    if is_executable_name(&name) || looks_executable(path)? {
        return Err(ModError::Refused(format!(
            "\"{name}\" is a program or script; Recomp Hub never installs programs as mods."
        )));
    }
    Ok(Checked { source: Source::File, name, files: 1, size: meta.len(), sha256: None, warnings: Vec::new() })
}

/// Everything rule 4 checks before a copy: [`classify`], source not inside the kind's folder or
/// the mods folder (and neither inside the source), then the zip/folder/file check, the mod name
/// and (for ini kinds) the section name. Zip game-limit warnings are on when the kind's
/// `entries` has `"zip"`.
pub fn check_source(kind: &Kind, path: &Path, limits: Limits, cancel: &AtomicBool) -> Result<Checked, ModError> {
    let (source, name) = classify(kind, path)?;
    for root in [&kind.folder, &kind.mods_dir, &kind.store_dir] {
        if crate::lies_inside(path, root) {
            return Err(ModError::Refused(format!(
                "\"{name}\" is already inside the game's mod folders or Recomp Hub's mod store; add mods from somewhere else."
            )));
        }
        if source == Source::Folder && crate::lies_inside(root, path) {
            return Err(ModError::Refused(format!("\"{name}\" contains the game's mod folders; choose the mod's own folder.")));
        }
    }
    check_mod_name(&name)?;
    if kind.def.toggle == Toggle::Ini {
        crate::ini::check_section_name(&name)?;
    }
    // The name the copy will have must be listed as a mod of this kind (not a `skip` entry),
    // or the copy would sit in the game's folder without being shown.
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if crate::scan::entry_source(&kind.def, file_name, source == Source::Folder).is_none() {
        return Err(ModError::Refused(format!(
            "\"{name}\" is a name the game's mod folder reserves for something else; rename it first."
        )));
    }
    let checked = match source {
        Source::Zip => check_zip(path, limits, accepts(kind, EntryKind::Zip), cancel)?,
        Source::Folder => check_folder(path, limits, cancel)?,
        Source::File => check_file(kind, path)?,
    };
    debug_assert_eq!(checked.name, name);
    Ok(checked)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hub_manifest::{IniToggle, ModKind, ModOrder};
    use std::io::Write;
    use std::path::PathBuf;

    /// A kind over `<root>/mods/<folder>` with the hub store at `<root>/hub/mods`.
    pub(crate) fn kind(root: &Path, id: &str, folder: &str, entries: Vec<EntryKind>, extensions: &[&str], toggle: Toggle) -> Kind {
        let ini = (toggle == Toggle::Ini).then(|| IniToggle {
            file: "mods.ini".to_string(),
            key: "enabled".to_string(),
            on: "true".to_string(),
            off: "false".to_string(),
        });
        let def = ModKind {
            id: id.to_string(),
            label: format!("{id} mods"),
            description: String::new(),
            folder: folder.to_string(),
            entries,
            extensions: extensions.iter().map(|s| s.to_string()).collect(),
            order: ModOrder::Alphabetical,
            conflicts: false,
            switch: None,
            toggle,
            ini,
            skip: Vec::new(),
        };
        let mods_dir = root.join("mods");
        let hub = root.join("hub");
        Kind {
            folder: mods_dir.join(folder),
            ini_file: def.ini.as_ref().map(|i| mods_dir.join(&i.file)),
            mods_dir,
            store_dir: crate::store::root(&hub),
            disabled_dir: crate::store::disabled_dir(&hub, id),
            def,
        }
    }

    pub(crate) fn files_kind(root: &Path) -> Kind {
        kind(root, "files", "files", vec![EntryKind::Folder, EntryKind::Zip], &[], Toggle::Ini)
    }

    pub(crate) fn textures_kind(root: &Path) -> Kind {
        kind(root, "textures", "textures", vec![EntryKind::Folder, EntryKind::File], &[".dds"], Toggle::Move)
    }

    pub(crate) fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            if name.ends_with('/') {
                zip.add_directory(name.trim_end_matches('/'), options).unwrap();
            } else {
                zip.start_file(*name, options).unwrap();
                zip.write_all(data).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    pub(crate) fn write_folder(root: &Path, files: &[(&str, &[u8])]) {
        std::fs::create_dir_all(root).unwrap();
        for (rel, data) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
    }

    fn no() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn refused(r: Result<Checked, ModError>) -> String {
        match r {
            Err(ModError::Refused(t)) => t,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn mod_names() {
        for good in ["Better Ninja", "hd_textures-2", "x.dds", "Ünïcode"] {
            check_mod_name(good).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        let long = "x".repeat(MAX_NAME_BYTES + 1);
        for bad in ["", ".", "..", ".hidden", "a/b", "a\\b", "con", "CON.dds", "nul", "trail.", "trail ", "a\u{7}b", "c:x", "RECOMP~1", long.as_str()] {
            assert!(matches!(check_mod_name(bad), Err(ModError::BadName { .. })), "accepted {bad:?}");
        }
        check_mod_name(&"x".repeat(MAX_NAME_BYTES)).unwrap();
    }

    #[test]
    fn executable_detection() {
        assert!(is_executable_name("Setup.EXE"));
        assert!(is_executable_name("run.sh"));
        assert!(is_executable_name("x.AppImage"));
        assert!(!is_executable_name("texture.dds"));
        assert!(!is_executable_name("exe"));
        let dir = tempfile::tempdir().unwrap();
        let mz = dir.path().join("data.bin");
        std::fs::write(&mz, b"MZ\x90\x00rest").unwrap();
        assert!(looks_executable(&mz).unwrap());
        let elf = dir.path().join("lib.dat");
        std::fs::write(&elf, b"\x7fELF\x02").unwrap();
        assert!(looks_executable(&elf).unwrap());
        let short = dir.path().join("m");
        std::fs::write(&short, b"M").unwrap();
        assert!(!looks_executable(&short).unwrap());
        let plain = dir.path().join("p.dds");
        std::fs::write(&plain, b"DDS ").unwrap();
        assert!(!looks_executable(&plain).unwrap());
    }

    #[test]
    fn scripts_starting_with_a_shebang_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("run");
        std::fs::write(&script, b"#!/bin/sh\necho hi\n").unwrap();
        assert!(looks_executable(&script).unwrap());
        let hash = dir.path().join("h");
        std::fs::write(&hash, b"#").unwrap();
        assert!(!looks_executable(&hash).unwrap());
        let m = dir.path().join("Scripted");
        write_folder(&m, &[("data/a.bin", b"x"), ("data/setup", b"#!/usr/bin/env python3\n")]);
        assert!(refused(check_folder(&m, Limits::default(), &no())).contains("setup"));
        let textures = textures_kind(dir.path());
        let fake = dir.path().join("fake.dds");
        std::fs::write(&fake, b"#!/bin/sh\n").unwrap();
        refused(check_file(&textures, &fake));
    }

    #[test]
    fn classify_by_kind() {
        let dir = tempfile::tempdir().unwrap();
        let files = files_kind(dir.path());
        let textures = textures_kind(dir.path());
        let src = dir.path().join("src");
        write_folder(&src.join("Folder Mod"), &[("a.bin", b"a")]);
        write_zip(&src.join("Zipped.ZIP"), &[("a.bin", b"a")]);
        std::fs::write(src.join("tex.DDS"), b"DDS ").unwrap();
        std::fs::write(src.join("other.rar"), b"x").unwrap();

        assert_eq!(classify(&files, &src.join("Folder Mod")).unwrap(), (Source::Folder, "Folder Mod".into()));
        assert_eq!(classify(&files, &src.join("Zipped.ZIP")).unwrap(), (Source::Zip, "Zipped".into()));
        let t = match classify(&files, &src.join("tex.DDS")) {
            Err(ModError::Refused(t)) => t,
            other => panic!("{other:?}"),
        };
        assert!(t.contains("folders and .zip files") && t.contains(".dds file"), "{t}");
        assert_eq!(classify(&textures, &src.join("tex.DDS")).unwrap(), (Source::File, "tex.DDS".into()));
        assert!(matches!(classify(&textures, &src.join("Zipped.ZIP")), Err(ModError::Refused(_))));
        assert!(matches!(classify(&textures, &src.join("other.rar")), Err(ModError::Refused(_))));
        assert!(matches!(classify(&textures, &src.join("missing")), Err(ModError::Refused(_))));
    }

    #[test]
    fn good_zip_passes_with_hash() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("Mod.zip");
        write_zip(&zip_path, &[("data/", b""), ("data/a.bin", b"hello"), ("b.txt", b"world!")]);
        let c = check_zip(&zip_path, Limits::default(), true, &no()).unwrap();
        assert_eq!(c.source, Source::Zip);
        assert_eq!(c.name, "Mod");
        assert_eq!(c.files, 2);
        assert_eq!(c.size, std::fs::metadata(&zip_path).unwrap().len());
        let expected: [u8; 32] = Sha256::digest(std::fs::read(&zip_path).unwrap()).into();
        assert_eq!(c.sha256, Some(expected));
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    }

    #[test]
    fn hostile_zips_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        type Entries<'a> = &'a [(&'a str, &'a [u8])];
        let cases: &[(&str, Entries)] = &[
            ("dotdot.zip", &[("../evil.bin", b"x")]),
            ("abs.zip", &[("/etc/evil", b"x")]),
            ("backslash.zip", &[("a\\b.bin", b"x")]),
            ("drive.zip", &[("C:/x.bin", b"x")]),
            ("device.zip", &[("data/con.txt", b"x")]),
            ("exe.zip", &[("tool/setup.exe", b"MZ")]),
            ("control.zip", &[("a\u{1}b", b"x")]),
        ];
        for (file, entries) in cases {
            let path = dir.path().join(file);
            write_zip(&path, entries);
            let t = refused(check_zip(&path, Limits::default(), true, &no()));
            assert!(!t.is_empty(), "{file}");
        }
        // Not a zip at all.
        let junk = dir.path().join("junk.zip");
        std::fs::write(&junk, b"this is not a zip").unwrap();
        refused(check_zip(&junk, Limits::default(), true, &no()));
    }

    #[test]
    fn zip_symlink_entry_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("link.zip");
        let file = std::fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.add_symlink("evil", "/etc/passwd", zip::write::SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
        let t = refused(check_zip(&path, Limits::default(), true, &no()));
        assert!(t.contains("link"), "{t}");
    }

    #[test]
    fn encrypted_zip_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("enc.zip");
        write_zip(&path, &[("a.bin", b"secret")]);
        // Set the "encrypted" flag (bit 0) in the local and central headers.
        let mut bytes = std::fs::read(&path).unwrap();
        for sig in [[0x50u8, 0x4b, 0x03, 0x04], [0x50, 0x4b, 0x01, 0x02]] {
            let at = bytes.windows(4).position(|w| w == sig).unwrap();
            let flag_at = if sig[2] == 0x03 { at + 6 } else { at + 8 };
            bytes[flag_at] |= 1;
        }
        std::fs::write(&path, bytes).unwrap();
        match check_zip(&path, Limits::default(), true, &no()) {
            Err(ModError::Refused(t)) => assert!(t.contains("encrypt") || t.contains("cannot be read"), "{t}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn zip_limits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.zip");
        write_zip(&path, &[("a.bin", &[0u8; 1000]), ("b.bin", &[0u8; 1000]), ("c.bin", b"c")]);
        let t = refused(check_zip(&path, Limits { max_entries: 2, ..Limits::default() }, true, &no()));
        assert!(t.contains("more than 2 entries"), "{t}");
        let t = refused(check_zip(&path, Limits { max_total: 1500, ..Limits::default() }, true, &no()));
        assert!(t.contains("unpacks to more than"), "{t}");
        assert!(matches!(check_zip(&path, Limits::default(), true, &AtomicBool::new(true)), Err(ModError::Cancelled)));
    }

    #[test]
    fn zip_game_limits_are_warnings() {
        let dir = tempfile::tempdir().unwrap();
        // Small, but written with ZIP64 size fields (0xFFFFFFFF in the central directory).
        let path = dir.path().join("large.zip");
        let file = std::fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(true);
        zip.start_file("a.bin", options).unwrap();
        zip.write_all(b"data").unwrap();
        zip.finish().unwrap();
        let c = check_zip(&path, Limits::default(), true, &no()).unwrap();
        assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
        assert!(c.warnings[0].contains("ZIP64"));
        // An ordinary zip has none.
        let plain = dir.path().join("plain.zip");
        write_zip(&plain, &[("a.bin", b"data")]);
        assert!(check_zip(&plain, Limits::default(), true, &no()).unwrap().warnings.is_empty());

        // 65535 entries need a ZIP64 end record.
        let path = dir.path().join("many.zip");
        let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for i in 0..0xFFFF {
            zip.add_directory(format!("d{i}"), options).unwrap();
        }
        zip.finish().unwrap();
        let c = check_zip(&path, Limits::default(), true, &no()).unwrap();
        assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
        assert!(c.warnings[0].contains("ZIP64"));
        assert!(check_zip(&path, Limits::default(), false, &no()).unwrap().warnings.is_empty());

        // Another compression method (bzip2 = 12) is a warning, not a refusal.
        let path = dir.path().join("bz.zip");
        write_zip(&path, &[("a.bin", b"data")]);
        let mut bytes = std::fs::read(&path).unwrap();
        for (sig, off) in [([0x50u8, 0x4b, 0x03, 0x04], 8usize), ([0x50, 0x4b, 0x01, 0x02], 10)] {
            let at = bytes.windows(4).position(|w| w == sig).unwrap();
            bytes[at + off] = 12;
            bytes[at + off + 1] = 0;
        }
        std::fs::write(&path, bytes).unwrap();
        let c = check_zip(&path, Limits::default(), true, &no()).unwrap();
        assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
        assert!(c.warnings[0].contains("compression"), "{:?}", c.warnings);
    }

    #[test]
    fn folder_checks() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("Good");
        write_folder(&good, &[("data/a.bin", b"hello"), ("data/sub/b.bin", b"!"), (".hidden", b"h")]);
        let c = check_folder(&good, Limits::default(), &no()).unwrap();
        assert_eq!((c.name.as_str(), c.files, c.size), ("Good", 3, 7));

        let exe_ext = dir.path().join("ExeExt");
        write_folder(&exe_ext, &[("data/a.bin", b"x"), ("tools/run.BAT", b"echo")]);
        assert!(refused(check_folder(&exe_ext, Limits::default(), &no())).contains("run.BAT"));

        let exe_magic = dir.path().join("ExeMagic");
        write_folder(&exe_magic, &[("data/innocent.dat", b"MZ\x90\x00")]);
        assert!(refused(check_folder(&exe_magic, Limits::default(), &no())).contains("innocent.dat"));

        let elf = dir.path().join("Elf");
        write_folder(&elf, &[("x.bin", b"\x7fELF\x02\x01")]);
        refused(check_folder(&elf, Limits::default(), &no()));

        let device = dir.path().join("Device");
        write_folder(&device, &[("aux.txt", b"x")]);
        // Windows cannot even create such a file; elsewhere it must be refused by name.
        if device.join("aux.txt").is_file() && cfg!(not(windows)) {
            refused(check_folder(&device, Limits::default(), &no()));
        }

        let t = refused(check_folder(&good, Limits { max_entries: 2, ..Limits::default() }, &no()));
        assert!(t.contains("more than 2"), "{t}");
        let t = refused(check_folder(&good, Limits { max_total: 6, ..Limits::default() }, &no()));
        assert!(t.contains("larger than"), "{t}");
        let t = refused(check_folder(&good, Limits { max_depth: 1, ..Limits::default() }, &no()));
        assert!(t.contains("nested"), "{t}");
        assert!(matches!(check_folder(&good, Limits::default(), &AtomicBool::new(true)), Err(ModError::Cancelled)));
    }

    #[cfg(unix)]
    #[test]
    fn folder_with_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let m = dir.path().join("Linked");
        write_folder(&m, &[("a.bin", b"a")]);
        std::os::unix::fs::symlink("/etc", m.join("etc")).unwrap();
        assert!(refused(check_folder(&m, Limits::default(), &no())).contains("link"));
    }

    #[cfg(windows)]
    #[test]
    fn folder_with_junction_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let m = dir.path().join("Linked");
        write_folder(&m, &[("a.bin", b"a")]);
        let target = dir.path().join("elsewhere");
        std::fs::create_dir(&target).unwrap();
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(m.join("junction"))
            .arg(&target)
            .output()
            .unwrap();
        assert!(status.status.success());
        assert!(refused(check_folder(&m, Limits::default(), &no())).contains("link"));
    }

    #[test]
    fn file_checks() {
        let dir = tempfile::tempdir().unwrap();
        let textures = textures_kind(dir.path());
        let tex = dir.path().join("hero.dds");
        std::fs::write(&tex, b"DDS data").unwrap();
        let c = check_file(&textures, &tex).unwrap();
        assert_eq!((c.source, c.name.as_str(), c.files, c.size), (Source::File, "hero.dds", 1, 8));
        let fake = dir.path().join("fake.dds");
        std::fs::write(&fake, b"MZ\x90\x00").unwrap();
        refused(check_file(&textures, &fake));
        let wrong = dir.path().join("x.png");
        std::fs::write(&wrong, b"png").unwrap();
        refused(check_file(&textures, &wrong));
    }

    #[test]
    fn source_inside_mod_folders_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let files = files_kind(dir.path());
        write_folder(&files.folder.join("Inside"), &[("a.bin", b"a")]);
        refused(check_source(&files, &files.folder.join("Inside"), Limits::default(), &no()));
        write_folder(&files.mods_dir.join("Loose"), &[("a.bin", b"a")]);
        refused(check_source(&files, &files.mods_dir.join("Loose"), Limits::default(), &no()));
        // A folder that contains the mods folder.
        refused(check_source(&files, dir.path(), Limits::default(), &no()));
        // An ordinary source elsewhere passes.
        let outside: PathBuf = dir.path().join("downloads").join("Fine");
        write_folder(&outside, &[("a.bin", b"a")]);
        let c = check_source(&files, &outside, Limits::default(), &no()).unwrap();
        assert_eq!(c.name, "Fine");
    }

    /// A directory link (unix symlink, Windows junction, which needs no admin rights). False
    /// when this system did not let the test make one.
    pub(crate) fn dir_link(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .is_ok_and(|o| o.status.success())
        }
    }

    #[test]
    fn source_reached_through_a_link_into_the_mod_folders_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let files = files_kind(dir.path());
        write_folder(&files.folder.join("Inside"), &[("a.bin", b"a")]);
        write_folder(&files.store_dir.join("removed").join("1-files-Old").join("Old"), &[("a.bin", b"a")]);
        let downloads = dir.path().join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let to_kind = downloads.join("to-kind");
        let to_mods = downloads.join("to-mods");
        let to_store = downloads.join("to-store");
        if !(dir_link(&files.folder, &to_kind) && dir_link(&files.mods_dir, &to_mods) && dir_link(&files.store_dir, &to_store)) {
            eprintln!("skipped: could not create a link");
            return;
        }
        // A mod already in the kind folder, reached through a link in the downloads.
        refused(check_source(&files, &to_kind.join("Inside"), Limits::default(), &no()));
        // The kind folder itself, reached through a link to the mods folder.
        refused(check_source(&files, &to_mods.join("files"), Limits::default(), &no()));
        // A removed mod in Recomp Hub's store.
        refused(check_source(&files, &to_store.join("removed").join("1-files-Old").join("Old"), Limits::default(), &no()));
    }

    #[cfg(windows)]
    #[test]
    fn source_spelled_in_other_case_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let files = files_kind(dir.path());
        write_folder(&files.folder.join("Inside"), &[("a.bin", b"a")]);
        let upper = PathBuf::from(files.folder.join("Inside").to_string_lossy().to_uppercase());
        assert!(upper.is_dir());
        refused(check_source(&files, &upper, Limits::default(), &no()));
        let upper_mods = PathBuf::from(dir.path().to_string_lossy().to_uppercase());
        refused(check_source(&files, &upper_mods, Limits::default(), &no()));
    }

    #[test]
    fn source_named_like_a_skipped_entry_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = files_kind(dir.path());
        files.def.skip = vec!["cache".to_string()];
        let src = dir.path().join("downloads").join("Cache");
        write_folder(&src, &[("a.bin", b"a")]);
        refused(check_source(&files, &src, Limits::default(), &no()));
    }

    #[test]
    fn reserved_store_names_are_not_mod_names() {
        for bad in ["removed.json", "REMOVED.JSON", "removed.json.tmp"] {
            assert!(matches!(check_mod_name(bad), Err(ModError::BadName { .. })), "accepted {bad:?}");
        }
        check_mod_name("removed").unwrap();
    }

    #[test]
    fn source_name_must_be_a_mod_name() {
        let dir = tempfile::tempdir().unwrap();
        let files = files_kind(dir.path());
        let src = dir.path().join("downloads").join("bad]name");
        write_folder(&src, &[("a.bin", b"a")]);
        assert!(matches!(check_source(&files, &src, Limits::default(), &no()), Err(ModError::BadName { .. })));
    }
}
