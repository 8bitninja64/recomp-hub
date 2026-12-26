//! The diagnostic ZIP. Made only when the player asks; never uploaded.

use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

/// Most bytes taken from the end of each log file.
pub const LOG_TAIL: u64 = 1024 * 1024;

/// Bytes looked at to decide whether a file is text.
const TEXT_PROBE: usize = 8 * 1024;
/// Crash reports included (newest first).
const CRASH_REPORTS: usize = 5;
/// Files taken from one folder named in `diagnostics.logs` (newest first).
const FOLDER_LOGS: usize = 20;
/// Most log text in one ZIP, all files together: bounds the time spent redacting (manifest
/// patterns included) and the ZIP's size. A file that would go over it is listed as skipped.
pub const LOG_BUDGET: u64 = 32 * 1024 * 1024;

/// Writes `<out_dir>/<game id>-<unix time>.zip` holding `report.txt` (the report text),
/// `recomp-hub.toml` (the manifest file as is), and the redacted tail of each log: the game's
/// last-run.log and previous-run.log from `hub_game_dir/logs`, the hub log `hub_dir/recomp-hub.log`,
/// prepare logs, and every file of `diagnostics.logs` / newest 5 files of
/// `diagnostics.crash_reports` that exists (text only: files with a NUL in their first 8 KiB are
/// listed in report.txt but not included). Written to a temporary name and renamed when complete.
///
/// The ZIP also holds `files.txt`: every file considered, and whether it was included or why not.
/// Prepare logs are the files of `hub_game_dir/logs` whose name contains "prepare" and ends in
/// ".log". A folder named in `diagnostics.logs` contributes its newest 20 files. All log text
/// together is at most [`LOG_BUDGET`]; files past it are listed as skipped.
///
/// The manifest is untrusted, so what it names is included only when it is a regular file (no
/// symbolic link) whose name is a log's (`.log`, `.txt`, `.log.1`, not hidden), and is not the
/// player's home, AppData or XDG folder itself nor a file lying directly in one. Refused files
/// are listed with the reason. ZIP entry names are redacted like the contents. The redactor is
/// extended with the player's online names ([`crate::Redactor::for_game`]).
pub fn write(
    ctx: &hub_core::GameContext,
    report: &crate::Report,
    hub_dir: &Path,
    hub_game_dir: &Path,
    out_dir: &Path,
    redactor: &crate::Redactor,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let base = format!("{}-{}", ctx.id(), hub_core::launch::unix_now());
    let mut name = format!("{base}.zip");
    let mut n = 2;
    while out_dir.join(&name).exists() {
        name = format!("{base}-{n}.zip");
        n += 1;
    }
    let path = out_dir.join(&name);
    let tmp = out_dir.join(format!("{name}.tmp"));
    match write_zip(ctx, report, hub_dir, hub_game_dir, &tmp, redactor, LOG_BUDGET) {
        Ok(()) => {
            if let Err(e) = std::fs::rename(&tmp, &path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
            Ok(path)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// A file offered for the ZIP: its name inside the ZIP and where it is.
struct Candidate {
    zip_name: String,
    path: PathBuf,
    /// False for a manifest-named file whose name is not a log's (`.log`, `.txt`, `.log.1`).
    log_name_ok: bool,
    /// Why it is not even read (a personal folder named by the manifest).
    refused: Option<&'static str>,
}

const PERSONAL_FOLDER: &str = "a personal folder, not a log folder; not included";

/// A file name that looks like a log or text report: not hidden, and one of the parts after the
/// first dot is `log` or `txt` ("game.log", "game.log.1", "crash.txt").
fn is_log_name(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) else { return false };
    !name.starts_with('.') && name.split('.').skip(1).any(|part| part == "log" || part == "txt")
}

/// The player's own folders (home, AppData, XDG folders): a manifest may name logs below them,
/// but not the folders themselves, nor files lying directly in them.
fn personal_folders(ctx: &hub_core::GameContext) -> Vec<PathBuf> {
    let s = &ctx.system;
    [&s.home, &s.appdata, &s.local_appdata, &s.xdg_data, &s.xdg_config].into_iter().flatten().cloned().collect()
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let text = p.to_string_lossy().replace('\\', "/");
        let text = text.trim_end_matches('/').to_string();
        if cfg!(windows) { text.to_lowercase() } else { text }
    };
    norm(a) == norm(b)
}

fn write_zip(
    ctx: &hub_core::GameContext,
    report: &crate::Report,
    hub_dir: &Path,
    hub_game_dir: &Path,
    tmp: &Path,
    redactor: &crate::Redactor,
    log_budget: u64,
) -> std::io::Result<()> {
    // The player's online names too (the game logs them).
    let redactor = &redactor.for_game(ctx, hub_game_dir);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let file = std::fs::File::create(tmp)?;
    let mut zip = zip::ZipWriter::new(file);
    let mut listing = String::from("Files in this diagnostic ZIP (log files: redacted, at most the last 1 MiB)\n\n");
    let mut skipped = Vec::new();

    // The manifest (or the recomplauncher.json it was read from), as is.
    let manifest_name = ctx.manifest_file_name();
    match std::fs::read(ctx.game_dir.join(manifest_name)) {
        Ok(bytes) => {
            zip.start_file(manifest_name, options)?;
            zip.write_all(&bytes)?;
            let _ = writeln!(listing, "included  {manifest_name}");
        }
        Err(e) => {
            let _ = writeln!(listing, "skipped   {manifest_name}: {e}");
            skipped.push(format!("{manifest_name}: {e}"));
        }
    }

    let mut used: Vec<String> = vec!["report.txt".into(), "files.txt".into(), manifest_name.into()];
    let mut log_bytes: u64 = 0;
    for candidate in candidates(ctx, hub_dir, hub_game_dir) {
        let shown = redactor.redact(&candidate.path.display().to_string());
        if let Some(reason) = candidate.refused {
            let _ = writeln!(listing, "skipped   {shown}: {reason}");
            skipped.push(format!("{shown}: {reason}"));
            continue;
        }
        // At most the tail is read; a file that would take the total over the budget is skipped.
        let size = std::fs::metadata(&candidate.path).map(|m| m.len().min(LOG_TAIL)).unwrap_or(0);
        if log_bytes + size > log_budget {
            let reason = format!("the ZIP already holds {} of log text; not included", size_text(log_bytes));
            let _ = writeln!(listing, "skipped   {shown}: {reason}");
            skipped.push(format!("{shown}: {reason}"));
            continue;
        }
        match read_tail(&candidate.path) {
            Ok(Tail::Text { .. }) if !candidate.log_name_ok => {
                let reason = "not a log file (only .log and .txt files are included)";
                let _ = writeln!(listing, "skipped   {shown}: {reason}");
                skipped.push(format!("{shown}: {reason}"));
            }
            Ok(Tail::Text { text, total, truncated }) => {
                // The tail read (a file may have grown since its size was taken; never more
                // than LOG_TAIL).
                log_bytes += text.len() as u64;
                // File names can hold personal details too ("crash-<name>.txt").
                let redacted_name = redactor.redact(&candidate.zip_name).replace(['<', '>'], "");
                let zip_name = unique(&mut used, &redacted_name);
                zip.start_file(zip_name.as_str(), options)?;
                zip.write_all(redactor.redact(&text).as_bytes())?;
                let size = if truncated { format!("last 1 MiB of {}", size_text(total)) } else { size_text(total) };
                let _ = writeln!(listing, "included  {zip_name}  ({size}, from {shown})");
            }
            Ok(Tail::Binary) => {
                let _ = writeln!(listing, "skipped   {shown}: not a text file");
                skipped.push(format!("{shown}: not a text file"));
            }
            Err(e) => {
                let _ = writeln!(listing, "skipped   {shown}: {}", redactor.redact(&e.to_string()));
                skipped.push(format!("{shown}: could not be read"));
            }
        }
    }

    let mut report_text = report.text.clone();
    if !skipped.is_empty() {
        if !report_text.ends_with('\n') {
            report_text.push('\n');
        }
        report_text.push_str("\n== Files not included ==\n");
        for line in &skipped {
            let _ = writeln!(report_text, "{line}");
        }
    }
    zip.start_file("report.txt", options)?;
    zip.write_all(report_text.as_bytes())?;
    zip.start_file("files.txt", options)?;
    zip.write_all(listing.as_bytes())?;

    let file = zip.finish().map_err(std::io::Error::from)?;
    file.sync_all()
}

/// The log files to offer, in order. Only files that exist now.
fn candidates(ctx: &hub_core::GameContext, hub_dir: &Path, hub_game_dir: &Path) -> Vec<Candidate> {
    let mut list: Vec<Candidate> = Vec::new();
    let mut add = |zip_name: String, path: PathBuf| {
        if path.is_file() && !list.iter().any(|c: &Candidate| c.path == path) {
            list.push(Candidate { zip_name, path, log_name_ok: true, refused: None });
        }
    };
    let logs = hub_game_dir.join("logs");
    for name in ["last-run.log", "previous-run.log"] {
        add(format!("logs/{name}"), logs.join(name));
    }
    let mut prepare: Vec<PathBuf> = files_in(&logs)
        .into_iter()
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            name.contains("prepare") && name.ends_with(".log")
        })
        .collect();
    prepare.sort();
    for path in prepare {
        add(format!("logs/{}", file_name(&path)), path);
    }
    add("hub/recomp-hub.log".into(), hub_dir.join("recomp-hub.log"));

    // The manifest is untrusted: what it names must look like logs and must not be the player's
    // own folders (a key or notes there would otherwise end up in a ZIP that gets shared).
    let personal = personal_folders(ctx);
    let is_personal = |p: &Path| personal.iter().any(|f| same_folder(f, p));
    let add_named = |list: &mut Vec<Candidate>, prefix: &str, path: PathBuf| {
        // Symbolic links are not followed: the file itself must be a regular file.
        let regular = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
        if !regular || list.iter().any(|c| c.path == path) {
            return;
        }
        let refused = path.parent().is_some_and(&is_personal).then_some(PERSONAL_FOLDER);
        let log_name_ok = is_log_name(&path);
        list.push(Candidate { zip_name: format!("{prefix}/{}", file_name(&path)), path, log_name_ok, refused });
    };
    let add_folder = |list: &mut Vec<Candidate>, prefix: &str, folder: PathBuf, count: usize| {
        if is_personal(&folder) {
            list.push(Candidate { zip_name: String::new(), path: folder, log_name_ok: false, refused: Some(PERSONAL_FOLDER) });
            return;
        }
        for file in newest(files_in(&folder), count) {
            add_named(list, prefix, file);
        }
    };
    if let Some(diagnostics) = &ctx.manifest.diagnostics {
        // A validated manifest has no more; an unvalidated one is not read past the limit.
        for template in diagnostics.logs.iter().take(hub_manifest::MAX_DIAGNOSTIC_LOGS) {
            let Ok(path) = ctx.resolve_path(template) else { continue };
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                add_folder(&mut list, "game-logs", path, FOLDER_LOGS);
            } else {
                add_named(&mut list, "game-logs", path);
            }
        }
        if let Some(template) = &diagnostics.crash_reports
            && let Ok(folder) = ctx.resolve_path(template)
        {
            add_folder(&mut list, "crash-reports", folder, CRASH_REPORTS);
        }
    }
    list
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into())
}

