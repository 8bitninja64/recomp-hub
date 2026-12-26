//! Safe extraction of update packages (.zip, .tar.xz, .tar.gz/.tgz). docs/PHASE2_DESIGN.md
//! rule 5. A package is untrusted data: every rule below is enforced before or while writing,
//! and any violation fails the whole extraction (the staging folder is then removed).
//!
//! Rejected: absolute paths, `..`, drive letters or `:` anywhere, NUL, backslashes in tar names,
//! symlinks, hard links, devices, fifos, more than [`Limits::max_entries`] entries, more than
//! [`Limits::max_total`] bytes in total (counted while writing, not trusted from headers), an
//! entry whose size exceeds [`Limits::max_ratio`] times its compressed size once it is larger
//! than [`Limits::ratio_after`] (zip only; tar streams are bounded by the total), two names that
//! are equal ignoring case, names whose components end in a space or dot, Windows reserved
//! names (CON, PRN, AUX, NUL, COM0-9, LPT0-9, also with an extension), names with `~` followed
//! by a digit (they may open another file by its 8.3 short name on Windows), zip entries that
//! share data (overlapping entries), components longer than 255 bytes, and paths longer than
//! 1024 bytes. Tar data that is read but not written (folders, PAX global headers) counts
//! against the total too. Directories are created as needed; entries are
//! written only below `dest`, each file created new (`create_new`). On Unix, a file is made
//! executable (0o755) when its mode has any execute bit; otherwise 0o644.
//!
//! Details of the implementation:
//! - Zip names written with `\` separators (old Windows tools) are read as `/`; the result must
//!   still pass [`check_name`]. Encrypted entries and compression other than stored/deflate are
//!   refused. An entry that produces more bytes than its header declares is refused.
//! - Tar extension headers (GNU long names, PAX) are read by the `tar` crate, but the stream is
//!   metered so that a header can never make it read more than [`HEADER_ALLOWANCE`] bytes beyond
//!   the data of the previous entry. PAX global headers are skipped.
//! - The xz decoder (lzma-rs) keeps one whole xz block in memory. The file is scanned first
//!   (LZMA2 chunk headers state their unpacked sizes) and refused when a block would unpack to
//!   more than [`XZ_BLOCK_LIMIT`] or the whole stream to more than [`Limits::max_total`]. The
//!   decoder runs in a thread that writes into a pipe; the tar reader reads the other end.
//! - After the end of a tar archive, at most [`TRAILING_ALLOWANCE`] bytes may follow; they are
//!   read so the gzip / xz checksums are verified.

use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Largest single xz block that is unpacked (the decoder holds a whole block in memory).
pub const XZ_BLOCK_LIMIT: u64 = 1024 * 1024 * 1024;
/// Bytes a tar stream may use for headers (long names, PAX records) before an entry's data.
pub const HEADER_ALLOWANCE: u64 = 1024 * 1024;
/// Bytes allowed after the end-of-archive marker of a tar stream.
pub const TRAILING_ALLOWANCE: u64 = 1024 * 1024;

const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_entries: usize,
    pub max_total: u64,
    pub max_ratio: u64,
    pub ratio_after: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_entries: 100_000, max_total: 16 * 1024 * 1024 * 1024, max_ratio: 200, ratio_after: 64 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    TarXz,
    TarGz,
}

impl Kind {
    /// From the asset's file name (case-insensitive suffix).
    pub fn from_name(name: &str) -> Option<Kind> {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".zip") {
            Some(Kind::Zip)
        } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
            Some(Kind::TarXz)
        } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
            Some(Kind::TarGz)
        } else {
            None
        }
    }
}

/// A file written by [`extract`], relative to `dest`, with `/` separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    /// Lower-case hex SHA-256, computed while writing.
    pub sha256: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("{0}")]
    Unsafe(String),
    #[error("{0}")]
    Damaged(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Extracts `archive` into `dest`, which must not exist yet (it is created). On error `dest` is
/// removed. `on_progress(bytes_written, total_hint)`; `cancel` is checked between entries.
pub fn extract(
    archive: &Path,
    kind: Kind,
    dest: &Path,
    limits: Limits,
    on_progress: &mut dyn FnMut(u64, u64),
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<Entry>, ArchiveError> {
    if fs::symlink_metadata(dest).is_ok() {
        // Not ours: never remove it.
        return Err(ArchiveError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("The staging folder {} already exists.", dest.display()),
        )));
    }
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    // create_dir (not _all): fails if something appeared in the meantime, which we then leave alone.
    fs::create_dir(dest)?;

    let mut sink = Sink {
        dest,
        limits,
        on_progress,
        cancel,
        entries_seen: 0,
        written: 0,
        total_hint: 0,
        names: HashMap::new(),
        files: Vec::new(),
        buf: vec![0; CHUNK],
    };
    let result = match kind {
        Kind::Zip => extract_zip(archive, &mut sink),
        Kind::TarGz => extract_tar_gz(archive, &mut sink),
        Kind::TarXz => extract_tar_xz(archive, &mut sink),
    };
    match result {
        Ok(()) => {
            (sink.on_progress)(sink.written, sink.written);
            Ok(sink.files)
        }
        Err(e) => {
            if fs::remove_dir_all(dest).is_err() {
                // A virus scanner or indexer may hold a file for a moment; try once more.
                std::thread::sleep(std::time::Duration::from_millis(100));
                let _ = fs::remove_dir_all(dest);
            }
            Err(e)
        }
    }
}

/// Checks one entry name and returns it normalised (`/` separators, no `./`, no trailing `/`).
/// `None` for a name that is only a directory marker such as `./`.
pub fn check_name(name: &str) -> Result<Option<String>, ArchiveError> {
    let bad = |reason: &str| -> Result<Option<String>, ArchiveError> {
        Err(ArchiveError::Unsafe(format!("The package has an unsafe file name {}: {reason}.", shown(name))))
    };
    if name.is_empty() {
        return bad("it is empty");
    }
    if name.contains('\0') {
        return bad("it contains a NUL character");
    }
    if name.contains('\\') {
        return bad("it contains a backslash");
    }
    if name.contains(':') {
        return bad("it contains a colon or a drive letter");
    }
    if name.starts_with('/') {
        return bad("it is an absolute path");
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => continue,
            ".." => return bad("it points outside the folder"),
            _ => {}
        }
        if part.len() > 255 {
            return bad("a part of it is longer than 255 bytes");
        }
        if part.ends_with(' ') || part.ends_with('.') {
            return bad("a part of it ends with a space or a dot");
        }
        if is_reserved(part) {
            return bad("it uses a name that Windows reserves");
        }
        if is_short_name(part) {
            return bad("it looks like a short Windows name (with ~ and a number)");
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let joined = parts.join("/");
    if joined.len() > 1024 {
        return bad("it is longer than 1024 bytes");
    }
    Ok(Some(joined))
}

/// The package root: the folder below `staged` that holds `program` (a file name). That is
/// `staged` itself, or its only top-level folder. `None` when neither holds it.
pub fn package_root(staged: &Path, program: &str) -> Option<PathBuf> {
    if holds(staged, program) {
        return Some(staged.to_path_buf());
    }
    let mut top = Vec::new();
    for item in fs::read_dir(staged).ok()? {
        let item = item.ok()?;
        if item.file_name() == "__MACOSX" {
            continue;
        }
        top.push(item);
    }
    if top.len() != 1 || !top[0].file_type().ok()?.is_dir() {
        return None;
    }
    let only = top[0].path();
    holds(&only, program).then_some(only)
}

// ---------------------------------------------------------------------------------------------
// Names

/// Windows device names, also with an extension ("con.txt") or trailing spaces before it.
fn is_reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end_matches(' ');
    let upper = stem.to_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    let mut chars = upper.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let rest: Vec<char> = chars.collect();
    (prefix == "COM" || prefix == "LPT")
        && rest.len() == 1
        && matches!(rest[0], '0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
}

/// A name that Windows may resolve as the 8.3 short name of another file ("PROGRA~1",
/// "RECOMP~1.TOM"): a `~` followed by a digit. On FAT32 drives (and NTFS with short names on)
/// such a name opens the long-named file, so it could replace a preserved file under another
/// name. Refused on every system, so a package behaves the same everywhere.
fn is_short_name(part: &str) -> bool {
    part.as_bytes().windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit())
}

