//! Keeps the build machine's folders out of release programs.
//!
//! rustc writes the full path of every source file it compiles into the program (panic messages,
//! `file!()`), and the MSVC linker writes the path of the `.pdb` file. On a personal PC those paths
//! contain the user's name (`C:\Users\<name>\.cargo\registry\...`). `package build` builds with
//! `--remap-path-prefix` for each of these folders, then [`find`] checks the result: a program
//! that still contains one of them is refused.

use std::path::{Path, PathBuf};

/// The folders of the build machine that must not appear in a release program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildDirs {
    /// The user's home folder.
    pub home: Option<PathBuf>,
    /// Rust's toolchains (`RUSTUP_HOME`, by default `<home>/.rustup`).
    pub rustup_home: Option<PathBuf>,
    /// Downloaded crates (`CARGO_HOME`, by default `<home>/.cargo`).
    pub cargo_home: Option<PathBuf>,
    /// The repository.
    pub repo: PathBuf,
    /// The build output folder (`CARGO_TARGET_DIR`, by default `<repo>/target`).
    pub target: PathBuf,
}

/// The neutral name that replaces each folder, in the order rustc must be given them: rustc uses
/// the last flag that matches, so wider folders come first.
fn named(d: &BuildDirs) -> Vec<(&Path, &'static str)> {
    let mut v: Vec<(&Path, &'static str)> = Vec::new();
    if let Some(h) = &d.home {
        v.push((h, "/home"));
    }
    if let Some(r) = &d.rustup_home {
        v.push((r, "/rustup"));
    }
    if let Some(c) = &d.cargo_home {
        v.push((c, "/cargo"));
    }
    v.push((&d.repo, "/recomp-hub"));
    v.push((&d.target, "/target"));
    v
}

impl BuildDirs {
    /// The folders from the environment of this process. `get` reads an environment variable.
    pub fn from_env(repo: &Path, get: impl Fn(&str) -> Option<String>) -> Self {
        let var = |k: &str| get(k).filter(|v| !v.trim().is_empty()).map(PathBuf::from);
        let home = var("HOME").or_else(|| var("USERPROFILE"));
        let rustup_home = var("RUSTUP_HOME").or_else(|| home.as_ref().map(|h| h.join(".rustup")));
        let cargo_home = var("CARGO_HOME").or_else(|| home.as_ref().map(|h| h.join(".cargo")));
        let repo = plain(repo);
        let target = var("CARGO_TARGET_DIR").map(|t| plain(&t)).unwrap_or_else(|| repo.join("target"));
        BuildDirs { home: home.map(|h| plain(&h)), rustup_home, cargo_home, repo, target }
    }

    /// The program `cargo build --release -p recomp-hub` makes.
    pub fn program(&self, windows: bool) -> PathBuf {
        self.target.join("release").join(if windows { "recomp-hub.exe" } else { "recomp-hub" })
    }
}

/// An absolute path without Windows' `\\?\` prefix (which `canonicalize` adds).
fn plain(p: &Path) -> PathBuf {
    let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p,
    }
}

/// rustc and linker flags for a release build: each folder replaced by its neutral name, and on
/// Windows only the `.pdb` file name kept in the program.
pub fn rustc_flags(d: &BuildDirs, windows: bool) -> Vec<String> {
    let mut flags: Vec<String> =
        named(d).into_iter().map(|(p, name)| format!("--remap-path-prefix={}={name}", p.display())).collect();
    if windows {
        flags.push("-Clink-arg=/PDBALTPATH:%_PDB%".into());
    }
    flags
}

/// The ways a folder can be written in a program: as given, with `/` or `\` separators. Paths of
/// fewer than 4 characters (`/`, `C:\`) are left out: they would match everywhere.
fn spellings(p: &Path) -> Vec<String> {
    let s = p.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
    if s.chars().count() < 4 {
        return Vec::new();
    }
    let mut v = vec![s.clone(), s.replace('\\', "/"), s.replace('/', "\\"), s.replace('\\', "\\\\")];
    v.sort();
    v.dedup();
    v
}

/// Whether `needle` is in `hay` as a whole folder path: not inside a longer path
/// (`/org/a11y/atspi/accessible/root` is not the folder `/root`) and not the start of a longer name
/// (`C:\Users\Alicea` is not `C:\Users\Alice`). A Windows path may follow `\\?\`. `unit` is 1 for
/// UTF-8 and 2 for UTF-16.
fn contains_path(hay: &[u8], needle: &[u8], unit: usize) -> bool {
    let name_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'~');
    if needle.is_empty() || hay.len() < needle.len() {
        return false;
    }
    (0..=hay.len() - needle.len()).any(|i| {
        hay[i] == needle[0]
            && &hay[i..i + needle.len()] == needle
            && (i < unit || !(name_char(hay[i - unit]) || (needle[0] == b'/' && matches!(hay[i - unit], b'/' | b'\\'))))
            && hay.get(i + needle.len()).is_none_or(|&b| !name_char(b))
    })
}

/// The folders whose path appears in `program` (letter case ignored; as UTF-8 and as UTF-16).
/// Each finding names the folder and its path.
pub fn find(program: &[u8], d: &BuildDirs) -> Vec<String> {
    let lower = program.to_ascii_lowercase();
    let mut found = Vec::new();
    for (path, name) in named(d) {
        for s in spellings(path) {
            let s = s.to_ascii_lowercase();
            let utf16: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
            if contains_path(&lower, s.as_bytes(), 1) || contains_path(&lower, &utf16, 2) {
                found.push(format!("{} ({})", name.trim_start_matches('/'), path.display()));
                break;
            }
        }
    }
    found
}
