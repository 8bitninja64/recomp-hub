//! Setup -> verify -> prepare -> status -> launch, against the test-game fixture in a temporary
//! game folder. No real game data is involved.

use hub_core::launch::{self, Exit};
use hub_core::prepare::{self, Event, PrepareError};
use hub_core::state::{stamp, ChosenInput};
use hub_core::verify::verify_input;
use hub_core::{GameContext, GameState, Status};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const EXE: &str = if cfg!(windows) { "TestGame.exe" } else { "TestGame" };

fn manifest() -> String {
    r#"
schema = 1
[game]
id = "test-game"
name = "Test Game"
[launch]
args = ["{input:game}"]
[launch.windows]
program = ["Missing.exe", "TestGame.exe"]
[launch.linux]
program = ["missing", "TestGame"]
[[inputs]]
id = "game"
label = "Test disc"
kinds = ["file"]
extensions = ["iso"]
[prepare]
args = ["--prepare", "--disc={input:game}"]
label = "Preparing"
done = ["{data}/prepared.ready"]
[features]
first_time_setup = true
"#
    .to_string()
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

fn game_folder() -> (tempfile::TempDir, GameContext) {
    let dir = tempfile::tempdir().unwrap();
    install_program(&dir.path().join(EXE));
    std::fs::write(dir.path().join("recomp-hub.toml"), manifest()).unwrap();
    let ctx = GameContext::load(dir.path()).unwrap();
    (dir, ctx)
}

fn choose(state: &mut GameState, path: &Path) {
    let (size, modified) = stamp(path).unwrap();
    state.inputs.insert("game".into(), ChosenInput { path: path.to_path_buf(), size, modified, recognized: None });
}

fn disc(dir: &Path, content: &[u8]) -> PathBuf {
    let path = dir.join("disc.iso");
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn setup_prepare_and_play() {
    let (dir, mut ctx) = game_folder();
    ctx.manifest.launch.env.insert("TEST_GAME_STEPS".into(), "4".into());
    let mut state = GameState::default();
    assert!(matches!(hub_core::status::check(&ctx, &state), Status::SetupRequired(_)));

    let disc = disc(dir.path(), b"GOOD DISC");
    verify_input(&ctx.manifest.inputs[0], &disc, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    choose(&mut state, &disc);
    // Chosen but not prepared: still not ready.
    assert!(matches!(hub_core::status::check(&ctx, &state), Status::SetupRequired(_)));

    let mut events = Vec::new();
    let log = dir.path().join("prepare.log");
    prepare::run(&ctx, &launch::input_paths(&state), &mut Default::default(), &log, &mut |e| events.push(e), &AtomicBool::new(false)).unwrap();
    let fractions: Vec<f32> = events.iter().filter_map(|e| if let Event::Progress { fraction, .. } = e { Some(*fraction) } else { None }).collect();
    assert_eq!(fractions.first(), Some(&0.0));
    assert_eq!(fractions.last(), Some(&1.0));
    assert!(events.iter().any(|e| matches!(e, Event::Line(l) if l == "detail line 2")));
    assert!(std::fs::read_to_string(&log).unwrap().contains("progress 1 Ready to play"));
    assert_eq!(hub_core::status::check(&ctx, &state), Status::Ready);

    // Play: the fixture runs for a second and exits normally.
    let mut ctx_short = ctx.clone();
    ctx_short.manifest.launch.args.push("--seconds".into());
    ctx_short.manifest.launch.args.push("1".into());
    let mut game = launch::launch(&ctx_short, &state, &dir.path().join("logs")).unwrap();
    let exit = wait(&mut game);
    assert!(matches!(exit, Exit::Ended { code: Some(0), .. }), "{exit:?}");
    let log = std::fs::read_to_string(dir.path().join("logs").join("last-run.log")).unwrap();
    assert!(log.contains("test-game: playing"), "{log}");
    assert!(log.contains("RECOMP_HUB=Some"), "{log}");

    // The disc changing after setup sends the player back to setup.
    std::fs::write(&disc, b"GOOD DISC, but longer now").unwrap();
    assert!(matches!(hub_core::status::check(&ctx, &state), Status::SetupRequired(_)));
}

#[test]
fn the_game_can_ask_for_the_launcher() {
    let (dir, mut ctx) = game_folder();
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"x"));
    let logs = dir.path().join("logs");
    ctx.manifest.launch.args.extend(["--seconds".into(), "0".into()]);
    let plain = ctx.clone();
    ctx.manifest.launch.args.push("--open-launcher".into());

    let mut game = launch::launch(&ctx, &state, &logs).unwrap();
    assert!(matches!(wait(&mut game), Exit::Ended { code: Some(0), .. }));
    assert!(game.take_return_request());
    assert!(!game.take_return_request(), "a request counts once");

    // A request nobody took does not count for the next run.
    let mut game = launch::launch(&ctx, &state, &logs).unwrap();
    wait(&mut game);
    let mut game = launch::launch(&plain, &state, &logs).unwrap();
    wait(&mut game);
    assert!(!game.take_return_request());
}

#[test]
fn crash_on_start_is_reported() {
    let (dir, ctx) = game_folder();
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"x"));
    let mut crashing = ctx.clone();
    crashing.manifest.launch.args = vec!["--crash".into()];
    let mut game = launch::launch(&crashing, &state, &dir.path().join("logs")).unwrap();
    assert_eq!(wait(&mut game), Exit::FailedToStart { code: Some(3) });
}

