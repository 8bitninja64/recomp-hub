//! Recomp Options and online setup end to end (docs/PHASE4_DESIGN.md "Test game"):
//! `hub_core::options` and `hub_core::online` change `TestGame.ini` in a temporary game folder
//! that holds the real test-game binary and the examples/test-game manifest, then the test game
//! runs and reports every value it read (`user/options-seen.txt`). So these tests check what a
//! game reads, not what Recomp Hub thinks it wrote. Folder snapshots (relative path -> SHA-256)
//! prove that only the intended files changed, and exact byte comparisons prove that only the
//! intended lines changed.

use hub_core::online::{self, AddressChoice, AddressState, OnlineError, SwitchState};
use hub_core::options::{self, OptionsError, ResetPart, Row, RowState, SafeModeHold};
use hub_core::GameContext;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

const EXE: &str = if cfg!(windows) { "TestGame.exe" } else { "TestGame" };
const MANIFEST: &str = include_str!("../../../examples/test-game/recomp-hub.toml");
const BACKUP: &str = "TestGame.ini.recomp-hub-backup";

struct Setup {
    _dir: tempfile::TempDir,
    ctx: GameContext,
    /// The game folder (manifest, executable, `TestGame.ini`, `user/`).
    game: PathBuf,
    /// Recomp Hub's per-game folder `<hub data>/games/test-game`.
    hub: PathBuf,
    /// `<game>/TestGame.ini`.
    config: PathBuf,
}

/// Copies the test game's program to `to`. On Unix the copy is made by `cp` in a child
/// process: a file this process held open for writing would be inherited by a process another
/// test thread starts at that moment (until its exec), and running `to` meanwhile fails with
/// ETXTBSY ("Text file busy").
fn install_program(to: &Path) {
    let from = env!("CARGO_BIN_EXE_test-game");
    if cfg!(unix) {
        let status = std::process::Command::new("cp").arg(from).arg(to).status().expect("cp runs");
        assert!(status.success(), "cp {from} {}", to.display());
    } else {
        std::fs::copy(from, to).unwrap();
    }
}

fn setup_with(manifest: &str) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    let hub = dir.path().join("hub").join("games").join("test-game");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::create_dir_all(&hub).unwrap();
    install_program(&game.join(EXE));
    std::fs::write(game.join("recomp-hub.toml"), manifest).unwrap();
    std::fs::write(game.join("disc.iso"), b"GOOD DISC").unwrap();
    let ctx = GameContext::load(&game).unwrap();
    let config = game.join("TestGame.ini");
    assert_eq!(ctx.config_path().unwrap().as_deref(), Some(config.as_path()));
    Setup { _dir: dir, ctx, game, hub, config }
}

fn setup() -> Setup {
    setup_with(MANIFEST)
}

/// No Safe Mode restore pending.
fn free() -> SafeModeHold {
    SafeModeHold::default()
}

impl Setup {
    fn write_config(&self, text: &str) {
        std::fs::write(&self.config, text).unwrap();
    }

    fn config_bytes(&self) -> Vec<u8> {
        std::fs::read(&self.config).unwrap()
    }

    fn config_text(&self) -> String {
        String::from_utf8(self.config_bytes()).unwrap()
    }

    /// Runs the test game once (it reads its config, then exits at once) and returns
    /// `options-seen.txt` as `section/key` -> value (empty when the game wrote no file).
    fn play(&self) -> BTreeMap<String, String> {
        let status = std::process::Command::new(self.game.join(EXE))
            .arg(self.game.join("disc.iso"))
            .args(["--seconds", "0"])
            .current_dir(&self.game)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "the test game failed: {status}");
        let Ok(text) = std::fs::read_to_string(self.game.join("user").join("options-seen.txt")) else {
            return BTreeMap::new();
        };
        text.lines()
            .map(|l| {
                let (k, v) = l.split_once('=').unwrap();
                (k.to_string(), v.to_string())
            })
            .collect()
    }

    /// [`snapshot`] of the game folder without what the test game itself writes on every run.
    fn game_files(&self) -> BTreeMap<String, String> {
        let mut all = snapshot(&self.game);
        all.retain(|path, _| {
            !path.starts_with("user/logs") && path != "user/mods-loaded.txt" && path != "user/options-seen.txt"
        });
        all
    }

    fn rows(&self, held: &SafeModeHold) -> Vec<Row> {
        options::states(&self.ctx, held).into_iter().flat_map(|c| c.rows).collect()
    }

    fn row(&self, held: &SafeModeHold, id: &str) -> Row {
        self.rows(held).into_iter().find(|r| r.id == id).unwrap()
    }
}

