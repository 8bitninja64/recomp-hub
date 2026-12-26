//! Tests of [`crate::ops`] and [`crate::store`]: adding, removing, switching, the removed
//! store, cross-volume moves, the journal and recovery.

use super::*;
use crate::check::tests::{files_kind, textures_kind, write_folder, write_zip};
use crate::store;
use std::path::{Path, PathBuf};

fn no() -> AtomicBool {
    AtomicBool::new(false)
}

struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
    hub: PathBuf,
    downloads: PathBuf,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let hub = root.join("hub");
    let downloads = root.join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(root.join("mods").join("files")).unwrap();
    std::fs::create_dir_all(root.join("mods").join("textures")).unwrap();
    Setup { _dir: dir, root, hub, downloads }
}

fn tree(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(base: &Path, path: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(path) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            if p.is_dir() {
                out.push(format!("{rel}/"));
                walk(base, &p, out);
            } else {
                out.push(rel);
            }
        }
    }
    walk(path, path, &mut out);
    out.sort();
    out
}

fn journal_exists(hub: &Path) -> bool {
    store::journal_path(hub).exists()
}

#[test]
fn add_folder_to_ini_kind() {
    let s = setup();
    let kind = files_kind(&s.root);
    let src = s.downloads.join("Better Ninja");
    write_folder(&src, &[("data/a.bin", b"hello"), ("b.bin", b"!")]);
    let before = tree(&src);

    let added = add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no()).unwrap();
    assert_eq!(added.added.name, "Better Ninja");
    assert_eq!(added.added.source, Source::Folder);
    assert_eq!((added.added.files, added.added.size), (2, 6));
    assert!(added.added.enabled, "no ini section means on");
    assert!(added.replaced.is_none());
    assert_eq!(tree(&kind.folder.join("Better Ninja")), before);
    assert_eq!(tree(&src), before, "the source is never modified");
    assert!(!journal_exists(&s.hub));
    assert!(store::last_change(&s.hub).is_some());
    // No staging left, and the ini file was not created.
    assert_eq!(tree(&kind.folder), vec!["Better Ninja/", "Better Ninja/b.bin", "Better Ninja/data/", "Better Ninja/data/a.bin"]);
    assert!(!kind.ini_file.as_ref().unwrap().exists());
}

#[test]
fn add_refused_while_game_runs_and_for_programs() {
    let s = setup();
    let kind = files_kind(&s.root);
    let src = s.downloads.join("Mod");
    write_folder(&src, &[("a.bin", b"a")]);
    assert!(matches!(add(&kind, &s.hub, &src, OnExisting::Refuse, true, &no()), Err(ModError::GameRunning)));
    let bad = s.downloads.join("Trainer");
    write_folder(&bad, &[("trainer.exe", b"MZ")]);
    assert!(matches!(add(&kind, &s.hub, &bad, OnExisting::Refuse, false, &no()), Err(ModError::Refused(_))));
    assert!(tree(&kind.folder).is_empty());
    // Cancelled before copying: nothing left behind.
    assert!(matches!(add(&kind, &s.hub, &src, OnExisting::Refuse, false, &AtomicBool::new(true)), Err(ModError::Cancelled)));
    assert!(tree(&kind.folder).is_empty());
    assert!(!journal_exists(&s.hub));
}

#[test]
fn add_zip_then_replace_keeps_ini_state() {
    let s = setup();
    let kind = files_kind(&s.root);
    let zip1 = s.downloads.join("Pack.zip");
    write_zip(&zip1, &[("a.bin", b"one")]);
    let added = add(&kind, &s.hub, &zip1, OnExisting::Refuse, false, &no()).unwrap();
    assert_eq!((added.added.name.as_str(), added.added.source), ("Pack", Source::Zip));
    assert_eq!(std::fs::read(kind.folder.join("Pack.zip")).unwrap(), std::fs::read(&zip1).unwrap());

    let off = set_enabled(&kind, &s.hub, "Pack", false, false).unwrap();
    assert!(!off.enabled);
    let ini_before = std::fs::read(kind.ini_file.as_ref().unwrap()).unwrap();

    // Same name, other case, as a folder: refused, then replaced.
    let folder = s.downloads.join("pack");
    write_folder(&folder, &[("b.bin", b"two")]);
    match add(&kind, &s.hub, &folder, OnExisting::Refuse, false, &no()) {
        Err(ModError::Exists { name }) => assert_eq!(name, "Pack"),
        other => panic!("{other:?}"),
    }
    let replaced = add(&kind, &s.hub, &folder, OnExisting::Replace, false, &no()).unwrap();
    assert_eq!(replaced.added.source, Source::Folder);
    let old = replaced.replaced.unwrap();
    assert!(old.entry.ends_with("Pack.zip") && old.entry.is_file());
    let info = old.info.unwrap();
    assert_eq!((info.kind.as_str(), info.name.as_str(), info.source), ("files", "Pack", Source::Zip));
    assert_eq!(info.from, kind.folder.join("Pack.zip"));
    assert!(!kind.folder.join("Pack.zip").exists());
    // The ini file is untouched by add/replace. The section is [Pack]; the new mod is "pack",
    // which the game looks up case-sensitively, so it is on.
    assert_eq!(std::fs::read(kind.ini_file.as_ref().unwrap()).unwrap(), ini_before);
}

#[test]
fn add_needs_free_space() {
    assert!(matches!(ensure_space(Path::new("."), u64::MAX), Err(ModError::DiskSpace { .. })));
    ensure_space(Path::new("definitely/missing/below/here"), 1).unwrap();
}

