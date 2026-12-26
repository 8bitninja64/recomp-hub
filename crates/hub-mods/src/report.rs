//! What the game's log said about mods on its last run (design "Last run's report"). Read-only.
//!
//! Only when `[mods].log_prefix` is set (and not empty). Candidate logs:
//! - each of `diagnostics.logs` and `paths.logs`: a regular file (named directly, any name), or a
//!   folder whose regular files directly inside with a log-like name (a dot-separated part of the
//!   name is `log` or `txt`, ignoring ASCII case, and not starting with `.`) are candidates;
//! - Recomp Hub's own capture of the game's output, `<hub_game_dir>/logs/last-run.log`: a game
//!   started by Recomp Hub writes to that file (its stdout/stderr go there), and some games then
//!   do not write their own log file at all.
//!
//! Links are not followed. The newest candidate by modification time is the log. Lines that start
//! with the prefix are kept, at most [`MAX_LINES`] (the last ones), each with control characters
//! removed and cut at [`MAX_LINE_CHARS`] characters. Only the last [`MAX_READ_BYTES`] of the file
//! are read; invalid UTF-8 is replaced.
//!
//! A line `<prefix><entry>: not installed: <reason>` marks entry `<entry>` with `<reason>`; an
//! entry matches a mod when it equals the mod's name, or the name plus `.zip` (ASCII case of the
//! extension ignored) for a zip mod (the game names zip mods by their file name).
//!
//! The report is stale ("changes apply at the next start") when the log is older than the
//! newest change made on the Mods screen ([`crate::store::last_change`]).

use crate::{Mod, ModState, Place, Source};
use hub_core::GameContext;
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const MAX_LINES: usize = 200;
pub const MAX_LINE_CHARS: usize = 300;
pub const MAX_READ_BYTES: u64 = 4 * 1024 * 1024;

/// The text between the entry and the reason in a "not installed" line.
const NOT_INSTALLED: &str = ": not installed: ";

/// The mod lines of the game's newest log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastRun {
    pub log: PathBuf,
    /// The log's modification time, Unix seconds.
    pub modified: Option<u64>,
    /// Matching lines, prefix included, cleaned (see module docs).
    pub lines: Vec<String>,
    /// Entry as written in the log (`name` or `name.zip`) -> reason, from "not installed" lines.
    pub not_installed: BTreeMap<String, String>,
    /// The log is older than the newest change made on the Mods screen.
    pub stale: bool,
}

fn modified(path: &Path) -> Option<u64> {
    let time = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    time.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// A regular file, not a link.
fn is_regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

fn is_log_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !name.starts_with('.') && name.split('.').skip(1).any(|part| part == "log" || part == "txt")
}

/// The candidate files the manifest names (module docs), existing regular files only.
fn manifest_candidates(ctx: &GameContext) -> Vec<PathBuf> {
    let manifest = &ctx.manifest;
    let templates = manifest.diagnostics.iter().flat_map(|d| d.logs.iter()).chain(manifest.paths.logs.iter());
    let mut out = Vec::new();
    for template in templates {
        let Ok(path) = ctx.resolve_path(template) else { continue };
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.is_file() {
            out.push(path);
        } else if meta.is_dir() {
            let Ok(read) = std::fs::read_dir(&path) else { continue };
            for entry in read.flatten() {
                let regular = entry.file_type().is_ok_and(|t| t.is_file());
                if regular && is_log_name(&entry.file_name().to_string_lossy()) {
                    out.push(entry.path());
                }
            }
        }
    }
    out
}

/// The newest of `paths` by modification time (ties: the first given).
fn newest(paths: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut best: Option<(Option<u64>, PathBuf)> = None;
    for path in paths {
        let time = modified(&path);
        if best.as_ref().is_none_or(|(t, _)| time > *t) {
            best = Some((time, path));
        }
    }
    best.map(|(_, p)| p)
}

/// The newest log file the manifest names (rules above), if any exists. Recomp Hub's own
/// capture is added by [`last_run`].
pub fn newest_log(ctx: &GameContext) -> Option<PathBuf> {
    newest(manifest_candidates(ctx))
}

