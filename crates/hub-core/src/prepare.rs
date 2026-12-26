//! Runs the game's own preparation (`[prepare]`), for example compiling game code from the
//! player's disc. Recomp Hub does not know how a game prepares itself: it starts the game's
//! program with the manifest's arguments, shows the progress the program reports, and treats
//! a step as done only when the program succeeded AND every `done` file exists.
//!
//! With `[[prepare.steps]]` the program runs once per step, in order, each with its own
//! arguments and `done` files. A step whose `done` files exist is skipped. A step with `stamp`
//! files is skipped only when, in addition, its stamp still matches: the SHA-256 over the
//! program file, the step's arguments and the stamp files, recorded in Recomp Hub's game state
//! (never in the game's files) when the step last succeeded. Files whose size and modification
//! time are as recorded are not read again; a changed one is hashed, and the step runs only
//! when the content differs.
//!
//! With `space_mb`, the drive of `{data}` must have that much free space before anything runs
//! (checked only when some step is going to run).
//!
//! Cancelling ends the program and everything it started: on Windows the program runs in a Job
//! Object that is terminated (and closed when the run ends, which also ends anything it left
//! behind); on Unix it leads its own process group, which gets SIGTERM and, after a grace
//! period, SIGKILL.
//!
//! Progress protocol (`progress = "lines"`), one message per line on standard output:
//!   `progress <fraction 0..1> <text>`
//!   `wrong-input <input id> <message>`   the chosen file was refused by the game
//! Any other line is shown as detail and logged.

use crate::context::GameContext;
use crate::launch::{build_command_with_args, LaunchError};
use crate::state::{StampedFile, StepStamp};
use hub_manifest::{PrepareStep, Program};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The fraction is of the whole preparation (all steps).
    Progress { fraction: f32, text: String },
    Line(String),
    /// Step `index` (from 0) of `count` starts, or is skipped because it is done and unchanged.
    Step { index: usize, count: usize, label: String, skipped: bool },
}

