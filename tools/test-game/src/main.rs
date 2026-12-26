//! TEST FIXTURE, not a game. Behaves like a recompiled game's executable so Recomp Hub can be
//! tested end to end:
//!   test-game --prepare --disc=<file>   prints "progress" lines, then writes user/prepared.ready
//!                                       ("wrong-input game ..." if the file does not contain BAD)
//!   test-game --prepare --step=<id> ... the same for one preparation step: writes
//!                                       user/step-<id>.ready and appends "<id>" to
//!                                       user/steps-run.txt; exits with 4 when the environment
//!                                       variable TEST_GAME_FAIL_STEP is <id>
//!   test-game --prepare --orphan-helper starts `test-game --helper` (which shares its output),
//!                                       prints "progress 0.5 Waiting", and exits at once: the
//!                                       helper keeps the output open, like a compiler left
//!                                       behind by a build tool
//!   test-game --shaders                 "compiles" 12 shaders into user/cache/shaders with progress
//!                                       lines; exits with 5 when TEST_GAME_FAIL_STEP is "shaders"
//!   test-game --helper                  writes a growing counter to user/helper.beat every
//!                                       100 ms for 60 s
//!   test-game <file> [--seconds N]      loads mods (below), then "plays" for N seconds (default 2)
//!   test-game <file> --open-launcher   at the end writes the file named by RECOMP_HUB_RETURN, as a
//!                                       game's "Open Launcher" does
//!   test-game --crash                   exits with code 3 at once
//!   test-game --version                 prints "TestGame <version.txt next to the exe, or 0.0.0>"
//! The data folder is `user` next to the executable (the manifest's portable default).
//!
//! Options (docs/PHASE4_DESIGN.md "Test game"), run on a normal start before the mods: the game
//! reads its config `TestGame.ini` next to the executable with the strict simple INI rules of
//! `hub_core::ini` and writes `user/options-seen.txt` with "section/key=value" (sorted) for every
//! key in `[display]`, `[graphics]`, `[cheats]` and `[multiplayer]`, so tests prove the game sees what Recomp
//! Hub wrote (no file when the config is missing). The game never writes its config.
//!
//! Mod loader (docs/PHASE3_DESIGN.md "Test game"), run on a normal start:
//! - mods are the folders and `.zip` files directly in `user/mods/files` (zips named without
//!   `.zip`; names starting with `.` and links are ignored), in byte order of the names (like
//!   the reference game's `std::sort` on its strings, and `hub_mods::conflicts::game_order`);
//! - `user/mods/mods.ini` holds the choices, read like the reference game does: trailing `\r` and
//!   spaces trimmed, `#`/`;` comments, `[name]` sections, key lines split at the last `" = "`;
//!   a mod is on unless its section has `enabled = <anything but true, ignoring case>`;
//! - `TestGame.ini` next to the executable may switch all of them off with `[mods]`
//!   `file_mods = false` (true/1/yes/on, ignoring case, is on; a missing file or key is on);
//! - zips are checked and their files counted without extracting anything;
//! - writes `user/mods-loaded.txt` ("<name>\t<folder|zip>\t<file count>" per enabled, loaded
//!   mod), then `user/logs/test-game.log` with `[mods] ...` lines (also printed to stdout).
//!   The game never writes `mods.ini` or anything in `mods/`.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe_dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let data = exe_dir.join("user");
    if args.first().map(String::as_str) == Some("--version") {
        let version = std::fs::read_to_string(exe_dir.join("version.txt")).map(|v| v.trim().to_string()).unwrap_or_default();
        println!("TestGame {}", if version.is_empty() { "0.0.0" } else { &version });
        return;
    }
    if args.first().map(String::as_str) == Some("--helper") {
        std::fs::create_dir_all(&data).unwrap();
        for beat in 0..600u32 {
            let _ = std::fs::write(data.join("helper.beat"), beat.to_string());
            std::thread::sleep(Duration::from_millis(100));
        }
        return;
    }
    if args.iter().any(|a| a == "--crash") {
        eprintln!("test-game: crashing on purpose");
        std::process::exit(3);
    }
    if args.first().map(String::as_str) == Some("--prepare") && args.iter().any(|a| a == "--orphan-helper") {
        let _ = std::fs::remove_file(data.join("helper.beat"));
        // Not waited for on purpose: the helper must outlive this process.
        #[allow(clippy::zombie_processes)]
        let _helper = std::process::Command::new(std::env::current_exe().unwrap()).arg("--helper").spawn().unwrap();
        println!("progress 0.5 Waiting");
        return;
    }
    if args.first().map(String::as_str) == Some("--prepare") {
        let disc = args.iter().find_map(|a| a.strip_prefix("--disc=")).unwrap_or("");
        let content = std::fs::read(disc).unwrap_or_default();
        if content.windows(3).any(|w| w == b"BAD") {
            println!("wrong-input game This is not the test game's disc.");
            std::process::exit(2);
        }
        let steps = std::env::var("TEST_GAME_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(10u32);
        let step = args.iter().find_map(|a| a.strip_prefix("--step="));
        let ready = match step {
            Some(id) => data.join(format!("step-{id}.ready")),
            None => data.join("prepared.ready"),
        };
        let _ = std::fs::remove_file(&ready);
        if let Some(id) = step {
            std::fs::create_dir_all(&data).unwrap();
            let mut run = std::fs::read_to_string(data.join("steps-run.txt")).unwrap_or_default();
            run.push_str(&format!("{id}\n"));
            std::fs::write(data.join("steps-run.txt"), run).unwrap();
            if std::env::var("TEST_GAME_FAIL_STEP").ok().as_deref() == Some(id) {
                println!("step {id} fails on purpose");
                std::process::exit(4);
            }
        }
        for i in 0..=steps {
            println!("progress {:.2} Building part {i} of {steps}", i as f32 / steps as f32);
            println!("detail line {i}");
            std::thread::sleep(Duration::from_millis(150));
        }
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(&ready, b"ok").unwrap();
        println!("progress 1 Ready to play");
        return;
    }
    if args.first().map(String::as_str) == Some("--shaders") {
        if std::env::var("TEST_GAME_FAIL_STEP").ok().as_deref() == Some("shaders") {
            println!("shader compiler missing on purpose");
            std::process::exit(5);
        }
        let cache = data.join("cache").join("shaders");
        std::fs::create_dir_all(&cache).unwrap();
        for i in 1..=12u32 {
            std::fs::write(cache.join(format!("{i:02}.bin")), i.to_le_bytes()).unwrap();
            println!("progress {:.2} Shader {i} of 12", i as f32 / 12.0);
            std::thread::sleep(Duration::from_millis(80));
        }
        return;
    }
    let seconds = args
        .iter()
        .position(|a| a == "--seconds")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok())
        .or_else(|| std::env::var("TEST_GAME_SECONDS").ok().and_then(|s| s.parse().ok()))
        .unwrap_or(2u64);
    println!("test-game: playing with {:?} for {seconds} s (RECOMP_HUB={:?})", args, std::env::var("RECOMP_HUB").ok());
    let config = exe_dir.join("TestGame.ini");
    write_options_seen(&data, &config);
    load_mods(&data, &config);
    std::thread::sleep(Duration::from_secs(seconds));
    if args.iter().any(|a| a == "--open-launcher")
        && let Some(file) = std::env::var_os("RECOMP_HUB_RETURN")
    {
        std::fs::write(file, "open").expect("the launcher's request file can be written");
    }
}

