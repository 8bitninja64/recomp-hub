//! Installing a game: copying the release folder to a place the player chooses (manifest
//! `[install]`). Nothing is run and nothing is deleted: the folder Recomp Hub was opened from
//! stays as it is.
//!
//! The copy is made in a hidden folder beside the final one, every file is read back and
//! compared with its source, and only then is the folder renamed to its final name. So the
//! final folder is either complete or not there. What an interrupted copy left behind carries
//! [`PARTIAL_MARK`] and is replaced by the next attempt.
//!
//! An existing folder is never written into: it is used only when it is empty. One that already
//! holds this game is reported ([`Place::Existing`]), so the player can open that copy instead.

use crate::context::{is_game_folder, GameContext, SystemDirs};
use crate::shaders::canonical_lenient;
use crate::state::GameState;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The file that marks a folder as an unfinished copy of Recomp Hub's.
pub const PARTIAL_MARK: &str = "recomp-hub-install.partial";
/// Most files one game folder may hold.
pub const MAX_FILES: usize = 200_000;
/// Recomp Hub's own folders in a game folder: they belong to the copy they were made in.
const NOT_COPIED: &[&str] = &[".recomp-hub", "recomp-hub-data", PARTIAL_MARK];

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("This game does not offer an install location.")]
    NotOffered,
    #[error("{0} is already there and holds other files.")]
    Occupied(String),
    #[error("{0} cannot be used: it is inside the game's current folder, or contains it.")]
    Overlaps(String),
    #[error("{0} is a link that leads out of the game folder.")]
    Link(String),
    #[error("The game folder holds too many files (more than {MAX_FILES}).")]
    TooMany,
    #[error("Not enough free space: {needed_mb} MB needed, {free_mb} MB free.")]
    NoSpace { needed_mb: u64, free_mb: u64 },
    #[error("The copy of {0} does not match its original.")]
    Mismatch(String),
    #[error("Cancelled.")]
    Cancelled,
    #[error("{path}: {source}")]
    Io { path: String, source: std::io::Error },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> InstallError + '_ {
    move |source| InstallError::Io { path: path.display().to_string(), source }
}

/// Where an installed copy came from and is, kept in the game's state: opening the original
/// folder again then opens the installed copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRecord {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Whether the game can keep its data in its own folder and has none in the player's user folder
/// yet: then nothing is lost by keeping it beside the game from the start.
pub fn can_keep_data_here(ctx: &GameContext) -> bool {
    let paths = &ctx.manifest.paths;
    paths.portable_marker.is_some()
        && paths.portable_data.is_some()
        && !ctx.runs_appimage()
        && ctx.data_dir().is_ok_and(|d| !d.starts_with(&ctx.game_dir) && std::fs::read_dir(&d).map_or(true, |mut entries| entries.next().is_none()))
}

/// Puts the game's own portable marker in its folder. It must be possible ([`can_keep_data_here`]).
pub fn keep_data_here(ctx: &GameContext) -> std::io::Result<()> {
    match &ctx.manifest.paths.portable_marker {
        Some(marker) => std::fs::OpenOptions::new().write(true).create_new(true).open(ctx.game_dir.join(marker)).map(|_| ()),
        None => Ok(()),
    }
}

/// The files a copy will hold, relative to the game folder.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
    pub bytes: u64,
}

/// What is at the place the player chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Free: the game can be copied to this folder.
    Free(PathBuf),
    /// This folder already holds this game.
    Existing(PathBuf),
}

/// The place offered first: `Games` in the player's home folder (no administrator rights needed).
pub fn default_parent(system: &SystemDirs) -> Option<PathBuf> {
    system.home.as_ref().map(|h| h.join("Games"))
}

/// The folder the game gets inside `parent`.
pub fn target(ctx: &GameContext, parent: &Path) -> Result<PathBuf, InstallError> {
    let install = ctx.manifest.install.as_ref().ok_or(InstallError::NotOffered)?;
    Ok(parent.join(&install.folder))
}

