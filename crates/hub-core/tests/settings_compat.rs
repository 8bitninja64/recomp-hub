//! Settings files written by earlier Recomp Hub versions (Phase 1-4 shapes) keep every value
//! when Phase 5 reads them, and are not set aside as damaged. `state.rs` holds the rules; these
//! tests read files the way the app does (`state::load_json`).

use hub_core::state::{load_json, save_json, settings_path};
use hub_core::HubSettings;

fn read(json: &str) -> (HubSettings, bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    std::fs::write(&path, json).unwrap();
    let settings: HubSettings = load_json(&path);
    let damaged = path.with_extension("json.damaged").exists();
    (settings, damaged)
}

/// The Phase 1-4 file: reduced motion, high contrast, a manual size and the last game folder.
#[test]
fn phase_4_file_keeps_every_value() {
    let json = r#"{
  "reduced_motion": true,
  "high_contrast": true,
  "ui_scale": 175,
  "last_game_dir": "D:\\Games\\Some Port"
}"#;
    let (s, damaged) = read(json);
    assert!(!damaged);
    assert!(s.reduced_motion);
    assert!(s.high_contrast);
    assert!(!s.ui_scale_auto, "a saved size stays manual");
    assert_eq!(s.ui_scale, 175);
    assert_eq!(s.last_game_dir.as_deref(), Some(std::path::Path::new(r"D:\Games\Some Port")));
    // New Phase 5 fields get the values that change nothing for this player.
    assert_eq!(s.language, None);
    assert!(s.show_support_links);
    assert!(s.system_preferences_applied, "an existing file is not a first run");
}

/// Files that saved the defaults, or only some fields (the earliest versions), or nulls.
#[test]
fn partial_and_null_files() {
    let (s, damaged) = read(r#"{"reduced_motion": false, "high_contrast": false, "ui_scale": 100, "last_game_dir": null}"#);
    assert!(!damaged);
    assert!(!s.ui_scale_auto && s.ui_scale == 100 && s.last_game_dir.is_none());

    let (s, damaged) = read(r#"{"last_game_dir": "/home/deck/Games/port"}"#);
    assert!(!damaged);
    assert_eq!(s.last_game_dir.as_deref(), Some(std::path::Path::new("/home/deck/Games/port")));
    assert!(s.ui_scale_auto, "no size was ever saved");
    assert!(s.system_preferences_applied);

    let (s, damaged) = read("{}");
    assert!(!damaged);
    assert!(s.ui_scale_auto && !s.reduced_motion && s.system_preferences_applied);
}

/// Written back by Phase 5 and read again, nothing changes (the player's choices survive a
/// save made for another reason).
#[test]
fn phase_4_values_survive_a_save() {
    let (s, _) = read(r#"{"reduced_motion": true, "high_contrast": false, "ui_scale": 80, "last_game_dir": "C:\\x"}"#);
    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    save_json(&path, &s).unwrap();
    let back: HubSettings = load_json(&path);
    assert_eq!(
        (back.reduced_motion, back.high_contrast, back.ui_scale_auto, back.ui_scale, back.last_game_dir.clone()),
        (true, false, false, 80, Some(std::path::PathBuf::from(r"C:\x")))
    );
    assert!(back.system_preferences_applied && back.show_support_links && back.language.is_none());
}

/// One field of the wrong type (a hand edit: `"ui_scale": 125.0`, `"language": 5`) drops
/// only that field; the file is not set aside and the other choices stay.
#[test]
fn one_wrong_field_keeps_the_others() {
    let (s, damaged) = read(r#"{"reduced_motion": true, "high_contrast": true, "ui_scale": 125.0, "last_game_dir": "C:\\x"}"#);
    assert!(!damaged, "the file is not set aside");
    assert!(s.reduced_motion && s.high_contrast, "the other values stay");
    assert_eq!(s.last_game_dir.as_deref(), Some(std::path::Path::new(r"C:\x")));
    assert_eq!(s.ui_scale, 100, "the wrong field gets its default");

    let (s, damaged) = read(r#"{"language": 5, "show_support_links": "no", "ui_scale": 150, "reduced_motion": null}"#);
    assert!(!damaged);
    assert_eq!(s.language, None);
    assert!(s.show_support_links);
    assert_eq!(s.ui_scale, 150);
    assert!(!s.ui_scale_auto);
    assert!(!s.reduced_motion);

    // A file that is not JSON settings at all is still set aside.
    let (_, damaged) = read("\"text\"");
    assert!(damaged);
    let (_, damaged) = read("{\"ui_scale\": ");
    assert!(damaged);
}
