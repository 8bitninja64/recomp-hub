//! Files that several enabled folder mods both contain (design "Conflicts and order"). Read-only.
//!
//! Only for kinds with `conflicts = true` and `order = "alphabetical"`; other kinds give no
//! conflicts. Among enabled mods with [`crate::Source::Folder`] in the active place (state not a
//! link), files with the same relative path (compared ignoring ASCII case, `/` separators)
//! conflict; the mod whose name sorts later by [`game_order`] wins. Zip mods are not opened: the
//! game matches their contents itself ("checked by the game").
//!
//! Overlaps are reported per pair of mods: "N files also changed by <other>", and which of the two
//! the game uses. When three or more mods share a file, the last of them in [`game_order`] is the
//! one the game uses in the end.

use crate::check::Limits;
use crate::{Kind, Mod, ModError, ModState, Place, Source};
use hub_manifest::ModOrder;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

/// At most this many example paths are kept per overlap.
pub const MAX_EXAMPLES: usize = 20;

/// The game's order of mod names: the order the game sorts them in before applying them, which is
/// plain byte order of the UTF-8 names (C++ `std::string` `<`, as a C++ game's mod scan sorts).
/// So upper-case ASCII letters sort before lower-case ones (`"Zeta"` before `"alpha"`).
/// Showing any other order would name the wrong winner (docs/PHASE3_DESIGN.md "Conflicts and
/// order").
pub fn game_order(a: &str, b: &str) -> Ordering {
    a.as_bytes().cmp(b.as_bytes())
}

/// One mod's overlap with one other mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    /// The other mod's name.
    pub other: String,
    /// Number of files both change.
    pub files: u64,
    /// Up to [`MAX_EXAMPLES`] of those relative paths (`/` separators, as found in this mod).
    pub examples: Vec<String>,
    /// This mod's version of those files is the one the game uses.
    pub this_wins: bool,
}

/// The overlaps of one mod, ordered by the other mod's name ([`game_order`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModConflicts {
    pub name: String,
    pub overlaps: Vec<Overlap>,
}

/// `(lower-cased path, path as found)` of the regular files below `folder`, sorted by the
/// lower-cased path; on a case-sensitive file system two files that differ only in case are one
/// path for the game, so only the first is kept.
fn files(folder: &Path, limits: Limits) -> std::io::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    crate::scan::walk(folder, limits, |relative, _| {
        let mut text = String::new();
        for (i, part) in relative.components().enumerate() {
            if i > 0 {
                text.push('/');
            }
            text.push_str(&part.as_os_str().to_string_lossy());
        }
        out.push((text.to_ascii_lowercase(), text));
    })?;
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    Ok(out)
}

/// Relative paths of the regular files below `folder` (lower-cased ASCII, `/` separators),
/// walked without following links, within `limits` (files past a limit are left out). Sorted.
pub fn file_list(folder: &Path, limits: Limits) -> std::io::Result<Vec<String>> {
    Ok(files(folder, limits)?.into_iter().map(|(lower, _)| lower).collect())
}

