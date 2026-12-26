//! The installation check: every result comes from looking at the disk now.

use hub_core::{GameContext, GameState};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLevel {
    Ok,
    Warning,
    Problem,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckItem {
    pub level: CheckLevel,
    /// Short label ("Game program", "Game files", "Disc", "Prepared", "Settings file", ...).
    pub label: String,
    /// One plain sentence.
    pub detail: String,
}

impl CheckItem {
    fn new(level: CheckLevel, label: impl Into<String>, detail: impl Into<String>) -> CheckItem {
        CheckItem { level, label: label.into(), detail: detail.into() }
    }
}

/// Most missing or changed file names listed in one item.
const MAX_LISTED: usize = 10;

/// Program present and inside the folder (hub_core::launch::find_program), manifest valid
/// (it was loaded), each required input chosen and unchanged (size + mtime stamp), prepare
/// results present, settings file readable (when paths.config), free space on the game drive,
/// a pending safe-mode restore, an unfinished update journal, and — when Recomp Hub installed
/// the game — every file of the InstallRecord against its hash (hub_update::install::check_files;
/// at most the first 10 missing/changed names listed).
///
/// Free space is not reported: it cannot be read portably with the standard library and this
/// crate has no dependency for it (the updater checks space itself before downloading).
pub fn run(ctx: &GameContext, state: &GameState, hub_game_dir: &Path, cancel: &AtomicBool) -> Vec<CheckItem> {
    use CheckLevel::{Problem, Warning};
    let mut items = Vec::new();

    // The game program.
    match ctx.manifest.launch_program() {
        None => items.push(CheckItem::new(Problem, "Game program", "This game has no version for this operating system.")),
        Some(program) => match hub_core::launch::find_program(ctx, program) {
            Ok(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                items.push(CheckItem::new(CheckLevel::Ok, "Game program", format!("{name} is present in the game folder.")));
            }
            Err(e) => items.push(CheckItem::new(Problem, "Game program", e.to_string())),
        },
    }

    // The manifest: a GameContext only exists for a manifest that loaded and validated.
    match &ctx.imported {
        None => items.push(CheckItem::new(CheckLevel::Ok, "Manifest", "The manifest is valid.")),
        Some(notes) if notes.is_empty() => {
            items.push(CheckItem::new(CheckLevel::Ok, "Manifest", "Read from the game's recomplauncher.json; every part was used."))
        }
        Some(notes) => items.push(CheckItem::new(
            CheckLevel::Ok,
            "Manifest",
            format!("Read from the game's recomplauncher.json. Not used: {}.", notes.join("; ")),
        )),
    }

    // The player's inputs.
    for input in &ctx.manifest.inputs {
        let item = match state.inputs.get(&input.id) {
            None => CheckItem::new(Problem, &input.label, "Not chosen yet. Run setup to choose it."),
            Some(chosen) => match hub_core::state::stamp(&chosen.path) {
                None => CheckItem::new(Problem, &input.label, format!("Not found at {}.", chosen.path.display())),
                Some(stamp) if stamp != (chosen.size, chosen.modified) => {
                    CheckItem::new(Warning, &input.label, "Changed since it was checked. Check it again in setup.")
                }
                Some(_) => {
                    let detail = match &chosen.recognized {
                        Some(name) => format!("Present and unchanged ({name})."),
                        None => "Present and unchanged.".to_string(),
                    };
                    CheckItem::new(CheckLevel::Ok, &input.label, detail)
                }
            },
        };
        items.push(item);
    }

    // The preparation result.
    if ctx.manifest.prepare.is_some() {
        if hub_core::prepare::is_prepared(ctx, state) {
            items.push(CheckItem::new(CheckLevel::Ok, "Prepared", "The preparation result is present."));
        } else if ctx.manifest.prepare.as_ref().is_some_and(|p| p.steps.iter().any(|s| !s.stamp.is_empty())) {
            items.push(CheckItem::new(
                Problem,
                "Prepared",
                "The preparation result is missing, or a file it was made from changed (the game program or a file its steps depend on). Run setup to prepare the game; unchanged steps are skipped.",
            ));
        } else {
            items.push(CheckItem::new(Problem, "Prepared", "The preparation result is missing. Run setup to prepare the game."));
        }
    }

    // The settings file (`paths.config`, or `paths.config_appimage` for an AppImage).
    let settings = match ctx.config_path() {
        Ok(None) => None,
        Err(e) => Some(CheckItem::new(Warning, "Settings file", format!("Its location is unknown: {e}."))),
        Ok(Some(path)) if !path.exists() => {
            Some(CheckItem::new(CheckLevel::Ok, "Settings file", "Not created yet. The game creates it when it starts."))
        }
        Ok(Some(path)) => Some(match std::fs::read(&path) {
            Ok(_) => CheckItem::new(CheckLevel::Ok, "Settings file", "Present and readable."),
            Err(e) => CheckItem::new(Problem, "Settings file", format!("It cannot be read: {e}.")),
        }),
    };
    items.extend(settings);

    // A safe-mode run that did not finish.
    if hub_core::safe_mode::pending(hub_game_dir) {
        items.push(CheckItem::new(
            Warning,
            "Safe mode",
            "A safe-mode run did not finish. Its settings changes are undone at the next start.",
        ));
    }

    // An update that did not finish.
    if let Some(item) = journal_item(&ctx.game_dir) {
        items.push(item);
    }

    // The files Recomp Hub installed.
    if let Some(item) = installed_files_item(&ctx.game_dir, cancel) {
        items.push(item);
    }

    items
}

/// Reads `.recomp-hub/journal.json` directly: anything but a committed journal is unfinished.
fn journal_item(game_dir: &Path) -> Option<CheckItem> {
    let path = hub_update::work_folder(game_dir).join("journal.json");
    let bytes = std::fs::read(&path).ok()?;
    let state = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_string));
    match state.as_deref() {
        Some("committed") => None,
        Some(_) => Some(CheckItem::new(
            CheckLevel::Warning,
            "Update",
            "An update did not finish. It is undone when Recomp Hub starts next time.",
        )),
        None => Some(CheckItem::new(CheckLevel::Warning, "Update", "The update journal is damaged.")),
    }
}