#[test]
fn the_game_can_refuse_the_input() {
    let (dir, ctx) = game_folder();
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"A BAD DISC"));
    let r = prepare::run(&ctx, &launch::input_paths(&state), &mut Default::default(), &dir.path().join("p.log"), &mut |_| {}, &AtomicBool::new(false));
    assert!(matches!(r, Err(PrepareError::WrongInput { ref input, .. }) if input == "game"), "{r:?}");
    assert!(!prepare::is_prepared(&ctx, &state));
}

#[test]
fn preparation_can_be_cancelled() {
    let (dir, mut ctx) = game_folder();
    ctx.manifest.launch.env.insert("TEST_GAME_STEPS".into(), "40".into());
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"GOOD"));
    let cancel = AtomicBool::new(false);
    let mut seen = 0;
    let r = prepare::run(&ctx, &launch::input_paths(&state), &mut Default::default(), &dir.path().join("p.log"), &mut |e| {
        if matches!(e, Event::Progress { .. }) {
            seen += 1;
            if seen == 2 {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }, &cancel);
    assert!(matches!(r, Err(PrepareError::Cancelled)), "{r:?}");
    assert!(!prepare::is_prepared(&ctx, &state));
}

#[test]
fn missing_program_is_an_installation_problem() {
    let (dir, ctx) = game_folder();
    std::fs::remove_file(dir.path().join(EXE)).unwrap();
    assert!(matches!(hub_core::status::check(&ctx, &GameState::default()), Status::Problem(_)));
}

#[cfg(unix)]
#[test]
fn symlink_out_of_the_game_folder_is_refused() {
    let (dir, ctx) = game_folder();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("evil");
    std::fs::copy(dir.path().join(EXE), &target).unwrap();
    std::fs::remove_file(dir.path().join(EXE)).unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join(EXE)).unwrap();
    assert!(matches!(
        launch::find_program(&ctx, ctx.manifest.launch_program().unwrap()),
        Err(launch::LaunchError::OutsideGameFolder(_))
    ));
}

