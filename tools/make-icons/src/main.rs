//! `cargo run -p make-icons` writes the PNG sizes and the `.ico` next to the SVG in `assets/icon/`.
//! `cargo run -p make-icons -- --check` only reports whether the committed files are current.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut check = false;
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--dir" => match args.next() {
                Some(d) => dir = PathBuf::from(d),
                None => return fail("--dir needs a folder"),
            },
            "-h" | "--help" => {
                println!("Usage: make-icons [--check] [--dir <assets/icon>]");
                return ExitCode::SUCCESS;
            }
            other => return fail(&format!("unknown argument {other:?}")),
        }
    }
    let svg = match std::fs::read(dir.join(make_icons::SVG_NAME)) {
        Ok(s) => s,
        Err(e) => return fail(&format!("cannot read {}: {e}", dir.join(make_icons::SVG_NAME).display())),
    };
    let files = match make_icons::generate(&svg) {
        Ok(f) => f,
        Err(e) => return fail(&e),
    };
    let mut stale = 0;
    for (name, bytes) in files {
        let path = dir.join(&name);
        let current = std::fs::read(&path).ok();
        if current.as_deref() == Some(bytes.as_slice()) {
            println!("unchanged {name}");
            continue;
        }
        if check {
            println!("differs   {name}");
            stale += 1;
            continue;
        }
        if let Err(e) = std::fs::write(&path, &bytes) {
            return fail(&format!("cannot write {}: {e}", path.display()));
        }
        // Read back: report only what is really on disk.
        match std::fs::read(&path) {
            Ok(back) if back == bytes => println!("wrote     {name} ({} bytes)", bytes.len()),
            _ => return fail(&format!("{} was not written correctly", path.display())),
        }
    }
    if stale > 0 {
        eprintln!("{stale} file(s) differ byte for byte; run `cargo run -p make-icons` (the test allows tiny rasterizer differences)");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("make-icons: {msg}");
    ExitCode::FAILURE
}