/// Sections whose keys the test game reports in `options-seen.txt` (the example manifest's
/// graphics presets, `[options]` and `[online]` keys live in these).
const SEEN_SECTIONS: [&str; 4] = ["display", "graphics", "cheats", "multiplayer"];

/// Writes `<data>/options-seen.txt`: "section/key=value" for every key of [`SEEN_SECTIONS`] in
/// the config, sorted, as the game read it. Without a readable config there is no such file (a
/// stale one is removed), so the file always describes the config of this start.
fn write_options_seen(data: &Path, config: &Path) {
    let seen = data.join("options-seen.txt");
    let Ok(bytes) = std::fs::read(config) else {
        let _ = std::fs::remove_file(&seen);
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let _ = std::fs::create_dir_all(data);
    let _ = std::fs::write(&seen, seen_text(&seen_values(&text)));
}

/// The values of [`SEEN_SECTIONS`], read like the simplest strict INI reader (the rules of
/// `hub_core::ini`): lines end at `\n`; spaces, tabs and `\r` around a line, key and value are
/// trimmed; `;`/`#` lines are comments (no inline comments); `[name]` starts section `name`,
/// matched exactly (no trimming inside the brackets, no case folding, a BOM is part of the first
/// line); other lines split at the first `=`; keys match exactly; the last occurrence wins, also
/// across repeated sections.
fn seen_values(text: &str) -> BTreeMap<String, String> {
    let trim = |s: &str| s.trim_matches([' ', '\t', '\r']).to_string();
    let mut values = BTreeMap::new();
    let mut section: Option<String> = None;
    for line in text.split('\n') {
        let line = trim(line);
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if line.len() >= 2 && line.starts_with('[') && line.ends_with(']') {
            section = Some(line[1..line.len() - 1].to_string());
            continue;
        }
        let (Some(name), Some((key, value))) = (&section, line.split_once('=')) else { continue };
        if SEEN_SECTIONS.contains(&name.as_str()) {
            values.insert(format!("{name}/{}", trim(key)), trim(value));
        }
    }
    values
}

fn seen_text(values: &BTreeMap<String, String>) -> String {
    values.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

#[derive(Debug)]
struct Loaded {
    name: String,
    zip: bool,
    files: u64,
}

fn load_mods(data: &Path, config: &Path) {
    let mods_dir = data.join("mods");
    let mut log = Vec::new();
    let mut loaded = Vec::new();
    if !file_mods_on(config) {
        log.push("[mods] file mods are off (TestGame.ini [mods] file_mods)".to_string());
    } else {
        let choices = load_choices(&mods_dir.join("mods.ini"));
        for (name, path, zip) in found_mods(&mods_dir.join("files")) {
            let shown = if zip { format!("{name}.zip") } else { name.clone() };
            let files = if zip { count_zip(&path) } else { Ok(count_folder(&path)) };
            match files {
                Err(reason) => log.push(format!("[mods] {shown}: not installed: {reason}")),
                Ok(files) if choices.get(&name).copied().unwrap_or(true) => {
                    log.push(format!("[mods] {shown}: {files} files"));
                    loaded.push(Loaded { name, zip, files });
                }
                Ok(_) => log.push(format!("[mods] {shown}: off")),
            }
        }
    }
    let mut text = String::new();
    for m in &loaded {
        text.push_str(&format!("{}\t{}\t{}\n", m.name, if m.zip { "zip" } else { "folder" }, m.files));
    }
    let _ = std::fs::create_dir_all(data);
    let _ = std::fs::write(data.join("mods-loaded.txt"), text);
    let logs = data.join("logs");
    let _ = std::fs::create_dir_all(&logs);
    let mut out = String::from("test-game: started\n");
    for line in &log {
        println!("{line}");
        out.push_str(line);
        out.push('\n');
    }
    let _ = std::fs::write(logs.join("test-game.log"), out);
}

/// `[mods] file_mods` in the game's config: on unless the key says otherwise.
fn file_mods_on(config: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(config) else { return true };
    let mut section = String::new();
    let mut value = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_string();
            continue;
        }
        if let Some((key, v)) = line.split_once('=')
            && section == "mods"
            && key.trim() == "file_mods"
        {
            value = Some(v.trim().to_ascii_lowercase());
        }
    }
    match value {
        None => true,
        Some(v) => matches!(v.as_str(), "true" | "1" | "yes" | "on"),
    }
}

