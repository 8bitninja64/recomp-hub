//! UI test harness: layout snapshots and an accessibility check for every screen of `AppWindow`.
//!
//! Runs in plain `cargo test` (also `cargo test -p recomp-hub ui_harness`), on Windows and Linux,
//! without a display: each test thread installs Slint's headless testing backend
//! (`i-slint-backend-testing`) with its software renderer. Slint allows one platform per thread,
//! so every test here goes through [`init_platform`], and no other test in this binary may create
//! a Slint window.
//!
//! - Snapshots: `target/ui-snapshots/<locale>/<screen>-<W>x<H>[@2x].png` (W x H in logical
//!   pixels; `@2x` is a window scale factor of 2). The locales come from
//!   `RECOMP_HUB_SNAPSHOT_LOCALES` (comma separated, default `en,de,x-pseudo`); a locale other
//!   than `en` must be bundled with the Slint translations, otherwise the test fails (build.rs
//!   bundles the generated pseudo-locale `x-pseudo`). The fixture text set from Rust is
//!   translated into the snapshot locale like `tr!` text (padded in the pseudo-locale), so
//!   Rust-provided labels show at their translated length. The test fails if a screen
//!   cannot be rendered. People look at the images; nothing compares pixels (system fonts differ
//!   between machines).
//! - Accessibility: every element with a button-like role must have a non-empty label, and every
//!   interactive element (`TouchArea`, `FocusScope`, `TextInput`) must have a role and a label
//!   itself or inside an element that has both ([`MISSING_ROLE_BASELINE`] is 0). The report is
//!   written to `target/ui-snapshots/accessibility.txt`.
//!   Text elements must not have an empty name (a screen reader would stop on nothing).
//! - Focus order: on Home and Settings, Tab moves through the buttons in reading order; on every
//!   screen Tab and Shift+Tab walk every enabled control once and come back (the controller's
//!   directions send the same keys); focus restoration, the text field, the on-screen keyboard
//!   and the Mods rows are checked too.
//! - Screen-reader state of buttons (description, value, checked, enabled, default action) and
//!   reduced motion (a new screen is in place at once) are checked on real screens.
//! - Layout rules: the window's interface size and breakpoints agree with `ui_logic`.
//!
//! Element queries need the Slint compiler's debug info (element types and ids). `build.rs`
//! emits it for debug builds; `SLINT_EMIT_DEBUG_INFO=1` at build time does the same. Without it
//! the accessibility tests fail with a message saying so.

use crate::{AppWindow, BrowseRow, CheckRow, ChoiceItem, ComponentItem, Focus, KeyCap, KeyRow, LinkItem, MenuItem, ModRow, PadRow, PageRow, StepItem, Theme};
use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot, TestingBackend, TestingBackendOptions};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, LogicalSize, Model, ModelRc, SharedString, VecModel};
use std::cell::Cell;
use std::fmt::Write as _;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::time::Duration;

// ------------------------------------------------------------------------------------ setup

thread_local! {
    static PLATFORM_SET: Cell<bool> = const { Cell::new(false) };
    /// The snapshot locale the fixture's text is translated into (None: English). Text the app
    /// sets from Rust (`tr!`) then shows at its translated length: a message with a catalog entry
    /// is translated, the pseudo-locale pads every text, and manifest-like text without an
    /// entry (the game's name) stays as it is.
    static FIXTURE_LANGUAGE: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Install the headless testing backend (software renderer, mock time) on this thread once.
pub fn init_platform() {
    if PLATFORM_SET.get() {
        return;
    }
    let backend = TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    });
    slint::platform::set_platform(Box::new(backend))
        .expect("another Slint platform is already set on this test thread (only ui_harness may create windows)");
    PLATFORM_SET.set(true);
}

/// Let animations finish, run change handlers and create pending `if`/`for` elements.
fn settle() {
    for _ in 0..3 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1000));
    }
}

/// Where the images and the report go: `<target dir>/ui-snapshots`. The target directory is the
/// nearest folder above the test binary that has Cargo's `CACHEDIR.TAG` (the binary's depth
/// differs between Cargo versions and build-dir layouts); else `<workspace>/target`.
fn snapshot_root() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    let target = exe
        .ancestors()
        .skip(1)
        .find(|dir| dir.join("CACHEDIR.TAG").is_file())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")));
    target.join("ui-snapshots")
}

// ---------------------------------------------------------------------------- screens/sizes

/// One state of the window to render: a screen id of `AppWindow.screen` (see ui/app.slint) and,
/// for the setup screen, its page.
struct Shot {
    name: &'static str,
    screen: i32,
    setup_page: i32,
    /// The text field's on-screen keyboard is open.
    keyboard: bool,
    /// The game ships background art ([`test_art`], a deliberately bright and busy image).
    art: bool,
}

const fn shot(name: &'static str, screen: i32) -> Shot {
    Shot { name, screen, setup_page: 0, keyboard: false, art: false }
}

const fn setup(name: &'static str, page: i32) -> Shot {
    Shot { name, screen: 1, setup_page: page, keyboard: false, art: false }
}

const SHOTS: &[Shot] = &[
    shot("home", 0),
    Shot { name: "home-art", screen: 0, setup_page: 0, keyboard: false, art: true },
    setup("setup-welcome", 0),
    setup("setup-files", 1),
    setup("setup-prepare", 2),
    setup("setup-ready", 5),
    setup("setup-install", 6),
    setup("setup-shaders", 7),
    shot("settings", 2),
    shot("info", 3),
    shot("browser", 4),
    shot("graphics", 5),
    shot("updates", 6),
    shot("diagnostics", 7),
    shot("report", 8),
    shot("no-game", 9),
    shot("mods", 10),
    shot("options-page", 11),
    shot("choice", 12),
    shot("text-field", 13),
    Shot { name: "keyboard", screen: 13, setup_page: 0, keyboard: true, art: false },
    shot("confirm", 14),
    shot("about", 15),
    shot("link-confirm", 16),
    shot("notices", 17),
    shot("components", 18),
    shot("shaders", 19),
    shot("controller", 20),
];

/// Window sizes of design section 4: logical width and height, window scale factor.
const SIZES: &[(u32, u32, u32)] = &[(1280, 800, 1), (1920, 1080, 1), (1180, 780, 2), (800, 600, 1), (2560, 1080, 1)];

fn size_label(w: u32, h: u32, scale: u32) -> String {
    if scale == 1 { format!("{w}x{h}") } else { format!("{w}x{h}@{scale}x") }
}

/// The snapshot locales of design section 4: English, German and the pseudo-locale (`pseudo` is
/// accepted for `x-pseudo`).
const DEFAULT_LOCALES: &[&str] = &["en", "de", hub_i18n::PSEUDO_LOCALE];

fn locales() -> Vec<String> {
    let list: Vec<String> = match std::env::var("RECOMP_HUB_SNAPSHOT_LOCALES") {
        Ok(list) if !list.trim().is_empty() => {
            list.split(',').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
        }
        _ => DEFAULT_LOCALES.iter().map(|l| l.to_string()).collect(),
    };
    list.into_iter().map(|l| if l == "pseudo" { hub_i18n::PSEUDO_LOCALE.to_string() } else { l }).collect()
}

/// Select the locale for the Slint strings. English is the source language and always works.
fn select_locale(locale: &str) -> Result<(), String> {
    match slint::select_bundled_translation(locale) {
        Ok(()) => Ok(()),
        Err(slint::SelectBundledTranslationError::NoTranslationsBundled) if locale == "en" => Ok(()),
        Err(e) => Err(format!("locale {locale:?} is not available: {e:?}")),
    }
}

fn set_window_size(ui: &AppWindow, w: u32, h: u32, scale: u32) {
    let window = ui.window();
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale as f32 });
    // The testing window takes the physical size for the image, then the logical size for the
    // layout (its own resize assumes a scale factor of 1).
    window.set_size(slint::PhysicalSize::new(w * scale, h * scale));
    window.dispatch_event(WindowEvent::Resized { size: LogicalSize::new(w as f32, h as f32) });
}

fn show(ui: &AppWindow, shot: &Shot) {
    ui.set_setup_page(shot.setup_page);
    // The page's place in the list of steps (not its id).
    ui.set_setup_index([0, 2, 3, 0, 0, 5, 1, 4][shot.setup_page as usize]);
    ui.set_installer(shot.screen == 1);
    ui.set_kb_open(shot.keyboard);
    ui.set_has_background(shot.art);
    ui.set_screen(shot.screen);
    settle();
}

/// Background art for the "home-art" shot: the worst case for the scrim behind Home's text, a
/// light, saturated image with fine stripes (no real game artwork).
fn test_art() -> slint::Image {
    let (w, h) = (640u32, 360u32);
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    for (i, px) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let stripe = if (x / 6 + y / 6) % 2 == 0 { 255 } else { 200 };
        *px = slint::Rgba8Pixel { r: stripe, g: (230 - x * 60 / w) as u8, b: (120 + y * 100 / h) as u8, a: 255 };
    }
    slint::Image::from_rgba8(buffer)
}

// ---------------------------------------------------------------------------------- fixture

/// Fixture text that the app translates: in a snapshot locale it is translated like `tr!` text
/// (in the pseudo-locale it is pseudo text too).
fn s(text: &str) -> SharedString {
    match FIXTURE_LANGUAGE.get() {
        Some(language) => SharedString::from(hub_i18n::translate_in(language, None, text)),
        None => SharedString::from(text),
    }
}

