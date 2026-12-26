//! Listing the mods of a kind (design "What a mod is"). Read-only.
//!
//! `<kind folder>` is listed one level deep:
//! - a folder (when `entries` has `"folder"`): one mod, named by the folder;
//! - a `.zip` file (when `entries` has `"zip"`, extension compared ignoring ASCII case): one mod,
//!   named by the file name without `.zip`;
//! - a file whose extension is in `extensions` (when `entries` has `"file"`, compared ignoring
//!   ASCII case): one mod, named by the file name with its extension.
//!
//! Ignored and never touched: names in `skip` (ignoring case), names starting with `.` (this
//! includes Recomp Hub's own `.recomp-hub-adding-*` folders), names that are not valid Unicode,
//! other files. Links and junctions whose name would make them a mod are listed with
//! [`crate::ModState::SkippedLink`] and never followed (only their target's type is looked at, to
//! know whether the name means a folder or a file mod). For `toggle = "move"`, the kind's disabled
//! store is listed the same way with [`crate::Place::Disabled`] and `enabled = false`; a name
//! present in both places gives two entries, both [`crate::ModState::InBothPlaces`].
//! On Windows, a name ending in a dot or a space is listed with [`crate::ModState::BadName`]
//! (Windows would open another entry under the plain path): it is counted through its `\\?\`
//! path, or not at all, never through the plain path, and it is nobody's "in both places" twin.
//! A missing kind folder is an empty list, not an error.
//!
//! Sorted by the game's order ([`crate::conflicts::game_order`]), active before disabled for
//! equal names.

use crate::check::Limits;
use crate::conflicts::game_order;
use crate::{Kind, Mod, ModError, ModState, Place, Source};
use hub_manifest::{EntryKind, ModKind, Toggle};
use std::path::{Path, PathBuf};

/// Files and bytes below a path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    /// Regular files.
    pub files: u64,
    /// Sum of their sizes.
    pub size: u64,
    /// Folders below the root (not counting the root).
    pub folders: u64,
    /// False when counting stopped at `max_entries` or `max_depth` (then the numbers are lower
    /// bounds), met a link (links are never followed and not counted), or could not read a
    /// sub-folder.
    pub complete: bool,
}

/// Walks the folder `root` without following links, within `limits`, calling `file` with the
/// path relative to `root` and the metadata of each regular file. Returns false when something
/// was left out (a limit, a link, an unreadable sub-folder, an entry that is neither a file nor a
/// folder), true when everything was seen. Only reading `root` itself is an error.
///
/// Depth: entries directly in `root` are at depth 1; a folder whose entries would lie deeper than
/// `limits.max_depth` is not entered. Every entry seen (file, folder or link) counts towards
/// `limits.max_entries`.
pub(crate) fn walk(
    root: &Path,
    limits: Limits,
    mut file: impl FnMut(&Path, &std::fs::Metadata),
) -> std::io::Result<(bool, u64)> {
    let mut complete = true;
    let mut entries: u64 = 0;
    let mut folders: u64 = 0;
    let mut stack: Vec<(PathBuf, PathBuf, u32)> = vec![(root.to_path_buf(), PathBuf::new(), 1)];
    let mut first = true;
    while let Some((dir, relative, depth)) = stack.pop() {
        let read = match std::fs::read_dir(&dir) {
            Ok(read) => read,
            Err(e) if first => return Err(e),
            Err(_) => {
                complete = false;
                continue;
            }
        };
        first = false;
        for entry in read {
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            entries += 1;
            if entries > limits.max_entries {
                return Ok((false, folders));
            }
            let Ok(kind) = entry.file_type() else {
                complete = false;
                continue;
            };
            let child = relative.join(entry.file_name());
            if kind.is_symlink() {
                complete = false;
            } else if kind.is_dir() {
                folders += 1;
                if depth < limits.max_depth {
                    stack.push((entry.path(), child, depth + 1));
                } else {
                    complete = false;
                }
            } else if kind.is_file() {
                match entry.metadata() {
                    Ok(meta) => file(&child, &meta),
                    Err(_) => complete = false,
                }
            } else {
                complete = false;
            }
        }
    }
    Ok((complete, folders))
}

