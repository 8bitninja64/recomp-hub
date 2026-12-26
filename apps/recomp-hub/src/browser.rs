//! The in-app file browser used by setup. System file dialogs often do not appear in Steam Deck
//! Game Mode and are awkward with a controller, so Recomp Hub has its own: a list moved with
//! up/down, entered with confirm, left with back. It only lists; it never changes anything.

use hub_i18n::{tr, trn};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    Folder,
    File,
    UseFolder,
    Up,
    Place,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub kind: RowKind,
    pub path: PathBuf,
}

/// What the browser is choosing.
#[derive(Debug, Clone)]
pub struct Target {
    pub files: bool,
    pub folders: bool,
    /// Accepted file extensions (lower case).
    pub extensions: Vec<String>,
    /// A folder qualifies only if it contains one of these files (case-insensitive), e.g.
    /// recomp-hub.toml; empty: every folder qualifies.
    pub folder_markers: Vec<String>,
}

pub enum Activated {
    /// Stay in the browser (moved into a folder).
    Moved,
    Chosen(PathBuf),
    Nothing,
}

pub struct Browser {
    pub target: Target,
    /// None: the list of places (drives, home...).
    pub dir: Option<PathBuf>,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub top: usize,
    pub error: Option<String>,
}

pub const VISIBLE_ROWS: usize = 9;

impl Browser {
    pub fn new(target: Target, start: Option<PathBuf>) -> Browser {
        let mut b = Browser { target, dir: None, rows: vec![], selected: 0, top: 0, error: None };
        let start = start.filter(|p| p.is_dir());
        b.open(start);
        b
    }

    pub fn open(&mut self, dir: Option<PathBuf>) {
        let previous = self.dir.clone();
        self.dir = dir;
        self.error = None;
        self.rows = match self.dir.clone() {
            None => places(),
            Some(dir) => self.list(&dir),
        };
        self.selected = 0;
        // Coming back up: select the folder we came from.
        if let Some(prev) = previous
            && let Some(i) = self.rows.iter().position(|r| r.path == prev && r.kind == RowKind::Folder)
        {
            self.selected = i;
        }
        self.top = 0;
        self.scroll_into_view();
    }

    fn list(&mut self, dir: &Path) -> Vec<Row> {
        let mut rows = Vec::new();
        rows.push(Row {
            label: tr!("Up one folder"),
            detail: String::new(),
            kind: RowKind::Up,
            path: dir.parent().map(Path::to_path_buf).unwrap_or_default(),
        });
        if self.target.folders && self.folder_qualifies(dir) {
            rows.push(Row { label: tr!("Use this folder"), detail: name_of(dir), kind: RowKind::UseFolder, path: dir.to_path_buf() });
        }
        let mut folders = Vec::new();
        let mut files = Vec::new();
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name.starts_with('$') {
                        continue;
                    }
                    let path = entry.path();
                    // metadata() follows links, so linked folders can be entered.
                    let Ok(meta) = std::fs::metadata(&path) else { continue };
                    if meta.is_dir() {
                        folders.push(Row { label: name, detail: String::new(), kind: RowKind::Folder, path });
                    } else if self.target.files && has_extension(&name, &self.target.extensions) {
                        files.push(Row { label: name, detail: size_text(meta.len()), kind: RowKind::File, path });
                    }
                }
            }
            Err(e) => self.error = Some(tr!("This folder cannot be opened: {error}", error = e)),
        }
        let key = |r: &Row| r.label.to_lowercase();
        folders.sort_by_key(key);
        files.sort_by_key(key);
        rows.extend(files);
        rows.extend(folders);
        rows
    }

    fn folder_qualifies(&self, dir: &Path) -> bool {
        self.target.folder_markers.is_empty()
            || self.target.folder_markers.iter().any(|m| hub_core::verify::find_case_insensitive(dir, m).is_some())
    }

    pub fn move_by(&mut self, delta: i64) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as i64 - 1;
        self.selected = (self.selected as i64 + delta).clamp(0, last) as usize;
        self.scroll_into_view();
    }

    fn scroll_into_view(&mut self) {
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + VISIBLE_ROWS {
            self.top = self.selected + 1 - VISIBLE_ROWS;
        }
    }

    pub fn visible(&self) -> &[Row] {
        let end = (self.top + VISIBLE_ROWS).min(self.rows.len());
        &self.rows[self.top..end]
    }

    pub fn click(&mut self, visible_index: usize) -> Activated {
        self.selected = (self.top + visible_index).min(self.rows.len().saturating_sub(1));
        self.activate()
    }

    pub fn activate(&mut self) -> Activated {
        let Some(row) = self.rows.get(self.selected).cloned() else { return Activated::Nothing };
        match row.kind {
            RowKind::Folder | RowKind::Place => {
                self.open(Some(row.path));
                Activated::Moved
            }
            RowKind::Up => {
                self.up();
                Activated::Moved
            }
            RowKind::File | RowKind::UseFolder => Activated::Chosen(row.path),
        }
    }

    pub fn up(&mut self) {
        // Above a drive or the file system root: the list of places.
        let parent = self.dir.as_ref().and_then(|d| d.parent()).map(Path::to_path_buf);
        self.open(parent);
    }

    pub fn location(&self) -> String {
        match &self.dir {
            // TRANSLATORS: the top of the file browser: drives, home folder and other start points.
            None => tr!("Places"),
            Some(d) => d.display().to_string(),
        }
    }
}