/// A line cleaned for display: control characters removed, cut at [`MAX_LINE_CHARS`] characters.
fn clean(line: &str) -> String {
    line.chars().filter(|c| !c.is_control()).take(MAX_LINE_CHARS).collect()
}

/// Lines of `text` that start with `prefix`, cleaned and limited (module docs). An empty prefix
/// matches nothing.
pub fn mod_lines(text: &str, prefix: &str) -> Vec<String> {
    if prefix.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| l.starts_with(prefix))
        .map(clean)
        .collect();
    if out.len() > MAX_LINES {
        out.drain(..out.len() - MAX_LINES);
    }
    out
}

/// "not installed" entries of `lines` (already filtered by `prefix`). A later line for the same
/// entry wins.
pub fn not_installed(lines: &[String], prefix: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in lines {
        let Some(rest) = line.strip_prefix(prefix) else { continue };
        let Some(at) = rest.find(NOT_INSTALLED) else { continue };
        let entry = &rest[..at];
        if !entry.is_empty() {
            out.insert(entry.to_string(), rest[at + NOT_INSTALLED.len()..].to_string());
        }
    }
    out
}

/// The last [`MAX_READ_BYTES`] of the file as text; when the read starts inside the file, the
/// first (partial) line is dropped.
fn read_tail(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(MAX_READ_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity((len - start) as usize);
    file.take(MAX_READ_BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        return Ok(text.split_once('\n').map(|(_, rest)| rest.to_string()).unwrap_or_default());
    }
    Ok(text)
}

/// The prefix of `[mods].log_prefix`, when set and not empty.
fn prefix(ctx: &GameContext) -> Option<&str> {
    ctx.manifest.mods.as_ref()?.log_prefix.as_deref().filter(|p| !p.is_empty())
}

/// The last run's report, or `None` without `log_prefix` or without a readable log. The log is
/// the newest of [`newest_log`] and `<hub_game_dir>/logs/last-run.log`.
pub fn last_run(ctx: &GameContext, hub_game_dir: &Path) -> Option<LastRun> {
    let prefix = prefix(ctx)?;
    let own = hub_game_dir.join("logs").join("last-run.log");
    let log = newest(newest_log(ctx).into_iter().chain(is_regular(&own).then_some(own)))?;
    let text = read_tail(&log).ok()?;
    let lines = mod_lines(&text, prefix);
    let not_installed = not_installed(&lines, prefix);
    let modified = modified(&log);
    let stale = match (crate::store::last_change(hub_game_dir), modified) {
        (Some(change), Some(log_time)) => log_time < change,
        _ => false,
    };
    Some(LastRun { log, modified, lines, not_installed, stale })
}

/// `entry` (as the game writes it) names mod `m`.
fn names(m: &Mod, entry: &str) -> bool {
    if entry == m.name {
        return true;
    }
    m.source == Source::Zip
        && entry.len() == m.name.len() + 4
        && entry.starts_with(m.name.as_str())
        && entry[m.name.len()..].eq_ignore_ascii_case(".zip")
}

/// Lines of `last` that name this mod (`<prefix><name>:` or `<prefix><name>.zip:` for zips).
pub fn lines_for<'a>(m: &Mod, last: &'a LastRun, prefix: &str) -> Vec<&'a str> {
    last.lines
        .iter()
        .filter(|line| {
            // The name may itself contain ':' (allowed on Linux), so match it as a whole.
            let after = line.strip_prefix(prefix).and_then(|rest| rest.strip_prefix(m.name.as_str()));
            after.is_some_and(|after| {
                after.starts_with(':')
                    || (m.source == Source::Zip
                        && after.len() >= 5
                        && after.is_char_boundary(4)
                        && after[..4].eq_ignore_ascii_case(".zip")
                        && after[4..].starts_with(':'))
            })
        })
        .map(String::as_str)
        .collect()
}

