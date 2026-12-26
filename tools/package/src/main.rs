//! Command line for the release packaging (see the library docs).

use std::path::PathBuf;
use std::process::ExitCode;

use package::{Inputs, Platform};

const USAGE: &str = "\
Usage:
  package archive --platform <windows|linux> --binary <file> --out-dir <dir>
                  [--version <v>] [--notices <file>] [--repo <dir>] [--mtime <seconds>]
  package appdir  --binary <file> --out-dir <AppDir> [--version <v>] [--notices <file>] [--repo <dir>]
  package sums    <dir>
  package sign    <file> --trusted-comment <text> [--public-key <base64>]
                  (key: environment variable MINISIGN_SECRET_KEY; writes <file>.minisig)
  package list    <archive.zip|archive.tar.gz>
  package check-exe <recomp-hub.exe> [--version <v>]   (icon, version info, manifest)
  package build                       (release build without this PC's folder names in it)
  package check-paths <program>       (refuses a program that names this PC's folders)
  package version

--version defaults to the workspace version. The entry time is --mtime, else SOURCE_DATE_EPOCH,
else 1980-01-01. --repo defaults to the repository this tool was built from.";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("package: {e}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Default)]
struct Options {
    platform: Option<String>,
    binary: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    version: Option<String>,
    notices: Option<PathBuf>,
    repo: Option<PathBuf>,
    mtime: Option<String>,
    trusted_comment: Option<String>,
    public_key: Option<String>,
    positional: Vec<String>,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--platform" => o.platform = Some(value()?),
            "--binary" => o.binary = Some(value()?.into()),
            "--out-dir" => o.out_dir = Some(value()?.into()),
            "--version" => o.version = Some(value()?),
            "--notices" => o.notices = Some(value()?.into()),
            "--repo" => o.repo = Some(value()?.into()),
            "--mtime" => o.mtime = Some(value()?),
            "--trusted-comment" => o.trusted_comment = Some(value()?),
            "--public-key" => o.public_key = Some(value()?),
            s if s.starts_with("--") => return Err(format!("unknown option {s}\n\n{USAGE}")),
            s => o.positional.push(s.to_string()),
        }
    }
    Ok(o)
}

fn inputs(o: &Options) -> Result<Inputs, String> {
    let repo = o.repo.clone().unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let binary = o.binary.clone().ok_or("--binary is required")?;
    let version = o.version.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    if o.notices.is_none() {
        eprintln!("package: warning: no --notices given; the package has no {} (release builds must pass it)", package::NOTICES_NAME);
    }
    Ok(Inputs { repo, binary, version, notices: o.notices.clone() })
}

/// Refuses a program that contains one of the build machine's folders.
fn check_paths(program: &std::path::Path, dirs: &package::buildpaths::BuildDirs) -> Result<(), String> {
    let bytes = std::fs::read(program).map_err(|e| format!("cannot read {}: {e}", program.display()))?;
    let found = package::buildpaths::find(&bytes, dirs);
    if found.is_empty() {
        Ok(())
    } else {
        Err(format!("{} contains this PC's folders: {}. Build it with `package build`.", program.display(), found.join(", ")))
    }
}

