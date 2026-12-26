//! The mod manager end to end (docs/PHASE3_DESIGN.md "Test game"): `hub_mods` changes mods in a
//! temporary game folder that holds the real test-game binary and the examples/test-game
//! manifest, then the test game runs and reports what it loaded (`user/mods-loaded.txt` and
//! `user/logs/test-game.log`). So these tests check what a game reads, not what Recomp Hub
//! thinks it wrote. Folder snapshots (relative path -> SHA-256) prove that nothing else changed.

use hub_core::GameContext;
use hub_mods::ops::{self, Journal, JournalOp, Stage};
use hub_mods::{conflicts, report, scan, store, Kind, ModError, ModState, OnExisting, Place, Source};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const EXE: &str = if cfg!(windows) { "TestGame.exe" } else { "TestGame" };
const MANIFEST: &str = include_str!("../../../examples/test-game/recomp-hub.toml");

/// A second kind like a texture-pack folder: no per-mod switch in the game, so off means moved to
/// Recomp Hub's disabled store. The test game does not read it; the tests check the disk.
const TEXTURES_KIND: &str = r#"
[[mods.kinds]]
id = "textures"
label = "Texture packs"
folder = "textures"
entries = ["folder", "file"]
extensions = [".dds"]
order = "none"
toggle = "move"
"#;

struct Setup {
    _dir: tempfile::TempDir,
    ctx: GameContext,
    /// The game folder (manifest, executable, `user/`).
    game: PathBuf,
    /// Recomp Hub's per-game folder `<hub data>/games/test-game`.
    hub: PathBuf,
    /// Where the player's downloaded mods are (outside every mod folder).
    src: PathBuf,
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

fn setup_with(extra: &str) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    let hub = dir.path().join("hub").join("games").join("test-game");
    let src = dir.path().join("downloads");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::create_dir_all(&src).unwrap();
    install_program(&game.join(EXE));
    std::fs::write(game.join("recomp-hub.toml"), format!("{MANIFEST}\n{extra}")).unwrap();
    std::fs::write(game.join("disc.iso"), b"GOOD DISC").unwrap();
    let ctx = GameContext::load(&game).unwrap();
    assert!(hub_mods::is_configured(&ctx));
    Setup { _dir: dir, ctx, game, hub, src }
}

fn setup() -> Setup {
    setup_with("")
}

impl Setup {
    fn kind(&self, id: &str) -> Kind {
        Kind::get(&self.ctx, &self.hub, id).unwrap()
    }

    fn files(&self) -> Kind {
        self.kind("files")
    }

    fn mods_ini(&self) -> PathBuf {
        self.game.join("user").join("mods").join("mods.ini")
    }

    /// Runs the test game once (it loads its mods, then exits at once) and returns
    /// `mods-loaded.txt` lines and the `[mods]` lines of its log.
    fn play(&self) -> (Vec<String>, Vec<String>) {
        let status = std::process::Command::new(self.game.join(EXE))
            .arg(self.game.join("disc.iso"))
            .args(["--seconds", "0"])
            .current_dir(&self.game)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "the test game failed: {status}");
        let user = self.game.join("user");
        let loaded = std::fs::read_to_string(user.join("mods-loaded.txt")).unwrap();
        let log = std::fs::read_to_string(user.join("logs").join("test-game.log")).unwrap();
        (
            loaded.lines().map(str::to_string).collect(),
            log.lines().filter(|l| l.starts_with("[mods] ")).map(str::to_string).collect(),
        )
    }

    /// [`snapshot`] of the game folder without what the test game itself writes on every run.
    fn game_files(&self) -> BTreeMap<String, String> {
        let mut all = snapshot(&self.game);
        all.retain(|path, _| {
            !path.starts_with("user/logs") && path != "user/mods-loaded.txt" && path != "user/options-seen.txt"
        });
        all
    }

    fn add(&self, kind: &Kind, source: &Path) -> hub_mods::Added {
        ops::add(kind, &self.hub, source, OnExisting::Refuse, false, &AtomicBool::new(false)).unwrap()
    }
}

