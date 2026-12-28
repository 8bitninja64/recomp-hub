//! The game's settings pages and Multiplayer as rows for the window
//! (docs/PHASE4_DESIGN.md "UI"). Pure: everything here turns states read by `hub_core::options`
//! and `hub_core::online` into text; nothing reads or writes files.
//!
//! Every value shown is the state read from the game's settings file. A row that cannot be read
//! safely, or that a pending Safe Mode restore holds, is shown with its reason and offers no
//! change.

use hub_core::net::Adapter;
use hub_core::online::{AddressChoice, AddressRow, AddressState, CheckNote, NetworkRow, OnlineState, SwitchRow, SwitchState};
use hub_core::options::{Category, Condition, ResetChange, Row, RowState, TextRule};
use hub_i18n::{tr, trn};
use crate::gamepad::{button_label, Style};
use hub_manifest::RowKind;
use std::collections::{BTreeMap, BTreeSet};

/// Colour of a note (as `NoteText` in app.slint): muted, warning, problem, good.
pub const LEVEL_MUTED: i32 = 0;
pub const LEVEL_WARN: i32 = 1;
pub const LEVEL_PROBLEM: i32 = 2;
pub const LEVEL_OK: i32 = 3;

/// Row styles of the page (`PageRow.style` in app.slint).
pub const STYLE_BUTTON: i32 = 0;
pub const STYLE_HEADING: i32 = 1;
pub const STYLE_TEXT: i32 = 2;
pub const STYLE_NOTE: i32 = 3;

/// The note on a row whose change applies when the game starts next.
pub fn next_start() -> String {
    tr!("Applies at the next start.")
}

/// What a button of the page does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Open the graphics presets.
    Presets,
    /// Open the controller page of a category.
    Controller(String),
    /// Open the list of choices of an option row.
    Choice(String),
    /// Open the text field of an option text row.
    Text(String),
    /// "Reset to defaults" of a category (confirm step first).
    Reset(String),
    /// Write the online on/off key: the value to write.
    Enabled(bool),
    /// Open the list of network choices.
    Network,
    /// Open the list of this PC's addresses.
    Address,
    /// Open the online name's text field.
    Name,
    /// Write extra switch `index`: the value to write.
    Extra(usize, bool),
    /// Open an https link in the system browser.
    Url(String),
}

/// One row of the page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// Identifies the row across reads (to focus it again after a change).
    pub key: String,
    pub style: i32,
    pub title: String,
    pub hint: String,
    pub value: String,
    pub note: String,
    pub level: i32,
    /// Shown at the bottom of the page while the row has the focus.
    pub help: String,
    pub action: Option<Action>,
    pub enabled: bool,
}

impl Item {
    fn text(key: &str, style: i32, title: &str) -> Item {
        Item { key: key.into(), style, title: title.into(), ..Item::default() }
    }

    fn note(key: &str, text: &str, level: i32) -> Item {
        Item { key: key.into(), style: STYLE_NOTE, note: text.into(), level, ..Item::default() }
    }

    /// Whether the row is a button that can take the focus.
    pub fn focusable(&self) -> bool {
        self.style == STYLE_BUTTON && self.enabled && self.action.is_some()
    }
}

/// The button to focus: `wanted` when it can take the focus, else the first one that can.
pub fn focus_index(items: &[Item], wanted: Option<&str>) -> Option<usize> {
    wanted
        .and_then(|key| items.iter().position(|i| i.key == key && i.focusable()))
        .or_else(|| items.iter().position(Item::focusable))
}

/// Why nothing on these pages can be changed now, or None. Writes are also refused by
/// `hub_core` while the game runs; this is what the page says about it.
pub fn blocker(playing: bool, updating: bool, repairing: bool, mods_busy: bool) -> Option<String> {
    if playing {
        Some(tr!("The game is running. Close it to change these settings: it rewrites its settings file when it exits."))
    } else if updating {
        Some(tr!("An update is being installed. Settings can be changed again when it is finished."))
    } else if repairing {
        Some(tr!("Wait for the repair step to finish."))
    } else if mods_busy {
        Some(tr!("Wait for the current mod change to finish."))
    } else {
        None
    }
}

// ------------------------------------------------------------------------- Recomp Options

/// Whether the row offers changes (the game running is checked separately).
fn can_write(held: bool, state: &RowState) -> bool {
    !held && !matches!(state, RowState::Unreadable { .. })
}

/// The longest value from the settings file shown on a row (a text row's own value is at most
/// 64 characters by the manifest rules and fits whole).
pub const MAX_VALUE_CHARS: usize = 64;

/// A value read from the settings file as shown: control characters removed, and cut with "…"
/// when it is longer than [`MAX_VALUE_CHARS`] (a hand-edited value can be of any length, and one
/// row must never grow wider than the page).
pub fn shown(value: &str) -> String {
    let clean: Vec<char> = value.chars().filter(|c| !c.is_control()).collect();
    if clean.len() <= MAX_VALUE_CHARS {
        return clean.into_iter().collect();
    }
    let mut cut: String = clean[..MAX_VALUE_CHARS - 1].iter().collect();
    cut.push('…');
    cut
}

/// Raw values of a "Custom" state: one key shows its value, several show `key = value`.
pub fn custom_text(values: &BTreeMap<String, Option<String>>) -> String {
    // TRANSLATORS: a key that the game's settings file does not contain (lower case: it is
    // shown inside "Custom (...)").
    let one = |v: &Option<String>| v.as_deref().map(shown).unwrap_or_else(|| tr!("not set"));
    if values.len() == 1 {
        return one(values.values().next().unwrap());
    }
    let all = values
        .iter()
        .map(|(k, v)| match v {
            Some(v) => format!("{k} = {}", shown(v)),
            None => tr!("{key} not set", key = k),
        })
        .collect::<Vec<_>>()
        .join(", ");
    shown(&all)
}

/// Rows and target choices of a reset list, as confirmed by the player.
pub fn reset_ids(changes: &[ResetChange]) -> Vec<(String, String, RowState)> {
    changes.iter().map(|c| (c.row.id.clone(), c.to_id.clone(), c.row.state.clone())).collect()
}

