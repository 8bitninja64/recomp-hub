//! Check -> update -> rollback against a local HTTP server that plays GitHub, with release
//! packages built from the test-game fixture. No internet and no game data are involved.
//!
//! The game folder is compared as a whole (relative path -> SHA-256, folders included,
//! `.recomp-hub/` left out) before and after every refused update, so "nothing changed" is
//! checked on disk, not assumed.

use hub_core::GameContext;
use hub_update::{CheckResult, GitHub, InstallRecord, Stage, UpdateError};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

const EXE: &str = if cfg!(windows) { "TestGame.exe" } else { "TestGame" };
const REPOSITORY: &str = "owner/game";
/// The player's settings: CRLF and an inline comment, so a byte-for-byte compare means something.
const PLAYER_SETTINGS: &[u8] = b"[video]\r\nwidth = 3840 ; my monitor\r\n[audio]\r\nvolume = 7\r\n";
const PLAYER_MOD: &[u8] = b"[mod]\nenabled = true\n";
const PLAYER_SAVE: &[u8] = b"slot 1: chapter 4";

// ---- a local stand-in for GitHub -------------------------------------------------------------

/// Serves fixed bodies by path (query ignored) over plain HTTP on 127.0.0.1; 404 otherwise.
/// Every request path is recorded.
struct Server {
    port: u16,
    routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let (r, s) = (routes.clone(), seen.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (r, s) = (r.clone(), s.clone());
                std::thread::spawn(move || serve(stream, &r, &s));
            }
        });
        Server { port, routes, seen }
    }

    fn set(&self, path: &str, body: Vec<u8>) {
        self.routes.lock().unwrap().insert(path.to_string(), body);
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn downloads_requested(&self) -> usize {
        self.seen.lock().unwrap().iter().filter(|p| p.starts_with("/dl/")).count()
    }
}

