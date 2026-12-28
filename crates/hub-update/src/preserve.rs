//! Paths in the game folder that an update never replaces. docs/PHASE2_DESIGN.md rule 6.

use hub_core::GameContext;
use std::path::{Component, Path, PathBuf};

/// Relative paths (lower-cased, `/` separators) that are preserved together with everything
/// below them.
#[derive(Debug, Clone, Default)]
pub struct PreserveSet {
    pub paths: Vec<String>,
}

/// Always preserved, for every game. Not the launcher's program and `recomp-hub.toml`: an update
/// replaces them with checks of their own (launcher.rs) unless `updates.preserve` names them.
pub const ALWAYS: &[&str] = &[
    "recomp-hub.portable",
    "recomp-hub-data",
    ".recomp-hub",
];

/// Files with this ending are the player's backups (made by Recomp Hub) and are never replaced.
const BACKUP_SUFFIX: &str = ".recomp-hub-backup";

impl PreserveSet {
    /// [`ALWAYS`], `updates.preserve`, and every manifest path (config, mods, portable marker,
    /// portable data, saves, logs, cache, shaders.cache, diagnostics paths) and every chosen
    /// input that resolves to a place inside `ctx.game_dir`. `inputs` are the chosen input paths.
    pub fn for_game(ctx: &GameContext, inputs: &[std::path::PathBuf]) -> PreserveSet {
        let mut set = PreserveSet::default();
        for path in ALWAYS {
            set.add(path);
        }
        let manifest = &ctx.manifest;
        if let Some(updates) = &manifest.updates {
            for keep in &updates.preserve {
                set.add(keep);
            }
        }
        // The portable marker is a plain path relative to the game folder (see data_dir).
        if let Some(marker) = &manifest.paths.portable_marker
            && hub_manifest::template::check_relative(marker).is_ok()
        {
            set.add(marker);
        }
        let paths = &manifest.paths;
        let mut templates: Vec<&str> = Vec::new();
        // Both the normal and the AppImage forms: the player's files may be in either place.
        for t in [
            &paths.portable_data,
            &paths.config,
            &paths.config_appimage,
            &paths.saves,
            &paths.mods,
            &paths.mods_appimage,
            &paths.logs,
            &paths.cache,
        ]
        .into_iter()
        .flatten()
        {
            templates.push(t);
        }
        if let Some(data) = manifest.data_template() {
            templates.push(data);
        }
        if let Some(shaders) = &manifest.shaders {
            templates.push(&shaders.cache);
        }
        if let Some(diagnostics) = &manifest.diagnostics {
            if let Some(crash) = &diagnostics.crash_reports {
                templates.push(crash);
            }
            for log in &diagnostics.logs {
                templates.push(log);
            }
        }
        let mut resolved: Vec<PathBuf> = templates.iter().filter_map(|t| ctx.resolve_path(t).ok()).collect();
        if let Ok(data) = ctx.data_dir() {
            resolved.push(data);
        }
        resolved.extend(inputs.iter().cloned());
        for path in resolved {
            for relative in relative_inside(&ctx.game_dir, &path) {
                set.add(&relative);
            }
        }
        set
    }

    /// Whether `relative` (`/` or `\` separators) is preserved: equal to a preserved path or
    /// below one, comparing path components case-insensitively. Files ending in
    /// `.recomp-hub-backup` are always preserved.
    pub fn contains(&self, relative: &str) -> bool {
        let parts = components(relative);
        // A path that climbs cannot be matched by components: never call it "not preserved".
        if parts.iter().any(|p| p == "..") {
            return true;
        }
        if parts.last().is_some_and(|name| name.ends_with(BACKUP_SUFFIX)) {
            return true;
        }
        self.paths.iter().any(|kept| {
            let kept = components(kept);
            !kept.is_empty() && parts.len() >= kept.len() && parts.iter().zip(&kept).all(|(a, b)| a == b)
        })
    }

    fn add(&mut self, relative: &str) {
        let parts = components(relative);
        if parts.is_empty() || parts.iter().any(|p| p == "..") {
            return;
        }
        let joined = parts.join("/");
        if !self.paths.contains(&joined) {
            self.paths.push(joined);
        }
    }
}