/// Whether the reset list read now is the one the player confirmed (same rows, same targets,
/// same current states). When the file changed in between, the confirm step is shown again
/// instead of writing a list the player did not see.
pub fn same_reset(confirmed: &[(String, String, RowState)], now: &[ResetChange]) -> bool {
    !now.is_empty() && reset_ids(now) == confirmed
}

/// A state as a short value: the choice's label, "(default)", "Custom (...)", "Not set".
pub fn state_value(state: &RowState, label_of: impl Fn(&str) -> String) -> String {
    match state {
        RowState::Choice { id } => label_of(id),
        RowState::Default { id } => tr!("{value} (default)", value = label_of(id)),
        RowState::Custom { values } => tr!("Custom ({values})", values = custom_text(values)),
        RowState::Text { value } if value.is_empty() => tr!("(empty)"),
        RowState::Text { value } => shown(value),
        RowState::NotSet => tr!("Not set"),
        RowState::Unreadable { .. } => tr!("Cannot be read safely"),
    }
}

fn choice_label(row: &Row, id: &str) -> String {
    row.choices.iter().find(|c| c.id == id).map(|c| c.label.clone()).unwrap_or_else(|| id.to_string())
}

/// The value shown on an option row.
pub fn row_value(row: &Row) -> String {
    state_value(&row.state, |id| choice_label(row, id))
}

/// The note under a row (an unreadable value, a Safe Mode hold, a change that applies at the
/// next start), with its level.
/// `hold_unknown`: a Safe Mode restore is pending but its record cannot be read, so every key
/// counts as held and the value shown is what the file holds now (not the player's own).
fn state_note(state: &RowState, held: bool, changed: bool, hold_unknown: bool) -> (String, i32) {
    if let RowState::Unreadable { reason } = state {
        return (
            tr!("Cannot be read safely: {reason}. Recomp Hub leaves it as it is; the game's own menu can still change it.", reason = reason),
            LEVEL_PROBLEM,
        );
    }
    if held && hold_unknown {
        return (
            tr!("Safe Mode's record of your own settings cannot be read, so Recomp Hub changes nothing here. The value shown is what the settings file holds now."),
            LEVEL_WARN,
        );
    }
    if held {
        return (
            tr!("Held by Safe Mode: this is your own setting, which is put back when that game run ends. It can be changed after that."),
            LEVEL_WARN,
        );
    }
    if changed {
        return (next_start(), LEVEL_OK);
    }
    (String::new(), LEVEL_MUTED)
}

/// The note on a row whose `when` does not hold now.
fn condition_note(c: &Condition) -> String {
    match c.choice_labels.as_slice() {
        [one] => tr!("Used only while {row} is {choice}. Its value stays as it is.", row = c.row_label, choice = one),
        many => tr!("Used only while {row} is one of: {choices}. Its value stays as it is.", row = c.row_label, choices = many.join(", ")),
    }
}

/// The key of an option row on the page.
pub fn row_key(id: &str) -> String {
    format!("row:{id}")
}

/// The graphics presets, as the first row of the game's Graphics page. `current`: the preset the
/// settings file matches.
pub fn preset_item(current: Option<String>, blocked: bool) -> Item {
    Item {
        key: "presets".into(),
        style: STYLE_BUTTON,
        title: tr!("Graphics preset"),
        value: current.unwrap_or_else(|| tr!("Custom")),
        help: tr!("Sets several of these options at once."),
        action: Some(Action::Presets),
        enabled: !blocked,
        ..Item::default()
    }
}

/// The rows of one category, then "Reset to defaults" when the category offers it. `blocked`:
/// nothing can be changed now. `changed`: keys of rows changed in this session whose change
/// applies at the next start. `hold_unknown`: see [`state_note`].
pub fn category_items(category: &Category, blocked: bool, changed: &BTreeSet<String>, hold_unknown: bool) -> Vec<Item> {
    let mut items = Vec::new();
    if category.rows.iter().any(|r| r.kind == RowKind::Button) {
        items.push(Item {
            key: KEY_CONTROLLER.into(),
            style: STYLE_BUTTON,
            title: tr!("Controller buttons"),
            help: tr!("See which button does what, and change it."),
            action: Some(Action::Controller(category.id.clone())),
            // It opens while nothing can be changed too: the page then only shows the buttons.
            enabled: true,
            ..Item::default()
        });
    }
    for row in category.rows.iter().filter(|r| r.kind != RowKind::Button) {
        let key = row_key(&row.id);
        let (mut note, mut level) = state_note(&row.state, row.held_by_safe_mode, row.restart && changed.contains(&key), hold_unknown);
        if let Some(c) = row.condition.as_ref().filter(|c| !c.holds)
            && (note.is_empty() || level == LEVEL_OK)
        {
            note = condition_note(c);
            level = LEVEL_MUTED;
        }
        let mut help = row.help.clone();
        if row.restart {
            if !help.is_empty() {
                help.push(' ');
            }
            help.push_str(&tr!("Changes apply at the next start of the game."));
        }
        let action = match row.kind {
            RowKind::Choice | RowKind::Slider | RowKind::Button => Action::Choice(row.id.clone()),
            RowKind::Text => Action::Text(row.id.clone()),
        };
        items.push(Item {
            key,
            style: STYLE_BUTTON,
            title: row.label.clone(),
            value: row_value(row),
            note,
            level,
            help,
            action: Some(action),
            enabled: !blocked && row.active() && can_write(row.held_by_safe_mode, &row.state),
            ..Item::default()
        });
    }
    if category.reset {
        items.push(Item {
            key: "reset".into(),
            style: STYLE_BUTTON,
            title: tr!("Reset to defaults"),
            help: tr!("Puts every setting of this page that has a default back to it. The list of changes is shown first; settings without a default stay as they are."),
            action: Some(Action::Reset(category.id.clone())),
            enabled: !blocked,
            ..Item::default()
        });
    }
    items
}

// ------------------------------------------------------------------------- Controller buttons

/// The controller page's entry on its category's page.
pub const KEY_CONTROLLER: &str = "controller";

/// Names a button row's choices as they are on the player's kind of controller.
pub fn name_buttons(row: &mut Row, style: Style) {
    if row.kind == RowKind::Button {
        for c in &mut row.choices {
            c.label = button_label(style, &c.id);
        }
    }
}

