//! The system report: plain text, sections in a fixed order, already redacted when built with a
//! [`crate::Redactor`].

use crate::check::{CheckItem, CheckLevel};
use hub_core::system::SystemInfo;
use hub_core::{GameContext, GameState};
use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Report {
    pub text: String,
}

/// Lines of the last run's log shown in the report.
const LOG_LINES: usize = 40;
/// Most mod folders and mods.ini lines listed.
const MAX_MODS: usize = 200;

/// Sections: "Recomp Hub" (version, data folder), "System" (SystemInfo), "Game" (name, id,
/// version from hub_update::installed_version, folder, manifest schema), "Installation check"
/// (items), "Mods" (folder names directly under paths.mods, and mods/mods.ini `enabled` lines if
/// present; never file contents), "Update" (UpdateState, backup version), "Recent runs" (last
/// launch time; last 40 lines of last-run.log).
///
/// The game version is the one recorded by Recomp Hub's last install (`InstallRecord`), else the
/// manifest's `game.version`: building a report never runs the game's program.
pub fn build(
    ctx: &GameContext,
    state: &GameState,
    system: &SystemInfo,
    checks: &[CheckItem],
    hub_dir: &std::path::Path,
    redactor: &crate::Redactor,
) -> Report {
    let mut out = String::new();
    let manifest = &ctx.manifest;
    let _ = writeln!(out, "Recomp Hub diagnostic report");
    let _ = writeln!(out, "Created: {}", time_text(unix_now()));

    section(&mut out, "Recomp Hub");
    kv(&mut out, "Version", env!("CARGO_PKG_VERSION"));
    kv(&mut out, "Data folder", &hub_dir.display().to_string());

    section(&mut out, "System");
    kv(&mut out, "Operating system", or_unknown(&system.os));
    if let Some(kernel) = &system.kernel {
        kv(&mut out, "Kernel", kernel);
    }
    kv(&mut out, "Architecture", or_unknown(&system.arch));
    kv(&mut out, "CPU", system.cpu.as_deref().unwrap_or("unknown"));
    if system.cpu_threads > 0 {
        kv(&mut out, "CPU threads", &system.cpu_threads.to_string());
    }
    kv(&mut out, "Memory", &system.memory_mb.map(|m| format!("{m} MB")).unwrap_or_else(|| "unknown".into()));
    if system.gpus.is_empty() {
        kv(&mut out, "Graphics", "unknown");
    }
    for (n, gpu) in system.gpus.iter().enumerate() {
        let mut text = gpu.name.clone();
        if let Some(vendor) = &gpu.vendor_id {
            let _ = write!(text, " (vendor {vendor})");
        }
        // "v17.12.55.198": without the v, the redactor takes a four-part version for an address.
        let version = gpu.driver_version.as_ref().map(|v| if v.starts_with(|c: char| c.is_ascii_digit()) { format!("v{v}") } else { v.clone() });
        let driver = match (&gpu.driver, &version) {
            (Some(d), Some(v)) => format!("{d} {v}"),
            (Some(d), None) => d.clone(),
            (None, Some(v)) => v.clone(),
            (None, None) => "unknown".into(),
        };
        let label = if system.gpus.len() == 1 { "Graphics".to_string() } else { format!("Graphics {}", n + 1) };
        kv(&mut out, &label, &text);
        kv(&mut out, "  Driver", &driver);
    }
    kv(&mut out, "Steam Deck", yes_no(system.steam_deck));
    kv(&mut out, "Gamescope", yes_no(system.gamescope));
    kv(&mut out, "Started by Steam", yes_no(system.steam));
    if let Some(session) = &system.session {
        kv(&mut out, "Session", session);
    }

    section(&mut out, "Game");
    kv(&mut out, "Name", &manifest.game.name);
    kv(&mut out, "Id", &manifest.game.id);
    kv(&mut out, "Version", &game_version(ctx));
    kv(&mut out, "Folder", &ctx.game_dir.display().to_string());
    kv(&mut out, "Manifest schema", &manifest.schema.to_string());
    kv(&mut out, "Setup complete", yes_no(state.setup_complete));
    if let Some(preset) = &state.graphics_preset {
        kv(&mut out, "Graphics preset", preset);
    }

    section(&mut out, "Installation check");
    if checks.is_empty() {
        let _ = writeln!(out, "Not run.");
    }
    for item in checks {
        let level = match item.level {
            CheckLevel::Ok => "ok",
            CheckLevel::Warning => "warning",
            CheckLevel::Problem => "PROBLEM",
        };
        let _ = writeln!(out, "{level:<9}{:<18} {}", item.label, item.detail);
    }

    section(&mut out, "Mods");
    mods(&mut out, ctx);

    section(&mut out, "Update");
    update(&mut out, ctx, state);

    section(&mut out, "Recent runs");
    kv(&mut out, "Last launch", &state.last_launch_unix.map(time_text).unwrap_or_else(|| "never".into()));
    let log = hub_dir.join("games").join(ctx.id()).join("logs").join("last-run.log");
    match last_lines(&log, LOG_LINES) {
        Some(lines) if !lines.is_empty() => {
            let _ = writeln!(out, "Last {} lines of last-run.log:", lines.len());
            for line in lines {
                let _ = writeln!(out, "  | {line}");
            }
        }
        Some(_) => {
            let _ = writeln!(out, "last-run.log is empty.");
        }
        None => {
            let _ = writeln!(out, "No log of a run.");
        }
    }

    // The player's online names too (the game logs them).
    let redactor = redactor.for_game(ctx, &hub_dir.join("games").join(ctx.id()));
    Report { text: redactor.redact(&out) }
}

