//! Pure logic behind the window (docs/PHASE5_DESIGN.md sections 2, 4, 5 and 6): contrast and the
//! palette, interface size and breakpoints, the on-screen keyboard, focus restoration, support
//! links and the About screen. Nothing here touches Slint, so all of it is unit-tested.

use hub_core::options::TextRule;
use hub_i18n::tr;
use std::path::{Path, PathBuf};

// --------------------------------------------------------------------------- window place

/// Where a new window goes so that all of it is inside the screen's free area: `(x, y, width,
/// height)`, or `None` when it already fits. `window` and `area` are (left, top, width, height) in
/// physical pixels, `window` with its frame. A window that starts on another screen stays there.
pub fn fit_window(window: (i32, i32, i32, i32), area: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (x, y, w, h) = window;
    let (ax, ay, aw, ah) = area;
    if x < ax || y < ay || x >= ax + aw || y >= ay + ah {
        return None;
    }
    let (w2, h2) = (w.min(aw), h.min(ah));
    let placed = (x.min(ax + aw - w2), y.min(ay + ah - h2), w2, h2);
    (placed != window).then_some(placed)
}

// ------------------------------------------------------------------------------- contrast

/// An opaque sRGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    #[cfg(test)]
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

/// WCAG 2 relative luminance.
pub fn luminance(c: Rgb) -> f64 {
    let channel = |v: u8| {
        let c = v as f64 / 255.0;
        if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(c.0) + 0.7152 * channel(c.1) + 0.0722 * channel(c.2)
}

/// WCAG 2 contrast ratio (1 to 21).
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// `a` moved towards `b` by `t` (0..1).
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let f = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round().clamp(0.0, 255.0) as u8;
    Rgb(f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

/// Slint's `color.brighter(factor)`: the HSV value multiplied by `1 + factor`, which with hue and
/// saturation kept scales every channel by `1 + factor` (each capped at 255 on conversion).
#[cfg(test)]
pub fn brighter(c: Rgb, factor: f64) -> Rgb {
    scale_rgb(c, 1.0 + factor)
}

fn scale_rgb(c: Rgb, k: f64) -> Rgb {
    let f = |v: u8| (v as f64 * k).round().clamp(0.0, 255.0) as u8;
    Rgb(f(c.0), f(c.1), f(c.2))
}

/// Text on everything (WCAG AA for normal text).
pub const TEXT_CONTRAST: f64 = 4.5;
/// The accent against the background (design: 3:1). The accent is also the color of values on
/// buttons (text), so it is kept at [`TEXT_CONTRAST`] against every surface.
#[cfg(test)]
pub const ACCENT_CONTRAST: f64 = 3.0;

const LIGHT_TEXT: Rgb = Rgb(0xF3, 0xF5, 0xF8);
const DARK_TEXT: Rgb = Rgb(0x10, 0x14, 0x1C);
pub const DEFAULT_PRIMARY: Rgb = Rgb(0x2B, 0x3A, 0x55);
pub const DEFAULT_ACCENT: Rgb = Rgb(0x7F, 0xB2, 0xFF);
const OK: Rgb = Rgb(0x5B, 0xD4, 0x9A);
const WARN: Rgb = Rgb(0xF2, 0xC1, 0x4E);
const DANGER: Rgb = Rgb(0xFF, 0x8A, 0x80);

/// The colors of `Theme` (ui/theme.slint).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg: Rgb,
    pub surface: Rgb,
    pub surface_2: Rgb,
    pub primary: Rgb,
    pub accent: Rgb,
    pub on_accent: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub ok: Rgb,
    pub warn: Rgb,
    pub danger: Rgb,
    pub focus: Rgb,
    /// A focused HubButton's background (the default theme: `surface-2.brighter(0.35)`).
    pub focus_surface: Rgb,
    /// A focused primary HubButton's background (the default theme: `accent.brighter(0.12)`).
    pub accent_focus: Rgb,
    /// The file browser's selected row (the default theme: accent at 28% over the list).
    pub selected: Rgb,
}

/// The surfaces the components derive from the base colors, made from `p`'s base colors and
/// pulled back towards their base until the text drawn on them stays readable (a lighter
/// focused button can lose contrast with light text on a saturated or mid-tone theme).
fn with_derived(mut p: Palette) -> Palette {
    let until_readable = |start: Rgb, base: Rgb, fgs: &[Rgb]| -> Rgb {
        (0..=10)
            .map(|step| mix(start, base, step as f64 / 10.0))
            .find(|c| fgs.iter().all(|fg| contrast(*fg, *c) >= TEXT_CONTRAST))
            .unwrap_or(base)
    };
    p.focus_surface = until_readable(scale_rgb(p.surface_2, 1.35), p.surface_2, &[p.text, p.accent, p.muted]);
    p.accent_focus = until_readable(scale_rgb(p.accent, 1.12), p.accent, &[p.on_accent]);
    // The list is the background at 65% over a card.
    let list = mix(p.surface, p.bg, 0.65);
    p.selected = until_readable(mix(list, p.accent, 0.28), list, &[p.text, p.muted]);
    p
}

impl Palette {
    /// The surfaces text is drawn on: the background, cards, buttons, and the tinted status
    /// pills (a tone at 18% over the background).
    pub fn surfaces(&self) -> Vec<Rgb> {
        let mut list = vec![self.bg, self.surface, self.surface_2];
        list.extend([self.ok, self.warn, self.danger, self.accent].map(|tone| mix(self.bg, tone, 0.18)));
        list
    }
}

/// The contrast rules, checked by the unit tests for the default, high-contrast and corrected
/// manifest palettes.
#[cfg(test)]
impl Palette {
    /// The surfaces colored text (values, notes) is drawn on.
    fn panels(&self) -> [Rgb; 3] {
        [self.bg, self.surface, self.surface_2]
    }

    /// Every pair that must meet a contrast rule: (name, foreground, background, minimum).
    pub fn checks(&self) -> Vec<(String, Rgb, Rgb, f64)> {
        let mut out = Vec::new();
        for (i, surface) in self.surfaces().into_iter().enumerate() {
            out.push((format!("text on surface {i}"), self.text, surface, TEXT_CONTRAST));
        }
        for (i, panel) in self.panels().into_iter().enumerate() {
            for (name, color) in [("muted", self.muted), ("accent", self.accent), ("ok", self.ok), ("warn", self.warn), ("danger", self.danger)] {
                out.push((format!("{name} on panel {i}"), color, panel, TEXT_CONTRAST));
            }
            out.push((format!("focus ring on panel {i}"), self.focus, panel, ACCENT_CONTRAST));
        }
        out.push(("accent on background".into(), self.accent, self.bg, ACCENT_CONTRAST));
        out.push(("on-accent on accent".into(), self.on_accent, self.accent, TEXT_CONTRAST));
        // Prompt glyphs: background-colored letters on a text-colored disc.
        out.push(("glyph letters".into(), self.bg, self.text, TEXT_CONTRAST));
        // The surfaces derived for components (with_derived):
        // a focused HubButton with its label, value and hint;
        for (name, color) in [("text", self.text), ("accent", self.accent), ("muted", self.muted)] {
            out.push((format!("{name} on a focused button"), color, self.focus_surface, TEXT_CONTRAST));
        }
        // a focused primary button with its on-accent label and hint;
        out.push(("on-accent on a focused primary button".into(), self.on_accent, self.accent_focus, TEXT_CONTRAST));
        // the setup step numbers (background-colored on ok when done, on accent when current);
        out.push(("step number on ok".into(), self.bg, self.ok, TEXT_CONTRAST));
        out.push(("step number on accent".into(), self.bg, self.accent, TEXT_CONTRAST));
        // the file browser's selected row with the row's text and the muted folder detail;
        out.push(("text on the selected list row".into(), self.text, self.selected, TEXT_CONTRAST));
        out.push(("muted on the selected list row".into(), self.muted, self.selected, TEXT_CONTRAST));
        // Text is drawn opaque (Home's status detail once used the text color at 85%, which a
        // saturated manifest background took below 4.5:1); the toast (text on surface-2) and
        // the hovered button (surface-2) are in the lists above.
        out
    }

    /// The pairs below their minimum (empty when the palette is fine).
    pub fn failures(&self) -> Vec<String> {
        self.checks()
            .into_iter()
            .filter(|(_, fg, bg, min)| contrast(*fg, *bg) < *min)
            .map(|(name, fg, bg, min)| format!("{name}: {} on {} is {:.2}:1 (needs {min}:1)", fg.hex(), bg.hex(), contrast(fg, bg)))
            .collect()
    }
}

/// The lowest contrast of `fg` against any of `backgrounds`.
fn worst(fg: Rgb, backgrounds: &[Rgb]) -> f64 {
    backgrounds.iter().map(|b| contrast(fg, *b)).fold(f64::INFINITY, f64::min)
}

/// Moves `color` towards `towards` until it reaches `min` against every background (at most
/// all the way, which the callers' choice of `towards` makes enough).
fn push_until(color: Rgb, towards: Rgb, backgrounds: &[Rgb], min: f64) -> Rgb {
    let mut c = color;
    for step in 1..=20 {
        if worst(c, backgrounds) >= min {
            return c;
        }
        c = mix(color, towards, step as f64 / 20.0);
    }
    towards
}

/// The high-contrast theme (Settings > High contrast).
pub fn high_contrast_palette() -> Palette {
    with_derived(Palette {
        bg: Rgb(0, 0, 0),
        surface: Rgb(10, 10, 10),
        surface_2: Rgb(34, 34, 34),
        primary: Rgb(0, 0, 0),
        accent: Rgb(255, 214, 10),
        on_accent: Rgb(0, 0, 0),
        text: Rgb(255, 255, 255),
        muted: Rgb(230, 230, 230),
        ok: Rgb(110, 240, 160),
        warn: Rgb(255, 214, 10),
        danger: Rgb(255, 140, 130),
        focus: Rgb(255, 214, 10),
        focus_surface: Rgb(0, 0, 0),
        accent_focus: Rgb(0, 0, 0),
        selected: Rgb(0, 0, 0),
    })
}

/// The palette for a game's theme colors (each optional; the defaults otherwise), corrected so
/// every pair of [`Palette::checks`] passes: the text color is picked for contrast, the
/// background is moved away from it if a middle grey leaves neither text color readable, and
/// muted, accent and status colors are moved towards the text color until they are readable.
/// The manifest itself is never rejected for its colors.
pub fn palette(primary: Option<Rgb>, accent: Option<Rgb>, background: Option<Rgb>) -> Palette {
    let primary = primary.unwrap_or(DEFAULT_PRIMARY);
    let mut bg = background.unwrap_or_else(|| scale_rgb(primary, 0.32));
    let text = if contrast(LIGHT_TEXT, bg) >= contrast(DARK_TEXT, bg) { LIGHT_TEXT } else { DARK_TEXT };
    // The opposite of the text: where the background goes when it is too close to the text.
    let away = if text == LIGHT_TEXT { Rgb(0, 0, 0) } else { Rgb(255, 255, 255) };
    let tones = [OK, WARN, DANGER, accent.unwrap_or(DEFAULT_ACCENT)];
    let surfaces_of = |bg: Rgb| {
        // A pill's tone may later be moved towards the text color (below): the pill tinted with
        // the text color itself is the far end of that, so it is checked too.
        let mut list = vec![bg, mix(bg, text, 0.06), mix(bg, text, 0.12), mix(bg, text, 0.18)];
        list.extend(tones.map(|t| mix(bg, t, 0.18)));
        list
    };
    for step in 1..=10 {
        if worst(text, &surfaces_of(bg)) >= TEXT_CONTRAST {
            break;
        }
        bg = mix(bg, away, step as f64 / 10.0);
    }
    let surface = mix(bg, text, 0.06);
    let surface_2 = mix(bg, text, 0.12);
    let panels = [bg, surface, surface_2];
    let muted = push_until(mix(text, bg, 0.3), text, &panels, TEXT_CONTRAST);
    let accent = push_until(accent.unwrap_or(DEFAULT_ACCENT), text, &panels, TEXT_CONTRAST);
    let on_accent = if contrast(DARK_TEXT, accent) >= contrast(Rgb(255, 255, 255), accent) { DARK_TEXT } else { Rgb(255, 255, 255) };
    let mut p = Palette {
        bg,
        surface,
        surface_2,
        primary,
        accent,
        on_accent,
        text,
        muted,
        ok: push_until(OK, text, &panels, TEXT_CONTRAST),
        warn: push_until(WARN, text, &panels, TEXT_CONTRAST),
        danger: push_until(DANGER, text, &panels, TEXT_CONTRAST),
        focus: if text == LIGHT_TEXT { Rgb(255, 255, 255) } else { text },
        focus_surface: surface_2,
        accent_focus: accent,
        selected: bg,
    };
    // A status color moved towards the text color changes its pill's tint a little: check the
    // text once more on the final pills (it already passed with the original tones).
    if worst(p.text, &p.surfaces()) < TEXT_CONTRAST {
        p.text = if text == LIGHT_TEXT { Rgb(255, 255, 255) } else { Rgb(0, 0, 0) };
    }
    with_derived(p)
}

// ------------------------------------------------------------------ interface size, layout
//
// The window computes the interface size and breakpoints itself (ui/theme.slint, so they follow
// every resize at once). This is the same rule in Rust: the tests check its cases, and the UI
// harness checks that the window agrees with it.

#[cfg(test)]
pub use layout::*;

#[cfg(test)]
mod layout {
/// Layouts are designed for these logical sizes at 100% (wide and compact).
pub const DESIGN_WIDE: (f32, f32) = (1180.0, 780.0);
pub const DESIGN_COMPACT: (f32, f32) = (640.0, 600.0);
/// Below this logical width (at the chosen interface size) screens use one column.
pub const COMPACT_BELOW: f32 = 1100.0;
/// Wider than this aspect ratio: ultrawide (content centered, at most [`MAX_CONTENT_WIDTH`]).
pub const ULTRAWIDE_ASPECT: f32 = 2.1;
pub const MAX_CONTENT_WIDTH: f32 = 1600.0;
/// The interface never shrinks below this to fit; pages scroll instead.
pub const MIN_FIT: f32 = 0.6;

/// "Automatic" interface size: window height / 800, in steps of 0.05 (rounded down), 1.0 to 2.0.
pub fn auto_scale(window_height: f32) -> f32 {
    ((window_height / 800.0 * 20.0 + 1e-4).floor() / 20.0).clamp(1.0, 2.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Breakpoint {
    Wide,
    Compact,
    Ultrawide,
}

/// The layout for a window of `w` x `h` logical pixels at the chosen interface size `scale`.
pub fn breakpoint(w: f32, h: f32, scale: f32) -> Breakpoint {
    if h > w || w / scale < COMPACT_BELOW {
        Breakpoint::Compact
    } else if w / h.max(1.0) > ULTRAWIDE_ASPECT {
        Breakpoint::Ultrawide
    } else {
        Breakpoint::Wide
    }
}

/// The largest interface size at which the layout fits the window (never below [`MIN_FIT`]).
pub fn fit(w: f32, h: f32, scale: f32) -> f32 {
    let (dw, dh) = if breakpoint(w, h, scale) == Breakpoint::Compact { DESIGN_COMPACT } else { DESIGN_WIDE };
    (h / dh).min(w / dw).max(MIN_FIT)
}

/// The interface size actually used.
pub fn effective_scale(w: f32, h: f32, scale: f32) -> f32 {
    scale.min(fit(w, h, scale))
}
}

/// Manual interface sizes, in the order the Settings row offers them after Automatic.
pub const MANUAL_SCALES: [u32; 7] = [100, 125, 150, 175, 200, 75, 90];

/// A Settings row that cycles through "the default" (None) and then each listed choice, back to
/// the default. A value not in the list (from an older version) goes back to the default.
pub fn next_in_cycle<'a>(current: Option<&str>, list: &[&'a str]) -> Option<&'a str> {
    match current {
        None => list.first().copied(),
        Some(c) => list.iter().position(|x| *x == c).and_then(|i| list.get(i + 1).copied()),
    }
}

