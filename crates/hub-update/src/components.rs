//! Optional components (`[[components]]`, docs/MANIFEST.md "Components"): pinned downloads
//! placed in a folder of their own. Recomp Hub downloads, checks, places and removes them; it
//! never runs one.
//!
//! Install (also update and repair): the folder may hold only files Recomp Hub placed for this
//! component (none of the player's); the download must have the manifest's size and SHA-256;
//! an archive is unpacked with the update limits into `.<folder>.recomp-hub-new` next to the
//! folder (same drive), which must contain the licence file. Then the old folder is renamed to
//! `.<folder>.recomp-hub-old`, the new one into place, and the old one removed. After a crash
//! between those renames, [`recover`] puts the old folder back (or finishes the swap).
//!
//! Remove deletes only the files Recomp Hub placed that are unchanged; changed or added files
//! stay, and are listed.

use crate::archive::{self, Kind, Limits};
use crate::download::{self, SPACE_MARGIN};
use crate::github::{Asset, GitHub};
use crate::UpdateError;
use hub_core::state::{ComponentRecord, PlacedFile};
use hub_core::GameContext;
use hub_manifest::Component;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// What a component looks like on disk (quick: sizes, nothing is read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not installed, and its folder is empty or missing.
    NotInstalled,
    Installed,
    /// Installed from another download than the manifest names now.
    UpdateAvailable,
    /// Installed, but a file is missing or has another size, or an install was interrupted.
    Damaged(String),
    /// Not installed by Recomp Hub, but its folder holds files: they are left alone.
    Blocked(String),
}

/// The folder of `component`, inside the game's folder or its data folder.
pub fn folder(ctx: &GameContext, component: &Component) -> Result<PathBuf, UpdateError> {
    let path = ctx.resolve_path(&component.folder).map_err(|e| UpdateError::Io(e.to_string()))?;
    // A link on the way could lead out of the game's folders: the nearest existing folder must
    // lie inside one of them, as the file system sees it.
    let mut probe = path.as_path();
    while fs::symlink_metadata(probe).is_err() {
        probe = probe.parent().ok_or_else(|| UpdateError::Io(format!("{} cannot be used", path.display())))?;
    }
    let real = fs::canonicalize(probe)?;
    let bases = [Some(ctx.game_dir.clone()), ctx.data_dir().ok()];
    let inside = bases.iter().flatten().filter_map(|b| fs::canonicalize(b).ok()).any(|b| real.starts_with(&b));
    if !inside || fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(UpdateError::Io(format!("{} leads out of the game's folders", path.display())));
    }
    Ok(path)
}

fn sibling(folder: &Path, suffix: &str) -> PathBuf {
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    folder.with_file_name(format!(".{name}.recomp-hub-{suffix}"))
}

/// The quick look at a component, for the list.
pub fn status(ctx: &GameContext, component: &Component, record: Option<&ComponentRecord>) -> Status {
    let dir = match folder(ctx, component) {
        Ok(d) => d,
        Err(e) => return Status::Blocked(e.to_string()),
    };
    let Some(record) = record else {
        return match foreign_files(&dir, None) {
            Ok(files) if files.is_empty() => Status::NotInstalled,
            Ok(files) => Status::Blocked(format!("{} holds files Recomp Hub did not place ({})", dir.display(), shown(&files))),
            Err(e) => Status::Blocked(e.to_string()),
        };
    };
    if !dir.is_dir() || sibling(&dir, "old").exists() {
        return Status::Damaged("the last install did not finish".into());
    }
    for (rel, placed) in &record.files {
        match fs::symlink_metadata(dir.join(rel)) {
            Ok(m) if m.is_file() && m.len() == placed.size => {}
            Ok(_) => return Status::Damaged(format!("{rel} was changed")),
            Err(_) => return Status::Damaged(format!("{rel} is missing")),
        }
    }
    if !record.sha256.eq_ignore_ascii_case(&component.sha256) {
        return Status::UpdateAvailable;
    }
    Status::Installed
}

