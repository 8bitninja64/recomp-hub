//! What Recomp Hub remembers per game (setup progress, chosen files, launcher preferences),
//! stored as JSON in Recomp Hub's own data folder, never in the game's files.
//! Writes go to a temporary file that then replaces the old one, so an interrupted write
//! leaves the previous state intact.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Recomp Hub's own data folder: `recomp-hub-data` next to the executable when a file
/// `recomp-hub.portable` is there, otherwise the per-user folder.
pub fn hub_data_dir(executable_dir: &Path, system: &crate::SystemDirs) -> PathBuf {
    if executable_dir.join("recomp-hub.portable").is_file() {
        return executable_dir.join("recomp-hub-data");
    }
    let base = if cfg!(windows) { system.appdata.clone() } else { system.xdg_data.clone() };
    base.map(|b| b.join("RecompHub")).unwrap_or_else(|| executable_dir.join("recomp-hub-data"))
}

/// The data folder for a launcher in `executable_dir`: beside the launcher, so nothing is put in
/// a place the player does not know about. The per-user folder ([`hub_data_dir`]) is used when it
/// already holds this game's state (`game_id`; without a game beside the launcher: any state), or
/// when the launcher's folder cannot be written to.
pub fn choose_hub_dir(executable_dir: &Path, system: &crate::SystemDirs, game_id: Option<&str>) -> PathBuf {
    let local = executable_dir.join("recomp-hub-data");
    let user = hub_data_dir(executable_dir, system);
    if user == local || local.is_dir() {
        return local;
    }
    let in_use = match game_id {
        Some(id) => game_state_path(&user, id).is_file(),
        None => user.is_dir(),
    };
    if in_use || !make_writable_dir(&local) { user } else { local }
}

/// Makes `dir` and tries to write in it. Leaves nothing behind when that fails.
fn make_writable_dir(dir: &Path) -> bool {
    let probe = dir.join(".write-test");
    let ok = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&probe, b"")).is_ok();
    let _ = std::fs::remove_file(&probe);
    if !ok {
        let _ = std::fs::remove_dir(dir);
    }
    ok
}

/// The setup wizard's pages, in order. Saved so an interrupted setup resumes where it was.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SetupStep {
    #[default]
    Welcome,
    Install,
    Locate,
    Prepare,
    Shaders,
    Controller,
    Graphics,
    Finish,
}

/// A file the player chose and how it was verified.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenInput {
    pub path: PathBuf,
    /// Size and modification time when it was verified: a different file is verified again.
    pub size: u64,
    pub modified: u64,
    /// The known dump it matched, if any.
    pub recognized: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WhilePlaying {
    /// Minimize Recomp Hub while the game runs and show it again afterwards.
    #[default]
    Minimize,
    /// Keep the window as it is.
    Stay,
    /// Close Recomp Hub once the game has started.
    Close,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GameState {
    pub inputs: BTreeMap<String, ChosenInput>,
    pub setup_step: SetupStep,
    pub setup_complete: bool,
    /// The copy made by first-time setup (`[install]`). A damaged value is read as none.
    #[serde(deserialize_with = "lenient_default")]
    pub install: Option<crate::install::InstallRecord>,
    /// Skip the launcher window and start the game when Recomp Hub opens (if it is ready).
    pub direct_launch: bool,
    pub while_playing: WhilePlaying,
    pub graphics_preset: Option<String>,
    pub last_launch_unix: Option<u64>,
    pub updates: UpdateState,
    /// The player's theme for this game. A damaged value is read as the default, so it does not
    /// set the rest of this file aside.
    #[serde(deserialize_with = "lenient_default")]
    pub theme: crate::theme::ThemeChoice,
    /// The stamps of preparation steps that succeeded (`[[prepare.steps]]` with `stamp`), by
    /// step id. A damaged value is read as none: those steps run again.
    #[serde(deserialize_with = "lenient_default")]
    pub prepare_stamps: BTreeMap<String, StepStamp>,
    /// Components Recomp Hub installed (`[[components]]`), by id. A damaged value is read as
    /// none: the folders then count as holding files Recomp Hub did not place, and are left
    /// alone.
    #[serde(deserialize_with = "lenient_default")]
    pub components: BTreeMap<String, ComponentRecord>,
}

/// What Recomp Hub placed for one component: the SHA-256 of the download it came from, and
/// every file, relative to the component's folder (`/` separators).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentRecord {
    pub sha256: String,
    pub files: BTreeMap<String, PlacedFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedFile {
    pub size: u64,
    pub sha256: String,
}

/// What a preparation step saw when it last succeeded: the SHA-256 over its program, its
/// arguments and its stamp files, and each file's size and modification time (so an unchanged
/// file is not read again to check it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepStamp {
    pub digest: String,
    pub files: Vec<StampedFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StampedFile {
    pub path: PathBuf,
    pub size: u64,
    pub modified: u64,
}

fn lenient_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Updates of one game, as last seen (so the home screen can say "Update available" offline).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// Check for updates when Recomp Hub opens (at most once a day). Off until the player
    /// turns it on: no network request is made without their choice.
    pub auto_check: bool,
    /// Include pre-releases (only offered when the manifest has the experimental channel).
    pub experimental: bool,
    pub last_check_unix: Option<u64>,
    /// The newest version found for this system at the last check, if newer than installed.
    pub available: Option<String>,
    /// A version the player chose to skip.
    pub skipped: Option<String>,
    /// The last update error, shown until the next successful check or install.
    pub last_error: Option<String>,
    /// The version the last update installed, while it still has to be prepared again (the game
    /// was prepared before that update). Cleared when preparation succeeds or the previous
    /// version is put back. Until then the backup holds the last prepared version, so another
    /// update is refused rather than replacing it.
    pub prepare_pending: Option<String>,
}

