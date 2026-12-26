//! One run of the game with mods and other extras off (docs/PHASE2_DESIGN.md "Safe mode").
//!
//! `[safe_mode].config` values are written into the game's settings file
//! ([`GameContext::config_path`]) before the run; the previous values (or "absent") are kept in
//! `<hub>/games/<id>/safe-mode-restore.json` first. After the run, each key is put back ONLY if
//! it still holds the safe-mode value, read the strict way (a change the player made in the game
//! during the run wins). A restore file left by a crash is applied at the next start.
//!
//! The settings file is read and edited with [`crate::ini::Doc`] and written with
//! [`crate::ini::write_atomic`], under the strict rules of `crate::ini` (docs/PHASE4_DESIGN.md
//! "Safe Mode on the strict INI rules"): no BOM stripping (a BOM is part of the first line),
//! exact section and key matching, and a refusal, before the restore file is written and
//! without touching the settings file, when the file is ambiguous for any key Safe Mode would
//! change. Before anything is written, the restore is also tried on the text in memory: Safe
//! Mode starts only when putting the values back gives the player's file byte for byte
//! (comments, spacing, line endings and a BOM are kept). Every write is read back.

use crate::GameContext;
use crate::ini::{self, Doc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const RESTORE_FILE: &str = "safe-mode-restore.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Restore {
    /// The settings file written.
    pub config: PathBuf,
    /// `section/key` -> (value before, or None when the key was absent; the safe-mode value).
    pub keys: BTreeMap<String, (Option<String>, String)>,
    /// The file did not exist before: remove it afterwards if it holds only safe-mode values.
    pub created: bool,
}

/// Trimmed the way `crate::ini` trims values (spaces, tabs and `\r` only), so the value stored
/// in the restore file is exactly what the file reads back after writing it.
fn ini_trim(value: &str) -> &str {
    value.trim_matches([' ', '\t', '\r'])
}

/// Writes the safe-mode config values and returns what must be restored. Refuses (an error with
/// the [`ini::IniError`] reason, nothing written, no restore file) when the settings file is
/// ambiguous for a key or could not be put back byte for byte. Writes the restore file BEFORE
/// changing the settings; the written file is read back. No-op (Ok(None)) when there are no
/// config values.
///
/// A restore left by an earlier run is applied first, so the player's original values are
/// never replaced by safe-mode values in the restore file.
pub fn apply(ctx: &GameContext, hub_game_dir: &Path) -> std::io::Result<Option<Restore>> {
    let Some(safe) = &ctx.manifest.safe_mode else { return Ok(None) };
    if safe.config.is_empty() {
        return Ok(None);
    }
    if pending(hub_game_dir) {
        restore(hub_game_dir)?;
    }
    let config = ctx
        .config_path()
        .map_err(|e| Error::other(e.to_string()))?
        .ok_or_else(|| Error::other("This game has no settings file for safe mode."))?;
    let (text, created) = match read_settings(&config)? {
        Some(text) => (text, false),
        None => (String::new(), true),
    };
    let original = Doc::parse(&text);
    let mut keys = BTreeMap::new();
    for (key, value) in &safe.config {
        original.check(key)?;
        keys.insert(key.clone(), (original.get(key), ini_trim(value).to_string()));
    }
    let record = Restore { config: config.clone(), keys, created };

    // Everything in memory first: the safe values, then the restore tried on a copy.
    let mut doc = original.clone();
    for (key, (_, value)) in &record.keys {
        doc.set(key, value)?;
    }
    let mut trial = doc.clone();
    let all: Vec<_> = record.keys.iter().map(|(k, (before, _))| (k, before)).collect();
    put_back(&mut trial, &all)?;
    if trial.text() != text {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "{} could not be put back exactly as it is after the run (an empty section at its end?), so Safe Mode did not change it.",
                config.display()
            ),
        ));
    }
    let updated = doc.text();

    let restore_path = hub_game_dir.join(RESTORE_FILE);
    crate::state::save_json(&restore_path, &record)?;
    let written = (|| {
        if let Some(parent) = config.parent() {
            std::fs::create_dir_all(parent)?;
        }
        ini::write_atomic(&config, updated.as_bytes())
    })();
    if let Err(e) = written {
        // Nothing was changed: there is nothing to restore.
        let _ = std::fs::remove_file(&restore_path);
        return Err(e);
    }
    // Read back: Safe Mode is on only when the file on disk holds every value.
    let check = read_settings(&config).and_then(|on_disk| {
        let on_disk = on_disk.unwrap_or_default();
        for (key, (_, value)) in &record.keys {
            let found = ini::read(&on_disk, key)?;
            if found.as_deref() != Some(value.as_str()) {
                return Err(ini::IniError::NotVerified { key: key.clone(), wanted: value.clone(), found }.into());
            }
        }
        Ok(())
    });
    if let Err(e) = check {
        // Put back what can be put back now; the restore file stays if that fails too.
        let _ = restore(hub_game_dir);
        return Err(e);
    }
    Ok(Some(record))
}