/// One game control on the controller page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PadItem {
    pub id: String,
    pub label: String,
    pub value: String,
    /// The row's help, or why it cannot be changed.
    pub help: String,
    /// The button it is on (its place in `PAD_BUTTONS`), if the file names one the game knows.
    pub button: Option<usize>,
    pub enabled: bool,
}

/// The button a row is on.
fn row_button(row: &Row) -> Option<&str> {
    match &row.state {
        RowState::Choice { id } | RowState::Default { id } => Some(id),
        _ => None,
    }
}

/// The controls of the controller page, left and right of the picture: each stands on the side
/// of the button the game starts with, so a change never moves it.
pub fn pad_items(category: &Category, blocked: bool, hold_unknown: bool) -> (Vec<PadItem>, Vec<PadItem>) {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for row in category.rows.iter().filter(|r| r.kind == RowKind::Button) {
        let (note, _) = state_note(&row.state, row.held_by_safe_mode, false, hold_unknown);
        let button = row_button(row);
        let item = PadItem {
            id: row.id.clone(),
            label: row.label.clone(),
            value: button.map_or_else(|| row_value(row), |b| choice_label(row, b)),
            help: if note.is_empty() { row.help.clone() } else { note },
            button: button.and_then(|b| hub_manifest::PAD_BUTTONS.iter().position(|p| *p == b)),
            enabled: !blocked && can_write(row.held_by_safe_mode, &row.state),
        };
        let on_left = matches!(row.default.as_deref(), Some("lb" | "lt" | "back" | "ls" | "dpad_up" | "dpad_down" | "dpad_left" | "dpad_right"));
        if on_left { left.push(item) } else { right.push(item) }
    }
    (left, right)
}

/// Buttons that drive more than one control ("LB is used for: Jump, Aim."), one per line.
pub fn shared_buttons(category: &Category) -> String {
    let mut uses: BTreeMap<usize, (String, Vec<&str>)> = BTreeMap::new();
    for row in category.rows.iter().filter(|r| r.kind == RowKind::Button) {
        if let Some(button) = row_button(row)
            && let Some(at) = hub_manifest::PAD_BUTTONS.iter().position(|p| *p == button)
        {
            uses.entry(at).or_insert_with(|| (choice_label(row, button), Vec::new())).1.push(&row.label);
        }
    }
    uses.into_values()
        .filter(|(_, rows)| rows.len() > 1)
        .map(|(button, rows)| tr!("{button} is used for: {actions}.", button = button, actions = rows.join(", ")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The choices of an option row as (label, description), and the current one (-1: none).
pub fn row_choices(row: &Row) -> (Vec<(String, String)>, i32) {
    let items =
        row.choices.iter().map(|c| (c.label.clone(), if row.default.as_deref() == Some(&c.id) { tr!("Default") } else { String::new() })).collect();
    let current = match &row.state {
        RowState::Choice { id } | RowState::Default { id } => row.choices.iter().position(|c| &c.id == id).map(|i| i as i32),
        _ => None,
    };
    (items, current.unwrap_or(-1))
}

/// The current text of a text state (what the text field starts with).
pub fn current_text(state: &RowState) -> String {
    match state {
        RowState::Text { value } => value.clone(),
        _ => String::new(),
    }
}

/// Whether the file already holds `cleaned` (saving it would write nothing new).
pub fn text_unchanged(state: &RowState, cleaned: &str) -> bool {
    matches!(state, RowState::Text { value } if value == cleaned)
}

/// What a text value may hold, in words.
pub fn rule_text(rule: &TextRule) -> String {
    let mut parts: Vec<String> = Vec::new();
    // TRANSLATORS: "letters", "digits", "spaces" and "nothing" fill {allowed} in
    // "At most {n} characters: {allowed}" (what a text value may hold).
    if rule.letters {
        parts.push(tr!("letters"));
    }
    if rule.digits {
        parts.push(tr!("digits"));
    }
    if rule.space {
        parts.push(tr!("spaces"));
    }
    if !rule.punctuation.is_empty() {
        parts.push(rule.punctuation.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" "));
    }
    let allowed = match parts.len() {
        0 => tr!("nothing"),
        1 => parts[0].clone(),
        n => list_text(&parts[..n - 1], &parts[n - 1]),
    };
    // No final full stop: the list may end with a punctuation character such as ".".
    trn!("At most {n} character: {allowed}", "At most {n} characters: {allowed}", rule.max_length, allowed = allowed)
}

/// "a, b and c": `first` joined with commas, then "and" `last`.
pub fn list_text(first: &[String], last: &str) -> String {
    // TRANSLATORS: the end of a list: "{list}" is one or more items joined with ", ".
    tr!("{list} and {last}", list = first.join(", "), last = last)
}

/// What the text field will save (`cleaned` is the typed text cleaned the way the game cleans
/// it): the text, its level, and whether Save is offered.
pub fn text_preview(typed: &str, cleaned: &str) -> (String, i32, bool) {
    if cleaned.is_empty() {
        if typed.trim().is_empty() {
            return (tr!("Type the text, then choose Save."), LEVEL_MUTED, false);
        }
        return (tr!("Nothing is left after removing the characters the game does not allow. Type something else."), LEVEL_PROBLEM, false);
    }
    if cleaned == typed {
        return (tr!("Will be saved as: {text}", text = cleaned), LEVEL_OK, true);
    }
    (
        tr!(
            "Will be saved as: {text}  (the game removes characters it does not allow, cuts long text and trims spaces at the ends)",
            text = cleaned
        ),
        LEVEL_WARN,
        true,
    )
}

/// The confirm step of "Reset to defaults": every row that changes, from what to what.
pub fn reset_text(changes: &[ResetChange]) -> String {
    let mut lines = vec![tr!("These settings change:")];
    for c in changes {
        lines.push(format!("•  {}: {} → {}", c.row.label, row_value(&c.row), c.to_label));
    }
    lines.push(String::new());
    lines.push(tr!("Settings without a default, and settings that already have it, stay as they are."));
    if changes.iter().any(|c| c.row.restart) {
        lines.push(tr!("Some of these apply at the next start of the game."));
    }
    lines.join("\n")
}

/// The message after a reset (from the rows read back).
pub fn reset_done_text(rows: &[Row]) -> String {
    let mut text = trn!("{n} setting reset to its default.", "{n} settings reset to their default.", rows.len());
    if rows.iter().any(|r| r.restart) {
        text.push(' ');
        text.push_str(&next_start());
    }
    text
}

/// The message after an option row was changed and read back.
pub fn row_done_text(row: &Row) -> String {
    let mut text = tr!("{setting} is now {value}.", setting = row.label, value = row_value(row));
    if row.restart {
        text.push(' ');
        text.push_str(&next_start());
    }
    text
}

// ---------------------------------------------------------------------------- Multiplayer

/// An on/off state as a short value.
pub fn switch_value(state: &SwitchState) -> String {
    match state {
        SwitchState::On => tr!("On"),
        SwitchState::Off => tr!("Off"),
        SwitchState::NotSet => tr!("Not set"),
        SwitchState::Custom { value } => tr!("Custom ({values})", values = shown(value)),
        SwitchState::Unreadable { .. } => tr!("Cannot be read safely"),
    }
}

/// What pressing an on/off row writes: Off when it is on, else On.
pub fn switch_target(state: &SwitchState) -> bool {
    !matches!(state, SwitchState::On)
}

fn switch_as_row_state(state: &SwitchState) -> RowState {
    match state {
        SwitchState::Unreadable { reason } => RowState::Unreadable { reason: reason.clone() },
        _ => RowState::NotSet,
    }
}

/// What every row of the multiplayer page shares.
#[derive(Clone, Copy)]
struct Page<'a> {
    blocked: bool,
    changed: &'a BTreeSet<String>,
    hold_unknown: bool,
}

fn switch_item(key: &str, sw: &SwitchRow, page: Page<'_>, action: Action, help: &str) -> Item {
    let Page { blocked, changed, hold_unknown } = page;
    let rs = switch_as_row_state(&sw.state);
    let (note, level) = state_note(&rs, sw.held_by_safe_mode, changed.contains(key), hold_unknown);
    Item {
        key: key.into(),
        style: STYLE_BUTTON,
        title: sw.label.clone(),
        value: switch_value(&sw.state),
        note,
        level,
        help: help.into(),
        action: Some(action),
        enabled: !blocked && can_write(sw.held_by_safe_mode, &rs),
        ..Item::default()
    }
}

/// The network row's value.
pub fn network_value(n: &NetworkRow) -> String {
    state_value(&n.state, |id| n.choices.iter().find(|c| c.id == id).map(|c| c.label.clone()).unwrap_or_else(|| id.to_string()))
}

/// The level of a check's note.
pub fn check_level(note: &CheckNote) -> i32 {
    match note.ok {
        Some(true) => LEVEL_OK,
        Some(false) => LEVEL_WARN,
        None => LEVEL_MUTED,
    }
}

/// An address with its adapter: `192.168.1.20 (Ethernet)`, `100.64.1.2 (Tailscale, VPN)`.
pub fn adapter_text(a: &Adapter) -> String {
    format!("{} ({}{})", a.address, a.name, if a.vpn { ", VPN" } else { "" })
}

fn automatic_label(a: &AddressRow) -> String {
    match &a.automatic {
        Some(ad) => tr!("Automatic ({address})", address = ad.address),
        None => tr!("Automatic (no network address found now)"),
    }
}

/// The address row's value.
pub fn address_value(a: &AddressRow) -> String {
    match &a.state {
        AddressState::Automatic => automatic_label(a),
        AddressState::Address { address, on_this_pc: true } => match a.adapters.iter().find(|ad| ad.address == *address) {
            Some(ad) => adapter_text(ad),
            None => address.to_string(),
        },
        AddressState::Address { address, on_this_pc: false } => tr!("{address} (not on this PC now)", address = address),
        AddressState::NotSet => tr!("Not set"),
        AddressState::Custom { value } => tr!("Custom ({values})", values = shown(value)),
        AddressState::Unreadable { .. } => tr!("Cannot be read safely"),
    }
}

/// One entry of the address list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressEntry {
    pub label: String,
    pub hint: String,
    pub choice: AddressChoice,
}