/// The next interface size of the Settings row: Automatic, then the manual sizes, then
/// Automatic again. Returns (automatic, percent).
pub fn next_scale(auto: bool, percent: u32) -> (bool, u32) {
    if auto {
        return (false, MANUAL_SCALES[0]);
    }
    match MANUAL_SCALES.iter().position(|v| *v == percent) {
        Some(i) if i + 1 < MANUAL_SCALES.len() => (false, MANUAL_SCALES[i + 1]),
        Some(_) => (true, percent),
        None => (false, MANUAL_SCALES[0]),
    }
}

/// Where the file browser opens for a game file: the folder of the saved choice, else the folder
/// the player last chose from in this run (a refused file is not saved), else the start places.
pub fn browse_start(saved: Option<PathBuf>, last: Option<PathBuf>) -> Option<PathBuf> {
    saved.or(last)
}

/// The next interface sound volume of the Settings row: 25, 50, 75, 100, then off.
pub fn next_volume(percent: u32) -> u32 {
    match percent {
        100.. => 0,
        p => (p / 25 + 1) * 25,
    }
}

/// Ctrl and + / - / 0: the next larger or smaller manual size from the size in use, or
/// Automatic for 0. Returns (automatic, percent).
pub fn zoom_scale(step: i32, current_percent: u32) -> (bool, u32) {
    let mut sizes = MANUAL_SCALES.to_vec();
    sizes.sort_unstable();
    match step {
        0 => (true, 100),
        s if s > 0 => (false, sizes.iter().copied().find(|v| *v > current_percent).unwrap_or(*sizes.last().unwrap())),
        _ => (false, sizes.iter().rev().copied().find(|v| *v < current_percent).unwrap_or(sizes[0])),
    }
}