fn wait(game: &mut launch::GameProcess) -> Exit {
    let start = Instant::now();
    loop {
        if let Some(exit) = game.poll() {
            return exit;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "the game did not end");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The test game with two preparation steps: "code" stamped by the disc, "shaders" not.
fn steps_folder() -> (tempfile::TempDir, GameContext) {
    let (dir, _) = game_folder();
    let steps = r#"[prepare]
label = "Preparing"
[[prepare.steps]]
id = "code"
label = "Game code"
args = ["--prepare", "--step=code", "--disc={input:game}"]
done = ["{data}/step-code.ready"]
stamp = ["{input:game}"]
[[prepare.steps]]
id = "shaders"
label = "Shaders"
args = ["--prepare", "--step=shaders", "--disc={input:game}"]
done = ["{data}/step-shaders.ready"]
"#;
    let text = manifest().replace("[prepare]\nargs = [\"--prepare\", \"--disc={input:game}\"]\nlabel = \"Preparing\"\ndone = [\"{data}/prepared.ready\"]\n", steps);
    assert!(text.contains("[[prepare.steps]]"));
    std::fs::write(dir.path().join("recomp-hub.toml"), text).unwrap();
    let mut ctx = GameContext::load(dir.path()).unwrap();
    ctx.manifest.launch.env.insert("TEST_GAME_STEPS".into(), "2".into());
    (dir, ctx)
}

fn steps_run(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("user").join("steps-run.txt")).unwrap_or_default()
}

fn set_modified(path: &Path, seconds_later: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    let (_, modified) = stamp(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(modified + seconds_later)).unwrap();
}

#[test]
fn preparation_steps_run_in_order_and_skip_what_is_unchanged() {
    let (dir, ctx) = steps_folder();
    let mut state = GameState::default();
    let disc = disc(dir.path(), b"GOOD DISC");
    choose(&mut state, &disc);
    let inputs = launch::input_paths(&state);
    let log = dir.path().join("prepare.log");
    let run = |state: &mut GameState, events: &mut Vec<Event>| {
        prepare::run(&ctx, &inputs, &mut state.prepare_stamps, &log, &mut |e| events.push(e), &AtomicBool::new(false))
    };
    assert!(!prepare::is_prepared(&ctx, &state));

    // First run: both steps, in order; progress over the whole preparation.
    let mut events = Vec::new();
    run(&mut state, &mut events).unwrap();
    assert_eq!(steps_run(dir.path()), "code\nshaders\n");
    let steps: Vec<(usize, bool)> = events.iter().filter_map(|e| if let Event::Step { index, skipped, .. } = e { Some((*index, *skipped)) } else { None }).collect();
    assert_eq!(steps, [(0, false), (1, false)]);
    let fractions: Vec<f32> = events.iter().filter_map(|e| if let Event::Progress { fraction, .. } = e { Some(*fraction) } else { None }).collect();
    assert!(fractions.windows(2).all(|w| w[0] <= w[1]), "{fractions:?}");
    assert_eq!((fractions.first(), fractions.last()), (Some(&0.0), Some(&1.0)));
    assert!(fractions.contains(&0.5));
    assert_eq!(state.prepare_stamps.keys().collect::<Vec<_>>(), ["code"], "only the stamped step is recorded");
    assert!(prepare::is_prepared(&ctx, &state));
    assert_eq!(hub_core::status::check(&ctx, &state), Status::Ready);

    // Again: nothing runs.
    let mut events = Vec::new();
    run(&mut state, &mut events).unwrap();
    assert_eq!(steps_run(dir.path()), "code\nshaders\n");
    assert!(events.iter().filter(|e| matches!(e, Event::Step { skipped: true, .. })).count() == 2, "{events:?}");

    // The disc touched but not changed: not prepared by its looks, but checking skips the step
    // and remembers the new time.
    set_modified(&disc, 100);
    assert!(!prepare::is_prepared(&ctx, &state));
    run(&mut state, &mut Vec::new()).unwrap();
    assert_eq!(steps_run(dir.path()), "code\nshaders\n");
    assert!(prepare::is_prepared(&ctx, &state));

    // The program touched: also part of the stamp.
    set_modified(&dir.path().join(EXE), 100);
    assert!(!prepare::is_prepared(&ctx, &state));
    run(&mut state, &mut Vec::new()).unwrap();
    assert_eq!(steps_run(dir.path()), "code\nshaders\n");

    // The disc's content changed: the stamped step runs again; the other is done and stays.
    std::fs::write(&disc, b"GOOD DISC, another revision").unwrap();
    assert!(!prepare::is_prepared(&ctx, &state));
    run(&mut state, &mut Vec::new()).unwrap();
    assert_eq!(steps_run(dir.path()), "code\nshaders\ncode\n");
    assert!(prepare::is_prepared(&ctx, &state));

    // A missing result runs that step.
    std::fs::remove_file(dir.path().join("user").join("step-shaders.ready")).unwrap();
    assert!(!prepare::is_prepared(&ctx, &state));
    run(&mut state, &mut Vec::new()).unwrap();
    assert_eq!(steps_run(dir.path()), "code\nshaders\ncode\nshaders\n");
    assert!(std::fs::read_to_string(&log).unwrap().contains("=== step 1 (code): done and unchanged, skipped"));
}

#[test]
fn a_failed_or_cancelled_step_keeps_the_earlier_steps_and_is_not_taken_as_done() {
    let (dir, mut ctx) = steps_folder();
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"GOOD DISC"));
    let inputs = launch::input_paths(&state);
    let log = dir.path().join("prepare.log");
    ctx.manifest.launch.env.insert("TEST_GAME_FAIL_STEP".into(), "shaders".into());
    let r = prepare::run(&ctx, &inputs, &mut state.prepare_stamps, &log, &mut |_| {}, &AtomicBool::new(false));
    assert!(matches!(r, Err(PrepareError::Failed { code: Some(4), .. })), "{r:?}");
    assert!(state.prepare_stamps.contains_key("code"), "the step that succeeded keeps its stamp");
    assert!(!prepare::is_prepared(&ctx, &state));
    // Fixed: only the failed step runs.
    ctx.manifest.launch.env.remove("TEST_GAME_FAIL_STEP");
    prepare::run(&ctx, &inputs, &mut state.prepare_stamps, &log, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    assert_eq!(steps_run(dir.path()), "code\nshaders\nshaders\n");
    assert!(prepare::is_prepared(&ctx, &state));

    // A stamped step that has to run again and is cancelled loses its stamp.
    std::fs::remove_file(dir.path().join("user").join("step-code.ready")).unwrap();
    ctx.manifest.launch.env.insert("TEST_GAME_STEPS".into(), "40".into());
    let cancel = AtomicBool::new(false);
    let mut seen = 0;
    let r = prepare::run(&ctx, &inputs, &mut state.prepare_stamps, &log, &mut |e| {
        if matches!(e, Event::Progress { .. }) {
            seen += 1;
            if seen == 2 {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }, &cancel);
    assert!(matches!(r, Err(PrepareError::Cancelled)), "{r:?}");
    assert!(!state.prepare_stamps.contains_key("code"));
    assert!(!prepare::is_prepared(&ctx, &state));
}

#[test]
fn a_single_preparation_step_never_uses_the_launch_programs_own_arguments() {
    let (dir, mut ctx) = game_folder();
    ctx.manifest.launch.env.insert("TEST_GAME_STEPS".into(), "1".into());
    for program in [ctx.manifest.launch.windows.as_mut(), ctx.manifest.launch.linux.as_mut()].into_iter().flatten() {
        program.args = Some(vec!["--seconds".into(), "0".into()]);
    }
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"GOOD DISC"));
    prepare::run(&ctx, &launch::input_paths(&state), &mut Default::default(), &dir.path().join("p.log"), &mut |_| {}, &AtomicBool::new(false)).unwrap();
    assert!(prepare::is_prepared(&ctx, &state));
}

