//! Recomp Hub's own mod store, `<hub_game_dir>/mods/` (design rules 5, 6, 8):
//!
//! ```text
//! mods/removed/<unix>-<kind>-<name>/<file>          the removed mod (folder, zip or file) under
//!                                                   its own file name (`Foo.zip` for zip mod Foo)
//! mods/removed/<unix>-<kind>-<name>/removed.json    RemovedInfo
//! mods/disabled/<kind>/<file>                       a toggle = "move" mod that is off
//! mods/journal.json                                 the running move/copy (ops::Journal)
//! mods/last-change.json                             { "unix": n }: newest change made here
//! ```
//!
//! Removing never deletes; [`delete_for_good`] is the only permanent delete of Phase 3 and is
//! called only after the player confirmed it by name. A removed entry whose `removed.json` is
//! missing or damaged is still listed (with what can be read from its folder) so it can be put
//! back or deleted; it is never deleted on its own.

use crate::ops::{self, Journal, JournalOp, Stage};
use crate::{Kind, Mod, ModError, Place, Source};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub const REMOVED_JSON: &str = "removed.json";
const LAST_CHANGE_JSON: &str = "last-change.json";

/// `<hub_game_dir>/mods`.
pub fn root(hub_game_dir: &Path) -> PathBuf {
    hub_game_dir.join("mods")
}

/// `<hub_game_dir>/mods/removed`.
pub fn removed_dir(hub_game_dir: &Path) -> PathBuf {
    root(hub_game_dir).join("removed")
}

/// `<hub_game_dir>/mods/disabled/<kind_id>`.
pub fn disabled_dir(hub_game_dir: &Path, kind_id: &str) -> PathBuf {
    root(hub_game_dir).join("disabled").join(kind_id)
}

/// `<hub_game_dir>/mods/journal.json`.
pub fn journal_path(hub_game_dir: &Path) -> PathBuf {
    root(hub_game_dir).join("journal.json")
}

/// `removed.json` (design rule 5). Informational: the entry's own folder is the authority for
/// what exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedInfo {
    /// The kind's id.
    pub kind: String,
    pub name: String,
    pub source: Source,
    /// Where it was (absolute path of the entry in the kind's folder or disabled store).
    pub from: PathBuf,
    pub removed_unix: u64,
    pub files: u64,
    pub size: u64,
}

/// One entry of the removed store.
#[derive(Debug, Clone)]
pub struct Removed {
    /// The entry's folder name `<unix>-<kind>-<name>`: the id used by put back / delete.
    pub id: String,
    /// `<removed_dir>/<id>`.
    pub dir: PathBuf,
    /// `<dir>/<file>`: the mod itself, under its own file name (a zip keeps `.zip`). When the
    /// entry folder holds no mod (damaged store), `<dir>/<name>`, which does not exist.
    pub entry: PathBuf,
    /// From `removed.json`; `None` when it is missing or damaged.
    pub info: Option<RemovedInfo>,
}

/// Most bytes of the mod name kept in a removed id, so `<unix>-<kind>-<name>-<n>` stays well
/// below the 255-byte (ext4) / 255-unit (NTFS) limit of one name even with a 64-byte kind id.
const ID_NAME_BYTES: usize = 120;

/// Characters of a mod name that are kept in a removed id; anything else becomes `_`. At most
/// [`ID_NAME_BYTES`] bytes (cut at a character boundary); the entry keeps the full name inside.
fn id_part(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ' | '(' | ')') { c } else { '_' };
        if out.len() + c.len_utf8() > ID_NAME_BYTES {
            break;
        }
        out.push(c);
    }
    out.trim_end_matches(['.', ' ']).to_string()
}

/// The folder name for a removed mod: `<unix>-<kind>-<name>`; a numeric suffix `-2`, `-3`...
/// is added when that folder exists already.
pub fn removed_id(hub_game_dir: &Path, unix: u64, kind_id: &str, name: &str) -> String {
    let base = format!("{unix}-{kind_id}-{}", id_part(name));
    let dir = removed_dir(hub_game_dir);
    let taken = |id: &str| std::fs::symlink_metadata(dir.join(id)).is_ok();
    if !taken(&base) {
        return base;
    }
    (2u32..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).unwrap_or(base)
}

/// An id names one folder directly below `removed/`, exactly as [`list_removed`] lists it.
/// Windows opens some other spellings as another folder (`" "` as `removed/` itself, `"x."` and
/// `"X"` as `x`, a short 8.3 name as its long name), so the id must also be one of the folder's
/// entries byte for byte.
fn check_id(hub_game_dir: &Path, id: &str) -> Result<(), ModError> {
    let not_found = || ModError::NotFound { name: id.to_string() };
    let plain = !id.is_empty()
        && !id.starts_with('.')
        && !id.ends_with(['.', ' '])
        && !id.contains(['/', '\\', ':', '~'])
        && !id.chars().any(char::is_control)
        && id != "..";
    if !plain {
        return Err(not_found());
    }
    let listed = std::fs::read_dir(removed_dir(hub_game_dir))
        .map_err(|_| not_found())?
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_str() == Some(id));
    if listed { Ok(()) } else { Err(not_found()) }
}