/// The address list: Automatic, each address of this PC, and the configured address when this
/// PC does not have it now (kept unless the player changes it). Also the current entry (-1:
/// none).
pub fn address_entries(a: &AddressRow) -> (Vec<AddressEntry>, i32) {
    let mut list = vec![AddressEntry {
        label: automatic_label(a),
        hint: match &a.automatic {
            Some(ad) => tr!(
                "The game chooses when it starts: a VPN address if this PC has one, else its first network address. Now that is {address}.",
                address = adapter_text(ad)
            ),
            None => tr!("The game chooses when it starts: a VPN address if this PC has one, else its first network address. None was found now."),
        },
        choice: AddressChoice::Automatic,
    }];
    for ad in &a.adapters {
        list.push(AddressEntry {
            label: ad.address.to_string(),
            hint: format!("{}{}", ad.name, if ad.vpn { " (VPN)" } else { "" }),
            choice: AddressChoice::Address(ad.address),
        });
    }
    if let AddressState::Address { address, on_this_pc: false } = a.state {
        list.push(AddressEntry {
            label: tr!("{address} (not on this PC now)", address = address),
            hint: tr!("The address in the game's settings. This PC does not have it now (for example while a VPN is not connected)."),
            choice: AddressChoice::Address(address),
        });
    }
    let current = match a.state {
        AddressState::Automatic => Some(0),
        AddressState::Address { address, .. } => list.iter().position(|e| e.choice == AddressChoice::Address(address)),
        _ => None,
    };
    (list, current.map(|i| i as i32).unwrap_or(-1))
}

fn address_as_row_state(state: &AddressState) -> RowState {
    match state {
        AddressState::Unreadable { reason } => RowState::Unreadable { reason: reason.clone() },
        _ => RowState::NotSet,
    }
}

/// Keys of the multiplayer page's rows.
pub const KEY_ENABLED: &str = "online:enabled";
pub const KEY_NETWORK: &str = "online:network";
pub const KEY_ADDRESS: &str = "online:address";
pub const KEY_NAME: &str = "online:name";

pub fn extra_key(index: usize) -> String {
    format!("online:extra:{index}")
}