/// Launcher-wide preferences.
///
/// `Default` is the first run (no settings file yet). A file that exists but lacks a field
/// added later is read with the rules of `HubSettingsFile` below, so an older file keeps the
/// player's earlier choices.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "HubSettingsFile")]
pub struct HubSettings {
    pub reduced_motion: bool,
    pub high_contrast: bool,
    /// Interface size follows the window ("Automatic"). The default for new settings files.
    pub ui_scale_auto: bool,
    /// Manual interface size in percent, 75..=200 (used when `ui_scale_auto` is off, and kept
    /// while it is on so switching back restores it).
    pub ui_scale: u32,
    /// The last game folder opened, for starting without arguments.
    pub last_game_dir: Option<PathBuf>,
    /// The interface language code (`de`); None follows the system language.
    pub language: Option<String>,
    /// Show a game's optional developer support link (Settings > About and Game Info).
    pub show_support_links: bool,
    /// Volume of a game's interface sounds in percent (0 is off; 0, 25, 50, 75 or 100).
    pub sound_volume: u32,
    /// The system's accessibility preferences (animations off, high contrast) were applied on
    /// the first run. After that the player's own choices win.
    pub system_preferences_applied: bool,
}

impl Default for HubSettings {
    fn default() -> Self {
        HubSettings {
            reduced_motion: false,
            high_contrast: false,
            ui_scale_auto: true,
            ui_scale: 100,
            last_game_dir: None,
            language: None,
            show_support_links: true,
            sound_volume: 50,
            system_preferences_applied: false,
        }
    }
}

impl HubSettings {
    /// Applies the system's preferences once, on the first run. Returns true when the settings
    /// changed and should be saved; later calls change nothing. Reduced motion is not one of them:
    /// it starts off whatever the system says.
    pub fn apply_system_preferences_once(&mut self, high_contrast: bool) -> bool {
        if self.system_preferences_applied {
            return false;
        }
        self.high_contrast |= high_contrast;
        self.system_preferences_applied = true;
        true
    }
}

/// The settings file as written by any version: every field optional. A field of the wrong
/// type (a hand edit such as `"ui_scale": 125.0`) is read as missing, so one bad value does not
/// set the whole file aside and reset every other choice.
#[derive(Deserialize, Default)]
#[serde(default)]
struct HubSettingsFile {
    #[serde(deserialize_with = "lenient")]
    reduced_motion: Option<bool>,
    #[serde(deserialize_with = "lenient")]
    high_contrast: Option<bool>,
    #[serde(deserialize_with = "lenient")]
    ui_scale_auto: Option<bool>,
    #[serde(deserialize_with = "lenient")]
    ui_scale: Option<u32>,
    #[serde(deserialize_with = "lenient")]
    last_game_dir: Option<PathBuf>,
    #[serde(deserialize_with = "lenient")]
    language: Option<String>,
    #[serde(deserialize_with = "lenient")]
    show_support_links: Option<bool>,
    #[serde(deserialize_with = "lenient")]
    sound_volume: Option<u32>,
    #[serde(deserialize_with = "lenient")]
    system_preferences_applied: Option<bool>,
}

/// Reads one settings value; a value of the wrong type becomes None instead of an error.
fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

