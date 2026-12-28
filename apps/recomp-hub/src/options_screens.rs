//! The launcher's pages of the game's settings and Multiplayer (docs/PHASE4_DESIGN.md "UI").
//!
//! Four screens of the window serve both pages:
//! - [`SCREEN_PAGE`]: a list of rows (one category's rows, or the multiplayer page) with the help of the focused row at the bottom;
//! - [`SCREEN_PICK`]: the list of choices of a row (up/down and confirm; Back cancels);
//! - [`SCREEN_TEXT`]: a text field showing the cleaned value before it is saved;
//! - [`SCREEN_ASK`]: the confirm step of "Reset to defaults".
//!
//! A category's controller buttons have a page of their own ([`SCREEN_CONTROLLER`]), opened from
//! the category: choose a control, then press the button for it.
//!
//! The pages read the game's settings file when shown and after every write (`hub_core::options`
//! and `hub_core::online` read the file back and verify every write). Writes are refused while the
//! game runs (the same blocker as the Mods screen) and for keys a Safe Mode restore holds.

use super::*;
use crate::gamepad::button_label;
use crate::options_view::{self as view, Action, Item};
use hub_core::online::{self, AddressChoice, OnlineState};
use hub_core::options::{self, Category, ResetPart, SafeModeHold};
use hub_manifest::RowKind;
use std::collections::BTreeSet;

pub const SCREEN_PAGE: i32 = 11;
pub const SCREEN_PICK: i32 = 12;
pub const SCREEN_TEXT: i32 = 13;
pub const SCREEN_ASK: i32 = 14;
pub const SCREEN_CONTROLLER: i32 = 20;

/// How long the controller page waits for a button before it stops listening.
const CAPTURE_TIME: Duration = Duration::from_secs(10);

pub(crate) fn panic_text() -> String {
    tr!("Recomp Hub hit an internal error. Details are in recomp-hub.log.")
}

/// What the page screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// A category of the game's settings (its id).
    Category(String),
    /// The controller buttons of a category (its id).
    Controller(String),
    Online,
}

impl View {
    /// What "Reset to defaults" is about on this page.
    fn reset_part(view: &Option<View>) -> ResetPart {
        if matches!(view, Some(View::Controller(_))) { ResetPart::Buttons } else { ResetPart::Settings }
    }
}

/// What the choice list, text field or confirm step changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Choice(String),
    Text(String),
    Network,
    Address,
    Name,
    /// The category, and the list of changes the confirm step showed.
    Reset(String, Vec<(String, String, options::RowState)>),
}

/// What one entry of the choice list writes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pick {
    Choice(String),
    Network(String),
    Address(AddressChoice),
}

/// The pages' state for one session.
#[derive(Default)]
pub struct OptionsUi {
    view: Option<View>,
    edit: Option<Edit>,
    items: Vec<Item>,
    picks: Vec<Pick>,
    /// The row to focus when the page is shown again.
    focus: Option<String>,
    message: String,
    level: i32,
    /// Rows changed in this session (they say "Applies at the next start" when that is so).
    changed: BTreeSet<String>,
    categories: Vec<Category>,
    online: Option<OnlineState>,
    /// The problem reading the multiplayer page, if any.
    online_error: Option<String>,
    /// A Safe Mode restore is pending but its record cannot be read (every key is held).
    hold_unknown: bool,
    /// The controller page's rows, left ones first.
    pad_rows: Vec<view::PadItem>,
    /// The controller page waits for a button for this row.
    capture: Option<String>,
    /// Ends the wait it was started for, not a later one.
    capture_generation: u64,
}

/// Runs a `hub_core` call; an internal error is logged and reported as a message instead of
/// closing the window.
fn guarded<T>(what: &str, f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|_| {
        log(&format!("{what}: internal error"));
        panic_text()
    })
}

impl Session {
    pub fn has_online(&self) -> bool {
        self.ctx.manifest.features.multiplayer && self.ctx.manifest.online.is_some()
    }