/// Fixture text that is never translated (brand, key caps, versions, URLs).
fn raw(text: &str) -> SharedString {
    SharedString::from(text)
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn choice(label: &str, description: &str) -> ChoiceItem {
    ChoiceItem { label: s(label), description: s(description) }
}

fn link(label: &str, detail: &str) -> LinkItem {
    LinkItem { label: s(label), detail: s(detail) }
}

fn mod_row(style: i32, title: &str, hint: &str, value: &str, note: &str, b1: &str, b2: &str) -> ModRow {
    ModRow {
        style,
        title: s(title),
        hint: s(hint),
        value: s(value),
        note: s(note),
        level: 0,
        main: style == 1,
        main_enabled: true,
        b1: s(b1),
        b1_enabled: true,
        b2: s(b2),
        b2_enabled: true,
        focus: -1,
    }
}

fn page_row(style: i32, title: &str, hint: &str, value: &str, note: &str, level: i32) -> PageRow {
    PageRow {
        style,
        title: s(title),
        hint: s(hint),
        value: s(value),
        note: s(note),
        level,
        help: s(if style == 0 { "Changes take effect the next time the game starts." } else { "" }),
        enabled: true,
        focus: false,
    }
}

/// Representative data for every screen: a game with every optional feature, nothing running.
/// The text stands for what the app fills in from Rust and from a manifest (Example Game).
fn fill(ui: &AppWindow) {
    // Shared
    ui.set_game_name(s("Example Game"));
    ui.set_game_subtitle(s("Native PC recompilation"));
    ui.set_game_description(s("An example game used to test layouts."));
    ui.set_has_background(false);
    ui.set_background_art(test_art());
    ui.set_has_logo(false);
    ui.set_footer(raw("Recomp Hub 0.1.0"));
    ui.set_confirm_glyph(raw("A"));
    ui.set_back_glyph(raw("B"));

    // Home
    ui.set_status_text(s("Ready"));
    ui.set_status_detail(s("Game files checked 2 minutes ago."));
    ui.set_status_kind(0);
    ui.set_play_label(s("Play"));
    ui.set_play_enabled(true);
    ui.set_has_setup(true);
    ui.set_menu(model(
        ["Display", "Graphics", "Sound", "Controls", "Cheats", "Multiplayer", "Mods", "Compile Shaders", "Updates"]
            .iter()
            .map(|l| MenuItem { key: raw(&l.to_lowercase()), label: s(l), enabled: true })
            .collect(),
    ));
    ui.set_playing(false);
    ui.set_update_notice(s(""));

    // Updates
    ui.set_upd_installed(s("Installed: version 1.2.0"));
    ui.set_upd_latest(s("Latest: version 1.3.0"));
    ui.set_upd_checked(s("Last checked: 5 minutes ago"));
    ui.set_upd_busy(0);
    ui.set_upd_install_label(s("Install version 1.3.0"));
    ui.set_upd_release_title(s("Version 1.3.0"));
    ui.set_upd_release_notes(s(
        "- Fixed a crash when loading a saved game\n- Better frame pacing on Steam Deck\n- New graphics preset \"Handheld\"",
    ));
    ui.set_upd_auto_value(s("On"));
    ui.set_upd_has_experimental(true);
    ui.set_upd_experimental_value(s("Off"));
    ui.set_upd_backup_label(s("Go back to version 1.1.0"));
    ui.set_upd_restart(true);

    // Diagnostics
    ui.set_diag_summary(s("2 checks passed, 1 warning."));
    ui.set_diag_items(model(vec![
        CheckRow { label: s("Game files"), detail: s("All 1,204 files match."), level: 0 },
        CheckRow { label: s("Graphics driver"), detail: s("Vulkan 1.3, driver 24.1"), level: 0 },
        CheckRow { label: s("Free disk space"), detail: s("3.1 GB left on the game's drive."), level: 1 },
    ]));
    ui.set_diag_busy(false);
    ui.set_diag_has_issues(true);
    ui.set_diag_has_shaders(true);
    ui.set_diag_shader_value(s("412 MB"));
    ui.set_diag_has_cache(true);
    ui.set_diag_has_config(true);
    ui.set_diag_has_settings_backup(true);
    ui.set_diag_has_safe_mode(true);
    ui.set_diag_safe_label(s("Start in Safe Mode"));
    ui.set_diag_safe_hint(s("Starts the game once with mods and custom settings off."));
    ui.set_report_text(s(
        "Recomp Hub 0.1.0 on Windows 11 (x86_64)\nGame: Example Game 1.2.0\nGPU: [redacted]\n\nLast game log lines:\n[info] renderer started\n[info] loading save slot 1",
    ));

    // Components
    ui.set_comp_message(s("HD textures is installed. The download matched its checksum, and its license file is in place."));
    ui.set_comp_items(model(vec![
        ComponentItem {
            label: s("HD textures"),
            state: s("Installed"),
            tone: 3,
            detail: s("Sharper textures made from the original ones.\nDownloaded from github.com/example/hd-pack (250 MB).\nFolder: C:\\Games\\Example\\addons\\hd\nLicense: C:\\Games\\Example\\addons\\hd\\LICENSE.txt"),
            action: s("Check files"),
            removable: true,
        },
        ComponentItem {
            label: s("Upscaler library"),
            state: s("Not installed"),
            tone: 0,
            detail: s("Downloaded from github.com/example/upscaler (12.5 MB).\nMade for NVIDIA graphics; this PC has none of them."),
            action: s("Install (12.5 MB)"),
            removable: false,
        },
    ]));

    // Mods
    ui.set_mods_rows(model(vec![
        // The first button that can be pressed has the focus, as the app does
        // (mods_view::focus_target), so the page shows from the top.
        ModRow {
            focus: 1,
            ..mod_row(0, "Texture packs", "Replace the game's textures. Higher in the list wins.", "", "", "Add...", "Open folder")
        },
        mod_row(1, "HD Interface", "Sharper menus and fonts", "On", "", "Up", "Remove"),
        mod_row(1, "Restored Colors", "Original palette", "Off", "Overlaps with HD Interface (3 files)", "Up", "Remove"),
        mod_row(2, "Code mods", "Loaded by the game at start.", "", "", "", ""),
        mod_row(3, "", "", "", "No code mods added yet.", "", ""),
    ]));
    ui.set_mods_has_focus(true);
    ui.set_mods_blocked(s(""));
    ui.set_mods_loading(false);
    ui.set_mods_busy_text(s(""));
    ui.set_mods_message(s("HD Interface was added."));
    ui.set_mods_message_level(3);
    ui.set_mods_confirm_title(s(""));
    ui.set_mods_log_visible(true);
    ui.set_mods_log_note(s("The mod loader's last messages:"));
    ui.set_mods_log_text(s("[mods] 2 packs found\n[mods] HD Interface enabled"));

    // Recomp Options / Multiplayer page
    ui.set_page_title(s("Display"));
    ui.set_page_text(s("The game's own settings, the same ones its in-game menu changes."));
    ui.set_page_blocked(s(""));
    ui.set_page_message(s(""));
    ui.set_page_rows(model(vec![
        page_row(1, "Display", "", "", "", 0),
        // The first setting has the focus, as the app does (options_screens), so its help shows.
        PageRow { focus: true, ..page_row(0, "Resolution", "Width and height of the game window", "1920 x 1080", "", 0) },
        page_row(0, "Frame rate limit", "", "60", "Changed: takes effect at the next start", 1),
        page_row(1, "Audio", "", "", "", 0),
        page_row(0, "Music volume", "", "80%", "", 0),
        page_row(3, "", "", "", "This setting file was written by a newer version of the game.", 2),
    ]));
    ui.set_page_has_focus(true);

    // Choice list, text field, confirm step
    ui.set_pick_title(s("Frame rate limit"));
    ui.set_pick_text(s("Higher limits need a faster computer."));
    ui.set_pick_items(model(vec![
        choice("30", "Steadiest on handhelds"),
        choice("60", "The game's original rate"),
        choice("120", "Smoother on fast displays"),
        choice("Unlimited", ""),
    ]));
    ui.set_pick_selected(1);
    ui.set_text_title(s("Player name"));
    ui.set_text_help(s("Shown to other players in online games."));
    ui.set_text_rule(s("1 to 16 characters: letters, digits, space and - _ ."));
    ui.set_text_value(s("Player One"));
    ui.set_text_preview(s("Saved as: Player One"));
    ui.set_text_preview_level(0);
    ui.set_text_can_save(true);
    ui.set_ask_title(s("Reset all Recomp Options?"));
    ui.set_ask_text(s("6 settings go back to the game's defaults. Your saved games are not changed."));
    ui.set_ask_label(s("Reset"));

    // Setup
    ui.set_setup_steps(model(
        ["Welcome", "Install", "Game files", "Prepare", "Shaders", "Ready"]
            .iter()
            .map(|l| StepItem { label: s(l) })
            .collect(),
    ));
    ui.set_welcome_text(s(
        "Recomp Hub will get Example Game ready in a few short steps.\n\nThe game stays in this folder: C:\\Games\\Example Game\nIt keeps its own data (such as saves and settings) in: C:\\Users\\Player\\AppData\\Roaming\\Example Game",
    ));
    ui.set_input_label(s("Choose your game files"));
    ui.set_input_help(s("Pick the folder or disc image of your own copy of the game."));
    ui.set_chosen_path(s("D:/Games/Example Game/disc.iso"));
    ui.set_verify_state(2);
    ui.set_verify_text(s("Your game files are correct."));
    ui.set_verify_progress(1.0);
    ui.set_prepare_label(s("Prepare the game"));
    ui.set_prepare_state(1);
    ui.set_prepare_progress(0.42);
    ui.set_prepare_text(s("Extracting game files..."));
    ui.set_prepare_detail(s("512 of 1,204 files"));
    ui.set_presets(model(vec![
        choice("Handheld", "Lower resolution, steady 30 FPS"),
        choice("Balanced", "Native resolution, 60 FPS"),
        choice("Quality", "Higher resolution and effects"),
    ]));
    ui.set_selected_preset(1);
    ui.set_graphics_text(s("Choose a starting point. You can change each setting later."));
    ui.set_finish_title(s("Example Game is ready"));
    ui.set_finish_text(s("Everything is set up. Have fun!"));
    ui.set_install_intro(s("Recomp Hub copies the game to the place you choose and checks every file."));
    ui.set_install_path(raw("C:/Users/Player/Games/Example Game"));
    ui.set_install_can_portable(true);
    ui.set_shader_state(1);
    ui.set_shader_progress(0.6);
    ui.set_shader_label(s("About five minutes."));
    ui.set_shader_text(s("Compiling shaders..."));
    ui.set_shader_detail(raw("shader 512 of 854"));

    // Settings and info
    ui.set_can_direct_launch(true);
    ui.set_direct_launch_value(s("Off"));
    ui.set_while_playing_value(s("Minimize"));
    ui.set_reduced_motion_value(s("Off"));
    ui.set_high_contrast_value(s("Off"));
    ui.set_ui_scale_value(s("100%"));
    ui.set_has_game_theme(true);
    ui.set_theme_value(s("Game colors"));
    ui.set_accent_value(s("Theme's own"));
    ui.set_game_art_value(s("On"));
    ui.set_game_art_on(true);
    ui.set_game_art_hint(s("Pictures of the game: from its release, or made by the game from your own game files. They stay on this PC. Background: from the game's release. Logo: none."));
    ui.set_background_value(s("sunset.jpg"));
    ui.set_has_player_background(true);
    ui.set_theme_customized(true);
    ui.set_has_diagnostics(true);
    ui.set_folders(model(vec![
        link("Game folder", "D:/Games/Example Game"),
        link("Saved games", "C:/Users/Player/Documents/Example Game/Saves"),
        link("Logs", "C:/Users/Player/AppData/Local/Recomp Hub/logs"),
    ]));
    ui.set_links(model(vec![link("Project page", "https://example.org/example-game"), link("Report a bug", "")]));
    ui.set_support_visible(true);
    ui.set_support_label(s("Support the port"));
    ui.set_support_message(s("Thank you for playing."));
    ui.set_info_text(s("Example Game, native PC recompilation. Version 1.2.0."));

    // Controller buttons
    let pad = |rows: &[(i32, &str, &str, i32)]| {
        model(
            rows.iter()
                .map(|(index, label, value, button)| PadRow {
                    index: *index,
                    label: s(label),
                    value: raw(value),
                    help: s(if *index == 0 { "Hold to aim, let go to lower the weapon." } else { "" }),
                    button: *button,
                    enabled: true,
                })
                .collect(),
        )
    };
    ui.set_pad_left(pad(&[
        (0, "Aim", "LT", 6),
        (1, "Previous item", "LB", 4),
        (2, "Map", "View", 8),
        (3, "Walk slowly", "LS", 10),
        (4, "Look up", "D-pad ↑", 12),
        (5, "Look down", "D-pad ↓", 13),
        (6, "Look left", "D-pad ←", 14),
        (7, "Look right", "D-pad →", 15),
    ]));
    ui.set_pad_right(pad(&[
        (8, "Fire", "RT", 7),
        (9, "Next item", "RB", 5),
        (10, "Pause", "Menu", 9),
        (11, "Center the camera", "RS", 11),
        (12, "Jump", "A", 0),
        (13, "Draw or put away the weapon", "B", 1),
        (14, "Attack", "X", 2),
        (15, "Crouch", "X", 2),
    ]));
    ui.set_pad_can_reset(true);
    ui.set_pad_text(s("Choose an action, then press the button for it on your controller."));
    ui.set_pad_shared(s("X is used for: Attack, Crouch."));

    // File browser
    ui.set_browse_title(s("Choose the game folder"));
    ui.set_browse_path(s("D:/Games"));
    ui.set_browse_rows(model(vec![
        BrowseRow { label: s("Use this folder"), detail: s("D:/Games"), kind: 2 },
        BrowseRow { label: s("Up one folder"), detail: s(""), kind: 3 },
        BrowseRow { label: s("Example Game"), detail: s(""), kind: 0 },
        BrowseRow { label: s("Other Game"), detail: s(""), kind: 0 },
        BrowseRow { label: s("disc.iso"), detail: s("1.4 GB"), kind: 1 },
    ]));
    ui.set_browse_selected(2);
    ui.set_browse_hint(s("Confirm opens a folder. Choose \"Use this folder\" when you are in the right one."));

    // No game
    ui.set_no_game_text(s(
        "Recomp Hub did not find a game next to it. Choose the folder of a game that ships a Recomp Hub manifest.",
    ));
    ui.set_toast(s(""));

    // Phase 5: settings rows, About, the open-a-link step, licenses, the on-screen keyboard
    ui.set_pad_style(1);
    ui.set_language_value(s("System (English)"));
    ui.set_hub_support_visible(true);
    ui.set_support_links_value(s("On"));
    ui.set_support_links_on(true);
    ui.set_has_game_sounds(true);
    ui.set_sound_volume_value(s("50%"));
    ui.set_sounds_hint(s("Sounds the game makes from your game files. 3 of 4 are ready."));
    ui.set_about_version(raw("0.1.0"));
    ui.set_about_commit(s("local build"));
    ui.set_about_platform(raw("Windows x86_64"));
    ui.set_about_source_url(raw("https://github.com/example/recomp-hub"));
    ui.set_link_title(s("Support the port"));
    ui.set_link_url(raw("https://example.org/support"));
    ui.set_link_qr(crate::qr::image("https://example.org/support").unwrap());
    ui.set_link_has_qr(true);
    ui.set_link_kofi(true);
    ui.set_notices_text(s(
        "THIRD-PARTY SOFTWARE NOTICES\n\nslint 1.19.1 (GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0)\n\nserde 1.0 (MIT OR Apache-2.0)\n...",
    ));
    let rule = hub_core::options::TextRule::parse("letters digits space - _ .", 16).expect("fixture rule");
    ui.set_kb_rows(keyboard_rows(&crate::ui_logic::keyboard_layout(&rule)));
    ui.set_kb_focus(0);
}

/// The keyboard's rows as the app builds them (lower case, Shift off).
fn keyboard_rows(rows: &[Vec<crate::ui_logic::KeyKind>]) -> ModelRc<KeyRow> {
    let mut index = 0;
    model(
        rows.iter()
            .map(|row| KeyRow {
                keys: model(
                    row.iter()
                        .map(|key| {
                            index += 1;
                            KeyCap {
                                // Already in the thread's language (tr! in key_label).
                                label: raw(&crate::ui_logic::key_label(*key, false)),
                                index: index - 1,
                                wide: !matches!(key, crate::ui_logic::KeyKind::Char(_)),
                                primary: *key == crate::ui_logic::KeyKind::Done,
                            }
                        })
                        .collect(),
                ),
            })
            .collect(),
    )
}

fn new_window(w: u32, h: u32, scale: u32) -> AppWindow {
    init_platform();
    let ui = AppWindow::new().expect("AppWindow is created on the testing backend");
    fill(&ui);
    set_window_size(&ui, w, h, scale);
    settle();
    ui
}

// -------------------------------------------------------------------------------- snapshots

fn write_png(path: &std::path::Path, image: &slint::SharedPixelBuffer<slint::Rgba8Pixel>) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| format!("{}: {e}", path.display()))?;
    writer.write_image_data(image.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    writer.finish().map_err(|e| format!("{}: {e}", path.display()))
}

