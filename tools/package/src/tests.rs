use super::*;
use std::collections::BTreeSet;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Inputs with a stand-in program and notices file in `tmp`.
fn inputs(tmp: &Path, version: &str) -> Inputs {
    let binary = tmp.join("built-program");
    std::fs::write(&binary, b"not a real program, only bytes to package").unwrap();
    let notices = tmp.join("notices.txt");
    std::fs::write(&notices, "Third-party notices for the test\n").unwrap();
    Inputs { repo: repo(), binary, version: version.into(), notices: Some(notices) }
}

fn adapter_paths() -> Vec<String> {
    walk(&repo().join("adapters")).unwrap().into_iter().map(|(rel, _)| format!("adapters/{rel}")).collect()
}

fn file_paths(entries: &[Entry], prefix: &str) -> BTreeSet<String> {
    entries.iter().filter(|e| !e.is_dir()).map(|e| e.path.strip_prefix(&format!("{prefix}/")).unwrap().to_string()).collect()
}

#[test]
fn version_rules() {
    for ok in ["0.1.0", "1.2.3-rc.1", "2.0.0+build.5"] {
        assert!(validate_version(ok).is_ok(), "{ok}");
    }
    for bad in ["", "v1.0.0", "1.0 beta", "../1", "1/2", "1..2", &"1".repeat(65)] {
        assert!(validate_version(bad).is_err(), "{bad}");
    }
}

#[test]
fn mtime_resolution() {
    assert_eq!(resolve_mtime(None, None).unwrap(), DEFAULT_MTIME);
    assert_eq!(resolve_mtime(None, Some("")).unwrap(), DEFAULT_MTIME);
    assert_eq!(resolve_mtime(None, Some("1700000000")).unwrap(), 1_700_000_000);
    assert_eq!(resolve_mtime(Some("1800000000"), Some("1700000000")).unwrap(), 1_800_000_000);
    assert!(resolve_mtime(Some("12"), None).is_err(), "before 1980");
    assert!(resolve_mtime(Some("soon"), None).is_err());
}

#[test]
fn civil_time_conversion() {
    assert_eq!(civil_from_unix(DEFAULT_MTIME), (1980, 1, 1, 0, 0, 0));
    assert_eq!(civil_from_unix(1_700_000_000), (2023, 11, 14, 22, 13, 20));
    assert_eq!(civil_from_unix(951_782_400), (2000, 2, 29, 0, 0, 0));
    for t in [DEFAULT_MTIME, 951_782_400, 1_700_000_000, 1_797_379_199] {
        let (y, mo, d, h, mi, s) = civil_from_unix(t);
        assert_eq!(unix_from_civil(y, mo, d, h, mi, s), t);
    }
}

#[test]
fn windows_zip_holds_exactly_the_program_docs_notices_and_adapters() {
    let tmp = tempfile::tempdir().unwrap();
    let inputs = inputs(tmp.path(), "0.1.0");
    let zip = make_archive(Platform::Windows, &inputs, &tmp.path().join("out"), 1_700_000_000).unwrap();
    assert_eq!(zip.file_name().unwrap(), "recomp-hub-0.1.0-windows-x64.zip");
    let listed = list_zip(&zip).unwrap();
    let prefix = "recomp-hub-0.1.0-windows-x64";
    let mut expected: BTreeSet<String> =
        ["recomp-hub.exe", "LICENSE", "README.md", "CHANGELOG.md", NOTICES_NAME].iter().map(|s| s.to_string()).collect();
    expected.extend(adapter_paths());
    assert_eq!(file_paths(&listed, prefix), expected);
    assert!(listed.iter().all(|e| e.path.starts_with(&format!("{prefix}/"))), "one top-level folder");
    assert!(listed.iter().all(|e| e.mtime == 1_700_000_000));
    let exe = listed.iter().find(|e| e.path.ends_with("/recomp-hub.exe")).unwrap();
    assert_eq!(exe.mode, 0o755);
    assert_eq!(exe.size, std::fs::metadata(&inputs.binary).unwrap().len());
    assert!(!tmp.path().join("out/recomp-hub-0.1.0-windows-x64.zip.partial").exists());
}

