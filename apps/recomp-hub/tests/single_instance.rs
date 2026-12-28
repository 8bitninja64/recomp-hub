//! Two processes for one game (docs/PHASE5_DESIGN.md section 7). No window is opened:
//! `RECOMP_HUB_NO_DIALOG=1` makes a refused second process print its message and exit with
//! code 2.
//!
//! - `second_process_for_the_same_game_says_so_and_exits`: the lock is held by this test
//!   (standing in for the first Recomp Hub); the second `recomp-hub --game` starts nothing.
//! - `two_real_hubs_with_direct_launch`: two real Recomp Hub processes. The first one directly
//!   launches the game and holds the lock while the game runs; a second one for the same game is
//!   refused and starts no game; a Recomp Hub for another game is not blocked; once the first
//!   one has exited, the same game can be opened again.
//!
//! - `an_update_cut_off_while_replacing_the_manifest_is_undone`: the game opens although its
//!   manifest is missing, because the update is undone before Recomp Hub looks for it.
//!
//! The "game" is this test binary itself, run with the filter `game_stand_in` (see that test).

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

const MANIFEST: &str = r#"
schema = 1
[game]
id = "single-instance-test"
name = "Single Instance Test"
[launch]
supports_direct_launch = true
[launch.windows]
program = ["Game.exe"]
[launch.linux]
program = ["game"]
"#;

/// Runs a Recomp Hub for `game` with its data folder under `data` (APPDATA on Windows,
/// XDG_DATA_HOME on Linux).
fn hub(game: &Path, data: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_recomp-hub"));
    cmd.arg("--game")
        .arg(game)
        .env("RECOMP_HUB_NO_DIALOG", "1")
        .env("APPDATA", data)
        .env("XDG_DATA_HOME", data);
    cmd
}

fn second_hub(game: &Path, data: &Path) -> std::process::Output {
    hub(game, data).output().expect("recomp-hub runs")
}

#[test]
fn second_process_for_the_same_game_says_so_and_exits() {
    let tmp = tempfile::tempdir().unwrap();
    let game = tmp.path().join("game");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(game.join("recomp-hub.toml"), MANIFEST).unwrap();
    let hub_dir = data.join("RecompHub");

    // The first Recomp Hub (this test) holds the game's lock.
    let lock = hub_core::instance::acquire(&hub_dir, "single-instance-test").expect("first lock");

    let out = second_hub(&game, &data);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "exit code; stderr: {stderr}");
    assert!(stderr.contains("Recomp Hub is already open for Single Instance Test"), "stderr: {stderr}");
    // It started nothing: the game's state was never written (direct launch included).
    let state = hub_core::state::game_state_path(&hub_dir, "single-instance-test");
    assert!(!state.exists(), "{} was written by the second process", state.display());
    // Its log says why.
    let log = std::fs::read_to_string(hub_dir.join("recomp-hub.log")).unwrap_or_default();
    assert!(log.contains("already open"), "log: {log}");

    // Once the first one is gone, the lock is free again. (On Unix a process another test
    // thread is starting holds copies of this process's descriptors, and the flock, until its
    // exec; so the lock may stay taken for a moment after the drop.)
    drop(lock);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match hub_core::instance::acquire(&hub_dir, "single-instance-test") {
            Ok(_) => break,
            Err(hub_core::InstanceError::AlreadyOpen) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => panic!("lock after the first one closed: {e}"),
        }
    }
}

// ------------------------------------------------------------------ two real Recomp Hubs

/// Set (by the manifest's `[launch] env`) only when this binary runs as a game.
const STAND_IN_ENV: &str = "RECOMP_HUB_TEST_STAND_IN";
/// Written next to the stand-in game when it starts (one line per start).
const STARTED: &str = "started.txt";
/// The stand-in game ends when this file exists next to it.
const RELEASE: &str = "release";