#[derive(Debug, thiserror::Error)]
pub enum PrepareError {
    #[error("{0}")]
    Launch(#[from] LaunchError),
    #[error("{message}")]
    WrongInput { input: String, message: String },
    #[error("Preparation failed (exit code {code:?}). {last}")]
    Failed { code: Option<i32>, last: String },
    #[error("Preparation ended without its result ({0} is missing).")]
    NoResult(String),
    #[error("A file this step depends on is missing: {0}")]
    StampMissing(String),
    #[error("Not enough free space to prepare the game: {needed_mb} MB needed, {free_mb} MB free on the drive of {folder}.")]
    NoSpace { needed_mb: u64, free_mb: u64, folder: String },
    #[error("Preparation was cancelled.")]
    Cancelled,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Whether the game is prepared: every `done` file exists (each step's, with steps), and each
/// step with `stamp` files has a recorded stamp whose files look unchanged (size and
/// modification time; nothing is read). True when the game has no preparation.
pub fn is_prepared(ctx: &GameContext, state: &crate::GameState) -> bool {
    steps_to_redo(ctx, state).is_empty()
}

/// The labels of the steps a preparation would run now, in order: those whose `done` files are
/// missing or whose stamp files look changed (size or modification time). A changed-looking
/// file whose content is the same is found only when preparation runs, which then skips the
/// step. The preparation's own label when it has no steps and is not done; empty when the game
/// is prepared or has no preparation.
pub fn steps_to_redo(ctx: &GameContext, state: &crate::GameState) -> Vec<String> {
    let Some(prepare) = &ctx.manifest.prepare else { return Vec::new() };
    if prepare.steps.is_empty() {
        return match missing(ctx, &prepare.done) {
            Some(_) => vec![prepare.label.clone()],
            None => Vec::new(),
        };
    }
    let inputs = crate::launch::input_paths(state);
    prepare
        .steps
        .iter()
        .filter(|step| {
            missing(ctx, &step.done).is_some()
                || (!step.stamp.is_empty()
                    && !match (stamp_files(ctx, prepare_program(ctx), step, &inputs), state.prepare_stamps.get(&step.id)) {
                        (Ok(files), Some(record)) => files_unchanged(&files, record),
                        _ => false,
                    })
        })
        .map(|step| step.label.clone())
        .collect()
}

/// The first `done` file that does not exist (or cannot be resolved).
fn missing(ctx: &GameContext, done: &[String]) -> Option<String> {
    for done in done {
        match ctx.resolve_path(done) {
            Ok(path) if path.is_file() => {}
            Ok(path) => return Some(path.display().to_string()),
            Err(e) => return Some(e.to_string()),
        }
    }
    None
}

fn prepare_program(ctx: &GameContext) -> Option<&Program> {
    ctx.manifest.prepare.as_ref()?.program(&ctx.manifest)
}

/// The files a step's stamp covers: the program, then its stamp files, resolved.
fn stamp_files(ctx: &GameContext, program: Option<&Program>, step: &PrepareStep, inputs: &BTreeMap<String, PathBuf>) -> Result<Vec<PathBuf>, PrepareError> {
    let program = program.ok_or(LaunchError::NoProgram)?;
    let mut files = vec![crate::launch::find_program(ctx, program)?];
    for stamp in &step.stamp {
        let path = match stamp.strip_prefix("{input:").and_then(|r| r.strip_suffix('}')) {
            Some(id) => PathBuf::from(ctx.expand(&format!("{{input:{id}}}"), inputs).map_err(LaunchError::from)?),
            None => ctx.resolve_path(stamp).map_err(LaunchError::from)?,
        };
        files.push(path);
    }
    Ok(files)
}

fn file_record(path: &Path) -> Option<StampedFile> {
    if !path.is_file() {
        return None;
    }
    let (size, modified) = crate::state::stamp(path)?;
    Some(StampedFile { path: path.to_path_buf(), size, modified })
}

/// Whether `files` are, by path, size and modification time, the ones `record` was made from.
fn files_unchanged(files: &[PathBuf], record: &StepStamp) -> bool {
    files.len() == record.files.len() && files.iter().zip(&record.files).all(|(path, was)| file_record(path).as_ref() == Some(was))
}

/// The stamp of a step now: reads every file (cancellable).
fn make_stamp(files: &[PathBuf], step: &PrepareStep, args: &[String], cancel: &AtomicBool) -> Result<StepStamp, PrepareError> {
    let mut hasher = Sha256::new();
    hasher.update(b"recomp-hub prepare step 1\0");
    hasher.update(step.id.as_bytes());
    for arg in args {
        hasher.update(b"\0arg\0");
        hasher.update(arg.as_bytes());
    }
    let mut records = Vec::new();
    let mut buffer = vec![0u8; 1 << 20];
    for path in files {
        let record = file_record(path).ok_or_else(|| PrepareError::StampMissing(path.display().to_string()))?;
        hasher.update(b"\0file\0");
        hasher.update(record.size.to_le_bytes());
        let mut file = std::fs::File::open(path)?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(PrepareError::Cancelled);
            }
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
        }
        records.push(record);
    }
    let digest = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(StepStamp { digest, files: records })
}

/// Parses one line of the progress protocol.
pub fn parse_line(line: &str) -> Result<Event, (String, String)> {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(rest) = line.strip_prefix("progress ") {
        let (number, text) = rest.split_once(' ').unwrap_or((rest, ""));
        if let Ok(f) = number.parse::<f32>()
            && f.is_finite()
        {
            return Ok(Event::Progress { fraction: f.clamp(0.0, 1.0), text: text.trim().to_string() });
        }
    }
    if let Some(rest) = line.strip_prefix("wrong-input ") {
        let (id, message) = rest.split_once(' ').unwrap_or((rest, ""));
        return Err((id.to_string(), message.trim().to_string()));
    }
    Ok(Event::Line(line.to_string()))
}

/// Runs the preparation to the end. `on_event` sees progress; `cancel` stops the program.
/// `stamps` (the game state's `prepare_stamps`) is updated as steps succeed, also when a later
/// step fails, so the caller saves it whatever the result; the stamp of a step that runs is
/// removed first, so a failed or cancelled step is never taken as done.
pub fn run(
    ctx: &GameContext,
    inputs: &BTreeMap<String, PathBuf>,
    stamps: &mut BTreeMap<String, StepStamp>,
    log_path: &Path,
    on_event: &mut dyn FnMut(Event),
    cancel: &AtomicBool,
) -> Result<(), PrepareError> {
    let Some(prepare) = &ctx.manifest.prepare else { return Ok(()) };
    let program = prepare.program(&ctx.manifest).ok_or(LaunchError::NoProgram)?;
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut log = std::fs::File::create(log_path)?;
    let mut space_checked = false;
    let mut check_space = || -> Result<(), PrepareError> {
        if !space_checked {
            space_checked = true;
            if let Some(mb) = prepare.space_mb {
                ensure_space(ctx, mb)?;
            }
        }
        Ok(())
    };
    if prepare.steps.is_empty() {
        check_space()?;
        // Per-system arguments of [prepare]'s own program, else prepare.args (never the launch
        // program's own arguments, which start the game).
        let own = if cfg!(windows) { prepare.windows.as_ref() } else { prepare.linux.as_ref() };
        let args = own.and_then(|p| p.args.as_deref()).unwrap_or(&prepare.args);
        run_once(ctx, program, args, inputs, &mut log, &mut |e| on_event(e), cancel)?;
        return match missing(ctx, &prepare.done) {
            Some(missing) => Err(PrepareError::NoResult(missing)),
            None => Ok(()),
        };
    }
    let count = prepare.steps.len();
    for (index, step) in prepare.steps.iter().enumerate() {
        let label = step.label.clone();
        let done = missing(ctx, &step.done).is_none();
        let fresh = if step.stamp.is_empty() {
            None
        } else {
            let files = stamp_files(ctx, Some(program), step, inputs)?;
            let args = expanded(ctx, &step.args, inputs)?;
            match stamps.get(&step.id) {
                Some(record) if done && files_unchanged(&files, record) => None,
                _ => Some(make_stamp(&files, step, &args, cancel)?),
            }
        };
        let unchanged = match (&fresh, stamps.get(&step.id)) {
            (None, _) => true,
            (Some(now), Some(record)) => now.digest == record.digest,
            (Some(_), None) => false,
        };
        if done && unchanged {
            if let Some(now) = fresh {
                // Same content, new times: remembered, so the files are not read again.
                stamps.insert(step.id.clone(), now);
            }
            writeln!(log, "=== step {} ({}): done and unchanged, skipped", index + 1, step.id)?;
            on_event(Event::Step { index, count, label, skipped: true });
            continue;
        }
        check_space()?;
        stamps.remove(&step.id);
        writeln!(log, "=== step {} ({})", index + 1, step.id)?;
        on_event(Event::Step { index, count, label, skipped: false });
        let scale = |f: f32| (index as f32 + f) / count as f32;
        run_once(ctx, program, &step.args, inputs, &mut log, &mut |e| match e {
            Event::Progress { fraction, text } => on_event(Event::Progress { fraction: scale(fraction), text }),
            other => on_event(other),
        }, cancel)?;
        if let Some(missing) = missing(ctx, &step.done) {
            return Err(PrepareError::NoResult(missing));
        }
        if let Some(now) = fresh {
            stamps.insert(step.id.clone(), now);
        }
    }
    Ok(())
}

/// Runs the game's own shader step (`[shaders.prepare]`) with the preparation protocol and the
/// same cancelling. The program is the one that starts the game; only the manifest's arguments
/// differ. Ok means it exited with success and the shader cache folder holds files.
pub fn run_shaders(
    ctx: &GameContext,
    inputs: &BTreeMap<String, PathBuf>,
    log_path: &Path,
    on_event: &mut dyn FnMut(Event),
    cancel: &AtomicBool,
) -> Result<(), PrepareError> {
    let no_cache = || PrepareError::NoResult("the shader cache".into());
    let shaders = ctx.manifest.shaders.as_ref().ok_or_else(no_cache)?;
    let step = shaders.prepare.as_ref().ok_or_else(no_cache)?;
    let program = ctx.manifest.launch_program().ok_or(LaunchError::NoProgram)?;
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut log = std::fs::File::create(log_path)?;
    run_once(ctx, program, &step.args, inputs, &mut log, on_event, cancel)?;
    let built = crate::shaders::status(ctx, Path::new(""), "").is_some_and(|s| s.files > 0);
    if built { Ok(()) } else { Err(no_cache()) }
}

/// Refuses with [`PrepareError::NoSpace`] unless the drive of `{data}` (or its nearest existing
/// folder) has `needed_mb` MB free.
fn ensure_space(ctx: &GameContext, needed_mb: u64) -> Result<(), PrepareError> {
    let data = ctx.resolve_path("{data}").map_err(LaunchError::from)?;
    let mut probe = std::path::absolute(&data).unwrap_or(data.clone());
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let free = fs4::available_space(&probe)?;
    space_problem(needed_mb, free, &data).map_or(Ok(()), Err)
}

fn space_problem(needed_mb: u64, free_bytes: u64, folder: &Path) -> Option<PrepareError> {
    const MB: u64 = 1024 * 1024;
    (free_bytes < needed_mb.saturating_mul(MB)).then(|| PrepareError::NoSpace { needed_mb, free_mb: free_bytes / MB, folder: folder.display().to_string() })
}

fn expanded(ctx: &GameContext, args: &[String], inputs: &BTreeMap<String, PathBuf>) -> Result<Vec<String>, PrepareError> {
    args.iter().map(|a| ctx.expand(a, inputs).map_err(|e| PrepareError::Launch(LaunchError::from(e)))).collect()
}

/// Runs the program once with `args`, its output appended to `log`.
fn run_once(
    ctx: &GameContext,
    program: &Program,
    args: &[String],
    inputs: &BTreeMap<String, PathBuf>,
    log: &mut std::fs::File,
    on_event: &mut dyn FnMut(Event),
    cancel: &AtomicBool,
) -> Result<(), PrepareError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(PrepareError::Cancelled);
    }
    let mut command = build_command_with_args(ctx, program, args, inputs)?;
    writeln!(log, "program: {:?}\narguments: {:?}", command.get_program(), command.get_args().collect::<Vec<_>>())?;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so cancelling reaches everything it starts.
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(LaunchError::Spawn)?;
    let tree = Tree::of(&child);

    // Standard error goes to the log on its own thread so neither pipe can fill up and block.
    let stderr = child.stderr.take();
    let err_log = log.try_clone()?;
    let err_thread = std::thread::spawn(move || {
        let mut err_log = err_log;
        if let Some(stderr) = stderr {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = writeln!(err_log, "[stderr] {line}");
            }
        }
    });

    // Reading standard output blocks, so cancellation is watched from another thread.
    let watcher_stop = std::sync::Arc::new(AtomicBool::new(false));
    let cancelled = std::sync::Arc::new(AtomicBool::new(false));
    let mut last = String::new();
    let mut wrong: Option<(String, String)> = None;
    let stdout = child.stdout.take();
    std::thread::scope(|scope| {
        let stop = watcher_stop.clone();
        let was_cancelled = cancelled.clone();
        let tree = &tree;
        scope.spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    was_cancelled.store(true, Ordering::Relaxed);
                    tree.end(&stop);
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        if let Some(stdout) = stdout {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = writeln!(log, "{line}");
                match parse_line(&line) {
                    Ok(Event::Line(text)) if text.trim().is_empty() => {}
                    Ok(Event::Line(text)) => {
                        last = text.clone();
                        on_event(Event::Line(text));
                    }
                    Ok(event) => on_event(event),
                    Err(problem) => wrong = Some(problem),
                }
            }
        }
        watcher_stop.store(true, Ordering::Relaxed);
    });
    let status = child.wait()?;
    let _ = err_thread.join();
    let _ = writeln!(log, "--- exit: {status:?}");

    if cancelled.load(Ordering::Relaxed) {
        return Err(PrepareError::Cancelled);
    }
    if let Some((input, message)) = wrong {
        return Err(PrepareError::WrongInput { input, message });
    }
    if !status.success() {
        return Err(PrepareError::Failed { code: status.code(), last });
    }
    Ok(())
}