fn serve(mut stream: TcpStream, routes: &Mutex<HashMap<String, Vec<u8>>>, seen: &Mutex<Vec<String>>) {
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&buf[..n]),
        }
        if request.len() > 64 * 1024 {
            return;
        }
    }
    let text = String::from_utf8_lossy(&request);
    let target = text.lines().next().and_then(|l| l.split(' ').nth(1)).unwrap_or("/");
    let path = target.split('?').next().unwrap_or("/").to_string();
    seen.lock().unwrap().push(path.clone());
    let body = routes.lock().unwrap().get(&path).cloned();
    let (status, body) = match body {
        Some(b) => ("200 OK", b),
        None => ("404 Not Found", b"not found".to_vec()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

/// What a release says about an asset's checksum.
#[derive(Clone, Copy)]
enum Sum {
    Right,
    Wrong,
    Missing,
}

struct Rel {
    tag: &'static str,
    prerelease: bool,
    assets: Vec<(String, Vec<u8>, Sum)>,
}

/// Publishes `releases` (newest first, as GitHub lists them) and their files.
fn publish(server: &Server, releases: &[Rel]) {
    let mut list = Vec::new();
    for rel in releases {
        let mut assets = Vec::new();
        for (name, body, sum) in &rel.assets {
            let path = format!("/dl/{}/{name}", rel.tag);
            server.set(&path, body.clone());
            let digest = match sum {
                Sum::Right => serde_json::Value::String(format!("sha256:{}", sha(body))),
                Sum::Wrong => serde_json::Value::String(format!("sha256:{}", sha(b"something else"))),
                Sum::Missing => serde_json::Value::Null,
            };
            assets.push(serde_json::json!({
                "name": name,
                "size": body.len(),
                "browser_download_url": server.url(&path),
                "digest": digest,
            }));
        }
        list.push(serde_json::json!({
            "tag_name": rel.tag,
            "name": format!("Test Game {}", rel.tag),
            "prerelease": rel.prerelease,
            "draft": false,
            "published_at": "2026-12-01T10:00:00Z",
            "body": "Fixes things.",
            "html_url": server.url(&format!("/releases/{}", rel.tag)),
            "assets": assets,
        }));
    }
    server.set(&format!("/repos/{REPOSITORY}/releases"), serde_json::to_vec(&list).unwrap());
}

// ---- release packages ------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Kind {
    Zip,
    TarGz,
    TarXz,
}

impl Kind {
    fn asset_name(self) -> String {
        let system = if cfg!(windows) { "windows" } else { "linux" };
        let ext = match self {
            Kind::Zip => "zip",
            Kind::TarGz => "tar.gz",
            Kind::TarXz => "tar.xz",
        };
        format!("TestGame-{system}.{ext}")
    }
}

/// The archive this system's default manifest names first.
fn native_kind() -> Kind {
    if cfg!(windows) { Kind::Zip } else { Kind::TarXz }
}

type Files = Vec<(String, Vec<u8>, u32)>;

/// The files of a release whose program reports `version`.
fn release_files(version: &str) -> Files {
    let exe = std::fs::read(env!("CARGO_BIN_EXE_test-game")).unwrap();
    vec![
        (EXE.to_string(), exe, 0o755),
        ("version.txt".into(), format!("{version}\n").into_bytes(), 0o644),
        // Defaults shipped with the release: the player's own copies must win.
        ("TestGame.ini".into(), b"[video]\nwidth = 1280\n".to_vec(), 0o644),
        ("mods/README.txt".into(), b"Put mods here.".to_vec(), 0o644),
        ("content/pack.bin".into(), format!("pack of {version}").into_bytes(), 0o644),
        ("extra/new.bin".into(), b"added by the update".to_vec(), 0o644),
        // A release may ship a manifest of its own; it is never installed over the player's.
        ("recomp-hub.toml".into(), b"not the manifest in use".to_vec(), 0o644),
    ]
}

/// Builds an archive of `files`, inside a top folder when `top` is given.
fn package(kind: Kind, files: &[(String, Vec<u8>, u32)], top: Option<&str>) -> Vec<u8> {
    let named = |n: &str| match top {
        Some(t) => format!("{t}/{n}"),
        None => n.to_string(),
    };
    match kind {
        Kind::Zip => {
            use zip::write::SimpleFileOptions;
            let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (name, data, mode) in files {
                let opts = SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .system(zip::System::Unix)
                    .unix_permissions(*mode);
                w.start_file(named(name), opts).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap().into_inner()
        }
        Kind::TarGz | Kind::TarXz => {
            let mut b = tar::Builder::new(Vec::new());
            for (name, data, mode) in files {
                // The name is written raw: the tar crate itself refuses "..", and the updater
                // must be tested against packages that contain it.
                let name = named(name);
                let mut h = tar::Header::new_gnu();
                h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
                h.set_size(data.len() as u64);
                h.set_mode(*mode);
                h.set_entry_type(tar::EntryType::Regular);
                h.set_cksum();
                b.append(&h, &data[..]).unwrap();
            }
            let tar = b.into_inner().unwrap();
            if let Kind::TarGz = kind {
                let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(&tar).unwrap();
                e.finish().unwrap()
            } else {
                let mut out = Vec::new();
                lzma_rs::xz_compress(&mut &tar[..], &mut out).unwrap();
                out
            }
        }
    }
}

fn native_package(version: &str) -> (String, Vec<u8>) {
    let kind = native_kind();
    (kind.asset_name(), package(kind, &release_files(version), Some("TestGame")))
}

// ---- the installed game ----------------------------------------------------------------------

fn manifest(channels: &str, windows: &[String], linux: &[String]) -> String {
    let list = |names: &[String]| names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ");
    format!(
        r#"
schema = 1
[game]
id = "test-game"
name = "Test Game"
[launch.windows]
program = ["TestGame.exe"]
[launch.linux]
program = ["TestGame"]
[paths]
config = "TestGame.ini"
mods = "mods"
[updates]
provider = "github"
repository = "{REPOSITORY}"
channels = [{channels}]
preserve = ["TestGame.ini", "mods"]
version_args = ["--version"]
[updates.assets]
windows = [{}]
linux = [{}]
[features]
updates = true
"#,
        list(windows),
        list(linux),
    )
}

fn default_manifest() -> String {
    manifest(
        "\"stable\"",
        &[Kind::Zip.asset_name()],
        &[Kind::TarXz.asset_name(), Kind::TarGz.asset_name()],
    )
}

/// A manifest whose asset list for this system names only `kind`'s file.
fn manifest_for(kind: Kind) -> String {
    let only = [kind.asset_name()];
    if cfg!(windows) {
        manifest("\"stable\"", &only, &[Kind::TarXz.asset_name()])
    } else {
        manifest("\"stable\"", &[Kind::Zip.asset_name()], &only)
    }
}

struct Game {
    _dir: tempfile::TempDir,
    root: PathBuf,
    ctx: GameContext,
    work: PathBuf,
}

/// Version 1.0.0 as the player has it: program, its files, settings, a mod and a save.
fn installed_game(manifest: &str) -> Game {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let game = root.join("game");
    let write = |rel: &str, data: &[u8]| {
        let path = game.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    std::fs::create_dir_all(&game).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_test-game"), game.join(EXE)).unwrap();
    write("version.txt", b"1.0.0\n");
    write("content/pack.bin", b"pack of 1.0.0");
    write("TestGame.ini", PLAYER_SETTINGS);
    write("mods/mymod/mod.ini", PLAYER_MOD);
    write("saves/slot1.sav", PLAYER_SAVE);
    write("recomp-hub.toml", manifest.as_bytes());
    let ctx = GameContext::load(&game).unwrap();
    let work = root.join("hub").join("games").join("test-game").join("downloads");
    Game { _dir: dir, root, ctx, work }
}

/// Relative path -> SHA-256 of every file (folders as `<path>/` -> ""), without `.recomp-hub/`.
fn snapshot(game_dir: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            if prefix.is_empty() && name == ".recomp-hub" {
                continue;
            }
            let rel = format!("{prefix}{name}");
            if entry.file_type().unwrap().is_dir() {
                out.insert(format!("{rel}/"), String::new());
                walk(&entry.path(), &format!("{rel}/"), out);
            } else {
                out.insert(rel, sha(&std::fs::read(entry.path()).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(game_dir, "", &mut out);
    out
}

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn installed(ctx: &GameContext) -> String {
    hub_update::installed_version(ctx).expect("the game reports its version")
}

fn check(game: &Game, server: &Server, experimental: bool) -> CheckResult {
    let github = GitHub::for_test(server.port);
    let current = installed(&game.ctx);
    hub_update::check(&game.ctx, &github, Some(&current), experimental).unwrap()
}

fn candidate(game: &Game, server: &Server) -> hub_update::Candidate {
    match check(game, server, false) {
        CheckResult::Available(c) => c,
        other => panic!("expected an update, got {other:?}"),
    }
}

fn update(game: &Game, server: &Server, stages: &mut Vec<Stage>) -> Result<InstallRecord, UpdateError> {
    let github = GitHub::for_test(server.port);
    let c = candidate(game, server);
    hub_update::update(&game.ctx, &github, &c, &game.work, &mut |s| stages.push(s), &AtomicBool::new(false))
}

/// The update must fail, and must leave the game folder exactly as it was.
fn refused(game: &Game, server: &Server) -> UpdateError {
    let before = snapshot(&game.ctx.game_dir);
    let error = update(game, server, &mut Vec::new()).expect_err("the update must be refused");
    assert_eq!(snapshot(&game.ctx.game_dir), before, "the game folder changed after: {error}");
    assert!(hub_update::version::same(&installed(&game.ctx), "1.0.0"));
    assert!(hub_update::InstallRecord::load(&game.ctx.game_dir).is_none());
    error
}

fn stable(tag: &'static str, assets: Vec<(String, Vec<u8>, Sum)>) -> Rel {
    Rel { tag, prerelease: false, assets }
}

// ---- tests -----------------------------------------------------------------------------------

#[test]
fn check_finds_the_newer_release() {
    let game = installed_game(&default_manifest());
    let server = Server::start();
    let (name, body) = native_package("1.1.0");
    publish(&server, &[stable("v1.1.0", vec![(name.clone(), body, Sum::Right)]), stable("v1.0.0", vec![])]);

    assert!(hub_update::version::same(&installed(&game.ctx), "1.0.0"));
    let c = candidate(&game, &server);
    assert_eq!(c.release.tag, "v1.1.0");
    assert_eq!(c.asset.name, name);
    assert!(c.archive);
    assert!(c.asset.sha256.is_some());

    // Already on the newest version.
    let github = GitHub::for_test(server.port);
    let up_to_date = hub_update::check(&game.ctx, &github, Some("1.1.0"), false).unwrap();
    assert!(matches!(up_to_date, CheckResult::UpToDate { .. }), "{up_to_date:?}");
    // Nothing was downloaded by checking.
    assert_eq!(server.downloads_requested(), 0);
}

#[test]
fn update_installs_keeps_player_files_and_rolls_back() {
    let game = installed_game(&default_manifest());
    let dir = &game.ctx.game_dir;
    let server = Server::start();
    let (name, body) = native_package("1.1.0");
    publish(&server, &[stable("v1.1.0", vec![(name.clone(), body.clone(), Sum::Right)])]);
    let before = snapshot(dir);

    let mut stages = Vec::new();
    let record = update(&game, &server, &mut stages).unwrap();

    // The new version is in place and reports itself.
    assert!(hub_update::version::same(&installed(&game.ctx), "1.1.0"), "{}", installed(&game.ctx));
    assert_eq!(std::fs::read(dir.join("version.txt")).unwrap(), b"1.1.0\n");
    assert_eq!(std::fs::read(dir.join("content/pack.bin")).unwrap(), b"pack of 1.1.0");
    assert_eq!(std::fs::read(dir.join("extra/new.bin")).unwrap(), b"added by the update");
    for stage in ["Downloading", "Verifying", "Extracting", "Installing", "CheckingVersion"] {
        assert!(stages.iter().any(|s| format!("{s:?}").starts_with(stage)), "no {stage} in {stages:?}");
    }

    // The player's files are untouched, byte for byte.
    assert_eq!(std::fs::read(dir.join("TestGame.ini")).unwrap(), PLAYER_SETTINGS);
    assert_eq!(std::fs::read(dir.join("mods/mymod/mod.ini")).unwrap(), PLAYER_MOD);
    assert!(!dir.join("mods/README.txt").exists(), "preserved folder received package files");
    assert_eq!(std::fs::read(dir.join("saves/slot1.sav")).unwrap(), PLAYER_SAVE);
    assert_eq!(std::fs::read(dir.join("recomp-hub.toml")).unwrap(), default_manifest().as_bytes());

    // The record lists exactly the files placed, and they check out on disk.
    assert_eq!(record.tag, "v1.1.0");
    assert_eq!(record.asset, name);
    assert_eq!(record.asset_sha256, sha(&body));
    let placed: Vec<&str> = record.files.keys().map(String::as_str).collect();
    let mut expected = vec![EXE, "content/pack.bin", "extra/new.bin", "version.txt"];
    expected.sort();
    assert_eq!(placed, expected);
    assert_eq!(InstallRecord::load(dir).as_ref(), Some(&record));
    let files = hub_update::install::check_files(dir, &record, &AtomicBool::new(false));
    assert_eq!(files.checked, record.files.len());
    assert!(files.missing.is_empty() && files.changed.is_empty(), "{files:?}");
    assert!(hub_update::backup_version(dir).is_some());
    // The download was removed after a successful install.
    assert!(!game.work.join("v1.1.0").join(&name).exists());

    // Back to 1.0.0: the program says so, and the folder is exactly as before the update.
    let restored = hub_update::rollback(&game.ctx, &mut |_| {}).unwrap();
    assert!(restored.as_deref().is_some_and(|v| hub_update::version::same(v, "1.0.0")), "{restored:?}");
    assert!(hub_update::version::same(&installed(&game.ctx), "1.0.0"));
    assert_eq!(snapshot(dir), before);
    assert!(InstallRecord::load(dir).is_none());
    assert!(matches!(hub_update::rollback(&game.ctx, &mut |_| {}), Err(UpdateError::NoBackup)));
}

#[test]
fn every_archive_kind_installs() {
    for kind in [Kind::Zip, Kind::TarGz, Kind::TarXz] {
        let game = installed_game(&manifest_for(kind));
        let server = Server::start();
        // One package with a top folder, the others with the files at the root.
        let top = matches!(kind, Kind::TarGz).then_some("TestGame-1.1.0");
        let body = package(kind, &release_files("1.1.0"), top);
        publish(&server, &[stable("v1.1.0", vec![(kind.asset_name(), body, Sum::Right)])]);
        let record = update(&game, &server, &mut Vec::new()).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        assert!(hub_update::version::same(&installed(&game.ctx), "1.1.0"), "{kind:?}");
        let files = hub_update::install::check_files(&game.ctx.game_dir, &record, &AtomicBool::new(false));
        assert!(files.missing.is_empty() && files.changed.is_empty(), "{kind:?}: {files:?}");
        assert_eq!(std::fs::read(game.ctx.game_dir.join("TestGame.ini")).unwrap(), PLAYER_SETTINGS);
    }
}

#[test]
fn wrong_checksum_is_refused() {
    let game = installed_game(&default_manifest());
    let server = Server::start();
    let (name, body) = native_package("1.1.0");
    publish(&server, &[stable("v1.1.0", vec![(name, body, Sum::Wrong)])]);
    let error = refused(&game, &server);
    assert!(matches!(error, UpdateError::Integrity(_)), "{error:?}");
}

#[test]
fn missing_checksum_is_refused_before_downloading() {
    let game = installed_game(&default_manifest());
    let server = Server::start();
    let (name, body) = native_package("1.1.0");
    publish(&server, &[stable("v1.1.0", vec![(name, body, Sum::Missing)])]);
    let c = candidate(&game, &server);
    assert!(c.asset.sha256.is_none());
    let error = refused(&game, &server);
    assert!(matches!(error, UpdateError::NoChecksum(_)), "{error:?}");
    assert_eq!(server.downloads_requested(), 0);
}

#[test]
fn archive_leaving_its_folder_is_refused() {
    let game = installed_game(&default_manifest());
    let server = Server::start();
    let mut files = release_files("1.1.0");
    files.push(("../escaped.txt".into(), b"outside".to_vec(), 0o644));
    let kind = native_kind();
    publish(&server, &[stable("v1.1.0", vec![(kind.asset_name(), package(kind, &files, None), Sum::Right)])]);
    let error = refused(&game, &server);
    assert!(matches!(error, UpdateError::Archive(_)), "{error:?}");
    assert!(!game.root.join("escaped.txt").exists());
    assert!(!game.ctx.game_dir.join(".recomp-hub").join("escaped.txt").exists());
}

#[test]
fn experimental_channel_offers_pre_releases_only_when_chosen() {
    let releases = |server: &Server| {
        let (name, beta) = native_package("1.2.0-beta.1");
        let (_, final_) = native_package("1.1.0");
        publish(
            server,
            &[
                Rel { tag: "v1.2.0-beta.1", prerelease: true, assets: vec![(name.clone(), beta, Sum::Right)] },
                stable("v1.1.0", vec![(name, final_, Sum::Right)]),
            ],
        );
    };
    let tag = |result: CheckResult| match result {
        CheckResult::Available(c) => c.release.tag,
        other => panic!("expected an update, got {other:?}"),
    };

    let both = [Kind::Zip.asset_name()];
    let linux = [Kind::TarXz.asset_name(), Kind::TarGz.asset_name()];
    let game = installed_game(&manifest("\"stable\", \"experimental\"", &both, &linux));
    let server = Server::start();
    releases(&server);
    assert_eq!(tag(check(&game, &server, false)), "v1.1.0");
    assert_eq!(tag(check(&game, &server, true)), "v1.2.0-beta.1");

    // A manifest without the experimental channel never offers a pre-release.
    let game = installed_game(&default_manifest());
    let server = Server::start();
    releases(&server);
    assert_eq!(tag(check(&game, &server, true)), "v1.1.0");
}

#[test]
fn program_reporting_another_version_is_refused() {
    let game = installed_game(&default_manifest());
    let server = Server::start();
    // Tagged 1.1.0, but the program inside says 9.9.9.
    let (name, body) = native_package("9.9.9");
    publish(&server, &[stable("v1.1.0", vec![(name, body, Sum::Right)])]);
    let error = refused(&game, &server);
    match &error {
        UpdateError::VersionMismatch { expected, found } => {
            assert!(hub_update::version::same(expected, "1.1.0"), "{expected}");
            assert!(found.contains("9.9.9"), "{found}");
        }
        other => panic!("expected VersionMismatch, got {other:?}"),
    }
}

/// Two preparation steps: "content" covers a file the update changes, "settings" one it keeps.
fn manifest_with_steps() -> String {
    default_manifest()
        + r#"
[prepare]
label = "Preparing"
[[prepare.steps]]
id = "content"
label = "Game content"
args = ["--prepare", "--step=content"]
done = ["{data}/step-content.ready"]
stamp = ["{game_dir}/content/pack.bin"]
[[prepare.steps]]
id = "settings"
label = "Settings"
args = ["--prepare", "--step=settings"]
done = ["{data}/step-settings.ready"]
stamp = ["{game_dir}/TestGame.ini"]
"#
}

#[test]
fn after_an_update_only_changed_steps_run_and_the_backup_waits_for_them() {
    use hub_core::{prepare, GameState};
    let mut game = installed_game(&manifest_with_steps());
    game.ctx.manifest.launch.env.insert("TEST_GAME_STEPS".into(), "1".into());
    let dir = game.ctx.game_dir.clone();
    let steps_run = || std::fs::read_to_string(dir.join("user").join("steps-run.txt")).unwrap_or_default();
    let prepare_now = |state: &mut GameState| {
        let log = game.root.join("prepare.log");
        prepare::run(&game.ctx, &Default::default(), &mut state.prepare_stamps, &log, &mut |_| {}, &AtomicBool::new(false))
    };
    let mut state = GameState::default();
    prepare_now(&mut state).unwrap();
    assert_eq!(steps_run(), "content\nsettings\n");
    assert!(prepare::steps_to_redo(&game.ctx, &state).is_empty());

    let server = Server::start();
    let (name, body) = native_package("1.1.0");
    publish(&server, &[stable("v1.1.0", vec![(name, body, Sum::Right)])]);
    update(&game, &server, &mut Vec::new()).unwrap();

    // The program was replaced, so both steps look changed; the backup holds 1.0.0, and another
    // update has to wait.
    assert_eq!(prepare::steps_to_redo(&game.ctx, &state), ["Game content", "Settings"]);
    assert!(!prepare::is_prepared(&game.ctx, &state));
    let backup = hub_update::backup_version(&dir);
    assert!(backup.as_deref().is_some_and(|v| hub_update::version::same(v, "1.0.0")), "{backup:?}");
    assert_eq!(hub_update::prepare_first(Some("1.1.0"), false, backup.as_deref()), Some("1.1.0"));

    // Preparing runs only the step whose file the update really changed (the program is the
    // same build in both versions here).
    prepare_now(&mut state).unwrap();
    assert_eq!(steps_run(), "content\nsettings\ncontent\n");
    assert!(prepare::is_prepared(&game.ctx, &state));
    assert_eq!(hub_update::prepare_first(Some("1.1.0"), true, backup.as_deref()), None);

    // The backup was kept all along: returning to 1.0.0 still works, and its content needs
    // preparing again.
    hub_update::rollback(&game.ctx, &mut |_| {}).unwrap();
    assert!(hub_update::version::same(&installed(&game.ctx), "1.0.0"));
    assert_eq!(prepare::steps_to_redo(&game.ctx, &state), ["Game content", "Settings"]);
    prepare_now(&mut state).unwrap();
    assert_eq!(steps_run(), "content\nsettings\ncontent\ncontent\n");
}

// ---- optional components ---------------------------------------------------------------------

/// Publishes `files` as a zip at `/dl/components/<name>` and points the game's only component at
/// it (the manifest names a github.com address; the test server stands in for it).
fn offer_component(game: &mut Game, server: &Server, name: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let files: Files = files.iter().map(|(n, d)| (n.to_string(), d.to_vec(), 0o644)).collect();
    let body = if name.ends_with(".zip") { package(Kind::Zip, &files, None) } else { files[0].1.clone() };
    point_component(game, server, name, &body);
    body
}

fn point_component(game: &mut Game, server: &Server, name: &str, body: &[u8]) {
    let path = format!("/dl/components/{name}");
    server.set(&path, body.to_vec());
    let c = &mut game.ctx.manifest.components[0];
    c.url = server.url(&path);
    c.size = body.len() as u64;
    c.sha256 = sha(body);
}

fn component_manifest(license: &str) -> String {
    format!(
        r#"{}
[[components]]
id = "hd"
label = "HD pack"
url = "https://github.com/owner/pack/releases/download/v1/hd.zip"
size = 1
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
folder = "{{game_dir}}/addons/hd"
license = "{license}"
"#,
        default_manifest()
    )
}

fn install_component(game: &Game, server: &Server, record: Option<&hub_core::state::ComponentRecord>) -> Result<hub_core::state::ComponentRecord, UpdateError> {
    let c = game.ctx.manifest.components[0].clone();
    hub_update::components::install(&game.ctx, &GitHub::for_test(server.port), &c, record, &game.work, &mut |_, _| {}, &AtomicBool::new(false))
}

#[test]
fn components_install_update_repair_and_remove_only_their_own_files() {
    use hub_update::components::{self, Status};
    let mut game = installed_game(&component_manifest("LICENSE.txt"));
    let server = Server::start();
    let dir = game.ctx.game_dir.join("addons").join("hd");
    let status = |game: &Game, r: Option<&hub_core::state::ComponentRecord>| components::status(&game.ctx, &game.ctx.manifest.components[0], r);
    offer_component(&mut game, &server, "hd.zip", &[("LICENSE.txt", b"MIT"), ("textures/a.dds", b"texture a"), ("textures/b.dds", b"texture b")]);
    assert_eq!(status(&game, None), Status::NotInstalled);

    // Install: the files and the licence are in place, recorded with their hashes.
    let record = install_component(&game, &server, None).unwrap();
    assert_eq!(std::fs::read(dir.join("textures/a.dds")).unwrap(), b"texture a");
    assert_eq!(record.files.keys().collect::<Vec<_>>(), ["LICENSE.txt", "textures/a.dds", "textures/b.dds"]);
    assert_eq!(record.files["textures/b.dds"].sha256, sha(b"texture b"));
    assert_eq!(status(&game, Some(&record)), Status::Installed);
    assert!(components::check(&game.ctx, &game.ctx.manifest.components[0], &record).unwrap().is_empty());
    assert!(!game.work.join("components/hd/hd.zip").exists(), "the download is removed once placed");
    let leftovers: Vec<_> = std::fs::read_dir(dir.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(leftovers, ["hd"], "no staging folders are left");

    // Damaged: the quick look sees a size change; the full check sees a same-size change; the
    // repair (an install over its own files) puts both right.
    std::fs::write(dir.join("textures/a.dds"), b"texture A").unwrap();
    assert_eq!(status(&game, Some(&record)), Status::Installed, "same size: only the full check sees it");
    std::fs::write(dir.join("textures/b.dds"), b"broken").unwrap();
    assert!(matches!(status(&game, Some(&record)), Status::Damaged(_)));
    let c = game.ctx.manifest.components[0].clone();
    assert_eq!(components::check(&game.ctx, &c, &record).unwrap(), ["textures/a.dds", "textures/b.dds"]);
    let record = install_component(&game, &server, Some(&record)).unwrap();
    assert!(components::check(&game.ctx, &c, &record).unwrap().is_empty());

    // A download that does not match its pin changes nothing.
    let before = snapshot(&game.ctx.game_dir);
    let good = game.ctx.manifest.components[0].clone();
    game.ctx.manifest.components[0].sha256 = sha(b"another file");
    assert!(matches!(install_component(&game, &server, Some(&record)), Err(UpdateError::Integrity(_))));
    game.ctx.manifest.components[0] = good;
    // Nor one without its licence file.
    offer_component(&mut game, &server, "nolicence.zip", &[("textures/a.dds", b"new a")]);
    let error = install_component(&game, &server, Some(&record)).unwrap_err();
    assert!(error.to_string().contains("licence"), "{error}");
    assert_eq!(snapshot(&game.ctx.game_dir), before);

    // An update: the manifest pins another download; the folder holds exactly the new files.
    offer_component(&mut game, &server, "hd2.zip", &[("LICENSE.txt", b"MIT"), ("textures/a.dds", b"texture a, v2")]);
    assert_eq!(status(&game, Some(&record)), Status::UpdateAvailable);
    let record = install_component(&game, &server, Some(&record)).unwrap();
    assert_eq!(std::fs::read(dir.join("textures/a.dds")).unwrap(), b"texture a, v2");
    assert!(!dir.join("textures/b.dds").exists());
    assert_eq!(status(&game, Some(&record)), Status::Installed);

    // A file the player put there: no install over it, and Remove leaves it (and a placed file
    // the player changed) alone.
    std::fs::write(dir.join("textures/mine.dds"), b"the player's").unwrap();
    let before = snapshot(&game.ctx.game_dir);
    let error = install_component(&game, &server, Some(&record)).unwrap_err();
    assert!(error.to_string().contains("textures/mine.dds"), "{error}");
    assert_eq!(snapshot(&game.ctx.game_dir), before);
    std::fs::write(dir.join("LICENSE.txt"), b"MIT, with my notes").unwrap();
    let kept = components::remove(&game.ctx, &c, &record).unwrap();
    assert_eq!(kept, ["LICENSE.txt", "textures/mine.dds"]);
    assert!(!dir.join("textures/a.dds").exists());
    assert_eq!(std::fs::read(dir.join("textures/mine.dds")).unwrap(), b"the player's");
    // Without a record, a folder with files is not Recomp Hub's to touch.
    assert!(matches!(status(&game, None), Status::Blocked(_)));
    assert!(install_component(&game, &server, None).is_err());
    std::fs::remove_dir_all(&dir).unwrap();

    // A plain file is placed under its own name.
    game.ctx.manifest.components[0].license = "hd.bin".into();
    offer_component(&mut game, &server, "hd.bin", &[("hd.bin", b"one file")]);
    let record = install_component(&game, &server, None).unwrap();
    assert_eq!(std::fs::read(dir.join("hd.bin")).unwrap(), b"one file");
    let kept = components::remove(&game.ctx, &c, &record).unwrap();
    assert!(kept.is_empty());
    assert!(!dir.exists(), "an empty component folder is removed");
}

#[test]
fn an_interrupted_component_swap_is_put_right() {
    use hub_update::components::{self, Status};
    let mut game = installed_game(&component_manifest("LICENSE.txt"));
    let server = Server::start();
    offer_component(&mut game, &server, "hd.zip", &[("LICENSE.txt", b"MIT"), ("a.dds", b"a")]);
    let record = install_component(&game, &server, None).unwrap();
    let c = game.ctx.manifest.components[0].clone();
    let dir = game.ctx.game_dir.join("addons").join("hd");
    let old = game.ctx.game_dir.join("addons").join(".hd.recomp-hub-old");
    let new = game.ctx.game_dir.join("addons").join(".hd.recomp-hub-new");

    // Crash after the old folder was moved aside, before the new one was in place.
    std::fs::rename(&dir, &old).unwrap();
    std::fs::create_dir(&new).unwrap();
    assert!(matches!(components::status(&game.ctx, &c, Some(&record)), Status::Damaged(_)));
    components::recover(&game.ctx, &c).unwrap();
    assert_eq!(std::fs::read(dir.join("a.dds")).unwrap(), b"a");
    assert!(!old.exists() && !new.exists());
    assert_eq!(components::status(&game.ctx, &c, Some(&record)), Status::Installed);

    // Crash after the new folder was in place, before the old one was removed.
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("a.dds"), b"old a").unwrap();
    components::recover(&game.ctx, &c).unwrap();
    assert!(!old.exists());
    assert_eq!(std::fs::read(dir.join("a.dds")).unwrap(), b"a");
}

#[test]
fn a_component_folder_that_leads_out_of_the_game_is_refused() {
    let game = installed_game(&component_manifest("LICENSE.txt"));
    let outside = game.root.join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let addons = game.ctx.game_dir.join("addons");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &addons).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(&outside, &addons).is_err() {
        // Creating links needs developer mode or administrator rights on Windows.
        eprintln!("skipped: this account cannot create folder links");
        return;
    }
    let c = &game.ctx.manifest.components[0];
    assert!(hub_update::components::folder(&game.ctx, c).is_err());
    assert!(matches!(hub_update::components::status(&game.ctx, c, None), hub_update::components::Status::Blocked(_)));
}
