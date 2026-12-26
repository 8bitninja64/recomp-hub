//! Changing mods (design "Operations and their safety rules").
//!
//! Every operation here:
//! - is refused with [`ModError::GameRunning`] when `game_running` is true (rule 1); the caller
//!   passes whether Recomp Hub's game process is running right now;
//! - writes only inside the kind's folder, the mods folder or the store, checked with
//!   [`crate::confine`] before each write (rule 7);
//! - moves entries with [`move_entry`]: a rename on the same volume, else a checked copy (file
//!   count and size equal; zips also hash-equal) to a hidden `.recomp-hub-adding-*` name next to
//!   the target, renamed to the target, and only then deletion of the original;
//! - writes [`Journal`] to `<hub_game_dir>/mods/journal.json` before a move/copy starts and
//!   updates its stage as it goes, so [`recover`] can finish or undo it (rule 8);
//! - reports success only after reading the result back from disk, and calls
//!   [`crate::store::record_change`].
//!
//! A copy that fails or is cancelled while it runs (the original untouched) is removed again:
//! it is Recomp Hub's own incomplete duplicate, not a player file. A copy interrupted by a crash
//! is moved to the removed store by [`recover`], never deleted.

use crate::check::{Checked, Limits};
use crate::scan::Count;
use crate::store::{self, RemovedInfo};
use crate::{Kind, Mod, ModError, Place, Source};
use hub_core::GameContext;
use hub_manifest::Toggle;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Extra free space required on top of a mod's size when adding it.
pub const SPACE_MARGIN: u64 = 64 * 1024 * 1024;
/// Prefix of the temporary name an added mod is copied to inside the kind's folder (hidden from
/// [`crate::scan`], which ignores names starting with `.`). Cross-volume moves use it too, next
/// to their target.
pub const ADDING_PREFIX: &str = ".recomp-hub-adding-";

thread_local! {
    static SIMULATE_CROSS_VOLUME: Cell<bool> = const { Cell::new(false) };
    /// Tests: [`journal_stage`] fails right after writing this stage. Without [`HARD_CRASH`] it
    /// is an ordinary error (as when the next write fails) and the error paths clean up; with
    /// it, it stands for the process dying there: no clean-up runs, only [`recover`].
    #[cfg(test)]
    static CRASH_AT: Cell<Option<Stage>> = const { Cell::new(None) };
    #[cfg(test)]
    static HARD_CRASH: Cell<bool> = const { Cell::new(false) };
    /// Tests: runs once in [`add`] right after the source was checked (to change the source
    /// between the check and the copy).
    #[cfg(test)]
    static AFTER_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Testing aid: on this thread, every rename of [`move_entry`] between two places fails as if
/// they were on different volumes, so the copy-check-delete path runs. Off by default.
#[doc(hidden)]
pub fn simulate_cross_volume(on: bool) {
    SIMULATE_CROSS_VOLUME.with(|c| c.set(on));
}

fn is_cross_device(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::CrossesDevices {
        return true;
    }
    // ERROR_NOT_SAME_DEVICE (Windows) / EXDEV (Unix).
    matches!(e.raw_os_error(), Some(17) if cfg!(windows)) || matches!(e.raw_os_error(), Some(18) if cfg!(unix))
}

/// The rename of a move between places (the one [`simulate_cross_volume`] makes fail).
fn rename_between(from: &Path, to: &Path) -> std::io::Result<()> {
    if SIMULATE_CROSS_VOLUME.with(Cell::get) {
        return Err(std::io::Error::new(std::io::ErrorKind::CrossesDevices, "simulated: different volumes"));
    }
    std::fs::rename(from, to)
}

/// Writes the journal at a new stage (and, in tests, stops there as a crash would).
fn journal_stage(hub_game_dir: &Path, journal: &mut Journal, stage: Stage) -> Result<(), ModError> {
    journal.stage = stage;
    write_journal(hub_game_dir, journal)?;
    #[cfg(test)]
    if CRASH_AT.with(Cell::get) == Some(stage) {
        return Err(ModError::Io(std::io::Error::other("simulated crash")));
    }
    Ok(())
}

/// Tests: whether `e` is a simulated hard crash (see `HARD_CRASH`); error paths then leave
/// everything as a dead process would. Always false outside tests.
fn crashed(e: &ModError) -> bool {
    #[cfg(test)]
    {
        HARD_CRASH.with(Cell::get) && matches!(e, ModError::Io(io) if io.to_string() == "simulated crash")
    }
    #[cfg(not(test))]
    {
        let _ = e;
        false
    }
}

pub(crate) fn file_name_of(path: &Path) -> Result<String, ModError> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .ok_or_else(|| ModError::Store(format!("{} has no usable file name", path.display())))
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn not_running(game_running: bool) -> Result<(), ModError> {
    if game_running { Err(ModError::GameRunning) } else { Ok(()) }
}

/// What to do when a mod of the same name (ignoring case) exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnExisting {
    /// Return [`ModError::Exists`] (the UI then asks Replace or Cancel).
    Refuse,
    /// Move the existing one to the removed store first (rule 5), then install the new one.
    Replace,
}

/// The result of [`add`].
#[derive(Debug, Clone)]
pub struct Added {
    /// The new mod, listed again from disk.
    pub added: Mod,
    /// The mod it replaced, now in the removed store.
    pub replaced: Option<crate::store::Removed>,
    /// From the checks (e.g. the game's own zip limits).
    pub warnings: Vec<String>,
}

/// Counts a file or folder strictly (links inside are an error), within the default limits.
fn count_entry(path: &Path) -> Result<Count, ModError> {
    let meta = std::fs::symlink_metadata(path)?;
    if crate::check::is_link(&meta) {
        return Err(ModError::Refused(format!("{} is a link.", path.display())));
    }
    if meta.is_file() {
        return Ok(Count { files: 1, size: meta.len(), folders: 0, complete: true });
    }
    let w = crate::check::walk_strict(path, Limits::default(), &AtomicBool::new(false), &mut |_, _, _| Ok(()))?;
    Ok(Count { files: w.files, size: w.size, folders: w.folders, complete: true })
}

/// Removes Recomp Hub's own incomplete copy (only a `.recomp-hub-adding-*` entry; links are
/// removed as links).
fn discard_partial(path: &Path) {
    let ours = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(ADDING_PREFIX));
    if !ours {
        return;
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && !crate::check::is_link(&m) => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path));
        }
        Err(_) => {}
    }
}

