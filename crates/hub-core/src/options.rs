//! Recomp Options (`[options]`, docs/PHASE4_DESIGN.md): the game's own settings shown as rows
//! of choices (or validated text) and written into `paths.config` (resolved with
//! [`GameContext::config_path`]).
//!
//! Decision D5: the game's config file is the one source of truth. Every value is read with the
//! strict reader [`crate::ini::read`] and written with the same writer as graphics presets
//! ([`crate::ini::apply_file`]); only the keys of the chosen choice change, every other byte
//! stays. After a write the file is read back and the row re-read; a write succeeds only when
//! the read-back matches (never show success that was not checked on disk).
//!
//! Writes are refused:
//! - while the game is running (`game_running`): the game rewrites its INI on exit and on menu
//!   changes ([`OptionsError::GameRunning`]);
//! - for a key a pending Safe Mode restore holds ([`OptionsError::HeldBySafeMode`]): the restore
//!   would otherwise overwrite the player's new choice or put back a stale one;
//! - for a row whose keys the file holds ambiguously ([`OptionsError::Unreadable`]);
//! - for a row whose `when` does not hold now ([`OptionsError::Inactive`]): the row is shown
//!   greyed out with its value, which stays as it is.

use crate::context::GameContext;
use crate::ini::{classic_bool, IniError, Values};
use hub_manifest::{OptionChoice, OptionRow, Options, RowKind};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Keys a pending Safe Mode restore holds (`hub_core::safe_mode`, `safe-mode-restore.json`):
/// `section/key` -> the player's own value (None: the key was absent) that the restore puts
/// back when that game run ends. Empty when no restore is pending.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SafeModeHold {
    pub keys: BTreeMap<String, Option<String>>,
    /// A restore is pending but its file cannot be read: Safe Mode is active with unknown keys,
    /// so every key counts as held (writes are refused) and rows show the file's current values.
    pub unreadable: Option<String>,
}

impl SafeModeHold {
    /// Reads the pending restore of `hub_game_dir` (`<hub>/games/<id>`) with
    /// [`crate::safe_mode::held_keys`]; empty when there is none. When a restore is pending but
    /// cannot be read, every key is held ([`Self::unreadable`]).
    pub fn load(hub_game_dir: &Path) -> SafeModeHold {
        match crate::safe_mode::held_keys(hub_game_dir) {
            Ok(keys) => SafeModeHold { keys, unreadable: None },
            Err(e) => SafeModeHold { keys: BTreeMap::new(), unreadable: Some(e.to_string()) },
        }
    }

    /// Whether Safe Mode holds `key` (`section/key`, matched exactly; every key when the
    /// restore file cannot be read).
    pub fn holds(&self, key: &str) -> bool {
        self.unreadable.is_some() || self.keys.contains_key(key)
    }
}

/// Characters a text value may hold, from the manifest's `allowed` vocabulary (`letters`,
/// `digits`, `space`, and single printable ASCII punctuation characters), plus its length cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRule {
    /// At most this many characters (counted after cleaning, as the game's `cleanName`).
    pub max_length: usize,
    /// ASCII letters `A-Z a-z`.
    pub letters: bool,
    /// ASCII digits `0-9`.
    pub digits: bool,
    /// The space character `' '`.
    pub space: bool,
    /// Single punctuation characters (`_`, `-`, `.`).
    pub punctuation: Vec<char>,
}

impl TextRule {
    /// Parses a manifest `allowed` string (classes separated by spaces) with `max_length`.
    /// `None` when a word is not in the vocabulary (the manifest validation refuses that).
    pub fn parse(allowed: &str, max_length: u32) -> Option<TextRule> {
        if max_length == 0 {
            return None;
        }
        let mut rule = TextRule { max_length: max_length as usize, letters: false, digits: false, space: false, punctuation: Vec::new() };
        let mut any = false;
        for word in allowed.split(' ').filter(|w| !w.is_empty()) {
            any = true;
            match word {
                "letters" => rule.letters = true,
                "digits" => rule.digits = true,
                "space" => rule.space = true,
                _ => {
                    let mut chars = word.chars();
                    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
                    if !c.is_ascii_punctuation() || matches!(c, ';' | '#' | '[' | ']' | '=' | '"' | '\\') {
                        return None;
                    }
                    if !rule.punctuation.contains(&c) {
                        rule.punctuation.push(c);
                    }
                }
            }
        }
        any.then_some(rule)
    }

    /// Whether `c` is allowed.
    pub fn allows(&self, c: char) -> bool {
        (self.letters && c.is_ascii_alphabetic())
            || (self.digits && c.is_ascii_digit())
            || (self.space && c == ' ')
            || self.punctuation.contains(&c)
    }
}

/// Cleans text exactly like the game's `cleanName`: keeps allowed characters only (in order),
/// stops once `max_length` characters were kept, then trims spaces at both ends. The screens
/// show this cleaned value before saving and save exactly it.
pub fn clean_text(rule: &TextRule, text: &str) -> String {
    let kept: String = text.chars().filter(|&c| rule.allows(c)).take(rule.max_length).collect();
    kept.trim_matches(' ').to_string()
}

/// The current state of a row, read from the config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowState {
    /// Every key of this choice holds exactly its value (boolean words compared as
    /// [`crate::ini::classic_bool`] when all choice values of that key are boolean words).
    Choice { id: String },
    /// None of the row's keys is in the file; the row's `default` choice is shown "(default)".
    Default { id: String },
    /// No choice matches: the raw values per key (None: missing), shown "Custom (...)". The row
    /// still offers every choice.
    Custom { values: BTreeMap<String, Option<String>> },
    /// A text row's raw value, control characters removed.
    Text { value: String },
    /// The keys are missing and the row has no default (text rows: the key is missing).
    NotSet,
    /// "Cannot be read safely: <reason>" (an ambiguous key, a settings file that is not text,
    /// no settings file path). The row offers no writes.
    Unreadable { reason: String },
}

/// A choice as shown in a row's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceView {
    pub id: String,
    pub label: String,
}

/// One row for the screens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub help: String,
    /// "Applies at the next start" after a change.
    pub restart: bool,
    pub kind: RowKind,
    /// Choice rows: every choice (empty for text rows).
    pub choices: Vec<ChoiceView>,
    /// Text rows: the cleaning rule (None for choice rows).
    pub text_rule: Option<TextRule>,
    /// The row's default choice id, if any.
    pub default: Option<String>,
    /// The state. When `held_by_safe_mode`, this is the player's own value that Safe Mode will
    /// put back, not the safe-mode value now in the file.
    pub state: RowState,
    /// A pending Safe Mode restore holds one of the row's keys; writes are refused.
    pub held_by_safe_mode: bool,
    /// The manifest's `when`, as read now (None: the row always applies).
    pub condition: Option<Condition>,
}

/// A row's `when` as read now: the other row's label, the labels of the choices under which
/// this row applies, and whether the other row is on one of them (read from the settings file,
/// or its default when its keys are missing; never when it cannot be read safely).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub row_label: String,
    pub choice_labels: Vec<String>,
    pub holds: bool,
}

impl Row {
    /// Whether the row applies now (no `when`, or its `when` holds). A row that does not apply
    /// is shown greyed out and refuses changes.
    pub fn active(&self) -> bool {
        self.condition.as_ref().is_none_or(|c| c.holds)
    }