/// Reads every placed file: the ones missing or changed (relative paths). Empty when all match.
pub fn check(ctx: &GameContext, component: &Component, record: &ComponentRecord) -> Result<Vec<String>, UpdateError> {
    let dir = folder(ctx, component)?;
    let mut bad = Vec::new();
    for (rel, placed) in &record.files {
        let path = dir.join(rel);
        let same = path.is_file() && download::sha256_file(&path).is_ok_and(|sha| sha.eq_ignore_ascii_case(&placed.sha256));
        if !same {
            bad.push(rel.clone());
        }
    }
    Ok(bad)
}

/// Files in `dir` (relative, `/`) that `record` does not list. A link or anything that is not a
/// file or folder counts as foreign.
fn foreign_files(dir: &Path, record: Option<&ComponentRecord>) -> Result<Vec<String>, UpdateError> {
    fn walk(dir: &Path, prefix: &str, record: Option<&ComponentRecord>, out: &mut Vec<String>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let rel = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(&entry.path(), &format!("{rel}/"), record, out)?;
            } else if !kind.is_file() || !record.is_some_and(|r| r.files.contains_key(&rel)) {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    match fs::symlink_metadata(dir) {
        Err(_) => return Ok(out),
        Ok(m) if !m.is_dir() => return Ok(vec![dir.display().to_string()]),
        Ok(_) => walk(dir, "", record, &mut out)?,
    }
    out.sort();
    Ok(out)
}

fn shown(files: &[String]) -> String {
    let mut text = files.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > 3 {
        text.push_str(&format!(" and {} more", files.len() - 3));
    }
    text
}

/// Finishes or undoes a swap that a crash interrupted, and removes a leftover staging folder.
pub fn recover(ctx: &GameContext, component: &Component) -> Result<(), UpdateError> {
    let dir = folder(ctx, component)?;
    let (new, old) = (sibling(&dir, "new"), sibling(&dir, "old"));
    if old.exists() {
        if dir.exists() {
            fs::remove_dir_all(&old)?;
        } else {
            fs::rename(&old, &dir)?;
        }
    }
    if new.exists() {
        fs::remove_dir_all(&new)?;
    }
    Ok(())
}

/// The download's file name: from the GitHub address, or (tests only) the last part of a
/// local one.
fn file_name<'a>(github: &GitHub, component: &'a Component) -> Option<&'a str> {
    hub_manifest::component_file_name(&component.url).or_else(|| {
        github.is_test().then(|| component.url.rsplit('/').next()).flatten().filter(|n| !n.is_empty())
    })
}