/// Checks the place the player chose; changes nothing.
pub fn check_place(ctx: &GameContext, parent: &Path) -> Result<Place, InstallError> {
    let target = target(ctx, parent)?;
    let shown = || target.display().to_string();
    let (Some(source), Some(real)) = (canonical_lenient(&ctx.game_dir), canonical_lenient(&target)) else {
        return Err(InstallError::Overlaps(shown()));
    };
    if real.starts_with(&source) || source.starts_with(&real) {
        return Err(InstallError::Overlaps(shown()));
    }
    match std::fs::symlink_metadata(&target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Place::Free(target)),
        Err(e) => return Err(io(&target)(e)),
        Ok(_) => {}
    }
    if is_game_folder(&target) && GameContext::load(&target).is_ok_and(|c| c.id() == ctx.id()) {
        return Ok(Place::Existing(target));
    }
    let empty = std::fs::read_dir(&target).map(|mut d| d.next().is_none()).unwrap_or(false);
    if empty { Ok(Place::Free(target)) } else { Err(InstallError::Occupied(shown())) }
}

/// Lists the files to copy and their size.
pub fn plan(ctx: &GameContext) -> Result<Plan, InstallError> {
    let root = std::fs::canonicalize(&ctx.game_dir).map_err(io(&ctx.game_dir))?;
    let mut plan = Plan::default();
    walk(&ctx.game_dir, &root, Path::new(""), &mut plan)?;
    Ok(plan)
}

fn walk(base: &Path, root: &Path, relative: &Path, plan: &mut Plan) -> Result<(), InstallError> {
    let dir = base.join(relative);
    for entry in std::fs::read_dir(&dir).map_err(io(&dir))? {
        let entry = entry.map_err(io(&dir))?;
        let name = entry.file_name();
        if relative.as_os_str().is_empty() && NOT_COPIED.iter().any(|n| name.eq_ignore_ascii_case(n)) {
            continue;
        }
        let path = entry.path();
        let relative = relative.join(&name);
        let own = std::fs::symlink_metadata(&path).map_err(io(&path))?;
        let link = crate::shaders::is_link(&own);
        if own.is_dir() && !link {
            plan.folders.push(relative.clone());
            walk(base, root, &relative, plan)?;
        } else {
            // A link to a file of the same folder (library names on Linux) is copied as that file.
            let real = std::fs::canonicalize(&path).map_err(io(&path))?;
            let meta = std::fs::metadata(&real).map_err(io(&path))?;
            if !meta.is_file() || (link && !real.starts_with(root)) {
                return Err(InstallError::Link(path.display().to_string()));
            }
            plan.bytes += meta.len();
            plan.files.push(relative);
        }
        if plan.files.len() + plan.folders.len() > MAX_FILES {
            return Err(InstallError::TooMany);
        }
    }
    Ok(())
}

/// Copies the planned files to `target` (from [`check_place`]). With `portable`, the game's own
/// portable marker is put in the copy, so its data stays in that folder too. `progress` gets the
/// fraction done. On any error the unfinished copy is removed again.
pub fn run(
    ctx: &GameContext,
    plan: &Plan,
    target: &Path,
    portable: bool,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<(), InstallError> {
    let parent = target.parent().ok_or_else(|| InstallError::Overlaps(target.display().to_string()))?;
    // Checked again: the folder may have changed since the player chose it.
    match check_place(ctx, parent)? {
        Place::Free(p) if p == target => {}
        _ => return Err(InstallError::Occupied(target.display().to_string())),
    }
    std::fs::create_dir_all(parent).map_err(io(parent))?;
    const MB: u64 = 1024 * 1024;
    // Room for the copy, and some left for the game to start with.
    let needed = plan.bytes + 64 * MB;
    let free = fs4::available_space(parent).map_err(io(parent))?;
    if free < needed {
        return Err(InstallError::NoSpace { needed_mb: needed.div_ceil(MB), free_mb: free / MB });
    }
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let partial = parent.join(format!(".{name}.recomp-hub-install"));
    let mark = partial.join(PARTIAL_MARK);
    if std::fs::symlink_metadata(&partial).is_ok() {
        if !mark.is_file() {
            return Err(InstallError::Occupied(partial.display().to_string()));
        }
        std::fs::remove_dir_all(&partial).map_err(io(&partial))?;
    }
    std::fs::create_dir(&partial).map_err(io(&partial))?;
    let result = std::fs::write(&mark, "An unfinished copy made by Recomp Hub. It can be deleted.\n")
        .map_err(io(&mark))
        .and_then(|()| copy_all(ctx, plan, &partial, portable, progress, cancel))
        .and_then(|()| {
            if target.exists() {
                // Empty (checked above); this fails when it is not.
                std::fs::remove_dir(target).map_err(io(target))?;
            }
            rename(&partial, target).map_err(io(target))
        });
    match result {
        Ok(()) => {
            let _ = std::fs::remove_file(target.join(PARTIAL_MARK));
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&partial);
            Err(e)
        }
    }
}