    /// Whether the screens may offer writes (not unreadable, not held by Safe Mode). The game
    /// running is checked separately at write time.
    pub fn writable(&self) -> bool {
        !self.held_by_safe_mode && !matches!(self.state, RowState::Unreadable { .. })
    }
}

/// One category (page) of rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub label: String,
    pub help: String,
    /// "Reset to defaults" is offered (`[options].reset` and at least one row with a default).
    pub reset: bool,
    pub rows: Vec<Row>,
}

/// A row that "Reset to defaults" would change: the row now, and the choice it would get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetChange {
    pub row: Row,
    pub to_id: String,
    pub to_label: String,
}

#[derive(Debug, thiserror::Error)]
pub enum OptionsError {
    #[error("This game has no Recomp Options.")]
    NoOptions,
    #[error("The game's settings file cannot be found: {0}")]
    NoConfig(String),
    #[error("Unknown setting \"{0}\".")]
    UnknownRow(String),
    #[error("Unknown category \"{0}\".")]
    UnknownCategory(String),
    #[error("Unknown choice \"{choice}\" for \"{row}\".")]
    UnknownChoice { row: String, choice: String },
    #[error("\"{0}\" is not a setting of this kind.")]
    WrongKind(String),
    #[error("The game is running. Close it first: it rewrites its settings file when it exits.")]
    GameRunning,
    #[error("Safe Mode is holding this setting ({key}); it is restored when that game run ends.")]
    HeldBySafeMode { key: String },
    #[error("Cannot be read safely: {reason}")]
    Unreadable { reason: String },
    #[error("This setting is used only while \"{row}\" is {choices}.")]
    Inactive { row: String, choices: String },
    #[error("Nothing is left of this text after removing characters the game does not show.")]
    EmptyText,
    #[error("{0}")]
    Ini(#[from] IniError),
    #[error("The settings file could not be written: {0}")]
    Io(#[from] std::io::Error),
}

/// The index of the first set whose every key holds exactly its value in `text` (read with
/// [`crate::ini::read`]); keys whose values across all `sets` are boolean words compare as
/// [`crate::ini::classic_bool`]. `Ok(None)`: no set matches. Err: a key of some set is held
/// ambiguously. Shared with graphics presets (same matching everywhere).
pub fn current_choice(text: &str, sets: &[&Values]) -> Result<Option<usize>, IniError> {
    let mut values = BTreeMap::new();
    for key in sets.iter().flat_map(|set| set.keys()) {
        if !values.contains_key(key) {
            values.insert(key.clone(), crate::ini::read(text, key)?);
        }
    }
    Ok(match_values(&values, sets))
}

/// A value as `crate::ini` reads and writes it (spaces, tabs and `\r` trimmed).
fn trim_value(value: &str) -> &str {
    value.trim_matches([' ', '\t', '\r'])
}

/// Keys whose values across all `sets` are boolean words ([`classic_bool`]).
fn boolean_keys<'a>(sets: &[&'a Values]) -> BTreeSet<&'a str> {
    let mut all: BTreeMap<&str, bool> = BTreeMap::new();
    for set in sets {
        for (key, value) in set.iter() {
            *all.entry(key.as_str()).or_insert(true) &= classic_bool(trim_value(value)).is_some();
        }
    }
    all.into_iter().filter(|(_, boolean)| *boolean).map(|(key, _)| key).collect()
}

/// [`current_choice`] on values already read (`section/key` -> the file's value, None: missing).
fn match_values(values: &BTreeMap<String, Option<String>>, sets: &[&Values]) -> Option<usize> {
    let boolean = boolean_keys(sets);
    let same = |key: &str, found: &str, wanted: &str| {
        let wanted = trim_value(wanted);
        if boolean.contains(key) {
            classic_bool(found).is_some() && classic_bool(found) == classic_bool(wanted)
        } else {
            found == wanted
        }
    };
    sets.iter().position(|set| {
        set.iter().all(|(key, wanted)| matches!(values.get(key), Some(Some(found)) if same(key, found, wanted)))
    })
}

/// The settings file as read now.
struct Config {
    /// None: the manifest names no settings file, or its location cannot be worked out.
    path: Option<PathBuf>,
    /// The text (empty when the file does not exist yet), or why it cannot be read safely.
    text: Result<String, String>,
}

fn load_config(ctx: &GameContext) -> Config {
    let path = match ctx.config_path() {
        Ok(Some(path)) => path,
        Ok(None) => return Config { path: None, text: Err("this game names no settings file".into()) },
        Err(e) => return Config { path: None, text: Err(format!("the settings file's location is not known: {e}")) },
    };
    let text = match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| format!("{} is not a text settings file", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{} cannot be read: {e}", path.display())),
    };
    Config { path: Some(path), text }
}

/// A read refusal as a short reason ("display/vsync: the key ... differs only by case").
fn read_reason(e: IniError) -> String {
    match e {
        IniError::Refused { key, reason } => format!("{key}: {reason}"),
        other => other.to_string(),
    }
}

/// The choices a row offers: a choice row's own, or one per slider position (id and label are
/// the number as plain digits, written to the slider's key), or one per controller button (id
/// and label are the button's name in the manifest; the screens show the player's own controller's
/// names). Empty for text rows.
fn choices_of<'a>(options: &Options, row: &'a OptionRow) -> Cow<'a, [OptionChoice]> {
    match (row.kind, &row.key) {
        (RowKind::Choice, _) => Cow::Borrowed(&row.choices),
        (RowKind::Slider, Some(key)) => Cow::Owned(
            row.slider_values()
                .into_iter()
                .map(|n| OptionChoice { id: n.to_string(), label: n.to_string(), set: Values::from([(key.clone(), n.to_string())]) })
                .collect(),
        ),
        (RowKind::Button, Some(key)) => Cow::Owned(
            options
                .pad_buttons()
                .into_iter()
                .map(|(button, word)| OptionChoice { id: button.into(), label: button.into(), set: Values::from([(key.clone(), word)]) })
                .collect(),
        ),
        _ => Cow::Owned(Vec::new()),
    }
}

/// Rows that pick one of a list of choices (every kind but text).
fn picks_a_choice(kind: RowKind) -> bool {
    kind != RowKind::Text
}

/// The `section/key` names a row reads and writes.
fn row_keys(row: &OptionRow) -> Vec<String> {
    match row.kind {
        RowKind::Choice => row.choices.iter().flat_map(|c| c.set.keys().cloned()).collect::<BTreeSet<_>>().into_iter().collect(),
        RowKind::Text | RowKind::Slider | RowKind::Button => row.key.iter().cloned().collect(),
    }
}

fn text_rule(row: &OptionRow) -> Option<TextRule> {
    match row.kind {
        RowKind::Choice | RowKind::Slider | RowKind::Button => None,
        RowKind::Text => TextRule::parse(row.allowed.as_deref()?, row.max_length?),
    }
}