/// Relative path (with `/`) -> `dir`, `link` or the SHA-256 of the file. A missing root is empty.
fn snapshot(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(relative, "link".into());
            } else if meta.is_dir() {
                out.insert(relative, "dir".into());
                walk(root, &path, out);
            } else {
                let hash = Sha256::digest(std::fs::read(&path).unwrap());
                out.insert(relative, hash.iter().map(|b| format!("{b:02x}")).collect());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Paths added, removed or changed between two snapshots.
fn changed(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> BTreeSet<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .cloned()
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn write_folder(root: &Path, files: &[(&str, &[u8])]) -> PathBuf {
    for (relative, data) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    root.to_path_buf()
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        if let Some(dir) = name.strip_suffix('/') {
            zip.add_directory(dir, options).unwrap();
        } else {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
    }
    zip.finish().unwrap();
    path.to_path_buf()
}

#[test]
fn added_mods_are_loaded_and_the_ini_toggle_switches_them() {
    let s = setup();
    let files = s.files();
    let alpha = write_folder(&s.src.join("alpha"), &[("data/a.bin", b"alpha a"), ("data/b.bin", b"alpha b")]);
    let zeta = write_folder(&s.src.join("Zeta"), &[("data/a.bin", b"zeta a")]);
    let beta = write_zip(&s.src.join("beta.zip"), &[("dir/", b""), ("dir/x.bin", b"x"), ("y.bin", b"y")]);
    let sources = snapshot(&s.src);

    for (path, name, source) in [(&alpha, "alpha", Source::Folder), (&zeta, "Zeta", Source::Folder), (&beta, "beta", Source::Zip)] {
        let added = s.add(&files, path);
        assert_eq!((added.added.name.as_str(), added.added.source, added.added.enabled), (name, source, true));
        assert!(added.replaced.is_none());
    }
    assert_eq!(snapshot(&s.src), sources, "the sources are never modified");
    let installed = snapshot(&s.game.join("user").join("mods").join("files"));
    assert_eq!(installed.get("alpha/data/b.bin"), sources.get("alpha/data/b.bin"));
    assert_eq!(installed.get("beta.zip"), sources.get("beta.zip"));

    // Byte order, like the game: "Zeta" < "alpha" < "beta".
    let (loaded, log) = s.play();
    assert_eq!(loaded, ["Zeta\tfolder\t1", "alpha\tfolder\t2", "beta\tzip\t2"]);
    assert_eq!(log, ["[mods] Zeta: 1 files", "[mods] alpha: 2 files", "[mods] beta.zip: 2 files"]);

    // The conflict screen names the same winner the game uses.
    let listed = scan::list(&files).unwrap();
    let found = conflicts::find(&files, &listed).unwrap();
    let of = |name: &str| found.iter().find(|c| c.name == name).unwrap().overlaps.clone();
    let alpha_overlaps = of("alpha");
    assert_eq!(alpha_overlaps.len(), 1);
    assert_eq!((alpha_overlaps[0].other.as_str(), alpha_overlaps[0].files, alpha_overlaps[0].this_wins), ("Zeta", 1, true));
    assert!(!of("Zeta")[0].this_wins);

    // The report reads the game's log.
    let last = report::last_run(&s.ctx, &s.hub).unwrap();
    assert!(!last.stale);
    assert!(last.lines.contains(&"[mods] beta.zip: 2 files".to_string()), "{:?}", last.lines);

    // Refused while the game runs: nothing changes.
    let before = s.game_files();
    assert!(matches!(ops::set_enabled(&files, &s.hub, "beta", false, true), Err(ModError::GameRunning)));
    assert_eq!(s.game_files(), before);

    // Off through the game's own ini file: only that file changes.
    let off = ops::set_enabled(&files, &s.hub, "beta", false, false).unwrap();
    assert!(!off.enabled);
    assert_eq!(changed(&before, &s.game_files()), set(&["user/mods/mods.ini"]));
    let (loaded, log) = s.play();
    assert_eq!(loaded, ["Zeta\tfolder\t1", "alpha\tfolder\t2"]);
    assert!(log.contains(&"[mods] beta.zip: off".to_string()), "{log:?}");

    let on = ops::set_enabled(&files, &s.hub, "beta", true, false).unwrap();
    assert!(on.enabled);
    assert_eq!(s.play().0, ["Zeta\tfolder\t1", "alpha\tfolder\t2", "beta\tzip\t2"]);
}

#[test]
fn master_switch_off_loads_nothing() {
    let s = setup();
    let files = s.files();
    s.add(&files, &write_folder(&s.src.join("alpha"), &[("a.bin", b"a")]));
    assert!(ops::switch_state(&s.ctx, &s.hub, &files).unwrap().unwrap().on, "a missing key is on");

    let before = s.game_files();
    let state = ops::set_switch(&s.ctx, &s.hub, &files, false, false).unwrap();
    assert!(!state.on);
    assert_eq!(changed(&before, &s.game_files()), set(&["TestGame.ini"]));
    let config = std::fs::read_to_string(s.game.join("TestGame.ini")).unwrap();
    assert!(config.contains("[mods]") && config.contains("file_mods = false"), "{config}");

    let (loaded, log) = s.play();
    assert!(loaded.is_empty(), "{loaded:?}");
    assert_eq!(log, ["[mods] file mods are off (TestGame.ini [mods] file_mods)"]);

    assert!(ops::set_switch(&s.ctx, &s.hub, &files, true, false).unwrap().on);
    assert_eq!(s.play().0, ["alpha\tfolder\t1"]);
}

#[test]
fn remove_put_back_and_delete_for_good() {
    let s = setup();
    let files = s.files();
    s.add(&files, &write_folder(&s.src.join("alpha"), &[("a.bin", b"a")]));
    let beta_zip = write_zip(&s.src.join("beta.zip"), &[("x.bin", b"x"), ("y.bin", b"y")]);
    s.add(&files, &beta_zip);
    ops::set_enabled(&files, &s.hub, "beta", false, false).unwrap();
    let ini = std::fs::read(s.mods_ini()).unwrap();

    // Remove: gone from the game folder (only that entry), kept in the store.
    let before = s.game_files();
    let removed = ops::remove(&files, &s.hub, "beta", Place::Active, false).unwrap();
    assert_eq!(changed(&before, &s.game_files()), set(&["user/mods/files/beta.zip"]));
    assert_eq!(std::fs::read(s.mods_ini()).unwrap(), ini, "the ini section is left as it is");
    assert_eq!(std::fs::read(&removed.entry).unwrap(), std::fs::read(&beta_zip).unwrap());
    let info = removed.info.clone().unwrap();
    assert_eq!((info.kind.as_str(), info.name.as_str(), info.source, info.files), ("files", "beta", Source::Zip, 1), "files on disk: the zip itself");
    let listed = store::list_removed_of(&s.hub, "files").unwrap();
    assert_eq!(listed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [removed.id.as_str()]);
    let (loaded, log) = s.play();
    assert_eq!(loaded, ["alpha\tfolder\t1"]);
    assert!(!log.iter().any(|l| l.contains("beta")), "{log:?}");

    // Put back: the same bytes, the old ini state (off) still applies.
    let back = store::put_back(&files, &s.hub, &removed.id, false).unwrap();
    assert!(!back.enabled);
    assert_eq!(s.game_files(), before);
    assert!(store::list_removed_of(&s.hub, "files").unwrap().is_empty());
    assert!(s.play().1.contains(&"[mods] beta.zip: off".to_string()));
    ops::set_enabled(&files, &s.hub, "beta", true, false).unwrap();
    assert_eq!(s.play().0, ["alpha\tfolder\t1", "beta\tzip\t2"]);

    // A name that exists again cannot be put back over it.
    let again = ops::remove(&files, &s.hub, "beta", Place::Active, false).unwrap();
    s.add(&files, &beta_zip);
    assert!(matches!(store::put_back(&files, &s.hub, &again.id, false), Err(ModError::Exists { .. })));

    // Delete for good: only the store entry goes; the game folder is not touched.
    let before = s.game_files();
    store::delete_for_good(&s.hub, &again.id).unwrap();
    assert!(!again.dir.exists());
    assert!(store::list_removed_of(&s.hub, "files").unwrap().is_empty());
    assert_eq!(s.game_files(), before);
}

#[test]
fn replace_keeps_the_enabled_state() {
    let s = setup();
    let files = s.files();
    s.add(&files, &write_folder(&s.src.join("v1").join("alpha"), &[("a.bin", b"1"), ("b.bin", b"1")]));
    ops::set_enabled(&files, &s.hub, "alpha", false, false).unwrap();
    let ini = std::fs::read(s.mods_ini()).unwrap();

    let v2 = write_folder(&s.src.join("v2").join("alpha"), &[("a.bin", b"2"), ("b.bin", b"2"), ("c.bin", b"2")]);
    let before = s.game_files();
    let refused = ops::add(&files, &s.hub, &v2, OnExisting::Refuse, false, &AtomicBool::new(false));
    assert!(matches!(refused, Err(ModError::Exists { .. })), "{refused:?}");
    assert_eq!(s.game_files(), before);

    let added = ops::add(&files, &s.hub, &v2, OnExisting::Replace, false, &AtomicBool::new(false)).unwrap();
    assert_eq!((added.added.files, added.added.enabled), (3, false));
    let old = added.replaced.unwrap();
    assert_eq!(old.info.unwrap().files, 2);
    assert_eq!(std::fs::read(old.entry.join("a.bin")).unwrap(), b"1");
    assert_eq!(std::fs::read(s.mods_ini()).unwrap(), ini, "the ini file is not touched by Replace");
    assert_eq!(
        changed(&before, &s.game_files()),
        set(&["user/mods/files/alpha/a.bin", "user/mods/files/alpha/b.bin", "user/mods/files/alpha/c.bin"])
    );

    let (loaded, log) = s.play();
    assert!(loaded.is_empty());
    assert_eq!(log, ["[mods] alpha: off"]);
    ops::set_enabled(&files, &s.hub, "alpha", true, false).unwrap();
    assert_eq!(s.play().0, ["alpha\tfolder\t3"]);
}

#[test]
fn hostile_sources_are_refused_with_nothing_written() {
    let s = setup();
    let files = s.files();
    s.add(&files, &write_folder(&s.src.join("good"), &[("a.bin", b"a")]));

    let mut sources = vec![
        write_zip(&s.src.join("dotdot.zip"), &[("../evil.bin", b"x")]),
        write_zip(&s.src.join("absolute.zip"), &[("/etc/evil", b"x")]),
        write_folder(&s.src.join("tool"), &[("data/a.bin", b"a"), ("setup.exe", b"anything")]),
        write_folder(&s.src.join("elf"), &[("data/a.bin", b"\x7fELF\x02\x01\x01")]),
        write_folder(&s.src.join("pe"), &[("data/a.bin", b"MZ\x90\x00")]),
    ];
    let encrypted = write_zip(&s.src.join("encrypted.zip"), &[("a.bin", b"secret")]);
    let mut bytes = std::fs::read(&encrypted).unwrap();
    for signature in [[0x50u8, 0x4b, 0x03, 0x04], [0x50, 0x4b, 0x01, 0x02]] {
        let at = bytes.windows(4).position(|w| w == signature).unwrap();
        bytes[if signature[2] == 0x03 { at + 6 } else { at + 8 }] |= 1; // "encrypted" flag
    }
    std::fs::write(&encrypted, bytes).unwrap();
    sources.push(encrypted);
    let link = s.src.join("link.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&link).unwrap());
    zip.add_symlink("evil", "/etc/passwd", zip::write::SimpleFileOptions::default()).unwrap();
    zip.finish().unwrap();
    sources.push(link);

    let game = s.game_files();
    let hub_data = s.hub.parent().unwrap().parent().unwrap();
    let hub = snapshot(hub_data);
    let downloads = snapshot(&s.src);
    for source in &sources {
        let result = ops::add(&files, &s.hub, source, OnExisting::Replace, false, &AtomicBool::new(false));
        assert!(matches!(result, Err(ModError::Refused(_))), "{}: {result:?}", source.display());
    }
    assert_eq!(s.game_files(), game);
    assert_eq!(snapshot(hub_data), hub);
    assert_eq!(snapshot(&s.src), downloads);
    assert_eq!(s.play().0, ["good\tfolder\t1"]);
}

#[test]
fn move_toggle_round_trip() {
    let s = setup_with(TEXTURES_KIND);
    let textures = s.kind("textures");
    s.add(&textures, &write_folder(&s.src.join("pack"), &[("a.dds", b"DDS a"), ("sub/b.dds", b"DDS b")]));
    std::fs::write(s.src.join("hero.dds"), b"DDS hero").unwrap();
    s.add(&textures, &s.src.join("hero.dds"));
    std::fs::write(s.src.join("hero.png"), b"PNG").unwrap();
    let refused = ops::add(&textures, &s.hub, &s.src.join("hero.png"), OnExisting::Refuse, false, &AtomicBool::new(false));
    assert!(matches!(refused, Err(ModError::Refused(_))), "{refused:?}");

    let all_on = s.game_files();
    for cross_volume in [false, true] {
        ops::simulate_cross_volume(cross_volume);
        for name in ["pack", "hero.dds"] {
            let off = ops::set_enabled(&textures, &s.hub, name, false, false).unwrap();
            assert_eq!((off.enabled, off.place), (false, Place::Disabled));
            assert!(off.path.starts_with(&textures.disabled_dir));
            assert!(!textures.folder.join(name).exists());
            let on = ops::set_enabled(&textures, &s.hub, name, true, false).unwrap();
            assert_eq!((on.enabled, on.place), (true, Place::Active));
        }
        ops::simulate_cross_volume(false);
        assert_eq!(s.game_files(), all_on, "a round trip restores every byte (cross volume: {cross_volume})");
        assert!(!store::journal_path(&s.hub).exists());
    }

    // The same name in both places: listed twice, nothing moves until the player picks one.
    ops::set_enabled(&textures, &s.hub, "hero.dds", false, false).unwrap();
    std::fs::write(textures.folder.join("hero.dds"), b"DDS other hero").unwrap();
    let listed = scan::list(&textures).unwrap();
    let heroes: Vec<_> = listed.iter().filter(|m| m.name == "hero.dds").collect();
    assert_eq!(heroes.len(), 2);
    assert!(heroes.iter().all(|m| m.state == ModState::InBothPlaces));
    assert!(ops::set_enabled(&textures, &s.hub, "hero.dds", true, false).is_err());
    let kept = ops::keep_one(&textures, &s.hub, "hero.dds", Place::Active, false).unwrap();
    assert_eq!(std::fs::read(&kept.path).unwrap(), b"DDS other hero");
    let removed = store::list_removed_of(&s.hub, "textures").unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(std::fs::read(&removed[0].entry).unwrap(), b"DDS hero");
    assert_eq!(scan::list(&textures).unwrap().iter().filter(|m| m.name == "hero.dds").count(), 1);
}

#[test]
fn an_interrupted_add_is_recovered_at_the_next_start() {
    let s = setup();
    let files = s.files();
    let gamma = write_folder(&s.src.join("gamma"), &[("a.bin", b"a"), ("b.bin", b"b")]);
    let downloads = snapshot(&s.src);

    // A crash while copying: half a copy under the hidden name, and the journal.
    let staging = files.folder.join(format!("{}gamma", ops::ADDING_PREFIX));
    write_folder(&staging, &[("a.bin", b"a")]);
    let journal = Journal {
        op: JournalOp::Add,
        from: gamma.clone(),
        to: staging.clone(),
        stage: Stage::Copying,
        final_path: Some(files.folder.join("gamma")),
        started_unix: 1,
    };
    ops::write_journal(&s.hub, &journal).unwrap();
    assert!(s.play().0.is_empty(), "the game skips hidden names");

    let notes = ops::recover(&s.ctx, &s.hub).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!staging.exists() && !files.folder.join("gamma").exists());
    assert!(!store::journal_path(&s.hub).exists());
    let removed = store::list_removed_of(&s.hub, "files").unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].info.as_ref().unwrap().name, "gamma");
    assert_eq!(std::fs::read(removed[0].entry.join("a.bin")).unwrap(), b"a", "the half copy is kept, not deleted");
    assert_eq!(snapshot(&s.src), downloads);
    assert!(s.play().0.is_empty());
    assert!(ops::recover(&s.ctx, &s.hub).unwrap().is_empty(), "nothing left to recover");

    // A crash after the copy was checked: recovery finishes the add.
    write_folder(&staging, &[("a.bin", b"a"), ("b.bin", b"b")]);
    ops::write_journal(&s.hub, &Journal { stage: Stage::Copied, ..journal }).unwrap();
    ops::recover(&s.ctx, &s.hub).unwrap();
    assert!(!staging.exists());
    assert_eq!(s.play().0, ["gamma\tfolder\t2"]);

    // A hidden copy without a journal is moved to the store too.
    write_folder(&files.folder.join(format!("{}delta", ops::ADDING_PREFIX)), &[("a.bin", b"a")]);
    let notes = ops::recover(&s.ctx, &s.hub).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(store::list_removed_of(&s.hub, "files").unwrap().iter().any(|r| r.info.as_ref().unwrap().name == "delta"));
}