#[test]
fn linux_tar_gz_holds_desktop_integration_and_modes() {
    let tmp = tempfile::tempdir().unwrap();
    let inputs = inputs(tmp.path(), "0.1.0");
    let tgz = make_archive(Platform::Linux, &inputs, &tmp.path().join("out"), DEFAULT_MTIME).unwrap();
    assert_eq!(tgz.file_name().unwrap(), "recomp-hub-0.1.0-linux-x64.tar.gz");
    let listed = list_tar_gz(&tgz).unwrap();
    let prefix = "recomp-hub-0.1.0-linux-x64";
    let mut expected: BTreeSet<String> =
        ["recomp-hub", "LICENSE", "README.md", "CHANGELOG.md", NOTICES_NAME].iter().map(|s| s.to_string()).collect();
    expected.extend(adapter_paths());
    expected.insert(format!("share/applications/{APP_ID}.desktop"));
    expected.insert(format!("share/metainfo/{APP_ID}.metainfo.xml"));
    expected.insert(format!("share/icons/hicolor/scalable/apps/{APP_ID}.svg"));
    for size in ICON_SIZES {
        expected.insert(format!("share/icons/hicolor/{size}x{size}/apps/{APP_ID}.png"));
    }
    assert_eq!(file_paths(&listed, prefix), expected);
    for e in &listed {
        let want = if e.is_dir() || e.path == format!("{prefix}/recomp-hub") { 0o755 } else { 0o644 };
        assert_eq!(e.mode, want, "{}", e.path);
        assert_eq!(e.mtime, DEFAULT_MTIME);
    }
}

#[test]
fn entries_are_sorted_and_every_folder_comes_before_its_files() {
    let tmp = tempfile::tempdir().unwrap();
    let inputs = inputs(tmp.path(), "0.1.0");
    for platform in [Platform::Windows, Platform::Linux] {
        let path = make_archive(platform, &inputs, &tmp.path().join("out"), DEFAULT_MTIME).unwrap();
        let listed = if platform == Platform::Windows { list_zip(&path).unwrap() } else { list_tar_gz(&path).unwrap() };
        let names: Vec<&String> = listed.iter().map(|e| &e.path).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "{platform:?}");
        for (i, e) in listed.iter().enumerate() {
            let trimmed = e.path.trim_end_matches('/');
            if let Some((parent, _)) = trimmed.rsplit_once('/') {
                let parent = format!("{parent}/");
                let at = listed.iter().position(|p| p.path == parent).unwrap_or_else(|| panic!("no folder entry {parent}"));
                assert!(at < i);
            }
        }
    }
}

/// The same inputs give the same bytes, whatever the source files' own times are.
#[test]
fn archives_are_reproducible() {
    let tmp = tempfile::tempdir().unwrap();
    let inputs = inputs(tmp.path(), "0.1.0");
    for platform in [Platform::Windows, Platform::Linux] {
        let a = make_archive(platform, &inputs, &tmp.path().join("a"), 1_700_000_000).unwrap();
        // Rewrite the program so its file time changes; the content stays.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let bytes = std::fs::read(&inputs.binary).unwrap();
        std::fs::write(&inputs.binary, bytes).unwrap();
        let b = make_archive(platform, &inputs, &tmp.path().join("b"), 1_700_000_000).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap(), "{platform:?}");
        let c = make_archive(platform, &inputs, &tmp.path().join("c"), 1_700_000_002).unwrap();
        assert_ne!(std::fs::read(&a).unwrap(), std::fs::read(&c).unwrap(), "the time is really stored");
    }
}

#[test]
fn odd_times_are_rounded_or_refused_because_zip_has_two_second_steps() {
    assert_eq!(resolve_mtime(Some("1700000001"), None).unwrap(), 1_700_000_000);
    let tmp = tempfile::tempdir().unwrap();
    let inputs = inputs(tmp.path(), "0.1.0");
    assert!(make_archive(Platform::Windows, &inputs, &tmp.path().join("out"), 1_700_000_001).is_err());
    assert!(make_archive(Platform::Linux, &inputs, &tmp.path().join("out"), 12).is_err());
}