/// The mod `name` in `kind` in each place (the disabled place only for `toggle = "move"`).
fn find_both(kind: &Kind, name: &str) -> Result<(Option<Mod>, Option<Mod>), ModError> {
    let active = crate::scan::find(kind, name, Place::Active)?;
    let disabled =
        if kind.def.toggle == Toggle::Move { crate::scan::find(kind, name, Place::Disabled)? } else { None };
    Ok((active, disabled))
}

fn place_dir(kind: &Kind, place: Place) -> &Path {
    match place {
        Place::Active => &kind.folder,
        Place::Disabled => &kind.disabled_dir,
    }
}

/// Adds the mod at `source` (a file the player already has; never downloaded) to `kind`:
/// [`crate::check::check_source`]; refusal when `game_running`; same name (ignoring case, in the
/// kind's folder or its disabled store) handled by `on_existing`; free space on the kind's folder
/// volume at least `size + SPACE_MARGIN` ([`ModError::DiskSpace`]); copy to
/// `<folder>/.recomp-hub-adding-<name>`, check it (file count and total size equal the source,
/// and the copy passes the same checks as the source did, so a source changed between its
/// check and the copy is refused; zips also SHA-256-equal), rename to the final name. With
/// Replace, the new copy is checked first, then the old mod goes to the removed store, then the
/// new one is renamed into place;
/// the old mod's ini state is kept (the ini file is not touched). For `toggle = "move"` a
/// replaced mod that was disabled stays disabled (the new one goes to the disabled store). The
/// source is never modified.
pub fn add(
    kind: &Kind,
    hub_game_dir: &Path,
    source: &Path,
    on_existing: OnExisting,
    game_running: bool,
    cancel: &AtomicBool,
) -> Result<Added, ModError> {
    not_running(game_running)?;
    let checked = crate::check::check_source(kind, source, Limits::default(), cancel)?;
    #[cfg(test)]
    if let Some(hook) = AFTER_CHECK.with(|h| h.borrow_mut().take()) {
        hook();
    }
    let name = checked.name.clone();
    let file_name = file_name_of(source)?;
    let (active, disabled) = find_both(kind, &name)?;
    if active.is_some() && disabled.is_some() {
        return Err(ModError::Refused(format!(
            "\"{name}\" is both on and off (in both places); choose which copy to keep first."
        )));
    }
    let existing = active.or(disabled);
    if let Some(old) = &existing
        && on_existing == OnExisting::Refuse
    {
        return Err(ModError::Exists { name: old.name.clone() });
    }
    let place = existing.as_ref().map(|m| m.place).unwrap_or(Place::Active);
    let target_dir = place_dir(kind, place).to_path_buf();
    let final_path = target_dir.join(&file_name);
    let roots = kind.allowed_roots();
    crate::confine(&final_path, &roots)?;
    let same_as_existing = existing.as_ref().is_some_and(|m| crate::same_name(&file_name_of(&m.path).unwrap_or_default(), &file_name));
    if exists(&final_path) && !same_as_existing {
        return Err(ModError::Refused(format!(
            "Something called \"{file_name}\" is already in the mod folder and is not a mod Recomp Hub can replace."
        )));
    }
    std::fs::create_dir_all(&target_dir)?;
    ensure_space(&target_dir, checked.size.saturating_add(SPACE_MARGIN))?;
    let staging = target_dir.join(format!("{ADDING_PREFIX}{file_name}"));
    crate::confine(&staging, &roots)?;
    if exists(&staging) {
        return Err(ModError::Refused(format!(
            "An earlier copy of \"{name}\" was interrupted; restart Recomp Hub so it can clean it up."
        )));
    }

    let mut journal = Journal {
        op: JournalOp::Add,
        from: std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf()),
        to: staging.clone(),
        stage: Stage::Copying,
        final_path: Some(final_path.clone()),
        started_unix: crate::unix_now(),
    };
    journal_stage(hub_game_dir, &mut journal, Stage::Copying)?;
    // No hash here: recheck_copy checks the copy in full, SHA-256 included, once.
    let copied = copy_checked(source, &staging, Limits::default(), None, cancel)
        .and_then(|count| {
            let expected_files = if checked.source == Source::Zip { 1 } else { checked.files };
            if count.files != expected_files || count.size != checked.size {
                Err(ModError::Verify(format!(
                    "the copy of \"{name}\" has {} files and {} bytes, the source {} and {}.",
                    count.files, count.size, expected_files, checked.size
                )))
            } else {
                Ok(count)
            }
        })
        .and_then(|count| recheck_copy(kind, &staging, &checked, cancel).map(|()| count));
    if let Err(e) = copied {
        discard_partial(&staging);
        clear_journal(hub_game_dir)?;
        return Err(e);
    }
    journal_stage(hub_game_dir, &mut journal, Stage::Copied)?;

    let replaced = match &existing {
        Some(old) => match remove_inner(kind, hub_game_dir, old) {
            Ok(r) => Some(r),
            Err(e) if crashed(&e) => return Err(e),
            Err(e) => {
                // The new copy is ours and its source is untouched: drop it. The journal now
                // belongs to the failed move of the old mod; remove_inner cleared it when that
                // move left nothing to finish, else it stays for `recover`.
                discard_partial(&staging);
                if read_journal(hub_game_dir).ok().flatten().is_some_and(|j| j.op == JournalOp::Add && j.to == staging) {
                    clear_journal(hub_game_dir)?;
                }
                return Err(e);
            }
        },
        None => None,
    };
    // remove_inner used the journal for its own move: write ours again.
    journal_stage(hub_game_dir, &mut journal, Stage::Copied)?;
    if exists(&final_path) {
        return Err(ModError::Verify(format!("\"{file_name}\" is still in the mod folder after removing the old one.")));
    }
    std::fs::rename(&staging, &final_path)?;
    journal_stage(hub_game_dir, &mut journal, Stage::Done)?;
    clear_journal(hub_game_dir)?;
    let _ = store::record_change(hub_game_dir);

    let added = crate::scan::find(kind, &name, place)?
        .ok_or_else(|| ModError::Verify(format!("\"{name}\" is not listed after adding it.")))?;
    if added.source != checked.source || !crate::same_name(&file_name_of(&added.path)?, &file_name) {
        return Err(ModError::Verify(format!("\"{name}\" is listed as a different entry after adding it.")));
    }
    Ok(Added { added, replaced, warnings: checked.warnings })
}

