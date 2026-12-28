//! The install transaction, rollback and recovery. docs/PHASE2_DESIGN.md "Transaction".
//!
//! Work folder `<game_dir>/.recomp-hub/` (same drive as the game, so every step is a rename):
//!
//! ```text
//! staging/<tag>/                extracted package
//! backup/                       the files the last update replaced (relative paths) + backup.json
//! backup-next/                  the backup being built by the running install
//! retired/<n>/                  a launcher that was replaced while it ran (removed at a later start)
//! update.lock                   locked while a transaction runs
//! removed/                      files moved aside by a running rollback
//! journal.json                  { kind, state: installing|rolling-back|committed|rolled-back, from, to }
//! journal.log                   one line per step: "mv\t<src>\t<dst>" or "mkdir\t<dir>"
//! install.json                  InstallRecord of the version Recomp Hub installed last
//! ```
//!
//! Each `journal.log` line is written and flushed to disk just before its step runs, so after a
//! crash every step that may have happened is in the log. Undo reads the log backwards and
//! renames `dst` back to `src`; a step whose `dst` is missing while its `src` exists never ran
//! (or was already undone) and is skipped. Every path in the log is relative to the game folder
//! with `/` separators.

use crate::github::{Candidate, GitHub};
use crate::launcher;
use crate::preserve::PreserveSet;
use crate::{Stage, UpdateError};
use hub_core::GameContext;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const WORK: &str = ".recomp-hub";
const STAGING: &str = ".recomp-hub/staging";
const BACKUP: &str = ".recomp-hub/backup";
const BACKUP_NEXT: &str = ".recomp-hub/backup-next";
const REMOVED: &str = ".recomp-hub/removed";
const RETIRED: &str = ".recomp-hub/retired";
const LOCK: &str = ".recomp-hub/update.lock";
const JOURNAL: &str = ".recomp-hub/journal.json";
const JOURNAL_LOG: &str = ".recomp-hub/journal.log";
const INSTALL: &str = ".recomp-hub/install.json";
const INSTALL_NEW: &str = ".recomp-hub/install.json.new";
const INSTALL_OLD: &str = ".recomp-hub/install.json.old";
const UPDATE_LOG: &str = ".recomp-hub/update.log";
const BACKUP_INFO: &str = "backup.json";

/// What Recomp Hub installed: used to check the installation (diagnostics) and to know the
/// installed version when the game cannot print it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallRecord {
    pub version: String,
    pub tag: String,
    /// The asset installed, with its SHA-256.
    pub asset: String,
    pub asset_sha256: String,
    pub installed_unix: u64,
    /// Every file placed, relative path (`/`) -> lower-case hex SHA-256.
    pub files: std::collections::BTreeMap<String, String>,
}

impl InstallRecord {
    /// `<game_dir>/.recomp-hub/install.json`, None when missing or damaged.
    pub fn load(game_dir: &Path) -> Option<InstallRecord> {
        let bytes = fs::read(game_dir.join(INSTALL)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// Result of checking the files of an [`InstallRecord`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileCheck {
    pub checked: usize,
    pub missing: Vec<String>,
    pub changed: Vec<String>,
}

/// Hashes every file of the record (files changed on purpose, such as preserved ones, are never
/// in a record).
pub fn check_files(game_dir: &Path, record: &InstallRecord, cancel: &AtomicBool) -> FileCheck {
    let mut check = FileCheck::default();
    for (relative, expected) in &record.files {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let path = join(game_dir, relative);
        check.checked += 1;
        if !path.is_file() {
            check.missing.push(relative.clone());
            continue;
        }
        match hash_file(&path) {
            Ok(found) if found.eq_ignore_ascii_case(expected) => {}
            Ok(_) => check.changed.push(relative.clone()),
            Err(_) => check.missing.push(relative.clone()),
        }
    }
    check
}

/// The file name of the program the game is launched with on this system (the first of
/// `launch.<system>.program` that exists in the game folder, else the first one).
pub fn program_file_name(ctx: &GameContext) -> Option<String> {
    let program = ctx.manifest.launch_program()?;
    let chosen = program.program.iter().find(|name| ctx.game_dir.join(name).is_file()).or_else(|| program.program.first())?;
    Path::new(chosen).file_name().map(|n| n.to_string_lossy().into_owned())
}

/// Runs the installed program with `updates.version_args` (at most 10 seconds, no window,
/// stdin closed, output capped at 4 KiB) and parses the first output line as a version.
pub fn version_from_program(ctx: &GameContext) -> Option<String> {
    let args = ctx.manifest.updates.as_ref()?.version_args.as_ref()?;
    let program = ctx.manifest.launch_program()?;
    let path = hub_core::launch::find_program(ctx, program).ok()?;
    let mut command = std::process::Command::new(path);
    command.args(args).current_dir(&ctx.game_dir);
    let no_inputs = BTreeMap::new();
    for (key, value) in &ctx.manifest.launch.env {
        if let Ok(value) = ctx.expand(value, &no_inputs) {
            command.env(key, value);
        }
    }
    let (_, line) = launcher::first_line(&mut command)?;
    let line = line.trim().to_string();
    crate::version::Version::parse(&line).map(|_| line)
}

/// Download -> verify -> extract (or stage the single file) -> transaction -> verify ->
/// version check -> commit. See module docs and the design.
pub fn run_update(
    ctx: &GameContext,
    github: &GitHub,
    candidate: &Candidate,
    work_dir: &Path,
    on_stage: &mut dyn FnMut(Stage),
    cancel: &AtomicBool,
) -> Result<InstallRecord, UpdateError> {
    let game_dir = &ctx.game_dir;
    let asset = &candidate.asset;
    let updates = ctx.manifest.updates.as_ref().ok_or(UpdateError::NotConfigured)?;
    let expected_sha = asset.sha256.clone().ok_or_else(|| UpdateError::NoChecksum(asset.name.clone()))?;
    let program = program_file_name(ctx).ok_or_else(|| UpdateError::NoAsset("no program for this system".into()))?;
    let kind = crate::archive::Kind::from_name(&asset.name);
    if candidate.archive && kind.is_none() {
        return Err(UpdateError::NoAsset(asset.name.clone()));
    }

    // An interrupted earlier update is undone before anything else changes.
    recover(game_dir)?;

    fs::create_dir_all(work_dir)?;
    crate::download::check_space(game_dir, crate::download::space_needed(asset.size))?;
    crate::download::check_space(work_dir, asset.size.saturating_add(crate::download::SPACE_MARGIN))?;

    let tag_folder = sanitize_tag(&candidate.release.tag);
    let download_dir = work_dir.join(&tag_folder);
    fs::create_dir_all(&download_dir)?;
    let downloaded = crate::download::fetch(
        github,
        asset,
        &download_dir,
        &mut |done, total| on_stage(Stage::Downloading { done, total }),
        cancel,
    )?;
    if cancel.load(Ordering::Relaxed) {
        return Err(UpdateError::Cancelled);
    }
    on_stage(Stage::Verifying);
    if let Some(key) = &updates.signing_key {
        let signature = candidate
            .signature
            .as_ref()
            .ok_or_else(|| UpdateError::Signature(format!("{}{} is missing", asset.name, updates.signature_suffix)))?;
        crate::download::verify_signature(github, signature, &downloaded, key)?;
    }

    // Stage the package next to the game, so installing is a series of renames.
    // What cannot be removed (a launcher still running from there after an undone update) stays;
    // the package then gets a folder of its own.
    let _ = remove_tree(&game_dir.join(STAGING));
    fs::create_dir_all(game_dir.join(STAGING))?;
    let staging = (0..100)
        .map(|n| if n == 0 { tag_folder.clone() } else { format!("{tag_folder}-{n}") })
        .map(|name| game_dir.join(STAGING).join(name))
        .find(|path| path.symlink_metadata().is_err())
        .ok_or_else(|| UpdateError::Io("The update's work folder could not be cleared.".into()))?;
    let staged = stage_package(&downloaded, kind.filter(|_| candidate.archive), &staging, &program, &expected_sha, on_stage, cancel);
    let (root, files) = match staged {
        Ok(v) => v,
        Err(e) => {
            let _ = remove_tree(&game_dir.join(STAGING));
            return Err(e);
        }
    };
    if cancel.load(Ordering::Relaxed) {
        let _ = remove_tree(&game_dir.join(STAGING));
        return Err(UpdateError::Cancelled);
    }

    let inputs: Vec<PathBuf> = work_dir
        .parent()
        .map(|game_hub| hub_core::state::load_json::<hub_core::GameState>(&game_hub.join("state.json")))
        .map(|state| hub_core::launch::input_paths(&state).into_values().collect())
        .unwrap_or_default();
    let info = PackageInfo {
        version: candidate.release.tag.clone(),
        tag: candidate.release.tag.clone(),
        asset: asset.name.clone(),
        asset_sha256: expected_sha,
    };
    let result = install_staged(ctx, &root, &files, &info, &inputs, &Launcher::running(game_dir), on_stage, None);
    // After a failed undo the staging folder may hold files the next recover puts back.
    if !unfinished(game_dir) {
        let _ = remove_tree(&game_dir.join(STAGING));
    }
    if result.is_ok() {
        let _ = fs::remove_file(&downloaded);
        let _ = fs::remove_dir(&download_dir);
    }
    result
}

/// Extracts (or copies the single program file) into `staging`. Returns the package root and
/// its files relative to that root with their SHA-256.
fn stage_package(
    downloaded: &Path,
    kind: Option<crate::archive::Kind>,
    staging: &Path,
    program: &str,
    expected_sha: &str,
    on_stage: &mut dyn FnMut(Stage),
    cancel: &AtomicBool,
) -> Result<(PathBuf, Vec<(String, String)>), UpdateError> {
    match kind {
        Some(kind) => {
            let entries = crate::archive::extract(
                downloaded,
                kind,
                staging,
                crate::archive::Limits::default(),
                &mut |done, total| on_stage(Stage::Extracting { done, total }),
                cancel,
            )
            .map_err(|e| match e {
                crate::archive::ArchiveError::Cancelled => UpdateError::Cancelled,
                other => UpdateError::Archive(other.to_string()),
            })?;
            let root = crate::archive::package_root(staging, program).ok_or_else(|| UpdateError::NoProgramInPackage(program.to_string()))?;
            let prefix = relative_slash(staging, &root).ok_or_else(|| UpdateError::NoProgramInPackage(program.to_string()))?;
            let files = entries
                .into_iter()
                .filter_map(|e| {
                    if prefix.is_empty() {
                        Some((e.path, e.sha256))
                    } else {
                        e.path.strip_prefix(&format!("{prefix}/")).map(|rest| (rest.to_string(), e.sha256))
                    }
                })
                .collect();
            Ok((root, files))
        }
        None => {
            fs::create_dir_all(staging)?;
            let target = staging.join(program);
            fs::copy(downloaded, &target)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&target, fs::Permissions::from_mode(0o755))?;
            }
            let sha = hash_file(&target)?;
            if !sha.eq_ignore_ascii_case(expected_sha) {
                return Err(UpdateError::Integrity(format!("{program} changed while it was copied")));
            }
            Ok((staging.to_path_buf(), vec![(program.to_string(), sha)]))
        }
    }
}