// ------------------------------------------------------------------- on-screen keyboard

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Char(char),
    Shift,
    Backspace,
    Space,
    Done,
    Cancel,
}

const LETTER_ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];

/// The keyboard for a text rule: only characters the rule allows, then Shift (letters only),
/// Space (when allowed), Backspace, Done and Cancel.
pub fn keyboard_layout(rule: &TextRule) -> Vec<Vec<KeyKind>> {
    let mut rows = Vec::new();
    if rule.digits {
        rows.push("1234567890".chars().map(KeyKind::Char).collect());
    }
    if rule.letters {
        rows.extend(LETTER_ROWS.iter().map(|r| r.chars().map(KeyKind::Char).collect()));
    }
    let punctuation: Vec<KeyKind> = rule.punctuation.iter().copied().filter(|c| rule.allows(*c)).map(KeyKind::Char).collect();
    if !punctuation.is_empty() {
        rows.push(punctuation);
    }
    let mut last = Vec::new();
    if rule.letters {
        last.push(KeyKind::Shift);
    }
    if rule.space {
        last.push(KeyKind::Space);
    }
    last.extend([KeyKind::Backspace, KeyKind::Done, KeyKind::Cancel]);
    rows.push(last);
    rows
}

/// What a key shows.
pub fn key_label(key: KeyKind, shift: bool) -> String {
    match key {
        KeyKind::Char(c) if shift => c.to_ascii_uppercase().to_string(),
        KeyKind::Char(c) => c.to_string(),
        KeyKind::Shift => tr!("Shift"),
        KeyKind::Backspace => tr!("Backspace"),
        KeyKind::Space => tr!("Space"),
        KeyKind::Done => tr!("Done"),
        KeyKind::Cancel => tr!("Cancel"),
    }
}

