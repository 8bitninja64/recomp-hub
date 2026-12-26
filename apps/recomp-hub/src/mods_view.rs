//! The Mods screen's content (docs/PHASE3_DESIGN.md "UI") as plain data: what each row shows and
//! which action its buttons run. Built from what `hub_mods` read from disk on a worker thread; no
//! I/O here, so every text and decision can be tested.

use crate::browser::{size_text, Target};
use hub_i18n::{tr, trn};
use hub_manifest::{EntryKind, ModKind, ModOrder, Toggle};
use hub_mods::{Kind, LastRun, Mod, ModConflicts, ModState, Overlap, Place, Removed, Source, SwitchState};

/// At most this many overlap lines are shown per mod (the rest is counted).
const MAX_OVERLAP_LINES: usize = 4;
/// At most this many of the last run's log lines are shown under one mod.
const MAX_LOG_LINES_PER_MOD: usize = 3;

/// What the Mods screen shows, read from disk on a worker thread.
#[derive(Debug, Clone, Default)]
pub struct ModsView {
    pub kinds: Vec<KindView>,
    /// The kinds could not be resolved (e.g. a path template).
    pub error: Option<String>,
    /// Removed mods whose kind the manifest no longer has: they can only be deleted for good.
    pub orphans: Vec<Removed>,
    /// The manifest sets `[mods].log_prefix`.
    pub log_prefix: Option<String>,
    pub last: Option<LastRun>,
}

#[derive(Debug, Clone)]
pub struct KindView {
    pub kind: Kind,
    pub mods: Result<Vec<ListedMod>, String>,
    /// Overlaps could not be computed (the list is still shown).
    pub conflicts_error: Option<String>,
    pub switch: Result<Option<SwitchState>, String>,
    pub removed: Result<Vec<Removed>, String>,
}

#[derive(Debug, Clone)]
pub struct ListedMod {
    pub m: Mod,
    pub conflicts: Option<ModConflicts>,
    /// The last run's log lines about this mod, prefix included.
    pub log: Vec<String>,
}

/// What a button on the Mods screen does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Add { kind: String },
    OpenFolder { kind: String },
    SetSwitch { kind: String, on: bool },
    SetEnabled { kind: String, name: String, on: bool },
    Remove { kind: String, name: String, place: Place },
    KeepOne { kind: String, name: String, place: Place },
    PutBack { kind: String, id: String, name: String },
    Delete { id: String, name: String },
}

impl Action {
    /// Changes files (refused while the game runs). Opening a folder only shows it.
    pub fn writes(&self) -> bool {
        !matches!(self, Action::OpenFolder { .. })
    }