/// The row as the screens show it. Keys Safe Mode holds read as the player's own value that the
/// restore puts back.
/// The row as read now, with its `when` (see [`Condition`]).
fn build_row(options: &Options, row: &OptionRow, config: &Config, held: &SafeModeHold) -> Row {
    let mut built = read_row(options, row, config, held);
    if let Some(when) = &row.when {
        // Validation makes `when.row` a choice or slider row without a `when` of its own.
        let other = options.categories.iter().flat_map(|c| &c.rows).find(|r| r.id == when.row);
        built.condition = Some(match other {
            Some(other) => {
                let read = read_row(options, other, config, held);
                let on = |id: &str| when.choices.iter().any(|c| c == id);
                let holds = match &read.state {
                    RowState::Choice { id } | RowState::Default { id } => on(id),
                    _ => false,
                };
                let labels = when
                    .choices
                    .iter()
                    .map(|c| read.choices.iter().find(|v| &v.id == c).map_or_else(|| c.clone(), |v| v.label.clone()))
                    .collect();
                Condition { row_label: other.label.clone(), choice_labels: labels, holds }
            }
            None => Condition { row_label: when.row.clone(), choice_labels: when.choices.clone(), holds: false },
        });
    }
    built
}

/// Refuses a change to a row whose `when` does not hold now.
fn check_active(shown: &Row) -> Result<(), OptionsError> {
    match &shown.condition {
        Some(c) if !c.holds => Err(OptionsError::Inactive {
            row: c.row_label.clone(),
            choices: c.choice_labels.iter().map(|l| format!("\"{l}\"")).collect::<Vec<_>>().join(" or "),
        }),
        _ => Ok(()),
    }
}

/// The row as read now, without its `when`.
fn read_row(options: &Options, row: &OptionRow, config: &Config, held: &SafeModeHold) -> Row {
    let keys = row_keys(row);
    let values: Result<BTreeMap<String, Option<String>>, String> = keys
        .iter()
        .map(|key| {
            let value = match held.keys.get(key) {
                Some(before) => before.clone(),
                None => match &config.text {
                    Ok(text) => crate::ini::read(text, key).map_err(read_reason)?,
                    Err(reason) => return Err(reason.clone()),
                },
            };
            Ok((key.clone(), value))
        })
        .collect();
    let choices = choices_of(options, row);
    let state = match (values, row.kind) {
        (Err(reason), _) => RowState::Unreadable { reason },
        (Ok(_), RowKind::Slider) if choices.is_empty() => {
            RowState::Unreadable { reason: "the manifest's range for this setting is not valid".into() }
        }
        (Ok(_), RowKind::Text) if row.key.is_none() => RowState::Unreadable { reason: "the manifest names no key for this setting".into() },
        (Ok(values), RowKind::Text) => match values.into_values().next().flatten() {
            Some(value) => RowState::Text { value: value.chars().filter(|c| !c.is_control()).collect() },
            None => RowState::NotSet,
        },
        (Ok(values), RowKind::Choice | RowKind::Slider | RowKind::Button) => {
            let sets: Vec<&Values> = choices.iter().map(|c| &c.set).collect();
            match match_values(&values, &sets) {
                Some(i) => RowState::Choice { id: choices[i].id.clone() },
                None if values.values().all(Option::is_none) => match &row.default {
                    Some(id) => RowState::Default { id: id.clone() },
                    None => RowState::NotSet,
                },
                None => RowState::Custom { values },
            }
        }
    };
    Row {
        id: row.id.clone(),
        label: row.label.clone(),
        help: row.help.clone(),
        restart: row.restart,
        kind: row.kind,
        choices: choices.iter().map(|c| ChoiceView { id: c.id.clone(), label: c.label.clone() }).collect(),
        text_rule: text_rule(row),
        default: row.default.clone(),
        state,
        held_by_safe_mode: keys.iter().any(|k| held.holds(k)),
        condition: None,
    }
}

fn options_of(ctx: &GameContext) -> Result<&Options, OptionsError> {
    ctx.manifest.options.as_ref().ok_or(OptionsError::NoOptions)
}

fn find_row<'a>(options: &'a Options, row_id: &str) -> Result<&'a OptionRow, OptionsError> {
    options.categories.iter().flat_map(|c| &c.rows).find(|r| r.id == row_id).ok_or_else(|| OptionsError::UnknownRow(row_id.to_string()))
}

/// The refusals every write shares (the game running is checked by the caller first).
fn check_writable(row: &OptionRow, shown: &Row, held: &SafeModeHold) -> Result<(), OptionsError> {
    if let Some(key) = row_keys(row).into_iter().find(|k| held.holds(k)) {
        return Err(OptionsError::HeldBySafeMode { key });
    }
    if let RowState::Unreadable { reason } = &shown.state {
        return Err(OptionsError::Unreadable { reason: reason.clone() });
    }
    Ok(())
}

/// Writes `values` with [`crate::ini::apply_file`] (only these keys change; read back).
fn write(ctx: &GameContext, config: &Config, values: &Values) -> Result<(), OptionsError> {
    let Some(path) = &config.path else {
        let reason = config.text.as_ref().err().cloned().unwrap_or_default();
        return Err(OptionsError::NoConfig(reason));
    };
    if let Err(reason) = &config.text {
        return Err(OptionsError::Unreadable { reason: reason.clone() });
    }
    let header = format!(
        "; {} settings, created by Recomp Hub.\n; Delete this file to let the game write its complete default settings.",
        ctx.manifest.game.name
    );
    crate::ini::apply_file(path, values, &header).map(|_| ()).map_err(|e| match e.get_ref().and_then(|inner| inner.downcast_ref::<IniError>()) {
        Some(ini) => OptionsError::Ini(ini.clone()),
        None => OptionsError::Io(e),
    })
}

/// The read-back did not show what was written.
fn not_verified(row: &Row, wanted: &str) -> OptionsError {
    OptionsError::Ini(IniError::NotVerified { key: row.id.clone(), wanted: wanted.to_string(), found: Some(format!("{:?}", row.state)) })
}

/// Every category with its rows and their states, read from the config file now. Empty when
/// the manifest has no `[options]`. Problems reading show per row as [`RowState::Unreadable`].
pub fn states(ctx: &GameContext, held: &SafeModeHold) -> Vec<Category> {
    let Some(options) = &ctx.manifest.options else { return Vec::new() };
    let config = load_config(ctx);
    options
        .categories
        .iter()
        .map(|c| Category {
            id: c.id.clone(),
            label: c.label.clone(),
            help: c.help.clone(),
            reset: options.reset && c.rows.iter().any(|r| resets_with(r.kind, ResetPart::Settings) && r.default.is_some()),
            rows: c.rows.iter().map(|r| build_row(options, r, &config, held)).collect(),
        })
        .collect()
}

/// Writes choice `choice_id` of choice or slider row `row_id` (only its keys change; a slider's
/// choice ids are its positions as plain digits), reads the file back and returns the re-read
/// row; Err unless the read-back shows that choice.
pub fn choose(ctx: &GameContext, held: &SafeModeHold, row_id: &str, choice_id: &str, game_running: bool) -> Result<Row, OptionsError> {
    let options = options_of(ctx)?;
    let row = find_row(options, row_id)?;
    if !picks_a_choice(row.kind) {
        return Err(OptionsError::WrongKind(row_id.to_string()));
    }
    let choices = choices_of(options, row);
    let choice = choices
        .iter()
        .find(|c| c.id == choice_id)
        .ok_or_else(|| OptionsError::UnknownChoice { row: row_id.to_string(), choice: choice_id.to_string() })?;
    if game_running {
        return Err(OptionsError::GameRunning);
    }
    let config = load_config(ctx);
    let shown = build_row(options, row, &config, held);
    check_writable(row, &shown, held)?;
    check_active(&shown)?;
    // Already that choice (read from the file just now): nothing is written, so an equivalent
    // word the player or the game wrote (`yes` for `true`) stays as it is.
    if shown.state == (RowState::Choice { id: choice.id.clone() }) {
        return Ok(shown);
    }
    write(ctx, &config, &choice.set)?;
    let after = build_row(options, row, &load_config(ctx), held);
    if after.state != (RowState::Choice { id: choice.id.clone() }) {
        return Err(not_verified(&after, choice_id));
    }
    Ok(after)
}