#[test]
fn missing_inputs_are_errors_and_leave_no_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let mut inputs = inputs(tmp.path(), "0.1.0");
    inputs.binary = tmp.path().join("missing.exe");
    let out = tmp.path().join("out");
    let err = make_archive(Platform::Windows, &inputs, &out, DEFAULT_MTIME).unwrap_err();
    assert!(err.contains("missing.exe"), "{err}");
    assert!(!out.join("recomp-hub-0.1.0-windows-x64.zip").exists());

    let mut inputs = self::inputs(tmp.path(), "0.1.0");
    inputs.notices = Some(tmp.path().join("no-notices.txt"));
    assert!(make_archive(Platform::Linux, &inputs, &out, DEFAULT_MTIME).is_err());

    let inputs = self::inputs(tmp.path(), "1 0");
    assert!(make_archive(Platform::Linux, &inputs, &out, DEFAULT_MTIME).is_err());
}

#[test]
fn notices_are_optional_for_local_packages() {
    let tmp = tempfile::tempdir().unwrap();
    let mut inputs = inputs(tmp.path(), "0.1.0");
    inputs.notices = None;
    let files = plan(Platform::Windows, &inputs).unwrap();
    assert!(!files.iter().any(|f| f.path == NOTICES_NAME));
}

#[cfg(unix)]
#[test]
fn links_in_adapters_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("adapters");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.join("link.toml")).unwrap();
    assert!(walk(&dir).unwrap_err().contains("link"));
}

#[test]
fn sums_cover_every_asset_sorted_and_skip_signatures() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("b.zip"), b"abc").unwrap();
    std::fs::write(tmp.path().join("a.tar.gz"), b"").unwrap();
    std::fs::write(tmp.path().join("SHA256SUMS.minisig"), b"sig").unwrap();
    std::fs::write(tmp.path().join(SUMS_NAME), b"old").unwrap();
    std::fs::create_dir(tmp.path().join("folder")).unwrap();
    let text = write_sums(tmp.path()).unwrap();
    assert_eq!(
        text,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  a.tar.gz\n\
         ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  b.zip\n"
    );
    assert_eq!(std::fs::read_to_string(tmp.path().join(SUMS_NAME)).unwrap(), text);
}

#[test]
fn sums_refuse_an_empty_folder() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(write_sums(tmp.path()).is_err());
}

#[test]
fn appdir_has_the_appimage_layout() {
    let tmp = tempfile::tempdir().unwrap();
    let inputs = inputs(tmp.path(), "0.1.0");
    let appdir = tmp.path().join("AppDir");
    let written = make_appdir(&inputs, &appdir).unwrap();
    for must in [
        "AppRun".to_string(),
        ".DirIcon".to_string(),
        format!("{APP_ID}.desktop"),
        format!("{APP_ID}.png"),
        "usr/bin/recomp-hub".to_string(),
        format!("usr/share/applications/{APP_ID}.desktop"),
        format!("usr/share/metainfo/{APP_ID}.appdata.xml"),
        format!("usr/share/icons/hicolor/256x256/apps/{APP_ID}.png"),
        "usr/share/doc/recomp-hub/LICENSE".to_string(),
        format!("usr/share/doc/recomp-hub/{NOTICES_NAME}"),
    ] {
        assert!(written.contains(&must), "{must} missing from {written:?}");
        assert!(appdir.join(&must).is_file(), "{must} not on disk");
    }
    assert_eq!(std::fs::read_to_string(appdir.join("AppRun")).unwrap(), APPRUN);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for exe in ["AppRun", "usr/bin/recomp-hub"] {
            assert_eq!(std::fs::metadata(appdir.join(exe)).unwrap().permissions().mode() & 0o777, 0o755, "{exe}");
        }
    }
    assert!(make_appdir(&inputs, &appdir).is_err(), "an existing AppDir is not overwritten");
}