/// Counts a file or folder without following links, within `limits`. A file counts as 1. A link
/// gives an empty, incomplete count.
pub fn count(path: &Path, limits: Limits) -> std::io::Result<Count> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Ok(Count { complete: false, ..Count::default() });
    }
    if meta.is_file() {
        return Ok(Count { files: 1, size: meta.len(), folders: 0, complete: true });
    }
    if !meta.is_dir() {
        return Ok(Count { complete: false, ..Count::default() });
    }
    let mut count = Count::default();
    let (complete, folders) = walk(path, limits, |_, meta| {
        count.files += 1;
        count.size += meta.len();
    })?;
    count.folders = folders;
    count.complete = complete;
    Ok(count)
}

/// `name` ends with `suffix` (ASCII case ignored) and has something before it.
fn has_suffix(name: &str, suffix: &str) -> bool {
    name.len() > suffix.len()
        && name.is_char_boundary(name.len() - suffix.len())
        && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// What a directory entry of a kind folder is as a mod, from its name and its (not followed)
/// file type: `Some((source, mod name))`, or `None` when it is not a mod (skip list, hidden,
/// wrong extension, kind does not accept it). Links are the caller's concern.
pub fn entry_source(kind: &ModKind, file_name: &str, is_dir: bool) -> Option<(Source, String)> {
    if file_name.is_empty() || file_name.starts_with('.') {
        return None;
    }
    if kind.skip.iter().any(|s| crate::same_name(s, file_name)) {
        return None;
    }
    let accepts = |e: EntryKind| kind.entries.contains(&e);
    if is_dir {
        return accepts(EntryKind::Folder).then(|| (Source::Folder, file_name.to_string()));
    }
    if accepts(EntryKind::Zip) && has_suffix(file_name, ".zip") {
        return Some((Source::Zip, file_name[..file_name.len() - 4].to_string()));
    }
    if accepts(EntryKind::File) && kind.extensions.iter().any(|ext| has_suffix(file_name, ext)) {
        return Some((Source::File, file_name.to_string()));
    }
    None
}

/// A directory entry that is a mod by its name and type.
struct Raw {
    name: String,
    source: Source,
    path: PathBuf,
    link: bool,
}

/// The entries of `dir` that are mods of `kind` (links included, marked). A missing folder is
/// empty.
fn raw_entries(kind: &ModKind, dir: &Path) -> Result<Vec<Raw>, ModError> {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in read {
        let entry = entry?;
        let Ok(file_name) = entry.file_name().into_string() else { continue };
        let file_type = entry.file_type()?;
        let path = entry.path();
        let (is_dir, link) = if file_type.is_symlink() {
            // Only the target's type, to know what the name means; never entered.
            let target = if bad_name_reason(&path).is_some() { verbatim(&path) } else { Some(path.clone()) };
            (target.is_some_and(|t| std::fs::metadata(t).is_ok_and(|m| m.is_dir())), true)
        } else if file_type.is_dir() {
            (true, false)
        } else if file_type.is_file() {
            (false, false)
        } else {
            continue;
        };
        if let Some((source, name)) = entry_source(kind, &file_name, is_dir) {
            out.push(Raw { name, source, path, link });
        }
    }
    Ok(out)
}

/// The ini file's bytes for `toggle = "ini"` kinds (`None` for others); a missing file is empty.
fn ini_text(kind: &Kind) -> Result<Option<Vec<u8>>, ModError> {
    if kind.def.toggle != Toggle::Ini {
        return Ok(None);
    }
    let path = kind.ini_file.as_ref().ok_or(ModError::NotConfigured)?;
    match std::fs::read(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Some(Vec::new())),
        Err(e) => Err(e.into()),
    }
}

/// The `\\?\` form of `path`, whose last part Windows then takes as written (a plain path ending
/// in a dot or a space opens another entry). Only the parent is made absolute: making the whole
/// path absolute would drop the trailing dot or space. `None` when there is no such form (device
/// paths, names that are not Unicode).
#[cfg(windows)]
fn verbatim(path: &Path) -> Option<PathBuf> {
    let (parent, name) = (path.parent()?, path.file_name()?);
    let parent = std::path::absolute(parent).ok()?;
    let text = parent.to_str()?;
    let base = if text.starts_with(r"\\?\") {
        parent.clone()
    } else if text.starts_with(r"\\.\") {
        return None;
    } else if let Some(unc) = text.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{unc}"))
    } else {
        PathBuf::from(format!(r"\\?\{text}"))
    };
    Some(base.join(name))
}

#[cfg(not(windows))]
fn verbatim(path: &Path) -> Option<PathBuf> {
    Some(path.to_path_buf())
}