/// Cleans `text` with [`clean_text`], writes it to text row `row_id`, reads the file back and
/// returns the re-read row; Err unless the read-back equals the cleaned text. An empty cleaned
/// text is refused ([`OptionsError::EmptyText`]).
pub fn set_text(ctx: &GameContext, held: &SafeModeHold, row_id: &str, text: &str, game_running: bool) -> Result<Row, OptionsError> {
    let options = options_of(ctx)?;
    let row = find_row(options, row_id)?;
    let (RowKind::Text, Some(key)) = (row.kind, &row.key) else { return Err(OptionsError::WrongKind(row_id.to_string())) };
    let Some(rule) = text_rule(row) else {
        return Err(OptionsError::Unreadable { reason: "the manifest's allowed characters for this setting are not valid".into() });
    };
    let cleaned = clean_text(&rule, text);
    if cleaned.is_empty() {
        return Err(OptionsError::EmptyText);
    }
    if game_running {
        return Err(OptionsError::GameRunning);
    }
    let config = load_config(ctx);
    let shown = build_row(options, row, &config, held);
    check_writable(row, &shown, held)?;
    check_active(&shown)?;
    write(ctx, &config, &Values::from([(key.clone(), cleaned.clone())]))?;
    let after = build_row(options, row, &load_config(ctx), held);
    if after.state != (RowState::Text { value: cleaned.clone() }) {
        return Err(not_verified(&after, &cleaned));
    }
    Ok(after)
}

/// What "Reset to defaults" is about: a category's settings, or its controller buttons (they have
/// a page and a reset of their own, so neither changes the other unseen).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetPart {
    Settings,
    Buttons,
}

fn resets_with(kind: RowKind, part: ResetPart) -> bool {
    match part {
        ResetPart::Settings => matches!(kind, RowKind::Choice | RowKind::Slider),
        ResetPart::Buttons => kind == RowKind::Button,
    }
}

/// The rows of `category_id` that "Reset to defaults" would change (rows with a default whose
/// state is not already that choice; unreadable or Safe-Mode-held rows are not included). A row
/// shown "(default)" (its keys missing, so the game uses its own default) is not changed.
/// Empty for the settings when `[options].reset` is off (every button row has a default, so the
/// buttons can always be reset).
pub fn preview_reset(ctx: &GameContext, held: &SafeModeHold, category_id: &str, part: ResetPart) -> Result<Vec<ResetChange>, OptionsError> {
    let options = options_of(ctx)?;
    let category = options
        .categories
        .iter()
        .find(|c| c.id == category_id)
        .ok_or_else(|| OptionsError::UnknownCategory(category_id.to_string()))?;
    if !options.reset && part == ResetPart::Settings {
        return Ok(Vec::new());
    }
    let config = load_config(ctx);
    let mut changes = Vec::new();
    for r in category.rows.iter().filter(|r| resets_with(r.kind, part)) {
        let choices = choices_of(options, r);
        let Some(default) = r.default.as_ref().and_then(|d| choices.iter().find(|c| &c.id == d)) else { continue };
        let row = build_row(options, r, &config, held);
        let already = matches!(&row.state, RowState::Choice { id } | RowState::Default { id } if *id == default.id);
        if row.writable() && !already {
            changes.push(ResetChange { row, to_id: default.id.clone(), to_label: default.label.clone() });
        }
    }
    Ok(changes)
}