/// The text and Shift state after pressing a typing key (Shift is one-shot, like a console
/// keyboard). Characters beyond `max_length` are not added. Done and Cancel change nothing.
pub fn press_key(text: &str, key: KeyKind, shift: bool, max_length: usize) -> (String, bool) {
    let mut out = text.to_string();
    match key {
        KeyKind::Char(c) => {
            if out.chars().count() < max_length {
                out.push(if shift { c.to_ascii_uppercase() } else { c });
            }
            (out, false)
        }
        KeyKind::Space => {
            if out.chars().count() < max_length {
                out.push(' ');
            }
            (out, shift)
        }
        KeyKind::Backspace => {
            out.pop();
            (out, shift)
        }
        KeyKind::Shift => (out, !shift),
        KeyKind::Done | KeyKind::Cancel => (out, shift),
    }
}

/// The key reached from `index` (rows flattened) by a direction. Left and right stay in the row
/// (stopping at its ends); up and down go to the nearest key of the row above or below (rows are
/// centered, so the nearest by position), stopping at the first and last row.
pub fn key_neighbor(row_lengths: &[usize], index: usize, dx: i32, dy: i32) -> usize {
    let mut start = 0;
    let mut at = None;
    for (r, len) in row_lengths.iter().enumerate() {
        if index < start + len {
            at = Some((r, index - start));
            break;
        }
        start += len;
    }
    let Some((row, col)) = at else { return 0 };
    let offset = |r: usize| row_lengths[..r].iter().sum::<usize>();
    if dy != 0 {
        let target = (row as i32 + dy.signum()).clamp(0, row_lengths.len() as i32 - 1) as usize;
        if target == row {
            return index;
        }
        let widest = row_lengths.iter().copied().max().unwrap_or(1) as f32;
        // Rows are centered: compare key centers.
        let x = (widest - row_lengths[row] as f32) / 2.0 + col as f32 + 0.5;
        let len = row_lengths[target] as f32;
        let c = (x - (widest - len) / 2.0 - 0.5).round().clamp(0.0, len - 1.0) as usize;
        return offset(target) + c;
    }
    let c = (col as i32 + dx.signum()).clamp(0, row_lengths[row] as i32 - 1) as usize;
    offset(row) + c
}

/// Steam's own on-screen keyboard is there: Recomp Hub runs inside Steam Big Picture or Game Mode
/// (Steam sets these variables for programs it starts there).
pub fn steam_keyboard_available(get: impl Fn(&str) -> Option<String>) -> bool {
    ["SteamTenfoot", "SteamGamepadUI", "SteamDeck"].iter().any(|k| get(k).is_some_and(|v| v.trim() == "1"))
}

// --------------------------------------------------------------------- focus restoration

/// The control to focus when a screen is shown again: the button that left it.
#[derive(Debug, Default, Clone)]
pub struct FocusMemory {
    keys: Vec<(i32, String)>,
}

