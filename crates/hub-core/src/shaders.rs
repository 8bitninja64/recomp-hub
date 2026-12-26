//! The game's shader cache: status, safe clearing, driver-change detection, and the game's own
//! shader step when it has one (docs/PHASE2_DESIGN.md "Shaders"). Recomp Hub never claims
//! shaders were prepared unless the game's own step ran and succeeded.

use crate::GameContext;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The driver stamp file in `<hub>/games/<id>/`.
pub const DRIVER_STAMP_FILE: &str = "shader-driver.json";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CacheStatus {
    pub folder: PathBuf,
    pub exists: bool,
    pub files: u64,
    pub bytes: u64,
    /// The driver changed since the cache was last used through Recomp Hub (None: not known).
    pub driver_changed: Option<bool>,
}

/// Stored in `<hub>/games/<id>/shader-driver.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DriverStamp {
    pub fingerprint: String,
    pub recorded_unix: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum ClearError {
    #[error("This game has no shader cache folder.")]
    NotConfigured,
    #[error("Recomp Hub will not clear {0}: it is not a cache folder inside the game or data folder.")]
    Refused(String),
    #[error("{0}")]
    Resolve(String),
    #[error("Could not clear everything: {0}")]
    Io(#[from] std::io::Error),
}

/// The cache folder (`shaders.cache`), resolved.
pub fn cache_folder(ctx: &GameContext) -> Option<Result<PathBuf, String>> {
    let shaders = ctx.manifest.shaders.as_ref()?;
    Some(ctx.resolve_path(&shaders.cache).map_err(|e| e.to_string()))
}

/// Counts files and bytes (does not follow symlinks), and compares the stamp in `hub_game_dir`
/// with `fingerprint`. None when the game has no shader cache or its folder cannot be resolved.
pub fn status(ctx: &GameContext, hub_game_dir: &Path, fingerprint: &str) -> Option<CacheStatus> {
    let folder = cache_folder(ctx)?.ok()?;
    let meta = std::fs::symlink_metadata(&folder).ok();
    let exists = meta.as_ref().is_some_and(|m| m.is_dir());
    let (mut files, mut bytes) = (0, 0);
    if exists && !meta.as_ref().is_some_and(is_link) {
        count(&folder, &mut files, &mut bytes, 0);
    }
    let driver_changed = load_stamp(hub_game_dir).map(|s| s.fingerprint != fingerprint);
    Some(CacheStatus { folder, exists, files, bytes, driver_changed })
}

fn count(dir: &Path, files: &mut u64, bytes: &mut u64, depth: u32) {
    if depth > 64 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(Result::ok) {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
        if is_link(&meta) {
            continue;
        }
        if meta.is_dir() {
            count(&entry.path(), files, bytes, depth + 1);
        } else if meta.is_file() {
            *files += 1;
            *bytes += meta.len();
        }
    }
}

fn stamp_path(hub_game_dir: &Path) -> PathBuf {
    hub_game_dir.join(DRIVER_STAMP_FILE)
}

fn load_stamp(hub_game_dir: &Path) -> Option<DriverStamp> {
    let path = stamp_path(hub_game_dir);
    if !path.is_file() {
        return None;
    }
    let stamp: DriverStamp = crate::state::load_json(&path);
    (!stamp.fingerprint.is_empty()).then_some(stamp)
}

/// Records the current driver (call when the game is launched).
pub fn record_driver(hub_game_dir: &Path, fingerprint: &str) -> std::io::Result<()> {
    let stamp = DriverStamp { fingerprint: fingerprint.to_string(), recorded_unix: crate::launch::unix_now() };
    crate::state::save_json(&stamp_path(hub_game_dir), &stamp)
}

/// Whether the player can have the shaders compiled ahead of play: the game has its own step.
pub fn can_prepare(ctx: &GameContext) -> bool {
    ctx.manifest.features.shader_preparation && ctx.manifest.shaders.as_ref().is_some_and(|s| s.prepare.is_some())
}

const BUILT_FILE: &str = "shaders-built.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct BuiltStamp {
    fingerprint: String,
    files: u64,
}