fn installed_files_item(game_dir: &Path, cancel: &AtomicBool) -> Option<CheckItem> {
    // Only when Recomp Hub installed the game (its record exists).
    if !hub_update::work_folder(game_dir).join("install.json").is_file() {
        return None;
    }
    let Some(record) = hub_update::InstallRecord::load(game_dir) else {
        return Some(CheckItem::new(CheckLevel::Warning, "Game files", "The record of the installed files is damaged."));
    };
    let result = hub_update::install::check_files(game_dir, &record, cancel);
    if cancel.load(Ordering::Relaxed) {
        return Some(CheckItem::new(CheckLevel::Warning, "Game files", "The file check was stopped before the end."));
    }
    Some(files_item(&record.version, &result))
}

fn files_item(version: &str, result: &hub_update::install::FileCheck) -> CheckItem {
    if result.missing.is_empty() && result.changed.is_empty() {
        return CheckItem::new(
            CheckLevel::Ok,
            "Game files",
            format!("All {} files of version {version} are as installed.", result.checked),
        );
    }
    let mut parts = Vec::new();
    if !result.missing.is_empty() {
        parts.push(format!("missing: {}", list(&result.missing)));
    }
    if !result.changed.is_empty() {
        parts.push(format!("changed: {}", list(&result.changed)));
    }
    CheckItem::new(
        CheckLevel::Problem,
        "Game files",
        format!(
            "{} of {} files of version {version} are not as installed ({}).",
            result.missing.len() + result.changed.len(),
            result.checked,
            parts.join("; ")
        ),
    )
}