/// Checks the copy of a source made by [`add`] once more, now that it lies in Recomp Hub's own
/// staging place: the source could have changed between its check and the copy (a file
/// swapped for a program of the same size, a zip replaced between reading its directory and
/// hashing it). Folder: the full folder check again, same count and size. File: the file check
/// again. Zip: the full zip check again and the same SHA-256.
fn recheck_copy(kind: &Kind, staging: &Path, checked: &Checked, cancel: &AtomicBool) -> Result<(), ModError> {
    let changed = || {
        ModError::Refused(format!(
            "\"{}\" changed while it was being copied; nothing was added. Try again once it is complete.",
            checked.name
        ))
    };
    let again = match checked.source {
        Source::Folder => crate::check::check_folder(staging, Limits::default(), cancel)?,
        Source::File => crate::check::check_file(kind, staging)?,
        Source::Zip => crate::check::check_zip(staging, Limits::default(), false, cancel)?,
    };
    if again.files != checked.files || again.size != checked.size || again.sha256 != checked.sha256 {
        return Err(changed());
    }
    Ok(())
}

/// Moves a listed mod to a new removed-store entry (rule 5): `removed.json` first, then the
/// journaled move; checked afterwards. A name that cannot be stored or addressed safely
/// ([`crate::check::check_existing_name`]) is refused before anything is written.
fn remove_inner(kind: &Kind, hub_game_dir: &Path, m: &Mod) -> Result<store::Removed, ModError> {
    let roots = kind.allowed_roots();
    let file_name = file_name_of(&m.path)?;
    crate::check::check_existing_name(&file_name)?;
    let now = crate::unix_now();
    let id = store::removed_id(hub_game_dir, now, kind.id(), &m.name);
    let dir = store::removed_dir(hub_game_dir).join(&id);
    let entry = dir.join(&file_name);
    crate::confine(&entry, &roots)?;
    crate::confine(&m.path, &roots)?;
    std::fs::create_dir_all(&dir)?;
    let info = RemovedInfo {
        kind: kind.id().to_string(),
        name: m.name.clone(),
        source: m.source,
        from: m.path.clone(),
        removed_unix: now,
        files: m.files,
        size: m.size,
    };
    store::write_removed_info(&dir, &info)?;
    let journal = Journal {
        op: JournalOp::Remove,
        from: m.path.clone(),
        to: entry.clone(),
        stage: Stage::Copying,
        final_path: None,
        started_unix: now,
    };
    if let Err(e) = move_entry(&m.path, &entry, &roots, hub_game_dir, journal, None, &AtomicBool::new(false)) {
        if !crashed(&e) && !exists(&entry) && exists(&m.path) {
            store::remove_empty_entry(&dir);
            let _ = clear_journal(hub_game_dir);
        }
        return Err(e);
    }
    clear_journal(hub_game_dir)?;
    if exists(&m.path) || !exists(&entry) {
        return Err(ModError::Verify(format!("\"{}\" was not moved to the removed mods.", m.name)));
    }
    store::get_removed(hub_game_dir, &id)
}

/// Moves mod `name` in `place` to the removed store (rule 5): never deletes it. The ini section
/// is left as it is. Returns the removed entry as listed again from the store.
pub fn remove(kind: &Kind, hub_game_dir: &Path, name: &str, place: Place, game_running: bool) -> Result<crate::store::Removed, ModError> {
    not_running(game_running)?;
    let m = crate::scan::find(kind, name, place)?.ok_or_else(|| ModError::NotFound { name: name.to_string() })?;
    let removed = remove_inner(kind, hub_game_dir, &m)?;
    let _ = store::record_change(hub_game_dir);
    if crate::scan::find(kind, &m.name, place)?.is_some_and(|again| again.path == m.path) {
        return Err(ModError::Verify(format!("\"{}\" is still listed after removing it.", m.name)));
    }
    Ok(removed)
}

/// Turns mod `name` on or off:
/// - `toggle = "ini"`: [`crate::ini::write_state`] on the kind's ini file (byte-preserving,
///   backup, read-back);
/// - `toggle = "move"`: moves it between the kind's folder and the disabled store (rule 6),
///   refused with [`ModError::Refused`] while it is "in both places" or when the target place
///   already has that name;
/// - `toggle = "none"`: [`ModError::Refused`] (only the kind's switch controls it).
///
/// Returns the mod as listed again from disk, whose `enabled` equals `on` (else
/// [`ModError::Verify`]).
pub fn set_enabled(kind: &Kind, hub_game_dir: &Path, name: &str, on: bool, game_running: bool) -> Result<Mod, ModError> {
    not_running(game_running)?;
    let result = match kind.def.toggle {
        Toggle::None => {
            return Err(ModError::Refused(format!(
                "{} cannot be switched one by one; use the switch for all of them.",
                kind.def.label
            )));
        }
        Toggle::Ini => {
            let m = crate::scan::find(kind, name, Place::Active)?.ok_or_else(|| ModError::NotFound { name: name.to_string() })?;
            let (Some(ini_file), Some(toggle)) = (&kind.ini_file, &kind.def.ini) else {
                return Err(ModError::NotConfigured);
            };
            crate::confine(ini_file, &kind.allowed_roots())?;
            crate::ini::write_state(ini_file, &m.name, toggle, on)?;
            crate::scan::find(kind, &m.name, Place::Active)?
        }
        Toggle::Move => {
            let (active, disabled) = find_both(kind, name)?;
            let (current, target_place, op) = match (active, disabled, on) {
                (Some(_), Some(_), _) => {
                    return Err(ModError::Refused(format!(
                        "\"{name}\" is both on and off (in both places); choose which copy to keep first."
                    )));
                }
                (None, None, _) => return Err(ModError::NotFound { name: name.to_string() }),
                (Some(m), None, true) | (None, Some(m), false) => (m, None, JournalOp::Enable),
                (Some(m), None, false) => (m, Some(Place::Disabled), JournalOp::Disable),
                (None, Some(m), true) => (m, Some(Place::Active), JournalOp::Enable),
            };
            match target_place {
                None => Some(current),
                Some(place) => {
                    let file_name = file_name_of(&current.path)?;
                    crate::check::check_existing_name(&file_name)?;
                    let target = place_dir(kind, place).join(&file_name);
                    if exists(&target) {
                        return Err(ModError::Refused(format!(
                            "Something called \"{}\" is already there; Recomp Hub will not overwrite it.",
                            current.name
                        )));
                    }
                    let journal = Journal {
                        op,
                        from: current.path.clone(),
                        to: target.clone(),
                        stage: Stage::Copying,
                        final_path: None,
                        started_unix: crate::unix_now(),
                    };
                    move_entry(&current.path, &target, &kind.allowed_roots(), hub_game_dir, journal, None, &AtomicBool::new(false))?;
                    clear_journal(hub_game_dir)?;
                    if exists(&current.path) {
                        return Err(ModError::Verify(format!("\"{}\" is still in its old place.", current.name)));
                    }
                    crate::scan::find(kind, &current.name, place)?
                }
            }
        }
    };
    let _ = store::record_change(hub_game_dir);
    let m = result.ok_or_else(|| ModError::Verify(format!("\"{name}\" is not listed after the change.")))?;
    if m.enabled != on {
        return Err(ModError::Verify(format!(
            "\"{}\" is still {} after the change.",
            m.name,
            if m.enabled { "on" } else { "off" }
        )));
    }
    Ok(m)
}