fn section(out: &mut String, title: &str) {
    let _ = writeln!(out, "\n== {title} ==");
}

fn kv(out: &mut String, key: &str, value: &str) {
    let _ = writeln!(out, "{key:<18} {value}");
}

fn yes_no(v: bool) -> &'static str {
    if v { "yes" } else { "no" }
}

fn or_unknown(s: &str) -> &str {
    if s.trim().is_empty() { "unknown" } else { s }
}

fn game_version(ctx: &GameContext) -> String {
    if hub_update::work_folder(&ctx.game_dir).join("install.json").is_file()
        && let Some(record) = hub_update::InstallRecord::load(&ctx.game_dir)
    {
        return format!("{} (installed by Recomp Hub)", record.version);
    }
    if ctx.manifest.game.version.trim().is_empty() {
        "unknown".into()
    } else {
        format!("{} (from the manifest)", ctx.manifest.game.version)
    }
}

fn mods(out: &mut String, ctx: &GameContext) {
    // `paths.mods`, or `paths.mods_appimage` for an AppImage.
    let folder = match ctx.mods_path() {
        Ok(Some(f)) => f,
        Ok(None) => {
            let _ = writeln!(out, "This game has no mods folder.");
            return;
        }
        Err(e) => {
            let _ = writeln!(out, "Mods folder unknown: {e}.");
            return;
        }
    };
    kv(out, "Folder", &folder.display().to_string());
    let Ok(entries) = std::fs::read_dir(&folder) else {
        let _ = writeln!(out, "The mods folder does not exist.");
        return;
    };
    let mut names: Vec<String> =
        entries.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    if names.is_empty() {
        let _ = writeln!(out, "No mod folders.");
    }
    for name in names.iter().take(MAX_MODS) {
        let _ = writeln!(out, "  {name}");
    }
    if names.len() > MAX_MODS {
        let _ = writeln!(out, "  ... and {} more", names.len() - MAX_MODS);
    }
    let lines = enabled_lines(&folder.join("mods.ini"));
    if !lines.is_empty() {
        let _ = writeln!(out, "mods.ini:");
        for line in lines.iter().take(MAX_MODS) {
            let _ = writeln!(out, "  {line}");
        }
    }
}

/// Only `enabled` keys of mods.ini (with their section), never anything else of the file.
fn enabled_lines(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let mut section = String::new();
    let mut lines = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim().to_ascii_lowercase().ends_with("enabled") {
            let prefix = if section.is_empty() { String::new() } else { format!("[{section}] ") };
            lines.push(format!("{prefix}{} = {}", key.trim(), value.trim()));
        }
    }
    lines
}

