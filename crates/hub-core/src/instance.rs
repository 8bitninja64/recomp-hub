//! One Recomp Hub per game (docs/PHASE5_DESIGN.md section 7): an exclusive lock on
//! `<hub data>/games/<id>/hub.lock`, held by [`InstanceLock`] for as long as Recomp Hub runs.
//!
//! - The lock is the operating system's file lock (fs4: `LockFileEx` on Windows, `flock` on
//!   Unix), so it ends with the process: a crash leaves no stale lock, only the file.
//! - The file is never deleted, truncated or written, by the holder or by anyone who finds it
//!   locked: deleting it could let a third process lock a new file while the second still holds
//!   the old one.
//! - A second try while the lock is held reports [`InstanceError::AlreadyOpen`]; it changes
//!   nothing.
//! - On Windows the open file cannot be deleted or renamed by anyone while it is held. On Unix
//!   another program of the same user could unlink it (Recomp Hub never does).
//! - A read-only lock file is opened for reading and still locks. When the file cannot be used
//!   at all (a folder in its place, no permission, a network file system without locks), the
//!   error is [`InstanceError::Io`]: the caller opens Recomp Hub without the protection.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// The lock file's name in the game's Recomp Hub folder.
pub const LOCK_FILE: &str = "hub.lock";

#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    /// Another Recomp Hub (or another lock in this process) holds the game's lock.
    #[error("Recomp Hub is already open for this game")]
    AlreadyOpen,
    /// The lock file cannot be used (a folder in its place, no permission, a file system
    /// without locks such as some network shares). Recomp Hub still opens: only the protection
    /// against a second Recomp Hub for this game is missing (docs/PHASE5_DESIGN.md).
    #[error("cannot use the lock file {}: {source}; this game is not protected against a second Recomp Hub", path.display())]
    Io { path: PathBuf, source: std::io::Error },
}

/// The held lock. Dropping it (or ending the process) releases the lock; the file stays.
#[derive(Debug)]
pub struct InstanceLock {
    // Kept open: closing the handle releases the lock.
    _file: File,
    path: PathBuf,
}

impl InstanceLock {
    /// The lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// `<hub_dir>/games/<game_id>/hub.lock`.
pub fn lock_path(hub_dir: &Path, game_id: &str) -> PathBuf {
    hub_dir.join("games").join(game_id).join(LOCK_FILE)
}

/// Takes the game's lock without waiting: [`InstanceError::AlreadyOpen`] when it is held (by
/// another process, or by another handle in this one). Creates the folder and the empty file when
/// missing; an existing file is opened as is (its contents are never changed).
pub fn acquire(hub_dir: &Path, game_id: &str) -> Result<InstanceLock, InstanceError> {
    let path = lock_path(hub_dir, game_id);
    let io = |source| InstanceError::Io { path: path.clone(), source };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    // Write access: Windows needs it for an exclusive lock on some file systems; nothing is
    // written. No truncate: the file is never changed. A lock file that exists but cannot be
    // opened for writing (read-only) is opened for reading: the OS lock needs only that.
    let file = match open_lock_file(&path, true) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && path.is_file() => open_lock_file(&path, false),
        other => other,
    }
    .map_err(io)?;
    // Fully qualified: std's own `File::try_lock` (Rust 1.89+) would shadow the trait method.
    match fs4::FileExt::try_lock(&file) {
        Ok(()) => Ok(InstanceLock { _file: file, path }),
        Err(fs4::TryLockError::WouldBlock) => Err(InstanceError::AlreadyOpen),
        Err(fs4::TryLockError::Error(e)) => Err(io(e)),
    }
}