/// For a mod "in both places": keeps the copy in `keep` and moves the other one to the removed
/// store (never deletes). Afterwards exactly one entry of that name is listed.
pub fn keep_one(kind: &Kind, hub_game_dir: &Path, name: &str, keep: Place, game_running: bool) -> Result<Mod, ModError> {
    not_running(game_running)?;
    let (active, disabled) = find_both(kind, name)?;
    let (kept, other) = match keep {
        Place::Active => (active, disabled),
        Place::Disabled => (disabled, active),
    };
    let kept = kept.ok_or_else(|| ModError::NotFound { name: name.to_string() })?;
    if let Some(other) = other {
        remove_inner(kind, hub_game_dir, &other)?;
        let _ = store::record_change(hub_game_dir);
    }
    let (a, d) = find_both(kind, &kept.name)?;
    let listed = [a, d].into_iter().flatten().collect::<Vec<_>>();
    match listed.as_slice() {
        [one] if one.place == keep => Ok(one.clone()),
        _ => Err(ModError::Verify(format!("\"{}\" is not listed exactly once after the change.", kept.name))),
    }
}

/// The state of a kind's master switch (`switch = "section/key"` in `paths.config`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchState {
    /// `section/key`.
    pub key: String,
    /// The value in the config file as written; `None` when the file or key is missing.
    pub value: Option<String>,
    /// On unless the value is present and is not exactly one of `true`, `1`, `yes`, `on` (lower
    /// case, as games compare). A missing value is on (the game's default for a mod switch).
    pub on: bool,
    /// Safe Mode currently holds this key (its `config` sets it and a restore is pending):
    /// the value is Safe Mode's, and the player's value comes back when the restore runs.
    pub held_by_safe_mode: bool,
}

/// `paths.config` (or `paths.config_appimage` for an AppImage), resolved by
/// [`GameContext::config_path`].
fn config_path(ctx: &GameContext) -> Result<PathBuf, ModError> {
    ctx.config_path()
        .map_err(|e| ModError::Resolve(e.to_string()))?
        .ok_or_else(|| ModError::Resolve("This game's manifest names no settings file (paths.config).".into()))
}

/// Safe Mode holds `key` (exact `section/key` as the manifest writes it). A restore that is
/// pending but whose file cannot be read holds every key.
fn held_by_safe_mode(hub_game_dir: &Path, key: &str) -> bool {
    hub_core::safe_mode::held_keys(hub_game_dir).map_or(true, |held| held.contains_key(key))
}

/// The kind's master switch read from the config file; `None` when the kind has no switch.
pub fn switch_state(ctx: &GameContext, hub_game_dir: &Path, kind: &Kind) -> Result<Option<SwitchState>, ModError> {
    let Some(key) = &kind.def.switch else { return Ok(None) };
    let path = config_path(ctx)?;
    // Read strictly, as `hub_core::ini` documents (no BOM stripping, exact names, last wins),
    // and only when no other reader could see another value (a key that differs only by case,
    // an inline-comment look, a Ctrl+Z byte...): then the state is unknown, never guessed.
    let value = match std::fs::read(&path) {
        Ok(bytes) => hub_core::ini::read(&String::from_utf8_lossy(&bytes), key).map_err(|e| match e {
            hub_core::ini::IniError::Refused { reason, .. } => {
                ModError::Refused(format!("{key} in {} cannot be read safely: {reason}.", path.display()))
            }
            other => ModError::Refused(other.to_string()),
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    // Exact lower-case words only: `TRUE` is not on for a game that compares exactly.
    let on = value.as_deref().is_none_or(|v| hub_core::ini::classic_bool(v) == Some(true));
    Ok(Some(SwitchState { key: key.clone(), value, on, held_by_safe_mode: held_by_safe_mode(hub_game_dir, key) }))
}

/// Sets the kind's master switch to `true` / `false` through `hub_core::ini::apply_file` (only
/// the value bytes change, one-time backup, read back), then reads it again: success only when
/// the file holds exactly the written word. Refused while the game runs, without a switch, while
/// Safe Mode holds the key (the restore would overwrite it), or when the file is ambiguous for
/// the key (`hub_core::ini` module docs; the file is left unchanged).
pub fn set_switch(ctx: &GameContext, hub_game_dir: &Path, kind: &Kind, on: bool, game_running: bool) -> Result<SwitchState, ModError> {
    not_running(game_running)?;
    let Some(key) = &kind.def.switch else {
        return Err(ModError::Refused(format!("{} has no switch for all of them.", kind.def.label)));
    };
    if held_by_safe_mode(hub_game_dir, key) {
        return Err(ModError::Refused(
            "Safe Mode holds this setting until its restore runs; start and close the game normally first.".into(),
        ));
    }
    let path = config_path(ctx)?;
    let word = if on { "true" } else { "false" };
    let mut values = hub_core::ini::Values::new();
    values.insert(key.clone(), word.to_string());
    hub_core::ini::apply_file(&path, &values, "; Settings file created by Recomp Hub.").map_err(|e| {
        match e.get_ref().and_then(|inner| inner.downcast_ref::<hub_core::ini::IniError>()) {
            Some(refused @ hub_core::ini::IniError::Refused { .. }) => ModError::Refused(refused.to_string()),
            Some(unverified @ hub_core::ini::IniError::NotVerified { .. }) => ModError::Verify(unverified.to_string()),
            None => ModError::IniWrite(e.to_string()),
        }
    })?;
    let _ = store::record_change(hub_game_dir);
    let state = switch_state(ctx, hub_game_dir, kind)?
        .ok_or_else(|| ModError::Verify("the switch is gone after writing it.".into()))?;
    if state.on != on || state.value.as_deref() != Some(word) {
        return Err(ModError::Verify(format!(
            "{} reads {:?} after writing it.",
            key,
            state.value.unwrap_or_default()
        )));
    }
    Ok(state)
}

/// What a journaled operation does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JournalOp {
    /// Copy a source into `<folder>/.recomp-hub-adding-<name>`, then rename to the final name.
    Add,
    /// Move an entry to the removed store.
    Remove,
    /// Move an entry between the kind's folder and the disabled store.
    Disable,
    Enable,
    /// Move a removed entry back into the kind's folder.
    PutBack,
}

/// How far a journaled operation got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// Started; `to` may be missing or partial.
    Copying,
    /// `to` is complete and checked; the original may still exist (cross-volume) and is to be
    /// deleted (moves) or the temporary name renamed (adds).
    Copied,
    /// Finished; the journal is removed right after.
    Done,
}

/// `<hub_game_dir>/mods/journal.json`.
///
/// `to` is where data is being written: the target itself for a rename, or the hidden
/// `.recomp-hub-adding-*` copy when `final_path` is set (adds, and moves between volumes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub op: JournalOp,
    pub from: PathBuf,
    pub to: PathBuf,
    pub stage: Stage,
    /// Final name for `Add` (the entry `to` is the `.recomp-hub-adding-*` path).
    #[serde(default)]
    pub final_path: Option<PathBuf>,
    pub started_unix: u64,
}

