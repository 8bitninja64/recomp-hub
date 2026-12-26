//! Downloading one asset, resumable, then checking it before anything uses it.
//!
//! `<dir>/<asset>.part` grows while downloading (resumed with Range on the next try when the
//! server answers 206; restarted when it answers 200). When complete: size must equal
//! `asset.size`, SHA-256 must equal `asset.sha256` (an asset without one is refused before
//! downloading: [`UpdateError::NoChecksum`]), and with a signing key the minisign signature
//! must verify. Only then is `.part` renamed to `<asset>`. A failed check deletes the `.part`.
//!
//! [`fetch`] does the size and SHA-256 checks; the caller runs [`verify_signature`] on the
//! returned file when the manifest has a signing key.

use crate::github::{Asset, GitHub};
use crate::UpdateError;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Extra free space kept on the drive beyond what an update needs.
pub const SPACE_MARGIN: u64 = 256 * 1024 * 1024;

/// Read/write chunk size.
const CHUNK: usize = 64 * 1024;
/// Largest signature file accepted.
const MAX_SIGNATURE_BYTES: u64 = 64 * 1024;
const MIB: u64 = 1024 * 1024;

/// Bytes needed on the game folder's drive to install an asset of this size (extraction and
/// backup) and on the download drive to hold it. See docs/PHASE2_DESIGN.md rule 4.
pub fn space_needed(asset_size: u64) -> u64 {
    asset_size.saturating_mul(3).saturating_add(SPACE_MARGIN)
}

/// Refuses when the drive holding `dir` has less than `needed` bytes free.
/// `dir` need not exist yet: the nearest existing parent folder is measured.
pub fn check_space(dir: &Path, needed: u64) -> Result<(), UpdateError> {
    let mut probe = dir;
    while !probe.exists() {
        match probe.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => probe = parent,
            _ => break,
        }
    }
    let free = fs4::available_space(probe)?;
    if free < needed {
        return Err(UpdateError::DiskSpace { needed_mb: needed.div_ceil(MIB), free_mb: free / MIB });
    }
    Ok(())
}

fn valid_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