/// Remembers that the game's shader step succeeded with this graphics driver.
pub fn record_built(ctx: &GameContext, hub_game_dir: &Path, fingerprint: &str) -> std::io::Result<()> {
    record_driver(hub_game_dir, fingerprint)?;
    let files = status(ctx, hub_game_dir, fingerprint).map_or(0, |s| s.files);
    crate::state::save_json(&hub_game_dir.join(BUILT_FILE), &BuiltStamp { fingerprint: fingerprint.to_string(), files })
}

/// The shaders compiled by the game's step can be used now: it succeeded with this driver, and
/// the cache still holds at least as many files as then (clearing it removes them).
pub fn is_built(ctx: &GameContext, hub_game_dir: &Path, fingerprint: &str) -> bool {
    let path = hub_game_dir.join(BUILT_FILE);
    if !path.is_file() {
        return false;
    }
    let built: BuiltStamp = crate::state::load_json(&path);
    built.fingerprint == fingerprint && built.files > 0 && status(ctx, hub_game_dir, fingerprint).is_some_and(|s| s.files >= built.files)
}

/// Deletes the contents of the shader cache folder (the folder itself stays). Returns bytes freed.
pub fn clear(ctx: &GameContext) -> Result<u64, ClearError> {
    let folder = match cache_folder(ctx) {
        None => return Err(ClearError::NotConfigured),
        Some(Err(e)) => return Err(ClearError::Resolve(e)),
        Some(Ok(f)) => f,
    };
    clear_folder_contents(ctx, &folder)
}

/// A symlink, or (Windows) any reparse point such as a junction.
pub(crate) fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// The canonical form of `path`, also when it does not exist (yet): the longest existing
/// ancestor is canonicalised and the rest appended.
pub(crate) fn canonical_lenient(path: &Path) -> Option<PathBuf> {
    let path = std::path::absolute(path).ok()?;
    let mut rest = Vec::new();
    let mut current = path.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(current) {
            let mut out = real;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        rest.push(current.file_name()?.to_os_string());
        current = current.parent()?;
    }
}

/// Deletes the contents of `folder`, refusing (`ClearError::Refused`) unless `folder` is
/// strictly inside the game folder or the game's data folder (compared after canonicalising),
/// is not one of: the game folder, the data folder, the home folder, a filesystem root, the
/// folders of paths.saves / paths.mods / paths.config's parent (and their `_appimage` forms,
/// whichever program is found now); and is not itself a symlink or
/// junction. Symlinks inside are removed as links, never followed. Used for the shader cache and
/// for paths.cache.
///
/// Also refused: a folder that contains one of those folders, or lies inside saves or mods.
/// A folder that does not exist has nothing to clear (Ok(0)).
///
/// Further refused (a manifest is untrusted): a folder holding the game program (either
/// system's candidates), `paths.portable_data` (and anything inside it, whether or not the
/// portable marker is present), and Recomp Hub's own `.recomp-hub/` and `recomp-hub-data/` in
/// the game folder (and anything inside them).
pub fn clear_folder_contents(ctx: &GameContext, folder: &Path) -> Result<u64, ClearError> {
    let shown = folder.display().to_string();
    let refused = || ClearError::Refused(shown.clone());
    let folder = std::path::absolute(folder).map_err(|_| refused())?;
    let meta = match std::fs::symlink_metadata(&folder) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(ClearError::Io(e)),
    };
    if is_link(&meta) || !meta.is_dir() {
        return Err(refused());
    }
    let real = std::fs::canonicalize(&folder).map_err(|_| refused())?;
    if real.parent().is_none() {
        return Err(refused());
    }

    let paths = &ctx.manifest.paths;
    let game = canonical_lenient(&ctx.game_dir).ok_or_else(refused)?;
    let data = ctx.data_dir().ok().and_then(|d| canonical_lenient(&d));
    let resolve = |t: &Option<String>| t.as_ref().and_then(|t| ctx.resolve_path(t).ok()).and_then(|p| canonical_lenient(&p));
    let saves = resolve(&paths.saves);
    // Both the normal and the AppImage locations (`GameContext::mods_path`/`config_path` pick one
    // of them by the program found now; either may hold the player's files).
    let mods = resolve(&paths.mods);
    let mods_appimage = resolve(&paths.mods_appimage);
    let config_parent_of = |t: &Option<String>| {
        t.as_ref()
            .and_then(|t| ctx.resolve_path(t).ok())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .and_then(|p| canonical_lenient(&p))
    };
    let config_parent = config_parent_of(&paths.config);
    let config_appimage_parent = config_parent_of(&paths.config_appimage);
    let home = ctx.system.home.as_ref().and_then(|h| canonical_lenient(h));
    // The portable data folder holds player files whether or not the marker is there now.
    let portable = resolve(&paths.portable_data);
    // Recomp Hub's own folders in the game folder: the update work folder (rollback backup,
    // journal) and a portable Recomp Hub's data (state, safe-mode restore, logs).
    let own: Vec<PathBuf> = [".recomp-hub", "recomp-hub-data"].iter().filter_map(|n| canonical_lenient(&ctx.game_dir.join(n))).collect();
    // The game program, for both systems (a folder holding it is not a cache).
    let programs: Vec<PathBuf> = [&ctx.manifest.launch.windows, &ctx.manifest.launch.linux]
        .into_iter()
        .flatten()
        .flat_map(|p| p.program.iter())
        .filter_map(|rel| canonical_lenient(&ctx.game_dir.join(rel)))
        .collect();

    let protected = [
        Some(game.clone()),
        data.clone(),
        home,
        saves.clone(),
        mods.clone(),
        mods_appimage.clone(),
        config_parent,
        config_appimage_parent,
        portable.clone(),
    ];
    // Equal to, or containing, a protected folder or the program.
    if protected.iter().flatten().chain(&own).chain(&programs).any(|p| p.starts_with(&real)) {
        return Err(refused());
    }
    // Inside the player's saves, mods or portable data, or inside Recomp Hub's own folders.
    if [&saves, &mods, &mods_appimage, &portable].into_iter().flatten().chain(&own).any(|p| real.starts_with(p)) {
        return Err(refused());
    }
    let inside = |base: &Path| real.starts_with(base) && real != base;
    if !(inside(&game) || data.as_deref().is_some_and(inside)) {
        return Err(refused());
    }

    let mut freed = 0;
    let mut first_error = None;
    remove_contents(&real, &mut freed, &mut first_error, 0);
    match first_error {
        None => Ok(freed),
        Some(e) => Err(ClearError::Io(e)),
    }
}