/// Writes the journal (temporary file, flush, rename).
pub fn write_journal(hub_game_dir: &Path, journal: &Journal) -> Result<(), ModError> {
    let bytes = serde_json::to_vec_pretty(journal).map_err(|e| ModError::Store(e.to_string()))?;
    store::write_atomic(&store::journal_path(hub_game_dir), &bytes)
}

/// Reads the journal; `None` when there is none. A damaged journal is
/// renamed to `journal.json.damaged` and reported as [`ModError::Store`].
pub fn read_journal(hub_game_dir: &Path) -> Result<Option<Journal>, ModError> {
    let path = store::journal_path(hub_game_dir);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    match serde_json::from_slice(&bytes) {
        Ok(j) => Ok(Some(j)),
        Err(e) => {
            let damaged = path.with_file_name("journal.json.damaged");
            std::fs::rename(&path, &damaged)?;
            Err(ModError::Store(format!(
                "the record of an interrupted mod change was damaged ({e}); it was kept as {}.",
                damaged.display()
            )))
        }
    }
}

/// Removes the journal after a finished operation.
pub fn clear_journal(hub_game_dir: &Path) -> Result<(), ModError> {
    match std::fs::remove_file(store::journal_path(hub_game_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// The kind an interrupted entry belonged to, from where it lies.
fn kind_of(path: &Path, kinds: &[Kind], hub_game_dir: &Path) -> String {
    let parent = path.parent().unwrap_or(path);
    if let Some(k) = kinds.iter().find(|k| parent == k.folder || parent == k.disabled_dir) {
        return k.id().to_string();
    }
    if parent.parent() == Some(store::root(hub_game_dir).join("disabled").as_path())
        && let Some(id) = parent.file_name().and_then(|n| n.to_str())
    {
        return id.to_string();
    }
    if parent.parent() == Some(store::removed_dir(hub_game_dir).as_path())
        && let Ok(bytes) = std::fs::read(parent.join(store::REMOVED_JSON))
        && let Ok(info) = serde_json::from_slice::<RemovedInfo>(&bytes)
    {
        return info.kind;
    }
    match kinds {
        [only] => only.id().to_string(),
        _ => "unknown".to_string(),
    }
}

/// Moves an interrupted copy (or any entry Recomp Hub must not delete) to a new removed-store
/// entry. Returns the mod name it is listed under.
fn stash(path: &Path, kind_id: &str, roots: &[&Path], hub_game_dir: &Path) -> Result<String, ModError> {
    let file_name = file_name_of(path)?;
    let clean = file_name.strip_prefix(ADDING_PREFIX).unwrap_or(&file_name).to_string();
    let meta = std::fs::symlink_metadata(path)?;
    let source = if meta.is_dir() {
        Source::Folder
    } else if clean.to_ascii_lowercase().ends_with(".zip") {
        Source::Zip
    } else {
        Source::File
    };
    let name = match source {
        Source::Zip => clean[..clean.len() - 4].to_string(),
        _ => clean.clone(),
    };
    let now = crate::unix_now();
    let id = store::removed_id(hub_game_dir, now, kind_id, &name);
    let dir = store::removed_dir(hub_game_dir).join(&id);
    std::fs::create_dir_all(&dir)?;
    let (files, size) = count_entry(path).map(|c| (c.files, c.size)).unwrap_or((0, 0));
    store::write_removed_info(
        &dir,
        &RemovedInfo { kind: kind_id.to_string(), name: name.clone(), source, from: path.to_path_buf(), removed_unix: now, files, size },
    )?;
    let journal = Journal {
        op: JournalOp::Remove,
        from: path.to_path_buf(),
        to: dir.join(&clean),
        stage: Stage::Copying,
        final_path: None,
        started_unix: now,
    };
    let target = dir.join(&clean);
    if let Err(e) = move_entry(path, &target, roots, hub_game_dir, journal, None, &AtomicBool::new(false)) {
        if !crashed(&e) && !exists(&target) {
            store::remove_empty_entry(&dir);
        }
        return Err(e);
    }
    clear_journal(hub_game_dir)?;
    Ok(name)
}

/// Whether two entries hold the same number of files and bytes (both counted strictly).
fn same_content(a: &Path, b: &Path) -> bool {
    match (count_entry(a), count_entry(b)) {
        (Ok(x), Ok(y)) => x.files == y.files && x.size == y.size && x.folders == y.folders,
        _ => false,
    }
}

fn delete_original(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() && !crate::check::is_link(&meta) { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
}

/// Handles one interrupted journal. Returns notes for the player.
fn recover_journal(j: &Journal, kinds: &[Kind], roots: &[&Path], hub_game_dir: &Path) -> Result<Vec<String>, ModError> {
    let mut notes = Vec::new();
    let shown = |p: &Path| p.file_name().map(|n| n.to_string_lossy().trim_start_matches(ADDING_PREFIX).to_string()).unwrap_or_default();
    // Every path that may be written or deleted must lie in the mod folders or the store.
    let mut written: Vec<&Path> = vec![&j.to];
    if let Some(f) = &j.final_path {
        written.push(f);
    }
    if j.op != JournalOp::Add {
        written.push(&j.from);
    }
    for p in &written {
        if crate::confine(p, roots).is_err() {
            notes.push(format!(
                "An interrupted mod change touched {}, outside the mod folders; it was left as it is.",
                p.display()
            ));
            clear_journal(hub_game_dir)?;
            return Ok(notes);
        }
    }
    let from_exists = exists(&j.from);
    let to_exists = exists(&j.to);
    let post = |notes: &mut Vec<String>| {
        if j.op == JournalOp::PutBack
            && !exists(&j.from)
            && let Some(dir) = j.from.parent()
        {
            store::remove_empty_entry(dir);
        }
        if j.op == JournalOp::Remove
            && let Some(dir) = j.final_path.as_deref().unwrap_or(&j.to).parent()
            && !exists(&dir.join(store::REMOVED_JSON))
            && exists(j.final_path.as_deref().unwrap_or(&j.to))
        {
            let kind = kind_of(&j.from, kinds, hub_game_dir);
            let target = j.final_path.as_deref().unwrap_or(&j.to);
            let name = shown(target);
            let (files, size) = count_entry(target).map(|c| (c.files, c.size)).unwrap_or((0, 0));
            let source = if target.is_dir() { Source::Folder } else if name.to_ascii_lowercase().ends_with(".zip") { Source::Zip } else { Source::File };
            let name = if source == Source::Zip { name[..name.len() - 4].to_string() } else { name };
            let info = RemovedInfo { kind, name, source, from: j.from.clone(), removed_unix: j.started_unix, files, size };
            if let Err(e) = store::write_removed_info(dir, &info) {
                notes.push(format!("Could not describe a removed mod in {}: {e}", dir.display()));
            }
        }
    };
    match (j.stage, &j.final_path) {
        (Stage::Copying, Some(fin)) => {
            // A copy was running: the original (`from`) is untouched.
            clear_journal(hub_game_dir)?;
            if to_exists {
                let kind = kind_of(fin, kinds, hub_game_dir);
                match stash(&j.to, &kind, roots, hub_game_dir) {
                    Ok(name) => notes.push(format!(
                        "Copying \"{name}\" was interrupted; the incomplete copy was moved to Removed mods{}.",
                        if j.op == JournalOp::Add { "" } else { " and the original was left where it was" }
                    )),
                    Err(e) => notes.push(format!("An incomplete copy at {} could not be moved away: {e}", j.to.display())),
                }
            }
            if j.op == JournalOp::Remove
                && let Some(dir) = fin.parent()
                && !exists(fin)
            {
                store::remove_empty_entry(dir);
            }
        }
        (Stage::Copying, None) => match (from_exists, to_exists) {
            (true, false) => {
                if j.op == JournalOp::Remove
                    && let Some(dir) = j.to.parent()
                {
                    store::remove_empty_entry(dir);
                }
            }
            (false, true) => {
                post(&mut notes);
                notes.push(format!("An interrupted change of \"{}\" was finished.", shown(&j.to)));
            }
            (true, true) => notes.push(format!(
                "An interrupted change left \"{}\" in two places ({} and {}); both were kept.",
                shown(&j.to),
                j.from.display(),
                j.to.display()
            )),
            (false, false) => notes.push(format!("An interrupted change of \"{}\" left nothing to recover.", shown(&j.to))),
        },
        (Stage::Copied, Some(fin)) => {
            if to_exists && !exists(fin) {
                std::fs::rename(&j.to, fin)?;
            }
            if exists(&j.to) {
                // The final name was taken: keep the checked copy in the removed store.
                clear_journal(hub_game_dir)?;
                let kind = kind_of(fin, kinds, hub_game_dir);
                if let Ok(name) = stash(&j.to, &kind, roots, hub_game_dir) {
                    notes.push(format!("A copy of \"{name}\" could not take its place and was moved to Removed mods."));
                }
            } else if j.op != JournalOp::Add && exists(fin) && exists(&j.from) {
                if same_content(fin, &j.from) {
                    delete_original(&j.from)?;
                    notes.push(format!("An interrupted move of \"{}\" was finished.", shown(fin)));
                } else {
                    notes.push(format!(
                        "An interrupted move left \"{}\" in two places ({} and {}); both were kept.",
                        shown(fin),
                        j.from.display(),
                        fin.display()
                    ));
                }
            } else if exists(fin) {
                notes.push(format!("An interrupted change of \"{}\" was finished.", shown(fin)));
            }
            post(&mut notes);
        }
        (Stage::Copied, None) | (Stage::Done, _) => post(&mut notes),
    }
    clear_journal(hub_game_dir)?;
    Ok(notes)
}

/// Finishes or undoes an operation interrupted by a crash, at start-up, before any other mod
/// operation. Never deletes player data:
/// - `Copying` of a move: if `from` still exists, the partial `to` is moved to the removed
///   store (not deleted) and `from` stays; if `from` is gone (a rename happened), nothing to undo;
/// - `Copying` of an add: the half-copied `.recomp-hub-adding-*` entry is moved to the removed
///   store;
/// - `Copied`: the operation is finished (rename to the final name, or the checked original
///   deleted for a cross-volume move only when `to` is still complete);
/// - leftover `.recomp-hub-adding-*` entries in kind folders without a journal are moved to the
///   removed store.
///
/// Returns notes for the player (empty when nothing was interrupted). A journal is handled even
/// when the manifest no longer describes mods (its paths are absolute and confined to the store
/// and the folders named in it); without a journal and without `[mods]` it does nothing.
pub fn recover(ctx: &GameContext, hub_game_dir: &Path) -> Result<Vec<String>, ModError> {
    let kinds = if crate::is_configured(ctx) { crate::Kind::all(ctx, hub_game_dir).unwrap_or_default() } else { Vec::new() };
    recover_kinds(&kinds, hub_game_dir)
}

/// [`recover`] for already resolved kinds.
pub(crate) fn recover_kinds(kinds: &[Kind], hub_game_dir: &Path) -> Result<Vec<String>, ModError> {
    let store_root = store::root(hub_game_dir);
    let mut roots: Vec<&Path> = vec![&store_root];
    for k in kinds {
        roots.push(&k.folder);
        roots.push(&k.mods_dir);
    }
    let mut notes = Vec::new();
    match read_journal(hub_game_dir) {
        Ok(Some(j)) => notes.extend(recover_journal(&j, kinds, &roots, hub_game_dir)?),
        Ok(None) => {}
        Err(e) => notes.push(e.to_string()),
    }
    // Leftover copies without a journal.
    for k in kinds {
        for dir in [&k.folder, &k.disabled_dir] {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            let leftovers: Vec<PathBuf> = rd
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(ADDING_PREFIX)))
                .map(|e| e.path())
                .collect();
            for path in leftovers {
                match stash(&path, k.id(), &roots, hub_game_dir) {
                    Ok(name) => notes.push(format!(
                        "An unfinished copy of \"{name}\" was found and moved to Removed mods."
                    )),
                    Err(e) => notes.push(format!("An unfinished copy at {} could not be moved away: {e}", path.display())),
                }
            }
        }
    }
    // Leftover copies inside removed entries (a move into the store that stopped before its
    // copy took its name): listed as their own removed entry, never deleted. An entry left
    // holding only its removed.json is Recomp Hub's own metadata and goes.
    let removed = store::removed_dir(hub_game_dir);
    let entries: Vec<PathBuf> = std::fs::read_dir(&removed)
        .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    for dir in entries {
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() && !crate::check::is_link(&m) => {}
            _ => continue,
        }
        let leftovers: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(ADDING_PREFIX)))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default();
        if leftovers.is_empty() {
            continue;
        }
        let kind = kind_of(&leftovers[0], kinds, hub_game_dir);
        for path in leftovers {
            match stash(&path, &kind, &roots, hub_game_dir) {
                Ok(name) => notes.push(format!("An unfinished copy of \"{name}\" was found and moved to Removed mods.")),
                Err(e) => notes.push(format!("An unfinished copy at {} could not be moved away: {e}", path.display())),
            }
        }
        store::remove_empty_entry(&dir);
    }
    Ok(notes)
}