/// Render every shot at the given sizes for each locale. Returns the written paths.
fn render_snapshots(locales: &[String], sizes: &[(u32, u32, u32)]) -> Result<Vec<PathBuf>, String> {
    let root = snapshot_root();
    let mut written = Vec::new();
    for locale in locales {
        let dir = root.join(locale);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for &(w, h, scale) in sizes {
            // Text the fixture builds with the app's own functions (keyboard keys) is made in
            // the locale's language; this thread only.
            let language = hub_i18n::set_thread_language((locale != "en").then_some(locale.as_str()));
            FIXTURE_LANGUAGE.set(language);
            let ui = new_window(w, h, scale);
            // Interface size "Automatic", the default for new settings (1920x1080 shows at 135%).
            ui.global::<Theme>().set_auto_scale(true);
            FIXTURE_LANGUAGE.set(None);
            hub_i18n::set_thread_language(None);
            select_locale(locale)?;
            for shot in SHOTS {
                show(&ui, shot);
                let image = ui
                    .window()
                    .take_snapshot()
                    .map_err(|e| format!("{} at {}: rendering failed: {e}", shot.name, size_label(w, h, scale)))?;
                if image.width() != w * scale || image.height() != h * scale {
                    return Err(format!(
                        "{} at {}: image is {}x{}",
                        shot.name,
                        size_label(w, h, scale),
                        image.width(),
                        image.height()
                    ));
                }
                let path = dir.join(format!("{}-{}.png", shot.name, size_label(w, h, scale)));
                write_png(&path, &image)?;
                written.push(path);
            }
        }
    }
    Ok(written)
}

/// Render every shot at `SIZES[index]`. One test per size, so the sizes render in parallel
/// (each test thread has its own Slint platform).
fn snapshot_size(index: usize) {
    let locales = locales();
    let size = SIZES[index];
    let written = render_snapshots(&locales, &[size]).unwrap_or_else(|e| panic!("layout snapshot failed: {e}"));
    assert_eq!(written.len(), locales.len() * SHOTS.len());
    for path in &written {
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        assert!(len > 0, "{} is empty", path.display());
    }
    println!("{} snapshots in {}", written.len(), snapshot_root().display());
}

#[test]
fn snapshots_1280x800() {
    snapshot_size(0);
}

#[test]
fn snapshots_1920x1080() {
    snapshot_size(1);
}

#[test]
fn snapshots_1180x780_at_2x() {
    snapshot_size(2);
}

#[test]
fn snapshots_800x600() {
    snapshot_size(3);
}

#[test]
fn snapshots_2560x1080() {
    snapshot_size(4);
}

#[test]
fn every_size_has_a_snapshot_test() {
    // A new entry in SIZES needs its own snapshots_* test above.
    assert_eq!(SIZES.len(), 5);
}

