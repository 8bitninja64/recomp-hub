//! The game's font for the launcher's text (manifest `artwork.font`, `artwork.prepared.font`).
//!
//! The file is checked first (`hub_core::theme::check_font`), then registered with the window's
//! text system under a name of Recomp Hub's own, so a game's font never replaces a system font of
//! the same name. Characters the game's font lacks come from the system's fonts.

use hub_core::state;
use slint::fontique_012::{fontique, shared_collection};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A file already read: its path, its size and time, and its family name (None: not usable).
type Known = (PathBuf, Option<(u64, u64)>, Option<String>);

thread_local! {
    static KNOWN: RefCell<Vec<Known>> = const { RefCell::new(Vec::new()) };
}

/// The family name for this font file, or None when it is not a usable font. A file is read once
/// (again when it changed).
pub fn family(path: &Path) -> Option<String> {
    let stamp = state::stamp(path);
    KNOWN.with_borrow_mut(|known| {
        if let Some((_, _, name)) = known.iter().find(|(p, s, _)| p == path && *s == stamp) {
            return name.clone();
        }
        let name = format!("Recomp Hub Game Font {}", known.len() + 1);
        let usable = std::fs::read(path).is_ok_and(|bytes| register(bytes, &name));
        let name = usable.then_some(name);
        known.push((path.to_path_buf(), stamp, name.clone()));
        name
    })
}

/// Registers font data under `name`. False when nothing in it is a font.
fn register(bytes: Vec<u8>, name: &str) -> bool {
    // The font reader sees a file of the game's: whatever is wrong with it, the window stays.
    let result = std::panic::catch_unwind(|| {
        let names = fontique::FontInfoOverride { family_name: Some(name), ..Default::default() };
        shared_collection().register_fonts(fontique::Blob::new(Arc::new(bytes)), Some(names))
    });
    result.is_ok_and(|fonts| fonts.iter().any(|(_, f)| !f.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any_system_font() -> Option<Vec<u8>> {
        let mut collection = shared_collection();
        let names: Vec<String> = collection.family_names().map(str::to_string).collect();
        names.iter().find_map(|n| {
            let family = collection.family_by_name(n)?;
            let blob = family.fonts().first()?.load(None)?;
            let data: &[u8] = blob.as_ref();
            // A single font, not a collection.
            matches!(data.get(..4), Some([0, 1, 0, 0] | b"OTTO")).then(|| data.to_vec())
        })
    }

    #[test]
    fn registers_fonts_under_its_own_name_and_refuses_other_files() {
        crate::ui_harness::init_platform();
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.ttf");
        std::fs::write(&junk, [&[0u8, 1, 0, 0][..], &[7; 400]].concat()).unwrap();
        assert_eq!(family(&junk), None, "looks like a font at its start only");
        assert_eq!(family(&dir.path().join("missing.ttf")), None);
        let Some(data) = any_system_font() else {
            eprintln!("no system font to test with");
            return;
        };
        let font = dir.path().join("game.ttf");
        std::fs::write(&font, data).unwrap();
        let name = family(&font).expect("a real font is usable");
        assert!(name.starts_with("Recomp Hub Game Font"));
        assert!(shared_collection().family_by_name(&name).is_some());
        assert_eq!(family(&font).as_deref(), Some(name.as_str()), "read once");
    }
}