/// Whether a listed entry's file name is one Windows opens as another name
/// ([`crate::check::windows_name_problem`]).
fn bad_name_reason(path: &Path) -> Option<&'static str> {
    path.file_name().and_then(|n| n.to_str()).and_then(crate::check::windows_name_problem)
}

fn make_mod(kind: &Kind, raw: Raw, place: Place, ini: Option<&[u8]>) -> Result<Mod, ModError> {
    let bad_name = bad_name_reason(&raw.path);
    // A name Windows would open as another entry is read through its `\\?\` form, or not at
    // all: never through the plain path, which shows another mod's files.
    let read_path = if bad_name.is_some() { verbatim(&raw.path) } else { Some(raw.path.clone()) };
    let modified = read_path
        .as_deref()
        .ok_or_else(|| std::io::Error::other("no \\\\?\\ form"))
        .and_then(std::fs::symlink_metadata)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let mut m = Mod {
        kind: kind.id().to_string(),
        name: raw.name,
        source: raw.source,
        place,
        path: raw.path,
        size: 0,
        files: 0,
        count_complete: false,
        modified,
        enabled: false,
        other_ini_lines: 0,
        state: ModState::Ok,
    };
    if raw.link {
        m.state = ModState::SkippedLink;
        return Ok(m);
    }
    if let Some(reason) = bad_name {
        m.state = ModState::BadName { reason: reason.to_string() };
    }
    match &read_path {
        Some(path) => {
            let count = count(path, Limits::default())?;
            m.size = count.size;
            m.files = count.files;
            m.count_complete = count.complete;
        }
        None => m.count_complete = false,
    }
    m.enabled = match (kind.def.toggle, place) {
        (_, Place::Disabled) => false,
        (Toggle::Ini, Place::Active) => {
            let toggle = kind.def.ini.as_ref().ok_or(ModError::NotConfigured)?;
            let info = crate::ini::section(ini.unwrap_or_default(), &m.name, &toggle.key);
            m.other_ini_lines = info.other_lines;
            info.is_on(toggle)
        }
        (Toggle::Move | Toggle::None, Place::Active) => true,
    };
    Ok(m)
}

/// All mods of `kind` (rules above), each with size/files counted with [`Limits::default`],
/// `modified`, and enabled state from the ini file (`toggle = "ini"`, also filling
/// `other_ini_lines`), the place (`toggle = "move"`) or always on (`toggle = "none"`).
/// An unreadable ini file is an error (the state would be a guess).
pub fn list(kind: &Kind) -> Result<Vec<Mod>, ModError> {
    let ini = ini_text(kind)?;
    let active = raw_entries(&kind.def, &kind.folder)?;
    let disabled = if kind.def.toggle == Toggle::Move { raw_entries(&kind.def, &kind.disabled_dir)? } else { Vec::new() };
    let mut mods = Vec::with_capacity(active.len() + disabled.len());
    for raw in active {
        mods.push(make_mod(kind, raw, Place::Active, ini.as_deref())?);
    }
    for raw in disabled {
        mods.push(make_mod(kind, raw, Place::Disabled, ini.as_deref())?);
    }
    // Links and names Windows opens as another entry are never anyone's twin.
    let real = |m: &Mod| m.state == ModState::Ok;
    let twins: Vec<bool> = mods
        .iter()
        .map(|m| real(m) && mods.iter().any(|o| real(o) && o.place != m.place && crate::same_name(&o.name, &m.name)))
        .collect();
    for (m, twin) in mods.iter_mut().zip(twins) {
        if twin {
            m.state = ModState::InBothPlaces;
        }
    }
    mods.sort_by(|a, b| game_order(&a.name, &b.name).then_with(|| (a.place == Place::Disabled).cmp(&(b.place == Place::Disabled))));
    Ok(mods)
}