/// Adds `[safe_mode].args` (expanded) and `.env` to a launch command.
pub fn adjust_command(ctx: &GameContext, command: &mut Command, inputs: &BTreeMap<String, PathBuf>) -> Result<(), crate::context::ResolveError> {
    let Some(safe) = &ctx.manifest.safe_mode else { return Ok(()) };
    for arg in &safe.args {
        command.arg(ctx.expand(arg, inputs)?);
    }
    for (key, value) in &safe.env {
        command.env(key, ctx.expand(value, inputs)?);
    }
    Ok(())
}

/// Puts each `(key, value before)` back: the value before, or the line removed when the key was
/// absent. From the end of the file backwards, so removed lines do not move the others and
/// sections added at the end are removed with their last key.
fn put_back(doc: &mut Doc, keys: &[(&String, &Option<String>)]) -> Result<(), ini::IniError> {
    let mut lines: Vec<_> = keys.iter().filter_map(|(k, before)| Some((doc.line_of(k)?, *k, *before))).collect();
    lines.sort_by_key(|l| std::cmp::Reverse(l.0));
    for (_, key, before) in lines {
        match before {
            Some(old) => doc.set(key, old)?,
            None => doc.remove(key),
        }
    }
    Ok(())
}

/// Whether a text holds only blank lines and section headers (what is left of a file Safe Mode
/// created once its values are removed).
fn only_headers(text: &str) -> bool {
    text.split('\n').map(ini_trim).all(|l| l.is_empty() || (l.starts_with('[') && l.ends_with(']')))
}

/// Puts the settings back as described above, then deletes the restore file. Returns the keys
/// that were left as they are: changed by the player during the run, or no longer readable
/// without ambiguity (then Recomp Hub cannot tell they still hold the safe-mode value, so it
/// does not touch them). A restore file that cannot be read is moved aside
/// (`safe-mode-restore.json.damaged`) and reported as an error: nothing is put back.
pub fn restore(hub_game_dir: &Path) -> std::io::Result<Vec<String>> {
    let restore_path = hub_game_dir.join(RESTORE_FILE);
    let bytes = match std::fs::read(&restore_path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let record: Restore = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(e) => {
            // Unreadable: keep it aside for inspection, never guess, and never report it as
            // restored (the safe-mode values may still be in the settings file).
            let aside = restore_path.with_extension("json.damaged");
            std::fs::rename(&restore_path, &aside)?;
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!(
                    "the Safe Mode restore file could not be read ({e}), so nothing was put back; it was kept as {}. Check the game's settings that Safe Mode changes",
                    aside.display()
                ),
            ));
        }
    };
    let mut kept = Vec::new();
    if let Some(text) = read_settings(&record.config)? {
        let mut doc = Doc::parse(&text);
        let mut revert = Vec::new();
        for (key, (before, safe_value)) in &record.keys {
            let holds_safe = ini::read(&text, key).ok().flatten().as_deref() == Some(safe_value.as_str());
            if holds_safe {
                revert.push((key, before));
            } else {
                kept.push(key.clone());
            }
        }
        put_back(&mut doc, &revert)?;
        let updated = doc.text();
        if record.created && only_headers(&updated) {
            std::fs::remove_file(&record.config)?;
        } else if updated != text {
            ini::write_atomic(&record.config, updated.as_bytes())?;
            // Read back: the restore file is removed only when every value is back.
            let on_disk = read_settings(&record.config)?.unwrap_or_default();
            for (key, before) in &revert {
                let found = ini::read(&on_disk, key)?;
                if found != **before {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        format!("{key} reads {found:?} after putting back {before:?}."),
                    ));
                }
            }
        }
    }
    std::fs::remove_file(&restore_path)?;
    Ok(kept)
}