/// Writes every [`preview_reset`] row's default choice in one INI write, reads the file back
/// and returns the re-read changed rows; Err unless every one shows its default. Rows without
/// a default are left alone.
pub fn reset_category(
    ctx: &GameContext,
    held: &SafeModeHold,
    category_id: &str,
    part: ResetPart,
    game_running: bool,
) -> Result<Vec<Row>, OptionsError> {
    let options = options_of(ctx)?;
    let changes = preview_reset(ctx, held, category_id, part)?;
    if game_running {
        return Err(OptionsError::GameRunning);
    }
    if changes.is_empty() {
        return Ok(Vec::new());
    }
    let mut values = Values::new();
    for change in &changes {
        let row = find_row(options, &change.row.id)?;
        if let Some(choice) = choices_of(options, row).iter().find(|c| c.id == change.to_id) {
            values.extend(choice.set.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    write(ctx, &load_config(ctx), &values)?;
    let config = load_config(ctx);
    let mut rows = Vec::new();
    for change in &changes {
        let after = build_row(options, find_row(options, &change.row.id)?, &config, held);
        if after.state != (RowState::Choice { id: change.to_id.clone() }) {
            return Err(not_verified(&after, &change.to_id));
        }
        rows.push(after);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SystemDirs;
    use std::path::PathBuf;

    const MANIFEST: &str = r#"
schema = 1
[game]
id = "t"
name = "T"
[launch.windows]
program = ["T.exe"]
[launch.linux]
program = ["t"]
[paths]
config = "{game_dir}/settings.ini"
[[inputs]]
id = "game"
label = "Disc"
kinds = ["file"]
extensions = ["iso"]
[safe_mode]
config = { "display/vsync" = "false" }
[options]
format = "ini"
reset = true

[[options.categories]]
id = "display"
label = "Display"
help = "How the game looks."

[[options.categories.rows]]
id = "frame_rate"
label = "Frame rate limit"
default = "60"
choices = [
  { id = "30", label = "30 (original)", set = { "display/frame_rate_limit" = "30" } },
  { id = "60", label = "60", set = { "display/frame_rate_limit" = "60" } },
]

[[options.categories.rows]]
id = "vsync"
label = "Vertical sync"
restart = true
default = "on"
choices = [
  { id = "off", label = "Off", set = { "display/vsync" = "false" } },
  { id = "on", label = "On", set = { "display/vsync" = "true" } },
]

[[options.categories.rows]]
id = "window"
label = "Window"
choices = [
  { id = "windowed", label = "Windowed", set = { "display/fullscreen" = "false", "display/borderless" = "false" } },
  { id = "borderless", label = "Borderless", set = { "display/fullscreen" = "false", "display/borderless" = "true" } },
  { id = "fullscreen", label = "Fullscreen", set = { "display/fullscreen" = "true", "display/borderless" = "false" } },
]

[[options.categories]]
id = "online"
label = "Online"

[[options.categories.rows]]
id = "online_name"
label = "Online name"
kind = "text"
key = "multiplayer/name"
max_length = 15
allowed = "letters digits space _ - ."
"#;

    struct Setup {
        _dir: tempfile::TempDir,
        ctx: GameContext,
        config: PathBuf,
        hub: PathBuf,
    }

    fn setup_with(manifest: &str) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("recomp-hub.toml"), manifest).unwrap();
        let mut ctx = GameContext::load(&game).unwrap();
        ctx.system = SystemDirs { home: Some(dir.path().join("home")), ..Default::default() };
        let config = ctx.game_dir.join("settings.ini");
        let hub = dir.path().join("hub");
        Setup { _dir: dir, ctx, config, hub }
    }

    fn setup() -> Setup {
        setup_with(MANIFEST)
    }

    fn none() -> SafeModeHold {
        SafeModeHold::default()
    }

    fn row(categories: &[Category], id: &str) -> Row {
        categories.iter().flat_map(|c| &c.rows).find(|r| r.id == id).unwrap().clone()
    }

    fn choice(id: &str) -> RowState {
        RowState::Choice { id: id.to_string() }
    }

    fn values(pairs: &[(&str, &str)]) -> Values {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn name_rule() -> TextRule {
        TextRule::parse("letters digits space _ - .", 15).unwrap()
    }

    #[test]
    fn text_rule_parses_the_fixed_vocabulary() {
        let rule = name_rule();
        assert_eq!(rule, TextRule { max_length: 15, letters: true, digits: true, space: true, punctuation: vec!['_', '-', '.'] });
        assert!(rule.allows('a') && rule.allows('Z') && rule.allows('7') && rule.allows(' ') && rule.allows('.'));
        assert!(!rule.allows('!') && !rule.allows('\t') && !rule.allows('\u{e9}') && !rule.allows('\u{663}'));
        let digits = TextRule::parse("digits", 4).unwrap();
        assert!(digits.allows('1') && !digits.allows('a') && !digits.allows(' '));
        for bad in ["", "letters word", "letters ;", "#", "[", "]", "=", "\"", "\\", "ab", "\u{e9}", "letters \t"] {
            assert_eq!(TextRule::parse(bad, 15), None, "{bad:?}");
        }
        assert_eq!(TextRule::parse("letters", 0), None);
    }

    #[test]
    fn text_is_cleaned_like_the_game() {
        let rule = name_rule();
        // The game's cleanName counts kept characters (leading spaces too), stops at 15, then
        // trims spaces at both ends.
        assert_eq!(clean_text(&rule, "  Ni nja!!_The-Great.One  "), "Ni nja_The-Gr");
        assert_eq!(clean_text(&rule, "Ninja"), "Ninja");
        assert_eq!(clean_text(&rule, "N\u{e9}in\tja\n"), "Ninja");
        assert_eq!(clean_text(&rule, "abcdefghijklmn  xyz"), "abcdefghijklmn");
        assert_eq!(clean_text(&rule, "!!!   "), "");
        let digits = TextRule::parse("digits -", 3).unwrap();
        assert_eq!(clean_text(&digits, "a-1-2-3"), "-1-");
    }

    #[test]
    fn current_choice_compares_exactly_except_boolean_words() {
        let on = values(&[("d/vsync", "true")]);
        let off = values(&[("d/vsync", "false")]);
        let sets = [&off, &on];
        for (text, want) in [
            ("[d]\nvsync = true\n", Some(1)),
            ("[d]\nvsync = yes\n", Some(1)),
            ("[d]\nvsync = 1\n", Some(1)),
            ("[d]\nvsync = on\n", Some(1)),
            ("[d]\nvsync = off\n", Some(0)),
            ("[d]\nvsync = 0\n", Some(0)),
            ("[d]\nvsync = TRUE\n", None),
            ("[d]\nvsync = maybe\n", None),
            ("", None),
        ] {
            assert_eq!(current_choice(text, &sets), Ok(want), "{text:?}");
        }
        // Not every value is a boolean word: compared exactly.
        let zero = values(&[("d/fps", "0")]);
        let thirty = values(&[("d/fps", "30")]);
        assert_eq!(current_choice("[d]\nfps = 0\n", &[&zero, &thirty]), Ok(Some(0)));
        assert_eq!(current_choice("[d]\nfps = false\n", &[&zero, &thirty]), Ok(None));
        assert_eq!(current_choice("[d]\nfps = 030\n", &[&zero, &thirty]), Ok(None));
        // Every key of a set must hold its value.
        let a = values(&[("d/x", "1"), ("d/y", "2")]);
        let b = values(&[("d/x", "1"), ("d/y", "3")]);
        assert_eq!(current_choice("[d]\nx = 1\ny = 3\n", &[&a, &b]), Ok(Some(1)));
        assert_eq!(current_choice("[d]\nx = 1\n", &[&a, &b]), Ok(None));
        // A key the file holds ambiguously is an error, never a guess.
        assert!(current_choice("[d]\nvsync = true\nVSYNC = false\n", &sets).is_err());
        assert!(current_choice("[D]\nvsync = true\n", &sets).is_err());
    }

    #[test]
    fn states_read_choice_default_custom_and_not_set() {
        let s = setup();
        // No settings file yet: defaults are shown, rows without one are "Not set".
        let cats = states(&s.ctx, &none());
        assert_eq!(cats.len(), 2);
        assert_eq!((cats[0].id.as_str(), cats[0].label.as_str(), cats[0].help.as_str(), cats[0].reset), ("display", "Display", "How the game looks.", true));
        assert!(!cats[1].reset, "no row of this category has a default");
        assert_eq!(row(&cats, "frame_rate").state, RowState::Default { id: "60".into() });
        assert_eq!(row(&cats, "window").state, RowState::NotSet);
        assert_eq!(row(&cats, "online_name").state, RowState::NotSet);
        let vsync = row(&cats, "vsync");
        assert!(vsync.restart && vsync.writable() && !vsync.held_by_safe_mode);
        assert_eq!(vsync.choices, vec![ChoiceView { id: "off".into(), label: "Off".into() }, ChoiceView { id: "on".into(), label: "On".into() }]);
        assert_eq!(vsync.default.as_deref(), Some("on"));
        assert_eq!(row(&cats, "online_name").text_rule, Some(name_rule()));

        std::fs::write(&s.config, "[display]\nframe_rate_limit = 30\nvsync = yes\nfullscreen = true\nborderless = true\n[multiplayer]\nname = Kage\x07 \n").unwrap();
        let cats = states(&s.ctx, &none());
        assert_eq!(row(&cats, "frame_rate").state, choice("30"));
        assert_eq!(row(&cats, "vsync").state, choice("on"));
        let custom = [("display/borderless".to_string(), Some("true".to_string())), ("display/fullscreen".to_string(), Some("true".to_string()))];
        assert_eq!(row(&cats, "window").state, RowState::Custom { values: custom.into_iter().collect() });
        assert!(row(&cats, "window").writable(), "a custom value still offers every choice");
        assert_eq!(row(&cats, "online_name").state, RowState::Text { value: "Kage".into() });

        // A key missing from a two-key row: custom with the missing key shown as None.
        std::fs::write(&s.config, "[display]\nfullscreen = true\n").unwrap();
        let cats = states(&s.ctx, &none());
        let custom = [("display/borderless".to_string(), None), ("display/fullscreen".to_string(), Some("true".to_string()))];
        assert_eq!(row(&cats, "window").state, RowState::Custom { values: custom.into_iter().collect() });
    }

    #[test]
    fn ambiguous_or_unreadable_files_offer_no_writes() {
        let s = setup();
        std::fs::write(&s.config, "[display]\nvsync = true\nVsync = false\nframe_rate_limit = 30\n").unwrap();
        let cats = states(&s.ctx, &none());
        let vsync = row(&cats, "vsync");
        assert!(matches!(&vsync.state, RowState::Unreadable { reason } if reason.contains("Vsync")), "{:?}", vsync.state);
        assert!(!vsync.writable());
        // Other keys of the same file are not affected.
        assert_eq!(row(&cats, "frame_rate").state, choice("30"));
        let before = std::fs::read(&s.config).unwrap();
        assert!(matches!(choose(&s.ctx, &none(), "vsync", "on", false), Err(OptionsError::Unreadable { .. })));
        assert_eq!(std::fs::read(&s.config).unwrap(), before);

        // A settings file that is not text: every row is unreadable, nothing is written.
        std::fs::write(&s.config, b"[display]\nvsync = \xff\n").unwrap();
        let cats = states(&s.ctx, &none());
        assert!(cats.iter().flat_map(|c| &c.rows).all(|r| matches!(r.state, RowState::Unreadable { .. }) && !r.writable()));
        assert!(matches!(choose(&s.ctx, &none(), "frame_rate", "30", false), Err(OptionsError::Unreadable { .. })));
        assert!(matches!(set_text(&s.ctx, &none(), "online_name", "Kage", false), Err(OptionsError::Unreadable { .. })));
        assert_eq!(std::fs::read(&s.config).unwrap(), b"[display]\nvsync = \xff\n");
    }

    #[test]
    fn choose_changes_only_the_choice_keys_and_reads_back() {
        let s = setup();
        let text = "; Player settings\r\n[display]\r\nframe_rate_limit = 30 \r\nvsync=false\r\n\r\n[audio]\r\nvolume = 80";
        std::fs::write(&s.config, text).unwrap();
        let row = choose(&s.ctx, &none(), "frame_rate", "60", false).unwrap();
        assert_eq!(row.state, choice("60"));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), text.replace("= 30 ", "= 60 "));
        let row = choose(&s.ctx, &none(), "window", "borderless", false).unwrap();
        assert_eq!(row.state, choice("borderless"));
        let after = std::fs::read_to_string(&s.config).unwrap();
        assert!(after.contains("vsync=false\r\nborderless = true\r\nfullscreen = false\r\n\r\n"), "{after:?}");
        assert!(after.ends_with("[audio]\r\nvolume = 80"), "{after:?}");

        // A missing file is created with a header comment.
        std::fs::remove_file(&s.config).unwrap();
        assert_eq!(choose(&s.ctx, &none(), "vsync", "on", false).unwrap().state, choice("on"));
        let created = std::fs::read_to_string(&s.config).unwrap();
        assert!(created.starts_with("; ") && created.ends_with("[display]\nvsync = true\n"), "{created:?}");
    }

    #[test]
    fn choosing_the_choice_already_set_writes_nothing() {
        // `yes` already reads as the "on" choice (the game reads it as true): picking "on" must
        // not rewrite the player's word, and no backup is made.
        let s = setup();
        let text = "[display]\r\nvsync = yes\r\nframe_rate_limit = 30";
        std::fs::write(&s.config, text).unwrap();
        assert_eq!(choose(&s.ctx, &none(), "vsync", "on", false).unwrap().state, choice("on"));
        assert_eq!(choose(&s.ctx, &none(), "frame_rate", "30", false).unwrap().state, choice("30"));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), text);
        assert!(!s.config.with_file_name("settings.ini.recomp-hub-backup").exists());
    }

    #[test]
    fn choose_refusals_leave_the_file_alone() {
        let s = setup();
        let text = "[display]\nvsync = true\n";
        std::fs::write(&s.config, text).unwrap();
        assert!(matches!(choose(&s.ctx, &none(), "vsync", "off", true), Err(OptionsError::GameRunning)));
        assert!(matches!(choose(&s.ctx, &none(), "nope", "off", false), Err(OptionsError::UnknownRow(_))));
        assert!(matches!(choose(&s.ctx, &none(), "vsync", "maybe", false), Err(OptionsError::UnknownChoice { .. })));
        assert!(matches!(choose(&s.ctx, &none(), "online_name", "x", false), Err(OptionsError::WrongKind(_))));
        assert!(matches!(set_text(&s.ctx, &none(), "vsync", "x", false), Err(OptionsError::WrongKind(_))));
        let held = SafeModeHold { keys: [("display/vsync".to_string(), Some("true".to_string()))].into_iter().collect(), ..Default::default() };
        assert!(matches!(choose(&s.ctx, &held, "vsync", "off", false), Err(OptionsError::HeldBySafeMode { key }) if key == "display/vsync"));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), text);
        assert!(!s.config.with_file_name("settings.ini.recomp-hub-backup").exists());
    }

    #[test]
    fn no_options_section() {
        let manifest = MANIFEST.split("[options]").next().unwrap();
        let s = setup_with(manifest);
        assert!(states(&s.ctx, &none()).is_empty());
        assert!(matches!(choose(&s.ctx, &none(), "vsync", "on", false), Err(OptionsError::NoOptions)));
        assert!(matches!(set_text(&s.ctx, &none(), "online_name", "a", false), Err(OptionsError::NoOptions)));
        assert!(matches!(preview_reset(&s.ctx, &none(), "display", ResetPart::Settings), Err(OptionsError::NoOptions)));
        assert!(matches!(reset_category(&s.ctx, &none(), "display", ResetPart::Settings, false), Err(OptionsError::NoOptions)));
    }

    #[test]
    fn safe_mode_holds_show_the_players_value_and_refuse_writes() {
        let s = setup();
        std::fs::write(&s.config, "[display]\nvsync = true\nframe_rate_limit = 30\n").unwrap();
        assert_eq!(SafeModeHold::load(&s.hub), none());
        // A real Safe Mode run writes vsync = false and keeps the player's `true` to restore.
        crate::safe_mode::apply(&s.ctx, &s.hub).unwrap().unwrap();
        assert_eq!(crate::ini::get(&std::fs::read_to_string(&s.config).unwrap(), "display/vsync").as_deref(), Some("false"));
        let held = SafeModeHold::load(&s.hub);
        assert!(held.holds("display/vsync") && !held.holds("display/frame_rate_limit") && !held.holds("Display/vsync"));
        let cats = states(&s.ctx, &held);
        let vsync = row(&cats, "vsync");
        assert!(vsync.held_by_safe_mode && !vsync.writable());
        assert_eq!(vsync.state, choice("on"), "the player's own value, not the safe-mode one");
        assert!(row(&cats, "frame_rate").writable());
        assert!(matches!(choose(&s.ctx, &held, "vsync", "on", false), Err(OptionsError::HeldBySafeMode { .. })));
        // Held rows are not part of a reset.
        assert!(preview_reset(&s.ctx, &held, "display", ResetPart::Settings).unwrap().iter().all(|c| c.row.id != "vsync"));
        crate::safe_mode::restore(&s.hub).unwrap();
        assert_eq!(SafeModeHold::load(&s.hub), none());

        // A key that was absent before the run is held as None: shown as the default.
        std::fs::write(&s.config, "[display]\nframe_rate_limit = 30\n").unwrap();
        crate::safe_mode::apply(&s.ctx, &s.hub).unwrap().unwrap();
        let held = SafeModeHold::load(&s.hub);
        assert_eq!(held.keys.get("display/vsync"), Some(&None));
        assert_eq!(row(&states(&s.ctx, &held), "vsync").state, RowState::Default { id: "on".into() });

        // A damaged restore file means Safe Mode is active with unknown keys: every key is held
        // (writes refused), and the rows show what the file holds now.
        std::fs::write(&s.config, "[display]\nvsync = true\nframe_rate_limit = 30\n").unwrap();
        std::fs::write(s.hub.join(crate::safe_mode::RESTORE_FILE), "{not json").unwrap();
        let held = SafeModeHold::load(&s.hub);
        assert!(held.unreadable.is_some() && held.holds("display/vsync") && held.holds("display/frame_rate_limit"));
        let cats = states(&s.ctx, &held);
        assert!(row(&cats, "frame_rate").held_by_safe_mode && !row(&cats, "frame_rate").writable());
        assert_eq!(row(&cats, "frame_rate").state, choice("30"));
        assert!(matches!(choose(&s.ctx, &held, "frame_rate", "60", false), Err(OptionsError::HeldBySafeMode { .. })));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[display]\nvsync = true\nframe_rate_limit = 30\n");
    }

    #[test]
    fn text_rows_save_the_cleaned_value() {
        let s = setup();
        std::fs::write(&s.config, "[display]\nvsync = true\n").unwrap();
        let row = set_text(&s.ctx, &none(), "online_name", "  Ni nja!!_The-Great.One  ", false).unwrap();
        assert_eq!(row.state, RowState::Text { value: "Ni nja_The-Gr".into() });
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[display]\nvsync = true\n[multiplayer]\nname = Ni nja_The-Gr\n");
        assert!(matches!(set_text(&s.ctx, &none(), "online_name", " !!! ", false), Err(OptionsError::EmptyText)));
        assert!(matches!(set_text(&s.ctx, &none(), "online_name", "Kage", true), Err(OptionsError::GameRunning)));
        let held = SafeModeHold { keys: [("multiplayer/name".to_string(), None)].into_iter().collect(), ..Default::default() };
        let r = row_of(&s, &held, "online_name");
        assert!(r.held_by_safe_mode && r.state == RowState::NotSet);
        assert!(matches!(set_text(&s.ctx, &held, "online_name", "Kage", false), Err(OptionsError::HeldBySafeMode { .. })));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[display]\nvsync = true\n[multiplayer]\nname = Ni nja_The-Gr\n");
    }

    fn row_of(s: &Setup, held: &SafeModeHold, id: &str) -> Row {
        row(&states(&s.ctx, held), id)
    }

    #[test]
    fn reset_writes_defaults_in_one_write() {
        let s = setup();
        let text = "[display]\nframe_rate_limit = 30\nvsync = 0\nfullscreen = true\nborderless = false\n";
        std::fs::write(&s.config, text).unwrap();
        let preview = preview_reset(&s.ctx, &none(), "display", ResetPart::Settings).unwrap();
        let summary: Vec<_> = preview.iter().map(|c| (c.row.id.as_str(), c.to_id.as_str(), c.to_label.as_str())).collect();
        // The window row has no default and is left alone.
        assert_eq!(summary, [("frame_rate", "60", "60"), ("vsync", "on", "On")]);
        assert_eq!(preview[0].row.state, choice("30"));
        assert!(matches!(reset_category(&s.ctx, &none(), "display", ResetPart::Settings, true), Err(OptionsError::GameRunning)));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), text);
        assert!(matches!(preview_reset(&s.ctx, &none(), "nope", ResetPart::Settings), Err(OptionsError::UnknownCategory(_))));

        let rows = reset_category(&s.ctx, &none(), "display", ResetPart::Settings, false).unwrap();
        let got: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.state.clone())).collect();
        assert_eq!(got, [("frame_rate", choice("60")), ("vsync", choice("on"))]);
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[display]\nframe_rate_limit = 60\nvsync = true\nfullscreen = true\nborderless = false\n");
        // Nothing left to change: no write at all.
        assert!(preview_reset(&s.ctx, &none(), "display", ResetPart::Settings).unwrap().is_empty());
        assert!(reset_category(&s.ctx, &none(), "display", ResetPart::Settings, false).unwrap().is_empty());

        // Rows shown as "(default)" (keys missing) are already at their default.
        std::fs::write(&s.config, "").unwrap();
        assert!(preview_reset(&s.ctx, &none(), "display", ResetPart::Settings).unwrap().is_empty());
    }

    #[test]
    fn reset_is_not_offered_without_options_reset() {
        let s = setup_with(&MANIFEST.replace("reset = true", "reset = false"));
        std::fs::write(&s.config, "[display]\nframe_rate_limit = 30\n").unwrap();
        assert!(states(&s.ctx, &none()).iter().all(|c| !c.reset));
        assert!(preview_reset(&s.ctx, &none(), "display", ResetPart::Settings).unwrap().is_empty());
        assert!(reset_category(&s.ctx, &none(), "display", ResetPart::Settings, false).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[display]\nframe_rate_limit = 30\n");
    }


    const SLIDER: &str = r#"
[[options.categories]]
id = "audio"
label = "Audio"

[[options.categories.rows]]
id = "volume"
label = "Volume"
kind = "slider"
key = "audio/volume"
min = 0
max = 100
step = 5
default = "100"
"#;

    #[test]
    fn slider_rows_offer_their_positions_and_read_back_exactly() {
        let s = setup_with(&format!("{MANIFEST}{SLIDER}"));
        // Missing: the default; positions 0, 5, ... 100.
        let r = row(&states(&s.ctx, &none()), "volume");
        assert_eq!(r.state, RowState::Default { id: "100".into() });
        assert_eq!(r.choices.len(), 21);
        assert_eq!((r.choices[0].id.as_str(), r.choices[20].label.as_str()), ("0", "100"));
        // Written as plain digits, only that key changes, read back.
        std::fs::write(&s.config, "[audio]\nvolume = 80\nother = 1\n").unwrap();
        assert_eq!(row(&states(&s.ctx, &none()), "volume").state, choice("80"));
        assert_eq!(choose(&s.ctx, &none(), "volume", "35", false).unwrap().state, choice("35"));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[audio]\nvolume = 35\nother = 1\n");
        // Only positions can be chosen.
        assert!(matches!(choose(&s.ctx, &none(), "volume", "33", false), Err(OptionsError::UnknownChoice { .. })));
        assert!(matches!(choose(&s.ctx, &none(), "volume", "105", false), Err(OptionsError::UnknownChoice { .. })));
        // A value that is not exactly a position shows as it is and is not changed by reading.
        for odd in ["33", "100.0", "080", "+80", "-0", "loud"] {
            std::fs::write(&s.config, format!("[audio]\nvolume = {odd}\n")).unwrap();
            assert!(matches!(row(&states(&s.ctx, &none()), "volume").state, RowState::Custom { .. }), "{odd}");
        }
        // Text rows cannot be chosen like a slider.
        assert!(matches!(choose(&s.ctx, &none(), "online_name", "1", false), Err(OptionsError::WrongKind(_))));
    }

    #[test]
    fn reset_puts_a_slider_back_to_its_default() {
        let s = setup_with(&format!("{MANIFEST}{SLIDER}"));
        std::fs::write(&s.config, "[audio]\nvolume = 40\n").unwrap();
        assert!(states(&s.ctx, &none()).iter().find(|c| c.id == "audio").unwrap().reset);
        let changes = preview_reset(&s.ctx, &none(), "audio", ResetPart::Settings).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!((changes[0].to_id.as_str(), changes[0].to_label.as_str()), ("100", "100"));
        let rows = reset_category(&s.ctx, &none(), "audio", ResetPart::Settings, false).unwrap();
        assert_eq!(rows[0].state, choice("100"));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[audio]\nvolume = 100\n");
    }

    #[test]
    fn flat_slider_rows_write_flat_keys() {
        let manifest = format!("{MANIFEST}{SLIDER}")
            .replace("config = \"{game_dir}/settings.ini\"", "config = \"{game_dir}/settings.ini\"\nconfig_style = \"flat\"")
            .replace("display/frame_rate_limit", "frame_rate_limit")
            .replace("display/vsync", "vsync")
            .replace("display/fullscreen", "fullscreen")
            .replace("display/borderless", "borderless")
            .replace("multiplayer/name", "name")
            .replace("audio/volume", "audio.volume");
        let s = setup_with(&manifest);
        std::fs::write(&s.config, "# game\naudio.volume=80\n").unwrap();
        assert_eq!(choose(&s.ctx, &none(), "volume", "55", false).unwrap().state, choice("55"));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "# game\naudio.volume=55\n");
        // Spaces a non-trimming reader would keep: shown as unreadable, never written.
        std::fs::write(&s.config, "audio.volume = 80\n").unwrap();
        assert!(matches!(row(&states(&s.ctx, &none()), "volume").state, RowState::Unreadable { .. }));
        assert!(choose(&s.ctx, &none(), "volume", "55", false).is_err());
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "audio.volume = 80\n");
    }

    const WHEN: &str = r#"