/// Downloads `asset` into `dir` and verifies it. Returns the verified file's path.
/// `on_progress(done, total)`; `cancel` stops between chunks (the `.part` file is kept so the
/// next try resumes).
///
/// A download that ends early because the connection dropped keeps its `.part` too (it is
/// resumed next time) and is reported as [`UpdateError::Network`]. A server that sends more than
/// `asset.size` bytes, or a file whose SHA-256 differs, is an [`UpdateError::Integrity`] and the
/// `.part` is deleted. When the failing file was built on bytes of an earlier try (a resumed or
/// already complete `.part`), it is first downloaded once more from the start. An existing
/// `<asset>` is replaced only by a verified file.
pub fn fetch(
    github: &GitHub,
    asset: &Asset,
    dir: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<PathBuf, UpdateError> {
    let expected = match &asset.sha256 {
        Some(hex) if valid_sha256(hex) => hex.to_ascii_lowercase(),
        _ => return Err(UpdateError::NoChecksum(asset.name.clone())),
    };
    if !safe_file_name(&asset.name) {
        return Err(UpdateError::BadResponse(format!("unsafe file name \"{}\"", asset.name)));
    }
    std::fs::create_dir_all(dir)?;
    let part = dir.join(format!("{}.part", asset.name));
    let target = dir.join(&asset.name);
    let total = asset.size;

    // Bytes kept from an earlier try may be wrong (another upload under the same name, a disk
    // error). When a file built on them fails its checks, it is downloaded once more from the
    // start; a fresh download that fails is reported.
    let mut fresh_try_done = false;
    loop {
        let reused = download_part(github, asset, &part, total, on_progress, cancel)?;
        let size = std::fs::metadata(&part)?.len();
        let problem = if size != total {
            Some(format!("size is {size} bytes, expected {total}"))
        } else if sha256_file(&part)? != expected {
            Some("SHA-256 does not match".to_string())
        } else {
            None
        };
        let Some(problem) = problem else { break };
        let _ = std::fs::remove_file(&part);
        if reused && !fresh_try_done {
            fresh_try_done = true;
            continue;
        }
        return Err(UpdateError::Integrity(problem));
    }
    // Rename replaces an existing file on both systems; the existing one was not verified by
    // this run, the new one was.
    std::fs::rename(&part, &target)?;
    on_progress(total, total);
    Ok(target)
}

/// Brings `part` to `total` bytes (resuming when the server allows it). Returns whether bytes
/// written before this call are part of the result.
fn download_part(
    github: &GitHub,
    asset: &Asset,
    part: &Path,
    total: u64,
    on_progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<bool, UpdateError> {
    let mut restarted = false;
    loop {
        let mut have = match std::fs::metadata(part) {
            Ok(m) if m.is_file() => m.len(),
            Ok(_) => return Err(UpdateError::Io(format!("{} is not a file", part.display()))),
            Err(_) => 0,
        };
        if have > total {
            std::fs::remove_file(part)?;
            have = 0;
        }
        if have == total && part.exists() {
            return Ok(true); // Complete from an earlier try: only the checks are left.
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(UpdateError::Cancelled);
        }
        let response = github.get_download(&asset.url, have)?;
        let (mut file, reused) = match response.status {
            206 if have > 0 => (OpenOptions::new().append(true).open(part)?, true),
            200 | 206 => {
                have = 0;
                (File::create(part)?, false)
            }
            416 => {
                let _ = std::fs::remove_file(part);
                if restarted {
                    return Err(UpdateError::Integrity("the server refused to resume the download".into()));
                }
                restarted = true;
                continue;
            }
            other => return Err(UpdateError::Http(format!("HTTP {other}"))),
        };
        if response.content_length.is_some_and(|len| len > total) {
            drop(file);
            let _ = std::fs::remove_file(part);
            return Err(UpdateError::Integrity(format!(
                "the server's file is larger than the {total} bytes GitHub lists"
            )));
        }
        on_progress(have, total);
        let mut body = response.body;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if cancel.load(Ordering::Relaxed) {
                file.sync_all()?;
                return Err(UpdateError::Cancelled);
            }
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let _ = file.sync_all();
                    return Err(UpdateError::Network(e.to_string()));
                }
            };
            if have + n as u64 > total {
                drop(file);
                let _ = std::fs::remove_file(part);
                return Err(UpdateError::Integrity(format!("the server sent more than the {total} bytes GitHub lists")));
            }
            file.write_all(&buf[..n])?;
            have += n as u64;
            on_progress(have, total);
        }
        file.sync_all()?;
        drop(file);
        if have < total {
            return Err(UpdateError::Network(format!(
                "the download stopped at {have} of {total} bytes; try again to continue"
            )));
        }
        return Ok(reused);
    }
}

/// Downloads a signature asset (at most 64 KiB) and checks `file` against it with the minisign
/// public key `public_key` (base64 "RW...").
pub fn verify_signature(github: &GitHub, signature: &Asset, file: &Path, public_key: &str) -> Result<(), UpdateError> {
    use minisign_verify::{PublicKey, Signature};
    let key = PublicKey::from_base64(public_key.trim())
        .map_err(|_| UpdateError::Signature("the manifest's signing key is not valid".into()))?;
    if signature.size > MAX_SIGNATURE_BYTES {
        return Err(UpdateError::Signature("the signature file is too large".into()));
    }
    let response = github.get_download(&signature.url, 0).map_err(|e| match e {
        UpdateError::Http(m) => UpdateError::Signature(format!("the signature could not be downloaded: {m}")),
        other => other,
    })?;
    if response.status != 200 {
        return Err(UpdateError::Signature(format!("the signature could not be downloaded (HTTP {})", response.status)));
    }
    let mut bytes = Vec::new();
    response
        .body
        .take(MAX_SIGNATURE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    if bytes.len() as u64 > MAX_SIGNATURE_BYTES {
        return Err(UpdateError::Signature("the signature file is too large".into()));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| UpdateError::Signature("the signature file is not readable".into()))?;
    let sig = Signature::decode(&text).map_err(|_| UpdateError::Signature("the signature file is not readable".into()))?;
    let mut verifier = key.verify_stream(&sig).map_err(signature_error)?;
    let mut input = File::open(file)?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        verifier.update(&buf[..n]);
    }
    verifier.finalize().map_err(signature_error)
}