/// Moves `from` to `to` (which must not exist; its parent is created): `fs::rename` when it
/// works (same volume), otherwise a recursive copy of regular files and folders (links refused)
/// to a hidden `.recomp-hub-adding-*` name next to `to`, a check that file count and total size
/// of the copy equal `from` (zips: SHA-256 too, given by `checked`), a rename to `to`, and only
/// then deletion of `from`. Both paths are confined to `roots` first. `journal` (its `op` and
/// `started_unix`) is written before the first change and its stage advanced; the caller
/// removes it after its own read-back. Returns the count of what was moved.
pub fn move_entry(
    from: &Path,
    to: &Path,
    roots: &[&Path],
    hub_game_dir: &Path,
    journal: Journal,
    checked: Option<&Checked>,
    cancel: &AtomicBool,
) -> Result<crate::scan::Count, ModError> {
    let mut journal = journal;
    crate::confine(from, roots)?;
    crate::confine(to, roots)?;
    let meta = std::fs::symlink_metadata(from).map_err(|_| ModError::NotFound { name: from.display().to_string() })?;
    if crate::check::is_link(&meta) {
        return Err(ModError::Refused(format!("{} is a link; links are never moved.", from.display())));
    }
    if exists(to) {
        return Err(ModError::Exists { name: file_name_of(to)? });
    }
    let parent = to.parent().ok_or_else(|| ModError::Outside(to.to_path_buf()))?;
    std::fs::create_dir_all(parent)?;
    crate::confine(parent, roots)?;

    journal.from = from.to_path_buf();
    journal.to = to.to_path_buf();
    journal.final_path = None;
    journal_stage(hub_game_dir, &mut journal, Stage::Copying)?;
    match rename_between(from, to) {
        Ok(()) => {
            journal_stage(hub_game_dir, &mut journal, Stage::Done)?;
            // A player's folder may hold links (moved as they are); then the count is unknown.
            return Ok(count_entry(to).unwrap_or(Count { files: 0, size: 0, folders: 0, complete: false }));
        }
        Err(e) if is_cross_device(&e) => {}
        Err(e) => {
            clear_journal(hub_game_dir)?;
            return Err(e.into());
        }
    }

    // Different volumes: copy, check, rename into place, then delete the original.
    let source_count = count_entry(from)?;
    ensure_space(parent, source_count.size.saturating_add(SPACE_MARGIN))?;
    let staging = parent.join(format!("{ADDING_PREFIX}{}", file_name_of(to)?));
    crate::confine(&staging, roots)?;
    if exists(&staging) {
        clear_journal(hub_game_dir)?;
        return Err(ModError::Refused(format!(
            "An earlier copy of \"{}\" was interrupted; restart Recomp Hub so it can clean it up.",
            file_name_of(to)?
        )));
    }
    journal.to = staging.clone();
    journal.final_path = Some(to.to_path_buf());
    journal_stage(hub_game_dir, &mut journal, Stage::Copying)?;
    let sha = checked.and_then(|c| c.sha256);
    let copied = copy_checked(from, &staging, Limits::default(), sha, cancel).and_then(|c| {
        if c.files == source_count.files && c.size == source_count.size && c.folders == source_count.folders {
            Ok(c)
        } else {
            Err(ModError::Verify(format!("the copy of {} differs from the original.", from.display())))
        }
    });
    let count = match copied {
        Ok(c) => c,
        Err(e) => {
            discard_partial(&staging);
            clear_journal(hub_game_dir)?;
            return Err(e);
        }
    };
    // Until the copy holds its final name the original is untouched: if recording that stage or
    // the rename fails, the hidden copy (ours) is dropped and nothing is left to recover.
    if let Err(e) = journal_stage(hub_game_dir, &mut journal, Stage::Copied)
        .and_then(|()| std::fs::rename(&staging, to).map_err(ModError::from))
    {
        if !crashed(&e) && exists(&staging) && !exists(to) {
            discard_partial(&staging);
            clear_journal(hub_game_dir)?;
        }
        return Err(e);
    }
    // Delete the original only now that the checked copy holds its final name.
    if !same_content(to, from) {
        return Err(ModError::Verify(format!("the copy at {} changed before the original was removed.", to.display())));
    }
    delete_original(from)?;
    journal_stage(hub_game_dir, &mut journal, Stage::Done)?;
    Ok(count)
}

