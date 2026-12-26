//! Signs a release file (`SHA256SUMS`) in the minisign format, for the release workflow.
//!
//! - The key is the text of a minisign secret key file made without a password (Ed25519, which
//!   every minisign version and `minisign-verify` can check). The workflow passes it from its
//!   secret through an environment variable; it never appears on a command line or in an error.
//! - The signature is checked with the key's own public key, and with the published public key
//!   when one is given, before it gets its final name `<file>.minisig`. A failed check leaves no
//!   signature file: there is never a signature that does not verify.

use std::path::{Path, PathBuf};

use minisign::{KeyAlgorithm, PublicKey, SecretKey, SecretKeyBox, SignatureBox};

/// The signature file suffix (minisign's default).
pub const SIG_SUFFIX: &str = ".minisig";

/// A file signed by [`sign_file`].
#[derive(Debug)]
pub struct Signed {
    /// `<file>.minisig`.
    pub signature: PathBuf,
    /// The public key (base64 line) the signature verifies with.
    pub public_key: String,
}

/// The secret key from a key file's text (its comment line is optional). Errors never quote the
/// text.
fn secret_key(text: &str) -> Result<SecretKey, String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let encoded = match lines.as_slice() {
        [only] => *only,
        [comment, encoded] if comment.starts_with("untrusted comment:") => *encoded,
        [] => return Err("the signing key is empty".into()),
        _ => return Err("the signing key is not a minisign secret key file (expected a comment line and a key line)".into()),
    };
    let boxed = SecretKeyBox::from_string(&format!("untrusted comment: release key\n{encoded}\n"))
        .map_err(|_| "the signing key cannot be read".to_string())?;
    let sk = boxed.into_unencrypted_secret_key().map_err(|_| {
        "the signing key cannot be used: it must be a minisign secret key made without a password \
         (for example `minisign -G -W`)"
            .to_string()
    })?;
    if sk.algorithm() != KeyAlgorithm::Ed25519 {
        return Err(format!(
            "the signing key is {}; use an Ed25519 key, which every minisign version can verify",
            sk.algorithm()
        ));
    }
    Ok(sk)
}

/// Signs `file` with `secret_key_text` and writes `<file>.minisig` (see the module docs).
/// `expected_public_key`, if given, is the published public key (base64 line, or a public key
/// file's text); the secret key must belong to it.
pub fn sign_file(file: &Path, secret_key_text: &str, trusted_comment: &str, expected_public_key: Option<&str>) -> Result<Signed, String> {
    if trusted_comment.contains(['\r', '\n']) {
        return Err("the trusted comment must be one line".into());
    }
    let sk = secret_key(secret_key_text)?;
    let pk = PublicKey::from_secret_key(&sk).map_err(|e| format!("the signing key is damaged: {e}"))?;
    if let Some(expected) = expected_public_key {
        let line = expected
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
            .ok_or("the expected public key is empty")?;
        let expected = PublicKey::from_base64(line).map_err(|e| format!("the expected public key cannot be read: {e}"))?;
        if expected != pk {
            return Err("the signing key does not belong to the expected public key".into());
        }
    }
    let data = std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let sig = minisign::sign(Some(&pk), &sk, data.as_slice(), Some(trusted_comment), None)
        .map_err(|e| format!("signing {} failed: {e}", file.display()))?;
    let text = sig.into_string();

    let mut name = file.file_name().ok_or("the file to sign has no name")?.to_os_string();
    name.push(SIG_SUFFIX);
    let signature = file.with_file_name(&name);
    name.push(".partial");
    let partial = file.with_file_name(name);
    let checked = std::fs::write(&partial, &text)
        .map_err(|e| format!("cannot write {}: {e}", partial.display()))
        .and_then(|()| verify(&partial, &data, &pk))
        .and_then(|()| std::fs::rename(&partial, &signature).map_err(|e| format!("cannot move {}: {e}", partial.display())));
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    Ok(Signed { signature, public_key: pk.to_base64() })
}

/// Reads the written signature back and verifies it.
fn verify(sig_path: &Path, data: &[u8], pk: &PublicKey) -> Result<(), String> {
    let text = std::fs::read_to_string(sig_path).map_err(|e| format!("cannot read {}: {e}", sig_path.display()))?;
    let sig = SignatureBox::from_string(&text).map_err(|e| format!("the written signature cannot be read: {e}"))?;
    minisign::verify(pk, &sig, std::io::Cursor::new(data), true, false, false).map_err(|e| format!("the written signature does not verify: {e}"))
}