/// Sets [`crate::ModState::NotInstalled`] on every mod the report marks (only mods in the active
/// place whose state is `Ok`; links and "in both places" keep their state, and a disabled-store
/// copy was not seen by the game).
pub fn apply(mods: &mut [Mod], last: &LastRun) {
    for m in mods.iter_mut().filter(|m| m.state == ModState::Ok && m.place == Place::Active) {
        if let Some((_, reason)) = last.not_installed.iter().find(|(entry, _)| names(m, entry)) {
            m.state = ModState::NotInstalled { reason: reason.clone() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::SystemDirs;
    use std::time::{Duration, SystemTime};

    fn context(dir: &Path, extra: &str) -> GameContext {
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
{extra}
"#
        );
        std::fs::write(game.join("recomp-hub.toml"), manifest).unwrap();
        let mut c = GameContext::load(&game).unwrap();
        c.system = SystemDirs { home: Some(dir.join("home")), ..Default::default() };
        c
    }

    const WITH_LOGS: &str = r#"
[paths]
logs = "{game_dir}/user"
[diagnostics]
logs = ["{game_dir}/extra.out"]
[mods]
log_prefix = "[mods] "
"#;

    fn set_time(path: &Path, unix: u64) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(unix)).unwrap();
    }

    fn write(path: &Path, text: &str, unix: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        set_time(path, unix);
    }

    fn a_mod(name: &str, source: Source) -> Mod {
        Mod {
            kind: "files".into(),
            name: name.into(),
            source,
            place: Place::Active,
            path: PathBuf::from(name),
            size: 0,
            files: 0,
            count_complete: true,
            modified: None,
            enabled: true,
            other_ini_lines: 0,
            state: ModState::Ok,
        }
    }

    #[test]
    fn mod_lines_filters_cleans_and_limits() {
        let text = "[boot] start\r\n[mods] a: 3 files\r\n  [mods] indented\n[mods] b\x1b[0m\tx\n[mods]";
        assert_eq!(mod_lines(text, "[mods] "), ["[mods] a: 3 files", "[mods] b[0mx"]);
        let long = format!("[mods] {}", "é".repeat(1000));
        assert_eq!(mod_lines(&long, "[mods] ")[0].chars().count(), MAX_LINE_CHARS);
        let many: String = (0..MAX_LINES + 10).map(|i| format!("[mods] {i}\n")).collect();
        let lines = mod_lines(&many, "[mods] ");
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], "[mods] 10");
        assert!(mod_lines(text, "").is_empty());
    }

    #[test]
    fn not_installed_entries() {
        let lines: Vec<String> = [
            "[mods] Big Pack.zip: not installed: it uses ZIP64",
            "[mods] Big Pack.zip: 10 game files, 2 differ from this game",
            "[mods] folder: 12 files",
            "[mods] x.zip: not installed: first",
            "[mods] x.zip: not installed: second: detail",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let map = not_installed(&lines, "[mods] ");
        assert_eq!(map.len(), 2);
        assert_eq!(map["Big Pack.zip"], "it uses ZIP64");
        assert_eq!(map["x.zip"], "second: detail");
    }

    #[test]
    fn lines_for_and_apply_match_names() {
        let lines: Vec<String> = [
            "[mods] Pack.ZIP: not installed: bad",
            "[mods] Pack: 3 files",
            "[mods] Pack2: 1 files",
            "[mods] Folder: 12 files",
            "[mods] a:b: 2 files",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let last = LastRun {
            log: PathBuf::from("x.log"),
            modified: None,
            not_installed: not_installed(&lines, "[mods] "),
            lines,
            stale: false,
        };
        let zip = a_mod("Pack", Source::Zip);
        assert_eq!(lines_for(&zip, &last, "[mods] "), ["[mods] Pack.ZIP: not installed: bad", "[mods] Pack: 3 files"]);
        let folder = a_mod("Pack", Source::Folder);
        assert_eq!(lines_for(&folder, &last, "[mods] "), ["[mods] Pack: 3 files"]);
        assert_eq!(lines_for(&a_mod("a:b", Source::Folder), &last, "[mods] "), ["[mods] a:b: 2 files"]);

        let mut link = a_mod("Pack", Source::Zip);
        link.state = ModState::SkippedLink;
        let mut disabled = a_mod("Pack", Source::Zip);
        disabled.place = Place::Disabled;
        let mut mods = vec![zip, folder, link, disabled, a_mod("Folder", Source::Folder)];
        apply(&mut mods, &last);
        assert_eq!(mods[0].state, ModState::NotInstalled { reason: "bad".into() });
        assert_eq!(mods[1].state, ModState::Ok);
        assert_eq!(mods[2].state, ModState::SkippedLink);
        assert_eq!(mods[3].state, ModState::Ok);
        assert_eq!(mods[4].state, ModState::Ok);
    }

    #[test]
    fn newest_log_among_manifest_and_own_capture() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), WITH_LOGS);
        let hub = dir.path().join("hub");
        assert_eq!(newest_log(&ctx), None);
        assert_eq!(last_run(&ctx, &hub), None);

        let game = &ctx.game_dir;
        write(&game.join("user/Game.log"), "[mods] a: 1 files\n", 1_000);
        write(&game.join("user/Game.previous.log"), "[mods] old: 1 files\n", 900);
        // Newer, but not a log by its name (settings written after the run).
        write(&game.join("user/settings.ini"), "[mods] not a log\n", 5_000);
        write(&game.join("user/.hidden.log"), "[mods] hidden\n", 5_000);
        assert_eq!(newest_log(&ctx), Some(game.join("user/Game.log")));

        // A file named directly counts whatever its name.
        write(&game.join("extra.out"), "[mods] extra: 2 files\n", 2_000);
        assert_eq!(newest_log(&ctx), Some(game.join("extra.out")));

        // Recomp Hub's capture of a run it started is newer.
        write(&hub.join("logs/last-run.log"), "Recomp Hub starting\n[mods] z.zip: not installed: broken\n[mods] y: 4 files\n", 3_000);
        let last = last_run(&ctx, &hub).unwrap();
        assert_eq!(last.log, hub.join("logs/last-run.log"));
        assert_eq!(last.modified, Some(3_000));
        assert_eq!(last.lines, ["[mods] z.zip: not installed: broken", "[mods] y: 4 files"]);
        assert_eq!(last.not_installed["z.zip"], "broken");
    }

    #[test]
    fn no_prefix_no_report() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), "[paths]\nlogs = \"{game_dir}/game.log\"\n");
        write(&ctx.game_dir.join("game.log"), "[mods] a\n", 1_000);
        assert_eq!(newest_log(&ctx), Some(ctx.game_dir.join("game.log")));
        assert_eq!(last_run(&ctx, &dir.path().join("hub")), None);
    }

    #[test]
    fn stale_when_a_change_is_newer_than_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), WITH_LOGS);
        let hub = dir.path().join("hub");
        write(&ctx.game_dir.join("user/Game.log"), "[mods] a: 1 files\n", 1_000);
        assert!(!last_run(&ctx, &hub).unwrap().stale);
        crate::store::record_change(&hub).unwrap();
        assert!(last_run(&ctx, &hub).unwrap().stale);
        // The game ran again after the change.
        set_time(&ctx.game_dir.join("user/Game.log"), crate::unix_now() + 10);
        assert!(!last_run(&ctx, &hub).unwrap().stale);
    }

    #[test]
    fn only_the_tail_of_a_big_log_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), WITH_LOGS);
        let path = ctx.game_dir.join("user/Game.log");
        let mut text = String::from("[mods] first: 1 files\n");
        let filler = "x".repeat(1023) + "\n";
        while (text.len() as u64) < MAX_READ_BYTES + 10_000 {
            text.push_str(&filler);
        }
        text.push_str("[mods] last: 1 files\n");
        write(&path, &text, 1_000);
        let last = last_run(&ctx, &dir.path().join("hub")).unwrap();
        assert_eq!(last.lines, ["[mods] last: 1 files"]);
    }

    #[cfg(unix)]
    #[test]
    fn linked_logs_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), WITH_LOGS);
        write(&dir.path().join("secret.log"), "[mods] secret\n", 9_000);
        std::fs::create_dir_all(ctx.game_dir.join("user")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.log"), ctx.game_dir.join("user/Game.log")).unwrap();
        assert_eq!(newest_log(&ctx), None);
    }
}