#[test]
fn remove_put_back_and_delete_for_good() {
    let s = setup();
    let kind = files_kind(&s.root);
    let src = s.downloads.join("Mod A");
    write_folder(&src, &[("a.bin", b"aaa")]);
    add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no()).unwrap();
    set_enabled(&kind, &s.hub, "Mod A", false, false).unwrap();
    let ini = std::fs::read(kind.ini_file.as_ref().unwrap()).unwrap();

    assert!(matches!(remove(&kind, &s.hub, "Mod A", Place::Active, true), Err(ModError::GameRunning)));
    assert!(matches!(remove(&kind, &s.hub, "nope", Place::Active, false), Err(ModError::NotFound { .. })));
    let removed = remove(&kind, &s.hub, "mod a", Place::Active, false).unwrap();
    assert!(!kind.folder.join("Mod A").exists());
    assert!(removed.entry.join("a.bin").is_file());
    assert!(removed.dir.join(store::REMOVED_JSON).is_file());
    let info = removed.info.clone().unwrap();
    assert_eq!((info.name.as_str(), info.files, info.size), ("Mod A", 1, 3));
    assert_eq!(std::fs::read(kind.ini_file.as_ref().unwrap()).unwrap(), ini, "the ini section is left as is");
    assert_eq!(store::list_removed_of(&s.hub, "files").unwrap().len(), 1);
    assert!(store::list_removed_of(&s.hub, "textures").unwrap().is_empty());

    // A new mod of that name blocks putting it back.
    add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no()).unwrap();
    assert!(matches!(store::put_back(&kind, &s.hub, &removed.id, false), Err(ModError::Exists { .. })));
    let second = remove(&kind, &s.hub, "Mod A", Place::Active, false).unwrap();
    assert_ne!(second.id, removed.id);

    assert!(matches!(store::put_back(&kind, &s.hub, &removed.id, true), Err(ModError::GameRunning)));
    let back = store::put_back(&kind, &s.hub, &removed.id, false).unwrap();
    assert_eq!(back.name, "Mod A");
    assert!(!back.enabled, "it comes back with its old ini state");
    assert!(!removed.dir.exists(), "the emptied entry folder is gone");

    // Delete for good removes only that entry.
    assert!(matches!(store::delete_for_good(&s.hub, "../x"), Err(ModError::NotFound { .. })));
    assert!(matches!(store::delete_for_good(&s.hub, "missing"), Err(ModError::NotFound { .. })));
    store::delete_for_good(&s.hub, &second.id).unwrap();
    assert!(!second.dir.exists());
    assert!(store::list_removed(&s.hub).unwrap().is_empty());
    assert!(kind.folder.join("Mod A").join("a.bin").is_file());
}

#[test]
fn removed_ids_and_listing() {
    let s = setup();
    let id = store::removed_id(&s.hub, 100, "files", "a/b");
    assert_eq!(id, "100-files-a_b");
    std::fs::create_dir_all(store::removed_dir(&s.hub).join(&id)).unwrap();
    assert_eq!(store::removed_id(&s.hub, 100, "files", "a/b"), "100-files-a_b-2");
    // An entry without removed.json is still listed, by its folder.
    let damaged = store::removed_dir(&s.hub).join("200-files-Thing");
    write_folder(&damaged.join("Thing"), &[("x.bin", b"x")]);
    std::fs::create_dir_all(store::removed_dir(&s.hub).join(".hidden")).unwrap();
    let list = store::list_removed(&s.hub).unwrap();
    assert_eq!(list.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["200-files-Thing", "100-files-a_b"]);
    assert!(list[0].info.is_none());
    assert_eq!(list[0].entry, damaged.join("Thing"));
    assert_eq!(store::list_removed_of(&s.hub, "files").unwrap().len(), 2);
    assert!(store::list_removed_of(&s.hub, "file").unwrap().is_empty());
}

#[test]
fn record_change_round_trip() {
    let s = setup();
    assert_eq!(store::last_change(&s.hub), None);
    store::record_change(&s.hub).unwrap();
    assert!(store::last_change(&s.hub).unwrap() > 1_600_000_000);
}

fn move_kind_round_trip(cross_volume: bool) {
    let s = setup();
    let kind = textures_kind(&s.root);
    let tex = s.downloads.join("hero.dds");
    std::fs::write(&tex, b"DDS hero").unwrap();
    let pack = s.downloads.join("HD Pack");
    write_folder(&pack, &[("chars/a.dds", b"DDS a"), ("chars/b.dds", b"DDS bb")]);
    add(&kind, &s.hub, &tex, OnExisting::Refuse, false, &no()).unwrap();
    add(&kind, &s.hub, &pack, OnExisting::Refuse, false, &no()).unwrap();

    simulate_cross_volume(cross_volume);
    let off = set_enabled(&kind, &s.hub, "HD Pack", false, false).unwrap();
    assert_eq!((off.place, off.enabled), (Place::Disabled, false));
    assert!(!kind.folder.join("HD Pack").exists());
    assert_eq!(tree(&kind.disabled_dir.join("HD Pack")), ["chars/", "chars/a.dds", "chars/b.dds"]);
    let off = set_enabled(&kind, &s.hub, "hero.dds", false, false).unwrap();
    assert!(!off.enabled);
    // Already off: no change, still checked.
    assert!(!set_enabled(&kind, &s.hub, "hero.dds", false, false).unwrap().enabled);

    let on = set_enabled(&kind, &s.hub, "HD Pack", true, false).unwrap();
    assert_eq!((on.place, on.enabled), (Place::Active, true));
    assert!(!kind.disabled_dir.join("HD Pack").exists());
    assert_eq!(tree(&kind.folder.join("HD Pack")), ["chars/", "chars/a.dds", "chars/b.dds"]);
    assert_eq!(std::fs::read(kind.folder.join("HD Pack/chars/b.dds")).unwrap(), b"DDS bb");
    simulate_cross_volume(false);
    assert!(!journal_exists(&s.hub));
    // No hidden copies left anywhere.
    assert!(tree(&kind.folder).iter().all(|p| !p.contains(ADDING_PREFIX)));
    assert!(tree(&store::root(&s.hub)).iter().all(|p| !p.contains(ADDING_PREFIX)));

    // Removing a disabled mod and putting it back returns it to the disabled store.
    let removed = remove(&kind, &s.hub, "hero.dds", Place::Disabled, false).unwrap();
    let back = store::put_back(&kind, &s.hub, &removed.id, false).unwrap();
    assert_eq!(back.place, Place::Disabled);
}

