//! The mod manager (docs/PHASE3_DESIGN.md). Recomp Hub does not invent a mod system: the
//! manifest's `[mods]` section describes the game's own one (folders below `paths.mods`, how a
//! mod is switched on), and this crate offers the same operations safely:
//!
//! * [`scan`] lists the mods of a kind as the game sees them, with their on/off state;
//! * [`ini`] reads and writes the game's own per-mod ini file, byte for byte except the one value;
//! * [`check`] validates a zip, folder or file before anything is copied;
//! * [`ops`] adds, removes and switches mods (never while the game runs), journaled and
//!   recoverable ([`ops::recover`]);
//! * [`store`] is Recomp Hub's own store of removed and disabled mods
//!   (`<hub data>/games/<id>/mods/`): removing never deletes, only "Delete for good" does;
//! * [`conflicts`] reports files several enabled folder mods both change, and who wins;
//! * [`report`] shows what the game's log said about mods on its last run.
//!
//! Every function that touches Recomp Hub's own data takes `hub_game_dir`, the per-game folder
//! `<hub data>/games/<id>` (the same parameter `hub_core::safe_mode` and `hub_core::shaders`
//! take; the app derives it from the game's state.json path).
//!
//! Nothing here extracts, merges or patches a mod, runs a program, or downloads anything. Every
//! result that reports success was checked on disk.

pub mod check;
pub mod conflicts;
pub mod ini;
pub mod ops;
pub mod report;
pub mod scan;
pub mod store;

use hub_core::GameContext;
use hub_manifest::{EntryKind, ModKind};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

pub use check::{Checked, Limits};
pub use conflicts::{ModConflicts, Overlap};
pub use ini::SectionInfo;
pub use ops::{Added, OnExisting, SwitchState};
pub use report::LastRun;
pub use store::{Removed, RemovedInfo};

#[derive(Debug, thiserror::Error)]
pub enum ModError {
    /// `features.mods` is off, or the manifest has no `[mods]` kinds or no `paths.mods`.
    #[error("This game's manifest does not describe a mod system.")]
    NotConfigured,
    #[error("This game has no kind of mod called \"{0}\".")]
    UnknownKind(String),
    /// Every write is refused while Recomp Hub's game process runs (design rule 1).
    #[error("Close the game first: while it runs, it owns its mod settings.")]
    GameRunning,
    /// The name breaks rule 7 (or cannot be an ini section, rule 2).
    #[error("\"{name}\" cannot be used as a mod name: {reason}.")]
    BadName { name: String, reason: String },
    /// A mod with this name (compared ignoring case) is already there.
    #[error("A mod called \"{name}\" already exists.")]
    Exists { name: String },
    #[error("There is no mod called \"{name}\".")]
    NotFound { name: String },
    /// A source or action that the rules refuse; the text says why.
    #[error("{0}")]
    Refused(String),
    #[error("Not enough free space: {needed_mb} MB needed, {free_mb} MB free.")]
    DiskSpace { needed_mb: u64, free_mb: u64 },
    /// A path template could not be resolved on this system.
    #[error("{0}")]
    Resolve(String),
    /// A path the module would write lies outside the kind's folder, the mods folder and the
    /// hub's own store (rule 7).
    #[error("Refused to write {}: it is outside the mod folders.", .0.display())]
    Outside(PathBuf),
    /// The ini file could not be written (the old file is unchanged).
    #[error("Could not change the mod settings file: {0}")]
    IniWrite(String),
    /// An operation ran but its result, read back from disk, is not what was asked.
    #[error("The change could not be confirmed on disk: {0}")]
    Verify(String),
    /// Recomp Hub's own store (removed/disabled mods, journal) is damaged or unusable.
    #[error("Recomp Hub's mod store: {0}")]
    Store(String),
    #[error("Cancelled.")]
    Cancelled,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// What one mod is on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// A folder, named by the folder.
    Folder,
    /// A `.zip` file, named by the file name without `.zip`.
    Zip,
    /// A single file with an accepted extension, named by the file name with its extension.
    File,
}