/// Every `if root.screen == N` in ui/app.slint has a shot, so a new screen cannot be left out.
#[test]
fn shots_cover_every_screen_of_the_window() {
    let source = include_str!("../ui/app.slint");
    let mut ids: Vec<i32> = source
        .match_indices("root.screen == ")
        .filter_map(|(at, pat)| {
            let rest = &source[at + pat.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    assert!(!ids.is_empty(), "no screen ids found in ui/app.slint");
    let missing: Vec<i32> = ids.iter().copied().filter(|id| !SHOTS.iter().any(|s| s.screen == *id)).collect();
    assert!(missing.is_empty(), "screens without a snapshot shot in ui_harness::SHOTS: {missing:?}");
}

// ---------------------------------------------------------------------------- accessibility

/// Roles a player activates: they must have a label a screen reader can say.
fn is_button_like(role: AccessibleRole) -> bool {
    matches!(
        role,
        AccessibleRole::Button
            | AccessibleRole::Checkbox
            | AccessibleRole::Combobox
            | AccessibleRole::Switch
            | AccessibleRole::RadioButton
            | AccessibleRole::Tab
            | AccessibleRole::ListItem
            | AccessibleRole::Slider
            | AccessibleRole::Spinbox
    )
}

/// Roles that name what an input element inside them is for (a control, a text field, a list,
/// a labeled scrolling region), so the input elements inside need no role of their own. Plain
/// text and none do not.
fn is_covering_role(role: AccessibleRole) -> bool {
    !matches!(role, AccessibleRole::None | AccessibleRole::Text)
}

const INTERACTIVE_TYPES: &[&str] = &["TouchArea", "FocusScope", "TextInput"];

#[derive(Clone, Debug)]
struct Element {
    type_name: String,
    /// Type names and bases of every element of the item (a component used in another one).
    types: Vec<String>,
    id: String,
    role: AccessibleRole,
    label: Option<String>,
    /// `accessible-enabled` (true when the element does not set it).
    enabled: bool,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Element {
    fn contains(&self, other: &Element) -> bool {
        const SLACK: f32 = 0.5;
        other.x >= self.x - SLACK
            && other.y >= self.y - SLACK
            && other.x + other.w <= self.x + self.w + SLACK
            && other.y + other.h <= self.y + self.h + SLACK
    }

    fn is_interactive(&self) -> bool {
        INTERACTIVE_TYPES.contains(&self.type_name.as_str())
    }

    fn is_a(&self, type_name: &str) -> bool {
        self.types.iter().any(|t| t == type_name)
    }

    fn describe(&self) -> String {
        let id = if self.id.is_empty() { "(no id)" } else { self.id.as_str() };
        format!("{} {id} at {:.0},{:.0} {:.0}x{:.0}", self.type_name, self.x, self.y, self.w, self.h)
    }
}

/// All visible elements of the window. An item that is the root of nested components appears
/// as several elements in a row (the outermost first); only the first one of such a run is kept,
/// because the role and label belong to the item.
fn elements(ui: &AppWindow) -> Vec<Element> {
    let mut out: Vec<Element> = Vec::new();
    let mut last_key: Option<(i64, i64, i64, i64, AccessibleRole)> = None;
    ui.root_element().visit_descendants(|e: ElementHandle| {
        let pos = e.absolute_position();
        let size = e.size();
        let role = e.accessible_role().unwrap_or(AccessibleRole::None);
        let key = (
            (pos.x * 4.0) as i64,
            (pos.y * 4.0) as i64,
            (size.width * 4.0) as i64,
            (size.height * 4.0) as i64,
            role,
        );
        let type_name = e.type_name().map(|t| t.to_string()).unwrap_or_default();
        let mut types = vec![type_name.clone()];
        types.extend(e.bases().into_iter().flatten().map(|t| t.to_string()));
        let label = e.accessible_label().map(|t| t.to_string());
        let same_item = last_key == Some(key) && !INTERACTIVE_TYPES.contains(&type_name.as_str());
        last_key = Some(key);
        match out.last_mut() {
            Some(last) if same_item => {
                last.types.extend(types);
                if last.label.is_none() {
                    last.label = label;
                }
            }
            _ => out.push(Element {
                type_name,
                types,
                id: e.id().map(|t| t.to_string()).unwrap_or_default(),
                role,
                label,
                enabled: e.accessible_enabled().unwrap_or(true),
                x: pos.x,
                y: pos.y,
                w: size.width,
                h: size.height,
            }),
        }
        ControlFlow::<()>::Continue(())
    });
    out
}

/// Element types and ids come from the Slint compiler's debug info; without it the queries see
/// nothing and every check would pass vacuously.
fn require_debug_info(all: &[Element], screen: &str) {
    assert!(
        all.iter().any(|e| !e.type_name.is_empty()),
        "no element types visible on {screen}: the Slint UI was compiled without debug info. \
         build.rs must enable it for debug builds (CompilerConfiguration::with_debug_info), \
         or build with SLINT_EMIT_DEBUG_INFO=1"
    );
}

#[derive(Default, Debug)]
struct A11yResult {
    unlabeled: Vec<String>,
    missing_role: Vec<String>,
    /// Text-role elements with an empty label: a screen reader stops on a nameless text.
    empty_text: Vec<String>,
    roles: usize,
}

/// Checks the elements of one screen. A control made of several input elements with the same
/// bounds (a TouchArea and a FocusScope) counts once in `missing_role`.
fn check_elements(all: &[Element]) -> A11yResult {
    let mut result = A11yResult::default();
    let mut missing_rects: Vec<&Element> = Vec::new();
    for e in all {
        if e.role != AccessibleRole::None {
            result.roles += 1;
        }
        if is_button_like(e.role) && e.label.as_deref().is_none_or(|l| l.trim().is_empty()) {
            result.unlabeled.push(e.describe());
        }
        if e.role == AccessibleRole::Text && e.label.as_deref().is_none_or(|l| l.trim().is_empty()) {
            result.empty_text.push(e.describe());
        }
        if e.is_interactive() {
            // Covered: the element itself, or an element around it, has a role and a label.
            let labeled = |c: &Element| is_covering_role(c.role) && c.label.as_deref().is_some_and(|l| !l.trim().is_empty());
            let covered = all.iter().any(|c| labeled(c) && c.contains(e));
            let same_control = missing_rects.iter().any(|m| m.contains(e) && e.contains(m));
            if !covered && !same_control {
                missing_rects.push(e);
                result.missing_role.push(e.describe());
            }
        }
    }
    result
}

/// Interactive elements without a role and label allowed per shot: none (phase 5 gave every
/// control one; the ratchet of phase 4 reached 0).
const MISSING_ROLE_BASELINE: usize = 0;

/// The element queries skip what a scrolling page clips away, so the checks use a window tall
/// enough for every page to fit without scrolling (the interface size stays 100%).
const CHECK_SIZE: (u32, u32) = (1280, 2400);

#[test]
fn accessibility_roles_and_labels() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    let mut report = String::from(
        "Accessibility check (ui_harness), fixture state, 1280x2400 (no page scrolls), English.\n\
         unlabeled: elements with a button-like role and no label (must be 0)\n\
         empty-text: text elements with an empty name (must be 0)\n\
         missing-role: TouchArea/FocusScope/TextInput without a role and not inside a control\n\n",
    );
    let mut failures = Vec::new();
    let (mut total_missing, mut total_roles) = (0, 0);
    for shot in SHOTS {
        show(&ui, shot);
        let all = elements(&ui);
        require_debug_info(&all, shot.name);
        let result = check_elements(&all);
        let _ = writeln!(
            report,
            "{:<18} elements {:>4}  with role {:>3}  unlabeled {:>2}  empty-text {:>2}  missing-role {:>3}",
            shot.name,
            all.len(),
            result.roles,
            result.unlabeled.len(),
            result.empty_text.len(),
            result.missing_role.len()
        );
        for item in &result.unlabeled {
            let _ = writeln!(report, "    unlabeled: {item}");
        }
        for item in &result.empty_text {
            let _ = writeln!(report, "    empty-text: {item}");
        }
        if !result.empty_text.is_empty() {
            failures.push(format!("{}: text elements with an empty name: {:?}", shot.name, result.empty_text));
        }
        for item in &result.missing_role {
            let _ = writeln!(report, "    missing-role: {item}");
        }
        total_missing += result.missing_role.len();
        total_roles += result.roles;
        if !result.unlabeled.is_empty() {
            failures.push(format!("{}: button-like elements without a label: {:?}", shot.name, result.unlabeled));
        }
        let allowed = MISSING_ROLE_BASELINE;
        if result.missing_role.len() > allowed {
            failures.push(format!(
                "{}: {} interactive elements without a role (allowed {allowed}): {:?}",
                shot.name,
                result.missing_role.len(),
                result.missing_role
            ));
        }
    }
    let _ = writeln!(report, "\ntotal: missing-role {total_missing}, elements with a role {total_roles}");
    let root = snapshot_root();
    let _ = std::fs::create_dir_all(&root);
    let _ = std::fs::write(root.join("accessibility.txt"), &report);
    println!("{report}");
    assert!(failures.is_empty(), "accessibility check failed:\n{}", failures.join("\n"));
}

// -------------------------------------------------------------------------------- focus order

/// The label a screen reader would say for the HubButton at `e`: its accessible label, else the
/// first text inside it.
fn button_label(e: &Element, all: &[Element]) -> String {
    if let Some(label) = e.label.as_deref().filter(|l| !l.trim().is_empty()) {
        return label.to_string();
    }
    all.iter()
        .filter(|t| t.role == AccessibleRole::Text && e.contains(t))
        .find_map(|t| t.label.clone().filter(|l| !l.trim().is_empty()))
        .unwrap_or_default()
}

/// HubButtons in reading order (rows top to bottom, then left to right).
fn buttons_in_reading_order(all: &[Element]) -> Vec<Element> {
    let mut buttons: Vec<Element> = all.iter().filter(|e| e.is_a("HubButton")).cloned().collect();
    buttons.sort_by(|a, b| {
        if (a.y - b.y).abs() < 4.0 { a.x.total_cmp(&b.x) } else { a.y.total_cmp(&b.y) }
    });
    buttons
}

/// The label of the button that has the focus (HubButton reports its position in Theme.focus-*).
/// A button focused as its screen appears may report its position during the screen's 8u entry
/// slide, so a vertical difference up to that is accepted (buttons are further apart).
fn focused_label(ui: &AppWindow, all: &[Element]) -> Option<String> {
    let theme = ui.global::<Theme>();
    let (fx, fy) = (theme.get_focus_x(), theme.get_focus_y());
    all.iter()
        .filter(|e| e.is_a("HubButton"))
        .filter(|e| (e.x - fx).abs() < 0.5 && (e.y - fy).abs() <= 8.5)
        .min_by(|a, b| (a.y - fy).abs().total_cmp(&(b.y - fy).abs()))
        .map(|e| button_label(e, all))
}

fn press(ui: &AppWindow, key: Key) {
    let text: SharedString = key.into();
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    settle();
}

/// Tab walks the buttons of a screen once, in reading order, starting at the first one, and
/// comes back to the start. Home has two columns: the menu, then Exit and what is below it.
fn assert_tab_order(screen: i32, first_label: &str) {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    // Enter the screen after the window has its size, so autofocus happens in the final layout.
    ui.set_screen(-1);
    settle();
    ui.set_screen(screen);
    settle();
    let all = elements(&ui);
    require_debug_info(&all, &format!("screen {screen}"));
    let mut buttons = buttons_in_reading_order(&all);
    if screen == 0 {
        // Stable: the rows stay in order inside each column.
        buttons.sort_by_key(|b| b.x > CHECK_SIZE.0 as f32 / 2.0);
    }
    let expected: Vec<String> = buttons.iter().map(|b| button_label(b, &all)).collect();
    assert!(expected.len() >= 2, "screen {screen}: too few buttons found: {expected:?}");
    assert_eq!(expected[0], first_label, "screen {screen}: reading order {expected:?}");
    assert!(expected.iter().all(|l| !l.is_empty()), "screen {screen}: a button without text: {expected:?}");

    // The autofocused button does not report itself (its `changed focused` handler does not run
    // for the focus it takes in `init`), so the walk is checked from the first Tab on: it must
    // visit the second button through the last and then come back to the first one, which is
    // where the focus started.
    let mut seen = Vec::new();
    for _ in 0..expected.len() {
        let serial = ui.global::<Theme>().get_focus_serial();
        press(&ui, Key::Tab);
        assert_ne!(serial, ui.global::<Theme>().get_focus_serial(), "screen {screen}: Tab did not move the focus");
        // Scrolling pages move their content to follow the focus: read the positions again.
        let all = elements(&ui);
        seen.push(focused_label(&ui, &all).unwrap_or_default());
    }
    let mut cycle: Vec<String> = expected[1..].to_vec();
    cycle.push(expected[0].clone());
    assert_eq!(seen, cycle, "screen {screen}: focus order differs from reading order {expected:?}");
}

/// One mouse click on a button that does not have the focus presses it. A FocusScope drawn over
/// the TouchArea took the first click to gain the focus (Slint's default `focus-on-click`), so
/// every button needed two clicks; seen in a real window on 2026-12-19.
#[test]
fn one_click_presses_an_unfocused_button() {
    use slint::platform::PointerEventButton;
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    ui.set_screen(-1);
    settle();
    ui.set_screen(0);
    settle();
    let presses = std::rc::Rc::new(Cell::new(0));
    let counter = presses.clone();
    // What Focus.current says when the button's handler runs: Rust reads it as the screen is
    // left, so a button pressed with the mouse must already be recorded there.
    let recorded = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let record = recorded.clone();
    let weak = ui.as_weak();
    ui.global::<crate::Nav>().on_sound(move |cue| {
        if cue == 1 {
            counter.set(counter.get() + 1);
            if let Some(ui) = weak.upgrade() {
                *record.borrow_mut() = ui.global::<Focus>().get_current().to_string();
            }
        }
    });
    let all = elements(&ui);
    require_debug_info(&all, "home");
    let buttons: Vec<&Element> = all.iter().filter(|e| e.is_a("HubButton") && e.enabled).collect();
    assert!(buttons.len() >= 2, "home: too few buttons: {}", buttons.len());
    // Play takes the focus as the screen appears; click the last one of the lowest row.
    let target = buttons.iter().max_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x))).unwrap();
    let position = slint::LogicalPosition::new(target.x + target.w / 2.0, target.y + target.h / 2.0);
    let serial = ui.global::<Theme>().get_focus_serial();
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    settle();
    assert_eq!(presses.get(), 1, "one click on {} did not press it", button_label(target, &all));
    assert_ne!(serial, ui.global::<Theme>().get_focus_serial(), "the clicked button did not take the focus");
    // That is Recomp Hub's own support button.
    assert_eq!(recorded.borrow().as_str(), "home.coffee", "the clicked button was not recorded for focus restoration");
}