    /// Needs the player's confirmation on its own screen first.
    pub fn needs_confirm(&self) -> bool {
        matches!(self, Action::Remove { .. } | Action::KeepOne { .. } | Action::Delete { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    /// A kind: label, description, Add mod / Open folder.
    #[default]
    Heading = 0,
    /// A mod, a removed mod or the kind's switch.
    Item = 1,
    /// "Removed ..." above removed mods.
    SubHeading = 2,
    /// A line of text (empty list, errors, the switch being off).
    Note = 3,
}

/// Colour of a note: 0 muted, 1 warning, 2 problem, 3 good.
pub const LEVEL_MUTED: i32 = 0;
pub const LEVEL_WARN: i32 = 1;
pub const LEVEL_PROBLEM: i32 = 2;
pub const LEVEL_OK: i32 = 3;

/// One row of the Mods screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    /// Identifies the row across refreshes (keeps the focus on it).
    pub key: String,
    pub style: Style,
    pub title: String,
    pub hint: String,
    pub value: String,
    pub note: String,
    pub level: i32,
    /// The row itself is a button (on/off).
    pub main: Option<Action>,
    /// Up to two buttons beside (items) or below (headings) the row.
    pub buttons: Vec<(String, Action)>,
}

impl Row {
    /// The action of button `button` (0 = the row itself, 1 and 2 = the buttons).
    pub fn action(&self, button: i32) -> Option<&Action> {
        match button {
            0 => self.main.as_ref(),
            1 | 2 => self.buttons.get(button as usize - 1).map(|(_, a)| a),
            _ => None,
        }
    }
}

/// Whether a button with this action can be pressed now.
pub fn enabled(action: &Action, can_change: bool) -> bool {
    can_change || !action.writes()
}

/// Why no mod may be changed now, or None. Checked again before every change.
pub fn write_blocker(playing: bool, updating: bool, repairing: bool, busy: bool) -> Option<String> {
    if playing {
        Some(tr!("The game is running. Close it to change mods: while it runs, it owns its mod settings."))
    } else if updating {
        Some(tr!("An update is being installed. Mods can be changed again when it is finished."))
    } else if repairing {
        Some(tr!("Wait for the repair step to finish."))
    } else if busy {
        Some(tr!("Wait for the current mod change to finish."))
    } else {
        None
    }
}

fn on_off(on: bool) -> String {
    if on { tr!("On") } else { tr!("Off") }
}

fn source_label(source: Source) -> String {
    match source {
        // TRANSLATORS: what a mod is made of (a folder, a zip file or a single file).
        Source::Folder => tr!("Folder"),
        Source::Zip => tr!("Zip file"),
        Source::File => tr!("File"),
    }
}

/// "Folder · 120 files · 35.2 MB", "Zip file · 4.0 MB"; counts stopped at a limit read "at least".
pub fn mod_detail(m: &Mod) -> String {
    if m.state == ModState::SkippedLink {
        // TRANSLATORS: a file system link (symbolic link or junction) in the mods folder.
        return tr!("Link");
    }
    let mut parts = vec![source_label(m.source)];
    if m.source == Source::Folder {
        parts.push(if m.count_complete {
            trn!("{n} file", "{n} files", m.files)
        } else {
            trn!("at least {n} file", "at least {n} files", m.files)
        });
    }
    parts.push(if m.count_complete { size_text(m.size) } else { tr!("at least {size}", size = size_text(m.size)) });
    if m.place == Place::Disabled {
        parts.push(tr!("off: kept aside by Recomp Hub"));
    }
    parts.join(" · ")
}

/// One overlap: "3 files also in B: B's version is used."
pub fn overlap_text(o: &Overlap) -> String {
    if o.this_wins {
        trn!("{n} file also in {other}: this mod's version is used.", "{n} files also in {other}: this mod's version is used.", o.files, other = o.other)
    } else {
        trn!(
            "{n} file also in {other}: the version from {other} is used.",
            "{n} files also in {other}: the version from {other} is used.",
            o.files,
            other = o.other
        )
    }
}

/// The kind reports overlaps between folder mods (design "Conflicts and order").
fn reports_conflicts(def: &ModKind) -> bool {
    def.conflicts && def.order == ModOrder::Alphabetical
}

/// The log line without the prefix, trimmed.
fn strip_prefix<'a>(line: &'a str, prefix: &str) -> &'a str {
    line.strip_prefix(prefix).unwrap_or(line).trim()
}

/// The coloured note under a mod: its state, overlaps with other mods, parts switched in the
/// game, and what the game's log said about it last time.
pub fn mod_note(def: &ModKind, lm: &ListedMod, prefix: &str) -> (String, i32) {
    let m = &lm.m;
    let mut notes = Vec::new();
    let mut level = LEVEL_MUTED;
    match &m.state {
        ModState::SkippedLink => {
            notes.push(tr!("Skipped: this is a link. Recomp Hub never follows or changes links."));
            return (notes.join("\n"), LEVEL_WARN);
        }
        ModState::InBothPlaces => {
            notes.push(tr!(
                "This name is in two places: in the game's folder and kept aside as off. Keep one copy; the other is moved to Removed mods."
            ));
            level = LEVEL_WARN;
        }
        ModState::NotInstalled { reason } => {
            notes.push(tr!("The game did not install it at its last start: {reason}", reason = reason));
            level = LEVEL_PROBLEM;
        }
        ModState::BadName { reason } => {
            notes.push(tr!(
                "Recomp Hub cannot change this one: {reason}. Rename it in its folder (Open folder) to switch, remove or keep it here.",
                reason = reason
            ));
            return (notes.join("\n"), LEVEL_WARN);
        }
        ModState::Ok => {}
    }
    match &lm.conflicts {
        Some(c) if !c.overlaps.is_empty() => {
            notes.extend(c.overlaps.iter().take(MAX_OVERLAP_LINES).map(overlap_text));
            let more = c.overlaps.len().saturating_sub(MAX_OVERLAP_LINES);
            if more > 0 {
                notes.push(trn!("Files are also shared with {n} more mod.", "Files are also shared with {n} more mods.", more));
            }
            level = level.max(LEVEL_WARN);
        }
        _ => {
            if reports_conflicts(def) && m.source == Source::Zip && m.enabled && m.place == Place::Active {
                notes.push(tr!("Files it shares with other mods: checked by the game when it starts."));
            }
        }
    }
    if m.other_ini_lines > 0 {
        notes.push(trn!(
            "Parts of this mod are switched in the game's own mod menu ({n} setting there).",
            "Parts of this mod are switched in the game's own mod menu ({n} settings there).",
            m.other_ini_lines
        ));
    }
    if !lm.log.is_empty() {
        let lines: Vec<&str> = lm.log.iter().take(MAX_LOG_LINES_PER_MOD).map(|l| strip_prefix(l, prefix)).collect();
        // TRANSLATORS: {lines} are the game's own log lines (not translated).
        notes.push(crate::cap_chars(&tr!("Last start: {lines}", lines = lines.join("; ")), 400));
    }
    (notes.join("\n"), level)
}