impl Source {
    /// The manifest entry kind that accepts this source.
    pub fn entry_kind(self) -> EntryKind {
        match self {
            Source::Folder => EntryKind::Folder,
            Source::Zip => EntryKind::Zip,
            Source::File => EntryKind::File,
        }
    }

    /// "folder", "zip" or "file".
    pub fn label(self) -> &'static str {
        match self {
            Source::Folder => "folder",
            Source::Zip => "zip",
            Source::File => "file",
        }
    }
}

/// Where a mod currently sits (only `toggle = "move"` kinds have a disabled place).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// In the kind's folder, where the game finds it.
    Active,
    /// In Recomp Hub's disabled store `<hub_game_dir>/mods/disabled/<kind>/<name>`.
    Disabled,
}

/// Something the player should know about one listed mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModState {
    Ok,
    /// A link or junction in the kind's folder: listed as "skipped: link", never followed,
    /// never touched (size/files are 0, `enabled` is false).
    SkippedLink,
    /// `toggle = "move"`: the same name (ignoring case) is both in the kind's folder and in the
    /// disabled store. Both are listed (one [`Mod`] per place); neither is moved until the player
    /// picks which one to keep ([`ops::keep_one`]).
    InBothPlaces,
    /// The game's last log said it did not install this mod (set by [`report::apply`]).
    NotInstalled { reason: String },
    /// Windows only: the entry's name ends in a dot or a space (made by another system or a tool
    /// using `\\?\` paths). Windows opens such a name as another one (`Foo.` as `Foo`), so it is
    /// listed (counted through a `\\?\` path, or not at all) but never moved, switched or
    /// removed; the player renames it first. `reason` says why, for the screen.
    BadName { reason: String },
}

/// One mod as listed by [`scan::list`].
#[derive(Debug, Clone)]
pub struct Mod {
    /// The kind's id.
    pub kind: String,
    /// The name as the game sees it (folder name, zip name without `.zip`, file name).
    pub name: String,
    pub source: Source,
    pub place: Place,
    /// The entry itself (folder, zip or file).
    pub path: PathBuf,
    /// Bytes and regular files, counted with [`Limits`] and without following links.
    pub size: u64,
    pub files: u64,
    /// False when counting stopped at a limit (then `size`/`files` are lower bounds).
    pub count_complete: bool,
    /// Last modification time of the entry, Unix seconds.
    pub modified: Option<u64>,
    /// On as the game will see it at its next start (ini value, place, or always for
    /// `toggle = "none"`). The kind's `switch` is not folded in.
    pub enabled: bool,
    /// `toggle = "ini"`: lines in the mod's ini section other than the managed key (the game's
    /// per-part switches). Only the count is shown, never their meaning.
    pub other_ini_lines: usize,
    pub state: ModState,
}

/// A kind of mod resolved for one game: the manifest entry plus its real folders.
#[derive(Debug, Clone)]
pub struct Kind {
    pub def: ModKind,
    /// `paths.mods` (or `paths.mods_appimage` for an AppImage), resolved by
    /// [`GameContext::mods_path`].
    pub mods_dir: PathBuf,
    /// `<mods_dir>/<def.folder>`.
    pub folder: PathBuf,
    /// `<mods_dir>/<def.ini.file>` for `toggle = "ini"`.
    pub ini_file: Option<PathBuf>,
    /// Recomp Hub's store for this game: `<hub_game_dir>/mods`.
    pub store_dir: PathBuf,
    /// `<hub_game_dir>/mods/disabled/<id>` (used by `toggle = "move"`).
    pub disabled_dir: PathBuf,
}