/// Whether a restore is pending (the game is in, or crashed during, a safe-mode run).
pub fn pending(hub_game_dir: &Path) -> bool {
    hub_game_dir.join(RESTORE_FILE).is_file()
}

/// The keys a pending restore holds: `section/key` (exactly as the manifest names it) -> the
/// player's own value that the restore puts back (`None`: the key was absent and is removed).
/// Empty when no restore is pending. An error when a restore is pending but its file cannot be
/// read: Safe Mode is then active with unknown keys, so callers must treat every key as held
/// (refuse writes) rather than guess.
pub fn held_keys(hub_game_dir: &Path) -> std::io::Result<BTreeMap<String, Option<String>>> {
    let bytes = match std::fs::read(hub_game_dir.join(RESTORE_FILE)) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e),
    };
    let record: Restore = serde_json::from_slice(&bytes)
        .map_err(|e| Error::new(ErrorKind::InvalidData, format!("The Safe Mode restore file cannot be read: {e}")))?;
    Ok(record.keys.into_iter().map(|(key, (before, _))| (key, before)).collect())
}

/// The settings file's text (a BOM kept as part of it), or None when it does not exist. A file
/// that is not UTF-8 text is an error: it is not changed.
fn read_settings(path: &Path) -> std::io::Result<Option<String>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Error::new(ErrorKind::InvalidData, format!("{} is not a text settings file.", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SystemDirs;

    fn context(dir: &Path, safe: &str) -> GameContext {
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        let manifest = format!(
            r#"
schema = 1
[game]
id = "t"
name = "T"
[launch.windows]
program = ["T.exe"]
[launch.linux]
program = ["t"]
[paths]
config = "{{game_dir}}/settings.ini"
[[inputs]]
id = "game"
label = "Disc"
kinds = ["file"]
extensions = ["iso"]
[safe_mode]
{safe}
"#
        );
        std::fs::write(game.join("recomp-hub.toml"), manifest).unwrap();
        let mut c = GameContext::load(&game).unwrap();
        c.system = SystemDirs { home: Some(dir.join("home")), ..Default::default() };
        c
    }

    const SAFE: &str = "config = { \"mods/enabled\" = \"false\", \"graphics/hd_textures\" = \"off\" }";
    /// BOM before a comment, CRLF, no final newline, odd spacing.
    const FILE: &[u8] = b"\xEF\xBB\xBF; Player settings\r\n[mods]\r\nenabled =  true\r\nlist=a,b\r\n\r\n[audio]\r\nvolume = 80";
    /// Ambiguous for `mods/enabled`: some readers take `; use mods` as an inline comment.
    const COMMENTED: &[u8] = b"\xEF\xBB\xBF; Player settings\r\n[mods]\r\nenabled = true ; use mods\r\nlist=a,b\r\n";

    fn setup(safe: &str) -> (tempfile::TempDir, GameContext, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let c = context(dir.path(), safe);
        let config = c.game_dir.join("settings.ini");
        let hub = dir.path().join("hub");
        (dir, c, config, hub)
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn apply_then_restore_is_byte_exact() {
        let (_dir, c, config, hub) = setup(SAFE);
        std::fs::write(&config, FILE).unwrap();
        let r = apply(&c, &hub).unwrap().unwrap();
        assert!(!r.created);
        assert_eq!(r.keys["mods/enabled"], (Some("true".into()), "false".into()));
        assert_eq!(r.keys["graphics/hd_textures"], (None, "off".into()));
        assert!(pending(&hub));
        let during = read(&config);
        assert!(during.starts_with('\u{feff}'));
        assert!(during.contains("enabled =  false\r\n"), "{during:?}");
        assert!(during.ends_with("volume = 80\r\n[graphics]\r\nhd_textures = off"), "{during:?}");
        assert_eq!(ini::read(&during, "graphics/hd_textures"), Ok(Some("off".into())));
        assert_eq!(ini::read(&during, "mods/enabled"), Ok(Some("false".into())));

        assert!(restore(&hub).unwrap().is_empty());
        assert_eq!(std::fs::read(&config).unwrap(), FILE);
        assert!(!pending(&hub));
        // Nothing pending: a second restore is a no-op.
        assert!(restore(&hub).unwrap().is_empty());
    }

    #[test]
    fn ambiguous_file_is_refused_before_anything_is_written() {
        let ambiguous: [&[u8]; 6] = [
            COMMENTED,
            // A BOM right before the target section's header.
            b"\xEF\xBB\xBF[mods]\nenabled = true\n",
            // Section or key names that differ only by case or spaces.
            b"[MODS]\nenabled = true\n",
            b"[ mods ]\nenabled = true\n",
            b"[mods]\nEnabled = true\n",
            // A Ctrl+Z byte.
            b"[mods]\nenabled = true\n\x1a\n",
        ];
        for text in ambiguous {
            let (_dir, c, config, hub) = setup("config = { \"mods/enabled\" = \"false\" }");
            std::fs::write(&config, text).unwrap();
            let e = apply(&c, &hub).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InvalidData, "{}", String::from_utf8_lossy(text));
            assert!(e.to_string().contains("mods/enabled"), "{e}");
            assert_eq!(std::fs::read(&config).unwrap(), text);
            assert!(!pending(&hub), "{}", String::from_utf8_lossy(text));
            assert!(!hub.join(RESTORE_FILE).exists());
        }
    }

    #[test]
    fn a_file_that_cannot_be_put_back_exactly_is_refused() {
        // An empty target section at the very end cannot be told apart from one Safe Mode adds.
        let (_dir, c, config, hub) = setup("config = { \"graphics/hd_textures\" = \"off\" }");
        std::fs::write(&config, "[mods]\nenabled = true\n[graphics]\n").unwrap();
        assert!(apply(&c, &hub).is_err());
        assert_eq!(read(&config), "[mods]\nenabled = true\n[graphics]\n");
        assert!(!pending(&hub));
    }

    #[test]
    fn names_match_exactly() {
        // The same key name in another section is another key, so the target section is added;
        // the restore removes it again.
        let (_dir, c, config, hub) = setup("config = { \"mods/enabled\" = \"false\" }");
        std::fs::write(&config, "[audio]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap();
        assert_eq!(read(&config), "[audio]\nenabled = true\n[mods]\nenabled = false\n");
        restore(&hub).unwrap();
        assert_eq!(read(&config), "[audio]\nenabled = true\n");
    }

    #[test]
    fn player_changes_during_the_run_are_kept() {
        let (_dir, c, config, hub) = setup(SAFE);
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap().unwrap();
        // The game rewrote one value from its menu.
        let during = read(&config).replace("hd_textures = off", "hd_textures = on");
        std::fs::write(&config, during).unwrap();
        assert_eq!(restore(&hub).unwrap(), vec!["graphics/hd_textures".to_string()]);
        assert_eq!(read(&config), "[mods]\nenabled = true\n[graphics]\nhd_textures = on\n");
    }

    #[test]
    fn values_are_compared_exactly_after_the_run() {
        // `OFF` is not the safe value `off`: the player (or game) changed it, so it stays.
        let (_dir, c, config, hub) = setup(SAFE);
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap();
        let during = read(&config).replace("hd_textures = off", "hd_textures = OFF");
        std::fs::write(&config, during).unwrap();
        assert_eq!(restore(&hub).unwrap(), vec!["graphics/hd_textures".to_string()]);
        assert_eq!(read(&config), "[mods]\nenabled = true\n[graphics]\nhd_textures = OFF\n");
    }

    #[test]
    fn a_key_that_became_ambiguous_is_left_alone() {
        let (_dir, c, config, hub) = setup("config = { \"mods/enabled\" = \"false\" }");
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap();
        // During the run a case variant appeared: which value a game sees is unknown.
        std::fs::write(&config, "[mods]\nenabled = false\nENABLED = true\n").unwrap();
        assert_eq!(restore(&hub).unwrap(), vec!["mods/enabled".to_string()]);
        assert_eq!(read(&config), "[mods]\nenabled = false\nENABLED = true\n");
        assert!(!pending(&hub));
    }

    #[test]
    fn absent_key_is_removed_and_created_file_deleted() {
        let (_dir, c, config, hub) = setup(SAFE);
        std::fs::write(&config, "[mods]\nlist = a\n\n[audio]\nvolume = 1\n").unwrap();
        apply(&c, &hub).unwrap();
        assert_eq!(read(&config), "[mods]\nlist = a\nenabled = false\n\n[audio]\nvolume = 1\n[graphics]\nhd_textures = off\n");
        restore(&hub).unwrap();
        assert_eq!(read(&config), "[mods]\nlist = a\n\n[audio]\nvolume = 1\n");

        std::fs::remove_file(&config).unwrap();
        let r = apply(&c, &hub).unwrap().unwrap();
        assert!(r.created && config.is_file());
        restore(&hub).unwrap();
        assert!(!config.exists());
        assert!(!pending(&hub));
    }

    #[test]
    fn leftover_from_a_crash_is_restored() {
        let (_dir, c, config, hub) = setup(SAFE);
        std::fs::write(&config, "[mods]\nenabled = yes\n").unwrap();
        apply(&c, &hub).unwrap();
        // The launcher "crashed": a new safe-mode run first restores the old one, so the
        // original value survives a second apply.
        let r = apply(&c, &hub).unwrap().unwrap();
        assert_eq!(r.keys["mods/enabled"].0.as_deref(), Some("yes"));
        // Next start: the leftover is applied.
        assert!(pending(&hub));
        restore(&hub).unwrap();
        assert_eq!(read(&config), "[mods]\nenabled = yes\n");
    }

    #[test]
    fn a_damaged_restore_file_is_never_reported_as_restored() {
        // The player's values are unknown: nothing is guessed, the file is kept aside, and the
        // caller gets an error (never "your settings were restored").
        let (_dir, c, config, hub) = setup(SAFE);
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap();
        let during = read(&config);
        std::fs::write(hub.join(RESTORE_FILE), b"{ damaged").unwrap();
        let e = restore(&hub).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
        assert!(e.to_string().contains("json.damaged"), "{e}");
        assert_eq!(read(&config), during, "nothing guessed");
        assert!(!pending(&hub) && hub.join("safe-mode-restore.json.damaged").is_file());
        // A new Safe Mode run is not blocked afterwards.
        assert!(apply(&c, &hub).unwrap().is_some());
    }

    #[test]
    fn missing_settings_file_just_clears_the_restore() {
        let (_dir, c, config, hub) = setup(SAFE);
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap();
        std::fs::remove_file(&config).unwrap();
        assert!(restore(&hub).unwrap().is_empty());
        assert!(!pending(&hub) && !config.exists());
    }

    #[test]
    fn no_config_values_is_a_no_op() {
        let (_dir, c, config, hub) = setup("args = [\"--no-mods\"]");
        assert!(apply(&c, &hub).unwrap().is_none());
        assert!(!pending(&hub) && !config.exists());
    }

    #[test]
    fn adjust_command_adds_args_and_env() {
        let (_dir, c, _config, _hub) = setup("args = [\"--no-mods\", \"--disc={input:game}\"]\nenv = { NO_MODS = \"1\" }");
        let mut command = Command::new("game");
        command.arg("--first");
        let mut inputs = BTreeMap::new();
        inputs.insert("game".to_string(), PathBuf::from("d.iso"));
        adjust_command(&c, &mut command, &inputs).unwrap();
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--first", "--no-mods", "--disc=d.iso"]);
        let envs: Vec<_> = command.get_envs().map(|(k, v)| (k.to_owned(), v.map(|v| v.to_owned()))).collect();
        assert_eq!(envs, [("NO_MODS".into(), Some("1".into()))]);
        assert!(adjust_command(&c, &mut Command::new("game"), &BTreeMap::new()).is_err());
    }

    #[test]
    fn padded_safe_values_are_still_restored() {
        // The manifest validation refuses spaces around a value; should one get through anyway,
        // the file never holds them (values are read trimmed), so the comparison after the run
        // must not depend on them.
        let (_dir, mut c, config, hub) = setup("config = { \"mods/enabled\" = \"false\" }");
        c.manifest.safe_mode.as_mut().unwrap().config.insert("mods/enabled".into(), " false ".into());
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap().unwrap();
        assert_eq!(read(&config), "[mods]\nenabled = false\n");
        assert!(restore(&hub).unwrap().is_empty());
        assert_eq!(read(&config), "[mods]\nenabled = true\n");
    }

    #[test]
    fn held_keys_lists_the_players_values() {
        let (_dir, c, config, hub) = setup(SAFE);
        assert_eq!(held_keys(&hub).unwrap(), BTreeMap::new());
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        apply(&c, &hub).unwrap();
        let held = held_keys(&hub).unwrap();
        assert_eq!(held.len(), 2);
        assert_eq!(held["mods/enabled"].as_deref(), Some("true"));
        assert_eq!(held["graphics/hd_textures"], None);
        restore(&hub).unwrap();
        assert_eq!(held_keys(&hub).unwrap(), BTreeMap::new());
        // Pending but unreadable: an error, never "nothing held".
        std::fs::create_dir_all(&hub).unwrap();
        std::fs::write(hub.join(RESTORE_FILE), b"{ not json").unwrap();
        assert!(held_keys(&hub).is_err());
    }

    #[test]
    fn uses_the_appimage_settings_file_when_the_appimage_runs() {
        let (_dir, mut c, config, hub) = setup("config = { \"mods/enabled\" = \"false\" }");
        c.manifest.paths.config_appimage = Some("{game_dir}/data/settings.ini".into());
        for p in [c.manifest.launch.windows.as_mut().unwrap(), c.manifest.launch.linux.as_mut().unwrap()] {
            p.program = vec!["T.AppImage".into()];
        }
        let program = c.game_dir.join("T.AppImage");
        std::fs::write(&program, b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(&config, "[mods]\nenabled = true\n").unwrap();
        let r = apply(&c, &hub).unwrap().unwrap();
        let appimage_config = c.game_dir.join("data").join("settings.ini");
        assert_eq!(r.config, appimage_config);
        assert_eq!(read(&appimage_config), "[mods]\nenabled = false\n");
        assert_eq!(read(&config), "[mods]\nenabled = true\n");
        restore(&hub).unwrap();
        assert!(!appimage_config.exists());
    }

    #[test]
    fn doc_edits_are_exact_inverses() {
        for text in ["", "a", "[s]\na = 1", "[s]\nk=1", "[s]\nk =\n", "[x]\r\nk = v\r\n", "\u{feff}; c\r\n[s]\r\nk = 1"] {
            let mut d = Doc::parse(text);
            let before = d.get("s/k");
            d.set("s/k", "new").unwrap();
            assert_eq!(d.get("s/k").as_deref(), Some("new"), "{text:?}");
            put_back(&mut d, &[(&"s/k".to_string(), &before)]).unwrap();
            assert_eq!(d.text(), text);
        }
    }
}