/// Regular files directly in `dir` (symbolic links are not followed).
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path()).collect()
}

fn newest(mut files: Vec<PathBuf>, n: usize) -> Vec<PathBuf> {
    let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    files.sort_by(|a, b| modified(b).cmp(&modified(a)).then_with(|| a.cmp(b)));
    files.truncate(n);
    files
}

/// A name not used yet in the ZIP ("x.log", "x-2.log", ...).
fn unique(used: &mut Vec<String>, wanted: &str) -> String {
    let mut name = wanted.to_string();
    let mut n = 2;
    while used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
        name = match wanted.rsplit_once('.') {
            Some((stem, ext)) if !stem.ends_with('/') => format!("{stem}-{n}.{ext}"),
            _ => format!("{wanted}-{n}"),
        };
        n += 1;
    }
    used.push(name.clone());
    name
}

fn size_text(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} bytes")
    }
}

enum Tail {
    Text { text: String, total: u64, truncated: bool },
    Binary,
}

/// The last [`LOG_TAIL`] bytes of a text file, starting at a line start.
fn read_tail(path: &Path) -> std::io::Result<Tail> {
    let mut file = std::fs::File::open(path)?;
    let total = file.metadata()?.len();
    let mut probe = vec![0u8; TEXT_PROBE];
    let mut filled = 0;
    while filled < probe.len() {
        let n = file.read(&mut probe[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    if probe[..filled].contains(&0) {
        return Ok(Tail::Binary);
    }
    let start = total.saturating_sub(LOG_TAIL);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(LOG_TAIL).read_to_end(&mut bytes)?;
    if start > 0 {
        // Begin at the next full line.
        match bytes.iter().position(|b| *b == b'\n') {
            Some(newline) => {
                bytes.drain(..=newline);
            }
            None => bytes.clear(),
        }
    }
    Ok(Tail::Text { text: String::from_utf8_lossy(&bytes).into_owned(), total, truncated: start > 0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Redactor, Report};

    const MANIFEST: &str = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
[diagnostics]
logs = ["{game_dir}/game.log", "{game_dir}/extra"]
crash_reports = "{game_dir}/crashes"
"#;

    fn read_zip(path: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut out = std::collections::BTreeMap::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            out.insert(entry.name().unwrap().to_string(), bytes);
        }
        out
    }

    fn text(files: &std::collections::BTreeMap<String, Vec<u8>>, name: &str) -> String {
        String::from_utf8(files.get(name).unwrap_or_else(|| panic!("{name} missing: {:?}", files.keys())).clone()).unwrap()
    }

    #[test]
    fn zip_holds_report_manifest_and_redacted_logs() {
        let (dir, ctx) = crate::test_util::game(MANIFEST);
        let hub = dir.path().join("hub");
        let hub_game = hub.join("games").join("demo");
        let logs = hub_game.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("last-run.log"), "start\nmail me at someone@example.com\n").unwrap();
        std::fs::write(logs.join("previous-run.log"), "old run\n").unwrap();
        std::fs::write(logs.join("prepare.log"), "prepared from C:/Secret/Disc.iso\n").unwrap();
        std::fs::write(logs.join("notes.txt"), "not a log of ours\n").unwrap();
        std::fs::write(hub.join("recomp-hub.log"), "hub started\n").unwrap();
        std::fs::write(dir.path().join("game.log"), "game says hello from 10.1.2.3\n").unwrap();
        std::fs::create_dir_all(dir.path().join("extra")).unwrap();
        std::fs::write(dir.path().join("extra").join("game.log"), "same name, other folder\n").unwrap();
        let crashes = dir.path().join("crashes");
        std::fs::create_dir_all(&crashes).unwrap();
        for n in 0..7 {
            std::fs::write(crashes.join(format!("crash{n}.txt")), format!("crash {n}\n")).unwrap();
        }
        std::fs::write(crashes.join("crash.dmp"), b"MDMP\0\0binary").unwrap();
        // The dump is the newest file, so it is among the 5 considered.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(crashes.join("crash.dmp")).unwrap().set_modified(later).unwrap();

        let redactor = Redactor { home: None, user: None, inputs: vec![PathBuf::from("C:/Secret/Disc.iso")], names: vec![], ..Default::default() };
        let report = Report { text: "report body\n".into() };
        let out = hub.join("diagnostics");
        let path = write(&ctx, &report, &hub, &hub_game, &out, &redactor).unwrap();
        assert!(path.starts_with(&out));
        let name = file_name(&path);
        assert!(name.starts_with("demo-") && name.ends_with(".zip"), "{name}");
        // No temporary file is left.
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);

        let files = read_zip(&path);
        assert!(text(&files, "report.txt").starts_with("report body\n"));
        assert_eq!(text(&files, "recomp-hub.toml"), MANIFEST);
        assert_eq!(text(&files, "logs/last-run.log"), "start\nmail me at <email>\n");
        assert_eq!(text(&files, "logs/previous-run.log"), "old run\n");
        assert_eq!(text(&files, "logs/prepare.log"), "prepared from Disc.iso\n");
        assert!(!files.contains_key("logs/notes.txt"));
        assert_eq!(text(&files, "hub/recomp-hub.log"), "hub started\n");
        assert_eq!(text(&files, "game-logs/game.log"), "game says hello from <ip>\n");
        assert_eq!(text(&files, "game-logs/game-2.log"), "same name, other folder\n");
        let crash_count = files.keys().filter(|k| k.starts_with("crash-reports/")).count();
        // The newest 5 crash files: the binary dump and 4 text reports.
        assert_eq!(crash_count, 4);

        let listing = text(&files, "files.txt");
        assert!(listing.contains("included  logs/last-run.log"));
        assert!(listing.contains("crash.dmp: not a text file"));
        assert!(text(&files, "report.txt").contains("crash.dmp: not a text file"));
        assert!(!files.keys().any(|k| k.ends_with(".dmp")));
    }

    /// The online name (also the one Safe Mode will put back) is hidden in every log, and in
    /// entry names.
    #[test]
    fn zip_hides_online_names() {
        let (dir, ctx) = crate::test_util::game(crate::report::tests::ONLINE_MANIFEST);
        std::fs::write(dir.path().join("Game.ini"), "[multiplayer]\nname = Kagemaru\n").unwrap();
        let hub = dir.path().join("hub");
        let hub_game = hub.join("games").join("demo");
        std::fs::create_dir_all(hub_game.join("logs")).unwrap();
        let restore = r#"{"config":"x","keys":{"multiplayer/name":["Rikimaru Prime","Ninja"]},"created":false}"#;
        std::fs::write(hub_game.join(hub_core::safe_mode::RESTORE_FILE), restore).unwrap();
        std::fs::write(hub_game.join("logs").join("last-run.log"), "name \"Kagemaru\" joined Rikimaru Prime at 10.1.2.3\n").unwrap();
        std::fs::write(dir.path().join("game.log"), "[net] name \"kagemaru\" (fe80::1c2b:3d4e)\n").unwrap();
        let path = write(&ctx, &Report { text: "r\n".into() }, &hub, &hub_game, &hub.join("d"), &Redactor::default()).unwrap();
        let files = read_zip(&path);
        assert_eq!(text(&files, "logs/last-run.log"), "name \"<name>\" joined <name> at <ip>\n");
        assert_eq!(text(&files, "game-logs/game.log"), "[net] name \"<name>\" (<ip>)\n");
        for (name, bytes) in &files {
            if name != "recomp-hub.toml" {
                let content = String::from_utf8_lossy(bytes).to_lowercase();
                assert!(!content.contains("kagemaru") && !content.contains("rikimaru"), "{name}: {content}");
            }
        }
    }

    /// `[diagnostics] redact` patterns hide game-specific secrets in the report and every log
    /// and entry name of the ZIP; the manifest copy is kept as is (it holds only the patterns).
    #[test]
    fn manifest_patterns_hide_secrets_in_report_and_zip() {
        let manifest = format!("{MANIFEST}redact = ['\\b[0-9A-Z]{{4}}-[0-9A-Z]{{4}}\\b']\n");
        let (dir, ctx) = crate::test_util::game(&manifest);
        let hub = dir.path().join("hub");
        let hub_game = hub.join("games").join("demo");
        std::fs::create_dir_all(hub_game.join("logs")).unwrap();
        std::fs::write(hub_game.join("logs").join("last-run.log"), "[net] friend code 4K7M-Q2XD\n").unwrap();
        std::fs::write(dir.path().join("game.log"), "added 9ZZZ-0000 at 10.1.2.3\n").unwrap();
        std::fs::create_dir_all(dir.path().join("crashes")).unwrap();
        std::fs::write(dir.path().join("crashes").join("crash-AB12-CD34.txt"), "crash\n").unwrap();

        let report = crate::report::build(
            &ctx,
            &hub_core::GameState::default(),
            &hub_core::system::SystemInfo::default(),
            &[],
            &hub,
            &Redactor::default(),
        );
        assert!(report.text.contains("friend code [redacted]"), "{}", report.text);
        assert!(!report.text.contains("4K7M-Q2XD"));

        let path = write(&ctx, &report, &hub, &hub_game, &hub.join("d"), &Redactor::default()).unwrap();
        let files = read_zip(&path);
        assert_eq!(text(&files, "logs/last-run.log"), "[net] friend code [redacted]\n");
        assert_eq!(text(&files, "game-logs/game.log"), "added [redacted] at <ip>\n");
        assert!(files.contains_key("crash-reports/crash-[redacted].txt"), "{:?}", files.keys());
        assert_eq!(text(&files, "recomp-hub.toml"), manifest);
        for (name, bytes) in &files {
            if name != "recomp-hub.toml" {
                let content = String::from_utf8_lossy(bytes);
                assert!(!content.contains("4K7M") && !content.contains("9ZZZ") && !content.contains("AB12"), "{name}: {content}");
            }
        }
    }

    /// A manifest that names the same folder (or file) many times does not copy and redact its
    /// files many times, and more than [`hub_manifest::MAX_DIAGNOSTIC_LOGS`] entries are never
    /// read (a manifest that skipped validation).
    #[test]
    fn repeated_log_entries_count_once() {
        let mut entries = vec!["\"{game_dir}/extra\""; 3];
        entries.extend(vec!["\"{game_dir}/game.log\""; 3]);
        entries.extend(vec!["\"{game_dir}/other.log\""; 1]);
        let manifest = MANIFEST.replace(
            "logs = [\"{game_dir}/game.log\", \"{game_dir}/extra\"]",
            &format!("logs = [{}]", entries.join(", ")),
        );
        let (dir, mut ctx) = crate::test_util::game(&manifest);
        let hub = dir.path().join("hub");
        let hub_game = hub.join("games").join("demo");
        std::fs::write(dir.path().join("game.log"), "one\n").unwrap();
        std::fs::write(dir.path().join("other.log"), "other\n").unwrap();
        std::fs::create_dir_all(dir.path().join("extra")).unwrap();
        std::fs::write(dir.path().join("extra").join("a.log"), "a\n").unwrap();
        let path = write(&ctx, &Report { text: "r\n".into() }, &hub, &hub_game, &hub.join("d"), &Redactor::default()).unwrap();
        let files = read_zip(&path);
        let game_logs: Vec<&String> = files.keys().filter(|k| k.starts_with("game-logs/")).collect();
        assert_eq!(game_logs.len(), 3, "{game_logs:?}");

        // Unvalidated: the entries past the limit are not read.
        let diagnostics = ctx.manifest.diagnostics.as_mut().unwrap();
        diagnostics.logs = vec!["{game_dir}/game.log".to_string(); hub_manifest::MAX_DIAGNOSTIC_LOGS];
        diagnostics.logs.push("{game_dir}/other.log".into());
        let names: Vec<PathBuf> = candidates(&ctx, &hub, &hub_game).into_iter().map(|c| c.path).collect();
        assert!(!names.iter().any(|p| p.ends_with("other.log")), "{names:?}");
    }

    /// The log text in one ZIP is bounded: once the budget is used, further files are listed
    /// as skipped (with the reason) instead of being read and redacted.
    #[test]
    fn log_text_has_a_total_budget() {
        let (dir, ctx) = crate::test_util::game(MANIFEST);
        let hub = dir.path().join("hub");
        let hub_game = hub.join("games").join("demo");
        let logs = hub_game.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("last-run.log"), "x".repeat(600) + "\n").unwrap();
        std::fs::write(logs.join("previous-run.log"), "y".repeat(600) + "\n").unwrap();
        std::fs::write(dir.path().join("game.log"), "z\n").unwrap();
        let tmp = hub.join("budget.zip");
        std::fs::create_dir_all(&hub).unwrap();
        write_zip(&ctx, &Report { text: "r\n".into() }, &hub, &hub_game, &tmp, &Redactor::default(), 1000).unwrap();
        let files = read_zip(&tmp);
        assert!(files.contains_key("logs/last-run.log"));
        assert!(!files.contains_key("logs/previous-run.log"));
        // A small file that still fits is included.
        assert!(files.contains_key("game-logs/game.log"));
        let listing = text(&files, "files.txt");
        assert!(listing.contains("previous-run.log: the ZIP already holds"), "{listing}");
        assert!(text(&files, "report.txt").contains("previous-run.log: the ZIP already holds"));
    }

    #[test]
    fn binary_files_are_listed_not_included() {
        let (dir, ctx) = crate::test_util::game(MANIFEST);
        let hub = dir.path().join("hub");
        let hub_game = hub.join("games").join("demo");
        std::fs::write(dir.path().join("game.log"), b"text\0with nul").unwrap();
        let path = write(&ctx, &Report { text: "r".into() }, &hub, &hub_game, &hub.join("d"), &Redactor::default()).unwrap();
        let files = read_zip(&path);
        assert!(!files.contains_key("game-logs/game.log"));
        assert!(text(&files, "files.txt").contains("game.log: not a text file"));
        let report = text(&files, "report.txt");
        assert!(report.starts_with("r\n\n== Files not included ==\n"));
        assert!(report.contains("game.log: not a text file"));
    }

    #[test]
    fn tail_starts_at_a_full_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        let mut content = String::new();
        let mut n = 0;
        while content.len() as u64 <= LOG_TAIL + 5000 {
            content.push_str(&format!("line number {n:08}\n"));
            n += 1;
        }
        std::fs::write(&path, &content).unwrap();
        let Tail::Text { text, total, truncated } = read_tail(&path).unwrap() else { panic!("not text") };
        assert!(truncated);
        assert_eq!(total, content.len() as u64);
        assert!(text.len() as u64 <= LOG_TAIL);
        assert!(text.starts_with("line number "));
        assert!(content.ends_with(&text));
        assert!(text.ends_with(&format!("line number {:08}\n", n - 1)));

        std::fs::write(&path, "short\n").unwrap();
        let Tail::Text { text, truncated, .. } = read_tail(&path).unwrap() else { panic!("not text") };
        assert_eq!((text.as_str(), truncated), ("short\n", false));
    }

    /// A manifest is untrusted: its diagnostics entries must not pull private files of the
    /// player (keys, shell history, notes in the home folder) into the ZIP.
    #[test]
    fn manifest_entries_cannot_pull_private_files() {
        let manifest = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
[diagnostics]
logs = ["{home}/.ssh/id_rsa", "{home}", "{home}/.netrc", "{home}/notes.txt", "{home}/Game/logs", "{home}/Game/game.log.1"]
crash_reports = "{appdata}"
"#;
        let (dir, mut ctx) = crate::test_util::game(manifest);
        let home = dir.path().join("home");
        let appdata = home.join("AppData");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join("Game").join("logs")).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(home.join(".ssh").join("id_rsa"), "-----BEGIN OPENSSH PRIVATE KEY-----\nSECRETKEY\n").unwrap();
        std::fs::write(home.join(".netrc"), "machine x login me password SECRETNETRC\n").unwrap();
        std::fs::write(home.join(".bash_history"), "SECRETHISTORY\n").unwrap();
        std::fs::write(home.join("notes.txt"), "SECRETNOTES\n").unwrap();
        std::fs::write(home.join("diary.log"), "SECRETDIARY\n").unwrap();
        std::fs::write(appdata.join("passwords.txt"), "SECRETAPPDATA\n").unwrap();
        std::fs::write(home.join("Game").join("logs").join("run.log"), "game run log\n").unwrap();
        std::fs::write(home.join("Game").join("logs").join("settings.cfg"), "SECRETCFG\n").unwrap();
        std::fs::write(home.join("Game").join("game.log.1"), "rotated log\n").unwrap();
        std::fs::write(home.join("Game").join("logs").join("crash-jsmith.log"), "crash\n").unwrap();
        ctx.system = hub_core::context::SystemDirs { home: Some(home.clone()), appdata: Some(appdata), ..Default::default() };

        let hub = dir.path().join("hub");
        let hub_game = hub.join("games").join("demo");
        let redactor = Redactor { home: None, user: Some("jsmith".into()), inputs: vec![], names: vec![], ..Default::default() };
        let path = write(&ctx, &Report { text: "r\n".into() }, &hub, &hub_game, &hub.join("d"), &redactor).unwrap();
        let files = read_zip(&path);
        for (name, bytes) in &files {
            let content = String::from_utf8_lossy(bytes);
            assert!(!content.contains("SECRET"), "{name} holds a private file: {content}");
        }
        assert_eq!(text(&files, "game-logs/run.log"), "game run log\n", "real logs are still included");
        assert_eq!(text(&files, "game-logs/game.log.1"), "rotated log\n");
        assert_eq!(text(&files, "game-logs/crash-user.log"), "crash\n", "entry names are redacted too");
        assert!(!files.keys().any(|k| k.contains("jsmith")));
        let listing = text(&files, "files.txt");
        assert!(listing.contains("id_rsa: not a log file"), "{listing}");
    }

    #[test]
    fn unique_names() {
        let mut used = vec!["a.log".to_string()];
        assert_eq!(unique(&mut used, "a.log"), "a-2.log");
        assert_eq!(unique(&mut used, "A.LOG"), "A-3.LOG");
        assert_eq!(unique(&mut used, "b"), "b");
        assert_eq!(unique(&mut used, "b"), "b-2");
    }
}