/// The row key of a mod (to focus it again after a change).
pub fn mod_key(kind_id: &str, place: Place, name: &str) -> String {
    let place = match place {
        Place::Active => "a",
        Place::Disabled => "d",
    };
    format!("m:{kind_id}:{place}:{name}")
}

fn mod_row(kind: &Kind, lm: &ListedMod, prefix: &str) -> Row {
    let m = &lm.m;
    let id = kind.id().to_string();
    let (note, level) = mod_note(&kind.def, lm, prefix);
    let mut row = Row {
        key: mod_key(&id, m.place, &m.name),
        style: Style::Item,
        title: m.name.clone(),
        hint: mod_detail(m),
        note,
        level,
        ..Row::default()
    };
    let remove = |place| (tr!("Remove"), Action::Remove { kind: id.clone(), name: m.name.clone(), place });
    match &m.state {
        // Never touched: not followed, not moved, not switched. A name Windows opens as another
        // entry would make any change act on that other mod.
        ModState::SkippedLink | ModState::BadName { .. } => {}
        ModState::InBothPlaces => {
            row.buttons.push((tr!("Keep this one"), Action::KeepOne { kind: id.clone(), name: m.name.clone(), place: m.place }));
            row.buttons.push(remove(m.place));
        }
        ModState::Ok | ModState::NotInstalled { .. } => {
            if kind.def.toggle == Toggle::None {
                row.hint.push_str(" · ");
                row.hint.push_str(&tr!("loaded whenever the game starts"));
            } else {
                row.value = on_off(m.enabled);
                row.main = Some(Action::SetEnabled { kind: id.clone(), name: m.name.clone(), on: !m.enabled });
            }
            row.buttons.push(remove(m.place));
        }
    }
    row
}

fn switch_rows(kind: &Kind, switch: &Result<Option<SwitchState>, String>) -> Vec<Row> {
    let id = kind.id();
    match switch {
        Ok(None) => vec![],
        Err(e) => vec![note_row(format!("n:{id}:switch"), tr!("The switch for all of these could not be read: {error}", error = e), LEVEL_PROBLEM)],
        Ok(Some(st)) => {
            let mut row = Row {
                key: format!("s:{id}"),
                style: Style::Item,
                title: tr!("Use these mods"),
                hint: if st.value.is_none() {
                    tr!(
                        "Turns all of them on or off in the game's settings ({key}, not set: the game's default). Each mod keeps its own setting.",
                        key = st.key
                    )
                } else {
                    tr!("Turns all of them on or off in the game's settings ({key}). Each mod keeps its own setting.", key = st.key)
                },
                value: on_off(st.on),
                ..Row::default()
            };
            if st.held_by_safe_mode {
                row.note = tr!(
                    "Safe Mode set this for its last run. Your own choice comes back when Recomp Hub puts the settings back; change it after that."
                );
                row.level = LEVEL_WARN;
            } else {
                row.main = Some(Action::SetSwitch { kind: id.to_string(), on: !st.on });
                if !st.on {
                    row.note = tr!("Off: the game loads none of these mods.");
                    row.level = LEVEL_WARN;
                }
            }
            vec![row]
        }
    }
}

fn note_row(key: String, note: String, level: i32) -> Row {
    Row { key, style: Style::Note, note, level, ..Row::default() }
}

/// The name a removed mod is shown with.
pub fn removed_name(r: &Removed) -> String {
    match &r.info {
        Some(info) => info.name.clone(),
        None => r.entry.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.id.clone()),
    }
}

/// "Zip file · 4.0 MB · removed 2 days ago".
pub fn removed_detail(r: &Removed, now: u64) -> String {
    match &r.info {
        Some(info) => format!(
            "{} · {} · {}",
            source_label(info.source),
            size_text(info.size),
            // TRANSLATORS: {ago} is a time such as "2 days ago" or "just now".
            tr!("removed {ago}", ago = crate::ago(now.saturating_sub(info.removed_unix)))
        ),
        None => tr!("Details unknown: its removed.json is missing or damaged."),
    }
}

/// A removed mod: Put back (when its kind is known) and Delete for good.
fn removed_row(r: &Removed, kind: Option<&str>, now: u64) -> Row {
    let name = removed_name(r);
    let mut buttons = Vec::new();
    if let Some(kind) = kind {
        buttons.push((tr!("Put back"), Action::PutBack { kind: kind.to_string(), id: r.id.clone(), name: name.clone() }));
    }
    buttons.push((tr!("Delete for good"), Action::Delete { id: r.id.clone(), name: name.clone() }));
    Row { key: format!("r:{}", r.id), style: Style::Item, title: name, hint: removed_detail(r, now), buttons, ..Row::default() }
}