/// Puts back the previous version from `backup/` (and moves aside the files the update added
/// that the old version did not have). Returns the restored version.
pub fn rollback(game_dir: &Path, on_stage: &mut dyn FnMut(Stage)) -> Result<Option<String>, UpdateError> {
    rollback_with(game_dir, &Launcher::running(game_dir), on_stage)
}

fn rollback_with(game_dir: &Path, launcher: &Launcher, on_stage: &mut dyn FnMut(Stage)) -> Result<Option<String>, UpdateError> {
    recover(game_dir)?;
    let info = read_backup_info(game_dir).ok_or(UpdateError::NoBackup)?;
    let current = InstallRecord::load(game_dir).map(|r| r.version);
    let mut tx = Tx::begin(game_dir, Kind::Rollback, current, info.version.clone(), None)?;
    match rollback_steps(&mut tx, &info, launcher, on_stage).and_then(|()| tx.commit()) {
        Ok(()) => {
            if info.replaced.iter().chain(&info.added).any(|rel| launcher.is(rel) || is_manifest(rel)) {
                launcher::mark_replaced();
            }
            finish_commit(game_dir, Kind::Rollback);
            // Folders the update created, now empty again (newest first).
            for dir in info.created_dirs.iter().rev() {
                if check_rel(dir).is_ok() {
                    let _ = fs::remove_dir(join(game_dir, dir));
                }
            }
            Ok(info.version)
        }
        Err(e) => Err(tx.abort(e)),
    }
}

fn rollback_steps(tx: &mut Tx, info: &BackupInfo, launcher: &Launcher, on_stage: &mut dyn FnMut(Stage)) -> Result<(), UpdateError> {
    let game_dir = tx.game_dir.clone();
    let total = (info.added.len() + info.replaced.len()) as u64;
    let mut done = 0;
    for rel in &info.added {
        check_rel(rel)?;
        let path = join(&game_dir, rel);
        // A launcher the update brought stays while it is the one running: the player needs it.
        if !launcher.is(rel) && path.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
            tx.mv(rel, &format!("{REMOVED}/{rel}"))?;
        }
        done += 1;
        on_stage(Stage::Installing { done, total });
    }
    for rel in &info.replaced {
        check_rel(rel)?;
        let saved = format!("{BACKUP}/{rel}");
        if !join(&game_dir, &saved).is_file() {
            return Err(UpdateError::InstallFailed(format!("the backup of {rel} is missing")));
        }
        let path = join(&game_dir, rel);
        match path.symlink_metadata() {
            Ok(m) if m.is_dir() => return Err(UpdateError::InstallFailed(format!("{rel} is now a folder"))),
            Ok(_) if launcher.is(rel) => tx.retire(rel)?,
            Ok(_) => tx.mv(rel, &format!("{REMOVED}/{rel}"))?,
            Err(_) => {}
        }
        tx.mv(&saved, rel)?;
        done += 1;
        on_stage(Stage::Installing { done, total });
    }
    tx.replace_install_record(info.install_record_before.as_ref())?;
    Ok(())
}

pub fn backup_version(game_dir: &Path) -> Option<String> {
    let info = read_backup_info(game_dir)?;
    Some(info.version.unwrap_or_else(|| "unknown".to_string()))
}

/// Undoes an install or rollback that did not reach its end (journal not `committed`).
pub fn recover(game_dir: &Path) -> Result<Option<String>, UpdateError> {
    let path = game_dir.join(JOURNAL);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let result = recover_journal(game_dir, &bytes);
    if result.is_ok() {
        // Replaced launchers are needed no more (one that still runs stays until a later start).
        let _ = remove_tree(&game_dir.join(RETIRED));
    }
    result
}

/// [`recover`] for a folder whose manifest was not read yet. An update cut off while it replaced
/// `recomp-hub.toml` leaves none, or one for another launcher, so the game could not be opened
/// and never repaired. Does nothing unless the transaction is known to have stopped: the journal
/// says its owner holds the lock file, and nobody does.
pub fn recover_before_load(game_dir: &Path) -> Result<Option<String>, UpdateError> {
    let interrupted = fs::read(game_dir.join(JOURNAL))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Journal>(&bytes).ok())
        .is_some_and(|j| j.locked && (j.state == STATE_INSTALLING || j.state == STATE_ROLLING_BACK));
    if !interrupted {
        return Ok(None);
    }
    // A lock can outlive its owner for a moment: Windows may release it late, and on Linux a program
    // that is just being started still holds a copy.
    match lock_work(game_dir, Duration::from_secs(1)) {
        Ok(Some(_lock)) => recover(game_dir),
        _ => Ok(None),
    }
}