#[test]
fn move_toggle_same_volume() {
    move_kind_round_trip(false);
}

#[test]
fn move_toggle_across_volumes_copies_checks_then_deletes() {
    move_kind_round_trip(true);
}

#[test]
fn in_both_places_is_refused_until_one_is_kept() {
    let s = setup();
    let kind = textures_kind(&s.root);
    write_folder(&kind.folder.join("Pack"), &[("a.dds", b"new")]);
    write_folder(&kind.disabled_dir.join("pack"), &[("a.dds", b"old")]);
    assert!(matches!(set_enabled(&kind, &s.hub, "Pack", false, false), Err(ModError::Refused(_))));
    assert!(matches!(set_enabled(&kind, &s.hub, "Pack", true, false), Err(ModError::Refused(_))));
    let src = s.downloads.join("Pack");
    write_folder(&src, &[("a.dds", b"x")]);
    assert!(matches!(add(&kind, &s.hub, &src, OnExisting::Replace, false, &no()), Err(ModError::Refused(_))));
    assert!(matches!(keep_one(&kind, &s.hub, "Pack", Place::Active, true), Err(ModError::GameRunning)));
    let kept = keep_one(&kind, &s.hub, "Pack", Place::Active, false).unwrap();
    assert_eq!((kept.place, kept.enabled), (Place::Active, true));
    assert!(!kind.disabled_dir.join("pack").exists());
    let removed = store::list_removed_of(&s.hub, "textures").unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(std::fs::read(removed[0].entry.join("a.dds")).unwrap(), b"old", "the other copy is kept, not deleted");
}

#[test]
fn toggle_none_is_refused() {
    let s = setup();
    let kind = crate::check::tests::kind(&s.root, "packs", "packs", vec![hub_manifest::EntryKind::Folder], &[], Toggle::None);
    write_folder(&kind.folder.join("A"), &[("a.bin", b"a")]);
    assert!(matches!(set_enabled(&kind, &s.hub, "A", false, false), Err(ModError::Refused(_))));
    assert!(matches!(set_enabled(&kind, &s.hub, "A", false, true), Err(ModError::GameRunning)));
}

#[test]
fn ini_toggle_writes_the_game_file() {
    let s = setup();
    let kind = files_kind(&s.root);
    write_folder(&kind.folder.join("Mod"), &[("a.bin", b"a")]);
    let ini = kind.ini_file.clone().unwrap();
    std::fs::write(&ini, "; mine\r\n[Mod]\r\npart a|b = false\r\nenabled = true\r\n").unwrap();
    let off = set_enabled(&kind, &s.hub, "Mod", false, false).unwrap();
    assert!(!off.enabled);
    assert_eq!(std::fs::read_to_string(&ini).unwrap(), "; mine\r\n[Mod]\r\npart a|b = false\r\nenabled = false\r\n");
    assert!(set_enabled(&kind, &s.hub, "Mod", true, false).unwrap().enabled);
    assert!(matches!(set_enabled(&kind, &s.hub, "Other", true, false), Err(ModError::NotFound { .. })));
}

#[test]
fn copy_checked_verifies() {
    let s = setup();
    let file = s.downloads.join("f.zip");
    std::fs::write(&file, b"zipdata").unwrap();
    let to = s.root.join("copy.zip");
    assert!(matches!(copy_checked(&file, &to, Limits::default(), Some([0u8; 32]), &no()), Err(ModError::Verify(_))));
    let to2 = s.root.join("copy2.zip");
    let sha = crate::check::sha256_file(&file, &no()).unwrap();
    let c = copy_checked(&file, &to2, Limits::default(), Some(sha), &no()).unwrap();
    assert_eq!((c.files, c.size), (1, 7));
    assert!(matches!(copy_checked(&file, &to2, Limits::default(), None, &no()), Err(ModError::Exists { .. })));
}

#[test]
fn move_entry_refuses_paths_outside_roots() {
    let s = setup();
    let kind = files_kind(&s.root);
    let outside = s.downloads.join("x");
    std::fs::write(&outside, b"x").unwrap();
    let journal = Journal {
        op: JournalOp::Remove,
        from: outside.clone(),
        to: kind.folder.join("x"),
        stage: Stage::Copying,
        final_path: None,
        started_unix: 0,
    };
    let r = move_entry(&outside, &kind.folder.join("x"), &kind.allowed_roots(), &s.hub, journal, None, &no());
    assert!(matches!(r, Err(ModError::Outside(_))), "{r:?}");
    assert!(outside.exists());
}

// ---- recovery ----

fn write_j(hub: &Path, op: JournalOp, from: &Path, to: &Path, stage: Stage, final_path: Option<&Path>) {
    write_journal(
        hub,
        &Journal { op, from: from.into(), to: to.into(), stage, final_path: final_path.map(Into::into), started_unix: 1 },
    )
    .unwrap();
}