    fn held(&self) -> SafeModeHold {
        SafeModeHold::load(&self.hub_game_dir)
    }
}

impl App {
    /// Why nothing can be written now, or None.
    fn options_blocker(&self) -> Option<String> {
        let g = self.game.as_ref()?;
        view::blocker(self.playing(), g.updating(), g.diag.repairing, g.mods.busy.is_some())
    }

    /// One page of the game's settings, from the launcher's menu.
    pub fn open_category(&mut self, id: &str) {
        let Some(g) = &mut self.game else { return };
        g.opts.view = Some(View::Category(id.to_string()));
        g.opts.focus = None;
        g.opts.message.clear();
        self.show_options_page();
    }

    /// The multiplayer page, from the launcher's menu.
    pub fn open_online(&mut self) {
        let Some(g) = &mut self.game else { return };
        if !g.has_online() {
            return;
        }
        g.opts.view = Some(View::Online);
        g.opts.focus = None;
        g.opts.message.clear();
        self.show_options_page();
    }

    /// Reads the page's state from disk again and shows it.
    pub fn show_options_page(&mut self) {
        self.read_options_state();
        if self.controller_view().is_some() {
            self.render_controller();
            return self.show_screen(SCREEN_CONTROLLER);
        }
        self.render_options_page();
        self.show_screen(SCREEN_PAGE);
    }

    fn read_options_state(&mut self) {
        let style = self.pad_style;
        let Some(g) = &mut self.game else { return };
        let held = g.held();
        g.opts.hold_unknown = held.unreadable.is_some();
        match g.opts.view {
            Some(View::Online) => {
                match guarded("online state", || online::state(&g.ctx, &held)) {
                    Ok(Ok(st)) => {
                        g.opts.online = Some(st);
                        g.opts.online_error = None;
                    }
                    Ok(Err(e)) => {
                        log(&format!("online state: {e}"));
                        g.opts.online = None;
                        g.opts.online_error = Some(tr!("The multiplayer settings could not be read: {error}", error = e));
                    }
                    Err(e) => {
                        g.opts.online = None;
                        g.opts.online_error = Some(e);
                    }
                }
            }
            Some(_) => {
                match guarded("options state", || options::states(&g.ctx, &held)) {
                    Ok(mut categories) => {
                        categories.iter_mut().flat_map(|c| &mut c.rows).for_each(|r| view::name_buttons(r, style));
                        g.opts.categories = categories;
                    }
                    Err(e) => {
                        // Never show the rows of an earlier read as the file's state.
                        g.opts.categories.clear();
                        g.opts.message = e;
                        g.opts.level = view::LEVEL_PROBLEM;
                    }
                }
            }
            None => {}
        }
    }

    pub fn render_options_page(&mut self) {
        let blocker = self.options_blocker();
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        // The preset the settings file matches now, if any.
        let preset = g.has_presets().then(|| {
            let current = current_preset(g).ok().flatten();
            current.and_then(|i| g.ctx.manifest.graphics.as_ref()?.presets.get(i)).map(|p| p.label.clone())
        });
        let o = &mut g.opts;
        let blocked = blocker.is_some();
        let (title, text, items) = match &o.view {
            Some(View::Category(id)) => match o.categories.iter().find(|c| &c.id == id) {
                Some(c) => {
                    let mut items = view::category_items(c, blocked, &o.changed, o.hold_unknown);
                    if let Some(preset) = preset.filter(|_| id == GRAPHICS_CATEGORY) {
                        items.insert(0, view::preset_item(preset, blocked));
                    }
                    (c.label.clone(), c.help.clone(), items)
                }
                None => (tr!("Game Settings"), String::new(), vec![]),
            },
            Some(View::Online) => match &o.online {
                Some(st) => (crate::game_label(&st.label), st.description.clone(), view::online_items(st, blocked, &o.changed, o.hold_unknown)),
                None => (
                    crate::game_label(g.ctx.manifest.online.as_ref().map(|x| x.label.as_str()).unwrap_or_default()),
                    o.online_error.clone().unwrap_or_default(),
                    vec![],
                ),
            },
            Some(View::Controller(_)) | None => return,
        };
        let focus = view::focus_index(&items, o.focus.as_deref());
        let rows: Vec<PageRow> = items
            .iter()
            .enumerate()
            .map(|(i, it)| PageRow {
                style: it.style,
                title: s(&it.title),
                hint: s(&it.hint),
                value: s(&it.value),
                note: s(&it.note),
                level: it.level,
                help: s(&it.help),
                enabled: it.enabled && it.action.is_some(),
                focus: focus == Some(i),
            })
            .collect();
        o.items = items;
        // The rows that are created next set the help of the one that takes the focus.
        ui.set_page_help(s(""));
        ui.set_page_title(s(title));
        ui.set_page_text(s(text));
        ui.set_page_blocked(s(blocker.unwrap_or_default()));
        ui.set_page_message(s(&o.message));
        ui.set_page_message_level(o.level);
        ui.set_page_has_focus(focus.is_some());
        ui.set_page_rows(model(rows));
    }