fn note(first_error: &mut Option<std::io::Error>, path: &Path, e: std::io::Error) {
    if first_error.is_none() {
        *first_error = Some(std::io::Error::new(e.kind(), format!("{}: {e}", path.display())));
    }
}

fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            // A read-only file in a cache folder: clear the flag and try once more.
            let meta = std::fs::symlink_metadata(path)?;
            let mut perms = meta.permissions();
            if !perms.readonly() {
                return Err(e);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            std::fs::set_permissions(path, perms)?;
            std::fs::remove_file(path)
        }
        other => other,
    }
}

/// Removes a link itself, never what it points to.
fn remove_link(path: &Path, meta: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        if meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
            // Directory symlinks and junctions: RemoveDirectory removes the link only.
            return std::fs::remove_dir(path);
        }
    }
    let _ = meta;
    std::fs::remove_file(path)
}

fn remove_contents(dir: &Path, freed: &mut u64, first_error: &mut Option<std::io::Error>, depth: u32) {
    if depth > 256 {
        note(first_error, dir, std::io::Error::other("folders nested too deeply"));
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => return note(first_error, dir, e),
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                note(first_error, dir, e);
                continue;
            }
        };
        let path = entry.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                note(first_error, &path, e);
                continue;
            }
        };
        let result = if is_link(&meta) {
            remove_link(&path, &meta)
        } else if meta.is_dir() {
            remove_contents(&path, freed, first_error, depth + 1);
            std::fs::remove_dir(&path)
        } else {
            remove_file(&path).map(|()| *freed += meta.len())
        };
        if let Err(e) = result {
            note(first_error, &path, e);
        }
    }
}

/// When the driver changed since the stamp and the manifest says `driver_sensitive`, clears the
/// cache and records the new driver. Returns true when it cleared.
pub fn clear_if_driver_changed(ctx: &GameContext, hub_game_dir: &Path, fingerprint: &str) -> Result<bool, ClearError> {
    let Some(shaders) = &ctx.manifest.shaders else { return Ok(false) };
    if !shaders.driver_sensitive {
        return Ok(false);
    }
    let Some(stamp) = load_stamp(hub_game_dir) else { return Ok(false) };
    if stamp.fingerprint == fingerprint {
        return Ok(false);
    }
    clear(ctx)?;
    record_driver(hub_game_dir, fingerprint)?;
    Ok(true)
}