fn recover_journal(game_dir: &Path, bytes: &[u8]) -> Result<Option<String>, UpdateError> {
    let journal: Journal = serde_json::from_slice(bytes)
        .map_err(|_| UpdateError::Io("The update journal is damaged. Run Repair or reinstall the game.".into()))?;
    match journal.state.as_str() {
        STATE_COMMITTED => {
            finish_commit(game_dir, journal.kind);
            Ok(None)
        }
        STATE_INSTALLING | STATE_ROLLING_BACK => {
            undo_log(game_dir).map_err(|e| {
                UpdateError::RollbackFailed("an earlier update was interrupted".into(), e.to_string())
            })?;
            cleanup_after_undo(game_dir);
            write_journal(game_dir, &Journal { state: STATE_ROLLED_BACK.into(), ..journal.clone() })?;
            Ok(Some(match journal.kind {
                Kind::Install => "An unfinished update was undone; the previous version is back.".to_string(),
                Kind::Rollback => "An unfinished return to the previous version was undone; nothing changed.".to_string(),
            }))
        }
        _ => {
            let _ = remove_tree(&game_dir.join(STAGING));
            Ok(None)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The install transaction.

/// What is being installed (recorded in the InstallRecord).
#[derive(Debug, Clone)]
pub(crate) struct PackageInfo {
    pub version: String,
    pub tag: String,
    pub asset: String,
    pub asset_sha256: String,
}

/// The running launcher, as far as a transaction needs it.
pub(crate) struct Launcher {
    /// Its path relative to the game folder, lower case; None when it runs from elsewhere (then
    /// a launcher in the game folder is a file like any other).
    relative: Vec<String>,
    /// Whether a staged launcher may replace it.
    starts: fn(&Path) -> bool,
}

impl Launcher {
    fn running(game_dir: &Path) -> Launcher {
        let relative = launcher::program_path().map(|p| crate::preserve::relative_inside(game_dir, p)).unwrap_or_default();
        Launcher { relative, starts: launcher::starts }
    }

    fn is(&self, rel: &str) -> bool {
        self.relative.contains(&rel.to_lowercase())
    }
}

fn is_manifest(rel: &str) -> bool {
    rel.eq_ignore_ascii_case(hub_manifest::FILE_NAME)
}

/// Installs the files of `staged_root` (inside `<game_dir>/.recomp-hub/staging/`) as one
/// transaction. `files` are relative to `staged_root` with their SHA-256. `crash_after` (tests)
/// stops after that many logged steps without undoing anything, as a crash would.
#[allow(clippy::too_many_arguments)] // one caller besides the tests
pub(crate) fn install_staged(
    ctx: &GameContext,
    staged_root: &Path,
    files: &[(String, String)],
    info: &PackageInfo,
    inputs: &[PathBuf],
    launcher: &Launcher,
    on_stage: &mut dyn FnMut(Stage),
    crash_after: Option<usize>,
) -> Result<InstallRecord, UpdateError> {
    let game_dir = &ctx.game_dir;
    if unfinished(game_dir) {
        return Err(UpdateError::Io("An earlier update was not finished. Restart Recomp Hub and try again.".into()));
    }
    let staged_rel = relative_slash(game_dir, staged_root)
        .filter(|r| r.to_lowercase().starts_with(&format!("{STAGING}/")))
        .ok_or_else(|| UpdateError::InstallFailed("the package is not in the staging folder".into()))?;
    let preserve = PreserveSet::for_game(ctx, inputs);

    let mut plan: Vec<(String, String)> = Vec::new();
    let mut notes = Vec::new();
    let mut new_launcher = None;
    let mut new_manifest = None;
    for (rel, sha) in files {
        let rel = normalise(rel);
        check_rel(&rel)?;
        if preserve.contains(&rel) {
            notes.push(format!("kept {rel}: preserved"));
        } else if launcher.is(&rel) {
            new_launcher = Some((rel, sha.to_lowercase()));
        } else if is_manifest(&rel) {
            new_manifest = Some((rel, sha.to_lowercase()));
        } else {
            plan.push((rel, sha.to_lowercase()));
        }
    }
    plan.sort();
    // The launcher's own files go last, so a crash before them leaves a launcher that can undo
    // the rest, and the manifest after the launcher that reads it.
    let mut own: Vec<(String, String)> = Vec::new();
    if let Some((rel, sha)) = new_launcher {
        let staged = join(staged_root, &rel);
        #[cfg(unix)]
        make_runnable(&staged);
        if (launcher.starts)(&staged) {
            own.push((rel, sha));
        } else {
            notes.push(format!("kept {rel}: the package's launcher does not start on this system"));
        }
    }
    if let Some((rel, sha)) = new_manifest {
        match launcher::manifest_problem(ctx, &join(staged_root, &rel), !own.is_empty()) {
            None => own.push((rel, sha)),
            Some(why) => notes.push(format!("skipped {rel}: {why}")),
        }
    }
    if plan.is_empty() && own.is_empty() {
        return Err(UpdateError::InstallFailed("the package has no files to install".into()));
    }

    let from = crate::installed_version(ctx);
    let record_before = InstallRecord::load(game_dir);
    remove_tree(&game_dir.join(BACKUP_NEXT))?;
    let _ = fs::remove_file(game_dir.join(INSTALL_NEW));
    let _ = fs::remove_file(game_dir.join(INSTALL_OLD));
    let mut tx = Tx::begin(game_dir, Kind::Install, from.clone(), Some(info.version.clone()), crash_after)?;
    log_notes(game_dir, &info.tag, &notes);

    let mut replaced = Vec::new();
    let mut added = Vec::new();
    let total = (plan.len() + own.len()) as u64;
    let mut done = 0;
    let steps = install_steps(&mut tx, &staged_rel, &plan, launcher, &mut replaced, &mut added, &mut || {
        done += 1;
        on_stage(Stage::Installing { done, total });
    });
    let result = steps.and_then(|()| {
        check_placed(game_dir, &plan)?;
        if ctx.manifest.updates.as_ref().is_some_and(|u| u.version_args.is_some()) {
            on_stage(Stage::CheckingVersion);
            match version_from_program(ctx) {
                None => return Err(UpdateError::InstallFailed("the new version did not report its version".into())),
                Some(found) if !crate::version::same(&found, &info.tag) => {
                    return Err(UpdateError::VersionMismatch { expected: info.tag.clone(), found });
                }
                Some(_) => {}
            }
        }
        install_steps(&mut tx, &staged_rel, &own, launcher, &mut replaced, &mut added, &mut || {
            done += 1;
            on_stage(Stage::Installing { done, total });
        })?;
        check_placed(game_dir, &own)?;
        let backup = BackupInfo {
            version: from.clone(),
            replaced: replaced.clone(),
            added: added.clone(),
            install_record_before: record_before.clone(),
            created_dirs: tx.created_dirs.iter().filter(|d| !d.eq_ignore_ascii_case(WORK) && !d.to_lowercase().starts_with(&format!("{WORK}/"))).cloned().collect(),
        };
        fs::create_dir_all(game_dir.join(BACKUP_NEXT))?;
        write_atomic(&game_dir.join(BACKUP_NEXT).join(BACKUP_INFO), &serde_json::to_vec_pretty(&backup).map_err(io_other)?)?;
        let record = InstallRecord {
            version: info.version.clone(),
            tag: info.tag.clone(),
            asset: info.asset.clone(),
            asset_sha256: info.asset_sha256.clone(),
            installed_unix: hub_core::launch::unix_now(),
            // Without the launcher's own files: the player may put a newer launcher there.
            files: plan.iter().cloned().collect(),
        };
        tx.replace_install_record(Some(&record))?;
        Ok(record)
    });
    match result.and_then(|record| tx.commit().map(|()| record)) {
        Ok(record) => {
            if !own.is_empty() {
                launcher::mark_replaced();
            }
            finish_commit(game_dir, Kind::Install);
            Ok(record)
        }
        Err(e) if tx.crashed => Err(e),
        // Not committed (a step, the checks or the journal write failed): undo everything.
        Err(e) => Err(tx.abort(e)),
    }
}

/// Every placed file must be exactly the staged one.
fn check_placed(game_dir: &Path, plan: &[(String, String)]) -> Result<(), UpdateError> {
    for (rel, sha) in plan {
        let found = hash_file(&join(game_dir, rel)).map_err(|e| UpdateError::InstallFailed(format!("{rel}: {e}")))?;
        if found != *sha {
            return Err(UpdateError::InstallFailed(format!("{rel} was not written correctly")));
        }
    }
    Ok(())
}

/// The launcher was running, so the player could start it: a package that lost the permission
/// (a zip made on Windows) must not take that away.
#[cfg(unix)]
fn make_runnable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
}

fn install_steps(
    tx: &mut Tx,
    staged_rel: &str,
    plan: &[(String, String)],
    launcher: &Launcher,
    replaced: &mut Vec<String>,
    added: &mut Vec<String>,
    placed: &mut dyn FnMut(),
) -> Result<(), UpdateError> {
    let game_dir = tx.game_dir.clone();
    for (rel, _) in plan {
        let source = format!("{staged_rel}/{rel}");
        if !join(&game_dir, &source).symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(UpdateError::InstallFailed(format!("{rel} is missing from the package")));
        }
        match join(&game_dir, rel).symlink_metadata() {
            Ok(m) if m.is_dir() => {
                return Err(UpdateError::InstallFailed(format!("{rel} is a folder in the game but a file in the update")));
            }
            Ok(_) => {
                if launcher.is(rel) {
                    // A running program can be renamed but, on Windows, not deleted, nor can a
                    // folder holding it be renamed: the backup gets a copy instead.
                    tx.copy(rel, &format!("{BACKUP_NEXT}/{rel}"))?;
                    tx.retire(rel)?;
                } else {
                    tx.mv(rel, &format!("{BACKUP_NEXT}/{rel}"))?;
                }
                replaced.push(rel.clone());
            }
            Err(_) => added.push(rel.clone()),
        }
        tx.mv(&source, rel)?;
        placed();
    }
    Ok(())
}

/// After `committed`: keep the new backup (install) or drop the used one (rollback), and remove
/// the work files. Safe to repeat (recover calls it again after a crash here).
fn finish_commit(game_dir: &Path, kind: Kind) {
    match kind {
        Kind::Install => {
            if game_dir.join(BACKUP_NEXT).is_dir() && remove_tree(&game_dir.join(BACKUP)).is_ok() {
                let _ = fs::rename(game_dir.join(BACKUP_NEXT), game_dir.join(BACKUP));
            }
        }
        Kind::Rollback => {
            let _ = remove_tree(&game_dir.join(BACKUP));
            let _ = remove_tree(&game_dir.join(REMOVED));
        }
    }
    let _ = fs::remove_file(game_dir.join(INSTALL_OLD));
    let _ = fs::remove_file(game_dir.join(INSTALL_NEW));
    let _ = remove_tree(&game_dir.join(STAGING));
    let _ = fs::write(game_dir.join(JOURNAL_LOG), b"");
}

fn cleanup_after_undo(game_dir: &Path) {
    let _ = remove_tree(&game_dir.join(STAGING));
    let _ = fs::remove_file(game_dir.join(INSTALL_NEW));
    // Only folders are left there after a complete undo; anything else is kept.
    for dir in [BACKUP_NEXT, REMOVED, RETIRED] {
        let path = game_dir.join(dir);
        remove_empty_dirs(&path);
    }
}

// ---------------------------------------------------------------------------------------------
// Journal.

const STATE_INSTALLING: &str = "installing";
const STATE_ROLLING_BACK: &str = "rolling-back";
const STATE_COMMITTED: &str = "committed";
const STATE_ROLLED_BACK: &str = "rolled-back";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    Install,
    Rollback,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    #[serde(default)]
    kind: Kind,
    state: String,
    from: Option<String>,
    to: Option<String>,
    created_unix: u64,
    /// The transaction holds [`LOCK`] while it runs (versions before 0.3.0 did not).
    #[serde(default)]
    locked: bool,
}

/// `.recomp-hub/backup/backup.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupInfo {
    /// The version the backup holds (the one installed before the update), if known.
    version: Option<String>,
    replaced: Vec<String>,
    added: Vec<String>,
    install_record_before: Option<InstallRecord>,
    /// Folders of the game the update created (removed by a rollback when empty).
    #[serde(default)]
    created_dirs: Vec<String>,
}

/// Whether a journal says a transaction is still running (or was interrupted).
fn unfinished(game_dir: &Path) -> bool {
    match fs::read(game_dir.join(JOURNAL)) {
        Ok(bytes) => match serde_json::from_slice::<Journal>(&bytes) {
            Ok(j) => j.state == STATE_INSTALLING || j.state == STATE_ROLLING_BACK,
            Err(_) => true,
        },
        Err(_) => false,
    }
}