/// Unix: clears the executable, set-user-id and set-group-id bits of a copied regular file, so a
/// mod's file never becomes a program the system would run. Nothing to do elsewhere.
#[cfg(unix)]
fn make_not_runnable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path)?;
    let mode = meta.permissions().mode();
    if meta.is_file() && mode & 0o7111 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & !0o7111 & 0o7777))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_not_runnable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Unix: whether a copied file still has an executable, set-user-id or set-group-id bit
/// (checked after [`make_not_runnable`], never assumed). Always false elsewhere.
fn still_runnable(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o7111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

/// Copies `from` to `to` (must not exist) without following links, within `limits`, and checks
/// the copy (count and size; `sha256` when given, for a single file). The source is only read.
/// Copied files never keep executable bits (unix): they are cleared and the copy is checked.
pub fn copy_checked(from: &Path, to: &Path, limits: Limits, sha256: Option<[u8; 32]>, cancel: &AtomicBool) -> Result<crate::scan::Count, ModError> {
    let runnable = |path: &Path| ModError::Verify(format!("{} could not be made non-executable.", path.display()));
    let meta = std::fs::symlink_metadata(from)?;
    if crate::check::is_link(&meta) {
        return Err(ModError::Refused(format!("{} is a link; links are never copied.", from.display())));
    }
    if exists(to) {
        return Err(ModError::Exists { name: file_name_of(to)? });
    }
    if meta.is_file() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ModError::Cancelled);
        }
        std::fs::copy(from, to)?;
        make_not_runnable(to)?;
        let copied = std::fs::symlink_metadata(to)?;
        if !copied.is_file() || copied.len() != meta.len() {
            return Err(ModError::Verify(format!("the copy of {} has a different size.", from.display())));
        }
        if still_runnable(&copied) {
            return Err(runnable(to));
        }
        if let Some(expected) = sha256
            && crate::check::sha256_file(to, cancel)? != expected
        {
            return Err(ModError::Verify(format!("the copy of {} differs from the original.", from.display())));
        }
        return Ok(Count { files: 1, size: meta.len(), folders: 0, complete: true });
    }
    if !meta.is_dir() {
        return Err(ModError::Refused(format!("{} is not a regular file or folder.", from.display())));
    }
    std::fs::create_dir(to)?;
    let source = crate::check::walk_strict(from, limits, cancel, &mut |rel, path, meta| {
        let mut target = to.to_path_buf();
        for part in rel.split('/') {
            target.push(part);
        }
        if meta.is_dir() {
            std::fs::create_dir(&target)?;
        } else {
            std::fs::copy(path, &target)?;
            make_not_runnable(&target)?;
        }
        Ok(())
    })?;
    let copy = crate::check::walk_strict(to, limits, cancel, &mut |_, path, meta| {
        if still_runnable(meta) { Err(runnable(path)) } else { Ok(()) }
    })?;
    if (copy.files, copy.size, copy.folders) != (source.files, source.size, source.folders) {
        return Err(ModError::Verify(format!(
            "the copy of {} has {} files and {} bytes, the original {} and {}.",
            from.display(),
            copy.files,
            copy.size,
            source.files,
            source.size
        )));
    }
    Ok(Count { files: copy.files, size: copy.size, folders: copy.folders, complete: true })
}