/// "Accepts folders, .zip files and .dds files."
pub fn accepts_text(def: &ModKind) -> String {
    let mut what = Vec::new();
    // TRANSLATORS: "folders", ".zip files" and "{extensions} files" fill {what} in "Accepts {what}."
    if def.entries.contains(&EntryKind::Folder) {
        what.push(tr!("folders"));
    }
    if def.entries.contains(&EntryKind::Zip) {
        what.push(tr!(".zip files"));
    }
    if def.entries.contains(&EntryKind::File) && !def.extensions.is_empty() {
        what.push(tr!("{extensions} files", extensions = def.extensions.join(" / ")));
    }
    match what.len() {
        0 => String::new(),
        1 => tr!("Accepts {what}.", what = what[0]),
        n => tr!("Accepts {what}.", what = crate::options_view::list_text(&what[..n - 1], &what[n - 1])),
    }
}

/// All rows of the screen, kind by kind.
pub fn rows(view: &ModsView, now: u64) -> Vec<Row> {
    let prefix = view.log_prefix.as_deref().unwrap_or("");
    let mut rows = Vec::new();
    if let Some(e) = &view.error {
        rows.push(note_row("n:error".into(), e.clone(), LEVEL_PROBLEM));
    }
    for kv in &view.kinds {
        let kind = &kv.kind;
        let id = kind.id().to_string();
        let mut hint = kind.def.description.clone();
        let accepts = accepts_text(&kind.def);
        if !accepts.is_empty() {
            if !hint.is_empty() {
                hint.push(' ');
            }
            hint.push_str(&accepts);
        }
        rows.push(Row {
            key: format!("k:{id}"),
            style: Style::Heading,
            title: kind.def.label.clone(),
            hint,
            buttons: vec![
                (tr!("Add mod"), Action::Add { kind: id.clone() }),
                (tr!("Open folder"), Action::OpenFolder { kind: id.clone() }),
            ],
            ..Row::default()
        });
        rows.extend(switch_rows(kind, &kv.switch));
        match &kv.mods {
            Err(e) => rows.push(note_row(format!("n:{id}:list"), e.clone(), LEVEL_PROBLEM)),
            Ok(list) if list.is_empty() => rows.push(note_row(
                format!("n:{id}:empty"),
                tr!("No mods here yet. Choose Add mod to add one you already have."),
                LEVEL_MUTED,
            )),
            Ok(list) => rows.extend(list.iter().map(|lm| mod_row(kind, lm, prefix))),
        }
        if let Some(e) = &kv.conflicts_error {
            rows.push(note_row(format!("n:{id}:conflicts"), tr!("Files shared between mods could not be checked: {error}", error = e), LEVEL_WARN));
        }
        match &kv.removed {
            Err(e) => rows.push(note_row(format!("n:{id}:removed"), e.clone(), LEVEL_PROBLEM)),
            Ok(list) if list.is_empty() => {}
            Ok(list) => {
                rows.push(Row {
                    key: format!("h:{id}:removed"),
                    style: Style::SubHeading,
                    title: tr!("Removed: {kind}", kind = kind.def.label),
                    hint: tr!("Kept in Recomp Hub's own folder until you delete them for good."),
                    ..Row::default()
                });
                rows.extend(list.iter().map(|r| removed_row(r, Some(&id), now)));
            }
        }
    }
    if !view.orphans.is_empty() {
        rows.push(Row {
            key: "h:orphans".into(),
            style: Style::SubHeading,
            title: tr!("Removed mods of kinds this game no longer has"),
            hint: tr!("They cannot be put back; they are kept until you delete them for good."),
            ..Row::default()
        });
        rows.extend(view.orphans.iter().map(|r| removed_row(r, None, now)));
    }
    rows
}

/// The button to focus: `wanted` (row key and button) if it is still there and can be pressed,
/// else another button of that row, else the first button that can be pressed.
pub fn focus_target(rows: &[Row], wanted: Option<&(String, i32)>, can_change: bool) -> Option<(usize, i32)> {
    let usable = |row: &Row, button: i32| row.action(button).is_some_and(|a| enabled(a, can_change));
    let first_in = |row: &Row| (0..3).find(|b| usable(row, *b));
    if let Some((key, button)) = wanted
        && let Some(i) = rows.iter().position(|r| &r.key == key)
    {
        if usable(&rows[i], *button) {
            return Some((i, *button));
        }
        if let Some(b) = first_in(&rows[i]) {
            return Some((i, b));
        }
    }
    rows.iter().enumerate().find_map(|(i, r)| first_in(r).map(|b| (i, b)))
}