/// The leading `<unix>` of an id.
fn id_unix(id: &str) -> u64 {
    id.split('-').next().and_then(|n| n.parse().ok()).unwrap_or(0)
}

fn read_entry(dir: &Path, id: &str) -> Removed {
    let info: Option<RemovedInfo> =
        std::fs::read(dir.join(REMOVED_JSON)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    // The mod is the one entry of the folder that is not removed.json and not hidden.
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| {
                    let n = e.file_name();
                    let n = n.to_string_lossy();
                    n != REMOVED_JSON && !n.starts_with('.')
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    let entry = match (&info, found.len()) {
        // Prefer the entry whose mod name matches removed.json.
        (Some(i), _) if !found.is_empty() => found
            .iter()
            .find(|p| {
                let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                crate::same_name(&n, &i.name) || crate::same_name(&n, &format!("{}.zip", i.name))
            })
            .cloned()
            .unwrap_or_else(|| found[0].clone()),
        (Some(i), _) => dir.join(&i.name),
        (None, 0) => dir.join(id),
        (None, _) => found[0].clone(),
    };
    Removed { id: id.to_string(), dir: dir.to_path_buf(), entry, info }
}

/// Removed mods, newest first. Folders starting with `.` and links are ignored.
pub fn list_removed(hub_game_dir: &Path) -> Result<Vec<Removed>, ModError> {
    let dir = removed_dir(hub_game_dir);
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in rd {
        let entry = entry?;
        let Some(id) = entry.file_name().to_str().map(str::to_string) else { continue };
        if id.starts_with('.') {
            continue;
        }
        let meta = std::fs::symlink_metadata(entry.path())?;
        if crate::check::is_link(&meta) || !meta.is_dir() {
            continue;
        }
        out.push(read_entry(&entry.path(), &id));
    }
    out.sort_by(|a, b| {
        let ua = a.info.as_ref().map(|i| i.removed_unix).unwrap_or_else(|| id_unix(&a.id));
        let ub = b.info.as_ref().map(|i| i.removed_unix).unwrap_or_else(|| id_unix(&b.id));
        ub.cmp(&ua).then_with(|| b.id.cmp(&a.id))
    });
    Ok(out)
}

/// Removed mods of one kind (by `RemovedInfo::kind`, or the folder name when the info is
/// missing), newest first.
pub fn list_removed_of(hub_game_dir: &Path, kind_id: &str) -> Result<Vec<Removed>, ModError> {
    let prefix_ok = |id: &str| {
        id.split_once('-').is_some_and(|(unix, rest)| {
            unix.chars().all(|c| c.is_ascii_digit()) && rest.strip_prefix(kind_id).is_some_and(|r| r.starts_with('-'))
        })
    };
    Ok(list_removed(hub_game_dir)?
        .into_iter()
        .filter(|r| match &r.info {
            Some(info) => info.kind == kind_id,
            None => prefix_ok(&r.id),
        })
        .collect())
}

/// One removed entry by id.
pub(crate) fn get_removed(hub_game_dir: &Path, id: &str) -> Result<Removed, ModError> {
    check_id(hub_game_dir, id)?;
    let dir = removed_dir(hub_game_dir).join(id);
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() && !crate::check::is_link(&m) => Ok(read_entry(&dir, id)),
        _ => Err(ModError::NotFound { name: id.to_string() }),
    }
}

/// Writes `removed.json` into an entry folder (temporary file, then rename).
pub(crate) fn write_removed_info(dir: &Path, info: &RemovedInfo) -> Result<(), ModError> {
    let text = serde_json::to_vec_pretty(info).map_err(|e| ModError::Store(e.to_string()))?;
    write_atomic(&dir.join(REMOVED_JSON), &text)
}

/// Writes a file through a hidden `.<file>.tmp` next to it, flushed, then renamed over. The
/// temporary name starts with a dot, which no mod name may, so it can never be a mod stored in
/// the same folder (a removed entry holds the mod next to `removed.json`).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ModError> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.tmp",
        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Removes an entry folder that holds nothing but (possibly) `removed.json`: Recomp Hub's own
/// metadata, never a mod. Anything else in it keeps the folder.
pub(crate) fn remove_empty_entry(dir: &Path) {
    let json = dir.join(REMOVED_JSON);
    let only_json = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(Result::ok).all(|e| e.file_name() == REMOVED_JSON))
        .unwrap_or(false);
    if only_json {
        let _ = std::fs::remove_file(&json);
        let _ = std::fs::remove_dir(dir);
    }
}