#[test]
fn recover_moves_a_half_added_copy_to_the_removed_store() {
    let s = setup();
    let kind = files_kind(&s.root);
    let src = s.downloads.join("Half");
    write_folder(&src, &[("a.bin", b"a"), ("b.bin", b"b")]);
    let staging = kind.folder.join(format!("{ADDING_PREFIX}Half"));
    write_folder(&staging, &[("a.bin", b"a")]);
    write_j(&s.hub, JournalOp::Add, &src, &staging, Stage::Copying, Some(&kind.folder.join("Half")));
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!staging.exists());
    assert!(tree(&kind.folder).is_empty());
    let removed = store::list_removed_of(&s.hub, "files").unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].info.as_ref().unwrap().name, "Half");
    assert!(removed[0].entry.join("a.bin").is_file());
    assert!(src.join("b.bin").is_file(), "the source is untouched");
    assert!(!journal_exists(&s.hub));
    // Nothing more to do the second time.
    assert!(recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap().is_empty());
}

#[test]
fn recover_finishes_a_checked_add() {
    let s = setup();
    let kind = files_kind(&s.root);
    let src = s.downloads.join("Done");
    write_folder(&src, &[("a.bin", b"a")]);
    CRASH_AT.with(|c| c.set(Some(Stage::Copied)));
    let r = add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no());
    CRASH_AT.with(|c| c.set(None));
    assert!(r.is_err());
    assert!(journal_exists(&s.hub));
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(kind.folder.join("Done").join("a.bin").is_file());
    assert!(!kind.folder.join(format!("{ADDING_PREFIX}Done")).exists());
    assert!(src.join("a.bin").is_file(), "an add never deletes its source");
    assert!(!journal_exists(&s.hub));
}

#[test]
fn recover_finishes_a_checked_cross_volume_move() {
    let s = setup();
    let kind = textures_kind(&s.root);
    write_folder(&kind.folder.join("Pack"), &[("a.dds", b"aa")]);
    simulate_cross_volume(true);
    CRASH_AT.with(|c| c.set(Some(Stage::Copied)));
    HARD_CRASH.with(|c| c.set(true));
    let r = set_enabled(&kind, &s.hub, "Pack", false, false);
    HARD_CRASH.with(|c| c.set(false));
    CRASH_AT.with(|c| c.set(None));
    simulate_cross_volume(false);
    assert!(r.is_err());
    // The checked copy is still hidden; the original is still in place.
    assert!(kind.folder.join("Pack").exists());
    assert!(kind.disabled_dir.join(format!("{ADDING_PREFIX}Pack")).exists());
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!kind.folder.join("Pack").exists());
    assert_eq!(std::fs::read(kind.disabled_dir.join("Pack/a.dds")).unwrap(), b"aa");
    assert!(!journal_exists(&s.hub));
}

#[test]
fn recover_keeps_both_when_the_copy_differs() {
    let s = setup();
    let kind = textures_kind(&s.root);
    write_folder(&kind.folder.join("Pack"), &[("a.dds", b"aa"), ("b.dds", b"b")]);
    write_folder(&kind.disabled_dir.join("Pack"), &[("a.dds", b"aa")]);
    write_j(
        &s.hub,
        JournalOp::Disable,
        &kind.folder.join("Pack"),
        &kind.disabled_dir.join(format!("{ADDING_PREFIX}Pack")),
        Stage::Copied,
        Some(&kind.disabled_dir.join("Pack")),
    );
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert!(notes[0].contains("both were kept"), "{notes:?}");
    assert!(kind.folder.join("Pack/b.dds").is_file());
    assert!(kind.disabled_dir.join("Pack/a.dds").is_file());
}

#[test]
fn recover_undoes_an_interrupted_cross_volume_copy() {
    let s = setup();
    let kind = textures_kind(&s.root);
    write_folder(&kind.folder.join("Pack"), &[("a.dds", b"aa"), ("b.dds", b"b")]);
    let staging = kind.disabled_dir.join(format!("{ADDING_PREFIX}Pack"));
    write_folder(&staging, &[("a.dds", b"a")]);
    write_j(&s.hub, JournalOp::Disable, &kind.folder.join("Pack"), &staging, Stage::Copying, Some(&kind.disabled_dir.join("Pack")));
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(kind.folder.join("Pack/b.dds").is_file(), "the original stays");
    assert!(!staging.exists());
    assert_eq!(store::list_removed_of(&s.hub, "textures").unwrap().len(), 1);
}

#[test]
fn recover_finishes_or_cleans_a_rename_remove() {
    let s = setup();
    let kind = files_kind(&s.root);
    // Rename happened, removed.json was written first: nothing missing.
    write_folder(&kind.folder.join("Kept"), &[("a.bin", b"a")]);
    let dir = store::removed_dir(&s.hub).join("5-files-Kept");
    std::fs::create_dir_all(&dir).unwrap();
    store::write_removed_info(
        &dir,
        &RemovedInfo { kind: "files".into(), name: "Kept".into(), source: Source::Folder, from: kind.folder.join("Kept"), removed_unix: 5, files: 1, size: 1 },
    )
    .unwrap();
    // The rename did not happen: the entry folder with only removed.json is cleaned up.
    write_j(&s.hub, JournalOp::Remove, &kind.folder.join("Kept"), &dir.join("Kept"), Stage::Copying, None);
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert!(!dir.exists());
    assert!(kind.folder.join("Kept/a.bin").is_file());

    // The rename happened but removed.json is missing: it is written.
    let dir = store::removed_dir(&s.hub).join("6-files-Gone");
    write_folder(&dir.join("Gone"), &[("a.bin", b"a")]);
    write_j(&s.hub, JournalOp::Remove, &kind.folder.join("Gone"), &dir.join("Gone"), Stage::Copying, None);
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let listed = store::list_removed_of(&s.hub, "files").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].info.as_ref().unwrap().name, "Gone");
}