/// A name for a message: quoted, escaped, and cut to a readable length.
fn shown(name: &str) -> String {
    let cut: String = name.chars().take(100).collect();
    if cut.len() < name.len() { format!("{:?}...", cut) } else { format!("{:?}", cut) }
}

fn holds(dir: &Path, program: &str) -> bool {
    if program.is_empty() {
        return false;
    }
    if fs::symlink_metadata(dir.join(program)).is_ok_and(|m| m.is_file()) {
        return true;
    }
    #[cfg(windows)]
    {
        let wanted = program.to_lowercase();
        if let Ok(items) = fs::read_dir(dir) {
            for item in items.flatten() {
                if item.file_name().to_string_lossy().to_lowercase() == wanted
                    && item.file_type().is_ok_and(|t| t.is_file())
                {
                    return true;
                }
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------------------------
// Writing

struct Sink<'a> {
    dest: &'a Path,
    limits: Limits,
    on_progress: &'a mut dyn FnMut(u64, u64),
    cancel: &'a AtomicBool,
    entries_seen: usize,
    written: u64,
    total_hint: u64,
    /// Lower-cased full path -> is a directory.
    names: HashMap<String, bool>,
    files: Vec<Entry>,
    buf: Vec<u8>,
}

impl Sink<'_> {
    fn check_cancel(&self) -> Result<(), ArchiveError> {
        if self.cancel.load(Ordering::Relaxed) { Err(ArchiveError::Cancelled) } else { Ok(()) }
    }

    fn count_entry(&mut self) -> Result<(), ArchiveError> {
        self.entries_seen += 1;
        if self.entries_seen > self.limits.max_entries {
            return Err(too_many(self.limits.max_entries));
        }
        Ok(())
    }

    /// Records a path; refuses a second entry with the same name ignoring case, and a file that
    /// clashes with a folder (including the folders implied by deeper paths).
    fn register(&mut self, path: &str, is_dir: bool) -> Result<(), ArchiveError> {
        let key = path.to_lowercase();
        let clash = || {
            ArchiveError::Unsafe(format!(
                "The package has two entries named {} (names are compared ignoring case).",
                shown(path)
            ))
        };
        for (i, ch) in key.char_indices() {
            if ch == '/' {
                match self.names.get(&key[..i]) {
                    Some(false) => return Err(clash()),
                    Some(true) => {}
                    None => {
                        self.names.insert(key[..i].to_string(), true);
                    }
                }
            }
        }
        match self.names.get(&key) {
            Some(true) if is_dir => Ok(()),
            Some(_) => Err(clash()),
            None => {
                self.names.insert(key, is_dir);
                Ok(())
            }
        }
    }

    fn target(&self, rel: &str) -> PathBuf {
        let mut path = self.dest.to_path_buf();
        for part in rel.split('/') {
            path.push(part);
        }
        path
    }

    fn make_dir(&mut self, rel: &str) -> Result<(), ArchiveError> {
        self.register(rel, true)?;
        fs::create_dir_all(self.target(rel))?;
        Ok(())
    }

    /// Writes one file of `declared` bytes from `src`. `compressed` (zip) enables the ratio rule.
    fn write_file(
        &mut self,
        rel: &str,
        src: &mut dyn Read,
        declared: u64,
        mode: Option<u32>,
        compressed: Option<u64>,
    ) -> Result<(), ArchiveError> {
        self.register(rel, false)?;
        let path = self.target(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        let mut hasher = Sha256::new();
        let mut produced: u64 = 0;
        let mut buf = std::mem::take(&mut self.buf);
        let result = (|| -> Result<(), ArchiveError> {
            loop {
                self.check_cancel()?;
                let n = match src.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(damaged(e)),
                };
                produced += n as u64;
                if produced > declared {
                    return Err(ArchiveError::Unsafe(format!(
                        "The package entry {} is larger than its header says.",
                        shown(rel)
                    )));
                }
                let ratio_exceeded = compressed.is_some_and(|compressed| {
                    produced > self.limits.ratio_after && produced > self.limits.max_ratio.saturating_mul(compressed)
                });
                if ratio_exceeded {
                    return Err(ratio_error(rel, self.limits.max_ratio));
                }
                if self.written + n as u64 > self.limits.max_total {
                    return Err(too_big(self.limits.max_total));
                }
                file.write_all(&buf[..n])?;
                hasher.update(&buf[..n]);
                self.written += n as u64;
                (self.on_progress)(self.written, self.total_hint.max(self.written));
            }
            if produced < declared {
                return Err(ArchiveError::Damaged(format!(
                    "The package is incomplete: {} is cut short.",
                    shown(rel)
                )));
            }
            Ok(())
        })();
        self.buf = buf;
        result?;
        set_mode(&file, mode)?;
        drop(file);
        let sha256 = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        self.files.push(Entry { path: rel.to_string(), size: produced, sha256 });
        Ok(())
    }
}

#[cfg(unix)]
fn set_mode(file: &File, mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let executable = mode.is_some_and(|m| m & 0o111 != 0);
    file.set_permissions(fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }))
}

#[cfg(not(unix))]
fn set_mode(_file: &File, _mode: Option<u32>) -> io::Result<()> {
    Ok(())
}

fn damaged(e: impl std::fmt::Display) -> ArchiveError {
    ArchiveError::Damaged(format!("The package is damaged or incomplete ({e})."))
}

fn too_many(max: usize) -> ArchiveError {
    ArchiveError::Unsafe(format!("The package has more than {max} entries."))
}

fn too_big(max: u64) -> ArchiveError {
    ArchiveError::Unsafe(format!("The package unpacks to more than {max} bytes."))
}

fn ratio_error(rel: &str, max: u64) -> ArchiveError {
    ArchiveError::Unsafe(format!(
        "The package entry {} is compressed more than {max} to 1, which is not allowed.",
        shown(rel)
    ))
}

fn unsafe_entry(rel: &str, what: &str) -> ArchiveError {
    ArchiveError::Unsafe(format!("The package entry {} is {what}, which is not allowed.", shown(rel)))
}

// ---------------------------------------------------------------------------------------------
// Zip