/// The file name ends in `.<ext>` for one of `extensions` (lower case, without the dot; may
/// have several parts such as `tar.gz`), ignoring ASCII case.
fn has_extension(name: &str, extensions: &[String]) -> bool {
    let name = name.to_ascii_lowercase();
    extensions.iter().any(|ext| name.len() > ext.len() + 1 && name.ends_with(ext.as_str()) && name[..name.len() - ext.len()].ends_with('.'))
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

pub fn size_text(bytes: u64) -> String {
    const UNITS: usize = 5;
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let size = format!("{value:.1}");
    match unit {
        0 => trn!("{n} byte", "{n} bytes", bytes),
        1 => tr!("{size} KB", size = size),
        2 => tr!("{size} MB", size = size),
        3 => tr!("{size} GB", size = size),
        _ => tr!("{size} TB", size = size),
    }
}

/// Starting points: the home folder, common game locations, and drives or mounted media.
fn places() -> Vec<Row> {
    let mut rows = Vec::new();
    let mut add = |label: String, path: PathBuf| {
        if path.is_dir() && !rows.iter().any(|r: &Row| r.path == path) {
            rows.push(Row { detail: path.display().to_string(), label, kind: RowKind::Place, path });
        }
    };
    let home = hub_core::SystemDirs::from_env().home;
    if let Some(home) = &home {
        // TRANSLATORS: the user's home folder (a start point of the file browser).
        add(tr!("Home"), home.clone());
        add(tr!("Downloads"), home.join("Downloads"));
        add(tr!("Desktop"), home.join("Desktop"));
        add(tr!("Documents"), home.join("Documents"));
    }
    #[cfg(windows)]
    for letter in b'A'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", letter as char));
        add(tr!("Drive {drive}", drive = format!("{}:", letter as char)), root);
    }
    #[cfg(unix)]
    {
        // Steam Deck SD cards and USB drives are mounted under /run/media.
        for base in ["/run/media", "/media", "/mnt"] {
            for drive in drives_under(Path::new(base), &is_mount_point) {
                add(tr!("Drive {drive}", drive = name_of(&drive)), drive);
            }
        }
        // TRANSLATORS: the root of the file system (/) in the file browser.
        add(tr!("Computer"), PathBuf::from("/"));
    }
    rows
}

/// The drives below a folder where systems mount them, by name. A drive is `<base>/<volume>` or
/// `<base>/<user>/<volume>`; which one it is shows in what is mounted, so the folders on a card
/// are never taken for drives. A folder with nothing mounted in it is listed itself.
#[cfg(unix)]
fn drives_under(base: &Path, is_mount: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let folders = |dir: &Path| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> =
            std::fs::read_dir(dir).map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
        // The system's own order is random.
        found.sort_by_key(|p| name_of(p).to_lowercase());
        found
    };
    let mut drives = Vec::new();
    for folder in folders(base) {
        let mut volumes = if is_mount(&folder) { Vec::new() } else { folders(&folder) };
        volumes.retain(|v| is_mount(v));
        if volumes.is_empty() {
            drives.push(folder);
        } else {
            drives.extend(volumes);
        }
    }
    drives
}