#[test]
fn recover_sweeps_leftovers_and_damaged_journals() {
    let s = setup();
    let kind = files_kind(&s.root);
    write_zip(&kind.folder.join(format!("{ADDING_PREFIX}Loose.zip")), &[("a.bin", b"a")]);
    std::fs::create_dir_all(store::root(&s.hub)).unwrap();
    std::fs::write(store::journal_path(&s.hub), b"{ not json").unwrap();
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(store::root(&s.hub).join("journal.json.damaged").is_file());
    let removed = store::list_removed_of(&s.hub, "files").unwrap();
    assert_eq!(removed.len(), 1);
    let info = removed[0].info.as_ref().unwrap();
    assert_eq!((info.name.as_str(), info.source), ("Loose", Source::Zip));
    assert!(removed[0].entry.ends_with("Loose.zip"));
}

#[test]
fn recover_leaves_paths_outside_the_mod_folders() {
    let s = setup();
    let kind = files_kind(&s.root);
    let outside = s.downloads.join("precious");
    write_folder(&outside, &[("a.bin", b"a")]);
    write_j(
        &s.hub,
        JournalOp::Disable,
        &outside,
        &kind.folder.join(format!("{ADDING_PREFIX}precious")),
        Stage::Copied,
        Some(&kind.folder.join("precious")),
    );
    let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
    assert!(notes[0].contains("left as it is"), "{notes:?}");
    assert!(outside.join("a.bin").is_file());
    assert!(!journal_exists(&s.hub));
}

#[test]
fn journal_round_trip() {
    let s = setup();
    assert_eq!(read_journal(&s.hub).unwrap(), None);
    let j = Journal {
        op: JournalOp::PutBack,
        from: "a".into(),
        to: "b".into(),
        stage: Stage::Copied,
        final_path: None,
        started_unix: 7,
    };
    write_journal(&s.hub, &j).unwrap();
    let text = std::fs::read_to_string(store::journal_path(&s.hub)).unwrap();
    assert!(text.contains("\"put-back\"") && text.contains("\"copied\""), "{text}");
    assert_eq!(read_journal(&s.hub).unwrap(), Some(j));
    clear_journal(&s.hub).unwrap();
    clear_journal(&s.hub).unwrap();
    assert_eq!(read_journal(&s.hub).unwrap(), None);
}

// ---- adversarial file system cases ----

use crate::check::tests::dir_link;

#[test]
fn delete_for_good_needs_the_exact_id() {
    let s = setup();
    let kind = files_kind(&s.root);
    for name in ["Mod A", "Mod B"] {
        let src = s.downloads.join(name);
        write_folder(&src, &[("a.bin", name.as_bytes())]);
        add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no()).unwrap();
    }
    let a = remove(&kind, &s.hub, "Mod A", Place::Active, false).unwrap();
    let b = remove(&kind, &s.hub, "Mod B", Place::Active, false).unwrap();
    // Names Windows would turn into another folder: the removed store itself (" "), the same
    // entry under another spelling. Only the id exactly as listed is accepted.
    let aliases = [" ".to_string(), "  ".to_string(), format!("{}.", a.id), format!("{} ", a.id), a.id.to_uppercase()];
    for alias in &aliases {
        assert!(matches!(store::delete_for_good(&s.hub, alias), Err(ModError::NotFound { .. })), "{alias:?}");
        assert!(matches!(store::put_back(&kind, &s.hub, alias, false), Err(ModError::NotFound { .. })), "{alias:?}");
    }
    assert!(a.entry.join("a.bin").is_file());
    assert!(b.entry.join("a.bin").is_file());
    assert_eq!(store::list_removed(&s.hub).unwrap().len(), 2);
}

#[test]
fn delete_for_good_never_follows_a_link_inside_the_entry() {
    let s = setup();
    let kind = files_kind(&s.root);
    let outside = s.root.join("precious");
    write_folder(&outside, &[("keep.bin", b"keep")]);
    write_folder(&kind.folder.join("Linked"), &[("a.bin", b"a")]);
    if !dir_link(&outside, &kind.folder.join("Linked").join("link")) {
        eprintln!("skipped: could not create a link");
        return;
    }
    // Same volume: the folder is renamed with the link inside it, as it is.
    let removed = remove(&kind, &s.hub, "Linked", Place::Active, false).unwrap();
    store::delete_for_good(&s.hub, &removed.id).unwrap();
    assert!(!removed.dir.exists());
    assert_eq!(std::fs::read(outside.join("keep.bin")).unwrap(), b"keep");
}

#[test]
fn removed_entry_that_is_a_link_is_never_put_back_or_deleted() {
    let s = setup();
    let kind = files_kind(&s.root);
    let outside = s.root.join("precious");
    write_folder(&outside.join("Thing"), &[("keep.bin", b"keep")]);
    std::fs::create_dir_all(store::removed_dir(&s.hub)).unwrap();
    let id = "5-files-Thing";
    if !dir_link(&outside, &store::removed_dir(&s.hub).join(id)) {
        eprintln!("skipped: could not create a link");
        return;
    }
    assert!(matches!(store::delete_for_good(&s.hub, id), Err(ModError::NotFound { .. })));
    assert!(matches!(store::put_back(&kind, &s.hub, id, false), Err(ModError::NotFound { .. })));
    assert!(outside.join("Thing/keep.bin").is_file());
}