[[options.categories]]
id = "extras"
label = "Extras"

[[options.categories.rows]]
id = "tearing"
label = "Tearing fix"
default = "on"
when = { row = "vsync", choices = ["on"] }
choices = [
  { id = "off", label = "Off", set = { "extras/tearing" = "0" } },
  { id = "on", label = "On", set = { "extras/tearing" = "1" } },
]

[[options.categories.rows]]
id = "motto"
label = "Motto"
kind = "text"
key = "extras/motto"
max_length = 15
allowed = "letters"
when = { row = "frame_rate", choices = ["30"] }
"#;

    #[test]
    fn conditional_rows_follow_the_other_row_as_read_from_the_file() {
        let s = setup_with(&format!("{MANIFEST}{WHEN}"));
        let holds = |id: &str| row(&states(&s.ctx, &none()), id).condition.unwrap().holds;
        // Missing keys: the other row's default ("on") counts.
        let r = row(&states(&s.ctx, &none()), "tearing");
        assert_eq!(r.condition, Some(Condition { row_label: "Vertical sync".into(), choice_labels: vec!["On".into()], holds: true }));
        assert!(r.active());
        // The file's value, with the same boolean words as the other row.
        std::fs::write(&s.config, "[display]\nvsync = yes\n").unwrap();
        assert!(holds("tearing"));
        std::fs::write(&s.config, "[display]\nvsync = false\n[extras]\ntearing = 1\n").unwrap();
        assert!(!holds("tearing"));
        // Not holding: shown with its value, and nothing is written.
        let r = row(&states(&s.ctx, &none()), "tearing");
        assert_eq!(r.state, choice("on"));
        assert!(!r.active());
        let refused = choose(&s.ctx, &none(), "tearing", "off", false).unwrap_err();
        assert!(matches!(refused, OptionsError::Inactive { .. }));
        assert_eq!(refused.to_string(), "This setting is used only while \"Vertical sync\" is \"On\".");
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[display]\nvsync = false\n[extras]\ntearing = 1\n");
        // Unclear values do not count as holding.
        for odd in ["maybe", "", "  "] {
            std::fs::write(&s.config, format!("[display]\nvsync = {odd}\n")).unwrap();
            assert!(!holds("tearing"), "{odd:?}");
        }
        std::fs::write(&s.config, "[display]\nvsync = true\nVsync = false\n").unwrap();
        assert!(!holds("tearing"));
        // Changing the other row changes it, read from disk again.
        std::fs::write(&s.config, "[display]\nvsync = false\n").unwrap();
        choose(&s.ctx, &none(), "vsync", "on", false).unwrap();
        assert!(holds("tearing"));
        assert_eq!(choose(&s.ctx, &none(), "tearing", "off", false).unwrap().state, choice("off"));
        // Text rows too (the other row is on its default, 60).
        assert!(!holds("motto"));
        assert!(matches!(set_text(&s.ctx, &none(), "motto", "Hi", false), Err(OptionsError::Inactive { .. })));
        choose(&s.ctx, &none(), "frame_rate", "30", false).unwrap();
        assert_eq!(set_text(&s.ctx, &none(), "motto", "Hi", false).unwrap().state, RowState::Text { value: "Hi".into() });
    }

    const BUTTONS: &str = r#"
