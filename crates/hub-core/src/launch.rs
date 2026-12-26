//! Starting the game (and its preparation step): finds the manifest's program in the game
//! folder, checks it really is inside that folder (also through symbolic links), expands the
//! argument templates and starts it directly, without a shell.

use crate::context::{GameContext, ResolveError};
use hub_manifest::Program;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("This game has no program for this system.")]
    NoProgram,
    #[error("The game's program is missing ({0}). Extract the complete release into the game folder.")]
    ProgramMissing(String),
    #[error("{0} is outside the game folder, so it will not be started.")]
    OutsideGameFolder(String),
    #[error("{0} is not marked as executable. Extract the release again, or run: chmod +x \"{0}\"")]
    NotExecutable(String),
    #[error("The working folder {0} does not exist.")]
    NoWorkingFolder(String),
    #[error("The game is already running.")]
    AlreadyRunning,
    #[error("{0}")]
    Resolve(#[from] ResolveError),
    #[error("The game could not be started: {0}")]
    Spawn(std::io::Error),
}

/// The first existing program of `program`, verified to be a regular file inside the game folder.
pub fn find_program(ctx: &GameContext, program: &Program) -> Result<PathBuf, LaunchError> {
    let root = std::fs::canonicalize(&ctx.game_dir).map_err(|_| LaunchError::ProgramMissing(ctx.game_dir.display().to_string()))?;
    for name in &program.program {
        hub_manifest::template::check_relative(name).map_err(|_| LaunchError::OutsideGameFolder(name.clone()))?;
        let candidate = ctx.game_dir.join(name);
        if !candidate.exists() {
            continue;
        }
        let real = std::fs::canonicalize(&candidate).map_err(LaunchError::Spawn)?;
        if !real.starts_with(&root) {
            return Err(LaunchError::OutsideGameFolder(candidate.display().to_string()));
        }
        if !real.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&real).map_err(LaunchError::Spawn)?.permissions().mode();
            if mode & 0o111 == 0 {
                return Err(LaunchError::NotExecutable(candidate.display().to_string()));
            }
        }
        return Ok(candidate);
    }
    Err(LaunchError::ProgramMissing(program.program.join(" or ")))
}

/// A command for `program` with the argument templates expanded. Nothing is run yet.
pub fn build_command(
    ctx: &GameContext,
    program: &Program,
    default_args: &[String],
    inputs: &BTreeMap<String, PathBuf>,
) -> Result<Command, LaunchError> {
    build_command_with_args(ctx, program, program.args.as_deref().unwrap_or(default_args), inputs)
}

/// [`build_command`] with exactly `args` (the program's own `args` are not used).
pub fn build_command_with_args(
    ctx: &GameContext,
    program: &Program,
    args: &[String],
    inputs: &BTreeMap<String, PathBuf>,
) -> Result<Command, LaunchError> {
    let path = find_program(ctx, program)?;
    let mut command = Command::new(&path);
    for arg in args {
        command.arg(ctx.expand(arg, inputs)?);
    }
    let cwd = match &ctx.manifest.launch.working_directory {
        Some(dir) => ctx.resolve_path(dir)?,
        None => ctx.game_dir.clone(),
    };
    if !cwd.is_dir() {
        return Err(LaunchError::NoWorkingFolder(cwd.display().to_string()));
    }
    command.current_dir(cwd);
    for (key, value) in &ctx.manifest.launch.env {
        command.env(key, ctx.expand(value, inputs)?);
    }
    // Lets a game know it was started by Recomp Hub (informational only).
    command.env("RECOMP_HUB", env!("CARGO_PKG_VERSION"));
    Ok(command)
}

/// Inputs as recorded in the game state.
pub fn input_paths(state: &crate::GameState) -> BTreeMap<String, PathBuf> {
    state.inputs.iter().map(|(k, v)| (k.clone(), v.path.clone())).collect()
}

/// Tells the game which file to write when the player asks for the launcher from inside the game.
/// The game then closes; Recomp Hub, which waits for it, opens its window. The content of the file
/// does not matter and is not read: a game can ask only for this.
pub const RETURN_ENV: &str = "RECOMP_HUB_RETURN";

/// A started game.
pub struct GameProcess {
    child: Child,
    started: Instant,
    pub log_path: PathBuf,
    return_file: PathBuf,
}

/// How a game run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// Ran for a while and ended (any exit code).
    Ended { code: Option<i32>, seconds: u64 },
    /// Ended within a few seconds with an error code: a start failure.
    FailedToStart { code: Option<i32> },
}

/// A game that ends with an error this quickly is reported as not having started.
pub const START_GRACE: Duration = Duration::from_secs(4);

/// Starts the game, its output written to `log_dir/last-run.log` (the run before is kept
/// as previous-run.log).
pub fn launch(ctx: &GameContext, state: &crate::GameState, log_dir: &Path) -> Result<GameProcess, LaunchError> {
    launch_mode(ctx, state, log_dir, false)
}

/// [`launch`], with `[safe_mode]` arguments and environment added when `safe_mode` is true.
/// The settings part of safe mode is the caller's (`crate::safe_mode::apply` before,
/// `crate::safe_mode::restore` after the game ends).
pub fn launch_mode(ctx: &GameContext, state: &crate::GameState, log_dir: &Path, safe_mode: bool) -> Result<GameProcess, LaunchError> {
    let program = ctx.manifest.launch_program().ok_or(LaunchError::NoProgram)?;
    let inputs = input_paths(state);
    let mut command = build_command(ctx, program, &ctx.manifest.launch.args, &inputs)?;
    if safe_mode {
        crate::safe_mode::adjust_command(ctx, &mut command, &inputs)?;
    }
    std::fs::create_dir_all(log_dir).map_err(LaunchError::Spawn)?;
    let log_path = log_dir.join("last-run.log");
    let _ = std::fs::rename(&log_path, log_dir.join("previous-run.log"));
    let mut log = File::create(&log_path).map_err(LaunchError::Spawn)?;
    let _ = writeln!(log, "Recomp Hub {} starting {} at unix time {}", env!("CARGO_PKG_VERSION"), ctx.manifest.game.name, unix_now());
    let _ = writeln!(log, "program: {:?}", command.get_program());
    let _ = writeln!(log, "arguments: {:?}", command.get_args().collect::<Vec<_>>());
    let _ = writeln!(log, "folder: {:?}\n--- game output ---", command.get_current_dir());
    let err = log.try_clone().map_err(LaunchError::Spawn)?;
    let return_file = std::path::absolute(log_dir.join("open-launcher.request")).map_err(LaunchError::Spawn)?;
    // One left by an earlier run must not count for this one.
    let _ = std::fs::remove_file(&return_file);
    command.env(RETURN_ENV, &return_file);
    command.stdin(Stdio::null()).stdout(Stdio::from(log)).stderr(Stdio::from(err));
    let child = command.spawn().map_err(LaunchError::Spawn)?;
    Ok(GameProcess { child, started: Instant::now(), log_path, return_file })
}

impl GameProcess {
    /// `None` while the game runs.
    pub fn poll(&mut self) -> Option<Exit> {
        let status = self.child.try_wait().ok()??;
        let elapsed = self.started.elapsed();
        let code = status.code();
        if elapsed < START_GRACE && !status.success() {
            Some(Exit::FailedToStart { code })
        } else {
            Some(Exit::Ended { code, seconds: elapsed.as_secs() })
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// After the game has ended: whether the player asked for the launcher in the game
    /// ([`RETURN_ENV`]). The request counts once.
    pub fn take_return_request(&self) -> bool {
        std::fs::remove_file(&self.return_file).is_ok()
    }
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