/// Title, text and confirm label of the confirmation screen for an action that needs one.
pub fn confirm_text(action: &Action) -> Option<(String, String, String)> {
    match action {
        // Names the place, so for a mod "in both places" it is clear which copy goes.
        Action::Remove { name, place, .. } => Some((
            tr!("Remove {name}?", name = name),
            match place {
                Place::Active => tr!(
                    "The one in the game's folder is moved to Removed mods in Recomp Hub's own folder, not deleted. You can put it back later."
                ),
                Place::Disabled => tr!(
                    "The one kept aside as off is moved to Removed mods in Recomp Hub's own folder, not deleted. You can put it back later."
                ),
            },
            tr!("Remove"),
        )),
        Action::KeepOne { name, place, .. } => Some((
            tr!("Keep this copy of {name}?", name = name),
            match place {
                Place::Active => tr!("The copy in the game's folder stays. The other copy is moved to Removed mods, not deleted."),
                Place::Disabled => tr!("The copy kept aside as off stays. The other copy is moved to Removed mods, not deleted."),
            },
            tr!("Keep this one"),
        )),
        Action::Delete { name, .. } => Some((
            tr!("Delete {name} for good?", name = name),
            tr!("{name} is deleted from your computer. This cannot be undone.", name = name),
            tr!("Delete for good"),
        )),
        _ => None,
    }
}

/// The confirmation when an added mod has the name of one that is there already.
pub fn replace_text(name: &str) -> (String, String, String) {
    (
        tr!("Replace {name}?", name = name),
        tr!(
            "A mod called {name} is already there. The one there now is moved to Removed mods, where you can put it back. Its on/off setting stays as it was.",
            name = name
        ),
        tr!("Replace"),
    )
}

/// What the file browser offers for adding a mod of this kind.
pub fn browse_target(def: &ModKind) -> Target {
    let mut extensions = Vec::new();
    if def.entries.contains(&EntryKind::Zip) {
        extensions.push("zip".to_string());
    }
    if def.entries.contains(&EntryKind::File) {
        extensions.extend(def.extensions.iter().map(|e| e.trim_start_matches('.').to_ascii_lowercase()));
    }
    Target { files: !extensions.is_empty(), folders: def.entries.contains(&EntryKind::Folder), extensions, folder_markers: vec![] }
}

/// The file browser's hint for adding a mod of this kind.
pub fn browse_hint(def: &ModKind) -> String {
    let target = browse_target(def);
    let files = target.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(" / ");
    // TRANSLATORS: "Use this folder" is the file browser's button of that name.
    let what = match (target.files, target.folders) {
        (true, true) => tr!("Choose a {extensions} file, or open the mod's folder and choose \"Use this folder\".", extensions = files),
        (true, false) => tr!("Choose a {extensions} file.", extensions = files),
        _ => tr!("Open the mod's folder and choose \"Use this folder\"."),
    };
    format!("{what} {}", tr!("Recomp Hub checks it and copies it; the original stays where it is."))
}