#[test]
fn focus_order_home() {
    assert_tab_order(0, "Play");
}

#[test]
fn focus_order_settings() {
    assert_tab_order(2, "Skip the launcher");
}

/// Controls that take the focus in the Tab chain and report where they are (Theme.focus-*):
/// enabled HubButtons and ScrollBoxes, in the window's element order (Slint's focus chain).
fn focus_stops(all: &[Element]) -> Vec<Element> {
    all.iter().filter(|e| (e.is_a("HubButton") && e.enabled) || e.is_a("ScrollBox")).cloned().collect()
}

/// The index in `stops` of the control that reported the focus last (a control focused while
/// its screen appears may report up to 8 px off, during the entry slide).
fn focused_stop(ui: &AppWindow, stops: &[Element]) -> Option<usize> {
    let theme = ui.global::<Theme>();
    let (fx, fy) = (theme.get_focus_x(), theme.get_focus_y());
    stops
        .iter()
        .enumerate()
        .filter(|(_, e)| (e.x - fx).abs() < 0.5 && (e.y - fy).abs() <= 8.5)
        .min_by(|(_, a), (_, b)| (a.y - fy).abs().total_cmp(&(b.y - fy).abs()))
        .map(|(i, _)| i)
}

/// Presses `key` until the focus moves to another control (a ScrollBox scrolls its text first).
/// Returns the control's index, or None when the focus never moves (lost or trapped).
fn step_focus(ui: &AppWindow, key: Key) -> Option<usize> {
    for _ in 0..60 {
        let serial = ui.global::<Theme>().get_focus_serial();
        press(ui, key);
        if serial != ui.global::<Theme>().get_focus_serial() {
            let all = elements(ui);
            return focused_stop(ui, &focus_stops(&all));
        }
    }
    None
}

/// Screens whose focus does not walk a chain of buttons: the file browser's list keeps Tab and
/// the directions for moving its selection (Escape leaves), and the text field's TextInput does
/// not report its position (its Up/Down/Escape are checked by hand in ui/app.slint).
const OWN_FOCUS_HANDLING: &[&str] = &["browser", "text-field"];

/// Every screen: Tab visits every enabled control exactly once, in the window's element order,
/// and comes back to where it started; Shift+Tab walks the same chain backwards. Controller
/// directions become the same Tab / Shift+Tab (Nav.move), so this is also the controller order.
#[test]
fn focus_chain_is_complete_on_every_screen() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    let mut failures = Vec::new();
    for shot in SHOTS.iter().filter(|s| !OWN_FOCUS_HANDLING.contains(&s.name)) {
        ui.global::<Focus>().set_restore(s(""));
        ui.set_screen(-1);
        settle();
        show(&ui, shot);
        let all = elements(&ui);
        require_debug_info(&all, shot.name);
        let stops = focus_stops(&all);
        let names: Vec<String> = stops.iter().map(|b| button_label(b, &all)).collect();
        if stops.is_empty() {
            failures.push(format!("{}: nothing can take the focus", shot.name));
            continue;
        }
        let n = stops.len();
        if n == 1 {
            // One control (the others are disabled while a task runs): Tab keeps it focused.
            continue;
        }
        let forward: Vec<Option<usize>> = (0..n).map(|_| step_focus(&ui, Key::Tab)).collect();
        let backward: Vec<Option<usize>> = (0..n).map(|_| step_focus(&ui, Key::Backtab)).collect();
        // After n Tabs the focus is back on the control it started on (the autofocused one).
        let Some(start) = forward[n - 1] else {
            failures.push(format!("{}: Tab lost the focus: {forward:?} over {names:?}", shot.name));
            continue;
        };
        let expected_forward: Vec<Option<usize>> = (1..=n).map(|j| Some((start + j) % n)).collect();
        let expected_backward: Vec<Option<usize>> = (1..=n).map(|j| Some((start + n * 2 - j) % n)).collect();
        if forward != expected_forward {
            failures.push(format!("{}: Tab order {forward:?}, expected {expected_forward:?} over {names:?}", shot.name));
        }
        if backward != expected_backward {
            failures.push(format!("{}: Shift+Tab order {backward:?}, expected {expected_backward:?} over {names:?}", shot.name));
        }
    }
    assert!(failures.is_empty(), "focus chain problems:\n{}", failures.join("\n"));
}

/// A scrolling page cuts off what is drawn past its edge, and a focused button grows by 2%
/// (`transform-scale` in HubButton): without side room its outline lost both ends on the
/// Diagnostics screen (2026-12-19).
#[test]
fn scrolling_pages_leave_room_for_the_focus_outline() {
    let mut failures = Vec::new();
    let mut checked = 0;
    // One column (CHECK_SIZE is tall) and the normal wide layout.
    for (shot, (w, h)) in SHOTS.iter().flat_map(|s| [(s, (CHECK_SIZE.0, CHECK_SIZE.1)), (s, (1280, 800))]) {
        let ui = new_window(w, h, 1);
        show(&ui, shot);
        let all = elements(&ui);
        require_debug_info(&all, shot.name);
        for page in all.iter().filter(|e| e.is_a("ScrollPage")) {
            let inside = |b: &&Element| {
                let middle = b.x + b.w / 2.0;
                middle > page.x && middle < page.x + page.w
            };
            for b in all.iter().filter(|e| e.is_a("HubButton")).filter(inside) {
                checked += 1;
                let grows = b.w * 0.01;
                if b.x - grows < page.x || b.x + b.w + grows > page.x + page.w {
                    failures.push(format!("{} {w}x{h}: {} in {}", shot.name, b.describe(), page.describe()));
                }
            }
        }
    }
    assert!(checked > 20, "only {checked} buttons found in scrolling pages");
    assert!(failures.is_empty(), "focus outline cut off:\n{}", failures.join("\n"));
}

/// The text field: the field has the focus first, Tab goes on to Save (when it may save) and
/// Cancel and back to the field; Escape in the field goes back (Nav.back).
#[test]
fn text_field_focus_and_keys() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    ui.set_text_can_save(true);
    show(&ui, &shot("text-field", 13));
    assert!(ui.get_text_focused(), "the field takes the focus when the screen opens");
    press(&ui, Key::Tab);
    assert!(!ui.get_text_focused());
    let all = elements(&ui);
    assert_eq!(focused_label(&ui, &all).as_deref(), Some("Save"));
    press(&ui, Key::Tab);
    let all = elements(&ui);
    assert_eq!(focused_label(&ui, &all).as_deref(), Some("Cancel"));
    press(&ui, Key::Tab);
    assert!(ui.get_text_focused(), "Tab from Cancel returns to the field");
    press(&ui, Key::Backtab);
    let all = elements(&ui);
    assert_eq!(focused_label(&ui, &all).as_deref(), Some("Cancel"));
}