    /// A button of the page.
    pub fn options_page_action(&mut self, index: usize) {
        let Some(g) = &mut self.game else { return };
        let Some(item) = g.opts.items.get(index).cloned() else { return };
        // A row that offers no change (cannot be read safely, held by Safe Mode, blocked) does
        // nothing, even if a press reaches it.
        if !item.focusable() {
            return;
        }
        let Some(action) = item.action.clone() else { return };
        g.opts.focus = Some(item.key.clone());
        match action {
            Action::Presets => {
                self.presets_from_page = true;
                self.open_graphics();
            }
            Action::Url(url) => self.open_url(&url),
            Action::Controller(category) => {
                g.opts.view = Some(View::Controller(category));
                g.opts.focus = None;
                g.opts.message.clear();
                self.show_options_page();
            }
            Action::Choice(row) => {
                if let Some(why) = self.options_blocker() {
                    return self.toast(why);
                }
                self.open_choice_list(Edit::Choice(row));
            }
            Action::Network => {
                if let Some(why) = self.options_blocker() {
                    return self.toast(why);
                }
                self.open_choice_list(Edit::Network);
            }
            Action::Address => {
                if let Some(why) = self.options_blocker() {
                    return self.toast(why);
                }
                self.open_choice_list(Edit::Address);
            }
            Action::Text(row) => {
                if let Some(why) = self.options_blocker() {
                    return self.toast(why);
                }
                self.open_text(Edit::Text(row));
            }
            Action::Name => {
                if let Some(why) = self.options_blocker() {
                    return self.toast(why);
                }
                self.open_text(Edit::Name);
            }
            Action::Reset(category) => {
                if let Some(why) = self.options_blocker() {
                    return self.toast(why);
                }
                self.ask_reset(category);
            }
            Action::Enabled(on) => self.write_online(KeyWrite::Enabled(on)),
            Action::Extra(index, on) => self.write_online(KeyWrite::Extra(index, on)),
        }
    }