/// Something is mounted at `path`: it is on another device than the folder that holds it.
#[cfg(unix)]
fn is_mount_point(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let device = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
    match (device(path), path.parent().and_then(device)) {
        (Some(own), Some(parent)) => own != parent,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_matching_files_then_folders() {
        let dir = std::env::temp_dir().join(format!("rh-browser-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Sub")).unwrap();
        std::fs::write(dir.join("game.ISO"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let target = Target { files: true, folders: false, extensions: vec!["iso".into()], folder_markers: vec![] };
        let mut b = Browser::new(target, Some(dir.clone()));
        let labels: Vec<&str> = b.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Up one folder", "game.ISO", "Sub"]);
        b.move_by(1);
        assert!(matches!(b.activate(), Activated::Chosen(p) if p == dir.join("game.ISO")));
        b.move_by(1);
        assert!(matches!(b.activate(), Activated::Moved));
        assert_eq!(b.dir.as_deref(), Some(dir.join("Sub").as_path()));
        b.up();
        assert_eq!(b.rows[b.selected].label, "Sub");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn drives_are_what_is_mounted_in_order_of_name() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path();
        for dir in ["deck/zeta", "deck/Alpha", "deck/not-mounted", "mmcblk0p1/steamapps", "empty", "Card/Games"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        std::fs::write(base.join("file"), b"").unwrap();
        let mounted = ["deck/zeta", "deck/Alpha", "mmcblk0p1", "Card"].map(|m| base.join(m));
        let drives = drives_under(base, &|p| mounted.iter().any(|m| m == p));
        let names: Vec<_> = drives.iter().map(|d| d.strip_prefix(base).unwrap().display().to_string()).collect();
        assert_eq!(names, ["Card", "deck/Alpha", "deck/zeta", "empty", "mmcblk0p1"]);
        assert!(drives_under(&base.join("missing"), &|_| true).is_empty());
        assert!(!is_mount_point(&base.join("deck")));
        assert!(is_mount_point(Path::new("/proc")));
    }

    #[test]
    fn extensions_match_the_end_of_the_name() {
        let exts = vec!["zip".to_string(), "dds".to_string(), "tar.gz".to_string()];
        assert!(has_extension("Mod.ZIP", &exts));
        assert!(has_extension("tex.dds", &exts));
        assert!(has_extension("a.tar.gz", &exts));
        assert!(!has_extension("zip", &exts));
        assert!(!has_extension(".zip", &exts));
        assert!(!has_extension("notzip", &exts));
        assert!(!has_extension("a.gz", &exts));
        assert!(!has_extension("a.exe", &exts));
    }

    #[test]
    fn folder_marker_gates_use_this_folder() {
        let dir = std::env::temp_dir().join(format!("rh-browser-m-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = Target { files: false, folders: true, extensions: vec![], folder_markers: vec!["recomp-hub.toml".into()] };
        let b = Browser::new(target.clone(), Some(dir.clone()));
        assert!(!b.rows.iter().any(|r| r.kind == RowKind::UseFolder));
        std::fs::write(dir.join("Recomp-Hub.toml"), b"").unwrap();
        let b = Browser::new(target, Some(dir.clone()));
        assert!(b.rows.iter().any(|r| r.kind == RowKind::UseFolder));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scrolling_keeps_selection_visible() {
        let mut b = Browser { target: Target { files: true, folders: true, extensions: vec![], folder_markers: vec![] }, dir: None, rows: vec![], selected: 0, top: 0, error: None };
        b.rows = (0..30).map(|i| Row { label: i.to_string(), detail: String::new(), kind: RowKind::Folder, path: PathBuf::new() }).collect();
        b.move_by(15);
        assert!(b.selected >= b.top && b.selected < b.top + VISIBLE_ROWS);
        b.move_by(-100);
        assert_eq!((b.selected, b.top), (0, 0));
        b.move_by(1000);
        assert_eq!(b.selected, 29);
        assert_eq!(b.visible().len(), VISIBLE_ROWS);
    }
}
