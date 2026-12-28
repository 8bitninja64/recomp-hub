//! Game updates from GitHub Releases (docs/PHASE2_DESIGN.md, "Updates").
//!
//! Flow: [`check`] finds a newer release for this system, [`update`] downloads and verifies it,
//! extracts it into a staging folder, and installs it as one transaction that is rolled back on
//! any failure. [`rollback`] returns to the previous version; [`recover`] finishes the rollback
//! of an install that was interrupted (crash, power loss).
//!
//! Every module has its own tests; the whole flow is tested end to end against a local HTTP
//! server in `tools/test-game/tests/update_end_to_end.rs`.

pub mod archive;
pub mod components;
pub mod download;
pub mod github;
pub mod install;
pub mod launcher;
pub mod preserve;
pub mod version;

use hub_core::GameContext;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub use github::{Asset, Candidate, GitHub, Release};
pub use install::InstallRecord;

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("This game has no update source.")]
    NotConfigured,
    #[error("Could not reach GitHub: {0}")]
    Network(String),
    #[error("GitHub refused the request: {0}")]
    Http(String),
    #[error("The release list could not be read: {0}")]
    BadResponse(String),
    #[error("The release has no file for this system ({0}).")]
    NoAsset(String),
    #[error("The release file {0} has no published checksum, so it cannot be checked. It was not installed.")]
    NoChecksum(String),
    #[error("The download was damaged ({0}). Nothing was installed.")]
    Integrity(String),
    #[error("The download's signature is missing or does not match ({0}). Nothing was installed.")]
    Signature(String),
    #[error("Not enough free space: {needed_mb} MB needed, {free_mb} MB free on that drive.")]
    DiskSpace { needed_mb: u64, free_mb: u64 },
    #[error("The update package is unsafe or damaged: {0}. Nothing was installed.")]
    Archive(String),
    #[error("The update package does not contain {0}.")]
    NoProgramInPackage(String),
    #[error("Installing failed ({0}). Your previous version was restored.")]
    InstallFailed(String),
    #[error("Installing failed ({0}) and restoring the previous version also failed ({1}). Run Repair or reinstall the game.")]
    RollbackFailed(String, String),
    #[error("The installed game reports version {found}, not {expected}. Your previous version was restored.")]
    VersionMismatch { expected: String, found: String },
    #[error("There is no previous version to return to.")]
    NoBackup,
    #[error("The game is running. Close it first.")]
    GameRunning,
    #[error("Update cancelled. Nothing was installed.")]
    Cancelled,
    #[error("{0}")]
    Io(String),
}

impl From<std::io::Error> for UpdateError {
    fn from(e: std::io::Error) -> Self {
        UpdateError::Io(e.to_string())
    }
}

/// What a check found.
// A check result is made once per check and only matched on, so the size difference costs
// nothing worth boxing the public type for.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum CheckResult {
    /// The installed version is the newest one for the chosen channel.
    UpToDate { installed: Option<String>, latest: String },
    /// A newer version can be installed.
    Available(Candidate),
    /// No release of the chosen channel has a file for this system.
    NothingForThisSystem,
}

/// Progress of [`update`], for the interface.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Downloading { done: u64, total: u64 },
    Verifying,
    Extracting { done: u64, total: u64 },
    Installing { done: u64, total: u64 },
    CheckingVersion,
}

/// The version the game reports, or the one Recomp Hub last installed.
/// Runs `updates.version_args` (if given) on the installed program and reads the first line.
pub fn installed_version(ctx: &GameContext) -> Option<String> {
    if let Some(v) = install::version_from_program(ctx) {
        return Some(v);
    }
    InstallRecord::load(&ctx.game_dir).map(|r| r.version)
}

/// Asks GitHub for releases and picks the newest one that is newer than `installed`.
/// `experimental` includes pre-releases (only if the manifest offers that channel).
pub fn check(ctx: &GameContext, github: &GitHub, installed: Option<&str>, experimental: bool) -> Result<CheckResult, UpdateError> {
    let updates = ctx.manifest.updates.as_ref().ok_or(UpdateError::NotConfigured)?;
    let releases = github.releases(&updates.repository)?;
    let program_name = install::program_file_name(ctx);
    Ok(github::pick(&releases, updates, installed, experimental, program_name.as_deref()))
}

/// Downloads, verifies, extracts and installs `candidate`.
///
/// `work_dir` holds downloads (`<hub>/games/<id>/downloads`). The caller must make sure the game
/// is not running. On error nothing is left changed in the game folder (or, for
/// [`UpdateError::RollbackFailed`], the problem is reported plainly).
pub fn update(
    ctx: &GameContext,
    github: &GitHub,
    candidate: &Candidate,
    work_dir: &Path,
    on_stage: &mut dyn FnMut(Stage),
    cancel: &AtomicBool,
) -> Result<InstallRecord, UpdateError> {
    install::run_update(ctx, github, candidate, work_dir, on_stage, cancel)
}

/// Puts back the version the last update replaced.
pub fn rollback(ctx: &GameContext, on_stage: &mut dyn FnMut(Stage)) -> Result<Option<String>, UpdateError> {
    install::rollback(&ctx.game_dir, on_stage)
}

/// The version that has to be prepared before another update may be installed, if any.
///
/// `pending` is the version the last update installed while the game still needs preparing
/// again after it (`UpdateState::prepare_pending`), `prepared` whether it is prepared now and
/// `backup` the version kept for "Return to". While all three say so, the backup is the last
/// version that was prepared: installing another update would replace it with one that never
/// was, and the player could no longer return to a version that worked.
pub fn prepare_first<'a>(pending: Option<&'a str>, prepared: bool, backup: Option<&str>) -> Option<&'a str> {
    pending.filter(|_| !prepared && backup.is_some())
}

/// Whether a previous version is kept (and which).
pub fn backup_version(game_dir: &Path) -> Option<String> {
    install::backup_version(game_dir)
}

/// Finishes an interrupted install by rolling it back. Call once at start-up, before anything
/// else looks at the game folder. Returns a message for the player when something was repaired.
pub fn recover(game_dir: &Path) -> Result<Option<String>, UpdateError> {
    install::recover(game_dir)
}

/// [`recover`] for a game folder whose manifest was not read yet: call it before looking for the
/// manifest, because an update can be cut off while it replaces that file. Does nothing while
/// another launcher is installing there.
pub fn recover_before_load(game_dir: &Path) -> Result<Option<String>, UpdateError> {
    install::recover_before_load(game_dir)
}

/// The folder (inside the game folder) Recomp Hub uses for staging, backups and its journal.
pub fn work_folder(game_dir: &Path) -> PathBuf {
    game_dir.join(".recomp-hub")
}

#[cfg(test)]
mod tests {
    use super::prepare_first;

    #[test]
    fn another_update_waits_only_while_the_backup_is_the_last_prepared_version() {
        assert_eq!(prepare_first(Some("1.1.0"), false, Some("1.0.0")), Some("1.1.0"));
        // Prepared since, or nothing pending: install.
        assert_eq!(prepare_first(Some("1.1.0"), true, Some("1.0.0")), None);
        assert_eq!(prepare_first(None, false, Some("1.0.0")), None);
        // No backup (put back, or never made): there is nothing to lose.
        assert_eq!(prepare_first(Some("1.1.0"), false, None), None);
    }
}