    fn open_choice_list(&mut self, edit: Edit) {
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let o = &mut g.opts;
        let (title, text, entries, selected, picks): (String, String, Vec<(String, String)>, i32, Vec<Pick>) = match &edit {
            Edit::Choice(id) => {
                let Some(row) = o.categories.iter().flat_map(|c| &c.rows).find(|r| &r.id == id) else { return };
                let (entries, selected) = view::row_choices(row);
                (row.label.clone(), row.help.clone(), entries, selected, row.choices.iter().map(|c| Pick::Choice(c.id.clone())).collect())
            }
            Edit::Network => {
                let Some(n) = o.online.as_ref().and_then(|st| st.network.as_ref()) else { return };
                let selected = match &n.state {
                    options::RowState::Choice { id } | options::RowState::Default { id } => {
                        n.choices.iter().position(|c| &c.id == id).map(|i| i as i32).unwrap_or(-1)
                    }
                    _ => -1,
                };
                (
                    tr!("How players connect"),
                    tr!("How players find each other. Recomp Hub only writes your choice into the game's settings: it opens no ports and sends nothing."),
                    n.choices.iter().map(|c| (c.label.clone(), c.help.clone())).collect(),
                    selected,
                    n.choices.iter().map(|c| Pick::Network(c.id.clone())).collect(),
                )
            }
            Edit::Address => {
                let Some(a) = o.online.as_ref().and_then(|st| st.address.as_ref()) else { return };
                let (entries, selected) = view::address_entries(a);
                (
                    tr!("This PC's address"),
                    tr!("The game uses this address for LAN or VPN play. Automatic is right for most players."),
                    entries.iter().map(|e| (e.label.clone(), e.hint.clone())).collect(),
                    selected,
                    entries.into_iter().map(|e| Pick::Address(e.choice)).collect(),
                )
            }
            _ => return,
        };
        o.picks = picks;
        o.edit = Some(edit);
        ui.set_pick_title(s(title));
        ui.set_pick_text(s(text));
        ui.set_pick_items(model(entries.into_iter().map(|(label, description)| ChoiceItem { label: s(label), description: s(description) }).collect()));
        ui.set_pick_selected(selected);
        self.show_screen(SCREEN_PICK);
    }

    /// An entry of the choice list was chosen: writes it, then shows the page read again.
    pub fn options_pick(&mut self, index: usize) {
        let Some(g) = &mut self.game else { return };
        let Some(pick) = g.opts.picks.get(index).cloned() else { return };
        let Some(edit) = g.opts.edit.take() else { return };
        // The choice that is already set: nothing to write.
        if self.ui().get_pick_selected() == index as i32 {
            return self.show_options_page();
        }
        match (edit, pick) {
            (Edit::Choice(row), Pick::Choice(choice)) => self.write_option(OptionWrite::Choice(row, choice)),
            (Edit::Network, Pick::Network(id)) => self.write_online(KeyWrite::Network(id)),
            (Edit::Address, Pick::Address(choice)) => self.write_online(KeyWrite::Address(choice)),
            _ => self.show_options_page(),
        }
    }

    fn open_text(&mut self, edit: Edit) {
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let o = &g.opts;
        let (title, help, rule, current) = match &edit {
            Edit::Text(id) => {
                let Some(row) = o.categories.iter().flat_map(|c| &c.rows).find(|r| &r.id == id) else { return };
                let Some(rule) = row.text_rule.clone() else { return };
                (row.label.clone(), row.help.clone(), rule, view::current_text(&row.state))
            }
            Edit::Name => {
                let Some(name) = o.online.as_ref().and_then(|st| st.name.as_ref()) else { return };
                (tr!("Online name"), tr!("The name other players see."), name.rule.clone(), view::current_text(&name.state))
            }
            _ => return,
        };
        g.opts.edit = Some(edit);
        ui.set_text_title(s(title));
        ui.set_text_help(s(help));
        ui.set_text_rule(s(view::rule_text(&rule)));
        ui.set_text_value(s(&current));
        ui.set_kb_open(false);
        self.show_screen(SCREEN_TEXT);
        self.options_text_edited(&current);
    }

    /// The rule of the text being edited.
    pub(crate) fn text_rule(&self) -> Option<options::TextRule> {
        let g = self.game.as_ref()?;
        let o = &g.opts;
        match o.edit.as_ref()? {
            Edit::Text(id) => o.categories.iter().flat_map(|c| &c.rows).find(|r| &r.id == id)?.text_rule.clone(),
            Edit::Name => Some(o.online.as_ref()?.name.as_ref()?.rule.clone()),
            _ => None,
        }
    }

    /// The text field changed: shows what would be saved (cleaned like the game cleans it).
    pub fn options_text_edited(&mut self, typed: &str) {
        let Some(rule) = self.text_rule() else { return };
        let ui = self.ui();
        let (preview, level, can_save) = match guarded("clean text", || options::clean_text(&rule, typed)) {
            Ok(cleaned) => view::text_preview(typed, &cleaned),
            Err(e) => (e, view::LEVEL_PROBLEM, false),
        };
        ui.set_text_preview(s(preview));
        ui.set_text_preview_level(level);
        ui.set_text_can_save(can_save);
    }