/// Opens (`write`: or creates) the lock file. On Windows other programs may read and write it
/// but not delete or rename it while it is open, so nobody can swap in a fresh, unlocked file
/// while the lock is held (std's default share mode would allow that).
fn open_lock_file(path: &Path, write: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(write).create(write).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        options.share_mode(0x1 | 0x2);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `acquire` right after the holder released the lock. On Unix a process that another test
    /// thread is starting at that moment holds copies of this process's file descriptors until
    /// its `exec` closes them, and with them the `flock`; so the lock can stay taken for a few
    /// milliseconds after the drop. Retries for a while instead of failing on that.
    fn acquire_after_release(dir: &Path, id: &str) -> InstanceLock {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match acquire(dir, id) {
                Err(InstanceError::AlreadyOpen) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                other => return other.unwrap(),
            }
        }
    }

    #[test]
    fn second_acquire_reports_already_open() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire(dir.path(), "demo").unwrap();
        assert_eq!(first.path(), dir.path().join("games").join("demo").join("hub.lock"));
        assert!(first.path().is_file());
        // Two independent handles to the same file: the second cannot take the lock.
        assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)));
        assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)), "a failed try changes nothing");
        // Another game has its own lock.
        let other = acquire(dir.path(), "other").unwrap();
        drop(other);
        // Released on drop; the file stays.
        drop(first);
        assert!(lock_path(dir.path(), "demo").is_file());
        let again = acquire_after_release(dir.path(), "demo");
        assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)));
        drop(again);
    }

    /// A lock file left by a crashed process (or holding anything) is taken over as is: the OS
    /// lock ended with that process, and the file is neither deleted nor changed.
    #[test]
    fn leftover_file_is_used_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = lock_path(dir.path(), "demo");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "left by another process").unwrap();
        let lock = acquire(dir.path(), "demo").unwrap();
        assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)));
        drop(lock);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "left by another process");
    }

    /// A lock held through a handle this module did not open (as another process would hold
    /// it) is respected, and the file is not deleted.
    #[test]
    fn foreign_holder_is_respected() {
        let dir = tempfile::tempdir().unwrap();
        let path = lock_path(dir.path(), "demo");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let foreign = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).unwrap();
        fs4::FileExt::lock(&foreign).unwrap();
        assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)));
        assert!(path.is_file());
        fs4::FileExt::unlock(&foreign).unwrap();
        drop(foreign);
        acquire_after_release(dir.path(), "demo");
    }

    const CHILD_DIR: &str = "RECOMP_HUB_TEST_LOCK_DIR";

    /// Run only as the child of [`other_process_and_crash`]: holds the lock until killed.
    #[test]
    #[ignore = "helper process for other_process_and_crash"]
    fn child_holds_lock() {
        let Some(dir) = std::env::var_os(CHILD_DIR) else { return };
        let _lock = acquire(Path::new(&dir), "demo").unwrap();
        println!("LOCKED");
        use std::io::Write as _;
        std::io::stdout().flush().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    /// Another process holds the lock: refused here. When that process is killed (a crash),
    /// the OS releases the lock and the next try succeeds.
    #[test]
    fn other_process_and_crash() {
        use std::io::BufRead as _;
        let dir = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["instance::tests::child_holds_lock", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(CHILD_DIR, dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        let mut locked = false;
        while stdout.read_line(&mut line).unwrap_or(0) > 0 {
            if line.contains("LOCKED") {
                locked = true;
                break;
            }
            line.clear();
        }
        let result = std::panic::catch_unwind(|| {
            assert!(locked, "the child did not take the lock");
            assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)));
        });
        // This test's own child, stopped by its handle.
        child.kill().unwrap();
        child.wait().unwrap();
        result.unwrap();
        let lock = acquire_after_release(dir.path(), "demo");
        assert!(lock.path().is_file());
    }

    /// A lock file that became read-only (copied from a read-only medium, a backup tool) still
    /// locks: the OS lock needs no write access, so the protection is not lost.
    #[test]
    fn read_only_lock_file_still_locks() {
        let dir = tempfile::tempdir().unwrap();
        let path = lock_path(dir.path(), "demo");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms).unwrap();
        // Root may write anyway; then the case is not tested.
        let writable = OpenOptions::new().write(true).open(&path).is_ok();
        let lock = acquire(dir.path(), "demo");
        if !writable {
            let lock = lock.expect("a read-only lock file is still locked");
            assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)));
            drop(lock);
        }
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
    }

    /// While the lock is held the file cannot be deleted or renamed on Windows, so a second
    /// Recomp Hub cannot be given a fresh file to lock (the lock cannot be stolen that way).
    #[cfg(windows)]
    #[test]
    fn held_lock_file_cannot_be_deleted_or_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let lock = acquire(dir.path(), "demo").unwrap();
        assert!(std::fs::remove_file(lock.path()).is_err(), "the held lock file was deleted");
        assert!(std::fs::rename(lock.path(), lock.path().with_extension("old")).is_err(), "the held lock file was renamed");
        assert!(matches!(acquire(dir.path(), "demo"), Err(InstanceError::AlreadyOpen)));
        drop(lock);
    }

    /// Game ids that share a prefix are different games with different locks.
    #[test]
    fn similar_ids_do_not_block_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let a = acquire(dir.path(), "demo").unwrap();
        let b = acquire(dir.path(), "demo-2").unwrap();
        let c = acquire(dir.path(), "demo_2").unwrap();
        assert_ne!(a.path(), b.path());
        drop((a, b, c));
    }

    /// The error a player's log shows when the lock cannot be used names the file and says
    /// that Recomp Hub still opens.
    #[test]
    fn io_error_text_is_clear() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(lock_path(dir.path(), "demo")).unwrap();
        let err = acquire(dir.path(), "demo").unwrap_err();
        let text = err.to_string();
        assert!(text.contains("hub.lock") && text.contains("not protected"), "{text}");
    }

    #[test]
    fn unusable_lock_path_is_an_io_error() {
        let dir = tempfile::tempdir().unwrap();
        // The lock file's place is taken by a folder.
        std::fs::create_dir_all(lock_path(dir.path(), "demo")).unwrap();
        let err = acquire(dir.path(), "demo").unwrap_err();
        assert!(matches!(err, InstanceError::Io { .. }), "{err:?}");
        assert!(err.to_string().contains("hub.lock"), "{err}");
    }
}