/// The text above the last run's log lines; empty when there is no section.
pub fn last_run_note(view: &ModsView, now: u64) -> String {
    if view.log_prefix.is_none() {
        return String::new();
    }
    let Some(last) = &view.last else {
        return tr!("No game log was found yet. After the game's next start, this shows what it loaded.");
    };
    let file = last.log.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut text = match last.modified {
        // TRANSLATORS: {ago} is a time such as "2 days ago" or "just now".
        Some(t) => tr!("From {file}, written {ago}.", file = file, ago = crate::ago(now.saturating_sub(t))),
        None => tr!("From {file}.", file = file),
    };
    if last.lines.is_empty() {
        text.push(' ');
        text.push_str(&tr!("It has no lines about mods."));
    }
    if last.stale {
        text.push(' ');
        text.push_str(&tr!("Changes made here since then apply at the next start."));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_manifest::IniToggle;
    use hub_mods::RemovedInfo;
    use std::path::PathBuf;

    fn def(toggle: Toggle) -> ModKind {
        ModKind {
            id: "files".into(),
            label: "File mods".into(),
            description: "Replace game files.".into(),
            folder: "files".into(),
            entries: vec![EntryKind::Folder, EntryKind::Zip],
            extensions: vec![],
            order: ModOrder::Alphabetical,
            conflicts: true,
            switch: Some("mods/file_mods".into()),
            toggle,
            ini: (toggle == Toggle::Ini)
                .then(|| IniToggle { file: "mods.ini".into(), key: "enabled".into(), on: "true".into(), off: "false".into() }),
            skip: vec![],
        }
    }

    fn kind(toggle: Toggle) -> Kind {
        Kind {
            def: def(toggle),
            mods_dir: PathBuf::from("/g/mods"),
            folder: PathBuf::from("/g/mods/files"),
            ini_file: None,
            store_dir: PathBuf::from("/h/mods"),
            disabled_dir: PathBuf::from("/h/mods/disabled/files"),
        }
    }

    fn a_mod(name: &str, source: Source, enabled: bool) -> Mod {
        Mod {
            kind: "files".into(),
            name: name.into(),
            source,
            place: Place::Active,
            path: PathBuf::from(format!("/g/mods/files/{name}")),
            size: 3 * 1024 * 1024,
            files: 12,
            count_complete: true,
            modified: None,
            enabled,
            other_ini_lines: 0,
            state: ModState::Ok,
        }
    }

    fn listed(m: Mod) -> ListedMod {
        ListedMod { m, conflicts: None, log: vec![] }
    }

    fn removed(id: &str, info: Option<RemovedInfo>) -> Removed {
        Removed { id: id.into(), dir: PathBuf::from(format!("/h/mods/removed/{id}")), entry: PathBuf::from(format!("/h/mods/removed/{id}/Old")), info }
    }

    fn view(mods: Vec<ListedMod>, removed_list: Vec<Removed>) -> ModsView {
        ModsView {
            kinds: vec![KindView {
                kind: kind(Toggle::Ini),
                mods: Ok(mods),
                conflicts_error: None,
                switch: Ok(Some(SwitchState { key: "mods/file_mods".into(), value: Some("true".into()), on: true, held_by_safe_mode: false })),
                removed: Ok(removed_list),
            }],
            log_prefix: Some("[mods] ".into()),
            ..ModsView::default()
        }
    }

    #[test]
    fn details_say_what_was_counted() {
        let m = a_mod("Big", Source::Folder, true);
        assert_eq!(mod_detail(&m), "Folder · 12 files · 3.0 MB");
        let m = Mod { count_complete: false, ..a_mod("Big", Source::Folder, true) };
        assert_eq!(mod_detail(&m), "Folder · at least 12 files · at least 3.0 MB");
        let m = Mod { place: Place::Disabled, ..a_mod("Pack", Source::Zip, false) };
        assert_eq!(mod_detail(&m), "Zip file · 3.0 MB · off: kept aside by Recomp Hub");
        let m = Mod { state: ModState::SkippedLink, ..a_mod("L", Source::Folder, false) };
        assert_eq!(mod_detail(&m), "Link");
    }

    #[test]
    fn overlaps_name_the_winner() {
        let o = Overlap { other: "B".into(), files: 1, examples: vec![], this_wins: true };
        assert_eq!(overlap_text(&o), "1 file also in B: this mod's version is used.");
        let o = Overlap { other: "Z".into(), files: 3, examples: vec![], this_wins: false };
        assert_eq!(overlap_text(&o), "3 files also in Z: the version from Z is used.");
    }

    #[test]
    fn notes_for_states_parts_and_last_run() {
        let d = def(Toggle::Ini);
        let mut lm = listed(Mod { state: ModState::NotInstalled { reason: "bad zip".into() }, other_ini_lines: 2, ..a_mod("A", Source::Zip, true) });
        lm.log = vec!["[mods] A.zip: not installed: bad zip".into()];
        let (note, level) = mod_note(&d, &lm, "[mods] ");
        assert_eq!(level, LEVEL_PROBLEM);
        assert!(note.contains("did not install it at its last start: bad zip"), "{note}");
        assert!(note.contains("game's own mod menu (2 settings there)"), "{note}");
        assert!(note.contains("Last start: A.zip: not installed: bad zip"), "{note}");
        // A zip in a kind that reports overlaps: the game checks it.
        let (note, level) = mod_note(&d, &listed(a_mod("Z", Source::Zip, true)), "[mods] ");
        assert_eq!(level, LEVEL_MUTED);
        assert!(note.contains("checked by the game"), "{note}");
        // Overlaps, capped.
        let overlaps = (0..6).map(|i| Overlap { other: format!("M{i}"), files: 2, examples: vec![], this_wins: false }).collect();
        let lm = ListedMod { conflicts: Some(ModConflicts { name: "A".into(), overlaps }), ..listed(a_mod("A", Source::Folder, true)) };
        let (note, level) = mod_note(&d, &lm, "");
        assert_eq!(level, LEVEL_WARN);
        assert_eq!(note.lines().count(), MAX_OVERLAP_LINES + 1);
        assert!(note.ends_with("Files are also shared with 2 more mods."), "{note}");
        // Links: only the skip note.
        let (note, _) = mod_note(&d, &listed(Mod { state: ModState::SkippedLink, other_ini_lines: 3, ..a_mod("L", Source::Folder, false) }), "");
        assert_eq!(note, "Skipped: this is a link. Recomp Hub never follows or changes links.");
    }

    #[test]
    fn rows_offer_only_what_the_kind_supports() {
        let off = listed(a_mod("Off", Source::Folder, false));
        let link = listed(Mod { state: ModState::SkippedLink, ..a_mod("Link", Source::Folder, false) });
        let info = RemovedInfo {
            kind: "files".into(),
            name: "Old".into(),
            source: Source::Zip,
            from: PathBuf::from("/g/mods/files/Old.zip"),
            removed_unix: 1000,
            files: 1,
            size: 1024,
        };
        let v = view(vec![off, link], vec![removed("1000-files-Old", Some(info))]);
        let rows = rows(&v, 1000 + 2 * 86400);
        let heading = &rows[0];
        assert_eq!(heading.style, Style::Heading);
        assert_eq!(heading.hint, "Replace game files. Accepts folders and .zip files.");
        assert_eq!(heading.action(1), Some(&Action::Add { kind: "files".into() }));
        assert_eq!(heading.action(2), Some(&Action::OpenFolder { kind: "files".into() }));
        let switch = &rows[1];
        assert_eq!(switch.value, "On");
        assert_eq!(switch.main, Some(Action::SetSwitch { kind: "files".into(), on: false }));
        let off = rows.iter().find(|r| r.title == "Off").unwrap();
        assert_eq!(off.value, "Off");
        assert_eq!(off.main, Some(Action::SetEnabled { kind: "files".into(), name: "Off".into(), on: true }));
        assert!(matches!(off.action(1), Some(Action::Remove { .. })));
        // A link is shown, never touched.
        let link = rows.iter().find(|r| r.title == "Link").unwrap();
        assert!(link.main.is_none() && link.buttons.is_empty());
        // Removed mods: put back and delete for good, nothing else deletes.
        let old = rows.iter().find(|r| r.key == "r:1000-files-Old").unwrap();
        assert_eq!(old.hint, "Zip file · 1.0 KB · removed 2 days ago");
        assert!(matches!(old.action(1), Some(Action::PutBack { .. })));
        assert_eq!(old.action(2), Some(&Action::Delete { id: "1000-files-Old".into(), name: "Old".into() }));
        let deletes = rows.iter().flat_map(|r| r.buttons.iter()).filter(|(_, a)| matches!(a, Action::Delete { .. })).count();
        assert_eq!(deletes, 1);
    }

    #[test]
    fn always_on_kinds_have_no_switch_per_mod_and_both_places_ask_which_to_keep() {
        let mut v = view(vec![listed(a_mod("Pack", Source::Folder, true))], vec![]);
        v.kinds[0].kind = kind(Toggle::None);
        let rows_none = rows(&v, 0);
        let pack = rows_none.iter().find(|r| r.title == "Pack").unwrap();
        assert!(pack.main.is_none());
        assert!(pack.hint.ends_with("loaded whenever the game starts"));
        let mut both = a_mod("Twice", Source::Folder, false);
        both.state = ModState::InBothPlaces;
        both.place = Place::Disabled;
        let mut v = view(vec![listed(both)], vec![]);
        v.kinds[0].kind = kind(Toggle::Move);
        let r = rows(&v, 0);
        let twice = r.iter().find(|r| r.title == "Twice").unwrap();
        assert!(twice.main.is_none());
        assert_eq!(twice.action(1), Some(&Action::KeepOne { kind: "files".into(), name: "Twice".into(), place: Place::Disabled }));
        assert_eq!(twice.level, LEVEL_WARN);
    }

    #[test]
    fn safe_mode_holds_the_switch() {
        let mut v = view(vec![], vec![]);
        v.kinds[0].switch = Ok(Some(SwitchState { key: "mods/file_mods".into(), value: Some("false".into()), on: false, held_by_safe_mode: true }));
        let r = rows(&v, 0);
        let switch = r.iter().find(|r| r.key == "s:files").unwrap();
        assert!(switch.main.is_none());
        assert!(switch.note.contains("Safe Mode"));
        assert!(r.iter().any(|r| r.note.starts_with("No mods here yet")));
        v.kinds[0].switch = Ok(Some(SwitchState { key: "mods/file_mods".into(), value: None, on: true, held_by_safe_mode: false }));
        let r = rows(&v, 0);
        assert!(r[1].hint.contains("not set"));
    }

    #[test]
    fn nothing_changes_while_the_game_runs() {
        assert!(write_blocker(true, false, false, false).unwrap().contains("Close it"));
        assert!(write_blocker(false, true, false, false).is_some());
        assert!(write_blocker(false, false, true, false).is_some());
        assert!(write_blocker(false, false, false, true).is_some());
        assert_eq!(write_blocker(false, false, false, false), None);
        // Only opening a folder works then.
        assert!(enabled(&Action::OpenFolder { kind: "k".into() }, false));
        assert!(!enabled(&Action::Add { kind: "k".into() }, false));
        assert!(!enabled(&Action::Delete { id: "i".into(), name: "n".into() }, false));
    }

    #[test]
    fn focus_stays_on_the_row_that_was_used() {
        let v = view(vec![listed(a_mod("A", Source::Folder, true)), listed(a_mod("B", Source::Folder, true))], vec![]);
        let r = rows(&v, 0);
        let b = r.iter().position(|r| r.title == "B").unwrap();
        assert_eq!(focus_target(&r, Some(&(r[b].key.clone(), 1)), true), Some((b, 1)));
        // Gone (removed): the first usable button, the kind's Add mod.
        assert_eq!(focus_target(&r, Some(&("m:files:a:Gone".into(), 0)), true), Some((0, 1)));
        // While the game runs only Open folder can be pressed.
        assert_eq!(focus_target(&r, Some(&(r[b].key.clone(), 0)), false), Some((0, 2)));
        assert_eq!(focus_target(&[], None, true), None);
    }

    #[test]
    fn confirmations_name_the_mod() {
        let (title, text, label) = confirm_text(&Action::Delete { id: "1-files-X".into(), name: "X".into() }).unwrap();
        assert_eq!(title, "Delete X for good?");
        assert!(text.contains("cannot be undone"));
        assert_eq!(label, "Delete for good");
        let (title, text, _) = confirm_text(&Action::Remove { kind: "k".into(), name: "Y".into(), place: Place::Active }).unwrap();
        assert_eq!(title, "Remove Y?");
        assert!(text.contains("not deleted"));
        assert!(confirm_text(&Action::SetEnabled { kind: "k".into(), name: "Y".into(), on: true }).is_none());
        assert!(replace_text("Z").1.contains("moved to Removed mods"));
        for a in [
            Action::Remove { kind: "k".into(), name: "n".into(), place: Place::Active },
            Action::KeepOne { kind: "k".into(), name: "n".into(), place: Place::Active },
            Action::Delete { id: "i".into(), name: "n".into() },
        ] {
            assert!(a.needs_confirm() && confirm_text(&a).is_some(), "{a:?}");
        }
    }

    #[test]
    fn remove_confirm_names_which_copy() {
        let (title, text, label) = confirm_text(&Action::Remove { kind: "k".into(), name: "Twice".into(), place: Place::Disabled }).unwrap();
        assert_eq!((title.as_str(), label.as_str()), ("Remove Twice?", "Remove"));
        assert!(text.contains("kept aside as off"), "{text}");
        assert!(text.contains("not deleted"), "{text}");
        let (_, text, _) = confirm_text(&Action::Remove { kind: "k".into(), name: "Twice".into(), place: Place::Active }).unwrap();
        assert!(text.contains("in the game's folder"), "{text}");
        assert!(text.contains("not deleted"), "{text}");
    }

    #[test]
    fn names_windows_cannot_open_are_shown_but_never_changed() {
        let mut bad = a_mod("Foo.", Source::Folder, true);
        bad.state = ModState::BadName { reason: "it ends with a dot or a space".into() };
        bad.other_ini_lines = 2;
        let v = view(vec![listed(bad)], vec![]);
        let r = rows(&v, 0);
        let row = r.iter().find(|r| r.title == "Foo.").unwrap();
        assert!(row.main.is_none() && row.buttons.is_empty(), "{row:?}");
        assert_eq!(row.level, LEVEL_WARN);
        assert!(row.note.contains("ends with a dot or a space"), "{}", row.note);
        assert!(row.note.contains("Rename it"), "{}", row.note);
        assert!(row.value.is_empty());
    }

    #[test]
    fn browser_offers_what_the_kind_accepts() {
        let t = browse_target(&def(Toggle::Ini));
        assert!(t.files && t.folders);
        assert_eq!(t.extensions, ["zip"]);
        let mut textures = def(Toggle::Move);
        textures.entries = vec![EntryKind::Folder, EntryKind::File];
        textures.extensions = vec![".DDS".into()];
        let t = browse_target(&textures);
        assert_eq!(t.extensions, ["dds"]);
        assert!(browse_hint(&textures).starts_with("Choose a .dds file, or open the mod's folder"));
        textures.entries = vec![EntryKind::Folder];
        let t = browse_target(&textures);
        assert!(!t.files && t.folders);
        assert!(browse_hint(&textures).starts_with("Open the mod's folder"));
        assert_eq!(accepts_text(&textures), "Accepts folders.");
    }

    #[test]
    fn last_run_note_says_when_it_is_old() {
        let mut v = view(vec![], vec![]);
        assert!(last_run_note(&v, 0).starts_with("No game log was found yet"));
        v.last = Some(LastRun {
            log: PathBuf::from("/g/logs/game.log"),
            modified: Some(100),
            lines: vec![],
            not_installed: Default::default(),
            stale: true,
        });
        let note = last_run_note(&v, 100 + 7200);
        assert_eq!(note, "From game.log, written 2 hours ago. It has no lines about mods. Changes made here since then apply at the next start.");
        v.log_prefix = None;
        assert_eq!(last_run_note(&v, 0), "");
    }
}