/// A name Windows cannot address directly ("Foo." is opened as "Foo"): Recomp Hub must not
/// move the other mod in its place.
#[cfg(windows)]
#[test]
fn a_name_with_a_trailing_dot_never_moves_its_twin() {
    let s = setup();
    for kind in [files_kind(&s.root), textures_kind(&s.root)] {
        write_folder(&kind.folder.join("Foo"), &[("a.dds", b"real")]);
        let dotted = PathBuf::from(format!(r"\\?\{}", kind.folder.join("Foo.").display()));
        std::fs::create_dir(&dotted).unwrap();
        std::fs::write(dotted.join("b.dds"), b"dotted").unwrap();
        assert!(remove(&kind, &s.hub, "Foo.", Place::Active, false).is_err());
        if kind.def.toggle == Toggle::Move {
            simulate_cross_volume(true);
            let r = set_enabled(&kind, &s.hub, "Foo.", false, false);
            simulate_cross_volume(false);
            assert!(r.is_err());
            assert!(set_enabled(&kind, &s.hub, "Foo.", false, false).is_err());
        }
        assert_eq!(std::fs::read(kind.folder.join("Foo").join("a.dds")).unwrap(), b"real");
        assert_eq!(std::fs::read(dotted.join("b.dds")).unwrap(), b"dotted");
        assert!(store::list_removed(&s.hub).unwrap().is_empty());
        assert!(!kind.disabled_dir.join("Foo").exists());
        // Clean up with verbatim paths (the temp folder's own cleanup may not manage).
        std::fs::remove_dir_all(&dotted).unwrap();
    }
}

#[test]
fn a_mod_named_like_the_store_metadata_is_refused_cleanly() {
    let s = setup();
    let kind = files_kind(&s.root);
    write_folder(&kind.folder.join("removed.json"), &[("a.bin", b"a")]);
    let r = remove(&kind, &s.hub, "removed.json", Place::Active, false);
    assert!(matches!(r, Err(ModError::BadName { .. })), "{r:?}");
    assert!(kind.folder.join("removed.json/a.bin").is_file());
    assert!(store::list_removed(&s.hub).unwrap().is_empty(), "no half entry is left in the store");
    assert!(!journal_exists(&s.hub));
}

#[test]
fn store_metadata_writes_never_touch_a_mod_file() {
    let s = setup();
    let dir = store::removed_dir(&s.hub).join("1-files-x");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("removed.json.tmp"), b"player data").unwrap();
    let info = RemovedInfo {
        kind: "files".into(),
        name: "removed.json.tmp".into(),
        source: Source::File,
        from: s.root.join("x"),
        removed_unix: 1,
        files: 1,
        size: 11,
    };
    store::write_removed_info(&dir, &info).unwrap();
    assert_eq!(std::fs::read(dir.join("removed.json.tmp")).unwrap(), b"player data");
    assert!(dir.join(store::REMOVED_JSON).is_file());
}

#[test]
fn a_source_changed_after_its_check_is_refused() {
    let s = setup();
    // A folder: one file becomes a program of the same size after the check.
    let kind = files_kind(&s.root);
    let src = s.downloads.join("Swap");
    write_folder(&src, &[("data.bin", b"DATA")]);
    let swapped = src.join("data.bin");
    AFTER_CHECK.with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::write(&swapped, b"MZ\x90\x00").unwrap())));
    let r = add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no());
    assert!(matches!(r, Err(ModError::Refused(_))), "{r:?}");
    assert!(tree(&kind.folder).is_empty(), "{:?}", tree(&kind.folder));
    assert!(!journal_exists(&s.hub));

    // A single file.
    let textures = textures_kind(&s.root);
    let tex = s.downloads.join("hero.dds");
    std::fs::write(&tex, b"DDS ").unwrap();
    let swapped = tex.clone();
    AFTER_CHECK.with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::write(&swapped, b"MZ\x90\x00").unwrap())));
    let r = add(&textures, &s.hub, &tex, OnExisting::Refuse, false, &no());
    assert!(matches!(r, Err(ModError::Refused(_))), "{r:?}");
    assert!(tree(&textures.folder).is_empty(), "{:?}", tree(&textures.folder));

    // A zip swapped for a hostile one of the same size: refused (the copy is checked again).
    let zip = s.downloads.join("Pack.zip");
    write_zip(&zip, &[("data/aaaaaaaa.bin", b"x")]);
    let hostile = s.root.join("hostile.zip");
    write_zip(&hostile, &[("data/aaaaaaaa.exe", b"x")]);
    assert_eq!(std::fs::metadata(&zip).unwrap().len(), std::fs::metadata(&hostile).unwrap().len());
    let (z, h) = (zip.clone(), hostile.clone());
    AFTER_CHECK.with(|hk| *hk.borrow_mut() = Some(Box::new(move || {
        std::fs::copy(&h, &z).unwrap();
    })));
    let r = add(&kind, &s.hub, &zip, OnExisting::Refuse, false, &no());
    assert!(r.is_err(), "{r:?}");
    assert!(tree(&kind.folder).is_empty(), "{:?}", tree(&kind.folder));
    assert!(!journal_exists(&s.hub));
}

#[test]
fn long_kind_ids_and_names_can_be_removed() {
    let s = setup();
    let id = "k".repeat(64);
    let kind = crate::check::tests::kind(&s.root, &id, "long", vec![hub_manifest::EntryKind::Folder], &[], Toggle::Move);
    let name = "n".repeat(crate::check::MAX_NAME_BYTES);
    let src = s.downloads.join(&name);
    write_folder(&src, &[("a.bin", b"a")]);
    add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no()).unwrap();
    let removed = remove(&kind, &s.hub, &name, Place::Active, false).unwrap();
    assert!(removed.entry.join("a.bin").is_file());
    // A second one with the same name and time gets its own entry.
    add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no()).unwrap();
    let again = remove(&kind, &s.hub, &name, Place::Active, false).unwrap();
    assert_ne!(again.id, removed.id);
    assert!(again.id.len() <= 200, "{}", again.id.len());
    let back = store::put_back(&kind, &s.hub, &removed.id, false).unwrap();
    assert_eq!(back.name, name);
}