/// `mods.ini` choices, parsed exactly like the reference game's loadChoices: name -> enabled.
fn load_choices(path: &Path) -> BTreeMap<String, bool> {
    let mut choices = BTreeMap::new();
    let Ok(bytes) = std::fs::read(path) else { return choices };
    let text = String::from_utf8_lossy(&bytes);
    let mut current: Option<String> = None;
    for line in text.split('\n') {
        let line = line.trim_end_matches(['\r', ' ']);
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.len() >= 2 && line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].to_string();
            choices.entry(name.clone()).or_insert(true);
            current = Some(name);
            continue;
        }
        let (Some(name), Some(equals)) = (&current, line.rfind(" = ")) else { continue };
        if &line[..equals] == "enabled" {
            choices.insert(name.clone(), line[equals + 3..].eq_ignore_ascii_case("true"));
        }
    }
    choices
}

/// Folders and `.zip` files directly in `files`, sorted by the bytes of their names.
fn found_mods(files: &Path) -> Vec<(String, PathBuf, bool)> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(files) else { return found };
    for entry in entries.flatten() {
        let Ok(file_name) = entry.file_name().into_string() else { continue };
        let Ok(kind) = entry.file_type() else { continue };
        if file_name.starts_with('.') || kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            found.push((file_name, entry.path(), false));
        } else if kind.is_file() && file_name.len() > 4 && file_name[file_name.len() - 4..].eq_ignore_ascii_case(".zip") {
            found.push((file_name[..file_name.len() - 4].to_string(), entry.path(), true));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Regular files below `dir`, links not followed.
fn count_folder(dir: &Path) -> u64 {
    let mut count = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(t) if t.is_file() => count += 1,
                _ => {}
            }
        }
    }
    count
}