impl FocusMemory {
    /// `key` (the button pressed on `screen`) opened another screen or dialog.
    pub fn leave(&mut self, screen: i32, key: &str) {
        self.keys.retain(|(s, _)| *s != screen);
        self.keys.push((screen, key.to_string()));
    }

    /// The key to focus when `screen` is shown again (empty: the screen's own first control).
    /// Used once.
    pub fn enter(&mut self, screen: i32) -> String {
        match self.keys.iter().position(|(s, _)| *s == screen) {
            Some(i) => self.keys.remove(i).1,
            None => String::new(),
        }
    }

    /// Forget everything (another game was opened).
    pub fn clear(&mut self) {
        self.keys.clear();
    }
}

/// After the item at `removed` left a list: the next item, else the previous one, else None (the
/// screen's first control).
pub fn neighbor_after_removal<T: Clone>(items: &[T], removed: usize) -> Option<T> {
    items.get(removed + 1).or_else(|| removed.checked_sub(1).and_then(|i| items.get(i))).cloned()
}

// ------------------------------------------------------------------ support link, About

/// The game's optional support link, when it may be shown (Settings > About and Game Info only):
/// the manifest has one with an https URL and the player did not hide support links.
pub fn support_link(support: Option<&hub_manifest::Support>, show_support_links: bool) -> Option<&hub_manifest::Support> {
    support.filter(|s| show_support_links && s.url.starts_with("https://"))
}

/// Recomp Hub's own support button is shown: the player has not hidden support links, and the
/// address is https.
pub fn hub_support_shown(url: &str, show_support_links: bool) -> bool {
    show_support_links && url.starts_with("https://")
}

/// Where the third-party notices can be, next to the program (ZIP, tar.gz) or in the AppImage's
/// `usr/share/doc/recomp-hub`.
pub fn notices_candidates(exe_dir: &Path) -> Vec<PathBuf> {
    let mut list = vec![exe_dir.join("THIRD_PARTY_NOTICES.txt")];
    if let Some(parent) = exe_dir.parent() {
        list.push(parent.join("share").join("doc").join("recomp-hub").join("THIRD_PARTY_NOTICES.txt"));
    }
    list
}

/// The notices file is shown up to this size (it is a few hundred KiB).
pub const NOTICES_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// The third-party notices text, or None when this build does not include the file.
pub fn read_notices(exe_dir: &Path) -> Option<String> {
    notices_candidates(exe_dir).into_iter().find_map(|path| {
        let len = std::fs::metadata(&path).ok()?.len();
        if !path.is_file() || len > NOTICES_MAX_BYTES {
            return None;
        }
        std::fs::read(&path).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    })
}

/// The name the launcher goes by for a game: the manifest's `launcher_name` when set, else the
/// game's own name + "Launcher" (translated). Empty only when the game has no name: Recomp Hub.
pub fn launcher_name_for(game_name: &str, launcher_name: &str) -> String {
    let (game_name, launcher_name) = (game_name.trim(), launcher_name.trim());
    if !launcher_name.is_empty() {
        launcher_name.to_string()
    } else if game_name.is_empty() {
        String::new()
    } else {
        // TRANSLATORS: the launcher's name for a game, e.g. "Tenchu Z Launcher". {game} is the
        // game's name from its manifest. Shown in the window title, header, footer and texts.
        tr!("{game} Launcher", game = game_name)
    }
}

/// The build commit for the About screen: the id CI set, else "local build".
pub fn commit_text(commit: Option<&str>) -> String {
    match commit.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => c.to_string(),
        None => tr!("local build"),
    }
}

/// "Windows x86_64" / "Linux x86_64".
pub fn platform_text() -> String {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    format!("{os} {}", std::env::consts::ARCH)
}

/// The language choices of Settings > Language, in the order shown: (setting value, label).
/// The first follows the system: "System (Deutsch)".
pub fn language_choices() -> Vec<(Option<&'static str>, String)> {
    let system = hub_i18n::system_language();
    let system_name = language_name(system);
    let mut list = vec![(None, tr!("System ({language})", language = system_name))];
    for code in ["en", "de", "fr", "es", "it"] {
        list.push((Some(code), language_name(code).to_string()));
    }
    list
}