#[test]
fn exe_check_refuses_files_that_are_not_programs_with_resources() {
    assert!(pe::check(b"", "0.1.0").unwrap_err().contains("MZ"));
    assert!(pe::check(b"MZ\0\0", "0.1.0").is_err());
    let mut fake = vec![0u8; 0x100];
    fake[0..2].copy_from_slice(b"MZ");
    fake[0x3C] = 0x80;
    fake[0x80..0x84].copy_from_slice(b"PE\0\0");
    assert!(pe::check(&fake, "0.1.0").is_err(), "a PE without a 64-bit optional header");
}

/// This test program itself has no icon or manifest from build.rs, so the check must fail on
/// it (Windows only: elsewhere the test program is not a PE file).
#[cfg(windows)]
#[test]
fn exe_check_fails_on_a_program_without_recomp_hub_resources() {
    let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    assert!(pe::check(&me, "0.1.0").is_err());
}

// ---- Desktop integration files (offline validation; CI also runs appstreamcli) ----

fn desktop_file() -> String {
    std::fs::read_to_string(repo().join(format!("packaging/linux/{APP_ID}.desktop"))).unwrap()
}

#[test]
fn desktop_file_follows_the_specification() {
    let text = desktop_file();
    assert!(!text.contains('\r'), "LF line ends");
    let mut lines = text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#'));
    assert_eq!(lines.next(), Some("[Desktop Entry]"));
    let known = ["Type", "Name", "GenericName", "Comment", "Exec", "Icon", "Terminal", "Categories", "Keywords"];
    let mut keys = BTreeSet::new();
    let mut get = std::collections::BTreeMap::new();
    for line in lines {
        let (k, v) = line.split_once('=').unwrap_or_else(|| panic!("not key=value: {line}"));
        assert!(!line.starts_with('['), "only one group");
        assert!(known.contains(&k), "unknown key {k}");
        assert!(keys.insert(k), "duplicate key {k}");
        get.insert(k, v);
    }
    assert_eq!(get["Type"], "Application");
    assert_eq!(get["Name"], "Recomp Hub");
    assert_eq!(get["Exec"], "recomp-hub");
    assert_eq!(get["Icon"], APP_ID);
    assert_eq!(get["Terminal"], "false");
    for list in ["Categories", "Keywords"] {
        assert!(get[list].ends_with(';'), "{list} ends with ;");
    }
    assert!(get["Categories"].split(';').any(|c| c == "Game"));
}

#[test]
fn metainfo_matches_the_app_id_license_and_desktop_file() {
    let text = std::fs::read_to_string(repo().join(format!("packaging/linux/{APP_ID}.metainfo.xml"))).unwrap();
    let doc = roxmltree::Document::parse(&text).expect("well-formed XML");
    let root = doc.root_element();
    assert_eq!(root.tag_name().name(), "component");
    assert_eq!(root.attribute("type"), Some("desktop-application"));
    let child = |name: &str| root.children().find(|n| n.has_tag_name(name)).unwrap_or_else(|| panic!("<{name}> missing"));
    assert_eq!(child("id").text(), Some(APP_ID));
    assert_eq!(child("metadata_license").text(), Some("CC0-1.0"));
    let workspace = std::fs::read_to_string(repo().join("Cargo.toml")).unwrap();
    let license = child("project_license").text().unwrap();
    assert!(workspace.contains(&format!("license = \"{license}\"")), "project_license is the workspace license");
    assert_eq!(child("name").text(), Some("Recomp Hub"));
    assert!(!child("summary").text().unwrap().ends_with('.'));
    assert!(child("description").children().any(|n| n.has_tag_name("p")));
    let launchable = child("launchable");
    assert_eq!(launchable.attribute("type"), Some("desktop-id"));
    assert_eq!(launchable.text(), Some(format!("{APP_ID}.desktop").as_str()));
    let binary = child("provides").children().find(|n| n.has_tag_name("binary")).unwrap();
    assert_eq!(binary.text(), Some("recomp-hub"));
    assert!(desktop_file().contains("Exec=recomp-hub\n"), "the desktop file starts the provided binary");
    assert!(root.children().any(|n| n.has_tag_name("content_rating")));
    for url in root.children().filter(|n| n.has_tag_name("url")) {
        assert!(url.text().unwrap().starts_with("https://"), "https links only");
    }
}