/// The mod called `name` (compared with [`crate::same_name`], an exact match preferred) in
/// `place`, if any. Links are never returned. `Place::Disabled` finds nothing for kinds that are
/// not `toggle = "move"`.
pub fn find(kind: &Kind, name: &str, place: Place) -> Result<Option<Mod>, ModError> {
    let move_kind = kind.def.toggle == Toggle::Move;
    let dir = match place {
        Place::Active => &kind.folder,
        Place::Disabled if move_kind => &kind.disabled_dir,
        Place::Disabled => return Ok(None),
    };
    let mut raws: Vec<Raw> = raw_entries(&kind.def, dir)?.into_iter().filter(|r| !r.link && crate::same_name(&r.name, name)).collect();
    let Some(index) = raws.iter().position(|r| r.name == name).or(if raws.is_empty() { None } else { Some(0) }) else {
        return Ok(None);
    };
    let raw = raws.swap_remove(index);
    let ini = ini_text(kind)?;
    let mut m = make_mod(kind, raw, place, ini.as_deref())?;
    if move_kind && m.state == ModState::Ok {
        let other = match place {
            Place::Active => &kind.disabled_dir,
            Place::Disabled => &kind.folder,
        };
        if raw_entries(&kind.def, other)?
            .iter()
            .any(|r| !r.link && bad_name_reason(&r.path).is_none() && crate::same_name(&r.name, &m.name))
        {
            m.state = ModState::InBothPlaces;
        }
    }
    Ok(Some(m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_manifest::{IniToggle, ModOrder};

    fn def(toggle: Toggle, entries: Vec<EntryKind>, extensions: &[&str], skip: &[&str]) -> ModKind {
        ModKind {
            id: "k".into(),
            label: "K".into(),
            description: String::new(),
            folder: "k".into(),
            entries,
            extensions: extensions.iter().map(|s| s.to_string()).collect(),
            order: ModOrder::Alphabetical,
            conflicts: false,
            switch: None,
            ini: (toggle == Toggle::Ini).then(|| IniToggle {
                file: "mods.ini".into(),
                key: "enabled".into(),
                on: "true".into(),
                off: "false".into(),
            }),
            toggle,
            skip: skip.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn kind(dir: &Path, def: ModKind) -> Kind {
        Kind {
            mods_dir: dir.join("mods"),
            folder: dir.join("mods").join(&def.folder),
            ini_file: def.ini.as_ref().map(|i| dir.join("mods").join(&i.file)),
            store_dir: dir.join("hub/mods"),
            disabled_dir: dir.join("hub/mods/disabled").join(&def.id),
            def,
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A directory link (junction on Windows, symlink elsewhere); false when this system does not
    /// let the test create one.
    fn dir_link(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
                && link.exists()
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    #[cfg(unix)]
    fn file_link(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    fn file_link(target: &Path, link: &Path) -> bool {
        // Needs developer mode or admin rights; skipped otherwise.
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }

    #[test]
    fn entry_source_rules() {
        let d = def(Toggle::None, vec![EntryKind::Folder, EntryKind::Zip, EntryKind::File], &[".dds", ".tex.bin"], &["Cache", "readme.txt"]);
        assert_eq!(entry_source(&d, "My Mod", true), Some((Source::Folder, "My Mod".into())));
        assert_eq!(entry_source(&d, "pack.ZIP", false), Some((Source::Zip, "pack".into())));
        assert_eq!(entry_source(&d, "a.b.zip", false), Some((Source::Zip, "a.b".into())));
        assert_eq!(entry_source(&d, "Stone.DDS", false), Some((Source::File, "Stone.DDS".into())));
        assert_eq!(entry_source(&d, "x.tex.bin", false), Some((Source::File, "x.tex.bin".into())));
        assert_eq!(entry_source(&d, "x.bin", false), None);
        assert_eq!(entry_source(&d, ".zip", false), None);
        assert_eq!(entry_source(&d, ".hidden", true), None);
        assert_eq!(entry_source(&d, ".recomp-hub-adding-x", true), None);
        assert_eq!(entry_source(&d, "cache", true), None);
        assert_eq!(entry_source(&d, "README.TXT", false), None);
        assert_eq!(entry_source(&d, "ünï.dds", false), Some((Source::File, "ünï.dds".into())));
        let folders_only = def(Toggle::None, vec![EntryKind::Folder], &[], &[]);
        assert_eq!(entry_source(&folders_only, "pack.zip", false), None);
        let zips_only = def(Toggle::None, vec![EntryKind::Zip], &[], &[]);
        assert_eq!(entry_source(&zips_only, "folder", true), None);
    }

    #[test]
    fn count_respects_limits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("m");
        write(&root.join("a.bin"), b"12345");
        write(&root.join("sub/b.bin"), b"123");
        write(&root.join("sub/deeper/c.bin"), b"1");
        let all = count(&root, Limits::default()).unwrap();
        assert_eq!(all, Count { files: 3, size: 9, folders: 2, complete: true });
        assert_eq!(count(&root.join("a.bin"), Limits::default()).unwrap(), Count { files: 1, size: 5, folders: 0, complete: true });
        let shallow = count(&root, Limits { max_depth: 1, ..Limits::default() }).unwrap();
        assert_eq!((shallow.files, shallow.folders, shallow.complete), (1, 1, false));
        let few = count(&root, Limits { max_entries: 2, ..Limits::default() }).unwrap();
        assert!(!few.complete);
        assert!(few.files + few.folders <= 2);
        assert!(count(&dir.path().join("missing"), Limits::default()).is_err());
    }

    #[test]
    fn list_ini_kind_reads_the_games_state() {
        let dir = tempfile::tempdir().unwrap();
        let k = kind(dir.path(), def(Toggle::Ini, vec![EntryKind::Folder, EntryKind::Zip], &[], &["cache"]));
        write(&k.folder.join("b mod/data/x.bin"), b"abc");
        write(&k.folder.join("A.zip"), b"zipbytes");
        write(&k.folder.join("cache/x"), b"");
        write(&k.folder.join(".recomp-hub-adding-new/x"), b"");
        write(&k.folder.join("notes.txt"), b"");
        write(&k.mods_dir.join("mods.ini"), b"[b mod]\r\nenabled = false\r\npart |data = true\r\n[A]\r\nenabled = TRUE\r\n");
        let mods = list(&k).unwrap();
        let names: Vec<&str> = mods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["A", "b mod"]);
        assert_eq!((mods[0].source, mods[0].enabled, mods[0].size, mods[0].files), (Source::Zip, true, 8, 1));
        assert_eq!((mods[1].source, mods[1].enabled, mods[1].size, mods[1].files), (Source::Folder, false, 3, 1));
        assert_eq!(mods[1].other_ini_lines, 1);
        assert!(mods.iter().all(|m| m.place == Place::Active && m.state == ModState::Ok && m.count_complete && m.modified.is_some()));

        // No ini file: everything on.
        std::fs::remove_file(k.mods_dir.join("mods.ini")).unwrap();
        assert!(list(&k).unwrap().iter().all(|m| m.enabled));
        // Unreadable ini (a folder in its place): an error, not a guess.
        std::fs::create_dir_all(k.mods_dir.join("mods.ini")).unwrap();
        assert!(list(&k).is_err());
    }

    #[test]
    fn missing_folder_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let k = kind(dir.path(), def(Toggle::Move, vec![EntryKind::Folder], &[], &[]));
        assert!(list(&k).unwrap().is_empty());
        assert!(find(&k, "x", Place::Active).unwrap().is_none());
    }

    #[test]
    fn move_kind_lists_both_places() {
        let dir = tempfile::tempdir().unwrap();
        let k = kind(dir.path(), def(Toggle::Move, vec![EntryKind::Folder, EntryKind::File], &[".dds"], &[]));
        write(&k.folder.join("HD/a.dds"), b"1");
        write(&k.folder.join("one.dds"), b"22");
        write(&k.disabled_dir.join("off/a.dds"), b"1");
        write(&k.disabled_dir.join("hd/b.dds"), b"1");
        let mods = list(&k).unwrap();
        let view: Vec<(&str, Place, bool, &ModState)> = mods.iter().map(|m| (m.name.as_str(), m.place, m.enabled, &m.state)).collect();
        assert_eq!(
            view,
            [
                ("HD", Place::Active, true, &ModState::InBothPlaces),
                ("hd", Place::Disabled, false, &ModState::InBothPlaces),
                ("off", Place::Disabled, false, &ModState::Ok),
                ("one.dds", Place::Active, true, &ModState::Ok),
            ]
        );
        let found = find(&k, "Off", Place::Disabled).unwrap().unwrap();
        assert_eq!((found.name.as_str(), found.enabled, found.state), ("off", false, ModState::Ok));
        assert_eq!(find(&k, "hd", Place::Active).unwrap().unwrap().state, ModState::InBothPlaces);
        assert!(find(&k, "off", Place::Active).unwrap().is_none());
        // Non-move kinds have no disabled place.
        let none = kind(dir.path(), def(Toggle::None, vec![EntryKind::Folder], &[], &[]));
        assert!(find(&none, "off", Place::Disabled).unwrap().is_none());
    }

    #[test]
    fn links_are_listed_as_skipped_and_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let k = kind(dir.path(), def(Toggle::None, vec![EntryKind::Folder, EntryKind::File], &[".dds"], &[]));
        let outside = dir.path().join("outside");
        write(&outside.join("big.bin"), &[0u8; 100]);
        write(&k.folder.join("real/x.bin"), b"1");
        // A link inside a real mod is neither followed nor counted.
        let inner = dir_link(&outside, &k.folder.join("real/inner"));
        if !dir_link(&outside, &k.folder.join("linked")) {
            eprintln!("skipped: this system did not let the test create a directory link");
            return;
        }
        let mods = list(&k).unwrap();
        let linked = mods.iter().find(|m| m.name == "linked").unwrap();
        assert_eq!(linked.state, ModState::SkippedLink);
        assert_eq!((linked.size, linked.files, linked.enabled), (0, 0, false));
        let real = mods.iter().find(|m| m.name == "real").unwrap();
        assert_eq!((real.files, real.size), (1, 1));
        if inner {
            assert!(!real.count_complete);
        }
        assert!(find(&k, "linked", Place::Active).unwrap().is_none());
        let c = count(&k.folder.join("linked"), Limits::default()).unwrap();
        assert_eq!(c, Count { complete: false, ..Count::default() });
        // A file link with a mod's extension.
        write(&outside.join("t.dds"), b"123");
        if file_link(&outside.join("t.dds"), &k.folder.join("t.dds")) {
            let mods = list(&k).unwrap();
            assert_eq!(mods.iter().find(|m| m.name == "t.dds").unwrap().state, ModState::SkippedLink);
        }
        assert!(outside.join("big.bin").exists());
    }

    /// Windows opens `Foo.` as `Foo`: the listing must not show Foo's files for `Foo.`, and marks
    /// it as a name that cannot be changed.
    #[cfg(windows)]
    #[test]
    fn a_name_ending_in_a_dot_or_space_is_counted_as_itself_and_marked() {
        let dir = tempfile::tempdir().unwrap();
        let k = kind(dir.path(), def(Toggle::Move, vec![EntryKind::Folder], &[], &[]));
        write(&k.folder.join("Foo/a.bin"), b"real");
        let verbatim = |name: &str| PathBuf::from(format!(r"\\?\{}", k.folder.join(name).display()));
        for name in ["Foo.", "Foo "] {
            std::fs::create_dir(verbatim(name)).unwrap();
            std::fs::write(verbatim(name).join("b.bin"), b"xy").unwrap();
            std::fs::write(verbatim(name).join("c.bin"), b"z").unwrap();
        }
        let mods = list(&k).unwrap();
        let foo = mods.iter().find(|m| m.name == "Foo").unwrap();
        assert_eq!((foo.files, foo.size, &foo.state), (1, 4, &ModState::Ok));
        for name in ["Foo.", "Foo "] {
            let m = mods.iter().find(|m| m.name == name).unwrap();
            assert!(matches!(&m.state, ModState::BadName { reason } if reason.contains("dot or a space")), "{name}: {:?}", m.state);
            assert_eq!((m.files, m.size), (2, 3), "{name}");
            let found = find(&k, name, Place::Active).unwrap().unwrap();
            assert!(matches!(found.state, ModState::BadName { .. }));
            assert_eq!((found.files, found.size), (2, 3));
        }
        // A disabled "foo" is the twin of "Foo" only, not of the bad names.
        write(&k.disabled_dir.join("foo/a.bin"), b"1");
        let mods = list(&k).unwrap();
        assert_eq!(mods.iter().filter(|m| m.state == ModState::InBothPlaces).count(), 2);
        for name in ["Foo.", "Foo "] {
            std::fs::remove_dir_all(verbatim(name)).unwrap();
        }
    }

    /// Elsewhere such names are ordinary.
    #[cfg(unix)]
    #[test]
    fn a_name_ending_in_a_dot_is_ordinary_outside_windows() {
        let dir = tempfile::tempdir().unwrap();
        let k = kind(dir.path(), def(Toggle::None, vec![EntryKind::Folder], &[], &[]));
        write(&k.folder.join("Foo/a.bin"), b"real");
        write(&k.folder.join("Foo./b.bin"), b"xy");
        let mods = list(&k).unwrap();
        let m = mods.iter().find(|m| m.name == "Foo.").unwrap();
        assert_eq!((m.files, m.size, &m.state), (1, 2, &ModState::Ok));
    }

    #[test]
    fn list_is_in_game_order() {
        let dir = tempfile::tempdir().unwrap();
        let k = kind(dir.path(), def(Toggle::None, vec![EntryKind::Folder], &[], &[]));
        for name in ["beta", "Zeta", "10 x", "2 x", "alpha"] {
            std::fs::create_dir_all(k.folder.join(name)).unwrap();
        }
        let names: Vec<String> = list(&k).unwrap().into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["10 x", "2 x", "Zeta", "alpha", "beta"]);
    }
}