/// File entries of a zip, read from its directory only (nothing is extracted).
fn count_zip(path: &Path) -> Result<u64, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot open: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("not a valid zip: {e}"))?;
    let mut count = 0;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|e| format!("bad entry {i}: {e}"))?;
        let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
        if entry.encrypted() {
            return Err(format!("{name} is encrypted"));
        }
        if entry.is_symlink() {
            return Err(format!("{name} is a link"));
        }
        if entry.enclosed_name().is_none() {
            return Err(format!("unsafe entry name {name:?}"));
        }
        if !entry.is_dir() {
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(text: &str) -> Vec<(String, String)> {
        seen_values(text).into_iter().collect()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn reads_only_the_watched_sections() {
        let text = "[display]\nframe_rate_limit = 60\n[mods]\nfile_mods = false\n[multiplayer]\nenabled = true\nname = Ninja One\n[graphics]\nshadows=high\n";
        assert_eq!(
            seen(text),
            pairs(&[
                ("display/frame_rate_limit", "60"),
                ("graphics/shadows", "high"),
                ("multiplayer/enabled", "true"),
                ("multiplayer/name", "Ninja One"),
            ])
        );
    }

    #[test]
    fn last_occurrence_wins_also_across_repeated_sections() {
        let text = "[multiplayer]\nnetwork = lan\nnetwork = steam\n[display]\nfullscreen = false\n[multiplayer]\nnetwork = lan\n";
        assert_eq!(seen(text), pairs(&[("display/fullscreen", "false"), ("multiplayer/network", "lan")]));
    }

    #[test]
    fn sections_match_exactly() {
        let text = "[MULTIPLAYER]\nenabled = true\n[ multiplayer ]\nname = a\n[multiplayer] ; note\naddress = auto\n\u{feff}";
        assert_eq!(seen(text), pairs(&[]));
        // A BOM is part of the first line, so it is not a section header.
        assert_eq!(seen("\u{feff}[multiplayer]\nenabled = true\n"), pairs(&[]));
    }

    #[test]
    fn trims_spaces_tabs_and_cr_and_keeps_everything_else() {
        let text = "  [display]\r\n\tframe_rate_limit\t=\t30 \r\n; comment = x\r\n# other = y\r\nnot a key line\r\nfullscreen = true ; note\r\naddress = a=b\r\n";
        assert_eq!(
            seen(text),
            pairs(&[("display/address", "a=b"), ("display/frame_rate_limit", "30"), ("display/fullscreen", "true ; note")])
        );
    }

    #[test]
    fn keys_are_case_sensitive_and_empty_values_are_kept() {
        let text = "[multiplayer]\nName = A\nname =\n";
        assert_eq!(seen(text), pairs(&[("multiplayer/Name", "A"), ("multiplayer/name", "")]));
    }

    #[test]
    fn output_is_one_line_per_key() {
        let values = seen_values("[multiplayer]\nenabled = true\n[display]\nframe_rate_limit = 60\n");
        assert_eq!(seen_text(&values), "display/frame_rate_limit=60\nmultiplayer/enabled=true\n");
        assert_eq!(seen_text(&BTreeMap::new()), "");
    }
}