[[options.categories.rows]]
id = "jump"
label = "Jump"
kind = "button"
key = "controller/jump"
default = "a"

[[options.categories.rows]]
id = "aim"
label = "Aim"
kind = "button"
key = "controller/aim"
default = "lt"
"#;

    #[test]
    fn button_rows_write_the_games_words_and_have_their_own_reset() {
        let words = "reset = true\nbuttons = { a = \"South\", b = \"East\", lt = \"L2\" }\n";
        let s = setup_with(&format!("{}{BUTTONS}", MANIFEST.replace("reset = true\n", words)));
        // Missing keys: the game's own default. Only the buttons the game knows are offered.
        let r = row(&states(&s.ctx, &none()), "jump");
        assert_eq!(r.state, RowState::Default { id: "a".into() });
        assert_eq!(r.choices.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "b", "lt"]);
        let before = "; mine\n[controller]\njump = South\naim = L2 \n";
        std::fs::write(&s.config, before).unwrap();
        assert_eq!(choose(&s.ctx, &none(), "jump", "b", false).unwrap().state, choice("b"));
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), before.replace("jump = South", "jump = East"));
        assert!(matches!(choose(&s.ctx, &none(), "jump", "x", false), Err(OptionsError::UnknownChoice { .. })));
        assert!(matches!(choose(&s.ctx, &none(), "jump", "a", true), Err(OptionsError::GameRunning)));
        // A word the game's list does not have is shown as it is, never guessed.
        std::fs::write(&s.config, "[controller]\njump = Paddle\naim = East\n").unwrap();
        assert!(matches!(row(&states(&s.ctx, &none()), "jump").state, RowState::Custom { .. }));
        // Each reset changes only its own part.
        let category = s.ctx.manifest.options.as_ref().unwrap().categories.iter().find(|c| c.rows.iter().any(|r| r.id == "jump")).unwrap().id.clone();
        assert!(preview_reset(&s.ctx, &none(), &category, ResetPart::Settings).unwrap().iter().all(|c| c.row.kind != RowKind::Button));
        let rows = reset_category(&s.ctx, &none(), &category, ResetPart::Buttons, false).unwrap();
        assert_eq!(rows.iter().map(|r| (r.id.as_str(), r.state.clone())).collect::<Vec<_>>(), [("jump", choice("a")), ("aim", choice("lt"))]);
        assert_eq!(std::fs::read_to_string(&s.config).unwrap(), "[controller]\njump = South\naim = L2\n");
        assert!(preview_reset(&s.ctx, &none(), &category, ResetPart::Buttons).unwrap().is_empty());
    }
}