fn signature_error(e: minisign_verify::Error) -> UpdateError {
    use minisign_verify::Error as E;
    UpdateError::Signature(
        match e {
            E::UnexpectedKeyId => "signed with a different key",
            E::UnexpectedAlgorithm | E::UnsupportedAlgorithm | E::UnsupportedLegacyMode => {
                "unsupported signature type"
            }
            E::InvalidSignature => "the signature does not match the file",
            _ => "the signature could not be checked",
        }
        .into(),
    )
}

/// Lower-case hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 15)] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_server::{Route, Server};

    fn data(len: usize) -> Vec<u8> {
        // Deterministic, not repetitive enough to hide offset mistakes.
        let mut x: u32 = 0x1234_5678;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect()
    }

    fn sha(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    fn asset_for(server: &Server, name: &str, body: &[u8]) -> Asset {
        Asset { name: name.into(), size: body.len() as u64, url: server.url(&format!("/dl/{name}")), sha256: Some(sha(body)) }
    }

    fn run(gh: &GitHub, asset: &Asset, dir: &Path) -> (Result<PathBuf, UpdateError>, Vec<(u64, u64)>) {
        let mut progress = Vec::new();
        let result = fetch(gh, asset, dir, &mut |d, t| progress.push((d, t)), &AtomicBool::new(false));
        (result, progress)
    }

    #[test]
    fn sha256_of_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("abc");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256_file(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn space_is_checked_on_the_nearest_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("a").join("b");
        check_space(&missing, 1).unwrap();
        match check_space(&missing, u64::MAX) {
            Err(UpdateError::DiskSpace { needed_mb, free_mb }) => {
                assert_eq!(needed_mb, u64::MAX.div_ceil(MIB));
                assert!(free_mb < needed_mb);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(space_needed(10), 30 + SPACE_MARGIN);
        assert_eq!(space_needed(u64::MAX), u64::MAX);
    }

    #[test]
    fn downloads_and_verifies() {
        let server = Server::start();
        let body = data(200_000);
        server.route("/dl/game.zip", Route::file(body.clone()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads").join("v1");
        let asset = asset_for(&server, "game.zip", &body);
        let (result, progress) = run(&gh, &asset, &downloads);
        let path = result.unwrap();
        assert_eq!(path, downloads.join("game.zip"));
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(!downloads.join("game.zip.part").exists());
        assert_eq!(progress.last(), Some(&(200_000, 200_000)));
        assert!(progress.windows(2).all(|w| w[0].0 <= w[1].0));
        assert!(server.requests()[0].header("range").is_none());
    }

    #[test]
    fn no_checksum_is_refused_before_any_request() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        let mut asset = asset_for(&server, "game.zip", b"x");
        for bad in [None, Some("abc".to_string()), Some("z".repeat(64)), Some(format!("{}0", sha(b"x")))] {
            asset.sha256 = bad;
            assert!(matches!(run(&gh, &asset, dir.path()).0, Err(UpdateError::NoChecksum(n)) if n == "game.zip"));
        }
        assert_eq!(server.count(), 0);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing was written");
    }

    #[test]
    fn unsafe_names_are_refused() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        for name in ["../x.zip", "a/b.zip", "a\\b.zip", ".x", "c:x.zip", ""] {
            let asset = asset_for(&server, name, b"x");
            assert!(run(&gh, &asset, dir.path()).0.is_err(), "{name}");
        }
        assert_eq!(server.count(), 0);
    }

    #[test]
    fn resumes_with_range() {
        let server = Server::start();
        let body = data(150_000);
        server.route("/dl/game.zip", Route::file(body.clone()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.zip.part"), &body[..100_000]).unwrap();
        let (result, progress) = run(&gh, &asset_for(&server, "game.zip", &body), dir.path());
        assert_eq!(std::fs::read(result.unwrap()).unwrap(), body);
        assert_eq!(server.requests()[0].header("range"), Some("bytes=100000-"));
        assert_eq!(progress.first(), Some(&(100_000, 150_000)));
    }

    #[test]
    fn restarts_when_the_server_ignores_range() {
        let server = Server::start();
        let body = data(90_000);
        server.route("/dl/game.zip", Route::ok(body.clone()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.zip.part"), vec![0xEEu8; 5_000]).unwrap();
        let (result, _) = run(&gh, &asset_for(&server, "game.zip", &body), dir.path());
        assert_eq!(std::fs::read(result.unwrap()).unwrap(), body);
        assert_eq!(server.requests()[0].header("range"), Some("bytes=5000-"));
        assert_eq!(server.count(), 1);
    }

    #[test]
    fn restarts_once_on_416() {
        let server = Server::start();
        let body = data(1_000);
        server.route("/dl/game.zip", Route::file(body[..400].to_vec()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.zip.part"), &body[..500]).unwrap();
        let (result, _) = run(&gh, &asset_for(&server, "game.zip", &body), dir.path());
        assert!(matches!(result, Err(UpdateError::Network(_))), "{result:?}");
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].header("range"), Some("bytes=500-"));
        assert!(requests[1].header("range").is_none(), "restarted from the beginning");
    }

    /// A `.part` left by an earlier try with wrong bytes (a different upload, a disk error)
    /// fails the hash after resuming; the download then starts over once instead of failing
    /// every later try. The result is still only a verified file.
    #[test]
    fn a_corrupt_part_is_downloaded_again_once() {
        let server = Server::start();
        let body = data(90_000);
        server.route("/dl/game.zip", Route::file(body.clone()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.zip.part"), vec![0xEEu8; 5_000]).unwrap();
        let (result, _) = run(&gh, &asset_for(&server, "game.zip", &body), dir.path());
        assert_eq!(std::fs::read(result.unwrap()).unwrap(), body);
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].header("range"), Some("bytes=5000-"));
        assert!(requests[1].header("range").is_none(), "started over");

        // A complete but corrupt .part is fetched again too.
        std::fs::remove_file(dir.path().join("game.zip")).unwrap();
        let mut bad = body.clone();
        bad[10] ^= 1;
        std::fs::write(dir.path().join("game.zip.part"), &bad).unwrap();
        let (result, _) = run(&gh, &asset_for(&server, "game.zip", &body), dir.path());
        assert_eq!(std::fs::read(result.unwrap()).unwrap(), body);

        // A server whose file never matches fails after one fresh try, and keeps nothing.
        let mut asset = asset_for(&server, "game.zip", &body);
        asset.sha256 = Some(sha(b"other"));
        std::fs::write(dir.path().join("game.zip.part"), &body[..1_000]).unwrap();
        let before = server.count();
        assert!(matches!(run(&gh, &asset, dir.path()).0, Err(UpdateError::Integrity(_))));
        assert_eq!(server.count() - before, 2);
        assert!(!dir.path().join("game.zip.part").exists());
    }

    #[test]
    fn a_part_larger_than_the_asset_is_discarded() {
        let server = Server::start();
        let body = data(1_000);
        server.route("/dl/game.zip", Route::file(body.clone()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.zip.part"), data(2_000)).unwrap();
        let (result, _) = run(&gh, &asset_for(&server, "game.zip", &body), dir.path());
        assert_eq!(std::fs::read(result.unwrap()).unwrap(), body);
        assert!(server.requests()[0].header("range").is_none());
    }

    #[test]
    fn a_complete_part_is_only_checked() {
        let server = Server::start();
        let body = data(1_000);
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.zip.part"), &body).unwrap();
        let (result, _) = run(&gh, &asset_for(&server, "game.zip", &body), dir.path());
        assert_eq!(std::fs::read(result.unwrap()).unwrap(), body);
        assert_eq!(server.count(), 0);
    }

    #[test]
    fn wrong_hash_deletes_the_part_and_keeps_an_older_file() {
        let server = Server::start();
        let body = data(70_000);
        server.route("/dl/game.zip", Route::file(body.clone()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.zip"), b"older").unwrap();
        let mut asset = asset_for(&server, "game.zip", &body);
        asset.sha256 = Some(sha(b"something else"));
        assert!(matches!(run(&gh, &asset, dir.path()).0, Err(UpdateError::Integrity(_))));
        assert!(!dir.path().join("game.zip.part").exists());
        assert_eq!(std::fs::read(dir.path().join("game.zip")).unwrap(), b"older");

        asset.sha256 = Some(sha(&body).to_ascii_uppercase());
        run(&gh, &asset, dir.path()).0.unwrap();
        assert_eq!(std::fs::read(dir.path().join("game.zip")).unwrap(), body, "replaced after verification");
    }

    #[test]
    fn oversize_bodies_are_refused() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        let body = data(100_000);
        let mut asset = asset_for(&server, "game.zip", &body[..50_000]);
        // Declared by Content-Length.
        server.route("/dl/game.zip", Route::ok(body.clone()));
        assert!(matches!(run(&gh, &asset, dir.path()).0, Err(UpdateError::Integrity(_))));
        assert!(!dir.path().join("game.zip.part").exists());
        // Only noticed while streaming.
        server.route("/dl/game.zip", Route { no_length: true, ..Route::ok(body.clone()) });
        assert!(matches!(run(&gh, &asset, dir.path()).0, Err(UpdateError::Integrity(_))));
        assert!(!dir.path().join("game.zip.part").exists());
        // A size of 0 with data sent.
        asset.size = 0;
        assert!(matches!(run(&gh, &asset, dir.path()).0, Err(UpdateError::Integrity(_))));
    }

    #[test]
    fn short_bodies_keep_the_part_for_resuming() {
        let server = Server::start();
        let body = data(100_000);
        server.route("/dl/game.zip", Route { no_length: true, ..Route::ok(body[..30_000].to_vec()) });
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        let asset = asset_for(&server, "game.zip", &body);
        assert!(matches!(run(&gh, &asset, dir.path()).0, Err(UpdateError::Network(_))));
        assert_eq!(std::fs::metadata(dir.path().join("game.zip.part")).unwrap().len(), 30_000);
        server.route("/dl/game.zip", Route::file(body.clone()));
        assert_eq!(std::fs::read(run(&gh, &asset, dir.path()).0.unwrap()).unwrap(), body);
    }

    #[test]
    fn cancel_keeps_the_part_and_the_next_try_resumes() {
        let server = Server::start();
        let body = data(600_000);
        server.route("/dl/game.zip", Route::file(body.clone()));
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        let asset = asset_for(&server, "game.zip", &body);
        let cancel = AtomicBool::new(false);
        let result = fetch(&gh, &asset, dir.path(), &mut |done, _| {
            if done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        }, &cancel);
        assert!(matches!(result, Err(UpdateError::Cancelled)));
        let part = dir.path().join("game.zip.part");
        let kept = std::fs::metadata(&part).unwrap().len();
        assert!(kept > 0 && kept < body.len() as u64, "{kept}");
        assert!(!dir.path().join("game.zip").exists());

        let (result, _) = run(&gh, &asset, dir.path());
        assert_eq!(std::fs::read(result.unwrap()).unwrap(), body);
        assert_eq!(server.requests()[1].header("range"), Some(format!("bytes={kept}-").as_str()));

        // Cancelled before starting: no request.
        let before = server.count();
        std::fs::remove_file(dir.path().join("game.zip")).unwrap();
        let result = fetch(&gh, &asset, dir.path(), &mut |_, _| {}, &AtomicBool::new(true));
        assert!(matches!(result, Err(UpdateError::Cancelled)));
        assert_eq!(server.count(), before);
    }

    // ---- signatures ----

    struct Signed {
        server: Server,
        gh: GitHub,
        dir: tempfile::TempDir,
        file: PathBuf,
        key: String,
        sig_asset: Asset,
    }

    fn keypair() -> minisign::KeyPair {
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap()
    }

    fn sign(kp: &minisign::KeyPair, bytes: &[u8]) -> String {
        minisign::sign(Some(&kp.pk), &kp.sk, std::io::Cursor::new(bytes), Some("trusted"), Some("untrusted"))
            .unwrap()
            .into_string()
    }

    fn signed_setup(signature_text: Option<String>) -> Signed {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("game.zip");
        std::fs::write(&file, data(150_000)).unwrap();
        let kp = keypair();
        let sig = signature_text.unwrap_or_else(|| sign(&kp, &std::fs::read(&file).unwrap()));
        server.route("/dl/game.zip.minisig", Route::ok(sig.clone()));
        let sig_asset = Asset {
            name: "game.zip.minisig".into(),
            size: sig.len() as u64,
            url: server.url("/dl/game.zip.minisig"),
            sha256: None,
        };
        Signed { server, gh, dir, file, key: kp.pk.to_base64(), sig_asset }
    }

    fn signature_reason(result: Result<(), UpdateError>) -> String {
        match result {
            Err(UpdateError::Signature(reason)) => reason,
            other => panic!("expected a signature error, got {other:?}"),
        }
    }

    #[test]
    fn good_signature_verifies() {
        let s = signed_setup(None);
        assert!(s.key.starts_with("RW"));
        verify_signature(&s.gh, &s.sig_asset, &s.file, &s.key).unwrap();
        let _ = &s.dir;
    }

    #[test]
    fn changed_file_fails() {
        let s = signed_setup(None);
        let mut bytes = std::fs::read(&s.file).unwrap();
        bytes[1234] ^= 1;
        std::fs::write(&s.file, bytes).unwrap();
        let reason = signature_reason(verify_signature(&s.gh, &s.sig_asset, &s.file, &s.key));
        assert_eq!(reason, "the signature does not match the file");
    }

    #[test]
    fn other_key_fails() {
        let s = signed_setup(None);
        let other = keypair().pk.to_base64();
        let reason = signature_reason(verify_signature(&s.gh, &s.sig_asset, &s.file, &other));
        assert_eq!(reason, "signed with a different key");
        signature_reason(verify_signature(&s.gh, &s.sig_asset, &s.file, "not a key"));
    }

    #[test]
    fn missing_or_bad_signature_files_fail() {
        let s = signed_setup(Some("this is not a minisign signature".into()));
        signature_reason(verify_signature(&s.gh, &s.sig_asset, &s.file, &s.key));

        let mut missing = s.sig_asset.clone();
        missing.url = s.server.url("/dl/nothing.minisig");
        signature_reason(verify_signature(&s.gh, &missing, &s.file, &s.key));

        let mut huge = s.sig_asset.clone();
        huge.size = MAX_SIGNATURE_BYTES + 1;
        let before = s.server.count();
        signature_reason(verify_signature(&s.gh, &huge, &s.file, &s.key));
        assert_eq!(s.server.count(), before, "too large: not downloaded");

        s.server.route("/dl/game.zip.minisig", Route::ok(vec![b'a'; MAX_SIGNATURE_BYTES as usize + 10]));
        assert_eq!(signature_reason(verify_signature(&s.gh, &s.sig_asset, &s.file, &s.key)), "the signature file is too large");
    }
}