/// Every released version in CHANGELOG.md (`## [x.y.z] - date`) has a `<release>` entry, so
/// software centers show the same history.
#[test]
fn metainfo_releases_match_the_changelog() {
    let changelog = std::fs::read_to_string(repo().join("CHANGELOG.md")).unwrap();
    let released: BTreeSet<String> = changelog
        .lines()
        .filter_map(|l| l.strip_prefix("## ["))
        .filter_map(|l| l.split_once(']'))
        .filter(|(v, _)| *v != "Unreleased")
        .map(|(v, _)| v.to_string())
        .collect();
    let text = std::fs::read_to_string(repo().join(format!("packaging/linux/{APP_ID}.metainfo.xml"))).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let listed: BTreeSet<String> =
        doc.descendants().filter(|n| n.has_tag_name("release")).filter_map(|n| n.attribute("version")).map(String::from).collect();
    assert_eq!(listed, released);
}

#[test]
fn changelog_has_an_unreleased_section_first() {
    let changelog = std::fs::read_to_string(repo().join("CHANGELOG.md")).unwrap();
    let first = changelog.lines().find(|l| l.starts_with("## ")).unwrap();
    assert_eq!(first, "## [Unreleased]");
}

// ---- Signing SHA256SUMS (minisign format) ----

/// A new key pair as the release workflow stores it: the secret key file's text (no password)
/// and the public key's base64 line.
fn test_key(alg: minisign::KeyAlgorithm) -> (String, String) {
    let kp = minisign::KeyPair::generate_unencrypted_keypair(alg).unwrap();
    (kp.sk.to_box(None).unwrap().into_string(), kp.pk.to_base64())
}

fn sums_file(tmp: &Path) -> PathBuf {
    let path = tmp.join(SUMS_NAME);
    std::fs::write(&path, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  a.tar.gz\n").unwrap();
    path
}

#[test]
fn signature_verifies_with_the_public_key_and_minisign_verify() {
    let tmp = tempfile::tempdir().unwrap();
    let sums = sums_file(tmp.path());
    let (secret, public) = test_key(minisign::KeyAlgorithm::Ed25519);
    let signed = sign::sign_file(&sums, &secret, "Recomp Hub 0.1.0 SHA256SUMS", Some(&public)).unwrap();
    assert_eq!(signed.signature, tmp.path().join("SHA256SUMS.minisig"));
    assert_eq!(signed.public_key, public);
    assert!(!tmp.path().join("SHA256SUMS.minisig.partial").exists());

    // An independent verifier (the library players' tools use) accepts it.
    let text = std::fs::read_to_string(&signed.signature).unwrap();
    let sig = minisign_verify::Signature::decode(&text).unwrap();
    assert_eq!(sig.trusted_comment(), "Recomp Hub 0.1.0 SHA256SUMS");
    let pk = minisign_verify::PublicKey::from_base64(&public).unwrap();
    pk.verify(&std::fs::read(&sums).unwrap(), &sig, false).unwrap();
    assert!(pk.verify(b"other content", &sig, false).is_err(), "the signature is bound to the content");
    assert!(!text.contains(secret.lines().nth(1).unwrap()), "no key material in the signature file");
}

#[test]
fn signing_without_an_expected_public_key_still_verifies_with_the_keys_own() {
    let tmp = tempfile::tempdir().unwrap();
    let sums = sums_file(tmp.path());
    let (secret, public) = test_key(minisign::KeyAlgorithm::Ed25519);
    // The key file may also be given as its base64 line only, with surrounding white space.
    let only_line = format!("\n  {}  \n", secret.lines().nth(1).unwrap());
    let signed = sign::sign_file(&sums, &only_line, "t", None).unwrap();
    assert_eq!(signed.public_key, public);
}

#[test]
fn signing_refuses_a_wrong_public_key_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let sums = sums_file(tmp.path());
    let (secret, _) = test_key(minisign::KeyAlgorithm::Ed25519);
    let (_, other_public) = test_key(minisign::KeyAlgorithm::Ed25519);
    let err = sign::sign_file(&sums, &secret, "t", Some(&other_public)).unwrap_err();
    assert!(err.contains("public key"), "{err}");
    assert!(!tmp.path().join("SHA256SUMS.minisig").exists());
    assert!(sign::sign_file(&sums, &secret, "t", Some("not a key")).is_err());
    assert!(!tmp.path().join("SHA256SUMS.minisig").exists());
}