fn extract_zip(archive: &Path, sink: &mut Sink) -> Result<(), ArchiveError> {
    use zip::CompressionMethod;
    let file = File::open(archive)?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(damaged)?;
    if zip.len() > sink.limits.max_entries {
        return Err(too_many(sink.limits.max_entries));
    }
    // Entries that share bytes (an "overlapping" zip bomb) multiply the output without making
    // the file larger. A normal zip never does this.
    if zip.has_overlapping_entries().map_err(damaged)? {
        return Err(ArchiveError::Unsafe("The package has entries that share their data, which is not allowed.".to_string()));
    }
    let mut hint: u64 = 0;
    for i in 0..zip.len() {
        hint = hint.saturating_add(zip.by_index_data(i).map_err(damaged)?.size());
    }
    sink.total_hint = hint;

    for i in 0..zip.len() {
        sink.check_cancel()?;
        sink.count_entry()?;
        let (rel, is_dir, mode, size, compressed) = {
            let data = zip.by_index_data(i).map_err(damaged)?;
            let raw = data.name_raw();
            let raw_text = String::from_utf8_lossy(raw).replace('\\', "/");
            let name = data.name().map_err(damaged)?.replace('\\', "/");
            // Both the stored bytes and the decoded name must be safe; the decoded one is used.
            if raw.contains(&0) {
                check_name("\0")?;
            }
            check_name(&raw_text)?;
            let Some(rel) = check_name(&name)? else { continue };
            let mode = data.unix_mode();
            let file_type = mode.map_or(0, |m| m & 0o170000);
            match file_type {
                0 | 0o100000 | 0o040000 => {}
                0o120000 => return Err(unsafe_entry(&rel, "a symbolic link")),
                _ => return Err(unsafe_entry(&rel, "a special file")),
            }
            if data.encrypted() {
                return Err(unsafe_entry(&rel, "encrypted"));
            }
            match data.compression() {
                CompressionMethod::Stored | CompressionMethod::Deflated => {}
                other => {
                    return Err(ArchiveError::Unsafe(format!(
                        "The package entry {} uses a compression method this launcher cannot read ({other}).",
                        shown(&rel)
                    )));
                }
            }
            let is_dir = data.is_dir() || file_type == 0o040000;
            (rel, is_dir, mode, data.size(), data.compressed_size())
        };
        if is_dir {
            sink.make_dir(&rel)?;
            continue;
        }
        if size > sink.limits.ratio_after && size > sink.limits.max_ratio.saturating_mul(compressed) {
            return Err(ratio_error(&rel, sink.limits.max_ratio));
        }
        if size > sink.limits.max_total.saturating_sub(sink.written) {
            return Err(too_big(sink.limits.max_total));
        }
        let mut reader = zip.by_index(i).map_err(damaged)?;
        sink.write_file(&rel, &mut reader, size, mode, Some(compressed))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Tar

/// Shared meter between the tar reader and the extraction loop.
#[derive(Default)]
struct Budget {
    used: Cell<u64>,
    limit: Cell<u64>,
    exceeded: Cell<bool>,
}

/// A reader that refuses to read past `budget.limit`.
struct Metered<R> {
    inner: R,
    budget: Rc<Budget>,
}

impl<R: Read> Read for Metered<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let (used, limit) = (self.budget.used.get(), self.budget.limit.get());
        if used >= limit {
            // Only an error if there really is more data.
            let mut probe = [0u8; 1];
            return match self.inner.read(&mut probe)? {
                0 => Ok(0),
                _ => {
                    self.budget.exceeded.set(true);
                    Err(io::Error::other("more data than allowed"))
                }
            };
        }
        let room = usize::try_from(limit - used).unwrap_or(usize::MAX).min(buf.len());
        let n = self.inner.read(&mut buf[..room])?;
        self.budget.used.set(used + n as u64);
        Ok(n)
    }
}

fn extract_tar_gz(archive: &Path, sink: &mut Sink) -> Result<(), ArchiveError> {
    let file = File::open(archive)?;
    let decoder = flate2::read::GzDecoder::new(BufReader::new(file));
    extract_tar(decoder, sink)
}

/// Reads every tar entry from `stream`, then the bytes after the end marker (so compressed
/// checksums are verified).
fn extract_tar<R: Read>(stream: R, sink: &mut Sink) -> Result<(), ArchiveError> {
    let budget = Rc::new(Budget::default());
    budget.limit.set(HEADER_ALLOWANCE);
    let mut archive = tar::Archive::new(Metered { inner: stream, budget: budget.clone() });
    let read_error = |e: io::Error| {
        if budget.exceeded.get() {
            ArchiveError::Unsafe("The package has an oversized entry header.".to_string())
        } else {
            damaged(e)
        }
    };
    // Data of entries that are read but not written (folders, PAX global headers). It counts
    // against the total like written data, so a header cannot make the reader unpack more.
    let mut skipped: u64 = 0;
    {
        let mut entries = archive.entries().map_err(read_error)?;
        loop {
            sink.check_cancel()?;
            let mut entry = match entries.next() {
                None => break,
                Some(Ok(entry)) => entry,
                Some(Err(e)) => return Err(read_error(e)),
            };
            sink.count_entry()?;
            let size = entry.size();
            if size > sink.limits.max_total.saturating_sub(sink.written.saturating_add(skipped)) {
                return Err(too_big(sink.limits.max_total));
            }
            let kind = entry.header().entry_type();
            let writes_data = matches!(kind, tar::EntryType::Regular | tar::EntryType::Continuous);
            if !writes_data {
                skipped += size;
            }
            // The entry's data plus room for the next headers; nothing more may be read.
            let data_end = size.checked_add(511).map(|s| s & !511).unwrap_or(u64::MAX);
            budget.limit.set(budget.used.get().saturating_add(data_end).saturating_add(HEADER_ALLOWANCE));

            if kind == tar::EntryType::XGlobalHeader {
                continue;
            }
            let raw = entry.path_bytes().into_owned();
            let name = String::from_utf8(raw).map_err(|e| {
                ArchiveError::Unsafe(format!(
                    "The package has a file name that is not valid UTF-8: {}.",
                    shown(&String::from_utf8_lossy(e.as_bytes()))
                ))
            })?;
            // check_name refuses backslashes, which tar does not treat as separators.
            let Some(rel) = check_name(&name)? else { continue };
            let mode = entry.header().mode().ok();
            match kind {
                tar::EntryType::Directory => sink.make_dir(&rel)?,
                // Old-style archives mark folders as regular files whose name ends in '/'.
                tar::EntryType::Regular if name.ends_with('/') && size == 0 => sink.make_dir(&rel)?,
                tar::EntryType::Regular | tar::EntryType::Continuous => {
                    if size > sink.limits.max_total.saturating_sub(sink.written) {
                        return Err(too_big(sink.limits.max_total));
                    }
                    sink.write_file(&rel, &mut entry, size, mode, None)?;
                }
                tar::EntryType::Symlink => return Err(unsafe_entry(&rel, "a symbolic link")),
                tar::EntryType::Link => return Err(unsafe_entry(&rel, "a hard link")),
                tar::EntryType::Char | tar::EntryType::Block => return Err(unsafe_entry(&rel, "a device")),
                tar::EntryType::Fifo => return Err(unsafe_entry(&rel, "a named pipe")),
                _ => return Err(unsafe_entry(&rel, "of an unsupported type")),
            }
        }
    }
    // Read what follows the end marker, so the gzip / xz checks run; refuse a large tail.
    let mut rest = archive.into_inner();
    budget.limit.set(budget.used.get().saturating_add(TRAILING_ALLOWANCE));
    match io::copy(&mut rest, &mut io::sink()) {
        Ok(_) => Ok(()),
        Err(_) if budget.exceeded.get() => {
            Err(ArchiveError::Damaged("The package has unexpected data after its end.".to_string()))
        }
        Err(e) => Err(damaged(e)),
    }
}