/// Renames a folder. On Windows a virus scanner may hold a file just written for a moment.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if cfg!(windows) && tries < 20 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            other => return other,
        }
    }
}

fn copy_all(ctx: &GameContext, plan: &Plan, to: &Path, portable: bool, progress: &mut dyn FnMut(f32), cancel: &AtomicBool) -> Result<(), InstallError> {
    for folder in &plan.folders {
        let path = to.join(folder);
        std::fs::create_dir(&path).map_err(io(&path))?;
    }
    // Every byte is copied, then read back.
    let total = (plan.bytes * 2).max(1);
    let mut done = 0u64;
    let mut step = |n: usize| {
        done += n as u64;
        progress((done as f64 / total as f64).min(1.0) as f32);
    };
    let mut buffer = vec![0u8; 1 << 20];
    for relative in &plan.files {
        let (source, copy) = (ctx.game_dir.join(relative), to.join(relative));
        let mut input = std::fs::File::open(&source).map_err(io(&source))?;
        let meta = input.metadata().map_err(io(&source))?;
        let mut output = std::fs::File::create_new(&copy).map_err(io(&copy))?;
        let original = pump(&mut input, &source, Some((&mut output, &copy)), &mut buffer, &mut step, cancel)?;
        if let Ok(time) = meta.modified() {
            let _ = output.set_modified(time);
        }
        drop(output);
        let mut again = std::fs::File::open(&copy).map_err(io(&copy))?;
        if pump(&mut again, &copy, None, &mut buffer, &mut step, cancel)? != original {
            return Err(InstallError::Mismatch(relative.display().to_string()));
        }
        // Also what makes a program on Linux executable.
        std::fs::set_permissions(&copy, meta.permissions()).map_err(io(&copy))?;
    }
    if portable && let Some(marker) = &ctx.manifest.paths.portable_marker {
        let path = to.join(marker);
        if !path.exists() {
            std::fs::write(&path, "").map_err(io(&path))?;
        }
    }
    Ok(())
}

/// Reads a file to its end (writing it to `output`, if given) and returns its SHA-256.
fn pump(
    input: &mut std::fs::File,
    shown: &Path,
    mut output: Option<(&mut std::fs::File, &Path)>,
    buffer: &mut [u8],
    step: &mut dyn FnMut(usize),
    cancel: &AtomicBool,
) -> Result<[u8; 32], InstallError> {
    let mut hasher = Sha256::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(InstallError::Cancelled);
        }
        let n = input.read(buffer).map_err(io(shown))?;
        if n == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..n]);
        if let Some((file, path)) = &mut output {
            file.write_all(&buffer[..n]).map_err(io(path))?;
        }
        step(n);
    }
}