/// The preparation program and everything it starts.
struct Tree {
    pid: u32,
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl Tree {
    fn of(child: &std::process::Child) -> Tree {
        Tree {
            pid: child.id(),
            #[cfg(windows)]
            job: job::Job::holding(child),
        }
    }

    /// Ends the whole tree. `exited` is set once the program's output has closed (the program
    /// and everything that shares its output have ended).
    fn end(&self, exited: &AtomicBool) {
        #[cfg(windows)]
        {
            let _ = exited;
            if let Some(job) = &self.job {
                job.terminate();
                return;
            }
            // No Job Object (it could not be made): the tree as it is now.
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &self.pid.to_string(), "/T", "/F"])
                .creation_flags(0x0800_0000)
                .status();
        }
        #[cfg(unix)]
        {
            let group = -(self.pid as libc::pid_t);
            // SAFETY: kill(2) with a negative pid signals the process group the program leads
            // (made by `process_group(0)`); no memory is involved.
            unsafe { libc::kill(group, libc::SIGTERM) };
            for _ in 0..30 {
                if exited.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            // SAFETY: as above.
            unsafe { libc::kill(group, libc::SIGKILL) };
        }
    }
}

#[cfg(windows)]
mod job {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// A Job Object that ends its processes when terminated or closed.
    pub struct Job(usize);

