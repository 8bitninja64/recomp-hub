//! The exit code when no window can be opened (docs/ADDING_A_GAME.md): a game that started
//! Recomp Hub starts itself then.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Runs Recomp Hub without a game, with everything it writes under `home`. It is ended after 20
/// seconds, so a window that does open fails the test instead of blocking it.
fn run(home: &Path, change: impl FnOnce(&mut Command)) -> Output {
    // With this folder there, Recomp Hub keeps its data in it and not beside the program, where the
    // other tests that run the same program would then use it.
    std::fs::create_dir_all(home.join("RecompHub")).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_recomp-hub"));
    cmd.current_dir(home).stdout(Stdio::piped()).stderr(Stdio::piped()).env_remove("WAYLAND_DISPLAY");
    for name in ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME"] {
        cmd.env(name, home);
    }
    change(&mut cmd);
    let mut child = cmd.spawn().expect("recomp-hub runs");
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().ok();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().unwrap()
}

fn check(home: &Path, out: &Output) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("Recomp Hub cannot open its window"), "stderr: {stderr}");
    let log = std::fs::read_to_string(home.join("RecompHub/recomp-hub.log")).unwrap_or_default();
    assert!(log.contains("window:") || log.contains("event loop:"), "log: {log}");
}

#[test]
fn without_a_display_it_ends_with_an_error() {
    let home = tempfile::tempdir().unwrap();
    check(home.path(), &run(home.path(), |cmd| {
        cmd.env_remove("DISPLAY");
    }));
}

/// Files that are not libraries hide the system's OpenGL. On X11 this error comes from the event loop;
/// without an X server the test ends the same way as the one above.
#[test]
fn without_opengl_it_ends_with_an_error() {
    let home = tempfile::tempdir().unwrap();
    let libs = home.path().join("libs");
    std::fs::create_dir(&libs).unwrap();
    for name in ["libEGL.so.1", "libEGL.so", "libGL.so.1", "libGL.so", "libGLX.so.0", "libGLX.so"] {
        std::fs::write(libs.join(name), b"").unwrap();
    }
    check(home.path(), &run(home.path(), |cmd| {
        cmd.env("LD_LIBRARY_PATH", &libs);
    }));
}