#[test]
fn signing_refuses_unusable_keys_without_echoing_them() {
    let tmp = tempfile::tempdir().unwrap();
    let sums = sums_file(tmp.path());
    // A password-protected key: the workflow cannot type a password.
    let kp = minisign::KeyPair::generate_encrypted_keypair(minisign::KeyAlgorithm::Ed25519, Some("pw".into())).unwrap();
    let encrypted = kp.sk.to_box(None).unwrap().into_string();
    // SLH-DSA signatures cannot be checked by minisign 0.12 and older or by minisign-verify 0.3.
    let (slh, _) = test_key(minisign::KeyAlgorithm::SlhDsa);
    for (what, key) in [("encrypted", encrypted.as_str()), ("SLH-DSA", slh.as_str()), ("empty", ""), ("garbage", "RWQ secret-looking garbage")] {
        let err = sign::sign_file(&sums, key, "t", None).unwrap_err();
        for line in key.lines().filter(|l| l.len() > 8) {
            assert!(!err.contains(line.trim()), "{what}: the error repeats the key: {err}");
        }
        assert!(!tmp.path().join("SHA256SUMS.minisig").exists(), "{what}");
    }
}

#[test]
fn signing_refuses_a_multi_line_trusted_comment() {
    let tmp = tempfile::tempdir().unwrap();
    let sums = sums_file(tmp.path());
    let (secret, _) = test_key(minisign::KeyAlgorithm::Ed25519);
    assert!(sign::sign_file(&sums, &secret, "a\nb", None).is_err());
    assert!(!tmp.path().join("SHA256SUMS.minisig").exists());
}

// ---- Release automation rules (.github/workflows, deny.toml, about.toml) ----

fn read_repo(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap()
}

/// The lines of one job (from `  <job>:` to the next job) of a workflow file.
fn job<'a>(workflow: &'a str, name: &str) -> Vec<&'a str> {
    let mut lines = workflow.lines().skip_while(|l| *l != format!("  {name}:"));
    let head = lines.next().unwrap_or_else(|| panic!("job {name} missing"));
    std::iter::once(head).chain(lines.take_while(|l| !(l.starts_with("  ") && !l.starts_with("   ") && l.ends_with(':')))).collect()
}

fn quoted_list(text: &str, key: &str) -> BTreeSet<String> {
    let start = text.find(&format!("{key} = [")).unwrap_or_else(|| panic!("{key} missing"));
    let body = &text[start..text[start..].find(']').unwrap() + start];
    body.lines().filter_map(|l| l.trim().strip_prefix('"')).filter_map(|l| l.split('"').next()).map(String::from).collect()
}

#[test]
fn deny_allow_list_and_about_accepted_list_are_the_same() {
    let allow = quoted_list(&read_repo("deny.toml"), "allow");
    let accepted = quoted_list(&read_repo("about.toml"), "accepted");
    // cargo-deny 0.18 and cargo-about 0.7 accept only the bare GNU name, which covers both
    // GPL-3.0-only (Slint) and GPL-3.0-or-later (Recomp Hub).
    assert!(allow.contains("GPL-3.0") && allow.contains("MIT"), "{allow:?}");
    assert_eq!(allow, accepted);
}

