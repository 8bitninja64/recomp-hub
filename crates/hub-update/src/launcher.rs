//! The launcher's own files in a game update: its running program and the game's
//! `recomp-hub.toml`. docs/PHASE2_DESIGN.md "The launcher and its manifest".
//!
//! Both are replaced inside the same transaction as the game's files, but last, and only after
//! these checks; when one fails the file in the game folder stays and the update goes on:
//!
//! - The new launcher must start: the staged program is run once with `--version`.
//! - The new manifest must be for the same game and must be one the launcher that stays (or the
//!   new one) can read.

use hub_core::GameContext;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// What `--version` prints first (every released version does).
const VERSION_PREFIX: &str = "Recomp Hub ";

/// This process's launcher or manifest was replaced on disk: only a restart uses the new one.
static REPLACED: AtomicBool = AtomicBool::new(false);

pub(crate) fn mark_replaced() {
    REPLACED.store(true, Ordering::Relaxed);
}

/// Whether an update (or returning to the previous version) replaced the running launcher or the
/// manifest it read, so restarting it makes a difference.
pub fn restart_needed() -> bool {
    REPLACED.load(Ordering::Relaxed)
}

/// The running launcher's file: the AppImage when running from one, else the program. Looked up
/// once, because Linux reports the new place after the file was renamed. Call it at start-up.
pub fn program_path() -> Option<&'static Path> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        // APPIMAGE may come from another program that started this one: only its own mount counts.
        let own_image = std::env::var_os("APPDIR").is_some_and(|dir| !dir.is_empty() && exe.starts_with(&dir));
        std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|image| own_image && image.is_file()).or(Some(exe))
    })
    .as_deref()
}

/// Runs `command` (no window, stdin closed, at most 10 seconds, output capped at 4 KiB). Returns
/// whether it ended well and its first line that is not empty; None when it did not start or end.
pub(crate) fn first_line(command: &mut Command) -> Option<(bool, String)> {
    use std::io::Read;
    use std::process::Stdio;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let started = Instant::now();
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            // A file written a moment ago can still be open in a process that is just starting.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && started.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    };
    let stdout = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stdout = stdout;
        let _ = (&mut stdout).take(4096).read_to_end(&mut bytes);
        let _ = send.send(bytes);
        // Keep draining so a talkative program never blocks on a full pipe.
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    // A program that leaves a child holding its output open is not waited for.
    let bytes = receive.recv_timeout(Duration::from_secs(2)).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some((status.success(), line.chars().take(100).collect()))
}

/// Whether `program` starts here and says it is a launcher.
pub fn starts(program: &Path) -> bool {
    let mut command = Command::new(program);
    command.arg("--version");
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    first_line(&mut command).is_some_and(|(ok, line)| ok && line.starts_with(VERSION_PREFIX))
}

/// Why the package's manifest cannot replace the game's; None when it can. `newer_launcher`: the
/// same update brings a new launcher. A manifest written for that one may use fields this one
/// does not know, so then only the game's id is compared; the maintainer ships both together.
pub(crate) fn manifest_problem(ctx: &GameContext, staged: &Path, newer_launcher: bool) -> Option<String> {
    let text = match std::fs::metadata(staged) {
        Ok(m) if m.len() > hub_manifest::MAX_MANIFEST_BYTES as u64 => return Some("it is too large".into()),
        _ => match std::fs::read_to_string(staged) {
            Ok(text) => text,
            Err(e) => return Some(format!("it cannot be read: {e}")),
        },
    };
    let id = match hub_manifest::Manifest::parse(&text) {
        Ok(manifest) => manifest.game.id,
        Err(e) if !newer_launcher => return Some(format!("this launcher cannot use it: {e}")),
        Err(e) => match toml::from_str::<IdOnly>(&text) {
            Ok(only) => only.game.id,
            Err(_) => return Some(format!("it is damaged: {e}")),
        },
    };
    (id != ctx.id()).then(|| format!("it is for another game ({id:?})"))
}

#[derive(serde::Deserialize)]
struct IdOnly {
    game: IdOnlyGame,
}

#[derive(serde::Deserialize)]
struct IdOnlyGame {
    id: String,
}