/// Puts removed mod `id` back into `kind`'s folder under its old name (journaled move, see
/// [`crate::ops`]); a `toggle = "move"` mod that was removed from the disabled store goes back
/// there. Refused while the game runs, when a mod of that name (ignoring case) now exists in
/// the kind's folder or its disabled store ([`ModError::Exists`]), or when the kind no longer
/// accepts the source. Its ini section, if any, was left as it was, so the mod comes back with
/// its old state. The emptied entry folder (and `removed.json`) is removed afterwards.
/// Returns the mod as listed again from disk.
pub fn put_back(kind: &Kind, hub_game_dir: &Path, id: &str, game_running: bool) -> Result<Mod, ModError> {
    if game_running {
        return Err(ModError::GameRunning);
    }
    let removed = get_removed(hub_game_dir, id)?;
    if let Some(info) = &removed.info
        && info.kind != kind.id()
    {
        return Err(ModError::Refused(format!(
            "\"{}\" was removed from another kind of mod ({}).",
            info.name, info.kind
        )));
    }
    if std::fs::symlink_metadata(&removed.entry).is_err() {
        return Err(ModError::Store(format!("the removed entry {} holds no mod.", removed.id)));
    }
    let (_source, name) = crate::check::classify(kind, &removed.entry)?;
    crate::check::check_mod_name(&name)?;
    crate::check::check_existing_name(&ops::file_name_of(&removed.entry)?)?;
    for place in [Place::Active, Place::Disabled] {
        if (place == Place::Active || kind.def.toggle == hub_manifest::Toggle::Move)
            && crate::scan::find(kind, &name, place)?.is_some()
        {
            return Err(ModError::Exists { name });
        }
    }
    let to_disabled = kind.def.toggle == hub_manifest::Toggle::Move
        && removed.info.as_ref().is_some_and(|i| i.from.parent() == Some(kind.disabled_dir.as_path()));
    let (place, target_dir) =
        if to_disabled { (Place::Disabled, &kind.disabled_dir) } else { (Place::Active, &kind.folder) };
    let file_name = removed.entry.file_name().ok_or_else(|| ModError::Store("entry without a name".into()))?;
    let target = target_dir.join(file_name);
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(ModError::Exists { name });
    }
    let roots = kind.allowed_roots();
    let journal = Journal {
        op: JournalOp::PutBack,
        from: removed.entry.clone(),
        to: target.clone(),
        stage: Stage::Copying,
        final_path: None,
        started_unix: crate::unix_now(),
    };
    ops::move_entry(&removed.entry, &target, &roots, hub_game_dir, journal, None, &AtomicBool::new(false))?;
    remove_empty_entry(&removed.dir);
    ops::clear_journal(hub_game_dir)?;
    let _ = record_change(hub_game_dir);
    let back = crate::scan::find(kind, &name, place)?
        .ok_or_else(|| ModError::Verify(format!("\"{name}\" is not listed after putting it back.")))?;
    if std::fs::symlink_metadata(&removed.entry).is_ok() {
        return Err(ModError::Verify(format!("\"{name}\" is still in the removed store.")));
    }
    Ok(back)
}

/// Permanently deletes removed mod `id` (its folder under `removed/`, confined to it: links
/// inside are removed as links, never followed). Only after the player's confirmation naming
/// the mod; the only permanent delete of Phase 3. Succeeds only when the folder is gone
/// afterwards.
pub fn delete_for_good(hub_game_dir: &Path, id: &str) -> Result<(), ModError> {
    let removed = get_removed(hub_game_dir, id)?;
    let base = removed_dir(hub_game_dir);
    crate::confine(&removed.dir, &[&base])?;
    // The entry folder itself must be a real folder directly below removed/.
    if removed.dir.parent() != Some(base.as_path()) {
        return Err(ModError::Outside(removed.dir));
    }
    // std::fs::remove_dir_all removes links as links and never follows them.
    std::fs::remove_dir_all(&removed.dir)?;
    if std::fs::symlink_metadata(&removed.dir).is_ok() {
        return Err(ModError::Verify(format!("{} still exists.", removed.dir.display())));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct LastChange {
    unix: u64,
}

/// Records that the Mods screen changed something now (for the report's "stale" note).
pub fn record_change(hub_game_dir: &Path) -> Result<(), ModError> {
    let text = serde_json::to_vec(&LastChange { unix: crate::unix_now() }).map_err(|e| ModError::Store(e.to_string()))?;
    write_atomic(&root(hub_game_dir).join(LAST_CHANGE_JSON), &text)
}

/// The newest change recorded by [`record_change`], Unix seconds.
pub fn last_change(hub_game_dir: &Path) -> Option<u64> {
    let bytes = std::fs::read(root(hub_game_dir).join(LAST_CHANGE_JSON)).ok()?;
    serde_json::from_slice::<LastChange>(&bytes).ok().map(|c| c.unix)
}