/// Lower-cased components of a relative path, without empty and `.` parts. Trailing dots and
/// spaces are dropped from each component, as Windows does ("Saves." is "Saves"); on other
/// systems this only makes the set match more, which is the safe side.
fn components(relative: &str) -> Vec<String> {
    relative
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .map(|s| {
            let trimmed = if s == ".." { s } else { s.trim_end_matches(['.', ' ']) };
            if trimmed.is_empty() { s.to_lowercase() } else { trimmed.to_lowercase() }
        })
        .collect()
}

/// `path` relative to `game_dir` (lower-case, `/`), when it lies strictly inside it. Compared
/// lexically after making both absolute, and also after resolving links when both exist, so a
/// path counts as inside if either view says so (preserving more is the safe side).
pub(crate) fn relative_inside(game_dir: &Path, path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let (Some(root), Some(p)) = (lexical(game_dir), lexical(path))
        && let Some(rel) = strip(&root, &p)
    {
        out.push(rel);
    }
    if let (Ok(root), Ok(p)) = (std::fs::canonicalize(game_dir), std::fs::canonicalize(path))
        && let Some(rel) = strip(&root, &p)
        && !out.contains(&rel)
    {
        out.push(rel);
    }
    out
}

/// Absolute, with `.` and `..` resolved without touching the disk.
fn lexical(path: &Path) -> Option<PathBuf> {
    let absolute = std::path::absolute(path).ok()?;
    let mut out = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

/// Component-wise, case-insensitive prefix removal. None when `path` is not strictly below `root`.
fn strip(root: &Path, path: &Path) -> Option<String> {
    let root: Vec<String> = root.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    let path: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    if path.len() <= root.len() || path[..root.len()] != root[..] {
        return None;
    }
    Some(path[root.len()..].join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::SystemDirs;

    pub(crate) fn context(dir: &Path, manifest: &str) -> GameContext {
        GameContext {
            imported: None,
            manifest: hub_manifest::Manifest::parse(manifest).unwrap(),
            game_dir: std::path::absolute(dir).unwrap(),
            system: SystemDirs {
                appdata: Some(dir.join("..").join("outside-appdata")),
                local_appdata: Some(dir.join("..").join("outside-local")),
                xdg_data: Some(dir.join("..").join("outside-xdg")),
                xdg_config: Some(dir.join("..").join("outside-xdgc")),
                home: Some(dir.join("..").join("outside-home")),
            },
        }
    }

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
portable_marker = "Portable.txt"
portable_data = "{game_dir}/User"
config = "{game_dir}/Config/settings.ini"
mods = "{game_dir}/Mods"
saves = "{data}/saves"
logs = "{home}/elsewhere/logs"
cache = "{appdata}/sibling/cache"
[updates]
provider = "github"
repository = "o/n"
assets.windows = ["t.zip"]
assets.linux = ["t.tar.xz"]
preserve = ["Keep/This", "notes.txt"]
"#;

    #[test]
    fn matches_components_case_insensitively() {
        let set = PreserveSet { paths: vec!["a/b".into(), "x.txt".into()] };
        assert!(set.contains("a/b"));
        assert!(set.contains("A/B/c.txt"));
        assert!(set.contains("a\\B\\deep\\c.txt"));
        assert!(set.contains("./a//b/c"));
        assert!(!set.contains("a/bc"));
        assert!(!set.contains("a/bc/d"));
        assert!(!set.contains("a"));
        assert!(set.contains("X.TXT"));
        assert!(!set.contains("x.txt2"));
        assert!(set.contains("deep/settings.ini.recomp-hub-backup"));
        assert!(set.contains("Settings.INI.Recomp-Hub-Backup"));
        assert!(!PreserveSet::default().contains("anything"));
    }

    #[test]
    fn collects_manifest_paths_inside_the_game_folder() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), M);
        let inputs = vec![dir.path().join("Discs").join("game.iso"), dir.path().join("..").join("outside.iso")];
        let set = PreserveSet::for_game(&ctx, &inputs);
        for kept in ALWAYS {
            assert!(set.contains(kept), "{kept}");
        }
        assert!(set.contains(".recomp-hub/staging/x/file"));
        assert!(set.contains("keep/this/file"));
        assert!(set.contains("Notes.txt"));
        assert!(set.contains("portable.txt"));
        assert!(set.contains("user/saves/slot1"));
        assert!(set.contains("config/settings.ini"));
        assert!(!set.contains("config/other.ini"));
        assert!(set.contains("mods/a/mod.pak"));
        assert!(set.contains("discs/game.iso"));
        assert!(!set.contains("discs/other.iso"));
        assert!(!set.contains("keep"));
        assert!(!set.contains("game.exe"));
        // Nothing outside the game folder appears, and no path climbs out.
        assert!(set.paths.iter().all(|p| !p.contains("..") && !p.contains("elsewhere") && !p.contains("sibling")));
        assert!(set.paths.iter().all(|p| *p == p.to_lowercase()));
    }

    /// Both the normal and the AppImage settings file and mods folder are kept, whichever
    /// program is found now: the player's files may be in either place.
    #[test]
    fn appimage_config_and_mods_are_preserved_too() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = M.replace("program = [\"t\"]", "program = [\"t\", \"T.AppImage\"]").replace(
            "mods = \"{game_dir}/Mods\"\n",
            "mods = \"{game_dir}/Mods\"\nconfig_appimage = \"{game_dir}/AppCfg/settings.ini\"\nmods_appimage = \"{game_dir}/AppMods\"\n",
        );
        let ctx = context(dir.path(), &manifest);
        let set = PreserveSet::for_game(&ctx, &[]);
        assert!(set.contains("config/settings.ini"));
        assert!(set.contains("appcfg/settings.ini"));
        assert!(!set.contains("appcfg/other.ini"));
        assert!(set.contains("mods/a/mod.pak"));
        assert!(set.contains("appmods/a/mod.pak"));
    }

    /// Windows drops trailing dots and spaces from names, so a manifest path "Saves." or
    /// "settings.ini " is the same file as "Saves" / "settings.ini" for the game.
    #[test]
    fn trailing_dots_and_spaces_are_ignored() {
        let set = PreserveSet { paths: vec!["saves.".into(), "config/settings.ini ".into()] };
        assert!(set.contains("Saves/slot1"));
        assert!(set.contains("Config/settings.ini"));
        assert!(set.contains("config. /settings.ini"));
        assert!(!set.contains("config/settings.inix"));
        let dir = tempfile::tempdir().unwrap();
        let manifest = M.replace("{game_dir}/Config/settings.ini", "{game_dir}/Config/settings.ini.");
        let set = PreserveSet::for_game(&context(dir.path(), &manifest), &[]);
        assert!(set.contains("config/settings.ini"));
    }

    /// A path that climbs with `..` is never treated as "not preserved".
    #[test]
    fn parent_components_count_as_preserved() {
        let set = PreserveSet { paths: vec!["recomp-hub.toml".into()] };
        assert!(set.contains("Game/../recomp-hub.toml"));
        assert!(set.contains("../x"));
    }

    /// The launcher and the manifest are left to launcher.rs, unless the game keeps them itself.
    #[test]
    fn the_launcher_and_manifest_are_kept_only_when_the_game_says_so() {
        let exe = std::env::current_exe().unwrap();
        let game = exe.parent().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_uppercase();
        let set = PreserveSet::for_game(&context(game, M), &[]);
        assert!(!set.contains(&name) && !set.contains("recomp-hub.toml") && !set.contains("recomp-hub.exe"), "{:?}", set.paths);
        let keep = M.replace("\"notes.txt\"]", "\"notes.txt\", \"recomp-hub.toml\", \"launcher.exe\"]");
        let set = PreserveSet::for_game(&context(game, &keep), &[]);
        assert!(set.contains("recomp-hub.toml") && set.contains("Launcher.exe"));
    }

    #[test]
    fn data_folder_outside_the_game_is_not_listed() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = M.replace("[paths]", "[paths]\ndata.windows = \"{appdata}/TGame\"\ndata.linux = \"{xdg_data}/TGame\"");
        let game = dir.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        let mut ctx = context(&game, &manifest);
        ctx.system.appdata = Some(dir.path().join("appdata"));
        ctx.system.xdg_data = Some(dir.path().join("xdg"));
        let set = PreserveSet::for_game(&ctx, &[]);
        assert!(!set.paths.iter().any(|p| p.contains("tgame") || p.contains("saves")));
        // With the marker present the portable folder becomes the data folder: still preserved.
        std::fs::write(game.join("Portable.txt"), "").unwrap();
        let set = PreserveSet::for_game(&ctx, &[]);
        assert!(set.contains("user/saves/a"));
    }
}