    /// Save: writes the cleaned text (`hub_core` cleans it the same way and verifies it).
    pub fn options_text_save(&mut self, typed: &str) {
        if !self.ui().get_text_can_save() {
            return;
        }
        let rule = self.text_rule();
        let Some(g) = &mut self.game else { return };
        // The file already holds that text: nothing to write.
        let current = match g.opts.edit.as_ref() {
            Some(Edit::Text(id)) => g.opts.categories.iter().flat_map(|c| &c.rows).find(|r| &r.id == id).map(|r| r.state.clone()),
            Some(Edit::Name) => g.opts.online.as_ref().and_then(|st| st.name.as_ref()).map(|n| n.state.clone()),
            _ => None,
        };
        if let (Some(rule), Some(current)) = (rule, current)
            && guarded("clean text", || view::text_unchanged(&current, &options::clean_text(&rule, typed))).unwrap_or(false)
        {
            g.opts.edit = None;
            return self.show_options_page();
        }
        match g.opts.edit.take() {
            Some(Edit::Text(row)) => self.write_option(OptionWrite::Text(row, typed.to_string())),
            Some(Edit::Name) => self.write_online(KeyWrite::Name(typed.to_string())),
            _ => self.show_options_page(),
        }
    }

    /// The rows "Reset to defaults" would change now, read from the file; a problem is shown as
    /// a toast and the page is shown read again.
    fn read_reset(&mut self, category: &str) -> Option<Vec<options::ResetChange>> {
        let style = self.pad_style;
        let g = self.game.as_mut()?;
        let held = g.held();
        let result = guarded("reset preview", || options::preview_reset(&g.ctx, &held, category, View::reset_part(&g.opts.view)));
        let message = match result {
            Ok(Ok(mut changes)) if !changes.is_empty() => {
                for c in &mut changes {
                    view::name_buttons(&mut c.row, style);
                    if c.row.kind == RowKind::Button {
                        c.to_label = button_label(style, &c.to_id);
                    }
                }
                return Some(changes);
            }
            Ok(Ok(_)) => tr!("Every setting of this page that has a default already has it. Nothing to change."),
            Ok(Err(e)) => tr!("The settings could not be read: {error}", error = e),
            Err(e) => e,
        };
        self.toast(&message);
        self.show_options_page();
        None
    }

    fn ask_reset(&mut self, category: String) {
        let Some(changes) = self.read_reset(&category) else { return };
        self.show_reset_confirm(category, &changes);
    }

    fn show_reset_confirm(&mut self, category: String, changes: &[options::ResetChange]) {
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let label = match &g.opts.view {
            Some(View::Controller(_)) => tr!("Controller buttons"),
            _ => g.opts.categories.iter().find(|c| c.id == category).map(|c| c.label.clone()).unwrap_or_default(),
        };
        g.opts.edit = Some(Edit::Reset(category, view::reset_ids(changes)));
        ui.set_ask_title(s(tr!("Reset {page} to defaults?", page = label)));
        ui.set_ask_text(s(view::reset_text(changes)));
        ui.set_ask_label(s(tr!("Reset")));
        self.show_screen(SCREEN_ASK);
    }

    /// The confirm step's answer. The list is read again first: when the settings file changed
    /// since it was shown, the new list is shown to confirm instead of writing rows the player
    /// did not see.
    pub fn options_ask_answer(&mut self, yes: bool) {
        let Some(g) = &mut self.game else { return };
        let edit = g.opts.edit.take();
        match edit {
            Some(Edit::Reset(category, confirmed)) if yes => {
                if let Some(why) = self.options_blocker() {
                    self.toast(why);
                    return self.show_options_page();
                }
                let Some(changes) = self.read_reset(&category) else { return };
                if view::same_reset(&confirmed, &changes) {
                    self.write_option(OptionWrite::Reset(category));
                } else {
                    self.toast(tr!("The game's settings changed since this list was shown. Check the new list."));
                    self.show_reset_confirm(category, &changes);
                }
            }
            _ => self.show_options_page(),
        }
    }

