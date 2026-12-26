//! `cargo run -p hub-i18n-tool -- <extract|merge|check|pseudo OUT> [--root DIR]`
//!
//! Reads and writes only files of this repository. No network.

use hub_i18n_tool as tool;
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage: hub-i18n-tool <command> [--root DIR]\n\
         \n\
         extract      write apps/recomp-hub/translations/recomp-hub.pot from the sources\n\
         merge        extract, then update every <lang>/LC_MESSAGES/recomp-hub.po\n\
         check        check the template and the catalogs (also run by `cargo test`)\n\
         pseudo OUT   write the pseudo-locale catalog (from the template) to OUT"
    );
    ExitCode::from(2)
}

fn write(path: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn extract(root: &std::path::Path) -> Result<(), String> {
    let pot = tool::expected_pot(root).map_err(|e| e.join("\n"))?;
    write(&tool::pot_path(root), &pot)?;
    println!("wrote {}", tool::pot_path(root).display());
    Ok(())
}

fn run() -> Result<bool, String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    if let Some(i) = args.iter().position(|a| a == "--root") {
        let dir = args.get(i + 1).ok_or("--root needs a folder")?.clone();
        root = PathBuf::from(dir);
        args.drain(i..=i + 1);
    }
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["extract"] => extract(&root).map(|_| true),
        ["merge"] => {
            extract(&root)?;
            let pot = std::fs::read_to_string(tool::pot_path(&root)).map_err(|e| e.to_string())?;
            for lang in tool::languages(&root) {
                let path = tool::po_path(&root, &lang);
                let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let merged = tool::merge(&pot, &text).map_err(|e| format!("{}: {e}", path.display()))?;
                if merged != text {
                    write(&path, &merged)?;
                    println!("updated {}", path.display());
                }
            }
            Ok(true)
        }
        ["check"] => {
            let report = tool::check(&root);
            for c in &report.coverage {
                println!("{}: {}/{} translated", c.language, c.translated, c.total);
            }
            for e in &report.errors {
                eprintln!("error: {e}");
            }
            Ok(report.errors.is_empty())
        }
        ["pseudo", out] => {
            let pot = std::fs::read_to_string(tool::pot_path(&root)).map_err(|e| e.to_string())?;
            let text = hub_i18n::pseudo_po(&pot).map_err(|e| format!("recomp-hub.pot: {e}"))?;
            write(&PathBuf::from(out), &text)?;
            Ok(true)
        }
        _ => Err(String::new()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) if e.is_empty() => usage(),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