/// Runs the game's own shader step (`shaders.prepare`) with the progress protocol of
/// `crate::prepare` (same program, same rules: no shell, progress lines, cancel kills it).
/// Success requires exit code 0.
pub fn prepare(
    ctx: &GameContext,
    inputs: &BTreeMap<String, PathBuf>,
    log_path: &Path,
    on_event: &mut dyn FnMut(crate::prepare::Event),
    cancel: &AtomicBool,
) -> Result<(), crate::prepare::PrepareError> {
    use crate::launch::{build_command, LaunchError};
    use crate::prepare::{parse_line, Event, PrepareError};
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let Some(step) = ctx.manifest.shaders.as_ref().and_then(|s| s.prepare.as_ref()) else {
        return Err(PrepareError::Io(std::io::Error::other("This game has no shader preparation step.")));
    };
    let program = ctx.manifest.launch_program().ok_or(LaunchError::NoProgram)?;
    let mut command = build_command(ctx, program, &step.args, inputs)?;
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut log = std::fs::File::create(log_path)?;
    writeln!(log, "program: {:?}\narguments: {:?}", command.get_program(), command.get_args().collect::<Vec<_>>())?;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(LaunchError::Spawn)?;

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

    let pid = child.id();
    let watcher_stop = AtomicBool::new(false);
    let cancelled = AtomicBool::new(false);
    let mut last = String::new();
    let mut wrong: Option<(String, String)> = None;
    let stdout = child.stdout.take();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !watcher_stop.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    cancelled.store(true, Ordering::Relaxed);
                    kill(pid);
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

fn kill(pid: u32) {
    // The whole tree on Windows, since a shader step may start helpers of its own.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000)
            .status();
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill").args(["-TERM", &pid.to_string()]).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SystemDirs;

    const BASE: &str = r#"
schema = 1
[game]
id = "t"
name = "T"
[launch.windows]
program = ["T.exe"]
[launch.linux]
program = ["t"]
[paths]
data.windows = "{game_dir}/user"
data.linux = "{game_dir}/user"
saves = "{data}/saves"
mods = "{game_dir}/mods"
config = "{data}/config/settings.ini"
"#;

    fn context(dir: &Path, extra: &str) -> GameContext {
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("recomp-hub.toml"), format!("{BASE}{extra}")).unwrap();
        let mut c = GameContext::load(&game).unwrap();
        c.system = SystemDirs { home: Some(dir.join("home")), ..Default::default() };
        c
    }

    fn shader_ctx(dir: &Path, sensitive: bool) -> GameContext {
        context(dir, &format!("[shaders]\ncache = \"{{data}}/shadercache\"\ndriver_sensitive = {sensitive}\n"))
    }

    fn fill(folder: &Path) {
        std::fs::create_dir_all(folder.join("sub/deeper")).unwrap();
        std::fs::write(folder.join("a.bin"), [0u8; 100]).unwrap();
        std::fs::write(folder.join("sub/b.bin"), [0u8; 20]).unwrap();
        std::fs::write(folder.join("sub/deeper/c.bin"), [0u8; 3]).unwrap();
    }

    #[test]
    fn status_counts_and_compares_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let c = shader_ctx(dir.path(), true);
        let hub = dir.path().join("hub");
        let s = status(&c, &hub, "fp1").unwrap();
        assert!(!s.exists);
        assert_eq!((s.files, s.bytes, s.driver_changed), (0, 0, None));

        let cache = cache_folder(&c).unwrap().unwrap();
        fill(&cache);
        record_driver(&hub, "fp1").unwrap();
        let s = status(&c, &hub, "fp1").unwrap();
        assert!(s.exists);
        assert_eq!((s.files, s.bytes, s.driver_changed), (3, 123, Some(false)));
        assert_eq!(status(&c, &hub, "fp2").unwrap().driver_changed, Some(true));

        let none = context(dir.path(), "");
        assert!(status(&none, &hub, "fp1").is_none());
        assert!(matches!(clear(&none), Err(ClearError::NotConfigured)));
    }

    #[test]
    fn clear_removes_contents_keeps_folder() {
        let dir = tempfile::tempdir().unwrap();
        let c = shader_ctx(dir.path(), true);
        let cache = cache_folder(&c).unwrap().unwrap();
        assert_eq!(clear(&c).unwrap(), 0, "a missing folder has nothing to clear");
        fill(&cache);
        assert_eq!(clear(&c).unwrap(), 123);
        assert!(cache.is_dir());
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
    }

    #[test]
    fn refuses_base_and_outside_folders() {
        let dir = tempfile::tempdir().unwrap();
        let c = shader_ctx(dir.path(), true);
        let data = c.data_dir().unwrap();
        let outside = dir.path().join("elsewhere");
        let home = dir.path().join("home");
        let saves = data.join("saves");
        let in_saves = saves.join("cache");
        let mods = c.game_dir.join("mods");
        let config_parent = data.join("config");
        let folders: Vec<&Path> = vec![&c.game_dir, &data, &outside, &home, &saves, &in_saves, &mods, &config_parent];
        for f in &folders {
            std::fs::create_dir_all(f).unwrap();
            std::fs::write(f.join("keep.txt"), "x").unwrap();
        }
        for f in folders.iter().copied().chain([dir.path()]) {
            assert!(matches!(clear_folder_contents(&c, f), Err(ClearError::Refused(_))), "{f:?}");
        }
        for f in &folders {
            assert!(f.join("keep.txt").exists(), "{f:?}");
        }
        // A data sub-folder that contains the config folder is refused too.
        let mut c2 = c.clone();
        c2.manifest.paths.config = Some("{data}/cache/config/settings.ini".into());
        std::fs::create_dir_all(data.join("cache/config")).unwrap();
        assert!(matches!(clear_folder_contents(&c2, &data.join("cache")), Err(ClearError::Refused(_))));
        // The AppImage locations of mods and the settings file are protected too, whichever
        // program is found now.
        let mut c3 = c.clone();
        c3.manifest.paths.config = Some("{game_dir}/settings.ini".into());
        c3.manifest.paths.config_appimage = Some("{data}/appcfg/settings.ini".into());
        c3.manifest.paths.mods = Some("{game_dir}/mods".into());
        c3.manifest.paths.mods_appimage = Some("{data}/appmods".into());
        for f in [data.join("appcfg"), data.join("appmods"), data.join("appmods/sub")] {
            std::fs::create_dir_all(&f).unwrap();
            std::fs::write(f.join("keep.txt"), "x").unwrap();
            assert!(matches!(clear_folder_contents(&c3, &f), Err(ClearError::Refused(_))), "{f:?}");
            assert!(f.join("keep.txt").exists());
        }
        // A plain cache folder inside the game folder is accepted.
        let ok = c.game_dir.join("cache");
        fill(&ok);
        assert_eq!(clear_folder_contents(&c, &ok).unwrap(), 123);
    }

    #[test]
    fn refuses_program_and_launcher_folders() {
        // A manifest (untrusted) that points a cache at the folder holding the game program, at
        // the update work folder (rollback backup, journal), or at a portable Recomp Hub data
        // folder must not get them emptied.
        let dir = tempfile::tempdir().unwrap();
        let mut c = context(dir.path(), "[shaders]\ncache = \"{game_dir}/bin\"\n");
        c.manifest.launch.windows.as_mut().unwrap().program = vec!["bin/T.exe".into()];
        c.manifest.launch.linux.as_mut().unwrap().program = vec!["bin/t".into()];
        let folders = [
            c.game_dir.join("bin"),
            c.game_dir.join(".recomp-hub"),
            c.game_dir.join(".recomp-hub/backup"),
            c.game_dir.join("recomp-hub-data"),
            c.game_dir.join("recomp-hub-data/games"),
        ];
        for f in &folders {
            std::fs::create_dir_all(f).unwrap();
            std::fs::write(f.join("keep.txt"), "x").unwrap();
        }
        assert!(matches!(clear(&c), Err(ClearError::Refused(_))));
        for f in &folders {
            assert!(matches!(clear_folder_contents(&c, f), Err(ClearError::Refused(_))), "{f:?}");
            assert!(f.join("keep.txt").exists(), "{f:?}");
        }
        // A cache below the program's folder is still fine.
        let ok = c.game_dir.join("bin/shadercache");
        fill(&ok);
        assert_eq!(clear_folder_contents(&c, &ok).unwrap(), 123);
        assert!(c.game_dir.join("bin/keep.txt").exists());
    }

    #[test]
    fn refuses_portable_data_of_another_mode() {
        // The portable data folder holds the player's files even while the game is not in
        // portable mode (the marker can be added or removed at any time).
        let dir = tempfile::tempdir().unwrap();
        let mut c = shader_ctx(dir.path(), true);
        c.manifest.paths.portable_marker = Some("portable.txt".into());
        c.manifest.paths.portable_data = Some("{game_dir}/portable".into());
        let portable = c.game_dir.join("portable");
        std::fs::create_dir_all(&portable).unwrap();
        std::fs::write(portable.join("save.dat"), "x").unwrap();
        assert!(matches!(clear_folder_contents(&c, &portable), Err(ClearError::Refused(_))));
        assert!(portable.join("save.dat").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let c = shader_ctx(dir.path(), true);
        let outside = dir.path().join("outside");
        fill(&outside);
        // The cache folder itself is a link.
        let cache = cache_folder(&c).unwrap().unwrap();
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &cache).unwrap();
        assert!(matches!(clear(&c), Err(ClearError::Refused(_))));
        assert!(outside.join("a.bin").exists());
        // Links inside the cache are removed as links.
        std::fs::remove_file(&cache).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        std::os::unix::fs::symlink(&outside, cache.join("dirlink")).unwrap();
        std::os::unix::fs::symlink(outside.join("a.bin"), cache.join("filelink")).unwrap();
        clear(&c).unwrap();
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
        assert!(outside.join("a.bin").exists() && outside.join("sub/deeper/c.bin").exists());
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
            && link.exists()
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let c = shader_ctx(dir.path(), true);
        let outside = dir.path().join("outside");
        fill(&outside);
        let cache = cache_folder(&c).unwrap().unwrap();
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        if !junction(&cache, &outside) {
            eprintln!("junctions not available; skipped");
            return;
        }
        assert!(matches!(clear(&c), Err(ClearError::Refused(_))));
        assert!(outside.join("a.bin").exists());
        std::fs::remove_dir(&cache).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        assert!(junction(&cache.join("dirlink"), &outside));
        std::fs::write(cache.join("own.bin"), [0u8; 7]).unwrap();
        assert_eq!(clear(&c).unwrap(), 7);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
        assert!(outside.join("a.bin").exists() && outside.join("sub/deeper/c.bin").exists());
    }

    #[test]
    fn clears_only_when_driver_changed() {
        let dir = tempfile::tempdir().unwrap();
        let hub = dir.path().join("hub");
        let c = shader_ctx(dir.path(), true);
        let cache = cache_folder(&c).unwrap().unwrap();
        fill(&cache);
        // No stamp yet: nothing known, nothing cleared.
        assert!(!clear_if_driver_changed(&c, &hub, "a").unwrap());
        record_driver(&hub, "a").unwrap();
        assert!(!clear_if_driver_changed(&c, &hub, "a").unwrap());
        assert!(cache.join("a.bin").exists());
        assert!(clear_if_driver_changed(&c, &hub, "b").unwrap());
        assert!(cache.is_dir() && !cache.join("a.bin").exists());
        assert_eq!(load_stamp(&hub).unwrap().fingerprint, "b");

        let insensitive = shader_ctx(dir.path(), false);
        fill(&cache);
        assert!(!clear_if_driver_changed(&insensitive, &hub, "c").unwrap());
        assert!(cache.join("a.bin").exists());
    }

    #[test]
    fn prepare_needs_the_games_step() {
        let dir = tempfile::tempdir().unwrap();
        let c = shader_ctx(dir.path(), true);
        let cancel = AtomicBool::new(false);
        let result = prepare(&c, &BTreeMap::new(), &dir.path().join("log.txt"), &mut |_| {}, &cancel);
        assert!(result.is_err());

        let with_step = context(
            dir.path(),
            "[shaders]\ncache = \"{data}/shadercache\"\n[shaders.prepare]\nargs = [\"--shaders\"]\nlabel = \"Build shaders\"\n",
        );
        let result = prepare(&with_step, &BTreeMap::new(), &dir.path().join("log.txt"), &mut |_| {}, &cancel);
        assert!(matches!(result, Err(crate::prepare::PrepareError::Launch(crate::launch::LaunchError::ProgramMissing(_)))));
    }
}