fn beat(dir: &Path) -> Option<u32> {
    std::fs::read_to_string(dir.join("user").join("helper.beat")).ok()?.trim().parse().ok()
}

#[test]
fn cancelling_ends_what_the_preparation_started_even_after_it_exited() {
    let (dir, mut ctx) = game_folder();
    ctx.manifest.prepare.as_mut().unwrap().args = vec!["--prepare".into(), "--orphan-helper".into()];
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"GOOD"));
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let r = prepare::run(&ctx, &launch::input_paths(&state), &mut Default::default(), &dir.path().join("p.log"), &mut |e| {
        // The program has exited by now; only its helper keeps the output open.
        if matches!(e, Event::Progress { .. }) {
            let wait = Instant::now();
            while beat(dir.path()).is_none_or(|b| b < 3) && wait.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(50));
            }
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }, &cancel);
    assert!(matches!(r, Err(PrepareError::Cancelled)), "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(30), "the helper held the preparation for {:?}", started.elapsed());
    // The helper is gone: its counter stops.
    let first = beat(dir.path());
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(beat(dir.path()), first, "the helper is still running");
}

#[test]
fn preparation_needs_its_free_space_before_anything_runs() {
    let (dir, mut ctx) = game_folder();
    ctx.manifest.prepare.as_mut().unwrap().space_mb = Some(hub_manifest::MAX_PREPARE_SPACE_MB);
    let mut state = GameState::default();
    choose(&mut state, &disc(dir.path(), b"GOOD"));
    let r = prepare::run(&ctx, &launch::input_paths(&state), &mut Default::default(), &dir.path().join("p.log"), &mut |_| {}, &AtomicBool::new(false));
    assert!(matches!(r, Err(PrepareError::NoSpace { needed_mb: hub_manifest::MAX_PREPARE_SPACE_MB, .. })), "{r:?}");
    assert!(!dir.path().join("user").join("prepared.ready").exists(), "nothing ran");
    ctx.manifest.prepare.as_mut().unwrap().space_mb = Some(1);
    prepare::run(&ctx, &launch::input_paths(&state), &mut Default::default(), &dir.path().join("p.log"), &mut |_| {}, &AtomicBool::new(false)).unwrap();
}