/// Relative path (with `/`) -> `dir`, `link` or the SHA-256 of the file. A missing root is empty.
fn snapshot(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(relative, "link".into());
            } else if meta.is_dir() {
                out.insert(relative, "dir".into());
                walk(root, &path, out);
            } else {
                let hash = Sha256::digest(std::fs::read(&path).unwrap());
                out.insert(relative, hash.iter().map(|b| format!("{b:02x}")).collect());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Paths added, removed or changed between two snapshots.
fn changed(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> BTreeSet<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .cloned()
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| p.to_string()).collect()
}

fn seen(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn choice(id: &str) -> RowState {
    RowState::Choice { id: id.into() }
}

#[test]
fn choice_and_text_rows_are_seen_by_the_game() {
    let s = setup();
    let original = "; The player's own notes.\n[display]\nresolution_scale = 2\nframe_rate_limit = 60\n\n[mods]\nfile_mods = true\n";
    s.write_config(original);
    assert_eq!(
        s.play(),
        seen(&[("display/frame_rate_limit", "60"), ("display/resolution_scale", "2")])
    );
    assert_eq!(s.row(&free(), "frame_rate").state, choice("60"));
    assert_eq!(s.row(&free(), "window_title").state, RowState::NotSet);
    assert_eq!(s.row(&free(), "shadows").state, RowState::Default { id: "high".into() });

    // A choice row: only its key's line changes; the first change makes the one backup.
    let before = s.game_files();
    let row = options::choose(&s.ctx, &free(), "frame_rate", "120", false).unwrap();
    assert_eq!(row.state, choice("120"));
    assert_eq!(changed(&before, &s.game_files()), set(&["TestGame.ini", BACKUP]));
    assert_eq!(std::fs::read_to_string(s.game.join(BACKUP)).unwrap(), original);
    assert_eq!(s.config_text(), original.replace("frame_rate_limit = 60", "frame_rate_limit = 120"));

    // A text row: the value is cleaned like the game's cleanName and saved as cleaned.
    let before = s.game_files();
    let row = options::set_text(&s.ctx, &free(), "window_title", "  My <Game> Title!! 2  ", false).unwrap();
    assert_eq!(row.state, RowState::Text { value: "My Game Title 2".into() });
    assert_eq!(changed(&before, &s.game_files()), set(&["TestGame.ini"]), "the backup is made once");
    // A row in a section the file does not have yet, and a boolean row.
    options::choose(&s.ctx, &free(), "shadows", "low", false).unwrap();
    options::choose(&s.ctx, &free(), "bloom", "off", false).unwrap();
    let text = s.config_text();
    assert!(text.starts_with("; The player's own notes.\n[display]\nresolution_scale = 2\nframe_rate_limit = 120\n"), "{text}");
    assert!(text.contains("\n[mods]\nfile_mods = true\n"), "{text}");
    assert_eq!(std::fs::read_to_string(s.game.join(BACKUP)).unwrap(), original);

    assert_eq!(
        s.play(),
        seen(&[
            ("display/frame_rate_limit", "120"),
            ("display/resolution_scale", "2"),
            ("display/window_title", "My Game Title 2"),
            ("graphics/bloom", "false"),
            ("graphics/shadows", "low"),
        ])
    );
    // The screens read the same back after the game ran (it never writes its config).
    let rows = s.rows(&free());
    let state = |id: &str| rows.iter().find(|r| r.id == id).unwrap().state.clone();
    assert_eq!(state("frame_rate"), choice("120"));
    assert_eq!(state("shadows"), choice("low"));
    assert_eq!(state("bloom"), choice("off"));

    // Choosing what is already set writes nothing.
    let before = s.game_files();
    options::choose(&s.ctx, &free(), "frame_rate", "120", false).unwrap();
    assert_eq!(changed(&before, &s.game_files()), BTreeSet::new());
}

#[test]
fn a_missing_settings_file_is_created_with_only_the_chosen_value() {
    let s = setup();
    assert_eq!(s.play(), BTreeMap::new(), "no config, nothing seen");
    let before = s.game_files();
    options::choose(&s.ctx, &free(), "bloom", "off", false).unwrap();
    assert_eq!(changed(&before, &s.game_files()), set(&["TestGame.ini"]), "no backup of a file that did not exist");
    let text = s.config_text();
    assert!(text.ends_with("[graphics]\nbloom = false\n"), "{text}");
    assert!(text.lines().filter(|l| !l.starts_with(';') && !l.trim().is_empty()).count() == 2, "{text}");
    assert_eq!(s.play(), seen(&[("graphics/bloom", "false")]));
}

#[test]
fn a_value_set_by_hand_shows_as_custom_and_every_choice_is_still_offered() {
    let s = setup();
    s.write_config("[display]\nframe_rate_limit = 75\n[graphics]\nbloom = 1\nshadows = HIGH\n");
    let rows = s.rows(&free());
    let frame = rows.iter().find(|r| r.id == "frame_rate").unwrap();
    assert_eq!(
        frame.state,
        RowState::Custom { values: BTreeMap::from([("display/frame_rate_limit".to_string(), Some("75".to_string()))]) }
    );
    assert!(frame.writable() && frame.choices.len() == 3);
    // `1` is the boolean word `true` (every value of the bloom key is a boolean word) ...
    assert_eq!(rows.iter().find(|r| r.id == "bloom").unwrap().state, choice("on"));
    // ... but values compare exactly otherwise: `HIGH` is not `high`.
    assert!(matches!(rows.iter().find(|r| r.id == "shadows").unwrap().state, RowState::Custom { .. }));
    // What the screens call Custom is what the game reads.
    assert_eq!(
        s.play(),
        seen(&[("display/frame_rate_limit", "75"), ("graphics/bloom", "1"), ("graphics/shadows", "HIGH")])
    );

    options::choose(&s.ctx, &free(), "frame_rate", "30", false).unwrap();
    assert_eq!(s.config_text(), "[display]\nframe_rate_limit = 30\n[graphics]\nbloom = 1\nshadows = HIGH\n");
    assert_eq!(s.play()["display/frame_rate_limit"], "30");
}

#[test]
fn ambiguous_files_offer_no_writes_and_are_left_alone() {
    // An inline-comment look: the game reads "60 ; capped" (no inline comments), another reader
    // would read 60. And a key that differs only by case. Both are "Cannot be read safely".
    for text in [
        "[display]\nframe_rate_limit = 60 ; capped\n[graphics]\nbloom = true\n",
        "[display]\nframe_rate_limit = 60\nFrame_Rate_Limit = 30\n[graphics]\nbloom = true\n",
    ] {
        let s = setup();
        s.write_config(text);
        let frame = s.row(&free(), "frame_rate");
        assert!(matches!(frame.state, RowState::Unreadable { .. }), "{text}: {:?}", frame.state);
        assert!(!frame.writable());
        let before = s.game_files();
        let refused = options::choose(&s.ctx, &free(), "frame_rate", "30", false).unwrap_err();
        assert!(matches!(refused, OptionsError::Unreadable { .. }), "{refused}");
        // Not part of a reset either.
        assert!(options::preview_reset(&s.ctx, &free(), "display", ResetPart::Settings).unwrap().iter().all(|c| c.row.id != "frame_rate"));
        options::reset_category(&s.ctx, &free(), "display", ResetPart::Settings, false).unwrap();
        assert_eq!(changed(&before, &s.game_files()), BTreeSet::new(), "{text}: nothing written, no backup");
        assert_eq!(s.config_text(), text);

        // Another key of the same file is still read and written, and the ambiguous line keeps
        // its bytes.
        options::choose(&s.ctx, &free(), "bloom", "off", false).unwrap();
        assert_eq!(s.config_text(), text.replace("bloom = true", "bloom = false"));
        assert_eq!(s.play()["graphics/bloom"], "false");
    }
    // What the game itself reads from the inline-comment look.
    let s = setup();
    s.write_config("[display]\nframe_rate_limit = 60 ; capped\n");
    assert_eq!(s.play()["display/frame_rate_limit"], "60 ; capped");
}

#[test]
fn reset_to_defaults_writes_each_default_once() {
    let s = setup();
    s.write_config("[display]\nframe_rate_limit = 30\nwindow_title = Mine\n[graphics]\nshadows = low\nbloom = false\n");
    let preview = options::preview_reset(&s.ctx, &free(), "display", ResetPart::Settings).unwrap();
    // The text row has no default and is left alone.
    assert_eq!(preview.iter().map(|c| (c.row.id.as_str(), c.to_id.as_str())).collect::<Vec<_>>(), [("frame_rate", "60")]);
    let rows = options::reset_category(&s.ctx, &free(), "display", ResetPart::Settings, false).unwrap();
    assert_eq!(rows.iter().map(|r| (r.id.clone(), r.state.clone())).collect::<Vec<_>>(), [("frame_rate".to_string(), choice("60"))]);
    assert_eq!(s.config_text(), "[display]\nframe_rate_limit = 60\nwindow_title = Mine\n[graphics]\nshadows = low\nbloom = false\n");

    let preview = options::preview_reset(&s.ctx, &free(), "graphics", ResetPart::Settings).unwrap();
    assert_eq!(preview.len(), 2);
    let before = s.game_files();
    options::reset_category(&s.ctx, &free(), "graphics", ResetPart::Settings, false).unwrap();
    assert_eq!(changed(&before, &s.game_files()), set(&["TestGame.ini"]));
    assert_eq!(s.config_text(), "[display]\nframe_rate_limit = 60\nwindow_title = Mine\n[graphics]\nshadows = high\nbloom = true\n");
    assert!(options::preview_reset(&s.ctx, &free(), "graphics", ResetPart::Settings).unwrap().is_empty(), "nothing left to reset");
    assert_eq!(
        s.play(),
        seen(&[
            ("display/frame_rate_limit", "60"),
            ("display/window_title", "Mine"),
            ("graphics/bloom", "true"),
            ("graphics/shadows", "high"),
        ])
    );
}

#[test]
fn online_setters_are_seen_by_the_game() {
    let s = setup();
    s.write_config("[display]\nframe_rate_limit = 60\n");
    let state = online::state(&s.ctx, &free()).unwrap();
    assert_eq!(state.enabled.state, SwitchState::NotSet);
    assert!(state.firewall.as_deref().is_some_and(|f| f.contains("41000") && f.contains("41002")));

    online::set_enabled(&s.ctx, &free(), true, false).unwrap();
    let state = online::set_network(&s.ctx, &free(), "lan", false).unwrap();
    assert_eq!(state.network.as_ref().unwrap().state, choice("lan"));
    // The Steam-only extra switch is hidden for LAN.
    assert!(state.extras.iter().all(|e| !e.visible));
    let state = online::set_address(&s.ctx, &free(), AddressChoice::Automatic, false).unwrap();
    assert_eq!(state.address.as_ref().unwrap().state, AddressState::Automatic);
    // Cleaned like the game's cleanName: allowed characters only, cut at 15 (leading spaces
    // count), then trimmed.
    let state = online::set_name(&s.ctx, &free(), "  Kage!! Ninja_The.Great  ", false).unwrap();
    assert_eq!(state.name.as_ref().unwrap().state, RowState::Text { value: "Kage Ninja_Th".into() });
    assert_eq!(
        s.play(),
        seen(&[
            ("display/frame_rate_limit", "60"),
            ("multiplayer/address", "auto"),
            ("multiplayer/enabled", "true"),
            ("multiplayer/name", "Kage Ninja_Th"),
            ("multiplayer/network", "lan"),
        ])
    );

    // Steam shows the extra switch; a fixed address is kept even when this PC does not have it.
    let state = online::set_network(&s.ctx, &free(), "steam", false).unwrap();
    assert!(state.extras.iter().all(|e| e.visible));
    let state = online::set_extra(&s.ctx, &free(), 0, true, false).unwrap();
    assert_eq!(state.extras[0].switch.state, SwitchState::On);
    let fixed = Ipv4Addr::new(192, 0, 2, 77); // TEST-NET-1: never this PC's address
    let state = online::set_address(&s.ctx, &free(), AddressChoice::Address(fixed), false).unwrap();
    assert_eq!(state.address.as_ref().unwrap().state, AddressState::Address { address: fixed, on_this_pc: false });
    let before = s.game_files();
    online::set_enabled(&s.ctx, &free(), false, false).unwrap();
    assert_eq!(changed(&before, &s.game_files()), set(&["TestGame.ini"]));
    assert_eq!(
        s.play(),
        seen(&[
            ("display/frame_rate_limit", "60"),
            ("multiplayer/address", "192.0.2.77"),
            ("multiplayer/enabled", "false"),
            ("multiplayer/findable", "true"),
            ("multiplayer/name", "Kage Ninja_Th"),
            ("multiplayer/network", "steam"),
        ])
    );
    assert_eq!(
        s.config_text(),
        "[display]\nframe_rate_limit = 60\n[multiplayer]\nenabled = false\nnetwork = steam\naddress = 192.0.2.77\nname = Kage Ninja_Th\nfindable = true\n"
    );
    // A name with nothing left after cleaning is refused and nothing changes.
    let before = s.game_files();
    assert!(matches!(
        online::set_name(&s.ctx, &free(), " !!! ", false),
        Err(OnlineError::Options(OptionsError::EmptyText))
    ));
    assert_eq!(changed(&before, &s.game_files()), BTreeSet::new());
}

#[test]
fn safe_mode_holds_its_keys_and_the_restore_is_byte_exact() {
    let manifest = format!(
        "{MANIFEST}\n[safe_mode]\nconfig = {{ \"graphics/bloom\" = \"false\", \"multiplayer/enabled\" = \"false\" }}\n"
    );
    let s = setup_with(&manifest);
    // A BOM before a comment, CRLF line ends and no final newline: all kept byte for byte.
    let original = "\u{feff}; mine\r\n[graphics]\r\nbloom = true\r\nshadows = low\r\n[multiplayer]\r\nenabled = true";
    s.write_config(original);

    hub_core::safe_mode::apply(&s.ctx, &s.hub).unwrap().unwrap();
    let during = s.config_bytes();
    assert_ne!(during, original.as_bytes());
    let seen_during = s.play();
    assert_eq!(seen_during["graphics/bloom"], "false");
    assert_eq!(seen_during["multiplayer/enabled"], "false");

    let held = SafeModeHold::load(&s.hub);
    assert!(held.holds("graphics/bloom") && held.holds("multiplayer/enabled") && !held.holds("graphics/shadows"));
    let bloom = s.row(&held, "bloom");
    assert!(bloom.held_by_safe_mode && !bloom.writable());
    assert_eq!(bloom.state, choice("on"), "the player's own value that the restore puts back");
    let online_state = online::state(&s.ctx, &held).unwrap();
    assert!(online_state.enabled.held_by_safe_mode);
    assert_eq!(online_state.enabled.state, SwitchState::On);

    // Writes of held keys are refused and leave every byte alone.
    let before = s.game_files();
    assert!(matches!(
        options::choose(&s.ctx, &held, "bloom", "off", false),
        Err(OptionsError::HeldBySafeMode { key }) if key == "graphics/bloom"
    ));
    assert!(matches!(
        online::set_enabled(&s.ctx, &held, false, false),
        Err(OnlineError::Options(OptionsError::HeldBySafeMode { .. }))
    ));
    assert!(options::preview_reset(&s.ctx, &held, "graphics", ResetPart::Settings).unwrap().iter().all(|c| c.row.id != "bloom"));
    assert_eq!(changed(&before, &s.game_files()), BTreeSet::new());
    assert_eq!(s.config_bytes(), during);

    // A damaged restore file still holds every key.
    let restore_file = s.hub.join(hub_core::safe_mode::RESTORE_FILE);
    let record = std::fs::read(&restore_file).unwrap();
    std::fs::write(&restore_file, b"{ damaged").unwrap();
    let unknown = SafeModeHold::load(&s.hub);
    assert!(unknown.holds("graphics/shadows"));
    assert!(matches!(options::choose(&s.ctx, &unknown, "shadows", "high", false), Err(OptionsError::HeldBySafeMode { .. })));
    assert_eq!(s.config_bytes(), during);
    std::fs::write(&restore_file, record).unwrap();

    // The run ends: the restore gives back the original bytes exactly.
    assert_eq!(hub_core::safe_mode::restore(&s.hub).unwrap(), Vec::<String>::new());
    assert_eq!(s.config_bytes(), original.as_bytes());
    assert!(!restore_file.exists());
    let held = SafeModeHold::load(&s.hub);
    assert_eq!(held, SafeModeHold::default());
    assert_eq!(s.play()["graphics/bloom"], "true");

    // Free again: the write goes through.
    options::choose(&s.ctx, &held, "bloom", "off", false).unwrap();
    assert_eq!(s.play()["graphics/bloom"], "false");
}

#[test]
fn writes_are_refused_while_the_game_runs() {
    let s = setup();
    let text = "[display]\nframe_rate_limit = 60\n";
    s.write_config(text);
    let mut child = std::process::Command::new(s.game.join(EXE))
        .arg(s.game.join("disc.iso"))
        .args(["--seconds", "3"])
        .current_dir(&s.game)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let running = child.try_wait().unwrap().is_none();
    assert!(running, "the test game should still be running");
    // The running game writes in `user/`; everything else must stay as it is.
    let outside_user = |s: &Setup| snapshot(&s.game).into_iter().filter(|(p, _)| !p.starts_with("user")).collect::<BTreeMap<_, _>>();
    let before = outside_user(&s);
    assert!(matches!(options::choose(&s.ctx, &free(), "frame_rate", "30", running), Err(OptionsError::GameRunning)));
    assert!(matches!(options::set_text(&s.ctx, &free(), "window_title", "X", running), Err(OptionsError::GameRunning)));
    assert!(matches!(options::reset_category(&s.ctx, &free(), "graphics", ResetPart::Settings, running), Err(OptionsError::GameRunning)));
    assert!(matches!(
        online::set_enabled(&s.ctx, &free(), true, running),
        Err(OnlineError::Options(OptionsError::GameRunning))
    ));
    assert!(matches!(
        online::set_address(&s.ctx, &free(), AddressChoice::Automatic, running),
        Err(OnlineError::Options(OptionsError::GameRunning))
    ));
    assert_eq!(changed(&before, &outside_user(&s)), BTreeSet::new());
    assert_eq!(s.config_text(), text);
    assert!(child.wait().unwrap().success());
}

/// `paths.config_appimage` / `paths.mods_appimage` are used only when the program that would be
/// launched on this system is a `*.AppImage` file (docs/PHASE4_DESIGN.md "Linux AppImage config
/// location"). On Windows the Windows program list is used, so only the normal paths are chosen.
#[test]
fn appimage_paths_are_chosen_only_for_an_appimage_program() {
    let manifest = MANIFEST
        .replace("[launch.linux]\nprogram = [\"TestGame\"]", "[launch.linux]\nprogram = [\"TestGame.AppImage\", \"TestGame\"]")
        .replace(
            "mods = \"{data}/mods\"\n",
            "mods = \"{data}/mods\"\nconfig_appimage = \"{data}/TestGame.ini\"\nmods_appimage = \"{data}/appimage-mods\"\n",
        );
    assert!(manifest.contains("TestGame.AppImage") && manifest.contains("config_appimage"));
    let s = setup_with(&manifest);
    let user = s.game.join("user");
    // No AppImage file: the normal places.
    assert!(!s.ctx.runs_appimage());
    assert_eq!(s.ctx.config_path().unwrap(), Some(s.config.clone()));
    assert_eq!(s.ctx.mods_path().unwrap(), Some(user.join("mods")));

    let appimage = s.game.join("TestGame.AppImage");
    std::fs::copy(s.game.join(EXE), &appimage).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&appimage, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(s.ctx.runs_appimage());
        assert_eq!(s.ctx.config_path().unwrap(), Some(user.join("TestGame.ini")));
        assert_eq!(s.ctx.mods_path().unwrap(), Some(user.join("appimage-mods")));
        let files = hub_mods::Kind::get(&s.ctx, &s.hub, "files").unwrap();
        assert_eq!(files.folder, user.join("appimage-mods").join("files"));
        // Options write the AppImage settings file, never the one next to the program.
        options::choose(&s.ctx, &free(), "bloom", "off", false).unwrap();
        assert!(!s.config.exists());
        let text = std::fs::read_to_string(user.join("TestGame.ini")).unwrap();
        assert!(text.ends_with("[graphics]\nbloom = false\n"), "{text}");
        assert_eq!(s.row(&free(), "bloom").state, choice("off"));
    }
    #[cfg(windows)]
    {
        // The Windows program list names only TestGame.exe: an AppImage file changes nothing.
        assert!(!s.ctx.runs_appimage());
        assert_eq!(s.ctx.config_path().unwrap(), Some(s.config.clone()));
        assert_eq!(s.ctx.mods_path().unwrap(), Some(user.join("mods")));
        options::choose(&s.ctx, &free(), "bloom", "off", false).unwrap();
        assert!(s.config.is_file() && !user.join("TestGame.ini").exists());
    }
}
