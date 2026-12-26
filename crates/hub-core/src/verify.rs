//! Checks a file or folder the player chose against the manifest's `[[inputs]]` entry:
//! kind, extension, required files, and known dumps (size first, then CRC-32 / SHA-256 only for
//! dumps of the same size). Reading is read-only; the player's files are never modified.

use hub_manifest::{Input, InputKind, KnownDump};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub kind: InputKind,
    /// The known dump this file matched.
    pub recognized: Option<String>,
    /// For the player: what was checked.
    pub summary: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VerifyError {
    #[error("{0} does not exist.")]
    Missing(String),
    #[error("{0}")]
    Wrong(String),
    #[error("Could not read the file: {0}")]
    Read(String),
    #[error("Checking was cancelled.")]
    Cancelled,
}

/// Verifies `path` for `input`. `progress` receives 0..1 while files are hashed.
pub fn verify_input(
    input: &Input,
    path: &Path,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Verified, VerifyError> {
    let meta = std::fs::metadata(path).map_err(|_| VerifyError::Missing(path.display().to_string()))?;
    if meta.is_dir() {
        if !input.kinds.contains(&InputKind::Folder) {
            return Err(VerifyError::Wrong(format!("Choose a file ({}), not a folder.", extensions(input))));
        }
        let mut missing = Vec::new();
        for required in &input.folder_requires {
            if find_case_insensitive(path, required).is_none() {
                missing.push(required.clone());
            }
        }
        if !missing.is_empty() {
            return Err(VerifyError::Wrong(format!(
                "This folder does not look like the right game: {} is missing.",
                missing.join(", ")
            )));
        }
        let summary = if input.folder_requires.is_empty() {
            "Folder found.".to_string()
        } else {
            format!("Found {} in the folder.", input.folder_requires.join(", "))
        };
        return Ok(Verified { kind: InputKind::Folder, recognized: None, summary });
    }

    if !input.kinds.contains(&InputKind::File) {
        return Err(VerifyError::Wrong("Choose the game's folder, not a file.".into()));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !input.extensions.contains(&ext) {
        return Err(VerifyError::Wrong(format!("This kind of file is not supported. Choose {}.", extensions(input))));
    }
    let size = meta.len();
    if size == 0 {
        return Err(VerifyError::Wrong("This file is empty.".into()));
    }

    let candidates: Vec<&KnownDump> = input.known.iter().filter(|k| k.size.is_none_or(|s| s == size)).collect();
    let mut recognized = None;
    if !candidates.is_empty() {
        let need_crc = candidates.iter().any(|k| k.crc32.is_some());
        let need_sha = candidates.iter().any(|k| k.sha256.is_some());
        if need_crc || need_sha {
            let (crc, sha) = hash_file(path, size, need_crc, need_sha, progress, cancel)?;
            recognized = candidates
                .iter()
                .find(|k| {
                    k.crc32.as_deref().is_none_or(|c| u32::from_str_radix(c, 16).ok() == Some(crc))
                        && k.sha256.as_deref().is_none_or(|s| s.eq_ignore_ascii_case(&sha))
                })
                .map(|k| k.name.clone());
        } else {
            // Size alone: a weaker match, still a useful hint.
            recognized = candidates.first().map(|k| k.name.clone());
        }
    }
    progress(1.0);

    if recognized.is_none() && input.require_known {
        let names: Vec<&str> = input.known.iter().map(|k| k.name.as_str()).collect();
        return Err(VerifyError::Wrong(format!(
            "This copy is not one this game supports (supported: {}). Check that the dump is complete and unmodified.",
            names.join(", ")
        )));
    }
    let summary = match &recognized {
        Some(name) => format!("Recognized: {name}."),
        None if input.known.is_empty() => "File found.".into(),
        None => "Not a known copy. The game will check it in the next step.".into(),
    };
    Ok(Verified { kind: InputKind::File, recognized, summary })
}

fn extensions(input: &Input) -> String {
    input.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ")
}

fn hash_file(
    path: &Path,
    size: u64,
    crc: bool,
    sha: bool,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<(u32, String), VerifyError> {
    let mut file = std::fs::File::open(path).map_err(|e| VerifyError::Read(e.to_string()))?;
    let mut crc32 = crc32fast::Hasher::new();
    let mut sha256 = Sha256::new();
    let mut buffer = vec![0u8; 4 << 20];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(VerifyError::Cancelled);
        }
        let n = file.read(&mut buffer).map_err(|e| VerifyError::Read(e.to_string()))?;
        if n == 0 {
            break;
        }
        if crc {
            crc32.update(&buffer[..n]);
        }
        if sha {
            sha256.update(&buffer[..n]);
        }
        done += n as u64;
        progress((done as f64 / size.max(1) as f64) as f32);
    }
    let digest = sha256.finalize();
    let hex = digest.iter().map(|b| format!("{b:02x}")).collect();
    Ok((crc32.finalize(), hex))
}

/// `relative` inside `dir`, matching each segment without regard to case (discs and folders
/// copied from Windows often differ in case on Linux).
pub fn find_case_insensitive(dir: &Path, relative: &str) -> Option<PathBuf> {
    let mut current = dir.to_path_buf();
    for segment in relative.split(['/', '\\']).filter(|s| !s.is_empty()) {
        let exact = current.join(segment);
        if exact.exists() {
            current = exact;
            continue;
        }
        let found = std::fs::read_dir(&current)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(segment))?;
        current = found.path();
    }
    Some(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn input(known: Vec<KnownDump>, require: bool) -> Input {
        Input {
            id: "game".into(),
            label: "Disc".into(),
            help: String::new(),
            kinds: vec![InputKind::File, InputKind::Folder],
            extensions: vec!["iso".into()],
            folder_requires: vec!["default.xex".into()],
            known,
            require_known: require,
        }
    }

    fn run(input: &Input, path: &Path) -> Result<Verified, VerifyError> {
        verify_input(input, path, &mut |_| {}, &AtomicBool::new(false))
    }

    #[test]
    fn recognizes_known_dumps_by_hash() {
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        std::fs::write(&iso, b"123456789").unwrap();
        // CRC-32 of "123456789" is cbf43926 (the standard check value).
        let good = KnownDump { name: "USA".into(), size: Some(9), crc32: Some("CBF43926".into()), sha256: None };
        let v = run(&input(vec![good.clone()], true), &iso).unwrap();
        assert_eq!(v.recognized.as_deref(), Some("USA"));

        let bad = KnownDump { crc32: Some("00000000".into()), ..good.clone() };
        assert!(run(&input(vec![bad.clone()], true), &iso).is_err());
        let v = run(&input(vec![bad], false), &iso).unwrap();
        assert!(v.recognized.is_none());

        let sha = KnownDump {
            name: "SHA".into(),
            size: None,
            crc32: None,
            sha256: Some("15e2b0d3c33891ebb0f1ef609ec419420c20e320ce94c65fbc8c3312448eb225".into()),
        };
        assert_eq!(run(&input(vec![sha], true), &iso).unwrap().recognized.as_deref(), Some("SHA"));
    }

    #[test]
    fn checks_kind_extension_and_folder_contents() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("game.zip");
        std::fs::write(&other, b"x").unwrap();
        assert!(matches!(run(&input(vec![], false), &other), Err(VerifyError::Wrong(_))));
        assert!(matches!(run(&input(vec![], false), &dir.path().join("nope.iso")), Err(VerifyError::Missing(_))));

        let folder = dir.path().join("disc");
        std::fs::create_dir(&folder).unwrap();
        assert!(run(&input(vec![], false), &folder).is_err());
        std::fs::write(folder.join("DEFAULT.XEX"), b"x").unwrap();
        assert_eq!(run(&input(vec![], false), &folder).unwrap().kind, InputKind::Folder);
    }

    #[test]
    fn hashing_can_be_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        std::fs::write(&iso, b"abc").unwrap();
        let known = KnownDump { name: "x".into(), size: None, crc32: Some("00000000".into()), sha256: None };
        let r = verify_input(&input(vec![known], false), &iso, &mut |_| {}, &AtomicBool::new(true));
        assert_eq!(r, Err(VerifyError::Cancelled));
    }
}