#[test]
fn release_workflow_only_drafts_a_release_from_a_tag() {
    let wf = read_repo(".github/workflows/release.yml");
    assert!(!wf.contains('\r'));
    assert_eq!(wf.matches("contents: write").count(), 1, "write access in one job only");
    let draft = job(&wf, "draft-release").join("\n");
    assert!(draft.contains("contents: write"), "{draft}");
    assert!(draft.contains("if: github.event_name == 'push'"), "a dry run never creates a release");
    assert!(draft.contains("--draft") && draft.contains("--verify-tag"));
    assert!(!wf.contains("gh release edit") && !wf.contains("--draft=false"), "nothing is published");
    // The workflow-wide default is read-only.
    assert!(wf.contains("permissions:\n  contents: read\n"));
}

#[test]
fn release_workflow_checks_the_appimagetool_checksum_before_running_it() {
    let wf = read_repo(".github/workflows/release.yml");
    let sha = wf.lines().find_map(|l| l.trim().strip_prefix("APPIMAGETOOL_SHA256: ")).unwrap().trim_matches('"');
    assert!(sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit()), "{sha}");
    let at = |needle: &str| wf.find(needle).unwrap_or_else(|| panic!("{needle} missing"));
    let download = at("curl -fsSL --retry 3 -o appimagetool");
    let check = at("| sha256sum -c -");
    assert!(download < check && check < at("chmod +x appimagetool") && check < at("./appimagetool "));
}

#[test]
fn release_workflow_tools_are_pinned_and_secrets_stay_in_env() {
    for file in [".github/workflows/release.yml", ".github/workflows/ci.yml"] {
        let wf = read_repo(file);
        for line in wf.lines().filter(|l| l.contains("cargo install")) {
            assert!(line.contains("--locked") && line.contains("--version"), "{file}: {line}");
        }
        for line in wf.lines().filter(|l| l.contains("secrets.")) {
            let t = line.trim();
            let (key, value) = t.split_once(": ").unwrap_or_else(|| panic!("{file}: {t}"));
            assert!(key.chars().all(|c| c.is_ascii_uppercase() || c == '_'), "{file}: secrets only as env values: {t}");
            assert!(value.starts_with("${{ secrets.") && value.ends_with("}}"), "{file}: {t}");
        }
        assert!(!wf.contains("set -x"), "{file}: no command tracing (it would print secrets' surroundings)");
    }
}

#[test]
fn release_workflow_signs_with_the_tested_tool_and_uses_the_root_about_config() {
    let wf = read_repo(".github/workflows/release.yml");
    let about = wf.lines().find(|l| l.contains("cargo about generate")).unwrap();
    // With --manifest-path, cargo-about would look for about.toml next to that manifest.
    assert!(about.contains("--config about.toml"), "{about}");
    assert!(!wf.contains("rsign"), "signing uses `package sign`, which is tested here");
    let checksums = job(&wf, "checksums");
    let joined = checksums.join("\n");
    let unsigned = joined.find("if [ -z \"$MINISIGN_SECRET_KEY\" ]").unwrap();
    let sign = joined.find("target/debug/package sign dist/SHA256SUMS").expect("signed with `package sign`");
    assert!(unsigned < sign, "the missing key is reported before signing");
    // Nothing is compiled while the key is in the environment (build scripts could read it).
    let step = &joined[joined[..unsigned].rfind("- name:").unwrap()..];
    let step = &step[..step.find("\n      - ").unwrap_or(step.len())];
    assert!(step.contains("MINISIGN_SECRET_KEY: ${{ secrets.MINISIGN_SECRET_KEY }}"), "{step}");
    assert!(!step.contains("cargo "), "{step}");
}

// ---------- build paths ----------

fn dirs_for(home: &str, repo: &str) -> buildpaths::BuildDirs {
    let env = |k: &str| match k {
        "HOME" => Some(home.to_string()),
        _ => None,
    };
    buildpaths::BuildDirs::from_env(Path::new(repo), env)
}