/// A language by its own name (English for an unknown code).
pub fn language_name(code: &str) -> &'static str {
    hub_i18n::LANGUAGES.iter().find(|l| l.code == code).map(|l| l.name).unwrap_or("English")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(allowed: &str, max: u32) -> TextRule {
        TextRule::parse(allowed, max).unwrap()
    }

    #[test]
    fn a_new_window_is_moved_into_the_free_area() {
        let area = (0, 0, 1920, 1020);
        assert_eq!(fit_window((100, 50, 1280, 800), area), None);
        // 1280x800 at 125% on a 1920x1080 screen (2026-12-20): its bottom row was off the screen.
        assert_eq!(fit_window((200, 192, 1602, 1039), area), Some((200, 0, 1602, 1020)));
        assert_eq!(fit_window((900, 500, 1280, 800), area), Some((640, 220, 1280, 800)));
        // On a second screen.
        assert_eq!(fit_window((2000, 50, 1280, 1200), area), None);
        assert_eq!(fit_window((-1500, 50, 1280, 1200), area), None);
    }

    #[test]
    fn cycles_through_default_and_choices() {
        let list = ["a", "b"];
        assert_eq!(next_in_cycle(None, &list), Some("a"));
        assert_eq!(next_in_cycle(Some("a"), &list), Some("b"));
        assert_eq!(next_in_cycle(Some("b"), &list), None);
        assert_eq!(next_in_cycle(Some("gone"), &list), None);
        assert_eq!(next_in_cycle(None, &[]), None);
    }

    #[test]
    fn every_built_in_theme_and_accent_stays_readable() {
        let rgb = |h: &str| hub_manifest::parse_color(h).map(|(r, g, b)| Rgb(r, g, b));
        for t in hub_core::theme::BUILT_IN {
            for accent in std::iter::once(t.accent).chain(hub_core::theme::ACCENTS.iter().copied()) {
                let p = palette(rgb(t.primary), rgb(accent), t.background.and_then(rgb));
                for panel in [p.bg, p.surface, p.surface_2] {
                    assert!(contrast(p.text, panel) >= TEXT_CONTRAST, "{} text", t.id);
                    assert!(contrast(p.accent, panel) >= TEXT_CONTRAST, "{} accent {accent}", t.id);
                }
                assert!(contrast(p.on_accent, p.accent) >= TEXT_CONTRAST, "{} on-accent {accent}", t.id);
            }
        }
    }

    #[test]
    fn contrast_ratios_match_wcag() {
        assert!((contrast(Rgb(0, 0, 0), Rgb(255, 255, 255)) - 21.0).abs() < 0.01);
        assert!((contrast(Rgb(119, 119, 119), Rgb(255, 255, 255)) - 4.48).abs() < 0.01);
        assert_eq!(contrast(Rgb(10, 20, 30), Rgb(10, 20, 30)), 1.0);
    }

    #[test]
    fn default_and_high_contrast_themes_are_readable() {
        let default = palette(None, None, None);
        assert!(default.failures().is_empty(), "default theme: {:#?}", default.failures());
        let high = high_contrast_palette();
        assert!(high.failures().is_empty(), "high contrast theme: {:#?}", high.failures());
    }

    /// ui/theme.slint holds the default palette as its initial values (shown before Rust sets the
    /// theme, and what the layout snapshots use).
    #[test]
    fn theme_slint_defaults_are_the_default_palette() {
        let source = include_str!("../ui/theme.slint");
        let p = palette(None, None, None);
        for (name, color) in [
            ("bg", p.bg),
            ("surface", p.surface),
            ("surface-2", p.surface_2),
            ("primary", p.primary),
            ("accent", p.accent),
            ("on-accent", p.on_accent),
            ("text", p.text),
            ("muted", p.muted),
            ("ok", p.ok),
            ("warn", p.warn),
            ("danger", p.danger),
            ("focus", p.focus),
            ("focus-surface", p.focus_surface),
            ("accent-focus", p.accent_focus),
            ("selected", p.selected),
        ] {
            let line = format!("in-out property <color> {name}: {};", color.hex());
            assert!(source.contains(&line), "ui/theme.slint should have `{line}`");
        }
    }

    #[test]
    fn manifest_colors_are_corrected_not_rejected() {
        let cases = [
            // An accent that disappears on the background.
            (None, Some(Rgb(0x20, 0x28, 0x38)), None),
            // A light background: text turns dark.
            (None, Some(Rgb(0xFF, 0xFF, 0x00)), Some(Rgb(0xFA, 0xFA, 0xFA))),
            // A middle grey: neither text color is readable until the background moves.
            (None, Some(Rgb(0x80, 0x80, 0x80)), Some(Rgb(0x77, 0x77, 0x77))),
            // Saturated primary, no background.
            (Some(Rgb(0xFF, 0x00, 0x00)), Some(Rgb(0xFF, 0x00, 0x00)), None),
            (Some(Rgb(0x00, 0x00, 0xFF)), Some(Rgb(0x00, 0x00, 0x80)), Some(Rgb(0x00, 0x00, 0x40))),
            (None, None, Some(Rgb(0xFF, 0xFF, 0xFF))),
        ];
        for (primary, accent, background) in cases {
            let p = palette(primary, accent, background);
            assert!(p.failures().is_empty(), "{primary:?} {accent:?} {background:?}: {:#?}", p.failures());
        }
        // A readable manifest accent is kept as it is.
        assert_eq!(palette(None, Some(Rgb(0x7F, 0xB2, 0xFF)), None).accent, Rgb(0x7F, 0xB2, 0xFF));
        // A light background gets dark text.
        assert_eq!(palette(None, None, Some(Rgb(0xFA, 0xFA, 0xFA))).text, DARK_TEXT);
    }

    /// Any manifest colors give a readable palette: a deterministic sweep over primary, accent
    /// and background (or none), including greys, saturated and near-black/near-white colors.
    #[test]
    fn every_manifest_palette_is_readable() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let levels = [0u8, 0x20, 0x55, 0x77, 0x80, 0x99, 0xCC, 0xF0, 0xFF];
        let color = |next: &mut dyn FnMut() -> u64| -> Option<Rgb> {
            let v = next();
            if v.is_multiple_of(7) {
                return None;
            }
            let pick = |shift: u32| levels[((v >> shift) % levels.len() as u64) as usize];
            Some(if v.is_multiple_of(3) { Rgb((v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8) } else { Rgb(pick(8), pick(16), pick(24)) })
        };
        let mut failures = Vec::new();
        for _ in 0..5000 {
            let (primary, accent, background) = (color(&mut next), color(&mut next), color(&mut next));
            let p = palette(primary, accent, background);
            if !p.failures().is_empty() {
                failures.push(format!("{primary:?} {accent:?} {background:?}: {:?}", p.failures()));
            }
        }
        assert!(failures.is_empty(), "{} unreadable palettes, for example:\n{}", failures.len(), failures.iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
    }

    /// The default theme keeps the look the components had with Slint color math; only a theme
    /// where that would be unreadable gets a calmer focused surface or selected row.
    #[test]
    fn default_derived_surfaces_follow_the_component_formulas() {
        let p = palette(None, None, None);
        assert_eq!(p.focus_surface, brighter(p.surface_2, 0.35));
        assert_eq!(p.accent_focus, brighter(p.accent, 0.12));
        assert_eq!(p.selected, mix(mix(p.surface, p.bg, 0.65), p.accent, 0.28));
        // A mid-tone green theme: the brighter focused surface would be unreadable, so it is
        // pulled back towards surface-2.
        let green = palette(Some(Rgb(77, 243, 11)), Some(Rgb(96, 110, 2)), None);
        assert_ne!(green.focus_surface, brighter(green.surface_2, 0.35));
        assert!(green.failures().is_empty(), "{:#?}", green.failures());
    }

    #[test]
    fn brighter_matches_slint() {
        // Slint: #292E36.brighter(0.35) = HSV value * 1.35.
        assert_eq!(brighter(Rgb(0x29, 0x2E, 0x36), 0.35), Rgb(0x37, 0x3E, 0x49));
        assert_eq!(brighter(Rgb(0xF0, 0x80, 0x00), 0.5), Rgb(0xFF, 0xC0, 0x00));
    }

    #[test]
    fn automatic_size_follows_the_window_height() {
        assert_eq!(auto_scale(800.0), 1.0); // Steam Deck
        assert_eq!(auto_scale(1080.0), 1.35); // 1080p TV, or 4K at 200%
        assert_eq!(auto_scale(600.0), 1.0);
        assert_eq!(auto_scale(1439.0), 1.75);
        assert_eq!(auto_scale(2160.0), 2.0);
    }

    #[test]
    fn breakpoints() {
        assert_eq!(breakpoint(1280.0, 800.0, 1.0), Breakpoint::Wide);
        assert_eq!(breakpoint(1920.0, 1080.0, 1.35), Breakpoint::Wide);
        assert_eq!(breakpoint(800.0, 600.0, 1.0), Breakpoint::Compact);
        assert_eq!(breakpoint(1280.0, 800.0, 1.25), Breakpoint::Compact);
        assert_eq!(breakpoint(1080.0, 1920.0, 1.0), Breakpoint::Compact); // portrait
        assert_eq!(breakpoint(2560.0, 1080.0, 1.0), Breakpoint::Ultrawide);
        assert_eq!(breakpoint(3440.0, 1440.0, 1.8), Breakpoint::Ultrawide);
        // Fit: the 800x600 compact layout is not shrunk; a small wide window is.
        assert_eq!(effective_scale(800.0, 600.0, 1.0), 1.0);
        assert!((effective_scale(1100.0, 700.0, 1.0) - 700.0 / 780.0).abs() < 1e-6);
        assert_eq!(effective_scale(640.0, 400.0, 1.0), 400.0 / 600.0);
        assert_eq!(effective_scale(300.0, 200.0, 1.0), MIN_FIT);
    }

    #[test]
    fn interface_size_choices() {
        assert_eq!(next_scale(true, 100), (false, 100));
        assert_eq!(next_scale(false, 100), (false, 125));
        assert_eq!(next_scale(false, 90), (true, 90));
        assert_eq!(next_scale(false, 333), (false, 100));
        assert_eq!([0, 25, 50, 75, 100, 60, 400].map(next_volume), [25, 50, 75, 100, 0, 75, 0]);
        assert_eq!(zoom_scale(1, 100), (false, 125));
        assert_eq!(zoom_scale(-1, 100), (false, 90));
        assert_eq!(zoom_scale(1, 200), (false, 200));
        assert_eq!(zoom_scale(-1, 75), (false, 75));
        assert_eq!(zoom_scale(1, 135), (false, 150));
        assert_eq!(zoom_scale(0, 150), (true, 100));
    }

    #[test]
    fn keyboard_offers_only_allowed_characters() {
        for allowed in ["letters", "digits", "letters digits space - _ .", "digits .", "letters space"] {
            let r = rule(allowed, 16);
            let layout = keyboard_layout(&r);
            let chars: Vec<char> = layout.iter().flatten().filter_map(|k| if let KeyKind::Char(c) = k { Some(*c) } else { None }).collect();
            assert!(chars.iter().all(|c| r.allows(*c) && r.allows(c.to_ascii_uppercase())), "{allowed}: {chars:?}");
            // Every allowed character can be typed (letters through Shift).
            let typeable = |c: char| chars.contains(&c.to_ascii_lowercase());
            for c in (' '..='~').filter(|c| r.allows(*c) && *c != ' ') {
                assert!(typeable(c), "{allowed}: {c:?} cannot be typed");
            }
            let specials: Vec<KeyKind> = layout.last().unwrap().clone();
            assert_eq!(specials.contains(&KeyKind::Space), r.space, "{allowed}");
            assert_eq!(specials.contains(&KeyKind::Shift), r.letters, "{allowed}");
            for k in [KeyKind::Backspace, KeyKind::Done, KeyKind::Cancel] {
                assert!(specials.contains(&k));
            }
        }
    }

    #[test]
    fn typing_on_the_keyboard() {
        let (t, shift) = press_key("", KeyKind::Shift, false, 4);
        assert!(shift && t.is_empty());
        let (t, shift) = press_key(&t, KeyKind::Char('a'), shift, 4);
        assert_eq!((t.as_str(), shift), ("A", false));
        let (t, _) = press_key(&t, KeyKind::Char('b'), shift, 4);
        let (t, _) = press_key(&t, KeyKind::Space, false, 4);
        let (t, _) = press_key(&t, KeyKind::Char('c'), false, 4);
        assert_eq!(t, "Ab c");
        // Full: nothing more is added.
        let (t, _) = press_key(&t, KeyKind::Char('d'), false, 4);
        assert_eq!(t, "Ab c");
        let (t, _) = press_key(&t, KeyKind::Backspace, false, 4);
        assert_eq!(t, "Ab ");
        let (t, _) = press_key("", KeyKind::Backspace, false, 4);
        assert_eq!(t, "");
        assert_eq!(press_key("x", KeyKind::Done, true, 4), ("x".to_string(), true));
    }

    #[test]
    fn keyboard_directions() {
        // 10 digits, 10/9/7 letters, last row of 5.
        let rows = [10, 10, 9, 7, 5];
        assert_eq!(key_neighbor(&rows, 0, 1, 0), 1);
        assert_eq!(key_neighbor(&rows, 0, -1, 0), 0); // stops at the row's start
        assert_eq!(key_neighbor(&rows, 9, 1, 0), 9); // and its end
        assert_eq!(key_neighbor(&rows, 0, 0, -1), 0); // first row: up stays
        assert_eq!(key_neighbor(&rows, 0, 0, 1), 10); // 1 -> q
        assert_eq!(key_neighbor(&rows, 14, 0, 1), 24); // t -> g (centered rows; a s d f g)
        assert_eq!(key_neighbor(&rows, 29, 0, 1), 36); // z -> (last row) first keys
        let last = rows.iter().sum::<usize>() - 1;
        assert_eq!(key_neighbor(&rows, last, 0, 1), last); // last row: down stays
        assert_eq!(key_neighbor(&rows, 99, 0, 1), 0); // out of range: first key
        // Every move lands on a key.
        for i in 0..=last {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                assert!(key_neighbor(&rows, i, dx, dy) <= last);
            }
        }
    }

    #[test]
    fn steam_keyboard_detection() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert!(steam_keyboard_available(env(&[("SteamDeck", "1")])));
        assert!(steam_keyboard_available(env(&[("SteamTenfoot", "1")])));
        assert!(!steam_keyboard_available(env(&[("SteamDeck", "0")])));
        assert!(!steam_keyboard_available(env(&[])));
    }

    #[test]
    fn focus_returns_to_the_button_that_left() {
        let mut m = FocusMemory::default();
        m.leave(2, "settings.mods");
        m.leave(0, "home.settings");
        m.leave(2, "settings.about");
        assert_eq!(m.enter(2), "settings.about");
        assert_eq!(m.enter(2), "", "used once");
        assert_eq!(m.enter(0), "home.settings");
        m.leave(3, "info.support");
        m.clear();
        assert_eq!(m.enter(3), "");
    }

    #[test]
    fn focus_after_a_list_change() {
        let items = ["a", "b", "c"];
        assert_eq!(neighbor_after_removal(&items, 0), Some("b"));
        assert_eq!(neighbor_after_removal(&items, 1), Some("c"));
        assert_eq!(neighbor_after_removal(&items, 2), Some("b"));
        assert_eq!(neighbor_after_removal(&["a"], 0), None);
    }

    #[test]
    fn support_links_follow_the_rules() {
        let support = hub_manifest::Support { url: "https://example.org/donate".into(), label: "Support".into(), message: String::new() };
        assert!(support_link(Some(&support), true).is_some());
        assert!(support_link(Some(&support), false).is_none(), "the player hid support links");
        assert!(support_link(None, true).is_none());
        let plain = hub_manifest::Support { url: "http://example.org".into(), ..support };
        assert!(support_link(Some(&plain), true).is_none(), "https only");
    }

    #[test]
    fn hub_support_follows_the_setting() {
        assert!(hub_support_shown("https://ko-fi.com/name", true));
        assert!(!hub_support_shown("https://ko-fi.com/name", false), "the player hid support links");
        assert!(!hub_support_shown("http://ko-fi.com/name", true), "https only");
    }

    #[test]
    fn notices_are_found_next_to_the_program_or_in_the_appimage() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("usr").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        assert_eq!(read_notices(&bin), None);
        let doc = dir.path().join("usr").join("share").join("doc").join("recomp-hub");
        std::fs::create_dir_all(&doc).unwrap();
        std::fs::write(doc.join("THIRD_PARTY_NOTICES.txt"), "slint: GPL-3.0-only").unwrap();
        assert_eq!(read_notices(&bin).as_deref(), Some("slint: GPL-3.0-only"));
        std::fs::write(bin.join("THIRD_PARTY_NOTICES.txt"), "next to the program").unwrap();
        assert_eq!(read_notices(&bin).as_deref(), Some("next to the program"));
    }

    #[test]
    fn about_texts() {
        hub_i18n::set_language("en");
        assert_eq!(commit_text(Some("abc1234")), "abc1234");
        assert_eq!(commit_text(None), "local build");
        assert_eq!(commit_text(Some("  ")), "local build");
        assert_eq!(launcher_name_for("Tenchu Z", ""), "Tenchu Z Launcher");
        assert_eq!(launcher_name_for(" Tenchu Z ", "  "), "Tenchu Z Launcher");
        assert_eq!(launcher_name_for("Tenchu Z", "Shinobi Gate"), "Shinobi Gate");
        assert_eq!(launcher_name_for("", ""), "");
        assert!(platform_text().contains(std::env::consts::ARCH));
        let choices = language_choices();
        let codes: Vec<Option<&str>> = choices.iter().map(|(c, _)| *c).collect();
        assert_eq!(codes, [None, Some("en"), Some("de"), Some("fr"), Some("es"), Some("it")]);
        assert!(choices[0].1.starts_with("System ("));
        assert_eq!(choices[2].1, "Deutsch");
    }

    #[test]
    fn the_browser_opens_where_the_last_file_was_chosen() {
        let saved = Some(PathBuf::from("/games/disc"));
        let last = Some(PathBuf::from("/downloads"));
        assert_eq!(browse_start(saved.clone(), last.clone()), saved);
        assert_eq!(browse_start(None, last.clone()), last);
        assert_eq!(browse_start(None, None), None);
    }
}