fn update(out: &mut String, ctx: &GameContext, state: &GameState) {
    let Some(updates) = &ctx.manifest.updates else {
        let _ = writeln!(out, "This game has no update source.");
        return;
    };
    let u = &state.updates;
    kv(out, "Repository", &updates.repository);
    kv(out, "Channel", if u.experimental { "experimental" } else { "stable" });
    kv(out, "Automatic check", if u.auto_check { "on" } else { "off" });
    kv(out, "Last check", &u.last_check_unix.map(time_text).unwrap_or_else(|| "never".into()));
    if let Some(v) = &u.available {
        kv(out, "Available", v);
    }
    if let Some(v) = &u.skipped {
        kv(out, "Skipped", v);
    }
    if let Some(e) = &u.last_error {
        kv(out, "Last error", e);
    }
    let backup = if hub_update::work_folder(&ctx.game_dir).join("backup").is_dir() {
        hub_update::backup_version(&ctx.game_dir)
    } else {
        None
    };
    kv(out, "Previous version", backup.as_deref().unwrap_or("none kept"));
}

/// The last `n` lines of a text file (read from its last 64 KiB).
fn last_lines(path: &Path, n: usize) -> Option<Vec<String>> {
    const TAIL: u64 = 64 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // probably a partial line
    }
    let skip = lines.len().saturating_sub(n);
    Some(lines[skip..].iter().map(|l| l.trim_end_matches('\r').to_string()).collect())
}

fn unix_now() -> u64 {
    hub_core::launch::unix_now()
}

/// "2026-12-16 09:30 UTC".
pub(crate) fn time_text(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02} UTC", secs / 3600, (secs % 3600) / 60)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Redactor;
    use hub_core::system::Gpu;
    use std::path::PathBuf;

    const MANIFEST: &str = r#"
schema = 1
[game]
id = "demo"
name = "Demo Game"
version = "0.9"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
[paths]
mods = "{game_dir}/mods"
[updates]
provider = "github"
repository = "someone/demo"
[updates.assets]
windows = ["demo-windows.zip"]
linux = ["demo-linux.tar.xz"]
"#;

    fn system() -> SystemInfo {
        SystemInfo {
            os: "TestOS 1.0".into(),
            kernel: Some("6.1".into()),
            arch: "x86_64".into(),
            cpu: Some("Test CPU".into()),
            cpu_threads: 8,
            memory_mb: Some(16_000),
            gpus: vec![Gpu {
                name: "Test GPU".into(),
                vendor_id: Some("10de".into()),
                driver: Some("testdrv".into()),
                driver_version: Some("555.1".into()),
            }],
            steam_deck: false,
            gamescope: false,
            steam: true,
            session: Some("wayland".into()),
        }
    }

    #[test]
    fn report_has_sections_and_is_redacted() {
        let (dir, ctx) = crate::test_util::game(MANIFEST);
        let hub = dir.path().join("hub");
        let logs = hub.join("games").join("demo").join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let mut log = String::new();
        for n in 0..100 {
            log.push_str(&format!("line {n}\n"));
        }
        log.push_str("connected to 192.168.1.9 as robin\n");
        std::fs::write(logs.join("last-run.log"), log).unwrap();

        let mods = dir.path().join("mods");
        std::fs::create_dir_all(mods.join("Better Sky")).unwrap();
        std::fs::create_dir_all(mods.join("faster-menus")).unwrap();
        std::fs::write(mods.join("readme.txt"), "a file, not a mod folder").unwrap();
        std::fs::write(mods.join("mods.ini"), "[Better Sky]\nenabled = true\nsecret_note = do not show\n[faster-menus]\nEnabled=false\n").unwrap();

        let mut state = GameState { last_launch_unix: Some(1_700_000_000), ..Default::default() };
        state.updates.available = Some("1.0".into());
        let checks = vec![CheckItem { level: CheckLevel::Problem, label: "Disc".into(), detail: "Not chosen yet.".into() }];
        let redactor = Redactor { home: Some(dir.path().to_path_buf()), user: Some("robin".into()), inputs: vec![], names: vec![], ..Default::default() };
        let report = build(&ctx, &state, &system(), &checks, &hub, &redactor);
        let text = &report.text;

        let order = ["== Recomp Hub ==", "== System ==", "== Game ==", "== Installation check ==", "== Mods ==", "== Update ==", "== Recent runs =="];
        let positions: Vec<usize> = order.iter().map(|s| text.find(s).unwrap_or_else(|| panic!("{s} missing:\n{text}"))).collect();
        assert!(positions.windows(2).all(|w| w[0] < w[1]));
        assert!(text.contains("Test GPU (vendor 10de)") && text.contains("testdrv v555.1"));
        assert!(text.contains("0.9 (from the manifest)"));
        assert!(text.contains("PROBLEM  Disc"));
        assert!(text.contains("  Better Sky\n") && text.contains("  faster-menus\n") && !text.contains("readme.txt"));
        assert!(text.contains("[Better Sky] enabled = true") && text.contains("[faster-menus] Enabled = false"));
        assert!(!text.contains("do not show"));
        assert!(text.contains("someone/demo") && text.contains("Available          1.0"));
        assert!(text.contains("2023-11-14 22:13 UTC"));
        assert!(text.contains("  | line 99\n") && !text.contains("  | line 60\n") && text.contains("  | line 61\n"));
        // Redacted: home folder, user name, address.
        assert!(text.contains("connected to <ip> as <user>"));
        assert!(!text.contains(&dir.path().display().to_string()));
        assert!(text.contains("Data folder        ~"));
    }

    /// A four-part driver version looks like an IPv4 address, and a bug report needs it.
    #[test]
    fn four_part_driver_versions_are_kept() {
        let (dir, ctx) = crate::test_util::game(MANIFEST);
        let mut system = system();
        system.gpus[0].driver_version = Some("17.12.55.198".into());
        let report = |system: &SystemInfo| build(&ctx, &GameState::default(), system, &[], &dir.path().join("hub"), &Redactor::default()).text;
        let text = report(&system);
        assert!(text.contains("testdrv v17.12.55.198\n"), "{text}");
        system.gpus[0].driver = None;
        let text = report(&system);
        assert!(text.contains(" v17.12.55.198\n") && !text.contains("<ip>"), "{text}");
    }

    pub(crate) const ONLINE_MANIFEST: &str = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