#[test]
fn the_ini_file_keeps_every_other_byte() {
    let s = setup();
    let files = s.files();
    let original: &[u8] = b"; written by the game\r\n[alpha]\r\nenabled = true\r\npart data|group1 = false\r\n# a comment\r\nunknown_key = 5\r\n\r\n[other]\r\nenabled = false\r\n";
    std::fs::create_dir_all(s.mods_ini().parent().unwrap()).unwrap();
    std::fs::write(s.mods_ini(), original).unwrap();
    s.add(&files, &write_folder(&s.src.join("alpha"), &[("a.bin", b"a")]));
    s.add(&files, &write_folder(&s.src.join("beta"), &[("b.bin", b"b")]));
    let alpha = scan::find(&files, "alpha", Place::Active).unwrap().unwrap();
    assert_eq!((alpha.enabled, alpha.other_ini_lines), (true, 2));

    // Off: exactly the one value changes.
    ops::set_enabled(&files, &s.hub, "alpha", false, false).unwrap();
    let off = String::from_utf8(original.to_vec()).unwrap().replace("[alpha]\r\nenabled = true", "[alpha]\r\nenabled = false");
    assert_eq!(std::fs::read(s.mods_ini()).unwrap(), off.as_bytes());
    let backup = hub_mods::ini::backup_path(&s.mods_ini());
    assert_eq!(std::fs::read(&backup).unwrap(), original, "the first change keeps a copy");

    // A mod without a section gets one appended, in the file's line endings.
    ops::set_enabled(&files, &s.hub, "beta", false, false).unwrap();
    let text = std::fs::read(s.mods_ini()).unwrap();
    assert!(text.starts_with(off.as_bytes()));
    let tail = String::from_utf8(text[off.len()..].to_vec()).unwrap();
    assert_eq!(tail.trim_start_matches(['\r', '\n']), "[beta]\r\nenabled = false\r\n");
    let (loaded, log) = s.play();
    assert!(loaded.is_empty(), "{loaded:?}");
    assert_eq!(log, ["[mods] alpha: off", "[mods] beta: off"]);

    // On again: the original bytes come back, plus beta's section; the backup is not replaced.
    ops::set_enabled(&files, &s.hub, "alpha", true, false).unwrap();
    let mut expected = original.to_vec();
    expected.extend_from_slice(&text[off.len()..]);
    assert_eq!(std::fs::read(s.mods_ini()).unwrap(), expected);
    assert_eq!(std::fs::read(&backup).unwrap(), original);
    assert_eq!(s.play().0, ["alpha\tfolder\t1"]);
}