impl From<HubSettingsFile> for HubSettings {
    fn from(file: HubSettingsFile) -> Self {
        let defaults = HubSettings::default();
        HubSettings {
            reduced_motion: file.reduced_motion.unwrap_or(defaults.reduced_motion),
            high_contrast: file.high_contrast.unwrap_or(defaults.high_contrast),
            // A file with a saved percentage but no `ui_scale_auto` predates "Automatic": the
            // player's percentage stays.
            ui_scale_auto: file.ui_scale_auto.unwrap_or(file.ui_scale.is_none()),
            ui_scale: file.ui_scale.unwrap_or(defaults.ui_scale),
            last_game_dir: file.last_game_dir,
            language: file.language.filter(|l| !l.trim().is_empty()),
            show_support_links: file.show_support_links.unwrap_or(defaults.show_support_links),
            sound_volume: file.sound_volume.map_or(defaults.sound_volume, |v| v.min(100)),
            // A file that exists is not a first run.
            system_preferences_applied: file.system_preferences_applied.unwrap_or(true),
        }
    }
}

/// Reads JSON, or the default when the file is missing. A damaged file is kept aside as
/// `<name>.damaged` and the default is used.
pub fn load_json<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> T {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("json.damaged"));
                T::default()
            }
        },
        Err(_) => T::default(),
    }
}

/// Writes JSON atomically (temporary file, flush, rename).
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// The state file of one game.
pub fn game_state_path(hub_dir: &Path, game_id: &str) -> PathBuf {
    hub_dir.join("games").join(game_id).join("state.json")
}

pub fn settings_path(hub_dir: &Path) -> PathBuf {
    hub_dir.join("settings.json")
}