#[test]
fn compiling_shaders_is_believed_only_when_the_game_made_them() {
    use hub_core::shaders;
    let dir = tempfile::tempdir().unwrap();
    install_program(&dir.path().join(EXE));
    let text = manifest().replace("first_time_setup = true", "first_time_setup = true\nshader_preparation = true")
        + "[shaders]\ncache = \"{data}/cache/shaders\"\n[shaders.prepare]\nargs = [\"--shaders\"]\nlabel = \"Compiling shaders\"\nprogress = \"lines\"\n";
    std::fs::write(dir.path().join("recomp-hub.toml"), text).unwrap();
    let mut ctx = GameContext::load(dir.path()).unwrap();
    assert!(shaders::can_prepare(&ctx));
    let hub = dir.path().join("hub");
    let log = dir.path().join("shaders.log");
    let no = AtomicBool::new(false);

    ctx.manifest.launch.env.insert("TEST_GAME_FAIL_STEP".into(), "shaders".into());
    let failed = prepare::run_shaders(&ctx, &Default::default(), &log, &mut |_| {}, &no);
    assert!(matches!(failed, Err(PrepareError::Failed { code: Some(5), .. })), "{failed:?}");
    assert!(!shaders::is_built(&ctx, &hub, "driver 1"));

    ctx.manifest.launch.env.clear();
    let mut last = 0.0;
    prepare::run_shaders(&ctx, &Default::default(), &log, &mut |e| if let Event::Progress { fraction, .. } = e { last = fraction }, &no).unwrap();
    assert_eq!(last, 1.0);
    shaders::record_built(&ctx, &hub, "driver 1").unwrap();
    assert!(shaders::is_built(&ctx, &hub, "driver 1"));
    assert!(!shaders::is_built(&ctx, &hub, "driver 2"), "another driver: not usable");
    // A cleared cache, also when the game has put a few shaders back while playing.
    shaders::clear(&ctx).unwrap();
    assert!(!shaders::is_built(&ctx, &hub, "driver 1"));
    std::fs::write(shaders::cache_folder(&ctx).unwrap().unwrap().join("01.bin"), b"x").unwrap();
    assert!(!shaders::is_built(&ctx, &hub, "driver 1"));

    // A step that says it succeeded but made nothing is not a success.
    shaders::clear(&ctx).unwrap();
    ctx.manifest.shaders.as_mut().unwrap().prepare.as_mut().unwrap().args = vec!["--version".into()];
    assert!(matches!(prepare::run_shaders(&ctx, &Default::default(), &log, &mut |_| {}, &no), Err(PrepareError::NoResult(_))));
}