/// A new screen slides in (8u, Theme.anim) when motion is on, and is in place at once under
/// reduced motion; the focused button's lift (scale 1.02) is off too.
#[test]
fn reduced_motion_shows_screens_in_place() {
    // Where Settings' heading is shortly after the screen was entered, and once settled.
    let heading_y = |reduced: bool| -> (f32, f32) {
        let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
        ui.global::<Theme>().set_reduced_motion(reduced);
        ui.set_screen(-1);
        settle();
        ui.set_screen(2);
        let y = || {
            ElementHandle::find_by_accessible_label(&ui, "Recomp Hub Settings").next().expect("Settings heading").absolute_position().y
        };
        // The entry starts 10 ms after the change and lasts Theme.anim (160 ms).
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
        let early = y();
        settle();
        (early, y())
    };
    let (early, settled) = heading_y(false);
    assert!(early - settled > 1.0, "motion on: the screen slides in ({early} -> {settled})");
    let (early, settled) = heading_y(true);
    assert!((early - settled).abs() < 0.01, "reduced motion: the screen is in place at once ({early} -> {settled})");
}

/// A game without a subtitle and an empty prompt footer leave no nameless text behind, and the
/// prompt glyphs are not read (their key caps are decoration; "Select" / "Back" are the words).
#[test]
fn optional_texts_and_glyphs_are_not_read_empty() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    ui.set_game_subtitle(s(""));
    ui.set_footer(s(""));
    ui.set_confirm_glyph(raw("Enter"));
    ui.set_back_glyph(raw("Esc"));
    for shot in [shot("home", 0), shot("settings", 2)] {
        show(&ui, &shot);
        let all = elements(&ui);
        require_debug_info(&all, shot.name);
        let result = check_elements(&all);
        assert!(result.empty_text.is_empty(), "{}: {:?}", shot.name, result.empty_text);
        let glyphs: Vec<&Element> = all.iter().filter(|e| e.is_a("Glyph")).collect();
        assert_eq!(glyphs.len(), 2, "{}: two prompt glyphs", shot.name);
        // The key cap grows with its label: "Enter" was cut to "Ent" at the 30u minimum.
        let widest = glyphs.iter().map(|g| g.w).fold(0.0_f32, f32::max);
        let narrowest = glyphs.iter().map(|g| g.w).fold(f32::MAX, f32::min);
        assert!(widest > narrowest + 5.0 && widest >= 45.0, "{}: the Enter key cap is {widest} wide, Esc {narrowest}", shot.name);
        for g in glyphs {
            assert_eq!(g.role, AccessibleRole::None, "{}: a glyph has no role", shot.name);
            let read: Vec<String> = all.iter().filter(|e| e.role != AccessibleRole::None && g.contains(e) && !std::ptr::eq(*e, g)).map(Element::describe).collect();
            assert!(read.is_empty(), "{}: parts of a glyph are read: {read:?}", shot.name);
        }
        for word in ["Enter", "Esc"] {
            assert!(!all.iter().any(|e| e.role == AccessibleRole::Text && e.label.as_deref() == Some(word)), "{}: key cap {word:?} is read", shot.name);
        }
    }
}

/// Screen-reader data of HubButton: label, description (hint), value, checked state for on/off
/// rows, enabled, and a default action that does what a press does (only when enabled).
#[test]
fn buttons_expose_state_and_default_action() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    ui.set_reduced_motion_on(true);
    show(&ui, &shot("settings", 2));
    let find = |label: &str| -> ElementHandle {
        ElementHandle::find_by_accessible_label(&ui, label).next().unwrap_or_else(|| panic!("no element labeled {label:?}"))
    };
    let motion = find("Reduced motion");
    assert_eq!(motion.accessible_role(), Some(AccessibleRole::Button));
    assert_eq!(motion.accessible_checkable(), Some(true));
    assert_eq!(motion.accessible_checked(), Some(true));
    assert_eq!(motion.accessible_enabled(), Some(true));
    let size = find("Interface size");
    assert!(size.accessible_description().is_some_and(|d| d.contains("Automatic")), "the hint is the description");
    assert!(size.accessible_value().is_some_and(|v| !v.is_empty()), "the value is exposed");
    assert_eq!(size.accessible_checkable(), Some(false), "not an on/off row");

    let pressed = std::rc::Rc::new(Cell::new(0));
    let p = pressed.clone();
    ui.on_open_about(move || p.set(p.get() + 1));
    find("About Recomp Hub").invoke_accessible_default_action();
    assert_eq!(pressed.get(), 1, "the default action presses the button");

    // A disabled button reports it and its default action does nothing.
    let played = std::rc::Rc::new(Cell::new(0));
    let p = played.clone();
    ui.on_play(move || p.set(p.get() + 1));
    ui.set_play_enabled(false);
    show(&ui, &shot("home", 0));
    let play = ElementHandle::find_by_accessible_label(&ui, &ui.get_play_label()).next().expect("Play");
    assert_eq!(play.accessible_enabled(), Some(false));
    play.invoke_accessible_default_action();
    assert_eq!(played.get(), 0);
}

// ------------------------------------------------------------------------------- unit tests

#[test]
fn reading_order_sorts_rows_then_columns() {
    let at = |x: f32, y: f32, label: &str| Element {
        type_name: "HubButton".into(),
        types: vec!["HubButton".into()],
        id: String::new(),
        role: AccessibleRole::Button,
        label: Some(label.into()),
        enabled: true,
        x,
        y,
        w: 10.0,
        h: 10.0,
    };
    let all = vec![at(200.0, 101.0, "c"), at(0.0, 0.0, "a"), at(0.0, 100.0, "b")];
    let order: Vec<String> = buttons_in_reading_order(&all).iter().map(|b| b.label.clone().unwrap()).collect();
    assert_eq!(order, ["a", "b", "c"]);
}

#[test]
fn check_flags_unlabeled_buttons_and_uncovered_inputs() {
    let el = |type_name: &str, role: AccessibleRole, label: Option<&str>, x: f32, w: f32| Element {
        type_name: type_name.into(),
        types: vec![type_name.into()],
        id: String::new(),
        role,
        label: label.map(String::from),
        enabled: true,
        x,
        y: 0.0,
        w,
        h: 50.0,
    };
    let all = vec![
        // A labeled button with its touch area inside: fine.
        el("HubButton", AccessibleRole::Button, Some("Play"), 0.0, 100.0),
        el("TouchArea", AccessibleRole::None, None, 0.0, 100.0),
        // A button without a label.
        el("HubButton", AccessibleRole::Button, Some(" "), 200.0, 100.0),
        // A touch area that is not part of any control.
        el("TouchArea", AccessibleRole::None, None, 400.0, 100.0),
        // A text input with its own role and label.
        el("TextInput", AccessibleRole::TextInput, Some("Player name"), 600.0, 100.0),
        // A text input with a role but no label: not covered.
        el("TextInput", AccessibleRole::TextInput, None, 800.0, 100.0),
        // A labeled scrolling region covers its focus scope; plain text covers nothing.
        el("ScrollBox", AccessibleRole::Region, Some("Release notes"), 1000.0, 100.0),
        el("FocusScope", AccessibleRole::None, None, 1000.0, 100.0),
        el("Text", AccessibleRole::Text, Some("Hello"), 1200.0, 100.0),
        el("TouchArea", AccessibleRole::None, None, 1200.0, 100.0),
        // A text with nothing to say (an empty header): flagged.
        el("Text", AccessibleRole::Text, Some(""), 1400.0, 100.0),
    ];
    let result = check_elements(&all);
    assert_eq!(result.empty_text.len(), 1, "{:?}", result.empty_text);
    assert!(result.empty_text[0].contains("at 1400,0"));
    assert_eq!(result.unlabeled.len(), 1);
    assert_eq!(result.missing_role.len(), 3, "{:?}", result.missing_role);
    assert!(result.missing_role[0].contains("at 400,0"));
    assert!(result.missing_role[1].contains("at 800,0"));
    assert!(result.missing_role[2].contains("at 1200,0"));
}

/// The window's interface size and breakpoints (ui/theme.slint) agree with the Rust rule
/// (ui_logic), for the snapshot sizes, portrait, and both "Automatic" and manual sizes.
#[test]
fn window_layout_rules_match_ui_logic() {
    init_platform();
    let ui = AppWindow::new().expect("window");
    fill(&ui);
    let cases: &[(u32, u32, bool, f32)] = &[
        (1280, 800, false, 1.0),
        (1920, 1080, false, 1.0),
        (1920, 1080, true, 1.0),
        (2560, 1440, true, 1.0),
        (3840, 2160, true, 1.0),
        (800, 600, false, 1.0),
        (2560, 1080, false, 1.0),
        (3440, 1440, true, 1.0),
        (800, 1280, false, 1.0),
        (1280, 800, false, 1.5),
        (1180, 780, false, 1.25),
        (640, 400, false, 1.0),
    ];
    for &(w, h, auto, manual) in cases {
        let t = ui.global::<Theme>();
        t.set_auto_scale(auto);
        t.set_scale(manual);
        set_window_size(&ui, w, h, 1);
        settle();
        let (wf, hf) = (w as f32, h as f32);
        let chosen = if auto { crate::ui_logic::auto_scale(hf) } else { manual };
        let what = format!("{w}x{h} auto={auto} manual={manual}");
        assert!((t.get_chosen_scale() - chosen).abs() < 1e-4, "{what}: chosen {} vs {chosen}", t.get_chosen_scale());
        let bp = crate::ui_logic::breakpoint(wf, hf, chosen);
        assert_eq!(t.get_compact(), bp == crate::ui_logic::Breakpoint::Compact, "{what}: compact");
        assert_eq!(t.get_ultrawide(), bp == crate::ui_logic::Breakpoint::Ultrawide, "{what}: ultrawide");
        let effective = crate::ui_logic::effective_scale(wf, hf, chosen);
        assert!((t.get_effective_scale() - effective).abs() < 1e-3, "{what}: effective {} vs {effective}", t.get_effective_scale());
        // Ultrawide: content at most 1600u wide, centered.
        if bp == crate::ui_logic::Breakpoint::Ultrawide {
            let side = t.get_side();
            assert!(wf - 2.0 * side <= crate::ui_logic::MAX_CONTENT_WIDTH * effective + 0.5, "{what}: content wider than 1600u");
        }
    }
}