impl Kind {
    /// All kinds of the manifest's `[mods]`, in manifest order. [`ModError::NotConfigured`]
    /// unless [`is_configured`]. The resolved folders are checked on disk (through links and
    /// junctions) before they are used: [`ModError::Refused`] when the mods folder or a kind
    /// folder is a place Recomp Hub must never move entries in (see `check_mod_folders`).
    pub fn all(ctx: &GameContext, hub_game_dir: &Path) -> Result<Vec<Kind>, ModError> {
        if !is_configured(ctx) {
            return Err(ModError::NotConfigured);
        }
        let Some(mods) = ctx.manifest.mods.as_ref() else {
            return Err(ModError::NotConfigured);
        };
        // `paths.mods`, or `paths.mods_appimage` when the game runs as an AppImage.
        let Some(mods_dir) = ctx.mods_path().map_err(|e| ModError::Resolve(e.to_string()))? else {
            return Err(ModError::NotConfigured);
        };
        let kinds: Vec<Kind> = mods
            .kinds
            .iter()
            .map(|def| Kind {
                folder: mods_dir.join(&def.folder),
                ini_file: def.ini.as_ref().map(|i| mods_dir.join(&i.file)),
                mods_dir: mods_dir.clone(),
                store_dir: store::root(hub_game_dir),
                disabled_dir: store::disabled_dir(hub_game_dir, &def.id),
                def: def.clone(),
            })
            .collect();
        check_mod_folders(ctx, hub_game_dir, &mods_dir, &kinds)?;
        Ok(kinds)
    }

    /// The kind with this id.
    pub fn get(ctx: &GameContext, hub_game_dir: &Path, id: &str) -> Result<Kind, ModError> {
        Kind::all(ctx, hub_game_dir)?
            .into_iter()
            .find(|k| k.id() == id)
            .ok_or_else(|| ModError::UnknownKind(id.to_string()))
    }

    pub fn id(&self) -> &str {
        &self.def.id
    }

    /// Whether `entries` lists this source.
    pub fn accepts(&self, source: Source) -> bool {
        self.def.entries.contains(&source.entry_kind())
    }

    /// The folders this kind may write in (rule 7): its folder, the mods folder and the store.
    pub fn allowed_roots(&self) -> [&Path; 3] {
        [&self.folder, &self.mods_dir, &self.store_dir]
    }
}

/// `features.mods` is on, `paths.mods` is set and `[mods]` has at least one kind.
pub fn is_configured(ctx: &GameContext) -> bool {
    ctx.manifest.features.mods
        && ctx.manifest.paths.mods.is_some()
        && ctx.manifest.mods.as_ref().is_some_and(|m| !m.kinds.is_empty())
}