/// Refuses with [`ModError::DiskSpace`] unless the volume of `dir` (or its nearest existing
/// ancestor) has `needed` bytes free.
pub fn ensure_space(dir: &Path, needed: u64) -> Result<(), ModError> {
    let mut probe = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let free = fs4::available_space(&probe)?;
    if free < needed {
        let mb = |b: u64| b.div_ceil(1024 * 1024);
        return Err(ModError::DiskSpace { needed_mb: mb(needed), free_mb: free / (1024 * 1024) });
    }
    Ok(())
}

#[cfg(test)]
mod tests;

/// Copies never stay runnable (unix permission bits).
#[cfg(all(test, unix))]
mod permission_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn copies_lose_their_executable_bits() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.bin"), b"data").unwrap();
        std::fs::write(src.join("sub").join("b.bin"), b"more").unwrap();
        std::fs::set_permissions(src.join("a.bin"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(src.join("sub").join("b.bin"), std::fs::Permissions::from_mode(0o6775)).unwrap();
        let to = dir.path().join("copy");
        copy_checked(&src, &to, Limits::default(), None, &AtomicBool::new(false)).unwrap();
        assert_eq!(mode(&to.join("a.bin")), 0o644);
        assert_eq!(mode(&to.join("sub").join("b.bin")) & 0o7111, 0);
        // Folders stay enterable.
        assert_ne!(mode(&to.join("sub")) & 0o100, 0);
        // The source is unchanged.
        assert_eq!(mode(&src.join("a.bin")), 0o755);
        // A single file.
        let one = dir.path().join("one.dds");
        std::fs::write(&one, b"DDS ").unwrap();
        std::fs::set_permissions(&one, std::fs::Permissions::from_mode(0o777)).unwrap();
        let copied = dir.path().join("copied.dds");
        copy_checked(&one, &copied, Limits::default(), None, &AtomicBool::new(false)).unwrap();
        assert_eq!(mode(&copied) & 0o111, 0);
    }

    #[test]
    fn an_added_mod_is_not_runnable() {
        let dir = tempfile::tempdir().unwrap();
        let kind = crate::check::tests::files_kind(dir.path());
        std::fs::create_dir_all(&kind.folder).unwrap();
        let src = dir.path().join("downloads").join("Mod");
        crate::check::tests::write_folder(&src, &[("data/a.bin", b"plain")]);
        std::fs::set_permissions(src.join("data/a.bin"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let added = add(&kind, &dir.path().join("hub"), &src, OnExisting::Refuse, false, &AtomicBool::new(false)).unwrap();
        assert_eq!(mode(&added.added.path.join("data/a.bin")) & 0o111, 0);
    }
}