/// A screen shown again focuses the button that left it (Focus.restore), not its first one.
#[test]
fn focus_restore_returns_to_the_button_that_left() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    ui.set_screen(-1);
    settle();
    ui.global::<Focus>().set_restore(s("settings.about"));
    ui.set_screen(2);
    settle();
    let all = elements(&ui);
    assert_eq!(focused_label(&ui, &all).as_deref(), Some("About Recomp Hub"));
    assert_eq!(ui.global::<Focus>().get_current(), "settings.about");
    // Without a key the screen's first button takes the focus.
    ui.global::<Focus>().set_restore(s(""));
    ui.set_screen(-1);
    settle();
    ui.set_screen(2);
    settle();
    let all = elements(&ui);
    assert_eq!(focused_label(&ui, &all).as_deref(), Some("Skip the launcher"));
}

/// Play is disabled while the game runs, so the focus moves on; when the game has ended it is
/// back on Play (it stayed on Game Info, seen with a controller on 2026-12-20). Coming back to
/// Home from another screen still focuses the button that left it.
#[test]
fn play_has_the_focus_again_after_the_game() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    let focused = |ui: &AppWindow| focused_label(ui, &elements(ui));
    let playing = |ui: &AppWindow, on: bool| {
        ui.set_play_enabled(!on);
        ui.set_playing(on);
        settle();
    };
    ui.set_screen(-1);
    settle();
    playing(&ui, true);
    ui.set_screen(0);
    settle();
    assert_eq!(focused(&ui).as_deref(), Some("Game Info"));
    playing(&ui, false);
    assert_eq!(focused(&ui).as_deref(), Some("Play"));

    ui.set_screen(-1);
    settle();
    ui.global::<Focus>().set_restore(s("home.settings"));
    ui.set_screen(0);
    settle();
    assert_eq!(focused(&ui).as_deref(), Some("Settings"));
    ui.global::<Focus>().set_restore(s(""));
    settle();
    assert_eq!(focused(&ui).as_deref(), Some("Settings"));
}

/// A page whose first controls are in sight opens at its top, wherever the focus was before. The
/// options page once opened scrolled, with its title cut off, after a text was saved with the
/// on-screen keyboard (seen on 2026-12-20).
#[test]
fn pages_open_at_their_top() {
    let ui = new_window(1280, 800, 1);
    let heading = |ui: &AppWindow| {
        let all = elements(ui);
        let page = all.iter().find(|e| e.is_a("ScrollPage")).expect("no scrolling page").clone();
        all.iter().find(|e| e.is_a("Heading")).expect("the title is out of sight").y - page.y
    };
    let mut tops = Vec::new();
    // Opened from a screen without a focus, then from the on-screen keyboard's last row.
    for from_keyboard in [false, true] {
        ui.set_screen(-1);
        settle();
        if from_keyboard {
            show(&ui, &Shot { name: "keyboard", screen: 13, setup_page: 0, keyboard: true, art: false });
            press(&ui, Key::DownArrow);
            ui.set_kb_open(false);
        }
        ui.set_screen(11);
        // Frame by frame: the page does not move while it opens either.
        for _ in 0..60 {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
            tops.push(heading(&ui));
        }
        settle();
        tops.push(heading(&ui));
    }
    let padding = tops[0];
    assert!(padding > 20.0, "the title is {padding} below the page's edge");
    assert!(tops.iter().all(|top| (top - padding).abs() < 0.5), "the page moved: {tops:?}");

    // A button further down that takes the focus back is scrolled into sight.
    ui.set_screen(-1);
    settle();
    ui.global::<Focus>().set_restore(s("settings.about"));
    ui.set_screen(2);
    settle();
    let all = elements(&ui);
    let page = all.iter().find(|e| e.is_a("ScrollPage")).expect("no scrolling page");
    let about = all.iter().find(|e| e.is_a("HubButton") && e.label.as_deref() == Some("About Recomp Hub")).expect("About is out of sight");
    assert!(page.contains(about), "{} in {}", about.describe(), page.describe());
}

/// The scroll bar's thumb starts at the top of the page and is at its bottom at the end. It once
/// moved up with the content and out of sight (seen on 2026-12-20).
#[test]
fn scroll_thumb_follows_the_page() {
    let ui = new_window(1280, 800, 1);
    ui.set_screen(-1);
    settle();
    ui.set_screen(2);
    settle();
    let find = |ui: &AppWindow| {
        let all = elements(ui);
        require_debug_info(&all, "settings");
        let page = all.iter().find(|e| e.is_a("ScrollPage")).expect("no scrolling page").clone();
        let thumb = all.iter().find(|e| e.id.ends_with("::scroll-thumb")).expect("no scroll thumb").clone();
        (page, thumb)
    };
    let (page, thumb) = find(&ui);
    assert!((thumb.y - page.y).abs() < 1.0, "at the top: {} in {}", thumb.describe(), page.describe());
    let height = thumb.h;
    let mut lowest = thumb.y;
    // The last button, by its key: positions reported before the page scrolled are out of date.
    while ui.global::<Focus>().get_current() != "settings.about" {
        press(&ui, Key::Tab);
        let (page, thumb) = find(&ui);
        assert!(thumb.y >= lowest - 0.5, "moved up: {}", thumb.describe());
        assert!(thumb.y + thumb.h <= page.y + page.h + 1.0, "past the page: {} in {}", thumb.describe(), page.describe());
        lowest = thumb.y;
    }
    // The wheel scrolls to the very end (there can be space below the last button).
    let position = slint::LogicalPosition::new(page.x + page.w / 2.0, page.y + page.h / 2.0);
    ui.window().dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -10_000.0 });
    settle();
    let (page, thumb) = find(&ui);
    assert!((thumb.h - height).abs() < 1.0, "cut off: {}", thumb.describe());
    assert!((page.y + page.h - thumb.y - thumb.h).abs() < 1.0, "at the end: {} in {}", thumb.describe(), page.describe());
}

/// The Mods screen shows its rows (its card once rendered empty).
#[test]
fn mods_screen_shows_its_rows() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    show(&ui, &shot("mods", 10));
    let all = elements(&ui);
    let labels: Vec<String> = buttons_in_reading_order(&all).iter().map(|b| button_label(b, &all)).collect();
    for expected in ["Add...", "Open folder", "HD Interface", "Restored Colors", "Back"] {
        assert!(labels.iter().any(|l| l == expected), "Mods: {expected} missing in {labels:?}");
    }
}

/// The on-screen keyboard: keys for the allowed characters only, the first key focused, and the
/// keyboard's own group label.
#[test]
fn keyboard_shows_allowed_keys_and_focuses_the_first() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    ui.set_kb_rows(keyboard_rows(&crate::ui_logic::keyboard_layout(
        &hub_core::options::TextRule::parse("digits", 4).expect("rule"),
    )));
    show(&ui, &Shot { name: "keyboard", screen: 13, setup_page: 0, keyboard: true, art: false });
    let all = elements(&ui);
    let labels: Vec<String> = buttons_in_reading_order(&all).iter().map(|b| button_label(b, &all)).collect();
    assert_eq!(labels, ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "Backspace", "Done", "Cancel"]);
    assert_eq!(focused_label(&ui, &all).as_deref(), Some("1"));
    assert!(all.iter().any(|e| e.role == AccessibleRole::Groupbox && e.label.as_deref() == Some("On-screen keyboard")));
}

/// Settings language `de`: Rust's `tr!` gives German and the window's bundled German
/// translation is selected (the app's own `language_for` and `select_ui_language`); back to
/// English afterwards. The Rust language is set for this test thread only
/// (`hub_i18n::set_thread_language`), so tests running in parallel keep English.
#[test]
fn language_setting_switches_rust_and_window_texts() {
    struct EnglishAgain;
    impl Drop for EnglishAgain {
        fn drop(&mut self) {
            hub_i18n::set_thread_language(None);
        }
    }
    let _reset = EnglishAgain;
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    let home_labels = |ui: &AppWindow| -> Vec<String> {
        show(ui, &shot("home", 0));
        let all = elements(ui);
        require_debug_info(&all, "home");
        buttons_in_reading_order(&all).iter().map(|b| button_label(b, &all)).collect()
    };
    let english = home_labels(&ui);
    assert!(english.iter().any(|l| l == "Settings"), "{english:?}");

    let settings = crate::HubSettings { language: Some("de".into()), ..Default::default() };
    let code = crate::language_for(&settings);
    assert_eq!(code, "de");
    hub_i18n::set_thread_language(Some(code));
    assert_eq!(hub_i18n::tr!("Play"), "Spielen");
    assert_eq!(hub_i18n::trn!("{n} minute ago", "{n} minutes ago", 3), "vor 3 Minuten");
    crate::select_ui_language();
    let german = home_labels(&ui);
    assert!(german.iter().any(|l| l == "Einstellungen"), "{german:?}");
    assert!(german.iter().any(|l| l == "Spielinfo"), "{german:?}");
    assert!(!german.iter().any(|l| l == "Settings"), "{german:?}");

    hub_i18n::set_thread_language(Some(crate::language_for(&crate::HubSettings { language: Some("en".into()), ..Default::default() })));
    crate::select_ui_language();
    assert_eq!(home_labels(&ui), english);
}