#[test]
fn build_dirs_default_to_the_home_folder() {
    let d = dirs_for("/nonexistent/home/alice", "/nonexistent/src/hub");
    assert_eq!(d.cargo_home, Some(PathBuf::from("/nonexistent/home/alice/.cargo")));
    assert_eq!(d.rustup_home, Some(PathBuf::from("/nonexistent/home/alice/.rustup")));
    assert_eq!(d.target, PathBuf::from("/nonexistent/src/hub/target"));
    assert!(d.program(true).ends_with("release/recomp-hub.exe"));
    assert!(d.program(false).ends_with("release/recomp-hub"));
}

#[test]
fn remap_flags_put_wider_folders_first() {
    let d = dirs_for("/nonexistent/home/alice", "/nonexistent/home/alice/hub");
    let flags = buildpaths::rustc_flags(&d, false);
    let pos = |needle: &str| flags.iter().position(|f| f.ends_with(needle)).unwrap();
    // rustc uses the last matching flag: the repository (inside home) must come after home.
    assert!(pos("=/home") < pos("=/cargo"));
    assert!(pos("=/home") < pos("=/recomp-hub"));
    assert!(pos("=/recomp-hub") < pos("=/target"));
    assert!(!flags.iter().any(|f| f.contains("PDBALTPATH")));
    assert!(buildpaths::rustc_flags(&d, true).iter().any(|f| f == "-Clink-arg=/PDBALTPATH:%_PDB%"));
}

#[test]
fn find_spots_folders_in_any_spelling() {
    let d = dirs_for(r"C:\Users\Alice", r"D:\src\hub");
    let cases: [&[u8]; 5] = [
        br"panic at C:\Users\Alice\.cargo\registry\src\x.rs",
        b"panic at c:/users/alice/.cargo/registry/src/x.rs",
        br#"{"p": "C:\\Users\\Alice\\x"}"#,
        br"D:\SRC\HUB\target\release\deps\recomp_hub.pdb",
        b"",
    ];
    assert!(buildpaths::find(cases[0], &d).iter().any(|f| f.starts_with("home")));
    assert!(buildpaths::find(cases[1], &d).iter().any(|f| f.starts_with("cargo")));
    assert!(buildpaths::find(cases[2], &d).iter().any(|f| f.starts_with("home")));
    assert!(buildpaths::find(cases[3], &d).iter().any(|f| f.starts_with("recomp-hub")));
    assert!(buildpaths::find(cases[4], &d).is_empty());
    let utf16: Vec<u8> = r"C:\Users\Alice\AppData".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(!buildpaths::find(&utf16, &d).is_empty());
    // Neutral names left by the remapping are fine, and so is a similar but longer user name only
    // when it does not contain the real one.
    assert!(buildpaths::find(b"/cargo/registry/src/x.rs /recomp-hub/apps/x.rs C:\\Users\\Bob", &d).is_empty());
}

#[test]
fn find_matches_whole_folders_only() {
    let d = dirs_for("/root", "/srv/hub");
    // A name inside a longer path is not the folder (found in a real Linux build).
    assert!(buildpaths::find(b"x/org/a11y/atspi/accessible/root/org/a11y", &d).is_empty());
    assert!(buildpaths::find(b"/rootfs/x", &d).is_empty());
    assert!(!buildpaths::find(b"src at /root/.cargo/registry/x.rs", &d).is_empty());
    assert!(!buildpaths::find(b"\x00/root\x00", &d).is_empty());
    let w = dirs_for(r"C:\Users\Alice", r"D:\src\hub");
    assert!(buildpaths::find(br"C:\Users\Alicea\x", &w).is_empty());
    assert!(!buildpaths::find(br"'C:\Users\Alice'", &w).is_empty());
    assert!(!buildpaths::find(br"\\?\C:\Users\Alice\x", &w).is_empty());
}

#[test]
fn find_ignores_folder_names_too_short_to_mean_anything() {
    let d = dirs_for("/", r"C:\");
    assert!(buildpaths::find(b"/ C:\\ anything at all", &d).iter().all(|f| !f.starts_with("home")));
}