/// The installed copy to open instead of `ctx`, when `ctx` is the folder it was copied from and
/// the copy is still there and holds the same game.
pub fn installed_copy(ctx: &GameContext, state: &GameState) -> Option<GameContext> {
    let record = state.install.as_ref()?;
    if canonical_lenient(&record.from)? != canonical_lenient(&ctx.game_dir)? {
        return None;
    }
    GameContext::load(&record.to).ok().filter(|c| c.id() == ctx.id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::tests::context;

    const M: &str = r#"
schema = 1
[game]
id = "t"
name = "T"
[launch.windows]
program = ["T.exe"]
[launch.linux]
program = ["t"]
[paths]
portable_marker = "portable.txt"
portable_data = "{game_dir}/user"
[install]
folder = "T Game"
"#;

    #[test]
    fn data_stays_beside_a_new_game_but_existing_data_is_not_left_behind() {
        let (dir, mut ctx, _) = source();
        assert!(!can_keep_data_here(&ctx), "without a data folder in the manifest it is in the game's folder anyway");
        ctx.manifest.paths.data = hub_manifest::PerSystem { windows: Some("{appdata}/T".into()), linux: Some("{xdg_data}/T".into()) };
        let user_folder = dir.path().join("player");
        ctx.system = SystemDirs { appdata: Some(user_folder.clone()), xdg_data: Some(user_folder), ..Default::default() };
        assert!(can_keep_data_here(&ctx));
        let user = ctx.data_dir().unwrap();
        assert!(!user.starts_with(&ctx.game_dir));
        std::fs::create_dir_all(&user).unwrap();
        assert!(can_keep_data_here(&ctx), "an empty folder holds nothing to lose");
        std::fs::write(user.join("save"), b"x").unwrap();
        assert!(!can_keep_data_here(&ctx));
        std::fs::remove_file(user.join("save")).unwrap();
        keep_data_here(&ctx).unwrap();
        assert_eq!(ctx.data_dir().unwrap(), ctx.game_dir.join("user"));
        assert!(!can_keep_data_here(&ctx), "already there");
    }

    fn source() -> (tempfile::TempDir, GameContext, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("download");
        std::fs::create_dir_all(game.join("data/deep")).unwrap();
        std::fs::create_dir_all(game.join("empty")).unwrap();
        std::fs::create_dir_all(game.join("recomp-hub-data/games")).unwrap();
        std::fs::create_dir_all(game.join(".recomp-hub")).unwrap();
        std::fs::write(game.join("T.exe"), b"program").unwrap();
        std::fs::write(game.join("data/deep/file.bin"), vec![7u8; 3_000_000]).unwrap();
        std::fs::write(game.join("recomp-hub-data/games/x.json"), b"{}").unwrap();
        let ctx = context(&game, M);
        let parent = dir.path().join("Games");
        (dir, ctx, parent)
    }

    fn no() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn copies_everything_but_recomp_hubs_own_folders() {
        let (_dir, ctx, parent) = source();
        let Place::Free(target) = check_place(&ctx, &parent).unwrap() else { panic!() };
        assert_eq!(target, parent.join("T Game"));
        let plan = plan(&ctx).unwrap();
        let mut last = 0.0;
        run(&ctx, &plan, &target, false, &mut |f| { assert!(f >= last); last = f; }, &no()).unwrap();
        assert_eq!(last, 1.0);
        assert_eq!(names(&target), ["T.exe", "data", "empty", "recomp-hub.toml"]);
        assert_eq!(std::fs::read(target.join("data/deep/file.bin")).unwrap(), vec![7u8; 3_000_000]);
        assert_eq!(names(&parent), ["T Game"], "no unfinished copy left");
        // The original is untouched, and the copy is found again.
        assert!(ctx.game_dir.join("recomp-hub-data/games/x.json").is_file());
        assert_eq!(check_place(&ctx, &parent).unwrap(), Place::Existing(target.clone()));
        let mut state = GameState::default();
        assert!(installed_copy(&ctx, &state).is_none());
        state.install = Some(InstallRecord { from: ctx.game_dir.clone(), to: target.clone() });
        assert_eq!(installed_copy(&ctx, &state).unwrap().game_dir, target);
        let there = GameContext::load(&target).unwrap();
        assert!(installed_copy(&there, &state).is_none(), "the copy itself is not redirected");
        std::fs::remove_dir_all(&target).unwrap();
        assert!(installed_copy(&ctx, &state).is_none(), "a deleted copy is not opened");
    }

    #[test]
    fn portable_puts_the_games_marker_in_the_copy_only() {
        let (_dir, ctx, parent) = source();
        let target = target(&ctx, &parent).unwrap();
        run(&ctx, &plan(&ctx).unwrap(), &target, true, &mut |_| {}, &no()).unwrap();
        assert!(target.join("portable.txt").is_file());
        assert!(!ctx.game_dir.join("portable.txt").exists());
        assert_eq!(GameContext::load(&target).unwrap().data_dir().unwrap(), target.join("user"));
    }

    #[test]
    fn never_writes_into_a_used_folder_or_into_itself() {
        let (dir, ctx, parent) = source();
        let target = parent.join("T Game");
        std::fs::create_dir_all(&target).unwrap();
        assert_eq!(check_place(&ctx, &parent).unwrap(), Place::Free(target.clone()), "an empty folder is fine");
        std::fs::write(target.join("mine.txt"), b"mine").unwrap();
        assert!(matches!(check_place(&ctx, &parent), Err(InstallError::Occupied(_))));
        assert!(matches!(run(&ctx, &plan(&ctx).unwrap(), &target, false, &mut |_| {}, &no()), Err(InstallError::Occupied(_))));
        assert_eq!(names(&target), ["mine.txt"]);
        assert!(matches!(check_place(&ctx, &ctx.game_dir), Err(InstallError::Overlaps(_))));
        assert!(matches!(check_place(&ctx, &ctx.game_dir.join("data")), Err(InstallError::Overlaps(_))));
        let _ = dir;
    }

    #[test]
    fn cancelling_leaves_nothing_and_an_interrupted_copy_is_replaced() {
        let (_dir, ctx, parent) = source();
        let target = parent.join("T Game");
        let plan = plan(&ctx).unwrap();
        let cancel = no();
        let result = run(&ctx, &plan, &target, false, &mut |f| if f > 0.1 { cancel.store(true, Ordering::Relaxed) }, &cancel);
        assert!(matches!(result, Err(InstallError::Cancelled)));
        assert!(names(&parent).is_empty());
        // As after a crash: an unfinished copy with its mark is replaced.
        let partial = parent.join(".T Game.recomp-hub-install");
        std::fs::create_dir(&partial).unwrap();
        std::fs::write(partial.join("half.bin"), b"x").unwrap();
        // Without the mark it is not Recomp Hub's: left alone.
        assert!(matches!(run(&ctx, &plan, &target, false, &mut |_| {}, &no()), Err(InstallError::Occupied(_))));
        assert!(partial.join("half.bin").is_file());
        std::fs::write(partial.join(PARTIAL_MARK), b"").unwrap();
        run(&ctx, &plan, &target, false, &mut |_| {}, &no()).unwrap();
        assert_eq!(names(&parent), ["T Game"]);
        assert!(!target.join("half.bin").exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_inside_become_files_and_links_outside_are_refused() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let (dir, ctx, parent) = source();
        std::fs::set_permissions(ctx.game_dir.join("T.exe"), std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink("T.exe", ctx.game_dir.join("alias")).unwrap();
        let target = parent.join("T Game");
        run(&ctx, &plan(&ctx).unwrap(), &target, false, &mut |_| {}, &no()).unwrap();
        assert!(std::fs::symlink_metadata(target.join("alias")).unwrap().is_file());
        assert_eq!(std::fs::metadata(target.join("T.exe")).unwrap().permissions().mode() & 0o777, 0o755);
        std::fs::write(dir.path().join("secret"), b"s").unwrap();
        symlink(dir.path().join("secret"), ctx.game_dir.join("out")).unwrap();
        assert!(matches!(plan(&ctx), Err(InstallError::Link(_))));
    }
}