/// The game Recomp Hub launches in `two_real_hubs_with_direct_launch`: this test binary, run as
/// `<game folder>/Game.exe game_stand_in --exact`. As an ordinary test (variable not set) it
/// does nothing.
#[test]
fn game_stand_in() {
    if std::env::var(STAND_IN_ENV).as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let mut started = std::fs::read_to_string(dir.join(STARTED)).unwrap_or_default();
    started.push_str("started\n");
    std::fs::write(dir.join(STARTED), started).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while !dir.join(RELEASE).exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A game folder whose program is this test binary, with "Skip the launcher" on.
fn stand_in_game(root: &Path, folder: &str, id: &str, name: &str, hub_dir: &Path) -> PathBuf {
    let game = root.join(folder);
    std::fs::create_dir_all(&game).unwrap();
    let program = if cfg!(windows) { "Game.exe" } else { "game" };
    // On Unix copied by `cp` in a child process: a file this process held open for writing would
    // be inherited by a process another test thread starts at that moment (until its exec), and
    // running the copy meanwhile fails with ETXTBSY ("Text file busy").
    let (from, to) = (std::env::current_exe().unwrap(), game.join(program));
    if cfg!(unix) {
        assert!(Command::new("cp").arg(&from).arg(&to).status().expect("cp runs").success());
    } else {
        std::fs::copy(&from, &to).unwrap();
    }
    let manifest = format!(
        r#"
schema = 1
[game]
id = "{id}"
name = "{name}"
[launch]
supports_direct_launch = true
args = ["game_stand_in", "--exact", "--nocapture", "--test-threads=1"]
[launch.env]
{STAND_IN_ENV} = "1"
[launch.windows]
program = ["Game.exe"]
[launch.linux]
program = ["game"]
"#
    );
    std::fs::write(game.join("recomp-hub.toml"), manifest).unwrap();
    let state = hub_core::state::GameState { direct_launch: true, setup_complete: true, ..Default::default() };
    hub_core::state::save_json(&hub_core::state::game_state_path(hub_dir, id), &state).unwrap();
    game
}

fn starts(game: &Path) -> usize {
    std::fs::read_to_string(game.join(STARTED)).unwrap_or_default().lines().count()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Ends the stand-in game and the first Recomp Hub even when an assertion fails.
struct Cleanup {
    games: Vec<PathBuf>,
    child: Option<Child>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for game in &self.games {
            let _ = std::fs::write(game.join(RELEASE), b"");
        }
        if let Some(child) = &mut self.child
            && !matches!(child.try_wait(), Ok(Some(_)))
        {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline && !matches!(child.try_wait(), Ok(Some(_))) {
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn two_real_hubs_with_direct_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let hub_dir = data.join("RecompHub");
    let first_game = stand_in_game(tmp.path(), "first", "instance-first", "First Game", &hub_dir);
    let other_game = stand_in_game(tmp.path(), "other", "instance-other", "Other Game", &hub_dir);
    let mut cleanup = Cleanup { games: vec![first_game.clone(), other_game.clone()], child: None };

    // 1. The first Recomp Hub launches its game directly and waits for it (holding the lock).
    cleanup.child = Some(hub(&first_game, &data).spawn().expect("first recomp-hub starts"));
    wait_for("the first game to start", || starts(&first_game) == 1);
    let child = cleanup.child.as_mut().unwrap();
    assert!(child.try_wait().unwrap().is_none(), "the first Recomp Hub waits for its game");

    // 2. A second Recomp Hub for the same game: refused with the message, no second game.
    let out = second_hub(&first_game, &data);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "exit code; stderr: {stderr}");
    assert!(stderr.contains("Recomp Hub is already open for First Game"), "stderr: {stderr}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(starts(&first_game), 1, "the refused Recomp Hub started the game again");

    // 3. Another game is not blocked: its Recomp Hub launches it directly and returns the game's
    //    exit code when it ends.
    std::fs::write(other_game.join(RELEASE), b"").unwrap();
    let out = second_hub(&other_game, &data);
    assert_eq!(out.status.code(), Some(0), "other game; stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(starts(&other_game), 1);

    // 4. The first game ends, so does the first Recomp Hub; its lock is released.
    std::fs::write(first_game.join(RELEASE), b"").unwrap();
    let child = cleanup.child.as_mut().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the first Recomp Hub did not exit after its game ended");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(0));

    // 5. The same game opens again (the release file makes the game end at once).
    let out = second_hub(&first_game, &data);
    assert_eq!(out.status.code(), Some(0), "reopen; stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(starts(&first_game), 2);
    let log = std::fs::read_to_string(hub_dir.join("recomp-hub.log")).unwrap_or_default();
    assert!(log.contains("instance-first is already open"), "log: {log}");
}

/// The game folder as an update leaves it that stopped between moving the old manifest away and
/// placing the new one.
#[test]
fn an_update_cut_off_while_replacing_the_manifest_is_undone() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let hub_dir = data.join("RecompHub");
    let game = stand_in_game(tmp.path(), "cut-off", "cut-off", "Cut Off", &hub_dir);
    let _cleanup = Cleanup { games: vec![game.clone()], child: None };
    std::fs::write(game.join(RELEASE), b"").unwrap();
    let work = game.join(".recomp-hub");
    std::fs::create_dir_all(work.join("backup-next")).unwrap();
    std::fs::rename(game.join("recomp-hub.toml"), work.join("backup-next/recomp-hub.toml")).unwrap();
    std::fs::write(work.join("journal.log"), "mv\trecomp-hub.toml\t.recomp-hub/backup-next/recomp-hub.toml\n").unwrap();
    std::fs::write(
        work.join("journal.json"),
        r#"{"kind":"install","state":"installing","from":"v1","to":"v2","created_unix":0,"locked":true}"#,
    )
    .unwrap();

    let out = second_hub(&game, &data);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(game.join("recomp-hub.toml").is_file());
    assert_eq!(starts(&game), 1);
}

/// What an update asks of a new launcher before it installs it (`--version`), with the real
/// program; a game's program does not pass.
#[test]
fn this_program_is_recognised_as_a_launcher() {
    assert!(hub_update::launcher::starts(Path::new(env!("CARGO_BIN_EXE_recomp-hub"))));
    assert!(!hub_update::launcher::starts(&std::env::current_exe().unwrap()));
}
