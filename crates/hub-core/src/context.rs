//! A loaded game: its manifest, its folder, and the resolution of manifest templates into real
//! paths and arguments.

use hub_manifest::template::{self, Piece, Var};
use hub_manifest::Manifest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Per-user folders of the operating system, read once from the environment.
#[derive(Debug, Clone, Default)]
pub struct SystemDirs {
    pub appdata: Option<PathBuf>,
    pub local_appdata: Option<PathBuf>,
    pub xdg_data: Option<PathBuf>,
    pub xdg_config: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl SystemDirs {
    pub fn from_env() -> SystemDirs {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = if cfg!(windows) { var("USERPROFILE") } else { var("HOME") };
        let xdg_data = var("XDG_DATA_HOME").or_else(|| home.as_ref().map(|h| h.join(".local").join("share")));
        let xdg_config = var("XDG_CONFIG_HOME").or_else(|| home.as_ref().map(|h| h.join(".config")));
        SystemDirs {
            appdata: var("APPDATA").or_else(|| xdg_config.clone()),
            local_appdata: var("LOCALAPPDATA").or_else(|| xdg_data.clone()),
            xdg_data,
            xdg_config,
            home,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("{0}")]
    Template(String),
    #[error("this system has no {0} folder")]
    MissingFolder(&'static str),
    #[error("{0} has not been chosen yet")]
    MissingInput(String),
}

/// A game folder with a valid manifest.
#[derive(Debug, Clone)]
pub struct GameContext {
    pub manifest: Manifest,
    /// Absolute folder holding recomp-hub.toml.
    pub game_dir: PathBuf,
    pub system: SystemDirs,
    /// Set when the manifest was translated from the game's `recomplauncher.json` (there is no
    /// `recomp-hub.toml`): the parts of that file Recomp Hub left out.
    pub imported: Option<Vec<String>>,
}

/// Whether a folder holds a game Recomp Hub can open: `recomp-hub.toml`, or else
/// `recomplauncher.json`.
pub fn is_game_folder(dir: &Path) -> bool {
    dir.join(hub_manifest::FILE_NAME).is_file() || dir.join(hub_manifest::compat::FILE_NAME).is_file()
}

impl GameContext {
    /// Loads `<dir>/recomp-hub.toml`; without one, `<dir>/recomplauncher.json` (translated by
    /// `hub_manifest::compat`). A hand-written manifest always wins.
    pub fn load(dir: &Path) -> Result<GameContext, hub_manifest::Error> {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        let own = dir.join(hub_manifest::FILE_NAME);
        let compat = dir.join(hub_manifest::compat::FILE_NAME);
        let (manifest, imported) = if !own.is_file() && compat.is_file() {
            let imported = hub_manifest::compat::load(&compat)?;
            (imported.manifest, Some(imported.notes))
        } else {
            (Manifest::load(&own)?, None)
        };
        Ok(GameContext { manifest, game_dir: dir, system: SystemDirs::from_env(), imported })
    }

    /// The file this game was read from: `recomp-hub.toml` or `recomplauncher.json`.
    pub fn manifest_file_name(&self) -> &'static str {
        if self.imported.is_some() { hub_manifest::compat::FILE_NAME } else { hub_manifest::FILE_NAME }
    }

    pub fn id(&self) -> &str {
        &self.manifest.game.id
    }

    /// The game's data folder ({data}).
    pub fn data_dir(&self) -> Result<PathBuf, ResolveError> {
        let paths = &self.manifest.paths;
        if let (Some(marker), Some(portable)) = (&paths.portable_marker, &paths.portable_data)
            && self.game_dir.join(marker).is_file()
        {
            return self.resolve_base_path(portable);
        }
        match self.manifest.data_template() {
            Some(t) => self.resolve_base_path(t),
            None => Ok(self.game_dir.join("user")),
        }
    }

    fn base(&self, var: &Var) -> Result<PathBuf, ResolveError> {
        let need = |p: &Option<PathBuf>, name| p.clone().ok_or(ResolveError::MissingFolder(name));
        match var {
            Var::GameDir => Ok(self.game_dir.clone()),
            Var::Data => self.data_dir(),
            Var::AppData => need(&self.system.appdata, "AppData"),
            Var::LocalAppData => need(&self.system.local_appdata, "LocalAppData"),
            Var::XdgData => need(&self.system.xdg_data, "XDG data"),
            Var::XdgConfig => need(&self.system.xdg_config, "XDG config"),
            Var::Home => need(&self.system.home, "home"),
            Var::Input(id) => Err(ResolveError::Template(format!("{{input:{id}}} is not a folder base"))),
        }
    }

    // Data templates cannot use {data} (the manifest validation guarantees it), so no recursion.
    fn resolve_base_path(&self, text: &str) -> Result<PathBuf, ResolveError> {
        let (base, relative) = template::parse_path(text).map_err(ResolveError::Template)?;
        let mut path = self.base(&base)?;
        for segment in relative.split('/').filter(|s| !s.is_empty() && *s != ".") {
            path.push(segment);
        }
        Ok(path)
    }

    /// A path template from the manifest as a real path.
    pub fn resolve_path(&self, text: &str) -> Result<PathBuf, ResolveError> {
        self.resolve_base_path(text)
    }

    /// An argument (or environment value) template, with the player's chosen inputs.
    pub fn expand(&self, text: &str, inputs: &BTreeMap<String, PathBuf>) -> Result<String, ResolveError> {
        let mut out = String::new();
        for piece in template::parse(text).map_err(ResolveError::Template)? {
            match piece {
                Piece::Text(t) => out.push_str(&t),
                Piece::Var(Var::Input(id)) => {
                    let path = inputs.get(&id).ok_or_else(|| {
                        let label = self.manifest.input(&id).map(|i| i.label.clone()).unwrap_or(id.clone());
                        ResolveError::MissingInput(label)
                    })?;
                    out.push_str(&path.to_string_lossy());
                }
                Piece::Var(var) => out.push_str(&self.base(&var)?.to_string_lossy()),
            }
        }
        Ok(out)
    }

    /// Whether the program that would be launched on this system (the first existing candidate
    /// of `launch.<system>.program`, as `crate::launch::find_program` picks it) is a file whose
    /// name ends in `.AppImage` (compared ignoring ASCII case). False when no program is found
    /// (also when the found candidate cannot be started, for example not marked executable).
    pub fn runs_appimage(&self) -> bool {
        let Some(program) = self.manifest.launch_program() else { return false };
        crate::launch::find_program(self, program).is_ok_and(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".appimage"))
        })
    }

    /// `normal`, or `appimage` when it is given and [`Self::runs_appimage`], resolved.
    fn pick_path(&self, normal: Option<&str>, appimage: Option<&str>) -> Result<Option<PathBuf>, ResolveError> {
        let Some(normal) = normal else { return Ok(None) };
        let template = match appimage {
            Some(a) if self.runs_appimage() => a,
            _ => normal,
        };
        self.resolve_path(template).map(Some)
    }

    /// The game's settings file (`paths.config`), resolved: `paths.config_appimage` instead when
    /// it is given and [`Self::runs_appimage`] (docs/PHASE4_DESIGN.md "Linux AppImage config
    /// location"). `Ok(None)` when the manifest names no settings file (`config_appimage` alone
    /// is never used: the manifest validation allows it only together with `config`).
    pub fn config_path(&self) -> Result<Option<PathBuf>, ResolveError> {
        let paths = &self.manifest.paths;
        self.pick_path(paths.config.as_deref(), paths.config_appimage.as_deref())
    }

    /// The game's mods folder (`paths.mods`), resolved: `paths.mods_appimage` instead when it is
    /// given and [`Self::runs_appimage`]. `Ok(None)` when the manifest names no mods folder.
    pub fn mods_path(&self) -> Result<Option<PathBuf>, ResolveError> {
        let paths = &self.manifest.paths;
        self.pick_path(paths.mods.as_deref(), paths.mods_appimage.as_deref())
    }

    /// An artwork file of the game folder, if the manifest names one and it exists.
    pub fn artwork(&self, relative: Option<&str>) -> Option<PathBuf> {
        let relative = relative?;
        template::check_relative(relative).ok()?;
        let path = self.game_dir.join(relative);
        path.is_file().then_some(path)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn context(dir: &Path, manifest: &str) -> GameContext {
        std::fs::write(dir.join("recomp-hub.toml"), manifest).unwrap();
        let mut c = GameContext::load(dir).unwrap();
        c.system = SystemDirs {
            appdata: Some(dir.join("appdata")),
            local_appdata: Some(dir.join("local")),
            xdg_data: Some(dir.join("xdg")),
            xdg_config: Some(dir.join("xdgc")),
            home: Some(dir.join("home")),
        };
        c
    }

    const M: &str = r#"
schema = 1
[game]
id = "t"
name = "T"
[launch]
args = ["--disc={input:game}", "{data}"]
[launch.windows]
program = ["T.exe"]
[launch.linux]
program = ["t"]
[paths]
data.windows = "{appdata}/TGame"
data.linux = "{xdg_data}/TGame"
portable_marker = "portable.txt"
portable_data = "{game_dir}/user"
saves = "{data}/saves"
[[inputs]]
id = "game"
label = "Disc"
kinds = ["file"]
extensions = ["iso"]
"#;

    #[test]
    fn recomplauncher_json_is_used_only_without_recomp_hub_toml() {
        let dir = std::env::temp_dir().join(format!("hub-ctx-compat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let json = r#"{"format": 1, "name": "Imported", "start": {"program": ["I.exe", "i"], "args": []},
            "config": [{"format": "ini", "file": [{"path": "{data}/i.ini"}]}], "actions": []}"#;
        std::fs::write(dir.join(hub_manifest::compat::FILE_NAME), json).unwrap();
        assert!(is_game_folder(&dir));
        let c = GameContext::load(&dir).unwrap();
        assert_eq!(c.id(), "imported");
        assert_eq!(c.manifest_file_name(), "recomplauncher.json");
        assert_eq!(c.imported.as_deref(), Some(&["actions: not used".to_string()][..]));
        // The game's data folder is handed to it, and its settings file is inside that folder.
        assert_eq!(c.manifest.launch.env.get("RECOMPLAUNCHER_DATA").map(String::as_str), Some("{data}"));
        // A hand-written manifest wins.
        let c = context(&dir, M);
        assert_eq!(c.id(), "t");
        assert!(c.imported.is_none());
        assert_eq!(c.manifest_file_name(), "recomp-hub.toml");
        // A broken recomplauncher.json is an error, not an empty game.
        std::fs::remove_file(dir.join("recomp-hub.toml")).unwrap();
        std::fs::write(dir.join(hub_manifest::compat::FILE_NAME), "{").unwrap();
        assert!(GameContext::load(&dir).is_err());
        std::fs::remove_file(dir.join(hub_manifest::compat::FILE_NAME)).unwrap();
        assert!(!is_game_folder(&dir));
    }

    #[test]
    fn resolves_data_and_portable_mode() {
        let dir = tempfile::tempdir().unwrap();
        let c = context(dir.path(), M);
        let expected = if cfg!(windows) { dir.path().join("appdata").join("TGame") } else { dir.path().join("xdg").join("TGame") };
        assert_eq!(c.data_dir().unwrap(), expected);
        assert_eq!(c.resolve_path("{data}/saves").unwrap(), expected.join("saves"));
        std::fs::write(dir.path().join("portable.txt"), "").unwrap();
        assert_eq!(c.data_dir().unwrap(), c.game_dir.join("user"));
    }

    const APPIMAGE: &str = r#"
schema = 1
[game]
id = "t"
name = "T"
[launch.windows]
program = ["T.exe"]
[launch.linux]
program = ["T.AppImage", "t"]
[paths]
data.windows = "{appdata}/TGame"
data.linux = "{xdg_data}/TGame"
config = "{game_dir}/T.ini"
config_appimage = "{data}/T.ini"
mods = "{game_dir}/mods"
mods_appimage = "{data}/mods"
[[inputs]]
id = "game"
label = "Disc"
kinds = ["file"]
extensions = ["iso"]
"#;

    /// The same program candidates for both systems (set after loading: the manifest validation
    /// only allows `.exe` programs for Windows, but the rule is about the name, on any system).
    fn programs(c: &mut GameContext, names: &[&str]) {
        for p in [c.manifest.launch.windows.as_mut().unwrap(), c.manifest.launch.linux.as_mut().unwrap()] {
            p.program = names.iter().map(|n| n.to_string()).collect();
        }
    }

    fn program(path: &Path) {
        std::fs::write(path, b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn config_and_mods_follow_the_program_found() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = context(dir.path(), APPIMAGE);
        programs(&mut c, &["T.AppImage", "T.exe"]);
        let data = c.data_dir().unwrap();
        // No program at all: the normal locations.
        assert!(!c.runs_appimage());
        assert_eq!(c.config_path().unwrap(), Some(c.game_dir.join("T.ini")));
        assert_eq!(c.mods_path().unwrap(), Some(c.game_dir.join("mods")));
        // Only the plain program exists: still the normal locations.
        program(&c.game_dir.join("T.exe"));
        program(&c.game_dir.join("t"));
        assert!(!c.runs_appimage());
        assert_eq!(c.config_path().unwrap(), Some(c.game_dir.join("T.ini")));
        // The AppImage is the first existing candidate: its data folder.
        program(&c.game_dir.join("T.AppImage"));
        assert!(c.runs_appimage());
        assert_eq!(c.config_path().unwrap(), Some(data.join("T.ini")));
        assert_eq!(c.mods_path().unwrap(), Some(data.join("mods")));
        // A folder named like an AppImage is not a program.
        std::fs::remove_file(c.game_dir.join("T.AppImage")).unwrap();
        std::fs::create_dir(c.game_dir.join("T.AppImage")).unwrap();
        assert!(!c.runs_appimage());
        assert_eq!(c.config_path().unwrap(), Some(c.game_dir.join("T.ini")));
    }

    #[test]
    fn appimage_name_ignores_ascii_case_and_needs_the_appimage_form() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = context(dir.path(), APPIMAGE);
        programs(&mut c, &["game.appimage"]);
        program(&c.game_dir.join("game.appimage"));
        assert!(c.runs_appimage());
        assert_eq!(c.config_path().unwrap(), Some(c.data_dir().unwrap().join("T.ini")));
        // Without the `_appimage` forms the normal ones are used, also for an AppImage.
        c.manifest.paths.config_appimage = None;
        c.manifest.paths.mods_appimage = None;
        assert_eq!(c.config_path().unwrap(), Some(c.game_dir.join("T.ini")));
        assert_eq!(c.mods_path().unwrap(), Some(c.game_dir.join("mods")));
        // No settings file or mods folder named at all.
        c.manifest.paths.config = None;
        c.manifest.paths.mods = None;
        assert_eq!(c.config_path().unwrap(), None);
        assert_eq!(c.mods_path().unwrap(), None);
        // A name that only contains the word is not an AppImage.
        programs(&mut c, &["game.AppImage.exe"]);
        program(&c.game_dir.join("game.AppImage.exe"));
        assert!(!c.runs_appimage());
    }

    #[test]
    fn expands_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let c = context(dir.path(), M);
        let mut inputs = BTreeMap::new();
        assert!(matches!(c.expand("--disc={input:game}", &inputs), Err(ResolveError::MissingInput(_))));
        inputs.insert("game".to_string(), PathBuf::from("D:/Games/My Disc.iso"));
        assert_eq!(c.expand("--disc={input:game}", &inputs).unwrap(), "--disc=D:/Games/My Disc.iso");
    }
}