fn extract_tar_xz(archive: &Path, sink: &mut Sink) -> Result<(), ArchiveError> {
    let mut file = BufReader::new(File::open(archive)?);
    let unpacked = xz_scan(&mut file, sink.limits.max_total)?;
    sink.total_hint = unpacked;
    file.seek(SeekFrom::Start(0))?;

    let (reader, mut writer) = io::pipe()?;
    let decoder = std::thread::spawn(move || -> Result<(), String> {
        let mut input = file;
        match lzma_rs::xz_decompress(&mut input, &mut writer) {
            Ok(()) => Ok(()),
            // The reader went away: the extraction stopped on its own error.
            Err(lzma_rs::error::Error::IoError(e)) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            Err(e) => Err(e.to_string()),
        }
        // `writer` is dropped here, so the reader sees the end of the stream.
    });
    // `extract_tar` consumes the reader and drops it before returning, which ends the thread
    // if it is still writing.
    let result = extract_tar(reader, sink);
    let decoded = decoder.join().unwrap_or_else(|_| Err("the xz decoder stopped".to_string()));
    match (result, decoded) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(msg)) | (Err(ArchiveError::Damaged(_)), Err(msg)) => Err(damaged(msg)),
        (Err(e), _) => Err(e),
    }
}

/// Walks the xz container and the LZMA2 chunk headers without decoding, and returns the total
/// unpacked size. Refuses blocks larger than [`XZ_BLOCK_LIMIT`] and totals above `max_total`.
fn xz_scan<R: BufRead + Seek>(input: &mut R, max_total: u64) -> Result<u64, ArchiveError> {
    let bad = |what: &str| ArchiveError::Damaged(format!("The package is not a valid .tar.xz file ({what})."));
    let eof = |_: io::Error| bad("it ends too early");
    let mut header = [0u8; 12];
    input.read_exact(&mut header).map_err(eof)?;
    if header[..6] != [0xFD, b'7', b'z', b'X', b'Z', 0x00] {
        return Err(bad("wrong signature"));
    }
    if header[6] != 0 || header[7] > 0x0F {
        return Err(bad("unknown stream flags"));
    }
    let check_size: i64 = match header[7] {
        0 => 0,
        1..=3 => 4,
        4..=6 => 8,
        7..=9 => 16,
        10..=12 => 32,
        _ => 64,
    };
    let mut total: u64 = 0;
    loop {
        let block_start = input.stream_position()?;
        let size_byte = read_u8(input).map_err(eof)?;
        if size_byte == 0 {
            // The index follows; lzma-rs checks it and the footer.
            return Ok(total);
        }
        let header_len = (size_byte as usize + 1) * 4;
        let mut block_header = vec![0u8; header_len - 1];
        input.read_exact(&mut block_header).map_err(eof)?;
        let flags = block_header[0];
        let mut at = &block_header[1..];
        if flags & 0x40 != 0 {
            multibyte(&mut at).ok_or_else(|| bad("bad block header"))?;
        }
        if flags & 0x80 != 0 {
            multibyte(&mut at).ok_or_else(|| bad("bad block header"))?;
        }
        let filters = (flags & 0x03) + 1;
        let filter_id = multibyte(&mut at).ok_or_else(|| bad("bad block header"))?;
        if filters != 1 || filter_id != 0x21 {
            return Err(bad("it uses an xz filter this launcher cannot read"));
        }

        let mut block: u64 = 0;
        loop {
            let control = read_u8(input).map_err(eof)?;
            let (unpacked, skip) = match control {
                0x00 => break,
                0x01 | 0x02 => {
                    let size = read_u16(input).map_err(eof)? as u64 + 1;
                    (size, size as i64)
                }
                0x80..=0xFF => {
                    let unpacked = (((control & 0x1F) as u64) << 16 | read_u16(input).map_err(eof)? as u64) + 1;
                    let packed = read_u16(input).map_err(eof)? as i64 + 1;
                    let props = if (control >> 5) & 0x03 >= 2 { 1 } else { 0 };
                    (unpacked, packed + props)
                }
                _ => return Err(bad("bad LZMA2 chunk")),
            };
            input.seek_relative(skip)?;
            block += unpacked;
            if block > XZ_BLOCK_LIMIT {
                return Err(ArchiveError::Unsafe(format!(
                    "The package has an xz block that unpacks to more than {} MiB, which cannot be unpacked safely. A .zip or .tar.gz package, or xz with several blocks, works.",
                    XZ_BLOCK_LIMIT / (1024 * 1024)
                )));
            }
            if total + block > max_total {
                return Err(too_big(max_total));
            }
        }
        total += block;
        let length = input.stream_position()? - block_start;
        let padding = ((4 - length % 4) % 4) as i64;
        input.seek_relative(padding + check_size)?;
    }
}

fn read_u8<R: Read>(input: &mut R) -> io::Result<u8> {
    let mut b = [0u8; 1];
    input.read_exact(&mut b)?;
    Ok(b[0])
}

fn read_u16<R: Read>(input: &mut R) -> io::Result<u16> {
    let mut b = [0u8; 2];
    input.read_exact(&mut b)?;
    Ok(u16::from_be_bytes(b))
}