#[test]
fn replace_when_the_old_one_cannot_be_moved_keeps_it() {
    let s = setup();
    let kind = files_kind(&s.root);
    let src = s.downloads.join("Mod");
    write_folder(&src, &[("a.bin", b"old")]);
    add(&kind, &s.hub, &src, OnExisting::Refuse, false, &no()).unwrap();
    // The removed store cannot be created: a file is in its place.
    std::fs::write(store::removed_dir(&s.hub), b"in the way").unwrap();
    let newer = s.downloads.join("new").join("Mod");
    write_folder(&newer, &[("a.bin", b"new")]);
    assert!(add(&kind, &s.hub, &newer, OnExisting::Replace, false, &no()).is_err());
    assert_eq!(std::fs::read(kind.folder.join("Mod/a.bin")).unwrap(), b"old");
    assert_eq!(tree(&kind.folder), ["Mod/", "Mod/a.bin"]);
    assert!(!journal_exists(&s.hub));
}

/// Every place a mod's bytes can be after an operation and its recovery: listed mods (both
/// places) and removed entries, as (where, file contents).
fn holdings(kind: &Kind, hub: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for m in crate::scan::list(kind).unwrap() {
        let file = if m.path.is_dir() { m.path.join("a.bin") } else { m.path.clone() };
        out.push((format!("{:?}", m.place), std::fs::read(file).unwrap_or_default()));
    }
    for r in store::list_removed(hub).unwrap() {
        let file = if r.entry.is_dir() { r.entry.join("a.bin") } else { r.entry.clone() };
        out.push(("removed".into(), std::fs::read(file).unwrap_or_default()));
    }
    out
}

fn no_hidden_copies(s: &Setup, at: &str) {
    for base in [s.root.join("mods"), store::root(&s.hub)] {
        let t = tree(&base);
        assert!(t.iter().all(|p| !p.contains(ADDING_PREFIX)), "{at}: {t:?}");
    }
}

#[test]
fn a_crash_at_any_stage_loses_nothing() {
    #[derive(Debug, Clone, Copy)]
    enum Op {
        Add,
        Replace,
        Remove,
        Disable,
        PutBack,
    }
    for op in [Op::Add, Op::Replace, Op::Remove, Op::Disable, Op::PutBack] {
        for (cross, hard) in [(false, false), (true, false), (false, true), (true, true)] {
            for stage in [Stage::Copying, Stage::Copied, Stage::Done] {
                let s = setup();
                let kind = textures_kind(&s.root);
                let old = s.downloads.join("old").join("Pack");
                write_folder(&old, &[("a.bin", b"old")]);
                let new = s.downloads.join("Pack");
                write_folder(&new, &[("a.bin", b"new")]);
                if !matches!(op, Op::Add) {
                    add(&kind, &s.hub, &old, OnExisting::Refuse, false, &no()).unwrap();
                }
                let removed_id = if matches!(op, Op::PutBack) {
                    Some(remove(&kind, &s.hub, "Pack", Place::Active, false).unwrap().id)
                } else {
                    None
                };
                simulate_cross_volume(cross);
                CRASH_AT.with(|c| c.set(Some(stage)));
                HARD_CRASH.with(|c| c.set(hard));
                let _ = match op {
                    Op::Add => add(&kind, &s.hub, &new, OnExisting::Refuse, false, &no()).map(|_| ()),
                    Op::Replace => add(&kind, &s.hub, &new, OnExisting::Replace, false, &no()).map(|_| ()),
                    Op::Remove => remove(&kind, &s.hub, "Pack", Place::Active, false).map(|_| ()),
                    Op::Disable => set_enabled(&kind, &s.hub, "Pack", false, false).map(|_| ()),
                    Op::PutBack => store::put_back(&kind, &s.hub, removed_id.as_deref().unwrap(), false).map(|_| ()),
                };
                HARD_CRASH.with(|c| c.set(false));
                CRASH_AT.with(|c| c.set(None));
                simulate_cross_volume(false);
                let notes = recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap();
                let at = format!("{op:?} cross={cross} hard={hard} crash at {stage:?}: {notes:?}");
                assert!(!journal_exists(&s.hub), "{at}");
                no_hidden_copies(&s, &at);
                let held = holdings(&kind, &s.hub);
                let has = |bytes: &[u8]| held.iter().any(|(_, b)| b == bytes);
                if !matches!(op, Op::Add) {
                    assert!(has(b"old"), "{at}: the old mod is gone: {held:?}");
                }
                assert_eq!(std::fs::read(new.join("a.bin")).unwrap(), b"new", "{at}: the source changed");
                assert_eq!(std::fs::read(old.join("a.bin")).unwrap(), b"old", "{at}: the source changed");
                // Nothing is listed twice in the kind's places (in both places counts as twice).
                let active = held.iter().filter(|(w, _)| w != "removed").count();
                assert!(active <= 1, "{at}: {held:?}");
                // A second recovery has nothing to do.
                assert!(recover_kinds(std::slice::from_ref(&kind), &s.hub).unwrap().is_empty(), "{at}");
            }
        }
    }
}

// ---- master switch ----

fn ctx_with_config(root: &Path) -> GameContext {
    let text = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
[paths]
config = "{game_dir}/game.ini"
"#;
    GameContext { manifest: hub_manifest::Manifest::parse(text).unwrap(), game_dir: root.to_path_buf(), system: hub_core::SystemDirs::from_env(), imported: None }
}