fn list(names: &[String]) -> String {
    let mut text = names.iter().take(MAX_LISTED).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > MAX_LISTED {
        text.push_str(&format!(" and {} more", names.len() - MAX_LISTED));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::state::ChosenInput;

    const MANIFEST: &str = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch]
args = ["{input:game}"]
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
[paths]
config = "{game_dir}/settings.ini"
[[inputs]]
id = "game"
label = "Disc"
kinds = ["file"]
extensions = ["iso"]
[prepare]
args = ["--prepare"]
label = "Preparing"
done = ["{game_dir}/prepared.ready"]
"#;

    use crate::test_util::game;

    fn program(dir: &Path) {
        let name = if cfg!(windows) { "Demo.exe" } else { "demo" };
        let path = dir.join(name);
        std::fs::write(&path, b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn level(items: &[CheckItem], label: &str) -> Option<CheckLevel> {
        items.iter().find(|i| i.label == label).map(|i| i.level)
    }

    #[test]
    fn fresh_folder_reports_what_is_missing() {
        let (dir, ctx) = game(MANIFEST);
        let hub = dir.path().join("hub");
        let items = run(&ctx, &GameState::default(), &hub, &AtomicBool::new(false));
        assert_eq!(level(&items, "Game program"), Some(CheckLevel::Problem));
        assert_eq!(level(&items, "Manifest"), Some(CheckLevel::Ok));
        assert_eq!(level(&items, "Disc"), Some(CheckLevel::Problem));
        assert_eq!(level(&items, "Prepared"), Some(CheckLevel::Problem));
        assert_eq!(level(&items, "Settings file"), Some(CheckLevel::Ok));
        assert_eq!(level(&items, "Safe mode"), None);
        assert_eq!(level(&items, "Update"), None);
        assert_eq!(level(&items, "Game files"), None);
    }

    #[test]
    fn complete_folder_is_ok_and_changes_are_seen() {
        let (dir, ctx) = game(MANIFEST);
        program(dir.path());
        std::fs::write(dir.path().join("prepared.ready"), b"").unwrap();
        std::fs::write(dir.path().join("settings.ini"), b"[a]\nb=1\n").unwrap();
        let disc = dir.path().join("disc.iso");
        std::fs::write(&disc, b"DISC").unwrap();
        let (size, modified) = hub_core::state::stamp(&disc).unwrap();
        let mut state = GameState::default();
        state.inputs.insert("game".into(), ChosenInput { path: disc.clone(), size, modified, recognized: Some("Good dump".into()) });
        let hub = dir.path().join("hub");
        let items = run(&ctx, &state, &hub, &AtomicBool::new(false));
        assert!(items.iter().all(|i| i.level == CheckLevel::Ok), "{items:?}");
        assert!(items.iter().any(|i| i.detail.contains("Good dump")));

        // The disc changed size; the disc is gone.
        state.inputs.get_mut("game").unwrap().size = size + 1;
        let items = run(&ctx, &state, &hub, &AtomicBool::new(false));
        assert_eq!(level(&items, "Disc"), Some(CheckLevel::Warning));
        std::fs::remove_file(&disc).unwrap();
        let items = run(&ctx, &state, &hub, &AtomicBool::new(false));
        assert_eq!(level(&items, "Disc"), Some(CheckLevel::Problem));
    }

    #[test]
    fn pending_safe_mode_and_unfinished_update_are_warnings() {
        let (dir, ctx) = game(MANIFEST);
        let hub = dir.path().join("hub");
        std::fs::create_dir_all(&hub).unwrap();
        std::fs::write(hub.join(hub_core::safe_mode::RESTORE_FILE), b"{}").unwrap();
        let work = hub_update::work_folder(&ctx.game_dir);
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("journal.json"), br#"{"state":"installing"}"#).unwrap();
        let items = run(&ctx, &GameState::default(), &hub, &AtomicBool::new(false));
        assert_eq!(level(&items, "Safe mode"), Some(CheckLevel::Warning));
        assert_eq!(level(&items, "Update"), Some(CheckLevel::Warning));

        std::fs::write(work.join("journal.json"), br#"{"state":"committed"}"#).unwrap();
        let items = run(&ctx, &GameState::default(), &hub, &AtomicBool::new(false));
        assert_eq!(level(&items, "Update"), None);
        std::fs::write(work.join("journal.json"), b"not json").unwrap();
        let items = run(&ctx, &GameState::default(), &hub, &AtomicBool::new(false));
        assert_eq!(level(&items, "Update"), Some(CheckLevel::Warning));
    }

    #[test]
    fn file_check_summary_lists_at_most_ten_names() {
        let ok = hub_update::install::FileCheck { checked: 3, missing: vec![], changed: vec![] };
        let item = files_item("1.2.0", &ok);
        assert_eq!(item.level, CheckLevel::Ok);
        assert!(item.detail.contains("All 3 files of version 1.2.0"));

        let missing: Vec<String> = (0..12).map(|n| format!("f{n}.bin")).collect();
        let bad = hub_update::install::FileCheck { checked: 20, missing, changed: vec!["a.dll".into()] };
        let item = files_item("1.2.0", &bad);
        assert_eq!(item.level, CheckLevel::Problem);
        assert!(item.detail.contains("13 of 20"));
        assert!(item.detail.contains("f9.bin") && !item.detail.contains("f10.bin"));
        assert!(item.detail.contains("and 2 more"));
        assert!(item.detail.contains("changed: a.dll"));
    }

    #[test]
    fn installed_files_are_hashed() {
        let (dir, ctx) = game(MANIFEST);
        std::fs::write(dir.path().join("a.bin"), b"hello").unwrap();
        let record = hub_update::InstallRecord {
            version: "1.0.0".into(),
            tag: "v1.0.0".into(),
            asset: "demo.zip".into(),
            asset_sha256: "00".into(),
            installed_unix: 1,
            files: [
                // SHA-256 of "hello".
                ("a.bin".to_string(), "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824".to_string()),
                ("gone.bin".to_string(), "00".to_string()),
            ]
            .into_iter()
            .collect(),
        };
        let work = hub_update::work_folder(&ctx.game_dir);
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("install.json"), serde_json::to_vec(&record).unwrap()).unwrap();
        let items = run(&ctx, &GameState::default(), &dir.path().join("hub"), &AtomicBool::new(false));
        let item = items.iter().find(|i| i.label == "Game files").unwrap();
        assert_eq!(item.level, CheckLevel::Problem);
        assert!(item.detail.contains("gone.bin"));
    }
}