[paths]
config = "{game_dir}/Game.ini"
[diagnostics]
logs = ["{game_dir}/game.log"]
[features]
multiplayer = true
[online]
label = "Multiplayer"
description = "Play with other PCs."
enabled_key = "multiplayer/enabled"
[online.name]
key = "multiplayer/name"
max_length = 15
allowed = "letters digits space _ - ."
"#;

    /// The online name in the settings file (and the game's log lines naming it) is hidden.
    #[test]
    fn report_hides_the_online_name() {
        let (dir, ctx) = crate::test_util::game(ONLINE_MANIFEST);
        std::fs::write(dir.path().join("Game.ini"), "[multiplayer]\nenabled = true\nname = Kagemaru The Great\n").unwrap();
        let hub = dir.path().join("hub");
        let logs = hub.join("games").join("demo").join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("last-run.log"),
            "[net] multiplayer on, mode LAN/VPN, address 192.168.1.9 (Ethernet), name \"Kagemaru The Gr\"\n",
        )
        .unwrap();
        let report = build(&ctx, &GameState::default(), &SystemInfo::default(), &[], &hub, &Redactor::default());
        assert!(report.text.contains("address <ip> (Ethernet), name \"<name>\""), "{}", report.text);
        assert!(!report.text.contains("Kagemaru"), "{}", report.text);
    }

    #[test]
    fn report_without_mods_updates_or_logs() {
        let (dir, ctx) = crate::test_util::game(
            "schema = 1\n[game]\nid = \"x\"\nname = \"X\"\n[launch.windows]\nprogram = [\"X.exe\"]\n[launch.linux]\nprogram = [\"x\"]\n",
        );
        let report = build(&ctx, &GameState::default(), &SystemInfo::default(), &[], dir.path(), &Redactor::default());
        assert!(report.text.contains("This game has no mods folder."));
        assert!(report.text.contains("This game has no update source."));
        assert!(report.text.contains("No log of a run."));
        assert!(report.text.contains("Version            unknown"));
        assert!(report.text.contains("Not run."));
    }

    #[test]
    fn times_are_readable() {
        assert_eq!(time_text(0), "1970-01-01 00:00 UTC");
        assert_eq!(time_text(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(time_text(1_798_416_000 + 3_600 * 9 + 60 * 30), "2026-12-28 09:30 UTC");
    }

    #[test]
    fn last_lines_skips_partial_first_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        let mut text = "x".repeat(70 * 1024);
        text.push_str("\nend 1\nend 2\n");
        std::fs::write(&path, &text).unwrap();
        assert_eq!(last_lines(&path, 40).unwrap(), vec!["end 1".to_string(), "end 2".to_string()]);
        assert!(last_lines(&PathBuf::from("/no/such/file"), 3).is_none());
    }
}