/// xz variable-length integer.
fn multibyte(at: &mut &[u8]) -> Option<u64> {
    let mut value: u64 = 0;
    for i in 0..9 {
        let (&byte, rest) = at.split_first()?;
        *at = rest;
        value |= ((byte & 0x7F) as u64) << (i * 7);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;

    // ---- archive builders -------------------------------------------------------------------

    enum Item<'a> {
        File(&'a str, &'a [u8], u32),
        Dir(&'a str),
    }

    fn zip_bytes(items: &[Item]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for item in items {
            match item {
                Item::File(name, data, mode) => {
                    let opts = SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated)
                        .system(zip::System::Unix)
                        .unix_permissions(*mode);
                    w.start_file(*name, opts).unwrap();
                    w.write_all(data).unwrap();
                }
                Item::Dir(name) => {
                    w.add_directory(*name, SimpleFileOptions::default()).unwrap();
                }
            }
        }
        w.finish().unwrap().into_inner()
    }

    /// A tar header with the name written raw (no checks by the tar crate).
    fn raw_header(name: &[u8], size: u64, mode: u32, kind: tar::EntryType) -> tar::Header {
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..name.len()].copy_from_slice(name);
        h.set_size(size);
        h.set_mode(mode);
        h.set_entry_type(kind);
        h.set_cksum();
        h
    }

    fn tar_bytes(items: &[(&[u8], &[u8], u32, tar::EntryType)]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data, mode, kind) in items {
            let h = raw_header(name, data.len() as u64, *mode, *kind);
            b.append(&h, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    fn files(items: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let list: Vec<(&[u8], &[u8], u32, tar::EntryType)> =
            items.iter().map(|(n, d, m)| (n.as_bytes(), *d, *m, tar::EntryType::Regular)).collect();
        tar_bytes(&list)
    }

    fn gz(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn xz(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        lzma_rs::xz_compress(&mut &data[..], &mut out).unwrap();
        out
    }

    fn pack(kind: Kind, tar: &[u8]) -> Vec<u8> {
        match kind {
            Kind::TarGz => gz(tar),
            Kind::TarXz => xz(tar),
            Kind::Zip => unreachable!(),
        }
    }

    // ---- running ----------------------------------------------------------------------------

    struct Run {
        _dir: tempfile::TempDir,
        dest: PathBuf,
        result: Result<Vec<Entry>, ArchiveError>,
    }

    fn run_with(kind: Kind, bytes: &[u8], limits: Limits, cancel: bool) -> Run {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("package.bin");
        fs::write(&archive, bytes).unwrap();
        let dest = dir.path().join("staging").join("v1");
        let stop = AtomicBool::new(cancel);
        let result = extract(&archive, kind, &dest, limits, &mut |_, _| {}, &stop);
        Run { _dir: dir, dest, result }
    }

    fn run(kind: Kind, bytes: &[u8]) -> Run {
        run_with(kind, bytes, Limits::default(), false)
    }

    /// Expects an `Unsafe` error and the staging folder removed.
    fn refused(r: Run) -> String {
        assert!(!r.dest.exists(), "staging folder left behind");
        match r.result {
            Err(ArchiveError::Unsafe(msg)) => msg,
            other => panic!("expected Unsafe, got {other:?}"),
        }
    }

    fn damaged_result(r: Run) -> String {
        assert!(!r.dest.exists(), "staging folder left behind");
        match r.result {
            Err(ArchiveError::Damaged(msg)) => msg,
            other => panic!("expected Damaged, got {other:?}"),
        }
    }

    fn sha(data: &[u8]) -> String {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn small() -> Limits {
        Limits { max_entries: 10, max_total: 1000, max_ratio: 10, ratio_after: 100 }
    }

    // ---- names ------------------------------------------------------------------------------

    #[test]
    fn kind_from_name() {
        assert_eq!(Kind::from_name("Game-1.0-Windows.ZIP"), Some(Kind::Zip));
        assert_eq!(Kind::from_name("game.tar.xz"), Some(Kind::TarXz));
        assert_eq!(Kind::from_name("game.txz"), Some(Kind::TarXz));
        assert_eq!(Kind::from_name("game.tar.gz"), Some(Kind::TarGz));
        assert_eq!(Kind::from_name("game.TGZ"), Some(Kind::TarGz));
        assert_eq!(Kind::from_name("game.AppImage"), None);
        assert_eq!(Kind::from_name("game.gz"), None);
    }

    #[test]
    fn check_name_accepts_and_normalises() {
        assert_eq!(check_name("a/b.txt").unwrap().as_deref(), Some("a/b.txt"));
        assert_eq!(check_name("./a/b/").unwrap().as_deref(), Some("a/b"));
        assert_eq!(check_name("a//./b").unwrap().as_deref(), Some("a/b"));
        assert_eq!(check_name(".hidden").unwrap().as_deref(), Some(".hidden"));
        assert_eq!(check_name("console.txt").unwrap().as_deref(), Some("console.txt"));
        assert_eq!(check_name("com10").unwrap().as_deref(), Some("com10"));
        assert_eq!(check_name("./").unwrap(), None);
        assert_eq!(check_name(".").unwrap(), None);
    }

    #[test]
    fn check_name_refuses() {
        let long = "x".repeat(256);
        let deep = format!("{}/f", vec!["d".repeat(200); 6].join("/"));
        for name in [
            "",
            "../x",
            "a/../../x",
            "..",
            "/abs",
            "C:\\x",
            "C:/x",
            "x:y",
            "a\0b",
            "a\\b",
            "name. ",
            "dir./f",
            "f ",
            "con",
            "CON.txt",
            "aux",
            "Nul.tar.gz",
            "a/com1",
            "lpt9.log",
            "com\u{b9}",
            "con .txt",
            long.as_str(),
            deep.as_str(),
        ] {
            assert!(matches!(check_name(name), Err(ArchiveError::Unsafe(_))), "accepted {name:?}");
        }
    }

    /// On FAT32 drives (and NTFS volumes with 8.3 names on) Windows opens "RECOMP~1.TOM" as
    /// "recomp-hub.toml": such a name would slip past the preserve set and replace the file.
    #[test]
    fn short_8_3_names_are_refused() {
        for name in ["RECOMP~1.TOM", "recomp~2/saves/slot1", "Config/SETTIN~1.INI", "PROGRA~1", "a/MODS~12/x", "AB12~1"] {
            assert!(matches!(check_name(name), Err(ArchiveError::Unsafe(_))), "accepted {name:?}");
        }
        // A tilde that is not followed by a digit is an ordinary name.
        for name in ["backup~", "~readme.txt", "a~b/c~.txt"] {
            assert!(check_name(name).unwrap().is_some(), "refused {name:?}");
        }
        let bytes = zip_bytes(&[Item::File("Game/ok.txt", b"ok", 0o644), Item::File("RECOMP~1.TOM", b"x", 0o644)]);
        refused(run(Kind::Zip, &bytes));
        let tar = files(&[("Game/ok.txt", b"ok", 0o644), ("RECOMP~1.TOM", b"x", 0o644)]);
        refused(run(Kind::TarGz, &gz(&tar)));
    }

    /// Windows lists COM0 and LPT0 among the reserved names too.
    #[test]
    fn com0_and_lpt0_are_refused() {
        for name in ["com0", "LPT0.txt", "a/Com0"] {
            assert!(matches!(check_name(name), Err(ArchiveError::Unsafe(_))), "accepted {name:?}");
        }
    }

    /// The data of folders and PAX global headers is read (skipped) too, so it must count against
    /// the total: otherwise a tar.gz whose folder entry declares gigabytes of zeros makes the
    /// launcher decompress them all.
    #[test]
    fn skipped_tar_data_counts_against_the_total() {
        let filler = vec![0u8; 4000];
        for kind in [tar::EntryType::Directory, tar::EntryType::XGlobalHeader] {
            let tar = tar_bytes(&[(b"Game/", &filler, 0o755, kind), (b"Game/a", b"1", 0o644, tar::EntryType::Regular)]);
            for pkg in [Kind::TarGz, Kind::TarXz] {
                let limits = Limits { max_total: 1000, ..Limits::default() };
                refused(run_with(pkg, &pack(pkg, &tar), limits, false));
            }
        }
    }

    /// Several central directory entries that share one compressed stream (an "overlapping"
    /// zip bomb) multiply the output without growing the file.
    #[test]
    fn overlapping_zip_entries_are_refused() {
        let data = vec![b'z'; 3000];
        let mut bytes = zip_bytes(&[Item::File("Game/a.bin", &data, 0o644)]);
        let (_, central) = zip_headers(&bytes);
        let eocd = bytes.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        let entry = bytes[central[0]..eocd].to_vec();
        // A second central entry, same local header offset, another name of the same length.
        let mut copy = entry.clone();
        let name_at = 46;
        copy[name_at..name_at + 10].copy_from_slice(b"Game/b.bin");
        let cd_start = central[0];
        let mut out = bytes[..eocd].to_vec();
        out.extend(&copy);
        let mut tail = bytes[eocd..].to_vec();
        tail[8..10].copy_from_slice(&2u16.to_le_bytes());
        tail[10..12].copy_from_slice(&2u16.to_le_bytes());
        tail[12..16].copy_from_slice(&((entry.len() * 2) as u32).to_le_bytes());
        tail[16..20].copy_from_slice(&(cd_start as u32).to_le_bytes());
        out.extend(tail);
        bytes = out;
        refused(run(Kind::Zip, &bytes));
    }

    // ---- normal packages --------------------------------------------------------------------

    const PROGRAM: &[u8] = b"#!/bin/sh\necho game\n";
    const DATA: &[u8] = b"level data level data level data";

    fn check_normal(r: Run) {
        let mut entries = r.result.expect("extraction failed");
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["Game/bin/game", "Game/data/levels/one.dat", "Game/readme.txt"]);
        assert_eq!(entries[0].size, PROGRAM.len() as u64);
        assert_eq!(entries[0].sha256, sha(PROGRAM));
        assert_eq!(entries[1].sha256, sha(DATA));
        assert_eq!(fs::read(r.dest.join("Game/bin/game")).unwrap(), PROGRAM);
        assert_eq!(fs::read(r.dest.join("Game/data/levels/one.dat")).unwrap(), DATA);
        assert!(r.dest.join("Game/empty").is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &str| fs::metadata(r.dest.join(p)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode("Game/bin/game"), 0o755);
            assert_eq!(mode("Game/readme.txt"), 0o644);
        }
        assert_eq!(package_root(&r.dest, "game"), None);
        assert_eq!(package_root(&r.dest, "readme.txt"), Some(r.dest.join("Game")));
    }

    #[test]
    fn zip_normal() {
        let bytes = zip_bytes(&[
            Item::Dir("Game/"),
            Item::File("Game/bin/game", PROGRAM, 0o755),
            Item::File("Game/data/levels/one.dat", DATA, 0o600),
            Item::File("Game/readme.txt", b"hello", 0o644),
            Item::Dir("Game/empty/"),
        ]);
        check_normal(run(Kind::Zip, &bytes));
    }

    fn tar_normal() -> Vec<u8> {
        tar_bytes(&[
            (b"./Game/", b"", 0o755, tar::EntryType::Directory),
            (b"Game/bin/game", PROGRAM, 0o755, tar::EntryType::Regular),
            (b"Game/data/levels/one.dat", DATA, 0o600, tar::EntryType::Regular),
            (b"Game/readme.txt", b"hello", 0o644, tar::EntryType::Regular),
            (b"Game/empty/", b"", 0o755, tar::EntryType::Directory),
        ])
    }

    #[test]
    fn tar_gz_normal() {
        check_normal(run(Kind::TarGz, &gz(&tar_normal())));
    }

    #[test]
    fn tar_xz_normal() {
        check_normal(run(Kind::TarXz, &xz(&tar_normal())));
    }

    #[test]
    fn tar_long_names_and_pax_are_read() {
        let long_dir = "d".repeat(120);
        let path = format!("Game/{long_dir}/file.txt");
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(3);
        h.set_mode(0o644);
        b.append_data(&mut h, &path, &b"abc"[..]).unwrap();
        // A PAX global header (as written by `git archive`) is skipped.
        b.append_pax_extensions([("comment", &b"abc"[..])]).unwrap();
        let mut h = tar::Header::new_ustar();
        h.set_size(2);
        h.set_mode(0o644);
        b.append_data(&mut h, "Game/two.txt", &b"hi"[..]).unwrap();
        let tar = b.into_inner().unwrap();
        for kind in [Kind::TarGz, Kind::TarXz] {
            let r = run(kind, &pack(kind, &tar));
            let entries = r.result.expect("extraction failed");
            assert_eq!(entries.len(), 2);
            assert_eq!(fs::read(r.dest.join(&path)).unwrap(), b"abc");
        }
    }

    #[test]
    fn progress_reports_bytes_written() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("p.zip");
        fs::write(&archive, zip_bytes(&[Item::File("a", &[7u8; 200_000], 0o644)])).unwrap();
        let mut calls = Vec::new();
        let stop = AtomicBool::new(false);
        let dest = dir.path().join("out");
        extract(&archive, Kind::Zip, &dest, Limits::default(), &mut |w, t| calls.push((w, t)), &stop).unwrap();
        assert!(calls.len() > 1);
        assert!(calls.windows(2).all(|w| w[0].0 <= w[1].0));
        assert_eq!(*calls.last().unwrap(), (200_000, 200_000));
        assert!(calls.iter().all(|(w, t)| w <= t));
    }

    // ---- refused names ----------------------------------------------------------------------

    #[test]
    fn hostile_tar_names_are_refused() {
        for name in [
            &b"../evil"[..],
            b"Game/../../evil",
            b"/etc/evil",
            b"C:\\evil",
            b"x:y",
            b"Game\\evil",
            b"con.txt",
            b"aux",
            b"Game/name. ",
        ] {
            let tar = tar_bytes(&[(b"Game/ok.txt", b"ok", 0o644, tar::EntryType::Regular), (name, b"x", 0o644, tar::EntryType::Regular)]);
            for kind in [Kind::TarGz, Kind::TarXz] {
                refused(run(kind, &pack(kind, &tar)));
            }
        }
    }

    #[test]
    fn xz_decoder_thread_ends_when_extraction_stops_early() {
        // The decoder is still writing megabytes into the pipe when the bad name is found.
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 253) as u8).collect();
        let tar = files(&[("../evil", b"x", 0o644), ("Game/big.bin", &big, 0o644)]);
        refused(run(Kind::TarXz, &xz(&tar)));
        let tar = files(&[("Game/big.bin", &big, 0o644), ("Game/second.bin", &big, 0o644)]);
        let limits = Limits { max_total: 4_000_000, ..Limits::default() };
        refused(run_with(Kind::TarXz, &xz(&tar), limits, false));
    }

    #[test]
    fn tar_component_longer_than_255_is_refused() {
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(1);
        h.set_mode(0o644);
        b.append_data(&mut h, format!("Game/{}", "n".repeat(256)), &b"x"[..]).unwrap();
        refused(run(Kind::TarGz, &gz(&b.into_inner().unwrap())));
    }

    #[test]
    fn hostile_zip_names_are_refused() {
        let long = format!("Game/{}", "n".repeat(256));
        for name in ["../evil", "/etc/evil", "C:/evil", "C:\\evil", "..\\evil", "x:y", "a\0b", "con.txt", "AUX", "Game/name. ", long.as_str()] {
            let bytes = zip_bytes(&[Item::File("Game/ok.txt", b"ok", 0o644), Item::File(name, b"x", 0o644)]);
            refused(run(Kind::Zip, &bytes));
        }
    }

    #[test]
    fn zip_backslash_separators_are_read_as_folders() {
        let bytes = zip_bytes(&[Item::File("Game\\bin\\game.exe", b"x", 0o644)]);
        let r = run(Kind::Zip, &bytes);
        assert_eq!(r.result.unwrap()[0].path, "Game/bin/game.exe");
        assert!(r.dest.join("Game/bin/game.exe").is_file());
    }

    #[test]
    fn case_collisions_are_refused() {
        let bytes = zip_bytes(&[Item::File("Game/A.txt", b"1", 0o644), Item::File("Game/a.txt", b"2", 0o644)]);
        refused(run(Kind::Zip, &bytes));
        let tar = files(&[("game/x.txt", b"1", 0o644), ("Game/X.TXT", b"2", 0o644)]);
        refused(run(Kind::TarGz, &gz(&tar)));
        // A file and a folder with the same name.
        let tar = files(&[("Game/data", b"1", 0o644), ("game/DATA/x", b"2", 0o644)]);
        refused(run(Kind::TarGz, &gz(&tar)));
        // The same file twice.
        let tar = files(&[("Game/x", b"1", 0o644), ("Game/x", b"2", 0o644)]);
        refused(run(Kind::TarGz, &gz(&tar)));
    }

    #[test]
    fn repeated_folders_are_fine() {
        let tar = tar_bytes(&[
            (b"Game/", b"", 0o755, tar::EntryType::Directory),
            (b"Game/f", b"1", 0o644, tar::EntryType::Regular),
            (b"game/", b"", 0o755, tar::EntryType::Directory),
        ]);
        run(Kind::TarGz, &gz(&tar)).result.unwrap();
    }

    // ---- refused entry types ----------------------------------------------------------------

    #[test]
    fn tar_links_devices_and_fifos_are_refused() {
        for kind in [tar::EntryType::Symlink, tar::EntryType::Link, tar::EntryType::Fifo, tar::EntryType::Char, tar::EntryType::Block] {
            let mut h = raw_header(b"Game/thing", 0, 0o777, kind);
            h.set_link_name("../../outside").unwrap();
            h.set_cksum();
            let mut b = tar::Builder::new(Vec::new());
            b.append(&h, &b""[..]).unwrap();
            let tar = b.into_inner().unwrap();
            refused(run(Kind::TarGz, &gz(&tar)));
            refused(run(Kind::TarXz, &xz(&tar)));
        }
        // A GNU sparse entry is refused (the tar crate may already fail on its header).
        let mut b = tar::Builder::new(Vec::new());
        b.append(&raw_header(b"Game/sparse", 0, 0o644, tar::EntryType::GNUSparse), &b""[..]).unwrap();
        let r = run(Kind::TarGz, &gz(&b.into_inner().unwrap()));
        assert!(!r.dest.exists());
        assert!(matches!(r.result, Err(ArchiveError::Unsafe(_)) | Err(ArchiveError::Damaged(_))), "{:?}", r.result);
    }

    #[test]
    fn zip_symlink_is_refused() {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        w.start_file("Game/ok.txt", SimpleFileOptions::default()).unwrap();
        w.write_all(b"ok").unwrap();
        w.add_symlink("Game/link", "../../outside", SimpleFileOptions::default()).unwrap();
        let bytes = w.finish().unwrap().into_inner();
        let msg = refused(run(Kind::Zip, &bytes));
        assert!(msg.contains("symbolic link"), "{msg}");
    }

    /// Offsets of local (PK\3\4) and central (PK\1\2) headers.
    fn zip_headers(bytes: &[u8]) -> (Vec<usize>, Vec<usize>) {
        let find = |sig: &[u8]| bytes.windows(4).enumerate().filter(|(_, w)| *w == sig).map(|(i, _)| i).collect();
        (find(b"PK\x03\x04"), find(b"PK\x01\x02"))
    }

    #[test]
    fn encrypted_zip_is_refused() {
        let mut bytes = zip_bytes(&[Item::File("Game/secret.txt", b"secret data", 0o644)]);
        let (local, central) = zip_headers(&bytes);
        bytes[local[0] + 6] |= 1;
        bytes[central[0] + 8] |= 1;
        let msg = refused(run(Kind::Zip, &bytes));
        assert!(msg.contains("encrypted"), "{msg}");
    }

    #[test]
    fn unsupported_zip_method_is_refused() {
        let mut bytes = zip_bytes(&[Item::File("Game/f.txt", b"data data data", 0o644)]);
        let (local, central) = zip_headers(&bytes);
        bytes[local[0] + 8] = 14; // LZMA
        bytes[central[0] + 10] = 14;
        let msg = refused(run(Kind::Zip, &bytes));
        assert!(msg.contains("compression method"), "{msg}");
    }

    // ---- limits -----------------------------------------------------------------------------

    #[test]
    fn too_many_entries() {
        let limits = Limits { max_entries: 2, ..Limits::default() };
        let bytes = zip_bytes(&[Item::File("a", b"1", 0o644), Item::File("b", b"2", 0o644), Item::File("c", b"3", 0o644)]);
        refused(run_with(Kind::Zip, &bytes, limits, false));
        let tar = files(&[("a", b"1", 0o644), ("b", b"2", 0o644), ("c", b"3", 0o644)]);
        refused(run_with(Kind::TarGz, &gz(&tar), limits, false));
        refused(run_with(Kind::TarXz, &xz(&tar), limits, false));
        let ok = files(&[("a", b"1", 0o644), ("b", b"2", 0o644)]);
        run_with(Kind::TarGz, &gz(&ok), limits, false).result.unwrap();
    }

    #[test]
    fn total_limit() {
        let data = [1u8; 600];
        let bytes = zip_bytes(&[Item::File("a", &data, 0o644), Item::File("b", &data, 0o644)]);
        let limits = Limits { max_ratio: 1000, ..small() };
        refused(run_with(Kind::Zip, &bytes, limits, false));
        let tar = files(&[("a", &data, 0o644), ("b", &data, 0o644)]);
        refused(run_with(Kind::TarGz, &gz(&tar), limits, false));
        refused(run_with(Kind::TarXz, &xz(&tar), limits, false));
        let one = files(&[("a", &data, 0o644)]);
        let big = Limits { max_total: 4000, ..limits };
        run_with(Kind::TarXz, &xz(&one), big, false).result.unwrap();
        run_with(Kind::TarGz, &gz(&one), Limits { max_total: 600, ..limits }, false).result.unwrap();
    }

    #[test]
    fn ratio_bomb_is_refused() {
        let zeros = vec![0u8; 50_000];
        let bytes = zip_bytes(&[Item::File("bomb", &zeros, 0o644)]);
        let limits = Limits { max_entries: 10, max_total: 1 << 30, max_ratio: 10, ratio_after: 1000 };
        let msg = refused(run_with(Kind::Zip, &bytes, limits, false));
        assert!(msg.contains("compressed more than"), "{msg}");
        // Below `ratio_after` the ratio does not matter.
        let limits = Limits { ratio_after: 100_000, ..limits };
        run_with(Kind::Zip, &bytes, limits, false).result.unwrap();
    }

    #[test]
    fn declared_size_lie_is_refused() {
        let data = vec![b'a'; 5000];
        let mut bytes = zip_bytes(&[Item::File("f", &data, 0o644)]);
        let (local, central) = zip_headers(&bytes);
        bytes[local[0] + 22..local[0] + 26].copy_from_slice(&100u32.to_le_bytes());
        bytes[central[0] + 24..central[0] + 28].copy_from_slice(&100u32.to_le_bytes());
        let r = run(Kind::Zip, &bytes);
        assert!(!r.dest.exists());
        assert!(matches!(r.result, Err(ArchiveError::Unsafe(_)) | Err(ArchiveError::Damaged(_))), "{:?}", r.result);
    }

    #[test]
    fn oversized_tar_header_is_refused() {
        // A GNU long name far larger than any real path.
        let mut long = raw_header(b"././@LongLink", 0, 0o644, tar::EntryType::GNULongName);
        let name = vec![b'a'; 2 * HEADER_ALLOWANCE as usize];
        long.set_size(name.len() as u64);
        long.set_cksum();
        let mut b = tar::Builder::new(Vec::new());
        b.append(&long, &name[..]).unwrap();
        b.append(&raw_header(b"x", 1, 0o644, tar::EntryType::Regular), &b"x"[..]).unwrap();
        refused(run(Kind::TarGz, &gz(&b.into_inner().unwrap())));
    }

    /// An xz stream whose LZMA2 chunk headers claim `chunks` x 2 MiB (the data is not valid; the
    /// scan refuses it before anything is decoded).
    fn xz_claiming(chunks: usize) -> Vec<u8> {
        let mut v = vec![0xFD, b'7', b'z', b'X', b'Z', 0x00, 0x00, 0x01, 0, 0, 0, 0];
        v.extend([2, 0x00, 0x21, 0x01, 0x16, 0, 0, 0, 0, 0, 0, 0]);
        for _ in 0..chunks {
            v.extend([0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x5D, 0x00]);
        }
        v.push(0x00);
        v
    }

    #[test]
    fn xz_block_larger_than_memory_limit_is_refused() {
        let chunks = (XZ_BLOCK_LIMIT / (2 * 1024 * 1024)) as usize + 1;
        let limits = Limits { max_total: u64::MAX, ..Limits::default() };
        let msg = refused(run_with(Kind::TarXz, &xz_claiming(chunks), limits, false));
        assert!(msg.contains("xz block"), "{msg}");
        // The same claim against a small total is refused by the total.
        let msg = refused(run_with(Kind::TarXz, &xz_claiming(4), small(), false));
        assert!(msg.contains("more than 1000 bytes"), "{msg}");
    }

    #[test]
    fn trailing_garbage_after_tar_is_refused() {
        let mut tar = files(&[("a", b"1", 0o644)]);
        tar.extend(vec![0x55u8; 2 * TRAILING_ALLOWANCE as usize]);
        damaged_result(run(Kind::TarGz, &gz(&tar)));
    }

    // ---- staging folder, cancel, damage -----------------------------------------------------

    #[test]
    fn existing_dest_is_refused_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("p.zip");
        fs::write(&archive, zip_bytes(&[Item::File("a", b"1", 0o644)])).unwrap();
        let dest = dir.path().join("out");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("keep.txt"), b"mine").unwrap();
        let stop = AtomicBool::new(false);
        let r = extract(&archive, Kind::Zip, &dest, Limits::default(), &mut |_, _| {}, &stop);
        assert!(matches!(r, Err(ArchiveError::Io(ref e)) if e.kind() == io::ErrorKind::AlreadyExists), "{r:?}");
        assert_eq!(fs::read(dest.join("keep.txt")).unwrap(), b"mine");
    }

    #[test]
    fn cancel_removes_dest() {
        let bytes = zip_bytes(&[Item::File("a", b"1", 0o644)]);
        let r = run_with(Kind::Zip, &bytes, Limits::default(), true);
        assert!(matches!(r.result, Err(ArchiveError::Cancelled)));
        assert!(!r.dest.exists());
        let tar = files(&[("a", b"1", 0o644)]);
        for kind in [Kind::TarGz, Kind::TarXz] {
            let r = run_with(kind, &pack(kind, &tar), Limits::default(), true);
            assert!(matches!(r.result, Err(ArchiveError::Cancelled)));
            assert!(!r.dest.exists());
        }
    }

    #[test]
    fn failure_after_files_were_written_removes_dest() {
        let tar = files(&[("Game/a.txt", b"1", 0o644), ("Game/b.txt", b"2", 0o644), ("../evil", b"3", 0o644)]);
        let r = run(Kind::TarGz, &gz(&tar));
        assert!(!r.dest.exists());
        assert!(!r.dest.parent().unwrap().join("evil").exists());
    }

    #[test]
    fn damaged_archives() {
        let bytes = zip_bytes(&[Item::File("Game/a.txt", &[3u8; 10_000], 0o644)]);
        damaged_result(run(Kind::Zip, &bytes[..bytes.len() / 2]));
        damaged_result(run(Kind::Zip, b"not a zip file at all"));

        let data: Vec<u8> = (0..60_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let tar = files(&[("Game/a.bin", &data, 0o644)]);
        let gz_bytes = gz(&tar);
        damaged_result(run(Kind::TarGz, &gz_bytes[..gz_bytes.len() / 2]));
        damaged_result(run(Kind::TarGz, b"not gzip"));
        let xz_bytes = xz(&tar);
        damaged_result(run(Kind::TarXz, &xz_bytes[..xz_bytes.len() / 2]));
        damaged_result(run(Kind::TarXz, &xz_bytes[..xz_bytes.len() - 4]));
        damaged_result(run(Kind::TarXz, b"not xz"));
        // A broken xz footer is found by the decoder after the tar end was read: the files were
        // already written, and are removed.
        let mut bad = xz_bytes.clone();
        let footer_crc = bad.len() - 12;
        bad[footer_crc] ^= 0xFF;
        damaged_result(run(Kind::TarXz, &bad));
        // A broken block header checksum.
        let mut bad = xz_bytes.clone();
        bad[14] ^= 0xFF;
        let r = run(Kind::TarXz, &bad);
        assert!(!r.dest.exists());
        assert!(r.result.is_err());
        // A tar header with a wrong checksum.
        let mut tar_bad = tar.clone();
        tar_bad[0] ^= 0x01;
        damaged_result(run(Kind::TarGz, &gz(&tar_bad)));
    }

    // ---- package_root -----------------------------------------------------------------------

    #[test]
    fn package_root_cases() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path();
        // Nothing there.
        assert_eq!(package_root(staged, "game.exe"), None);
        // One top-level folder that holds the program, plus a __MACOSX folder.
        fs::create_dir_all(staged.join("Game-1.2/data")).unwrap();
        fs::write(staged.join("Game-1.2/game.exe"), b"x").unwrap();
        fs::create_dir(staged.join("__MACOSX")).unwrap();
        assert_eq!(package_root(staged, "game.exe"), Some(staged.join("Game-1.2")));
        assert_eq!(package_root(staged, "other.exe"), None);
        // A folder with the program's name is not the program.
        assert_eq!(package_root(staged, "data"), None);
        // Two top-level folders: no guess.
        fs::create_dir(staged.join("Extra")).unwrap();
        assert_eq!(package_root(staged, "game.exe"), None);
        // The program directly in the staging folder wins.
        fs::write(staged.join("game.exe"), b"x").unwrap();
        assert_eq!(package_root(staged, "game.exe"), Some(staged.to_path_buf()));
        assert_eq!(package_root(staged, ""), None);
    }

    #[cfg(windows)]
    #[test]
    fn package_root_ignores_case_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Game")).unwrap();
        fs::write(dir.path().join("Game/Game.EXE"), b"x").unwrap();
        assert_eq!(package_root(dir.path(), "game.exe"), Some(dir.path().join("Game")));
    }

    #[cfg(unix)]
    #[test]
    fn package_root_is_exact_on_unix() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Game.bin"), b"x").unwrap();
        assert_eq!(package_root(dir.path(), "game.bin"), None);
        assert_eq!(package_root(dir.path(), "Game.bin"), Some(dir.path().to_path_buf()));
    }
}