/// The folders the mod manager writes in must be ordinary folders of their own (on-disk check of
/// [`Kind::all`], after the manifest's lexical validation): `mods_dir` and every kind folder, as
/// written and as resolved through links and junctions ([`lies_inside`], [`same_place`]), may
/// not be the top of a file system, nor be or contain the home folder, the game folder or its
/// data folder (lying inside them is the ordinary layout); may not
/// be, contain or lie inside Recomp Hub's store, `hub_game_dir` or Recomp Hub's data folder (the
/// parent of `games/` above `hub_game_dir`), nor the game's saves, portable data or cache folder;
/// and may not contain the game's launch program. [`ModError::Refused`] says which rule.
fn check_mod_folders(ctx: &GameContext, hub_game_dir: &Path, mods_dir: &Path, kinds: &[Kind]) -> Result<(), ModError> {
    let mut not_equal: Vec<(PathBuf, &str)> = vec![(ctx.game_dir.clone(), "the game's own folder")];
    if let Ok(data) = ctx.data_dir() {
        not_equal.push((data, "the game's data folder"));
    }
    if let Some(home) = &ctx.system.home {
        not_equal.push((home.clone(), "your home folder"));
    }
    let mut apart: Vec<(PathBuf, &str)> = vec![
        (store::root(hub_game_dir), "Recomp Hub's mod store"),
        (hub_game_dir.to_path_buf(), "Recomp Hub's folder for this game"),
    ];
    if let Some(games) = hub_game_dir.parent()
        && games.file_name().is_some_and(|n| n == "games")
        && let Some(hub_data) = games.parent()
    {
        apart.push((hub_data.to_path_buf(), "Recomp Hub's data folder"));
    }
    let paths = &ctx.manifest.paths;
    for (template, what) in [
        (&paths.saves, "the game's saves folder"),
        (&paths.portable_data, "the game's portable data folder"),
        (&paths.cache, "the game's cache folder"),
    ] {
        if let Some(Ok(path)) = template.as_deref().map(|t| ctx.resolve_path(t)) {
            apart.push((path, what));
        }
    }
    let programs: Vec<(PathBuf, &str)> = ctx
        .manifest
        .launch_program()
        .map(|p| p.program.iter().map(|name| (ctx.game_dir.join(name), name.as_str())).collect())
        .unwrap_or_default();

    let mut folders: Vec<(&Path, String)> = vec![(mods_dir, "The mods folder".to_string())];
    folders.extend(kinds.iter().map(|k| (k.folder.as_path(), format!("The folder of {}", k.def.label))));
    for (dir, what) in folders {
        let refuse = |reason: String| {
            ModError::Refused(format!(
                "{what} ({}) {reason}, so Recomp Hub will not change mods there. The game's manifest (paths.mods) must name a folder of its own.",
                dir.display()
            ))
        };
        if lexical(dir).parent().is_none() || resolved(dir).parent().is_none() {
            return Err(refuse("is the top of a drive or file system".to_string()));
        }
        for (place, label) in &not_equal {
            if same_place(dir, place) {
                return Err(refuse(format!("is {label}")));
            }
            // A folder above one of these would list it (or a folder holding it) as a mod.
            if lies_inside(place, dir) {
                return Err(refuse(format!("contains {label}")));
            }
        }
        for (place, label) in &apart {
            if same_place(dir, place) {
                return Err(refuse(format!("is {label}")));
            }
            if lies_inside(dir, place) {
                return Err(refuse(format!("lies inside {label}")));
            }
            if lies_inside(place, dir) {
                return Err(refuse(format!("contains {label}")));
            }
        }
        for (program, name) in &programs {
            if lies_inside(program, dir) {
                return Err(refuse(format!("contains the game's program ({name})")));
            }
        }
    }
    Ok(())
}

/// Absolute, with `.` dropped and `..` applied lexically (no file system access but the current
/// directory for relative paths).
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in abs.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// [`lexical`], then the longest existing ancestor resolved by the file system (links,
/// junctions, letter case and short 8.3 names on Windows); the missing rest is appended as is.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    let full = lexical(path);
    let mut base = full.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(base) {
            let mut out = real;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (base.file_name(), base.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                base = parent;
            }
            _ => return full,
        }
    }
}

/// Whether `inner` lies inside (or is) `outer` by **either** view: as written, or as the file
/// system resolves it (through links and junctions, other letter case, short names). For a
/// refusal both views must be checked: a folder reached through a junction, or spelled in other
/// case on Windows, is the same folder. ([`confine`] is the opposite test for writes and requires
/// both.)
pub(crate) fn lies_inside(inner: &Path, outer: &Path) -> bool {
    lexical(inner).starts_with(lexical(outer)) || resolved(inner).starts_with(resolved(outer))
}

/// Whether `a` and `b` are the same folder by either view (see [`lies_inside`]).
pub(crate) fn same_place(a: &Path, b: &Path) -> bool {
    lexical(a) == lexical(b) || resolved(a) == resolved(b)
}

/// Rule 7: `path` lies inside one of `roots`, compared lexically (after making both absolute
/// and normalising `.`/`..`) and again after resolving links of the longest existing ancestor.
/// Anything else is [`ModError::Outside`].
pub fn confine(path: &Path, roots: &[&Path]) -> Result<(), ModError> {
    let lexical_path = lexical(path);
    let resolved_path = resolved(path);
    let inside = roots
        .iter()
        .any(|root| lexical_path.starts_with(lexical(root)) && resolved_path.starts_with(resolved(root)));
    if inside { Ok(()) } else { Err(ModError::Outside(path.to_path_buf())) }
}