/// Size and modification time (seconds) of a file or folder.
pub fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some((if meta.is_file() { meta.len() } else { 0 }, modified))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_and_survives_damage() {
        let dir = tempfile::tempdir().unwrap();
        let path = game_state_path(dir.path(), "demo");
        let mut state = GameState { setup_step: SetupStep::Prepare, ..Default::default() };
        state.inputs.insert("game".into(), ChosenInput { path: "x.iso".into(), size: 5, modified: 6, recognized: None });
        save_json(&path, &state).unwrap();
        let back: GameState = load_json(&path);
        assert_eq!(back.setup_step, SetupStep::Prepare);
        assert_eq!(back.inputs["game"].size, 5);

        std::fs::write(&path, b"{ not json").unwrap();
        let fresh: GameState = load_json(&path);
        assert_eq!(fresh.setup_step, SetupStep::Welcome);
        assert!(path.with_extension("json.damaged").exists());
    }

    #[test]
    fn unknown_fields_and_missing_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        std::fs::write(&path, br#"{"ui_scale": 150, "future": true}"#).unwrap();
        let s: HubSettings = load_json(&path);
        assert_eq!(s.ui_scale, 150);
        assert!(!s.reduced_motion);
        assert_eq!(s.sound_volume, 50);
        // A hand-edited volume above 100 is read as 100; a wrong type as the default.
        std::fs::write(&path, br#"{"sound_volume": 400}"#).unwrap();
        assert_eq!(load_json::<HubSettings>(&path).sound_volume, 100);
        std::fs::write(&path, br#"{"sound_volume": "loud"}"#).unwrap();
        assert_eq!(load_json::<HubSettings>(&path).sound_volume, 50);
    }

    #[test]
    fn new_settings_use_automatic_size_and_follow_the_system() {
        let dir = tempfile::tempdir().unwrap();
        // No settings file yet: the defaults of a first run.
        let s: HubSettings = load_json(&settings_path(dir.path()));
        assert!(s.ui_scale_auto);
        assert_eq!(s.language, None);
        assert!(s.show_support_links);
        assert!(!s.system_preferences_applied);
        // Written and read back, the choices stay.
        save_json(&settings_path(dir.path()), &s).unwrap();
        let back: HubSettings = load_json(&settings_path(dir.path()));
        assert!(back.ui_scale_auto);
        assert_eq!(back.ui_scale, 100);
    }

    #[test]
    fn an_existing_settings_file_keeps_its_manual_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_path(dir.path());
        // A settings file written before Phase 5 (no ui_scale_auto, no language).
        std::fs::write(&path, br#"{"reduced_motion": false, "high_contrast": true, "ui_scale": 125, "last_game_dir": null}"#).unwrap();
        let s: HubSettings = load_json(&path);
        assert!(!s.ui_scale_auto, "a saved percentage stays manual");
        assert_eq!(s.ui_scale, 125);
        assert!(s.high_contrast);
        assert_eq!(s.language, None);
        assert!(s.show_support_links);
        // The file existed: it is not a first run, system preferences are not applied over it.
        assert!(s.system_preferences_applied);
    }

    #[test]
    fn a_file_without_ui_scale_is_automatic_and_explicit_choices_win() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        std::fs::write(&path, br#"{"reduced_motion": true}"#).unwrap();
        let s: HubSettings = load_json(&path);
        assert!(s.ui_scale_auto);
        assert!(s.reduced_motion);

        std::fs::write(&path, br#"{"ui_scale": 150, "ui_scale_auto": true, "language": "de", "show_support_links": false, "system_preferences_applied": false}"#).unwrap();
        let s: HubSettings = load_json(&path);
        assert!(s.ui_scale_auto);
        assert_eq!(s.ui_scale, 150, "the manual percentage is remembered for when the player switches back");
        assert_eq!(s.language.as_deref(), Some("de"));
        assert!(!s.show_support_links);
        assert!(!s.system_preferences_applied);
    }

    #[test]
    fn system_preferences_are_applied_only_once() {
        let mut s = HubSettings::default();
        assert!(s.apply_system_preferences_once(true));
        assert!(s.high_contrast && s.system_preferences_applied);
        assert!(!s.reduced_motion, "reduced motion starts off whatever the system says");
        // The player turns it off; a later start does not turn it on again.
        s.high_contrast = false;
        assert!(!s.apply_system_preferences_once(true));
        assert!(!s.reduced_motion && !s.high_contrast);

        // System preference off: nothing is turned on, but the first run is still recorded.
        let mut s = HubSettings::default();
        assert!(s.apply_system_preferences_once(false));
        assert!(!s.reduced_motion && !s.high_contrast && s.system_preferences_applied);
    }

    #[test]
    fn portable_hub_data() {
        let dir = tempfile::tempdir().unwrap();
        let system = crate::SystemDirs { appdata: Some(dir.path().join("a")), xdg_data: Some(dir.path().join("a")), ..Default::default() };
        assert_eq!(hub_data_dir(dir.path(), &system), dir.path().join("a").join("RecompHub"));
        std::fs::write(dir.path().join("recomp-hub.portable"), "").unwrap();
        assert_eq!(hub_data_dir(dir.path(), &system), dir.path().join("recomp-hub-data"));
    }

    #[test]
    fn new_data_goes_beside_the_launcher_and_existing_data_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        let system = crate::SystemDirs { appdata: Some(user.clone()), xdg_data: Some(user.clone()), ..Default::default() };
        let launcher = |name: &str| {
            let d = dir.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            d
        };
        let hub = user.join("RecompHub");
        let (a, b, c) = (launcher("a"), launcher("b"), launcher("c"));
        assert_eq!(choose_hub_dir(&a, &system, Some("a")), a.join("recomp-hub-data"));
        // State of an earlier version stays in use, for its game only.
        save_json(&game_state_path(&hub, "b"), &GameState::default()).unwrap();
        assert_eq!(choose_hub_dir(&b, &system, Some("b")), hub);
        assert!(!b.join("recomp-hub-data").exists());
        assert_eq!(choose_hub_dir(&c, &system, Some("c")), c.join("recomp-hub-data"));
        assert_eq!(choose_hub_dir(&launcher("alone"), &system, None), hub);
        // A folder that cannot be written to (here: a file is in the way).
        let d = launcher("d");
        std::fs::write(d.join("recomp-hub-data"), b"").unwrap();
        assert_eq!(choose_hub_dir(&d, &system, Some("d")), hub);
    }

    #[test]
    fn preparation_stamps_are_optional_and_a_damaged_value_only_drops_them() {
        let old: GameState = serde_json::from_str(r#"{ "setup_complete": true }"#).unwrap();
        assert!(old.setup_complete && old.prepare_stamps.is_empty());
        let damaged: GameState = serde_json::from_str(r#"{ "setup_complete": true, "prepare_stamps": 5 }"#).unwrap();
        assert!(damaged.setup_complete && damaged.prepare_stamps.is_empty());
        let mut state = GameState::default();
        state.prepare_stamps.insert(
            "code".into(),
            StepStamp { digest: "ab".into(), files: vec![StampedFile { path: "x".into(), size: 1, modified: 2 }] },
        );
        let back: GameState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back.prepare_stamps, state.prepare_stamps);
    }
}