/// The multiplayer page. `blocked`: nothing can be changed now. `changed`: keys of rows changed
/// in this session (they show "Applies at the next start" when the page says so).
/// `hold_unknown`: see [`state_note`].
pub fn online_items(st: &OnlineState, blocked: bool, changed: &BTreeSet<String>, hold_unknown: bool) -> Vec<Item> {
    let restart_changed: BTreeSet<String> = if st.restart { changed.clone() } else { BTreeSet::new() };
    let changed = &restart_changed;
    let page = Page { blocked, changed, hold_unknown };
    let mut items = vec![switch_item(
        KEY_ENABLED,
        &st.enabled,
        page,
        Action::Enabled(switch_target(&st.enabled.state)),
        &tr!("Switches the game's online play on or off. The same setting as in the game's own menu."),
    )];
    if let Some(n) = &st.network {
        let current = match &n.state {
            RowState::Choice { id } | RowState::Default { id } => n.choices.iter().find(|c| &c.id == id),
            _ => None,
        };
        let (note, level) = state_note(&n.state, n.held_by_safe_mode, changed.contains(KEY_NETWORK), hold_unknown);
        items.push(Item {
            key: KEY_NETWORK.into(),
            style: STYLE_BUTTON,
            title: tr!("How players connect"),
            hint: current.map(|c| c.help.clone()).unwrap_or_default(),
            value: network_value(n),
            note,
            level,
            help: tr!("How players find each other. Choose it to see every way with its explanation."),
            action: Some(Action::Network),
            enabled: !blocked && can_write(n.held_by_safe_mode, &n.state),
        });
        for (i, check) in n.notes.iter().enumerate() {
            items.push(Item::note(&format!("online:check:{i}"), &check.text, check_level(check)));
        }
    }
    if let Some(a) = &st.address {
        let rs = address_as_row_state(&a.state);
        let (note, level) = state_note(&rs, a.held_by_safe_mode, changed.contains(KEY_ADDRESS), hold_unknown);
        items.push(Item {
            key: KEY_ADDRESS.into(),
            style: STYLE_BUTTON,
            title: tr!("This PC's address"),
            value: address_value(a),
            note,
            level,
            help: tr!("Which of this PC's network addresses the game uses for LAN or VPN play. Automatic is right for most players. Recomp Hub only lists the addresses; it sends nothing."),
            action: Some(Action::Address),
            enabled: !blocked && can_write(a.held_by_safe_mode, &rs),
            ..Item::default()
        });
    }
    if let Some(name) = &st.name {
        let (note, level) = state_note(&name.state, name.held_by_safe_mode, changed.contains(KEY_NAME), hold_unknown);
        items.push(Item {
            key: KEY_NAME.into(),
            style: STYLE_BUTTON,
            title: tr!("Online name"),
            value: state_value(&name.state, |id| id.to_string()),
            note,
            level,
            help: tr!("The name other players see. {rule}", rule = rule_text(&name.rule)),
            action: Some(Action::Name),
            enabled: !blocked && can_write(name.held_by_safe_mode, &name.state),
            ..Item::default()
        });
    }
    for extra in st.extras.iter().filter(|e| e.visible) {
        let key = extra_key(extra.index);
        items.push(switch_item(
            &key,
            &extra.switch,
            page,
            Action::Extra(extra.index, switch_target(&extra.switch.state)),
            "",
        ));
    }
    if !st.note.is_empty() {
        items.push(Item::text("online:note", STYLE_TEXT, &st.note));
    }
    if let Some(text) = &st.firewall {
        items.push(Item::text("online:firewall-heading", STYLE_HEADING, &tr!("Firewall")));
        items.push(Item::text("online:firewall", STYLE_TEXT, text));
    }
    let link = |key: &str, title: &str, url: &Option<String>| {
        url.as_ref().filter(|u| u.starts_with("https://")).map(|u| Item {
            key: key.into(),
            style: STYLE_BUTTON,
            title: title.into(),
            hint: tr!("Opens in your web browser."),
            help: u.clone(),
            action: Some(Action::Url(u.clone())),
            enabled: true,
            ..Item::default()
        })
    };
    items.extend(link("online:guide", &tr!("Multiplayer guide"), &st.guide_url));
    items.extend(link("online:report", &tr!("Report a multiplayer problem"), &st.report_url));
    items
}

/// The message after a multiplayer setting was changed and read back: `what` is now `value`.
pub fn online_done_text(what: &str, value: &str, restart: bool) -> String {
    let mut text = tr!("{setting} is now {value}.", setting = what, value = value);
    if restart {
        text.push(' ');
        text.push_str(&next_start());
    }
    text
}

// ------------------------------------------------------------------------------- Graphics