/// Two mod names name the same mod for "already exists" and "in both places": equal after
/// `str::to_lowercase` on both (case-insensitive like Windows file systems).
pub fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// Current time, Unix seconds.
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_compare_ignoring_case() {
        assert!(same_name("Alpha", "alpha"));
        assert!(same_name("ÉTÉ", "été"));
        assert!(!same_name("alpha", "alpha2"));
    }

    #[test]
    fn confine_checks_lexically_and_after_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("mods");
        std::fs::create_dir_all(root.join("files")).unwrap();
        let roots = [root.as_path()];
        assert!(confine(&root.join("files").join("a"), &roots).is_ok());
        assert!(confine(&root.join("not-yet").join("deeper"), &roots).is_ok());
        assert!(matches!(confine(&root.join("..").join("other"), &roots), Err(ModError::Outside(_))));
        assert!(confine(&root.join("files").join("..").join("..").join("mods2"), &roots).is_err());
        assert!(confine(&dir.path().join("mods2"), &roots).is_err(), "a sibling with the same prefix");
        assert!(confine(dir.path(), &roots).is_err());

        // A link inside the root that points outside it is refused.
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let link = root.join("link");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&outside, &link).is_ok();
        #[cfg(windows)]
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .is_ok_and(|o| o.status.success());
        if made {
            assert!(confine(&link.join("x"), &roots).is_err());
        } else {
            eprintln!("skipped: could not create a link");
        }
    }

    const MANIFEST: &str = include_str!("../../../examples/test-game/recomp-hub.toml");

    /// The test game's manifest in `<root>/game`, home `<root>/home`, `paths.mods` = `mods`.
    fn ctx_with(root: &Path, mods: &str) -> GameContext {
        let game = root.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::write(game.join("recomp-hub.toml"), MANIFEST).unwrap();
        let mut ctx = GameContext::load(&game).unwrap();
        ctx.system = hub_core::SystemDirs { home: Some(root.join("home")), ..hub_core::SystemDirs::default() };
        ctx.manifest.paths.mods = Some(mods.to_string());
        ctx
    }

    /// Removes a directory link itself (a unix symlink or a Windows junction), never its target.
    fn unlink(link: &Path) {
        std::fs::remove_file(link).or_else(|_| std::fs::remove_dir(link)).unwrap();
    }

    fn refused_text(r: Result<Vec<Kind>, ModError>) -> String {
        match r {
            Err(ModError::Refused(t)) => t,
            Err(e) => panic!("expected a refusal, got {e}"),
            Ok(k) => panic!("expected a refusal, got {} kinds at {}", k.len(), k[0].mods_dir.display()),
        }
    }

    #[test]
    fn mod_folders_in_protected_places_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let hub = root.join("home").join("hubdata").join("games").join("test-game");
        // The ordinary layout is accepted.
        let kinds = Kind::all(&ctx_with(root, "{data}/mods"), &hub).unwrap();
        assert_eq!(kinds[0].mods_dir, root.join("game").join("user").join("mods"));
        let cases: &[(&str, &str)] = &[
            ("{game_dir}", "the game's own folder"),
            ("{data}", "the game's data folder"),
            ("{home}", "your home folder"),
            ("{data}/saves", "saves"),
            ("{data}/saves/mods", "saves"),
            ("{home}/hubdata/games/test-game/mods/x", "Recomp Hub"),
            ("{home}/hubdata/games/test-game", "Recomp Hub"),
            ("{home}/hubdata/other", "Recomp Hub"),
            ("{home}/hubdata", "Recomp Hub"),
        ];
        for (mods, reason) in cases {
            let t = refused_text(Kind::all(&ctx_with(root, mods), &hub));
            assert!(t.contains(reason), "{mods}: {t}");
        }
        // Cache and portable data, also when the mods folder only contains them.
        let mut ctx = ctx_with(root, "{data}/mods");
        ctx.manifest.paths.cache = Some("{data}/mods/files/cache".into());
        assert!(refused_text(Kind::all(&ctx, &hub)).contains("cache"));
        let mut ctx = ctx_with(root, "{game_dir}/portable/mods");
        ctx.manifest.paths.portable_data = Some("{game_dir}/portable".into());
        assert!(refused_text(Kind::all(&ctx, &hub)).contains("portable"));
        // A folder that holds the game's program.
        let mut ctx = ctx_with(root, "{game_dir}/bin");
        for program in [ctx.manifest.launch.windows.as_mut(), ctx.manifest.launch.linux.as_mut()].into_iter().flatten() {
            program.program = vec!["bin/TestGame.exe".into(), "bin/TestGame".into()];
        }
        assert!(refused_text(Kind::all(&ctx, &hub)).contains("program"));
    }

    #[test]
    fn mod_folders_reached_through_links_are_checked_where_they_lead() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let hub = root.join("home").join("hubdata").join("games").join("test-game");
        let ctx = ctx_with(root, "{game_dir}/linked");
        let data = root.join("game").join("user");
        std::fs::create_dir_all(data.join("saves")).unwrap();
        std::fs::create_dir_all(hub.join("mods")).unwrap();
        let link = root.join("game").join("linked");
        if !check::tests::dir_link(&root.join("home"), &link) {
            eprintln!("skipped: could not create a link");
            return;
        }
        assert!(refused_text(Kind::all(&ctx, &hub)).contains("your home folder"));
        unlink(&link);
        // The mods folder leads into Recomp Hub's store.
        assert!(check::tests::dir_link(&hub.join("mods"), &link));
        assert!(refused_text(Kind::all(&ctx, &hub)).contains("Recomp Hub"));
        unlink(&link);
        // The top of the file system.
        let top = root.ancestors().last().unwrap().to_path_buf();
        if check::tests::dir_link(&top, &link) {
            assert!(refused_text(Kind::all(&ctx, &hub)).contains("top of"));
            unlink(&link);
        } else {
            eprintln!("skipped: could not link to the top of the file system");
        }
        // A kind folder (not the mods folder) that is a link to the saves.
        let ctx = ctx_with(root, "{data}/mods");
        std::fs::create_dir_all(data.join("mods")).unwrap();
        assert!(check::tests::dir_link(&data.join("saves"), &data.join("mods").join("files")));
        let t = refused_text(Kind::all(&ctx, &hub));
        assert!(t.contains("saves") && t.contains("File mods"), "{t}");
    }

    #[test]
    fn mod_folders_that_contain_home_game_or_data_are_refused() {
        // Recomp Hub's data lies elsewhere, so only the home/game/data rules can refuse.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let hub = root.join("hub").join("test-game");
        // A folder above the home folder (all users' folders would be listed as mods).
        let mut ctx = ctx_with(root, "{game_dir}/linked");
        ctx.system.home = Some(root.join("users").join("me"));
        std::fs::create_dir_all(root.join("users").join("me")).unwrap();
        let link = root.join("game").join("linked");
        if !check::tests::dir_link(&root.join("users"), &link) {
            eprintln!("skipped: could not create a link");
            return;
        }
        assert!(refused_text(Kind::all(&ctx, &hub)).contains("contains your home folder"));
        unlink(&link);
        // A folder above the game's data folder (the data folder would be listed as a mod).
        let mut ctx = ctx_with(root, "{game_dir}/linked");
        std::fs::create_dir_all(root.join("appdata").join("TestGame")).unwrap();
        ctx.system.appdata = Some(root.join("appdata"));
        ctx.system.xdg_data = Some(root.join("appdata"));
        ctx.manifest.paths.data.windows = Some("{appdata}/TestGame".into());
        ctx.manifest.paths.data.linux = Some("{xdg_data}/TestGame".into());
        ctx.manifest.paths.saves = None;
        ctx.manifest.paths.portable_data = None;
        ctx.manifest.paths.cache = None;
        assert!(check::tests::dir_link(&root.join("appdata"), &link));
        assert!(refused_text(Kind::all(&ctx, &hub)).contains("contains the game's data folder"));
        unlink(&link);
    }

    #[test]
    fn sources_map_to_entry_kinds() {
        for (source, entry, label) in
            [(Source::Folder, EntryKind::Folder, "folder"), (Source::Zip, EntryKind::Zip, "zip"), (Source::File, EntryKind::File, "file")]
        {
            assert_eq!((source.entry_kind(), source.label()), (entry, label));
        }
    }
}