/// Downloads, checks and places `component` (install, update and repair). `work_dir` holds the
/// download (`<hub>/games/<id>/downloads`). Returns the new record; on error the folder is as it
/// was.
pub fn install(
    ctx: &GameContext,
    github: &GitHub,
    component: &Component,
    record: Option<&ComponentRecord>,
    work_dir: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<ComponentRecord, UpdateError> {
    recover(ctx, component)?;
    let dir = folder(ctx, component)?;
    let foreign = foreign_files(&dir, record)?;
    if !foreign.is_empty() {
        return Err(UpdateError::Io(format!(
            "{} holds files Recomp Hub did not place ({}). Move them away first; nothing was changed.",
            dir.display(),
            shown(&foreign)
        )));
    }
    let name = file_name(github, component).ok_or_else(|| UpdateError::BadResponse(format!("{} is not a download address", component.url)))?;
    let downloads = work_dir.join("components").join(&component.id);
    download::check_space(&downloads, component.size.saturating_add(SPACE_MARGIN))?;
    download::check_space(&dir, download::space_needed(component.size))?;
    let asset = Asset { name: name.to_string(), size: component.size, url: component.url.clone(), sha256: Some(component.sha256.to_ascii_lowercase()) };
    let file = download::fetch(github, &asset, &downloads, on_progress, cancel)?;

    let new = sibling(&dir, "new");
    let files = match unpack(&file, name, &new, cancel) {
        Ok(files) => files,
        Err(e) => {
            let _ = fs::remove_dir_all(&new);
            return Err(e);
        }
    };
    if !new.join(&component.license).is_file() {
        let _ = fs::remove_dir_all(&new);
        return Err(UpdateError::Archive(format!("the download has no licence file {}", component.license)));
    }
    swap(&dir, &new)?;
    let _ = fs::remove_file(&file);
    Ok(ComponentRecord { sha256: component.sha256.to_ascii_lowercase(), files })
}

/// Unpacks (or copies) the download into `new`, which must not exist yet.
fn unpack(file: &Path, name: &str, new: &Path, cancel: &AtomicBool) -> Result<BTreeMap<String, PlacedFile>, UpdateError> {
    let entries = match Kind::from_name(name) {
        Some(kind) => archive::extract(file, kind, new, Limits::default(), &mut |_, _| {}, cancel).map_err(|e| match e {
            archive::ArchiveError::Cancelled => UpdateError::Cancelled,
            e => UpdateError::Archive(e.to_string()),
        })?,
        None => {
            fs::create_dir(new)?;
            let target = new.join(name);
            fs::copy(file, &target)?;
            let sha256 = download::sha256_file(&target)?;
            vec![archive::Entry { path: name.to_string(), size: fs::metadata(&target)?.len(), sha256 }]
        }
    };
    Ok(entries.into_iter().map(|e| (e.path, PlacedFile { size: e.size, sha256: e.sha256 })).collect())
}

/// Puts `new` in place of `dir` (which may be missing); the old folder is removed afterwards.
fn swap(dir: &Path, new: &Path) -> Result<(), UpdateError> {
    let old = sibling(dir, "old");
    let had_old = dir.exists();
    if had_old {
        fs::rename(dir, &old)?;
    } else if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Err(e) = fs::rename(new, dir) {
        if had_old {
            let _ = fs::rename(&old, dir);
        }
        let _ = fs::remove_dir_all(new);
        return Err(e.into());
    }
    if had_old {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

/// Removes the files Recomp Hub placed that are unchanged, then the folders left empty. Returns
/// the files that stay (changed or added by someone else).
pub fn remove(ctx: &GameContext, component: &Component, record: &ComponentRecord) -> Result<Vec<String>, UpdateError> {
    recover(ctx, component)?;
    let dir = folder(ctx, component)?;
    let mut kept = foreign_files(&dir, Some(record))?;
    for (rel, placed) in &record.files {
        let path = dir.join(rel);
        if !path.is_file() {
            continue;
        }
        if download::sha256_file(&path)?.eq_ignore_ascii_case(&placed.sha256) {
            fs::remove_file(&path)?;
        } else {
            kept.push(rel.clone());
        }
    }
    remove_empty(&dir);
    kept.sort();
    Ok(kept)
}

/// Removes `dir` and the folders below it that are empty.
fn remove_empty(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty(&entry.path());
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

/// Whether this PC has a graphics card of one of `vendors` (PCI ids from the system report).
/// `None` when the report names no vendor (nothing is said then).
pub fn gpu_matches(vendors: &[String], vendor_ids: &[String]) -> Option<bool> {
    if vendors.is_empty() {
        return Some(true);
    }
    if vendor_ids.is_empty() {
        return None;
    }
    let id = |v: &str| match v {
        "nvidia" => "10de",
        "amd" => "1002",
        "intel" => "8086",
        _ => "",
    };
    Some(vendors.iter().any(|v| vendor_ids.iter().any(|i| i.eq_ignore_ascii_case(id(v)))))
}

#[cfg(test)]
mod tests {
    use super::gpu_matches;

    #[test]
    fn graphics_vendor_notes_come_from_the_pci_ids() {
        let v = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(gpu_matches(&[], &[]), Some(true));
        assert_eq!(gpu_matches(&v(&["nvidia"]), &v(&["10DE"])), Some(true));
        assert_eq!(gpu_matches(&v(&["nvidia"]), &v(&["1002", "8086"])), Some(false));
        assert_eq!(gpu_matches(&v(&["amd", "intel"]), &v(&["8086"])), Some(true));
        assert_eq!(gpu_matches(&v(&["nvidia"]), &[]), None);
    }
}