/// Conflicts among `mods` (as listed by [`crate::scan::list`] for `kind`). Only mods with at
/// least one overlap are returned, in [`game_order`].
pub fn find(kind: &Kind, mods: &[Mod]) -> Result<Vec<ModConflicts>, ModError> {
    if !kind.def.conflicts || kind.def.order != ModOrder::Alphabetical {
        return Ok(Vec::new());
    }
    let mut candidates: Vec<&Mod> = mods
        .iter()
        .filter(|m| m.enabled && m.source == Source::Folder && m.place == Place::Active && m.state != ModState::SkippedLink)
        .collect();
    candidates.sort_by(|a, b| game_order(&a.name, &b.name));
    candidates.dedup_by(|a, b| a.name == b.name);

    // lower-cased path -> (mod index, path as found in that mod)
    let mut owners: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for (index, m) in candidates.iter().enumerate() {
        for (lower, found) in files(&m.path, Limits::default())? {
            owners.entry(lower).or_default().push((index, found));
        }
    }

    // (this mod, other mod) -> (count, examples as found in this mod)
    let mut pairs: BTreeMap<(usize, usize), (u64, Vec<String>)> = BTreeMap::new();
    for holders in owners.values().filter(|h| h.len() > 1) {
        for (a, found) in holders {
            for (b, _) in holders {
                if a == b {
                    continue;
                }
                let entry = pairs.entry((*a, *b)).or_default();
                entry.0 += 1;
                if entry.1.len() < MAX_EXAMPLES {
                    entry.1.push(found.clone());
                }
            }
        }
    }

    let mut out: Vec<ModConflicts> = Vec::new();
    for ((a, b), (files, examples)) in pairs {
        let overlap = Overlap { other: candidates[b].name.clone(), files, examples, this_wins: a > b };
        match out.last_mut() {
            Some(last) if last.name == candidates[a].name => last.overlaps.push(overlap),
            _ => out.push(ModConflicts { name: candidates[a].name.clone(), overlaps: vec![overlap] }),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_manifest::{EntryKind, ModKind, Toggle};
    use std::path::PathBuf;

    fn kind(dir: &Path, conflicts: bool, order: ModOrder) -> Kind {
        let def = ModKind {
            id: "files".into(),
            label: "File mods".into(),
            description: String::new(),
            folder: "files".into(),
            entries: vec![EntryKind::Folder, EntryKind::Zip],
            extensions: vec![],
            order,
            conflicts,
            switch: None,
            toggle: Toggle::None,
            ini: None,
            skip: vec![],
        };
        Kind {
            def,
            mods_dir: dir.join("mods"),
            folder: dir.join("mods/files"),
            ini_file: None,
            store_dir: dir.join("hub/mods"),
            disabled_dir: dir.join("hub/mods/disabled/files"),
        }
    }

    fn folder_mod(path: PathBuf, enabled: bool) -> Mod {
        Mod {
            kind: "files".into(),
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            source: Source::Folder,
            place: Place::Active,
            path,
            size: 0,
            files: 0,
            count_complete: true,
            modified: None,
            enabled,
            other_ini_lines: 0,
            state: ModState::Ok,
        }
    }

    fn write(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }

    #[test]
    fn game_order_is_byte_order() {
        assert_eq!(game_order("a", "b"), Ordering::Less);
        assert_eq!(game_order("Zeta", "alpha"), Ordering::Less);
        assert_eq!(game_order("10 x", "2 x"), Ordering::Less);
        assert_eq!(game_order("a", "a"), Ordering::Equal);
        assert_eq!(game_order("é", "z"), Ordering::Greater);
    }

    #[test]
    fn file_list_is_lowercase_slash_separated_and_sorted() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("m/Data/Weapon.BIN"));
        write(&dir.path().join("m/a.txt"));
        assert_eq!(file_list(&dir.path().join("m"), Limits::default()).unwrap(), vec!["a.txt", "data/weapon.bin"]);
    }

    #[test]
    fn later_name_wins_ignoring_path_case() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("mods/files");
        write(&files.join("Alpha/data/Weapon.bin"));
        write(&files.join("Alpha/data/only-alpha.bin"));
        write(&files.join("beta/DATA/weapon.BIN"));
        write(&files.join("beta/char.bin"));
        write(&files.join("Gamma/char.bin"));
        write(&files.join("off/char.bin"));
        let mods = vec![
            folder_mod(files.join("beta"), true),
            folder_mod(files.join("Alpha"), true),
            folder_mod(files.join("Gamma"), true),
            folder_mod(files.join("off"), false),
        ];
        let found = find(&kind(dir.path(), true, ModOrder::Alphabetical), &mods).unwrap();
        // Byte order: "Alpha" < "Gamma" < "beta".
        assert_eq!(
            found,
            vec![
                ModConflicts {
                    name: "Alpha".into(),
                    overlaps: vec![Overlap { other: "beta".into(), files: 1, examples: vec!["data/Weapon.bin".into()], this_wins: false }],
                },
                ModConflicts {
                    name: "Gamma".into(),
                    overlaps: vec![Overlap { other: "beta".into(), files: 1, examples: vec!["char.bin".into()], this_wins: false }],
                },
                ModConflicts {
                    name: "beta".into(),
                    overlaps: vec![
                        Overlap { other: "Alpha".into(), files: 1, examples: vec!["DATA/weapon.BIN".into()], this_wins: true },
                        Overlap { other: "Gamma".into(), files: 1, examples: vec!["char.bin".into()], this_wins: true },
                    ],
                },
            ]
        );
    }

    #[test]
    fn only_enabled_active_folder_mods_of_alphabetical_conflict_kinds() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("mods/files");
        write(&files.join("a/x.bin"));
        write(&files.join("b/x.bin"));
        let mut zip = folder_mod(files.join("b"), true);
        zip.source = Source::Zip;
        let mut link = folder_mod(files.join("b"), true);
        link.state = ModState::SkippedLink;
        let mut disabled = folder_mod(files.join("b"), true);
        disabled.place = Place::Disabled;
        let a = folder_mod(files.join("a"), true);
        for other in [zip, link, disabled] {
            let found = find(&kind(dir.path(), true, ModOrder::Alphabetical), &[a.clone(), other]).unwrap();
            assert!(found.is_empty());
        }
        let both = [a.clone(), folder_mod(files.join("b"), true)];
        assert_eq!(find(&kind(dir.path(), true, ModOrder::Alphabetical), &both).unwrap().len(), 2);
        assert!(find(&kind(dir.path(), false, ModOrder::Alphabetical), &both).unwrap().is_empty());
        assert!(find(&kind(dir.path(), true, ModOrder::None), &both).unwrap().is_empty());
    }

    #[test]
    fn examples_are_limited_but_counts_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("mods/files");
        for i in 0..MAX_EXAMPLES + 5 {
            write(&files.join(format!("a/f{i:03}")));
            write(&files.join(format!("b/f{i:03}")));
        }
        let mods = [folder_mod(files.join("a"), true), folder_mod(files.join("b"), true)];
        let found = find(&kind(dir.path(), true, ModOrder::Alphabetical), &mods).unwrap();
        assert_eq!(found[0].overlaps[0].files, (MAX_EXAMPLES + 5) as u64);
        assert_eq!(found[0].overlaps[0].examples.len(), MAX_EXAMPLES);
    }
}