/// The graphics screen's line about the settings file's current state, matched with
/// `hub_core::options::current_choice` like every option row.
pub fn preset_state_text(current: &Result<Option<usize>, String>, labels: &[String], file_exists: bool) -> String {
    match current {
        Ok(Some(i)) => match labels.get(*i) {
            Some(label) => tr!("Your settings now match {preset}.", preset = label),
            None => tr!("Your settings now match a preset."),
        },
        Ok(None) if !file_exists => tr!("The game's settings file does not exist yet: the game uses its own defaults."),
        Ok(None) => tr!("Your current settings match no preset (custom)."),
        Err(reason) => tr!("Your current settings cannot be read safely: {reason}", reason = reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::online::{ExtraRow, NameRow, NetworkChoiceView};
    use hub_core::options::ChoiceView;
    use hub_manifest::Need;
    use std::net::Ipv4Addr;

    fn row(id: &str, state: RowState) -> Row {
        Row {
            id: id.into(),
            label: "Frame rate".into(),
            help: "How fast.".into(),
            restart: false,
            kind: RowKind::Choice,
            choices: vec![ChoiceView { id: "30".into(), label: "30 (original)".into() }, ChoiceView { id: "60".into(), label: "60".into() }],
            text_rule: None,
            default: Some("60".into()),
            state,
            held_by_safe_mode: false,
            condition: None,
        }
    }

    fn rule() -> TextRule {
        TextRule { max_length: 15, letters: true, digits: true, space: true, punctuation: vec!['_', '-', '.'] }
    }

    #[test]
    fn row_values_say_what_the_file_holds() {
        assert_eq!(row_value(&row("fr", RowState::Choice { id: "30".into() })), "30 (original)");
        assert_eq!(row_value(&row("fr", RowState::Default { id: "60".into() })), "60 (default)");
        assert_eq!(row_value(&row("fr", RowState::NotSet)), "Not set");
        let one = BTreeMap::from([("display/fps".to_string(), Some("45".to_string()))]);
        assert_eq!(row_value(&row("fr", RowState::Custom { values: one })), "Custom (45)");
        let two = BTreeMap::from([("a/x".to_string(), Some("1".to_string())), ("a/y".to_string(), None)]);
        assert_eq!(row_value(&row("fr", RowState::Custom { values: two })), "Custom (a/x = 1, a/y not set)");
        assert_eq!(row_value(&row("fr", RowState::Unreadable { reason: "case".into() })), "Cannot be read safely");
        assert_eq!(state_value(&RowState::Text { value: String::new() }, |s| s.into()), "(empty)");
    }

    #[test]
    fn slider_rows_open_the_list_of_positions() {
        let mut slider = row("volume", RowState::Default { id: "100".into() });
        slider.kind = RowKind::Slider;
        slider.choices = (0..=4).map(|i| ChoiceView { id: (i * 25).to_string(), label: (i * 25).to_string() }).collect();
        slider.default = Some("100".into());
        let cat = Category { id: "a".into(), label: "Audio".into(), help: String::new(), reset: true, rows: vec![slider.clone()] };
        let items = category_items(&cat, false, &BTreeSet::new(), false);
        assert_eq!(items[0].action, Some(Action::Choice("volume".into())));
        assert_eq!(items[0].value, "100 (default)");
        let (entries, selected) = row_choices(&slider);
        assert_eq!((entries.len(), selected), (5, 4));
        assert_eq!(entries[4].1, "Default");
    }

    #[test]
    fn conditional_rows_are_greyed_out_with_their_condition_while_it_does_not_hold() {
        let mut r = row("hud", RowState::Choice { id: "30".into() });
        r.condition = Some(Condition { row_label: "Widescreen".into(), choice_labels: vec!["Wide".into()], holds: false });
        let cat = |r: &Row| Category { id: "d".into(), label: "Display".into(), help: String::new(), reset: false, rows: vec![r.clone()] };
        let items = category_items(&cat(&r), false, &BTreeSet::new(), false);
        assert!(!items[0].enabled);
        assert_eq!(items[0].value, "30 (original)");
        assert_eq!(items[0].note, "Used only while Widescreen is Wide. Its value stays as it is.");
        r.condition.as_mut().unwrap().choice_labels.push("Ultra".into());
        assert!(category_items(&cat(&r), false, &BTreeSet::new(), false)[0].note.contains("one of: Wide, Ultra."));
        // An unreadable value says so first.
        let mut unreadable = r.clone();
        unreadable.state = RowState::Unreadable { reason: "case".into() };
        assert!(category_items(&cat(&unreadable), false, &BTreeSet::new(), false)[0].note.starts_with("Cannot be read safely"));
        // Holding: an ordinary row.
        r.condition.as_mut().unwrap().holds = true;
        let items = category_items(&cat(&r), false, &BTreeSet::new(), false);
        assert!(items[0].enabled);
        assert_eq!(items[0].note, "");
    }

    #[test]
    fn unreadable_and_held_rows_offer_no_change_and_say_why() {
        let cat = |rows| Category { id: "d".into(), label: "Display".into(), help: String::new(), reset: true, rows };
        let none = BTreeSet::new();
        let items = category_items(&cat(vec![row("fr", RowState::Unreadable { reason: "the key appears as FPS too".into() })]), false, &none, false);
        assert!(!items[0].enabled);
        assert_eq!(items[0].level, LEVEL_PROBLEM);
        assert!(items[0].note.contains("the key appears as FPS too"));
        let mut held = row("fr", RowState::Choice { id: "30".into() });
        held.held_by_safe_mode = true;
        let items = category_items(&cat(vec![held]), false, &none, false);
        assert!(!items[0].enabled);
        assert!(items[0].note.starts_with("Held by Safe Mode"));
        assert_eq!(items[0].value, "30 (original)");
        // Reset to defaults is the last row; nothing is offered while blocked.
        let items = category_items(&cat(vec![row("fr", RowState::NotSet)]), true, &none, false);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].action, Some(Action::Reset("d".into())));
        assert!(items.iter().all(|i| !i.enabled));
        assert_eq!(focus_index(&items, None), None);
    }

    #[test]
    fn only_restart_rows_say_applies_at_the_next_start() {
        let mut r = row("fr", RowState::Choice { id: "60".into() });
        let changed = BTreeSet::from([row_key("fr")]);
        let cat = |rows| Category { id: "d".into(), label: "D".into(), help: String::new(), reset: false, rows };
        assert_eq!(category_items(&cat(vec![r.clone()]), false, &changed, false)[0].note, "");
        assert_eq!(row_done_text(&r), "Frame rate is now 60.");
        r.restart = true;
        let items = category_items(&cat(vec![r.clone()]), false, &changed, false);
        assert_eq!(items[0].note, next_start());
        assert!(items[0].help.contains("next start"));
        assert_eq!(row_done_text(&r), "Frame rate is now 60. Applies at the next start.");
        assert!(category_items(&cat(vec![r]), false, &BTreeSet::new(), false)[0].note.is_empty());
    }

    #[test]
    fn choices_mark_the_default_and_the_current_one() {
        let (items, current) = row_choices(&row("fr", RowState::Default { id: "60".into() }));
        assert_eq!(items, vec![("30 (original)".to_string(), String::new()), ("60".to_string(), "Default".to_string())]);
        assert_eq!(current, 1);
        assert_eq!(row_choices(&row("fr", RowState::NotSet)).1, -1);
        assert_eq!(row_choices(&row("fr", RowState::Choice { id: "30".into() })).1, 0);
    }

    #[test]
    fn focus_returns_to_the_row_or_the_first_button() {
        let items = vec![
            Item { key: "a".into(), style: STYLE_BUTTON, action: Some(Action::Network), enabled: false, ..Item::default() },
            Item::note("n", "x", 0),
            Item { key: "b".into(), style: STYLE_BUTTON, action: Some(Action::Name), enabled: true, ..Item::default() },
            Item { key: "c".into(), style: STYLE_BUTTON, action: Some(Action::Address), enabled: true, ..Item::default() },
        ];
        assert_eq!(focus_index(&items, Some("c")), Some(3));
        assert_eq!(focus_index(&items, Some("a")), Some(2));
        assert_eq!(focus_index(&items, None), Some(2));
    }

    #[test]
    fn text_rules_and_previews() {
        assert_eq!(rule_text(&rule()), "At most 15 characters: letters, digits, spaces and _ - .");
        let digits = TextRule { max_length: 1, letters: false, digits: true, space: false, punctuation: vec![] };
        assert_eq!(rule_text(&digits), "At most 1 character: digits");
        assert_eq!(text_preview("Ninja", "Ninja"), ("Will be saved as: Ninja".to_string(), LEVEL_OK, true));
        let (text, level, save) = text_preview(" Ninja!! ", "Ninja");
        assert!(text.starts_with("Will be saved as: Ninja "));
        assert_eq!((level, save), (LEVEL_WARN, true));
        assert!(!text_preview("", "").2);
        assert_eq!(text_preview("!!!", "").1, LEVEL_PROBLEM);
        assert!(!text_preview("!!!", "").2);
    }

    #[test]
    fn reset_lists_every_change() {
        let r = row("fr", RowState::Choice { id: "30".into() });
        let text = reset_text(&[ResetChange { row: r.clone(), to_id: "60".into(), to_label: "60".into() }]);
        assert!(text.contains("Frame rate: 30 (original) → 60"));
        assert_eq!(reset_done_text(std::slice::from_ref(&r)), "1 setting reset to its default.");
        let mut restart = r;
        restart.restart = true;
        assert_eq!(reset_done_text(&[restart.clone(), restart]), "2 settings reset to their default. Applies at the next start.");
    }

    fn adapter(name: &str, a: [u8; 4], vpn: bool) -> Adapter {
        Adapter { name: name.into(), address: Ipv4Addr::from(a), vpn }
    }

    fn address_row(state: AddressState) -> AddressRow {
        let adapters = vec![adapter("Ethernet", [192, 168, 1, 20], false), adapter("Tailscale", [100, 64, 1, 2], true)];
        AddressRow { key: "m/address".into(), automatic_value: "auto".into(), automatic: Some(adapters[1].clone()), adapters, state, held_by_safe_mode: false }
    }

    #[test]
    fn address_list_offers_automatic_this_pcs_addresses_and_keeps_a_missing_one() {
        let a = address_row(AddressState::Automatic);
        assert_eq!(address_value(&a), "Automatic (100.64.1.2)");
        let (list, current) = address_entries(&a);
        assert_eq!(list.len(), 3);
        assert_eq!(current, 0);
        assert!(list[0].hint.contains("100.64.1.2 (Tailscale, VPN)"));
        assert_eq!(list[2].choice, AddressChoice::Address(Ipv4Addr::new(100, 64, 1, 2)));

        let gone = Ipv4Addr::new(10, 0, 0, 9);
        let a = address_row(AddressState::Address { address: gone, on_this_pc: false });
        assert_eq!(address_value(&a), "10.0.0.9 (not on this PC now)");
        let (list, current) = address_entries(&a);
        assert_eq!(list.len(), 4);
        assert_eq!(current, 3);
        assert_eq!(list[3].label, "10.0.0.9 (not on this PC now)");

        let a = address_row(AddressState::Address { address: Ipv4Addr::new(192, 168, 1, 20), on_this_pc: true });
        assert_eq!(address_value(&a), "192.168.1.20 (Ethernet)");
        assert_eq!(address_entries(&a).1, 1);
        let mut none = address_row(AddressState::NotSet);
        none.automatic = None;
        assert_eq!(address_entries(&none).0[0].label, "Automatic (no network address found now)");
        assert_eq!(address_entries(&none).1, -1);
    }

    fn online(extras_visible: bool) -> OnlineState {
        let sw = |key: &str, label: &str, state| SwitchRow { key: key.into(), label: label.into(), state, held_by_safe_mode: false };
        OnlineState {
            label: "Multiplayer".into(),
            description: "Play together.".into(),
            enabled: sw("m/enabled", "Multiplayer", SwitchState::Off),
            network: Some(NetworkRow {
                key: "m/network".into(),
                choices: vec![
                    NetworkChoiceView { id: "lan".into(), label: "LAN or VPN".into(), help: "Same house or a VPN.".into() },
                    NetworkChoiceView { id: "steam".into(), label: "Steam".into(), help: "Steam must run.".into() },
                ],
                state: RowState::Choice { id: "steam".into() },
                held_by_safe_mode: false,
                notes: vec![CheckNote { need: Need::Steam, ok: Some(false), text: "Steam is not running.".into() }],
            }),
            address: Some(address_row(AddressState::Automatic)),
            name: Some(NameRow { key: "m/name".into(), rule: rule(), state: RowState::NotSet, held_by_safe_mode: false }),
            extras: vec![ExtraRow { index: 0, switch: sw("m/findable", "Findable", SwitchState::On), visible: extras_visible }],
            firewall: Some("Allow the game on your private network.".into()),
            restart: true,
            note: "30 FPS while on.".into(),
            guide_url: Some("https://example.org/guide".into()),
            report_url: Some("http://example.org/insecure".into()),
        }
    }

    #[test]
    fn multiplayer_page_rows() {
        let changed = BTreeSet::from([KEY_ENABLED.to_string()]);
        let items = online_items(&online(true), false, &changed, false);
        let keys: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(
            keys,
            [KEY_ENABLED, KEY_NETWORK, "online:check:0", KEY_ADDRESS, KEY_NAME, "online:extra:0", "online:note", "online:firewall-heading", "online:firewall", "online:guide"]
        );
        assert_eq!(items[0].action, Some(Action::Enabled(true)));
        assert_eq!(items[0].note, next_start());
        assert_eq!(items[1].value, "Steam");
        assert_eq!(items[1].hint, "Steam must run.");
        assert_eq!((items[2].note.as_str(), items[2].level), ("Steam is not running.", LEVEL_WARN));
        assert_eq!(items[4].value, "Not set");
        assert_eq!(items[5].action, Some(Action::Extra(0, false)));
        // Links: https only, never opened without a press.
        assert_eq!(items[9].action, Some(Action::Url("https://example.org/guide".into())));
        // An extra switch of another network is not shown; nothing can change while blocked
        // except opening the guide.
        let items = online_items(&online(false), true, &BTreeSet::new(), false);
        assert!(!items.iter().any(|i| i.key == "online:extra:0"));
        assert!(items.iter().filter(|i| i.enabled).all(|i| matches!(i.action, Some(Action::Url(_)))));
        assert!(items[0].note.is_empty());
    }

    #[test]
    fn multiplayer_unreadable_and_held_switches() {
        let mut st = online(true);
        st.enabled.state = SwitchState::Unreadable { reason: "BOM before the section".into() };
        st.network.as_mut().unwrap().held_by_safe_mode = true;
        let items = online_items(&st, false, &BTreeSet::new(), false);
        assert!(!items[0].enabled);
        assert!(items[0].note.contains("BOM before the section"));
        assert!(!items[1].enabled);
        assert!(items[1].note.starts_with("Held by Safe Mode"));
        assert!(items[3].enabled);
        assert!(switch_target(&SwitchState::NotSet));
        assert!(switch_target(&SwitchState::Custom { value: "2".into() }));
        assert!(!switch_target(&SwitchState::On));
        assert_eq!(online_done_text("Multiplayer", "On", true), "Multiplayer is now On. Applies at the next start.");
    }

    #[test]
    fn values_from_the_file_are_shown_without_control_characters_and_shortened() {
        // A hand-edited value can hold control characters and be of any length; one row must
        // never grow wider than the page.
        let long = format!("a\tb{}", "x".repeat(200));
        let one = BTreeMap::from([("display/fps".to_string(), Some(long))]);
        let v = row_value(&row("fr", RowState::Custom { values: one }));
        assert!(!v.chars().any(char::is_control), "{v:?}");
        assert!(v.starts_with("Custom (ab"), "{v:?}");
        assert!(v.ends_with("…)"), "{v:?}");
        assert!(v.chars().count() <= MAX_VALUE_CHARS + "Custom ()".len() + 1, "{v:?}");
        assert_eq!(switch_value(&SwitchState::Custom { value: "y\u{7}es".into() }), "Custom (yes)");
        let mut a = address_row(AddressState::Custom { value: "z".repeat(100) });
        assert!(address_value(&a).ends_with("…)"));
        a.state = AddressState::Custom { value: "AUTO".into() };
        assert_eq!(address_value(&a), "Custom (AUTO)");
        // A text row's own value (at most 64 characters by the manifest rules) is shown whole.
        let name = "n".repeat(64);
        assert_eq!(state_value(&RowState::Text { value: name.clone() }, |s| s.into()), name);
    }

    #[test]
    fn reset_is_written_only_when_the_list_confirmed_is_still_the_list() {
        let r = |id: &str, state| ResetChange { row: row(id, state), to_id: "60".into(), to_label: "60".into() };
        let shown = vec![r("fr", RowState::Choice { id: "30".into() })];
        let confirmed = reset_ids(&shown);
        assert!(same_reset(&confirmed, &shown));
        // The file changed after the list was shown: another row would change too, the row
        // is already at its default, or it would change from another value.
        let more = vec![r("fr", RowState::Choice { id: "30".into() }), r("vs", RowState::NotSet)];
        assert!(!same_reset(&confirmed, &more));
        assert!(!same_reset(&confirmed, &[]));
        let custom = BTreeMap::from([("display/fps".to_string(), Some("45".to_string()))]);
        assert!(!same_reset(&confirmed, &[r("fr", RowState::Custom { values: custom })]));
    }

    #[test]
    fn an_unreadable_safe_mode_record_never_claims_the_value_is_the_players_own() {
        let cat = |rows| Category { id: "d".into(), label: "Display".into(), help: String::new(), reset: true, rows };
        let mut held = row("fr", RowState::Choice { id: "30".into() });
        held.held_by_safe_mode = true;
        let items = category_items(&cat(vec![held]), false, &BTreeSet::new(), true);
        assert!(!items[0].enabled);
        assert!(!items[0].note.contains("this is your own setting"), "{}", items[0].note);
        assert!(items[0].note.contains("cannot be read"), "{}", items[0].note);
        let mut st = online(true);
        st.enabled.held_by_safe_mode = true;
        let items = online_items(&st, false, &BTreeSet::new(), true);
        assert!(!items[0].enabled);
        assert!(items[0].note.contains("cannot be read"), "{}", items[0].note);
    }

    #[test]
    fn saving_the_text_that_is_already_set_writes_nothing() {
        assert!(text_unchanged(&RowState::Text { value: "Ninja".into() }, "Ninja"));
        assert!(!text_unchanged(&RowState::Text { value: "Ninja".into() }, "Ninja2"));
        assert!(!text_unchanged(&RowState::NotSet, "Ninja"));
        assert!(!text_unchanged(&RowState::Unreadable { reason: "x".into() }, "Ninja"));
    }

    #[test]
    fn disabled_rows_do_nothing_when_pressed() {
        let off = Item { key: "a".into(), style: STYLE_BUTTON, action: Some(Action::Enabled(true)), enabled: false, ..Item::default() };
        assert!(!off.focusable());
        let note = Item::note("n", "x", 0);
        assert!(!note.focusable());
    }

    #[test]
    fn preset_states() {
        let labels = vec!["Original".to_string(), "Enhanced".to_string()];
        assert_eq!(preset_state_text(&Ok(Some(1)), &labels, true), "Your settings now match Enhanced.");
        assert!(preset_state_text(&Ok(None), &labels, false).contains("does not exist yet"));
        assert!(preset_state_text(&Ok(None), &labels, true).contains("custom"));
        assert!(preset_state_text(&Err("case".into()), &labels, true).contains("cannot be read safely: case"));
    }

    #[test]
    fn blockers_say_why() {
        assert!(blocker(true, false, false, false).unwrap().contains("game is running"));
        assert!(blocker(false, true, false, false).is_some());
        assert!(blocker(false, false, false, true).is_some());
        assert_eq!(blocker(false, false, false, false), None);
    }
}