#[test]
fn master_switch_round_trip() {
    let s = setup();
    let ctx = ctx_with_config(&s.root);
    let mut kind = files_kind(&s.root);
    assert_eq!(switch_state(&ctx, &s.hub, &kind).unwrap(), None);
    assert!(matches!(set_switch(&ctx, &s.hub, &kind, false, false), Err(ModError::Refused(_))));
    kind.def.switch = Some("mods/file_mods".into());
    let st = switch_state(&ctx, &s.hub, &kind).unwrap().unwrap();
    assert_eq!((st.value, st.on, st.held_by_safe_mode), (None, true, false));

    let cfg = s.root.join("game.ini");
    std::fs::write(&cfg, "; keep me\n[mods]\nfile_mods = 0\nother = 1\n").unwrap();
    assert!(!switch_state(&ctx, &s.hub, &kind).unwrap().unwrap().on);
    assert!(matches!(set_switch(&ctx, &s.hub, &kind, true, true), Err(ModError::GameRunning)));
    let st = set_switch(&ctx, &s.hub, &kind, true, false).unwrap();
    assert!(st.on);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "; keep me\n[mods]\nfile_mods = true\nother = 1\n");
    assert!(!set_switch(&ctx, &s.hub, &kind, false, false).unwrap().on);

    // Safe Mode holds the key while its restore is pending.
    let restore = hub_core::safe_mode::Restore {
        config: cfg.clone(),
        keys: [("mods/file_mods".to_string(), (Some("true".to_string()), "false".to_string()))].into(),
        created: false,
    };
    std::fs::create_dir_all(&s.hub).unwrap();
    std::fs::write(s.hub.join(hub_core::safe_mode::RESTORE_FILE), serde_json::to_vec(&restore).unwrap()).unwrap();
    assert!(switch_state(&ctx, &s.hub, &kind).unwrap().unwrap().held_by_safe_mode);
    assert!(matches!(set_switch(&ctx, &s.hub, &kind, true, false), Err(ModError::Refused(_))));
}

#[test]
fn master_switch_reads_and_writes_like_the_game() {
    let s = setup();
    let ctx = ctx_with_config(&s.root);
    let mut kind = files_kind(&s.root);
    kind.def.switch = Some("mods/file_mods".into());
    let cfg = s.root.join("game.ini");
    let state = |text: &[u8]| {
        std::fs::write(&cfg, text).unwrap();
        let st = switch_state(&ctx, &s.hub, &kind).unwrap().unwrap();
        (st.value, st.on)
    };
    // Exact lower-case words only (the game's parseBool); the raw value is shown.
    assert_eq!(state(b"[mods]\nfile_mods = TRUE\n"), (Some("TRUE".into()), false));
    assert_eq!(state(b"[mods]\nfile_mods = yes\n"), (Some("yes".into()), true));
    // The last line wins; other sections and keys do not count.
    assert_eq!(state(b"[mods]\nfile_mods = true\nfile_mods = false\n"), (Some("false".into()), false));
    assert_eq!(state(b"[mod]\nfile_mods = false\n[mods]\nother = 0\n"), (None, true));
    // Where another reader could see another value (inline comment, a section that differs by
    // case, a BOM before the header), the state is not shown at all.
    for text in [&b"[mods]\nfile_mods = true ; note\n"[..], b"[MODS]\nfile_mods = false\n", b"\xEF\xBB\xBF[mods]\nfile_mods = false\n"] {
        std::fs::write(&cfg, text).unwrap();
        let st = switch_state(&ctx, &s.hub, &kind);
        assert!(matches!(st, Err(ModError::Refused(_))), "{:?}: {st:?}", String::from_utf8_lossy(text));
    }

    // Ambiguous files are refused and left as they were.
    for text in [
        &b"[mods]\nfile_mods = false ; note\n"[..],
        b"[MODS]\nfile_mods = false\n",
        b"[ mods ]\nfile_mods = false\n",
        b"\xEF\xBB\xBF[mods]\nfile_mods = false\n",
    ] {
        std::fs::write(&cfg, text).unwrap();
        let result = set_switch(&ctx, &s.hub, &kind, true, false);
        assert!(matches!(result, Err(ModError::Refused(_))), "{:?}: {result:?}", String::from_utf8_lossy(text));
        assert_eq!(std::fs::read(&cfg).unwrap(), text);
    }

    // Duplicates: the last line is the one changed, byte for byte.
    std::fs::write(&cfg, b"[mods]\r\nfile_mods = false\r\nfile_mods = false\r\n").unwrap();
    assert!(set_switch(&ctx, &s.hub, &kind, true, false).unwrap().on);
    assert_eq!(std::fs::read(&cfg).unwrap(), b"[mods]\r\nfile_mods = false\r\nfile_mods = true\r\n");
}

#[test]
fn master_switch_is_not_shown_when_readers_disagree() {
    let s = setup();
    let ctx = ctx_with_config(&s.root);
    let mut kind = files_kind(&s.root);
    kind.def.switch = Some("mods/file_mods".into());
    let cfg = s.root.join("game.ini");
    // A game that lower-cases keys reads these as off; an exact reader sees no value (on).
    for text in [
        &b"[mods]\nFile_Mods = false\n"[..],
        b"[mods]\nfile_mods = true\nFILE_MODS = false\n",
        b"[mods]\nfile_mods = true\n\x1a\n[mods]\nfile_mods = false\n",
    ] {
        std::fs::write(&cfg, text).unwrap();
        let state = switch_state(&ctx, &s.hub, &kind);
        assert!(matches!(state, Err(ModError::Refused(_))), "{:?}: {state:?}", String::from_utf8_lossy(text));
    }
}