    impl Job {
        /// A new job holding `child` (and what it starts from now on), or None when Windows
        /// refuses one.
        pub fn holding(child: &std::process::Child) -> Option<Job> {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: plain Win32 calls on a job handle this function owns and on the child's
            // process handle, which outlives the call; the info struct is fully initialised.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let job = Job(job as usize);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job.handle(),
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if set == 0 || AssignProcessToJobObject(job.handle(), child.as_raw_handle() as HANDLE) == 0 {
                    return None;
                }
                Some(job)
            }
        }

        fn handle(&self) -> HANDLE {
            self.0 as HANDLE
        }

        pub fn terminate(&self) {
            // SAFETY: the handle is owned by self and open until drop.
            unsafe { TerminateJobObject(self.handle(), 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: closes the handle this Job owns, once. With KILL_ON_JOB_CLOSE this also
            // ends anything the program left running.
            unsafe { CloseHandle(self.handle()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_protocol_lines() {
        assert_eq!(parse_line("progress 0.5 Compiling"), Ok(Event::Progress { fraction: 0.5, text: "Compiling".into() }));
        assert_eq!(parse_line("progress 7 Done"), Ok(Event::Progress { fraction: 1.0, text: "Done".into() }));
        assert_eq!(parse_line("progress NaN x"), Ok(Event::Line("progress NaN x".into())));
        assert_eq!(parse_line("wrong-input game Not the game's disc."), Err(("game".into(), "Not the game's disc.".into())));
        assert_eq!(parse_line("hello\r"), Ok(Event::Line("hello".into())));
    }
}