/// Home over game artwork: every text drawn straight on the backdrop (title, subtitle, status
/// detail, the prompt bar) stays readable over the brightest possible art (pure white) at every
/// design size. The background around each text is sampled from the rendered image and checked
/// against the dimmest text color (`muted`) at 4.5:1. Texts on their own surface (buttons, the
/// status pill) are checked by ui_logic's contrast tests instead.
#[test]
fn home_text_is_readable_over_bright_art() {
    use crate::ui_logic::{contrast, Rgb};
    let white = {
        let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(64, 64);
        buffer.make_mut_slice().fill(slint::Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 });
        slint::Image::from_rgba8(buffer)
    };
    let mut failures = Vec::new();
    // Interface size 100% and Automatic.
    for (w, h, scale, auto) in SIZES.iter().flat_map(|&(w, h, s)| [(w, h, s, false), (w, h, s, true)]) {
        let ui = new_window(w, h, scale);
        ui.global::<Theme>().set_auto_scale(auto);
        ui.set_background_art(white.clone());
        // A long subtitle that wraps, as a manifest may give.
        ui.set_game_subtitle(s("A native PC recompilation with modern controls, widescreen support and higher frame rates"));
        show(&ui, &Shot { name: "home-art", screen: 0, setup_page: 0, keyboard: false, art: true });
        let muted = ui.global::<Theme>().get_muted();
        let muted = Rgb(muted.red(), muted.green(), muted.blue());
        let image = ui.window().take_snapshot().expect("snapshot");
        let (iw, ih) = (image.width() as i64, image.height() as i64);
        let pixels = image.as_slice();
        let all = elements(&ui);
        let surfaces: Vec<&Element> = all
            .iter()
            .filter(|e| e.types.iter().any(|t| t == "HubButton" || t == "StatusPill"))
            .collect();
        let texts = all
            .iter()
            .filter(|e| e.type_name == "Text" && e.label.as_deref().is_some_and(|l| !l.is_empty()))
            .filter(|e| !surfaces.iter().any(|s| s.contains(e)));
        let mut checked = 0;
        for text in texts {
            // A ring 3 px outside the text's box: only backdrop there.
            let s = scale as f32;
            let (x0, y0) = (((text.x - 3.0) * s) as i64, ((text.y - 3.0) * s) as i64);
            let (x1, y1) = (((text.x + text.w + 3.0) * s) as i64, ((text.y + text.h + 3.0) * s) as i64);
            let mut worst = f64::MAX;
            let mut sample = |x: i64, y: i64| {
                if x >= 0 && y >= 0 && x < iw && y < ih {
                    let p = pixels[(y * iw + x) as usize];
                    worst = worst.min(contrast(muted, Rgb(p.r, p.g, p.b)));
                }
            };
            for x in x0..=x1 {
                sample(x, y0);
                sample(x, y1);
            }
            for y in y0..=y1 {
                sample(x0, y);
                sample(x1, y);
            }
            checked += 1;
            if worst < 4.5 {
                failures.push(format!("{} {:?}: {worst:.2}:1", size_label(w, h, scale), text.label.as_deref().unwrap_or("")));
            }
        }
        assert!(checked >= 5, "{}: only {checked} texts found on Home", size_label(w, h, scale));
    }
    assert!(failures.is_empty(), "Home text over bright art below 4.5:1:\n{}", failures.join("\n"));
}

/// Snapshots in a real language show the text the app sets from Rust translated, at its real
/// length (it once stayed English there).
#[test]
fn fixture_text_is_translated_for_snapshot_locales() {
    struct NoLanguage;
    impl Drop for NoLanguage {
        fn drop(&mut self) {
            FIXTURE_LANGUAGE.set(None);
        }
    }
    let _reset = NoLanguage;
    FIXTURE_LANGUAGE.set(Some("de"));
    assert_eq!(s("Play").as_str(), hub_i18n::translate_in("de", None, "Play"));
    assert_ne!(s("Play").as_str(), "Play");
    // Manifest text without a catalog entry stays as it is.
    assert_eq!(s("Example Game").as_str(), "Example Game");
    FIXTURE_LANGUAGE.set(Some(hub_i18n::PSEUDO_LOCALE));
    assert_eq!(s("Play").as_str(), hub_i18n::pseudo("Play"));
    FIXTURE_LANGUAGE.set(None);
    assert_eq!(s("Play").as_str(), "Play");
}

#[test]
fn size_labels_name_the_scale() {
    assert_eq!(size_label(1280, 800, 1), "1280x800");
    assert_eq!(size_label(1180, 780, 2), "1180x780@2x");
}

/// Until the game is installed, setup offers no way to the launcher: "Back to Home" appears only
/// when setup was opened from there.
#[test]
fn setup_leads_to_the_launcher_only_when_there_is_one() {
    let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
    let labels = |ui: &AppWindow| -> Vec<String> {
        let all = elements(ui);
        buttons_in_reading_order(&all).iter().map(|b| button_label(b, &all)).collect()
    };
    show(&ui, &setup("setup-welcome", 0));
    let installing = labels(&ui);
    assert!(installing.iter().any(|l| l == "Quit") && !installing.iter().any(|l| l == "Back to Home"), "{installing:?}");
    ui.set_installer(false);
    settle();
    let launcher = labels(&ui);
    assert!(launcher.iter().any(|l| l == "Back to Home") && !launcher.iter().any(|l| l == "Quit"), "{launcher:?}");
    // Setup that is done leads to the launcher, and only there.
    show(&ui, &setup("setup-ready", 5));
    let ready = labels(&ui);
    assert!(ready.iter().any(|l| l == "Start Launcher") && !ready.iter().any(|l| l == "Play"), "{ready:?}");
    // Setup that ended with a problem offers neither.
    ui.set_finish_ready(false);
    show(&ui, &setup("setup-ready", 5));
    let unfinished = labels(&ui);
    assert!(!unfinished.iter().any(|l| l == "Play" || l == "Start Launcher"), "{unfinished:?}");
}

/// The menu shows the game's own logo, or its name; the entry in focus is marked visibly (pixels
/// change when the focus arrives), in capitals or not. Images:
/// `target/ui-snapshots/en/menu-<style>.png`.
#[test]
fn the_menu_marks_the_entry_in_focus() {
    let dir = snapshot_root().join("en");
    std::fs::create_dir_all(&dir).unwrap();
    for (capitals, name) in [(false, "plain"), (true, "capitals")] {
        let ui = new_window(CHECK_SIZE.0, CHECK_SIZE.1, 1);
        let theme = ui.global::<Theme>();
        theme.set_capitals(capitals);
        ui.set_logo_art(test_art());
        ui.set_has_logo(true);
        show(&ui, &Shot { name: "home-art", screen: 0, setup_page: 0, keyboard: false, art: true });
        let entry = |ui: &AppWindow| elements(ui).into_iter().find(|e| e.is_a("HubButton") && e.label.as_deref() == Some("Graphics")).expect("menu entry");
        let crop = |ui: &AppWindow, e: &Element| -> Vec<u8> {
            let image = ui.window().take_snapshot().unwrap();
            let (w, pixels) = (image.width() as usize, image.as_slice());
            (e.y as usize..(e.y + e.h) as usize)
                .flat_map(|y| (e.x as usize..(e.x + e.w) as usize).map(move |x| (x, y)))
                .flat_map(|(x, y)| [pixels[y * w + x].r, pixels[y * w + x].g, pixels[y * w + x].b])
                .collect()
        };
        let e = entry(&ui);
        let before = crop(&ui, &e);
        // Play, the menu's first entry, Graphics.
        for _ in 0..2 {
            press(&ui, Key::Tab);
        }
        settle();
        assert_eq!(focused_label(&ui, &elements(&ui)).as_deref(), Some("Graphics"), "{name}");
        let e = entry(&ui);
        let after = crop(&ui, &e);
        assert_ne!(before, after, "{name}: the focus does not show");
        write_png(&dir.join(format!("menu-{name}.png")), &ui.window().take_snapshot().unwrap()).unwrap();
    }
}

/// The controller page's directions move as on screen: down a column, across to the other one at
/// the same height, and from the last row to the buttons below.
#[test]
fn controller_page_moves_in_two_columns() {
    let ui = new_window(1280, 800, 1);
    ui.set_screen(-1);
    settle();
    ui.set_pad_focus(0);
    show(&ui, &shot("controller", 20));
    let walk = |key: Key, expected: i32| {
        press(&ui, key);
        assert_eq!(ui.get_pad_focus(), expected);
    };
    walk(Key::DownArrow, 1);
    walk(Key::RightArrow, 9);
    walk(Key::UpArrow, 8);
    walk(Key::UpArrow, 8);
    walk(Key::LeftArrow, 0);
    for i in 1..8 {
        walk(Key::DownArrow, i);
    }
    walk(Key::DownArrow, 16);
    walk(Key::RightArrow, 17);
    walk(Key::UpArrow, 15);
    walk(Key::DownArrow, 17);
    walk(Key::LeftArrow, 16);
    walk(Key::UpArrow, 7);
}

/// The picture for every kind of controller, with each of its buttons lit, and the waiting state.
#[test]
fn controller_pictures_light_every_button() {
    let dir = snapshot_root().join("controller");
    std::fs::create_dir_all(&dir).unwrap();
    for (style, name) in [(1, "xbox"), (2, "playstation"), (3, "nintendo")] {
        let ui = new_window(1280, 800, 1);
        ui.set_pad_style(style);
        let kind = [crate::gamepad::Style::Xbox, crate::gamepad::Style::PlayStation, crate::gamepad::Style::Nintendo][style as usize - 1];
        let named = |rows: ModelRc<PadRow>| {
            let name = |r: PadRow| PadRow { value: raw(&crate::gamepad::button_label(kind, hub_manifest::PAD_BUTTONS[r.button as usize])), ..r };
            model(rows.iter().map(name).collect())
        };
        ui.set_pad_left(named(ui.get_pad_left()));
        ui.set_pad_right(named(ui.get_pad_right()));
        show(&ui, &shot("controller", 20));
        let mut images = Vec::new();
        for i in 0..15 {
            ui.set_pad_focus(i);
            settle();
            let image = ui.window().take_snapshot().unwrap();
            // The middle of the window only: the rows' own focus is not what is checked.
            let (w, h) = (image.width() as usize, image.height() as usize);
            let middle: Vec<_> = (0..h).flat_map(|y| image.as_slice()[y * w + w * 38 / 100..y * w + w * 62 / 100].to_vec()).collect();
            assert!(!images.contains(&middle), "{name}: control {i} lights nothing new");
            images.push(middle);
            if matches!(i, 1 | 6 | 12) {
                write_png(&dir.join(format!("{name}-{i}.png")), &image).unwrap();
            }
        }
        ui.set_pad_focus(12);
        ui.set_pad_capture(12);
        settle();
        write_png(&dir.join(format!("{name}-waiting.png")), &ui.window().take_snapshot().unwrap()).unwrap();
    }
}