fn print_entries(entries: &[package::Entry]) {
    for e in entries {
        println!("{:o} {:>10} {} {}", e.mode, e.size, e.mtime, e.path);
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let Some((command, rest)) = args.split_first() else { return Err(USAGE.into()) };
    let o = parse(rest)?;
    match command.as_str() {
        "archive" => {
            let platform = Platform::parse(o.platform.as_deref().ok_or("--platform is required")?)?;
            let inputs = inputs(&o)?;
            let out_dir = o.out_dir.clone().ok_or("--out-dir is required")?;
            let sde = std::env::var("SOURCE_DATE_EPOCH").ok();
            let mtime = package::resolve_mtime(o.mtime.as_deref(), sde.as_deref())?;
            let path = package::make_archive(platform, &inputs, &out_dir, mtime)?;
            println!("wrote and checked {} (sha256 {})", path.display(), package::sha256_file(&path)?);
            Ok(())
        }
        "appdir" => {
            let inputs = inputs(&o)?;
            let out_dir = o.out_dir.clone().ok_or("--out-dir is required")?;
            for f in package::make_appdir(&inputs, &out_dir)? {
                println!("{f}");
            }
            Ok(())
        }
        "sums" => {
            let [dir] = o.positional.as_slice() else { return Err("sums needs one folder".into()) };
            print!("{}", package::write_sums(&PathBuf::from(dir))?);
            Ok(())
        }
        "sign" => {
            let [file] = o.positional.as_slice() else { return Err("sign needs one file".into()) };
            let comment = o.trusted_comment.as_deref().ok_or("--trusted-comment is required")?;
            // The key comes from the environment only: a command line can be seen by other
            // processes and lands in logs.
            let key = std::env::var("MINISIGN_SECRET_KEY").unwrap_or_default();
            if key.trim().is_empty() {
                return Err("MINISIGN_SECRET_KEY is not set; nothing was signed".into());
            }
            let public = o.public_key.as_deref().filter(|p| !p.trim().is_empty());
            let signed = package::sign::sign_file(&PathBuf::from(file), &key, comment, public)?;
            println!("wrote {} and verified it with public key {}", signed.signature.display(), signed.public_key);
            if public.is_none() {
                println!("note: no expected public key was given; compare the key above with the published one");
            }
            Ok(())
        }
        "list" => {
            let [archive] = o.positional.as_slice() else { return Err("list needs one archive".into()) };
            let path = PathBuf::from(archive);
            let entries = if archive.ends_with(".zip") { package::list_zip(&path)? } else { package::list_tar_gz(&path)? };
            print_entries(&entries);
            Ok(())
        }
        "check-exe" => {
            let [exe] = o.positional.as_slice() else { return Err("check-exe needs one program".into()) };
            let bytes = std::fs::read(exe).map_err(|e| format!("cannot read {exe}: {e}"))?;
            let version = o.version.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
            let report = package::pe::check(&bytes, &version).map_err(|e| format!("{exe}: {e}"))?;
            println!("{exe}: icon sizes {:?}", report.icon_sizes);
            println!("{exe}: FileDescription {:?}, ProductVersion {:?}", report.file_description, report.product_version);
            println!("{exe}: manifest has PerMonitorV2, longPathAware and asInvoker");
            Ok(())
        }
        "build" => {
            let repo = o.repo.clone().unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
            let dirs = package::buildpaths::BuildDirs::from_env(&repo, |k| std::env::var(k).ok());
            for k in ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"] {
                if std::env::var(k).is_ok_and(|v| !v.is_empty()) {
                    return Err(format!("{k} is set; unset it, package build sets its own flags"));
                }
            }
            let windows = cfg!(windows);
            let flags = package::buildpaths::rustc_flags(&dirs, windows);
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let status = std::process::Command::new(cargo)
                .args(["build", "--release", "-p", "recomp-hub", "--locked"])
                .current_dir(&dirs.repo)
                .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\u{1f}"))
                .status()
                .map_err(|e| format!("cannot start cargo: {e}"))?;
            if !status.success() {
                return Err(format!("cargo build failed ({status})"));
            }
            let program = dirs.program(windows);
            check_paths(&program, &dirs)?;
            println!("built {}; it names none of this PC's folders", program.display());
            Ok(())
        }
        "check-paths" => {
            let [program] = o.positional.as_slice() else { return Err("check-paths needs one program".into()) };
            let repo = o.repo.clone().unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
            let dirs = package::buildpaths::BuildDirs::from_env(&repo, |k| std::env::var(k).ok());
            check_paths(&PathBuf::from(program), &dirs)?;
            println!("{program}: names none of this PC's folders");
            Ok(())
        }
        "version" => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
}