    /// Back on any of the four screens.
    pub fn options_back(&mut self) {
        let screen = self.ui().get_screen();
        let Some(g) = &mut self.game else { return };
        if screen == SCREEN_CONTROLLER {
            if g.opts.capture.is_some() {
                return self.stop_capture();
            }
            // Back to the category it was opened from.
            if let Some(View::Controller(category)) = g.opts.view.take() {
                g.opts.view = Some(View::Category(category));
            }
            g.opts.focus = Some(view::KEY_CONTROLLER.into());
            g.opts.message.clear();
            return self.show_options_page();
        }
        if screen != SCREEN_PAGE {
            // Cancel the choice list, text field or confirm step: nothing was written.
            g.opts.edit = None;
            return self.show_options_page();
        }
        g.opts.view = None;
        self.go_home();
    }

    /// The game ended (or another blocker went away) while a page is shown: read it again.
    pub fn options_refresh_if_shown(&mut self) {
        match self.ui().get_screen() {
            SCREEN_PAGE => {
                self.read_options_state();
                self.render_options_page();
            }
            SCREEN_CONTROLLER => {
                self.keep_pad_focus();
                self.read_options_state();
                self.render_controller();
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------ controller page

    /// The category whose controller buttons are shown.
    fn controller_view(&self) -> Option<&str> {
        match self.game.as_ref()?.opts.view.as_ref()? {
            View::Controller(category) => Some(category),
            _ => None,
        }
    }

    fn render_controller(&mut self) {
        let blocker = self.options_blocker();
        let connected = !self.pad_names.is_empty();
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let o = &mut g.opts;
        // The rows are made again: a wait for a button ends with them.
        o.capture = None;
        let Some(View::Controller(id)) = &o.view else { return };
        let category = o.categories.iter().find(|c| &c.id == id);
        let (left, right) = category.map(|c| view::pad_items(c, blocker.is_some(), o.hold_unknown)).unwrap_or_default();
        let shared = category.map(view::shared_buttons).unwrap_or_default();
        let split = left.len();
        let rows: Vec<PadRow> = left
            .iter()
            .chain(&right)
            .enumerate()
            .map(|(i, it)| PadRow {
                index: i as i32,
                label: s(&it.label),
                value: s(&it.value),
                help: s(&it.help),
                button: it.button.map_or(-1, |b| b as i32),
                enabled: it.enabled,
            })
            .collect();
        o.pad_rows = left.into_iter().chain(right).collect();
        // Reset comes after the rows, then Back.
        let n = o.pad_rows.len();
        let focus = match o.focus.as_deref() {
            Some("reset") if o.pad_rows.iter().any(|r| r.enabled) => n,
            wanted => (o.pad_rows.iter().position(|r| r.enabled && wanted == Some(view::row_key(&r.id).as_str())))
                .or_else(|| o.pad_rows.iter().position(|r| r.enabled))
                .unwrap_or(n + 1),
        };
        ui.set_pad_capture(-1);
        ui.set_pad_text(s(match blocker {
            Some(why) => why,
            None if connected => tr!("Choose an action, then press the button for it on your controller."),
            None => tr!("Choose an action, then pick its button from the list. With a controller connected, you press the button instead."),
        }));
        ui.set_pad_can_reset(o.pad_rows.iter().any(|r| r.enabled));
        ui.set_pad_message(s(&o.message));
        ui.set_pad_message_level(o.level);
        ui.set_pad_shared(s(shared));
        ui.set_pad_focus(focus as i32);
        ui.set_pad_left(model(rows[..split].to_vec()));
        ui.set_pad_right(model(rows[split..].to_vec()));
    }

    /// Remembers the focused row, for when the rows are made again.
    fn keep_pad_focus(&mut self) {
        let at = self.ui().get_pad_focus();
        let Some(g) = &mut self.game else { return };
        let rows = &g.opts.pad_rows;
        g.opts.focus = match rows.get(at.max(0) as usize) {
            Some(row) => Some(view::row_key(&row.id)),
            None => Some("reset".into()),
        };
    }

    /// A control was chosen: wait for the button to press, or offer the list of buttons when no
    /// controller is connected.
    pub fn pad_row_action(&mut self, index: usize) {
        if let Some(why) = self.options_blocker() {
            return self.toast(why);
        }
        let connected = !self.pad_names.is_empty();
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let Some(row) = g.opts.pad_rows.get(index).filter(|r| r.enabled).cloned() else { return };
        g.opts.focus = Some(view::row_key(&row.id));
        if !connected {
            return self.open_choice_list(Edit::Choice(row.id));
        }
        g.opts.message.clear();
        g.opts.capture = Some(row.id);
        g.opts.capture_generation += 1;
        let generation = g.opts.capture_generation;
        ui.set_pad_message(s(""));
        ui.set_pad_capture(index as i32);
        slint::Timer::single_shot(CAPTURE_TIME, move || {
            with_app(|app| {
                if app.game.as_ref().is_some_and(|g| g.opts.capture.is_some() && g.opts.capture_generation == generation) {
                    app.stop_capture();
                }
            });
        });
    }

    pub fn stop_capture(&mut self) {
        if let Some(g) = &mut self.game {
            g.opts.capture = None;
        }
        self.ui().set_pad_capture(-1);
    }

    pub fn capturing(&self) -> bool {
        self.ui().get_screen() == SCREEN_CONTROLLER && self.game.as_ref().is_some_and(|g| g.opts.capture.is_some())
    }

    /// A controller button was pressed. True: the controller page was waiting for it, so it does
    /// nothing else. `None` is a button no control can be on (the guide button).
    pub fn capture_press(&mut self, button: Option<&'static str>) -> bool {
        if !self.capturing() {
            return false;
        }
        let Some(button) = button else { return true };
        let Some(g) = &mut self.game else { return true };
        let Some(id) = g.opts.capture.clone() else { return true };
        let Some(row) = g.opts.categories.iter().flat_map(|c| &c.rows).find(|r| r.id == id) else { return true };
        if !row.choices.iter().any(|c| c.id == button) {
            // The game has no word for this button: keep waiting for another one.
            self.toast(tr!("The game does not use this button. Press another one."));
            return true;
        }
        self.stop_capture();
        self.write_option(OptionWrite::Choice(id, button.to_string()));
        true
    }

    /// "Reset controller to defaults" (the list of changes is shown first).
    pub fn pad_reset(&mut self) {
        if let Some(why) = self.options_blocker() {
            return self.toast(why);
        }
        let Some(category) = self.controller_view().map(str::to_string) else { return };
        if let Some(g) = &mut self.game {
            g.opts.focus = Some("reset".into());
        }
        self.ask_reset(category);
    }

    fn finish_write(&mut self, result: Result<(String, String), String>) {
        let Some(g) = &mut self.game else { return };
        match result {
            Ok((message, key)) => {
                log(&format!("settings: {message}"));
                g.opts.changed.insert(key);
                g.opts.message = message;
                g.opts.level = view::LEVEL_OK;
            }
            Err(detail) => {
                log(&format!("settings: write failed: {detail}"));
                // A translated lead, then the detail (English when it comes from hub_core).
                let message = tr!("The setting could not be changed: {error}", error = detail);
                g.opts.message = message.clone();
                g.opts.level = view::LEVEL_PROBLEM;
                self.toast(&message);
            }
        }
        // Read again from disk: the page shows what the file holds now.
        self.show_options_page();
    }

    fn write_option(&mut self, write: OptionWrite) {
        if let Some(why) = self.options_blocker() {
            self.toast(why);
            return self.show_options_page();
        }
        let running = self.playing();
        let style = self.pad_style;
        let Some(g) = &mut self.game else { return };
        let held = g.held();
        let part = View::reset_part(&g.opts.view);
        let ctx = &g.ctx;
        let result = match write {
            OptionWrite::Choice(row, choice) => {
                g.opts.focus = Some(view::row_key(&row));
                guarded("choose", || options::choose(ctx, &held, &row, &choice, running))
                    .and_then(|r| r.map_err(|e| e.to_string()))
                    .map(|mut r| {
                        view::name_buttons(&mut r, style);
                        (view::row_done_text(&r), view::row_key(&r.id))
                    })
            }
            OptionWrite::Text(row, text) => {
                g.opts.focus = Some(view::row_key(&row));
                guarded("set text", || options::set_text(ctx, &held, &row, &text, running))
                    .and_then(|r| r.map_err(|e| e.to_string()))
                    .map(|r| (view::row_done_text(&r), view::row_key(&r.id)))
            }
            OptionWrite::Reset(category) => {
                g.opts.focus = Some("reset".into());
                guarded("reset", || options::reset_category(ctx, &held, &category, part, running)).and_then(|r| r.map_err(|e| e.to_string())).map(
                    |rows| {
                        for r in &rows {
                            g.opts.changed.insert(view::row_key(&r.id));
                        }
                        (view::reset_done_text(&rows), "reset".to_string())
                    },
                )
            }
        };
        self.finish_write(result);
    }

    fn write_online(&mut self, write: KeyWrite) {
        if let Some(why) = self.options_blocker() {
            self.toast(why);
            return self.show_options_page();
        }
        let running = self.playing();
        let Some(g) = &mut self.game else { return };
        let held = g.held();
        let ctx = &g.ctx;
        let key = match &write {
            KeyWrite::Enabled(_) => view::KEY_ENABLED.to_string(),
            KeyWrite::Network(_) => view::KEY_NETWORK.to_string(),
            KeyWrite::Address(_) => view::KEY_ADDRESS.to_string(),
            KeyWrite::Name(_) => view::KEY_NAME.to_string(),
            KeyWrite::Extra(i, _) => view::extra_key(*i),
        };
        g.opts.focus = Some(key.clone());
        let result = guarded("online write", || match &write {
            KeyWrite::Enabled(on) => online::set_enabled(ctx, &held, *on, running),
            KeyWrite::Network(id) => online::set_network(ctx, &held, id, running),
            KeyWrite::Address(choice) => online::set_address(ctx, &held, *choice, running),
            KeyWrite::Name(text) => online::set_name(ctx, &held, text, running),
            KeyWrite::Extra(i, on) => online::set_extra(ctx, &held, *i, *on, running),
        })
        .and_then(|r| r.map_err(|e| e.to_string()))
        .map(|st| {
            // Said from the state read back after the write.
            let (what, value) = match &write {
                KeyWrite::Enabled(_) => (st.enabled.label.clone(), view::switch_value(&st.enabled.state)),
                KeyWrite::Network(_) => (tr!("How players connect"), st.network.as_ref().map(view::network_value).unwrap_or_default()),
                KeyWrite::Address(_) => (tr!("This PC's address"), st.address.as_ref().map(view::address_value).unwrap_or_default()),
                KeyWrite::Name(_) => (tr!("Your online name"), st.name.as_ref().map(|n| view::current_text(&n.state)).unwrap_or_default()),
                KeyWrite::Extra(i, _) => match st.extras.iter().find(|e| e.index == *i) {
                    Some(e) => (e.switch.label.clone(), view::switch_value(&e.switch.state)),
                    None => (tr!("The setting"), String::new()),
                },
            };
            (view::online_done_text(&what, &value, st.restart), key)
        });
        self.finish_write(result);
    }
}

enum OptionWrite {
    Choice(String, String),
    Text(String, String),
    Reset(String),
}

enum KeyWrite {
    Enabled(bool),
    Network(String),
    Address(AddressChoice),
    Name(String),
    Extra(usize, bool),
}