fn read_backup_info(game_dir: &Path) -> Option<BackupInfo> {
    let bytes = fs::read(game_dir.join(BACKUP).join(BACKUP_INFO)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_journal(game_dir: &Path, journal: &Journal) -> std::io::Result<()> {
    write_atomic(&game_dir.join(JOURNAL), &serde_json::to_vec_pretty(journal).map_err(io_other)?)
}

/// Takes the transaction lock, trying for `wait`. None: this file system has no locks. The lock
/// ends with the process, so a crash leaves none.
fn lock_work(game_dir: &Path, wait: Duration) -> Result<Option<File>, UpdateError> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(game_dir.join(LOCK))?;
    let started = Instant::now();
    loop {
        match fs4::FileExt::try_lock(&file) {
            Ok(()) => return Ok(Some(file)),
            Err(fs4::TryLockError::Error(_)) => return Ok(None),
            Err(fs4::TryLockError::WouldBlock) if started.elapsed() < wait => std::thread::sleep(Duration::from_millis(20)),
            Err(fs4::TryLockError::WouldBlock) => {
                return Err(UpdateError::Io("Another launcher is changing this game's files. Wait until it is finished.".into()));
            }
        }
    }
}

/// A running transaction: every change goes through [`Tx::mv`] so it can be undone.
struct Tx {
    game_dir: PathBuf,
    root: PathBuf,
    journal: Journal,
    log: File,
    steps: usize,
    crash_after: Option<usize>,
    crashed: bool,
    /// Folders created by this transaction (relative, in creation order).
    created_dirs: Vec<String>,
    /// Folders whose entries this transaction renamed (synced before commit on Unix).
    touched: std::collections::BTreeSet<PathBuf>,
    /// Copies made for the backup (removed when the transaction is undone).
    copies: Vec<String>,
    /// Held until the transaction ends.
    _lock: Option<File>,
}

impl Tx {
    fn begin(game_dir: &Path, kind: Kind, from: Option<String>, to: Option<String>, crash_after: Option<usize>) -> Result<Tx, UpdateError> {
        fs::create_dir_all(game_dir.join(WORK))?;
        let root = fs::canonicalize(game_dir)?;
        // Waits a moment: a process that is just starting can hold a copy of an old handle.
        let lock = lock_work(game_dir, Duration::from_secs(2))?;
        let state = match kind {
            Kind::Install => STATE_INSTALLING,
            Kind::Rollback => STATE_ROLLING_BACK,
        };
        let journal = Journal { kind, state: state.into(), from, to, created_unix: hub_core::launch::unix_now(), locked: lock.is_some() };
        // The log is emptied before the journal says a transaction runs, so an old log is never
        // undone by mistake.
        let log = File::create(game_dir.join(JOURNAL_LOG))?;
        log.sync_all()?;
        write_journal(game_dir, &journal)?;
        Ok(Tx {
            game_dir: game_dir.to_path_buf(),
            root,
            journal,
            log,
            steps: 0,
            crash_after,
            crashed: false,
            created_dirs: Vec::new(),
            touched: Default::default(),
            copies: Vec::new(),
            _lock: lock,
        })
    }

    fn record(&mut self, line: &str) -> Result<(), UpdateError> {
        if self.crash_after.is_some_and(|n| self.steps >= n) {
            self.crashed = true;
            return Err(UpdateError::Io("simulated crash".into()));
        }
        self.steps += 1;
        self.log.write_all(format!("{line}\n").as_bytes())?;
        self.log.sync_data()?;
        Ok(())
    }

    /// Creates the missing parent folders of `rel` (logged), checking they stay in the game folder.
    fn make_parents(&mut self, rel: &str) -> Result<(), UpdateError> {
        let parts: Vec<&str> = rel.split('/').collect();
        let mut current = String::new();
        for part in &parts[..parts.len() - 1] {
            if !current.is_empty() {
                current.push('/');
            }
            current.push_str(part);
            let path = join(&self.game_dir, &current);
            match path.symlink_metadata() {
                Ok(m) if m.is_dir() => {}
                Ok(m) if m.file_type().is_symlink() && path.is_dir() => {}
                Ok(_) => return Err(UpdateError::InstallFailed(format!("{current} is a file in the game but a folder in the update"))),
                Err(_) => {
                    self.record(&format!("mkdir\t{current}"))?;
                    fs::create_dir(&path).map_err(|e| UpdateError::InstallFailed(format!("could not create {current}: {e}")))?;
                    self.created_dirs.push(current.clone());
                    if let Some(parent) = path.parent() {
                        self.touched.insert(parent.to_path_buf());
                    }
                }
            }
        }
        if parts.len() > 1 {
            let parent = join(&self.game_dir, &parts[..parts.len() - 1].join("/"));
            let real = fs::canonicalize(&parent)?;
            if !real.starts_with(&self.root) {
                return Err(UpdateError::InstallFailed(format!("{} leads outside the game folder", parts[..parts.len() - 1].join("/"))));
            }
        }
        Ok(())
    }

    /// Renames `src` to `dst` (both relative to the game folder), logged first. Never replaces an
    /// existing `dst` (a rename would silently overwrite it, and undo could not bring it back).
    fn mv(&mut self, src: &str, dst: &str) -> Result<(), UpdateError> {
        self.make_parents(dst)?;
        if join(&self.game_dir, dst).symlink_metadata().is_ok() {
            return Err(UpdateError::InstallFailed(format!("{dst} is in the way")));
        }
        self.record(&format!("mv\t{src}\t{dst}"))?;
        for rel in [src, dst] {
            if let Some(parent) = join(&self.game_dir, rel).parent() {
                self.touched.insert(parent.to_path_buf());
            }
        }
        fs::rename(join(&self.game_dir, src), join(&self.game_dir, dst)).map_err(|e| move_error(src, &e))
    }

    /// Copies `src` to `dst` below the work folder. Not logged: undoing never needs it.
    fn copy(&mut self, src: &str, dst: &str) -> Result<(), UpdateError> {
        self.make_parents(dst)?;
        self.copies.push(dst.to_string());
        let (from, to) = (join(&self.game_dir, src), join(&self.game_dir, dst));
        let failed = |e: std::io::Error| UpdateError::InstallFailed(format!("could not back up {src}: {e}"));
        fs::copy(&from, &to).map_err(failed)?;
        if hash_file(&from).map_err(failed)? != hash_file(&to).map_err(failed)? {
            return Err(UpdateError::InstallFailed(format!("the backup of {src} was not written correctly")));
        }
        Ok(())
    }

    /// Moves the running launcher aside, to a place of its own below [`RETIRED`].
    fn retire(&mut self, rel: &str) -> Result<(), UpdateError> {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let free = (0..1000)
            .map(|n| format!("{RETIRED}/{n}/{name}"))
            .find(|to| join(&self.game_dir, to).symlink_metadata().is_err())
            .ok_or_else(|| UpdateError::InstallFailed("no place to move the launcher to".into()))?;
        self.mv(rel, &free)
    }

    /// Replaces `install.json` through the log (old one aside, new one written then moved in).
    fn replace_install_record(&mut self, record: Option<&InstallRecord>) -> Result<(), UpdateError> {
        if self.game_dir.join(INSTALL).exists() {
            self.mv(INSTALL, INSTALL_OLD)?;
        }
        if let Some(record) = record {
            write_atomic(&self.game_dir.join(INSTALL_NEW), &serde_json::to_vec_pretty(record).map_err(io_other)?)?;
            self.mv(INSTALL_NEW, INSTALL)?;
        }
        Ok(())
    }

    /// Marks the transaction committed. On error the journal still says it runs, so the caller
    /// must undo it ([`Tx::abort`]).
    fn commit(&mut self) -> Result<(), UpdateError> {
        if self.crash_after.is_some_and(|n| self.steps >= n) {
            self.crashed = true;
            return Err(UpdateError::Io("simulated crash".into()));
        }
        // The renames must be on disk before the journal says they are final (on Linux a rename
        // is only durable once its folder is synced; NTFS journals renames itself).
        #[cfg(unix)]
        for dir in &self.touched {
            if let Ok(handle) = File::open(dir) {
                handle.sync_all()?;
            }
        }
        let mut journal = self.journal.clone();
        journal.state = STATE_COMMITTED.into();
        write_journal(&self.game_dir, &journal)?;
        self.journal = journal;
        Ok(())
    }

    /// Undoes everything; returns `error` or, when undoing failed too, RollbackFailed.
    fn abort(&mut self, error: UpdateError) -> UpdateError {
        match undo_log(&self.game_dir) {
            Ok(()) => {
                for copy in &self.copies {
                    let _ = fs::remove_file(join(&self.game_dir, copy));
                }
                cleanup_after_undo(&self.game_dir);
                self.journal.state = STATE_ROLLED_BACK.into();
                let _ = write_journal(&self.game_dir, &self.journal);
                match error {
                    // Only these messages say the previous version is back; others get it added.
                    UpdateError::InstallFailed(_) | UpdateError::VersionMismatch { .. } => error,
                    other => UpdateError::InstallFailed(plain(&other)),
                }
            }
            Err(e) => UpdateError::RollbackFailed(plain(&error), e.to_string()),
        }
    }
}

fn plain(error: &UpdateError) -> String {
    match error {
        UpdateError::InstallFailed(s) | UpdateError::Io(s) => s.clone(),
        other => other.to_string(),
    }
}

fn move_error(src: &str, e: &std::io::Error) -> UpdateError {
    let name = src.rsplit('/').next().unwrap_or(src);
    let locked = e.kind() == std::io::ErrorKind::PermissionDenied || (cfg!(windows) && matches!(e.raw_os_error(), Some(32) | Some(33)));
    if locked {
        UpdateError::InstallFailed(format!("{name} is in use; close the game and try again"))
    } else {
        UpdateError::InstallFailed(format!("could not move {src}: {e}"))
    }
}

/// Reads `journal.log` and undoes its steps, newest first.
fn undo_log(game_dir: &Path) -> std::io::Result<()> {
    let mut bytes = match fs::read(game_dir.join(JOURNAL_LOG)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    // A line is complete only with its line break. A step runs only after its whole line is on
    // disk, so an unfinished last line (crash or full disk while writing it) never ran.
    let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    bytes.truncate(complete);
    let text = String::from_utf8(bytes).map_err(|_| std::io::Error::other("the update journal is damaged"))?;
    let staging = format!("{STAGING}/");
    for line in text.lines().rev() {
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.as_slice() {
            ["mv", src, dst] => {
                for p in [src, dst] {
                    check_rel(p).map_err(|e| std::io::Error::other(plain(&e)))?;
                }
                let (src_path, dst_path) = (join(game_dir, src), join(game_dir, dst));
                let dst_exists = dst_path.symlink_metadata().is_ok();
                let src_exists = src_path.symlink_metadata().is_ok();
                if !dst_exists && src_exists {
                    continue; // never happened, or already undone
                }
                if !dst_exists && src.to_lowercase().starts_with(&staging) {
                    // A new file that was already taken out again (staging may be gone since):
                    // nothing of the previous version is missing.
                    continue;
                }
                if !dst_exists {
                    return Err(std::io::Error::other(format!("{dst} is missing, so {src} cannot be put back")));
                }
                if src_exists {
                    return Err(std::io::Error::other(format!("{src} is in the way of putting back the previous file")));
                }
                if let Some(parent) = src_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&dst_path, &src_path).map_err(|e| std::io::Error::other(plain(&move_error(dst, &e))))?;
            }
            ["mkdir", dir] => {
                check_rel(dir).map_err(|e| std::io::Error::other(plain(&e)))?;
                let _ = fs::remove_dir(join(game_dir, dir)); // only when empty
            }
            [""] => {}
            _ => return Err(std::io::Error::other("the update journal is damaged")),
        }
    }
    let _ = fs::write(game_dir.join(JOURNAL_LOG), b"");
    Ok(())
}

fn log_notes(game_dir: &Path, tag: &str, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(game_dir.join(UPDATE_LOG)) {
        let _ = writeln!(file, "update to {tag} at unix time {}", hub_core::launch::unix_now());
        for note in notes {
            let _ = writeln!(file, "  {note}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers.

/// A tag as a folder name: only `[A-Za-z0-9._-]`, at most 72 characters, never `.`, `..` or a
/// Windows device name.
pub(crate) fn sanitize_tag(tag: &str) -> String {
    let mapped: String = tag.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    let trimmed: String = mapped.trim_matches('.').chars().take(64).collect();
    let trimmed = trimmed.trim_end_matches('.').to_string();
    if trimmed.is_empty() {
        "release".to_string()
    } else if is_device_name(&trimmed) {
        format!("release-{trimmed}")
    } else {
        trimmed
    }
}

/// A Windows device name ("CON", "com1.zip"): such a folder name opens the device instead.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    let bytes = stem.as_bytes();
    bytes.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && (b'1'..=b'9').contains(&bytes[3])
}

fn normalise(rel: &str) -> String {
    rel.split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".").collect::<Vec<_>>().join("/")
}

/// A safe relative path for the log: no `..`, no absolute parts, no tab or line break.
fn check_rel(rel: &str) -> Result<(), UpdateError> {
    let bad = rel.is_empty()
        || rel.contains(['\t', '\n', '\r', '\0', '\\', ':'])
        || rel.starts_with('/')
        || rel.split('/').any(|s| s.is_empty() || s == "." || s == "..");
    if bad { Err(UpdateError::InstallFailed(format!("unsafe file name {rel:?}"))) } else { Ok(()) }
}

fn join(base: &Path, rel: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
    }
    path
}

/// `path` relative to `base` with `/` separators ("" when equal).
fn relative_slash(base: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(base).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Some(parts.join("/"))
}

fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn io_other(e: serde_json::Error) -> std::io::Error {
    std::io::Error::other(e)
}

/// Removes a folder of Recomp Hub's own (staging, backups); missing is fine.
fn remove_tree(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Removes `path` and the folders below it when they hold no files.
fn remove_empty_dirs(path: &Path) {
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty_dirs(&entry.path());
            }
        }
    }
    let _ = fs::remove_dir(path);
}


#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::SystemDirs;

    const PROGRAM: &str = if cfg!(windows) { "Game.exe" } else { "game" };

    fn manifest(version_args: bool) -> String {
        let version = if version_args { "version_args = [\"--version\"]\n" } else { "" };
        format!(
            r#"
schema = 1
[game]
id = "t"
name = "T"
[launch.windows]
program = ["Game.exe"]
[launch.linux]
program = ["game"]
[paths]
portable_marker = "portable.txt"
portable_data = "{{game_dir}}/User"
config = "{{game_dir}}/Config/settings.ini"
mods = "{{game_dir}}/Mods"
[updates]
provider = "github"
repository = "o/n"
assets.windows = ["t.zip"]
assets.linux = ["t.tar.xz"]
preserve = ["notes.txt"]
{version}"#
        )
    }

    fn context(dir: &Path, version_args: bool) -> GameContext {
        let text = manifest(version_args);
        fs::write(dir.join("recomp-hub.toml"), &text).unwrap();
        let outside = dir.join("..").join("outside");
        GameContext {
            imported: None,
            manifest: hub_manifest::Manifest::parse(&text).unwrap(),
            game_dir: std::path::absolute(dir).unwrap(),
            system: SystemDirs {
                appdata: Some(outside.join("a")),
                local_appdata: Some(outside.join("l")),
                xdg_data: Some(outside.join("x")),
                xdg_config: Some(outside.join("c")),
                home: Some(outside.join("h")),
            },
        }
    }

    fn write(dir: &Path, rel: &str, bytes: &[u8]) {
        let path = join(dir, rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        // The program must be runnable, as archive extraction makes it (version check tests).
        #[cfg(unix)]
        if path.file_name().is_some_and(|n| n == PROGRAM) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The old version, with player files.
    fn old_game(dir: &Path) {
        write(dir, PROGRAM, b"old program");
        write(dir, "data/a.txt", b"old a");
        write(dir, "only-old.txt", b"not in the update");
        write(dir, "Config/settings.ini", b"player settings");
        write(dir, "Config/settings.ini.recomp-hub-backup", b"backup settings");
        write(dir, "Mods/m/x.pak", b"player mod");
        write(dir, "User/save.dat", b"player save");
        write(dir, "portable.txt", b"");
        write(dir, "notes.txt", b"player notes");
    }

    /// Stages a package below `.recomp-hub/staging/<tag>/pkg`.
    fn stage(dir: &Path, tag: &str, files: &[(&str, &[u8])]) -> (PathBuf, Vec<(String, String)>) {
        let root = dir.join(STAGING).join(sanitize_tag(tag)).join("pkg");
        let mut list = Vec::new();
        for (rel, bytes) in files {
            write(&root, rel, bytes);
            list.push((rel.to_string(), sha(bytes)));
        }
        (root, list)
    }

    fn new_package(dir: &Path, tag: &str) -> (PathBuf, Vec<(String, String)>) {
        stage(
            dir,
            tag,
            &[
                (PROGRAM, b"new program"),
                ("data/a.txt", b"new a"),
                ("data/sub/b.txt", b"new b"),
                ("extra/c.txt", b"new c"),
                ("recomp-hub.toml", b"schema = 99"),
                ("Config/settings.ini", b"default settings"),
                ("Config/settings.ini.recomp-hub-backup", b"package backup"),
                ("mods/m/x.pak", b"package mod"),
                ("user/save.dat", b"package save"),
                ("portable.txt", b"package marker"),
                ("NOTES.txt", b"package notes"),
            ],
        )
    }

    fn info(tag: &str) -> PackageInfo {
        PackageInfo { version: tag.into(), tag: tag.into(), asset: "t.zip".into(), asset_sha256: "ab".repeat(32) }
    }

    /// A launcher that is not in the game folder.
    fn elsewhere() -> Launcher {
        Launcher { relative: Vec::new(), starts: |_| panic!("no launcher to check") }
    }

    /// The game's launcher, running from the game folder. The new one "starts" when its content
    /// says so.
    fn in_game() -> Launcher {
        Launcher { relative: vec!["launcher.exe".into()], starts: |p| fs::read(p).is_ok_and(|b| b.starts_with(b"works")) }
    }

    /// Every file outside `.recomp-hub`, with its content.
    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, path: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(path).unwrap().flatten() {
                let p = entry.path();
                let rel = relative_slash(base, &p).unwrap();
                if rel == WORK {
                    continue;
                }
                if p.is_dir() {
                    walk(base, &p, out);
                } else {
                    out.insert(rel, fs::read(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    fn dirs(dir: &Path) -> Vec<String> {
        fn walk(base: &Path, path: &Path, out: &mut Vec<String>) {
            for entry in fs::read_dir(path).unwrap().flatten() {
                let p = entry.path();
                let rel = relative_slash(base, &p).unwrap();
                if p.is_dir() && rel != WORK {
                    out.push(rel);
                    walk(base, &p, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    fn read(dir: &Path, rel: &str) -> Vec<u8> {
        fs::read(join(dir, rel)).unwrap()
    }

    fn install(ctx: &GameContext, tag: &str) -> Result<InstallRecord, UpdateError> {
        let (root, files) = new_package(&ctx.game_dir, tag);
        install_staged(ctx, &root, &files, &info(tag), &[], &elsewhere(), &mut |_| {}, None)
    }

    #[test]
    fn install_replaces_adds_and_keeps_player_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let manifest_before = read(dir, "recomp-hub.toml");
        let mut stages = Vec::new();
        let (root, files) = new_package(dir, "v2.0.0");
        let record = install_staged(&ctx, &root, &files, &info("v2.0.0"), &[], &elsewhere(), &mut |s| stages.push(s), None).unwrap();

        assert_eq!(read(dir, PROGRAM), b"new program");
        assert_eq!(read(dir, "data/a.txt"), b"new a");
        assert_eq!(read(dir, "data/sub/b.txt"), b"new b");
        assert_eq!(read(dir, "extra/c.txt"), b"new c");
        // Preserved, and files the update does not contain, are untouched.
        assert_eq!(read(dir, "recomp-hub.toml"), manifest_before);
        assert_eq!(read(dir, "Config/settings.ini"), b"player settings");
        assert_eq!(read(dir, "Config/settings.ini.recomp-hub-backup"), b"backup settings");
        assert_eq!(read(dir, "Mods/m/x.pak"), b"player mod");
        assert_eq!(read(dir, "User/save.dat"), b"player save");
        assert_eq!(read(dir, "portable.txt"), b"");
        assert_eq!(read(dir, "notes.txt"), b"player notes");
        assert_eq!(read(dir, "only-old.txt"), b"not in the update");
        assert!(stages.contains(&Stage::Installing { done: 4, total: 4 }));

        // The record lists exactly the placed files.
        let placed: Vec<&str> = record.files.keys().map(String::as_str).collect();
        let mut expected = vec![PROGRAM, "data/a.txt", "data/sub/b.txt", "extra/c.txt"];
        expected.sort();
        assert_eq!(placed, expected);
        assert_eq!(record.files["data/a.txt"], sha(b"new a"));
        assert_eq!(InstallRecord::load(dir), Some(record.clone()));
        assert_eq!(check_files(dir, &record, &AtomicBool::new(false)), FileCheck { checked: 4, ..Default::default() });

        // The backup holds the replaced files.
        assert_eq!(read(dir, &format!("{BACKUP}/data/a.txt")), b"old a");
        assert_eq!(read(dir, &format!("{BACKUP}/{PROGRAM}")), b"old program");
        let backup = read_backup_info(dir).unwrap();
        assert_eq!(backup.version, None);
        assert_eq!(backup.added, vec!["data/sub/b.txt".to_string(), "extra/c.txt".to_string()]);
        assert_eq!(backup_version(dir), Some("unknown".into()));
        // Work files are gone; the journal says committed; the skipped manifest is logged.
        assert!(!dir.join(STAGING).exists() && !dir.join(BACKUP_NEXT).exists());
        assert!(!unfinished(dir));
        assert_eq!(recover(dir).unwrap(), None);
        assert!(String::from_utf8(read(dir, UPDATE_LOG)).unwrap().contains("skipped recomp-hub.toml"));
    }

    #[test]
    fn hash_mismatch_restores_everything_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let before = snapshot(dir);
        let dirs_before = dirs(dir);
        let (root, mut files) = new_package(dir, "v2");
        files.iter_mut().find(|(r, _)| r == "extra/c.txt").unwrap().1 = sha(b"something else");
        let err = install_staged(&ctx, &root, &files, &info("v2"), &[], &elsewhere(), &mut |_| {}, None).unwrap_err();
        assert!(matches!(&err, UpdateError::InstallFailed(m) if m.contains("extra/c.txt")), "{err}");
        assert_eq!(snapshot(dir), before);
        assert_eq!(dirs(dir), dirs_before);
        assert_eq!(InstallRecord::load(dir), None);
        assert_eq!(backup_version(dir), None);
        assert!(!dir.join(BACKUP_NEXT).exists());
        assert!(!unfinished(dir));
    }

    #[test]
    fn folder_in_the_way_fails_midway_and_restores() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        // "extra/c.txt" is a folder in the game: found after other files were already placed.
        write(dir, "extra/c.txt/inner.txt", b"player folder");
        let before = snapshot(dir);
        let dirs_before = dirs(dir);
        let err = install(&ctx, "v2").unwrap_err();
        assert!(matches!(&err, UpdateError::InstallFailed(m) if m.contains("folder")), "{err}");
        assert_eq!(snapshot(dir), before);
        assert_eq!(dirs(dir), dirs_before);
        assert!(InstallRecord::load(dir).is_none());

        // A file where the package has a folder also fails cleanly.
        fs::remove_dir_all(dir.join("extra")).unwrap();
        write(dir, "data/sub", b"a file");
        let before = snapshot(dir);
        assert!(install(&ctx, "v2").is_err());
        assert_eq!(snapshot(dir), before);
    }

    #[test]
    fn interrupted_install_is_undone_by_recover() {
        // How many early steps touch only `.recomp-hub/` (mkdir of backup folders) depends on the
        // order of the plan, which differs between systems (program name, case). So each crash
        // point is recovered, and at least one of them must have changed the game folder.
        let mut changed_any = false;
        for steps in [2, 3, 6, 9] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let ctx = context(dir, false);
            old_game(dir);
            let before = snapshot(dir);
            let (root, files) = new_package(dir, "v2");
            assert!(install_staged(&ctx, &root, &files, &info("v2"), &[], &elsewhere(), &mut |_| {}, Some(steps)).is_err());
            assert!(unfinished(dir));
            changed_any |= snapshot(dir) != before;
            let message = recover(dir).unwrap().unwrap();
            assert!(message.contains("undone"));
            assert_eq!(snapshot(dir), before, "after {steps} steps");
            assert!(!dir.join(STAGING).exists());
            assert!(!unfinished(dir));
            assert_eq!(recover(dir).unwrap(), None);
        }
        assert!(changed_any, "no crash point changed the game folder");
    }

    /// Everything a crash test compares: files and folders of the game, the install record and
    /// the kept backup.
    type FullState = (BTreeMap<String, Vec<u8>>, Vec<String>, Option<InstallRecord>, Option<String>);

    fn full_state(dir: &Path) -> FullState {
        (snapshot(dir), dirs(dir), InstallRecord::load(dir), backup_version(dir))
    }

    #[test]
    fn crash_at_every_step_of_a_first_install_is_undone() {
        let mut crashes = 0;
        for k in 0.. {
            assert!(k < 200, "the install never finished");
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let ctx = context(dir, false);
            old_game(dir);
            let before = full_state(dir);
            let (root, files) = new_package(dir, "v2");
            match install_staged(&ctx, &root, &files, &info("v2"), &[], &elsewhere(), &mut |_| {}, Some(k)) {
                Ok(_) => break,
                Err(_) => crashes += 1,
            }
            assert!(unfinished(dir), "after {k} steps");
            assert!(recover(dir).unwrap().unwrap().contains("undone"), "after {k} steps");
            assert_eq!(full_state(dir), before, "after {k} steps");
            assert!(!dir.join(STAGING).exists() && !unfinished(dir), "after {k} steps");
            assert_eq!(recover(dir).unwrap(), None);
            // The same update works afterwards.
            install(&ctx, "v2").unwrap();
            assert_eq!(read(dir, "extra/c.txt"), b"new c");
        }
        assert!(crashes > 10, "only {crashes} crash points");
    }

    #[test]
    fn crash_at_every_step_of_a_second_install_keeps_the_first_backup() {
        for k in 0.. {
            assert!(k < 200, "the install never finished");
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let ctx = context(dir, false);
            old_game(dir);
            let original = full_state(dir);
            install(&ctx, "v2").unwrap();
            let before = full_state(dir);
            let (root, files) = stage(dir, "v3", &[(PROGRAM, b"program 3"), ("data/a.txt", b"a 3"), ("new/deep/three.txt", b"3")]);
            if install_staged(&ctx, &root, &files, &info("v3"), &[], &elsewhere(), &mut |_| {}, Some(k)).is_ok() {
                break;
            }
            recover(dir).unwrap().unwrap();
            assert_eq!(full_state(dir), before, "after {k} steps");
            // The backup of the first update still works.
            rollback(dir, &mut |_| {}).unwrap();
            assert_eq!(full_state(dir), original, "rollback after {k} steps");
        }
    }

    #[test]
    fn crash_at_every_step_of_a_rollback_is_undone() {
        for k in 0.. {
            assert!(k < 200, "the rollback never finished");
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let ctx = context(dir, false);
            old_game(dir);
            let original = full_state(dir);
            install(&ctx, "v2").unwrap();
            let installed = full_state(dir);
            let info = read_backup_info(dir).unwrap();
            let mut tx = Tx::begin(dir, Kind::Rollback, Some("v2".into()), None, Some(k)).unwrap();
            let steps = rollback_steps(&mut tx, &info, &elsewhere(), &mut |_| {}).and_then(|()| tx.commit());
            if steps.is_ok() {
                break;
            }
            drop(tx);
            assert!(recover(dir).unwrap().unwrap().contains("nothing changed"), "after {k} steps");
            assert_eq!(full_state(dir), installed, "after {k} steps");
            // The rollback can be done afterwards.
            rollback(dir, &mut |_| {}).unwrap();
            assert_eq!(full_state(dir), original, "rollback after {k} steps");
        }
    }

    #[test]
    fn failed_commit_is_undone() {
        // The journal cannot be marked committed (disk full, say): the install must be undone,
        // not left in place while an error is reported.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let before = full_state(dir);
        let (root, files) = new_package(dir, "v2");
        let block = dir.join(".recomp-hub/journal.tmp");
        let mut on_stage = |_: Stage| {
            let _ = fs::create_dir_all(block.join("x"));
        };
        let err = install_staged(&ctx, &root, &files, &info("v2"), &[], &elsewhere(), &mut on_stage, None).unwrap_err();
        assert!(matches!(err, UpdateError::InstallFailed(_)), "{err}");
        assert_eq!(full_state(dir), before);
        fs::remove_dir_all(&block).unwrap();

        // The same for a rollback.
        recover(dir).unwrap();
        install(&ctx, "v2").unwrap();
        let installed = full_state(dir);
        let block = dir.join(".recomp-hub/journal.tmp");
        let mut on_stage = |_: Stage| {
            let _ = fs::create_dir_all(block.join("x"));
        };
        let err = rollback(dir, &mut on_stage).unwrap_err();
        assert!(matches!(err, UpdateError::InstallFailed(_)), "{err}");
        assert_eq!(full_state(dir), installed);
    }

    #[test]
    fn torn_last_journal_line_is_ignored() {
        // A crash (or a full disk) while a log line was written: the step it describes never ran.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write(dir, ".recomp-hub/backup-next/a.txt", b"old");
        write(dir, "a.txt", b"new");
        let journal = Journal { kind: Kind::Install, state: STATE_INSTALLING.into(), from: None, to: None, created_unix: 0, locked: false };
        write_journal(dir, &journal).unwrap();
        // Simulate: a.txt was moved aside, then the new file moved in; then a torn line.
        fs::write(dir.join(JOURNAL_LOG), b"mv\ta.txt\t.recomp-hub/backup-next/a.txt\nmv\t.recomp-hub/staging/v/a.txt\ta.txt\nmv\t.recomp-hub/stag\xE2\x82").unwrap();
        assert!(recover(dir).unwrap().is_some());
        assert_eq!(read(dir, "a.txt"), b"old");
        assert!(!unfinished(dir));
    }

    #[test]
    fn undo_finishes_when_staging_was_cleared() {
        // Undoing stopped half-way (a locked file, say) and the staging folder was removed: the
        // next recover must still put the previous version back.
        let mut tested = 0;
        for k in 0.. {
            assert!(k < 200, "the install never finished");
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let ctx = context(dir, false);
            old_game(dir);
            let before = full_state(dir);
            let (root, files) = new_package(dir, "v2");
            if install_staged(&ctx, &root, &files, &info("v2"), &[], &elsewhere(), &mut |_| {}, Some(k)).is_ok() {
                break;
            }
            // Undo the newest placed file by hand (it went back to staging), then lose staging.
            let log = fs::read_to_string(dir.join(JOURNAL_LOG)).unwrap();
            let Some(last) = log.lines().rev().find(|l| l.starts_with("mv\t.recomp-hub/staging/")) else { continue };
            let parts: Vec<&str> = last.split('\t').collect();
            if !join(dir, parts[2]).exists() {
                continue; // logged but never ran
            }
            fs::rename(join(dir, parts[2]), join(dir, parts[1])).unwrap();
            fs::remove_dir_all(dir.join(STAGING)).unwrap();
            recover(dir).unwrap().unwrap();
            assert_eq!(full_state(dir), before, "after {k} steps");
            assert!(!unfinished(dir));
            tested += 1;
        }
        assert!(tested > 3);
    }

    #[test]
    fn rollback_never_overwrites_a_file_left_in_its_work_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        install(&ctx, "v2").unwrap();
        let installed = full_state(dir);
        write(dir, ".recomp-hub/removed/extra/c.txt", b"left from before");
        assert!(rollback(dir, &mut |_| {}).is_err());
        assert_eq!(full_state(dir), installed);
        assert_eq!(read(dir, ".recomp-hub/removed/extra/c.txt"), b"left from before");
    }

    #[test]
    fn tag_folder_is_never_a_device_name() {
        for tag in ["CON", "nul", "aux.1", "COM1", "lpt9.zip", "con."] {
            let name = sanitize_tag(tag);
            assert!(!is_device_name(&name), "{tag} -> {name}");
        }
    }

    #[test]
    fn recover_skips_steps_that_never_ran() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write(dir, "a.txt", b"old");
        write(dir, ".recomp-hub/staging/v/a.txt", b"new");
        // Logged, then crashed before the renames: nothing to undo, nothing lost.
        let journal = Journal { kind: Kind::Install, state: STATE_INSTALLING.into(), from: None, to: None, created_unix: 0, locked: false };
        write_journal(dir, &journal).unwrap();
        fs::write(dir.join(JOURNAL_LOG), "mkdir\t.recomp-hub/backup-next\nmv\ta.txt\t.recomp-hub/backup-next/a.txt\n").unwrap();
        assert!(recover(dir).unwrap().is_some());
        assert_eq!(read(dir, "a.txt"), b"old");
        // Only the first rename happened.
        write_journal(dir, &journal).unwrap();
        write(dir, ".recomp-hub/backup-next/a.txt", b"old");
        write(dir, ".recomp-hub/staging/v/a.txt", b"new");
        fs::remove_file(dir.join("a.txt")).unwrap();
        fs::write(dir.join(JOURNAL_LOG), "mv\ta.txt\t.recomp-hub/backup-next/a.txt\nmv\t.recomp-hub/staging/v/a.txt\ta.txt\n").unwrap();
        recover(dir).unwrap();
        assert_eq!(read(dir, "a.txt"), b"old");
        // A damaged log is reported, not guessed at.
        write_journal(dir, &journal).unwrap();
        fs::write(dir.join(JOURNAL_LOG), "rm\t/\n").unwrap();
        assert!(matches!(recover(dir), Err(UpdateError::RollbackFailed(..))));
    }

    #[test]
    fn rollback_restores_the_previous_version() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let before = snapshot(dir);
        let dirs_before = dirs(dir);
        assert!(matches!(rollback(dir, &mut |_| {}), Err(UpdateError::NoBackup)));
        install(&ctx, "v2").unwrap();
        let mut stages = Vec::new();
        assert_eq!(rollback(dir, &mut |s| stages.push(s)).unwrap(), None);
        assert_eq!(snapshot(dir), before);
        assert_eq!(dirs(dir), dirs_before);
        assert!(stages.iter().any(|s| matches!(s, Stage::Installing { .. })));
        assert_eq!(InstallRecord::load(dir), None);
        assert_eq!(backup_version(dir), None);
        assert!(!dir.join(BACKUP).exists() && !dir.join(REMOVED).exists());
        assert!(matches!(rollback(dir, &mut |_| {}), Err(UpdateError::NoBackup)));
    }

    #[test]
    fn second_update_replaces_the_backup_and_rollback_restores_the_record() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let first = install(&ctx, "v2").unwrap();
        let after_first = snapshot(dir);
        let (root, files) = stage(dir, "v3", &[(PROGRAM, b"program 3"), ("data/a.txt", b"a 3"), ("three.txt", b"3")]);
        let second = install_staged(&ctx, &root, &files, &info("v3"), &[], &elsewhere(), &mut |_| {}, None).unwrap();
        assert_eq!(InstallRecord::load(dir), Some(second));
        assert_eq!(backup_version(dir), Some("v2".into()));
        assert_eq!(read(dir, &format!("{BACKUP}/data/a.txt")), b"new a");
        assert!(!join(dir, &format!("{BACKUP}/{PROGRAM}")).read_link().is_ok());
        assert_eq!(read_backup_info(dir).unwrap().added, vec!["three.txt".to_string()]);

        assert_eq!(rollback(dir, &mut |_| {}).unwrap(), Some("v2".into()));
        assert_eq!(snapshot(dir), after_first);
        assert_eq!(InstallRecord::load(dir), Some(first));
        assert_eq!(backup_version(dir), None);
    }

    #[test]
    fn interrupted_rollback_is_undone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let record = install(&ctx, "v2").unwrap();
        let installed = snapshot(dir);
        // Simulate a crash in the middle of a rollback: run part of its steps by hand.
        let info = read_backup_info(dir).unwrap();
        let mut tx = Tx::begin(dir, Kind::Rollback, Some("v2".into()), None, Some(4)).unwrap();
        assert!(rollback_steps(&mut tx, &info, &elsewhere(), &mut |_| {}).is_err());
        drop(tx);
        assert_ne!(snapshot(dir), installed);
        assert!(recover(dir).unwrap().unwrap().contains("nothing changed"));
        assert_eq!(snapshot(dir), installed);
        assert_eq!(InstallRecord::load(dir), Some(record));
        assert_eq!(backup_version(dir), Some("unknown".into()));
    }

    #[test]
    fn check_files_finds_missing_and_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let record = install(&ctx, "v2").unwrap();
        fs::remove_file(dir.join("extra").join("c.txt")).unwrap();
        write(dir, "data/a.txt", b"edited");
        let check = check_files(dir, &record, &AtomicBool::new(false));
        assert_eq!(check, FileCheck { checked: 4, missing: vec!["extra/c.txt".into()], changed: vec!["data/a.txt".into()] });
        assert_eq!(check_files(dir, &record, &AtomicBool::new(true)).checked, 0);
        fs::write(dir.join(INSTALL), "{damaged").unwrap();
        assert_eq!(InstallRecord::load(dir), None);
    }

    #[test]
    fn package_outside_staging_or_with_unsafe_names_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, false);
        old_game(dir);
        let before = snapshot(dir);
        write(dir, "elsewhere/a.txt", b"x");
        let files = vec![("a.txt".to_string(), sha(b"x"))];
        assert!(install_staged(&ctx, &dir.join("elsewhere"), &files, &info("v2"), &[], &elsewhere(), &mut |_| {}, None).is_err());
        let (root, _) = stage(dir, "v2", &[("a.txt", b"x")]);
        for bad in ["../a.txt", "a\tb.txt", "C:/a.txt"] {
            let files = vec![(bad.to_string(), sha(b"x"))];
            assert!(install_staged(&ctx, &root, &files, &info("v2"), &[], &elsewhere(), &mut |_| {}, None).is_err(), "{bad}");
        }
        fs::remove_dir_all(dir.join("elsewhere")).unwrap();
        assert_eq!(snapshot(dir), before);
    }

    #[test]
    fn names_and_program() {
        assert_eq!(sanitize_tag("v1.2.3-beta.1"), "v1.2.3-beta.1");
        assert_eq!(sanitize_tag("Game v1/2 :x"), "Game_v1_2__x");
        assert_eq!(sanitize_tag(".."), "release");
        assert_eq!(sanitize_tag("."), "release");
        assert_eq!(sanitize_tag(""), "release");
        assert_eq!(sanitize_tag(&"a".repeat(100)).len(), 64);
        let tmp = tempfile::tempdir().unwrap();
        let ctx = context(tmp.path(), false);
        assert_eq!(program_file_name(&ctx).as_deref(), Some(PROGRAM));
        assert_eq!(version_from_program(&ctx), None);
    }

    /// The test-game fixture next to this test binary (built by `cargo test --workspace` or
    /// `cargo build -p test-game` with the same target folder).
    fn test_game_binary() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let name = if cfg!(windows) { "test-game.exe" } else { "test-game" };
        // The profile folder is an ancestor of the test binary (deps/ or build/<crate>/.../out/).
        exe.ancestors().skip(1).map(|dir| dir.join(name)).find(|path| path.is_file())
    }

    #[test]
    fn version_check_confirms_or_undoes_the_update() {
        let Some(binary) = test_game_binary() else {
            eprintln!("test-game is not built; run `cargo build -p test-game` to include this test");
            return;
        };
        let program = fs::read(&binary).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = context(dir, true);
        write(dir, PROGRAM, &program);
        write(dir, "version.txt", b"1.0.0\n");
        assert_eq!(version_from_program(&ctx).as_deref(), Some("TestGame 1.0.0"));
        let before = snapshot(dir);

        // The new files say 2.0.0 but the release is v3.0.0: undone.
        let (root, files) = stage(dir, "v3.0.0", &[(PROGRAM, &program), ("version.txt", b"2.0.0")]);
        let err = install_staged(&ctx, &root, &files, &info("v3.0.0"), &[], &elsewhere(), &mut |_| {}, None).unwrap_err();
        assert!(matches!(&err, UpdateError::VersionMismatch { expected, found } if expected == "v3.0.0" && found == "TestGame 2.0.0"), "{err}");
        assert_eq!(snapshot(dir), before);

        // A program that prints no version: undone too.
        let (root, files) = stage(dir, "v4.0.0", &[("version.txt", b"no version here")]);
        let err = install_staged(&ctx, &root, &files, &info("v4.0.0"), &[], &elsewhere(), &mut |_| {}, None).unwrap_err();
        assert!(matches!(&err, UpdateError::InstallFailed(m) if m.contains("did not report")), "{err}");
        assert_eq!(snapshot(dir), before);

        // Matching version: kept, and "from" is the version the old program reported.
        let (root, files) = stage(dir, "v2.0.0", &[(PROGRAM, &program), ("version.txt", b"2.0.0")]);
        let mut stages = Vec::new();
        install_staged(&ctx, &root, &files, &info("v2.0.0"), &[], &elsewhere(), &mut |s| stages.push(s), None).unwrap();
        assert!(stages.contains(&Stage::CheckingVersion));
        assert_eq!(version_from_program(&ctx).as_deref(), Some("TestGame 2.0.0"));
        assert_eq!(backup_version(dir), Some("TestGame 1.0.0".into()));
    }

    // ---- The launcher's own files ----

    /// The old version with its launcher and manifest.
    fn old_game_with_launcher(dir: &Path) -> GameContext {
        let ctx = context(dir, false);
        old_game(dir);
        write(dir, "Launcher.exe", b"old launcher");
        ctx
    }

    fn manifest_named(name: &str) -> String {
        manifest(false).replace("name = \"T\"", &format!("name = \"{name}\""))
    }

    fn launcher_package(dir: &Path, tag: &str, launcher: &[u8], manifest: &str) -> (PathBuf, Vec<(String, String)>) {
        stage(dir, tag, &[(PROGRAM, b"new program"), ("Launcher.exe", launcher), ("recomp-hub.toml", manifest.as_bytes())])
    }

    fn update_log(dir: &Path) -> String {
        fs::read_to_string(join(dir, UPDATE_LOG)).unwrap_or_default()
    }

    #[test]
    fn launcher_and_manifest_are_replaced_and_put_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = old_game_with_launcher(dir);
        let before = snapshot(dir);
        let old_manifest = read(dir, "recomp-hub.toml");
        for (n, tag) in ["v2", "v3"].into_iter().enumerate() {
            // The second update comes while the first launcher still runs (it was not restarted).
            let launcher = format!("works {tag}");
            let (root, files) = launcher_package(dir, tag, launcher.as_bytes(), &manifest_named(tag));
            let record = install_staged(&ctx, &root, &files, &info(tag), &[], &in_game(), &mut |_| {}, None).unwrap();
            assert_eq!(read(dir, "Launcher.exe"), launcher.as_bytes());
            assert_eq!(read(dir, "recomp-hub.toml"), manifest_named(tag).as_bytes());
            assert_eq!(record.files.keys().collect::<Vec<_>>(), [PROGRAM], "the player may replace the launcher by hand");
            assert!(join(dir, &format!("{RETIRED}/{n}/Launcher.exe")).is_file());
            assert!(launcher::restart_needed());
            if n == 0 {
                assert_eq!(read(dir, &format!("{BACKUP}/Launcher.exe")), b"old launcher");
                assert_eq!(read(dir, &format!("{BACKUP}/recomp-hub.toml")), old_manifest);
                rollback_with(dir, &in_game(), &mut |_| {}).unwrap();
                assert_eq!(snapshot(dir), before, "returning brings back the launcher and manifest too");
                let _ = remove_tree(&dir.join(RETIRED).join("1"));
                // Again, for the second round.
                let (root, files) = launcher_package(dir, tag, launcher.as_bytes(), &manifest_named(tag));
                fs::remove_dir_all(dir.join(RETIRED)).unwrap();
                install_staged(&ctx, &root, &files, &info(tag), &[], &in_game(), &mut |_| {}, None).unwrap();
            }
        }
        // The next start clears what was moved aside.
        recover(dir).unwrap();
        assert!(!dir.join(RETIRED).exists());
    }

    /// A launcher that does not start is never installed; the game is updated all the same, and
    /// the old launcher does not get a manifest it cannot read.
    #[test]
    fn a_launcher_that_does_not_start_is_not_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = old_game_with_launcher(dir);
        let old_manifest = read(dir, "recomp-hub.toml");
        let newer = format!("future_field = true\n{}", manifest(false));
        let (root, files) = launcher_package(dir, "v2", b"broken", &newer);
        install_staged(&ctx, &root, &files, &info("v2"), &[], &in_game(), &mut |_| {}, None).unwrap();
        assert_eq!(read(dir, PROGRAM), b"new program");
        assert_eq!(read(dir, "Launcher.exe"), b"old launcher");
        assert_eq!(read(dir, "recomp-hub.toml"), old_manifest);
        let log = update_log(dir);
        assert!(log.contains("kept Launcher.exe") && log.contains("skipped recomp-hub.toml"), "{log}");
    }

    #[test]
    fn manifest_rules() {
        let newer = format!("future_field = true\n{}", manifest(false));
        let other_game = manifest(false).replace("id = \"t\"", "id = \"other\"");
        let large = format!("{}\n#{}", manifest(false), "x".repeat(hub_manifest::MAX_MANIFEST_BYTES));
        // (manifest, taken with a new launcher, taken without one)
        let cases = [
            (manifest_named("New"), true, true),
            (newer, true, false), // only the new launcher knows the field
            (other_game, false, false),
            ("schema = [".to_string(), false, false),
            ("schema = 99".to_string(), false, false),
            (large, false, false),
        ];
        for (text, with_launcher, alone) in cases {
            for (new_launcher, taken) in [(true, with_launcher), (false, alone)] {
                let tmp = tempfile::tempdir().unwrap();
                let dir = tmp.path();
                let ctx = old_game_with_launcher(dir);
                let old = read(dir, "recomp-hub.toml");
                let mut package: Vec<(&str, &[u8])> = vec![(PROGRAM, b"new program"), ("recomp-hub.toml", text.as_bytes())];
                if new_launcher {
                    package.push(("Launcher.exe", b"works"));
                }
                let (root, files) = stage(dir, "v2", &package);
                install_staged(&ctx, &root, &files, &info("v2"), &[], &in_game(), &mut |_| {}, None).unwrap();
                let expected = if taken { text.as_bytes().to_vec() } else { old };
                let head: String = text.chars().take(60).collect();
                assert!(read(dir, "recomp-hub.toml") == expected, "{head:?}, new launcher: {new_launcher}");
            }
        }
    }

    #[test]
    fn the_games_preserve_list_keeps_the_launcher_and_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut ctx = old_game_with_launcher(dir);
        ctx.manifest.updates.as_mut().unwrap().preserve.extend(["launcher.exe".to_string(), "recomp-hub.toml".to_string()]);
        let old = read(dir, "recomp-hub.toml");
        let (root, files) = launcher_package(dir, "v2", b"works", &manifest_named("New"));
        install_staged(&ctx, &root, &files, &info("v2"), &[], &in_game(), &mut |_| {}, None).unwrap();
        assert_eq!(read(dir, "Launcher.exe"), b"old launcher");
        assert_eq!(read(dir, "recomp-hub.toml"), old);
    }

    /// Cut off after any step, installing or returning, the next start puts everything back:
    /// also when the manifest is missing at that moment.
    #[test]
    fn crash_at_every_step_of_replacing_the_launcher_is_undone() {
        let mut without_manifest = 0;
        for k in 0.. {
            assert!(k < 200, "the install never finished");
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let ctx = old_game_with_launcher(dir);
            let before = snapshot(dir);
            let (root, files) = launcher_package(dir, "v2", b"works", &manifest_named("New"));
            if install_staged(&ctx, &root, &files, &info("v2"), &[], &in_game(), &mut |_| {}, Some(k)).is_ok() {
                break;
            }
            without_manifest += usize::from(!dir.join("recomp-hub.toml").exists());
            assert!(recover_before_load(dir).unwrap().is_some());
            assert_eq!(snapshot(dir), before, "after {k} steps");
            assert!(!dir.join(RETIRED).exists());
            // And the update works afterwards.
            let (root, files) = launcher_package(dir, "v2", b"works", &manifest_named("New"));
            install_staged(&ctx, &root, &files, &info("v2"), &[], &in_game(), &mut |_| {}, None).unwrap();
        }
        assert!(without_manifest > 0);
    }

    /// A failure after the launcher was replaced puts it back at once.
    #[test]
    fn a_failure_after_the_launcher_restores_it() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = old_game_with_launcher(dir);
        let before = snapshot(dir);
        let (root, mut files) = launcher_package(dir, "v2", b"works", &manifest_named("New"));
        files.iter_mut().find(|(r, _)| r == "recomp-hub.toml").unwrap().1 = sha(b"something else");
        install_staged(&ctx, &root, &files, &info("v2"), &[], &in_game(), &mut |_| {}, None).unwrap_err();
        assert_eq!(snapshot(dir), before);
        assert!(!dir.join(BACKUP_NEXT).exists() && !dir.join(RETIRED).exists());
    }

    /// Before the manifest is read, only a transaction that surely stopped is undone.
    #[test]
    fn a_running_transaction_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ctx = old_game_with_launcher(dir);
        let (root, files) = launcher_package(dir, "v2", b"works", &manifest_named("New"));
        install_staged(&ctx, &root, &files, &info("v2"), &[], &in_game(), &mut |_| {}, Some(3)).unwrap_err();
        let held = lock_work(dir, Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!(recover_before_load(dir).unwrap(), None);
        assert!(unfinished(dir), "nothing was undone");
        drop(held);
        // A journal of an older launcher, which held no lock: its owner may still run.
        let text = fs::read_to_string(dir.join(JOURNAL)).unwrap();
        fs::write(dir.join(JOURNAL), text.replace("\"locked\": true", "\"locked\": false")).unwrap();
        assert_eq!(recover_before_load(dir).unwrap(), None);
        assert!(unfinished(dir));
    }

    /// The real thing: a program replaces its own running file, twice, and puts the first
    /// version back. (A copy of this test program is the launcher.)
    #[test]
    fn a_running_program_replaces_itself() {
        const FOLDER: &str = "HUB_UPDATE_TEST_SELF_REPLACE";
        let me = std::env::current_exe().unwrap();
        let Some(dir) = std::env::var_os(FOLDER).map(PathBuf::from) else {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            old_game_with_launcher(dir);
            fs::copy(&me, dir.join("Launcher.exe")).unwrap();
            let output = std::process::Command::new(dir.join("Launcher.exe"))
                .args(["--exact", "install::tests::a_running_program_replaces_itself", "--nocapture"])
                .env(FOLDER, dir)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stderr).into_owned() + &String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && text.contains("replaced itself"), "{text}");
            // It ended: the next start can clear all of it.
            recover(dir).unwrap();
            assert!(!dir.join(RETIRED).exists());
            return;
        };
        let dir = dir.as_path();
        let ctx = context(dir, false);
        let first = hash_file(&dir.join("Launcher.exe")).unwrap();
        let launcher = Launcher { starts: |_| true, ..Launcher::running(dir) };
        assert!(launcher.is("launcher.exe"), "{:?}", launcher.relative);
        for tag in ["v2", "v3"] {
            let (root, files) = launcher_package(dir, tag, tag.as_bytes(), &manifest_named(tag));
            install_staged(&ctx, &root, &files, &info(tag), &[], &launcher, &mut |_| {}, None).unwrap();
            assert_eq!(read(dir, "Launcher.exe"), tag.as_bytes());
            assert!(!dir.join(BACKUP_NEXT).exists(), "the backup is complete while the program runs");
            assert!(Launcher::running(dir).is("launcher.exe"), "still knows its place");
            if tag == "v2" {
                rollback_with(dir, &launcher, &mut |_| {}).unwrap();
                assert_eq!(hash_file(&dir.join("Launcher.exe")).unwrap(), first);
            }
        }
        rollback_with(dir, &launcher, &mut |_| {}).unwrap();
        println!("replaced itself");
    }
}
