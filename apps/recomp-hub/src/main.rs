// Recomp Hub: one launcher for native PC recompilations. The window is Slint (ui/*.slint); the
// services are hub-core. Everything shown as done here was checked on disk first.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod background_anim;
mod browser;
mod components_screen;
mod fonts;
mod gamepad;
mod install_screen;
mod mods_view;
mod options_screens;
mod options_view;
mod qr;
#[cfg(test)] mod slint_text_check;
mod sounds;
#[cfg(test)] mod ui_harness;
mod ui_logic;

use browser::{Activated, Browser, Target};
use hub_mods::{Kind, ModError};
use mods_view::{Action, ModsView};
use hub_core::launch::{self, Exit, GameProcess};
use hub_core::state::{self, ChosenInput, GameState, HubSettings, SetupStep, WhilePlaying};
use hub_core::shaders::CacheStatus;
use hub_core::system::SystemInfo;
use hub_core::{prepare, safe_mode, shaders, status, system, theme, verify, GameContext, Status, SystemDirs};
use hub_diagnostics::{maintenance, CheckItem, CheckLevel, Redactor, Report};
use hub_update::{Candidate, CheckResult, GitHub, Stage, UpdateError};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use hub_i18n::{tr, trn};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

slint::include_modules!();

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Automatic update checks happen at most this often.
const AUTO_CHECK_INTERVAL: u64 = 24 * 60 * 60;
/// Release notes longer than this are cut (they come from the internet; shown as plain text).
const NOTES_MAX_CHARS: usize = 20_000;
/// The diagnostic report preview is cut after this many characters (the ZIP has all of it).
const REPORT_PREVIEW_MAX_CHARS: usize = 200_000;
/// How long a destructive button waits for its second press.
const CONFIRM_WINDOW: Duration = Duration::from_secs(5);

/// The options category that also shows the graphics presets.
const GRAPHICS_CATEGORY: &str = "graphics";

const SCREEN_HOME: i32 = 0;
const SCREEN_SETUP: i32 = 1;
const SCREEN_GRAPHICS: i32 = 5;
const SCREEN_SETTINGS: i32 = 2;
const SCREEN_UPDATES: i32 = 6;
const SCREEN_DIAGNOSTICS: i32 = 7;
const SCREEN_REPORT: i32 = 8;
const SCREEN_MODS: i32 = 10;
const SCREEN_ABOUT: i32 = 15;
const SCREEN_LINK: i32 = 16;
const SCREEN_NOTICES: i32 = 17;
const SCREEN_NO_GAME: i32 = 9;
/// Exit code when the window cannot be opened or its event loop fails, so that a game which started
/// Recomp Hub can start itself instead (docs/ADDING_A_GAME.md).
const EXIT_NO_WINDOW: i32 = 1;
/// Exit code of a second Recomp Hub for a game that is already open.
const EXIT_ALREADY_OPEN: i32 = 2;
/// Set (to 1) by tests and scripts: a message that would end the program in a message window is
/// printed to stderr only.
const NO_DIALOG_ENV: &str = "RECOMP_HUB_NO_DIALOG";
/// The toast's fade-out (Theme.anim) before its text is removed.
const TOAST_FADE_MS: u64 = 200;
/// How long a restored screen's `Focus.restore` stays set (its buttons are created meanwhile).
const RESTORE_WINDOW_MS: u64 = 250;
/// Where the source code is (Settings > About; opened only when the player presses it).
const SOURCE_URL: &str = env!("CARGO_PKG_REPOSITORY");
/// Recomp Hub's own voluntary support page (the main screen's "Buy me a coffee"; hidden with
/// Settings > Show support links, and shown before it opens).
const HUB_SUPPORT_URL: &str = "https://ko-fi.com/8bitninja64";
/// The developer's Discord server (beside it, hidden with it). The invitation does not expire.
const HUB_DISCORD_URL: &str = "https://discord.gg/sQuA4pDQE3";

// ------------------------------------------------------------------------------------ state

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Welcome,
    Install,
    Locate(usize),
    Prepare,
    Shaders,
    Finish,
}

impl Page {
    fn step(self) -> SetupStep {
        match self {
            Page::Welcome => SetupStep::Welcome,
            Page::Locate(_) => SetupStep::Locate,
            Page::Prepare => SetupStep::Prepare,
            Page::Install => SetupStep::Install,
            Page::Shaders => SetupStep::Shaders,
            Page::Finish => SetupStep::Finish,
        }
    }
    fn ui_id(self) -> i32 {
        match self {
            Page::Welcome => 0,
            Page::Locate(_) => 1,
            Page::Prepare => 2,
            Page::Finish => 5,
            Page::Install => 6,
            Page::Shaders => 7,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum UpdateBusy {
    #[default]
    Idle,
    Checking,
    Installing,
    RollingBack,
}

/// The updates screen's state for one session (what is saved lives in `GameState::updates`).
#[derive(Default)]
struct UpdateUi {
    /// The installed version as the game reports it: None until it was asked this session.
    installed: Option<Option<String>>,
    /// The previous version kept for "Return to": None until it was looked up.
    backup: Option<Option<String>>,
    /// The version question (the game's program with its version arguments) is running.
    probing: bool,
    candidate: Option<Candidate>,
    latest: Option<String>,
    message: String,
    busy: UpdateBusy,
    stage: Option<Stage>,
    cancel: Arc<AtomicBool>,
}

/// The diagnostics screen's state for one session.
#[derive(Default)]
struct DiagUi {
    cancel: Arc<AtomicBool>,
    generation: u64,
    checking: bool,
    /// A report, ZIP or maintenance step is running.
    busy: bool,
    /// A maintenance step (it changes the game's files) is running: nothing may start the game
    /// or an update meanwhile.
    repairing: bool,
    items: Option<Vec<CheckItem>>,
    system: Option<SystemInfo>,
    fingerprint: Option<String>,
    shader: Option<CacheStatus>,
    report: Option<(Report, Redactor)>,
}

/// A change on the Mods screen waiting for the player's confirmation.
#[derive(Debug, Clone)]
enum Pending {
    Row(Action),
    /// An added mod has the name of one that is there already.
    Replace { kind: String, source: PathBuf, name: String },
}

/// A change run on a worker thread.
#[derive(Debug, Clone)]
enum ModOp {
    Row(Action),
    Add { kind: String, source: PathBuf, replace: bool },
}

/// How a change ended (the message describes what was read back from disk).
enum ModOutcome {
    /// The message, and the row (key, button) to focus afterwards.
    Done(String, Option<(String, i32)>),
    Failed(String),
    AskReplace { kind: String, source: PathBuf, name: String },
}

/// The Mods screen's state for one session.
#[derive(Default)]
struct ModsUi {
    generation: u64,
    loading: bool,
    view: Option<ModsView>,
    /// A change is running: its progress text.
    busy: Option<String>,
    /// The running change can be cancelled (adding a mod copies it).
    cancellable: bool,
    cancel: Arc<AtomicBool>,
    /// The result of the last change (shown at the top of the screen).
    message: String,
    message_level: i32,
    confirm: Option<Pending>,
    /// The rows shown, by index (their actions).
    rows: Vec<mods_view::Row>,
    /// The button to focus when the rows are rebuilt: row key and button.
    focus: Option<(String, i32)>,
    /// Rebuild the rows next time even when their number is unchanged (restores the focus).
    rebuild: bool,
    /// A remove or delete is asked or running: the row to focus once the mod has left the list
    /// (the next mod, else the previous one).
    after_removal: Option<(String, i32)>,
}

struct Session {
    ctx: GameContext,
    state: GameState,
    state_path: PathBuf,
    /// `<hub>/games/<id>`: Recomp Hub's own files for this game.
    hub_game_dir: PathBuf,
    log_dir: PathBuf,
    pages: Vec<Page>,
    page: usize,
    process: Option<GameProcess>,
    /// The running game was started in Safe Mode: its settings are put back when it ends.
    safe_run: bool,
    /// Preset list index on the graphics page (0 = keep current settings).
    preset_choice: usize,
    /// Messages from the start-up repairs, shown once the window is open.
    startup_notes: Vec<String>,
    upd: UpdateUi,
    diag: DiagUi,
    mods: ModsUi,
    comp: components_screen::ComponentsUi,
    /// The game's settings pages and Multiplayer.
    opts: options_screens::OptionsUi,
    /// The game's single-instance lock (`<hub>/games/<id>/hub.lock`), held while it is open.
    _lock: Option<hub_core::InstanceLock>,
}

/// Finishes what an interruption left behind, before anything looks at the game folder: an
/// update that did not complete is rolled back, a mod change that was cut off is finished or
/// undone, and settings changed for a Safe Mode run are put back. Returns messages for the
/// player.
fn repair_on_start(ctx: &GameContext, hub_game_dir: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    if hub_update::work_folder(&ctx.game_dir).is_dir() {
        match hub_update::recover(&ctx.game_dir) {
            Ok(Some(message)) => {
                log(&format!("update recovery: {message}"));
                notes.push(message);
            }
            Ok(None) => {}
            Err(e) => {
                log(&format!("update recovery failed: {e}"));
                notes.push(tr!("An interrupted update could not be finished: {error}", error = e));
            }
        }
    }
    // A component folder swap that was cut off: the old folder comes back, or the swap finishes.
    for component in &ctx.manifest.components {
        if let Err(e) = hub_update::components::recover(ctx, component) {
            log(&format!("component recovery for {} failed: {e}", component.id));
        }
    }
    // Before any mod operation: a journaled move or copy that was cut off.
    match hub_mods::ops::recover(ctx, hub_game_dir) {
        Ok(found) => {
            for note in found {
                log(&format!("mod recovery: {note}"));
                notes.push(note);
            }
        }
        Err(e) => {
            log(&format!("mod recovery failed: {e}"));
            notes.push(tr!("An interrupted mod change could not be finished ({error}). Nothing was deleted.", error = e));
        }
    }
    if safe_mode::pending(hub_game_dir) {
        match safe_mode::restore(hub_game_dir) {
            Ok(kept) => {
                log(&format!("safe mode settings restored at start-up (kept: {kept:?})"));
                notes.push(safe_restore_message(&kept));
            }
            Err(e) => {
                log(&format!("safe mode restore failed at start-up: {e}"));
                notes.push(tr!("Your settings could not be put back after Safe Mode ({error}).", error = e));
            }
        }
    }
    notes
}

fn safe_restore_message(kept: &[String]) -> String {
    if kept.is_empty() {
        tr!("Your mod settings were restored after Safe Mode.")
    } else {
        // TRANSLATORS: {settings} is a list of the game's setting names (not translated).
        tr!("Your mod settings were restored after Safe Mode. Changes you made in the game were kept: {settings}.", settings = kept.join(", "))
    }
}

/// After a Safe Mode run: puts the settings back (keys the player changed in the game stay as
/// they are). A message for the player, or None when nothing was pending.
fn finish_safe_run(hub_game_dir: &Path) -> Option<String> {
    if !safe_mode::pending(hub_game_dir) {
        return None;
    }
    Some(match safe_mode::restore(hub_game_dir) {
        Ok(kept) => {
            log(&format!("safe mode settings restored (kept: {kept:?})"));
            safe_restore_message(&kept)
        }
        Err(e) => {
            log(&format!("safe mode restore failed: {e}"));
            // A retry is promised only when the restore file is still there (a damaged one is
            // moved aside and never retried).
            if safe_mode::pending(hub_game_dir) {
                tr!("Your settings could not be put back after Safe Mode ({error}). Recomp Hub tries again when it starts.", error = e)
            } else {
                tr!("Your settings could not be put back after Safe Mode ({error}).", error = e)
            }
        }
    })
}

/// Before a launch: clears the shader cache when the graphics driver changed (if the manifest
/// asks for it) and records the driver. Returns a message when the cache was cleared.
fn shader_launch_check(ctx: &GameContext, hub_game_dir: &Path) -> Option<String> {
    ctx.manifest.shaders.as_ref()?;
    let fingerprint = system::driver_fingerprint(&system::info());
    let mut note = None;
    match shaders::clear_if_driver_changed(ctx, hub_game_dir, &fingerprint) {
        Ok(true) => {
            log("graphics driver changed: shader cache cleared");
            note = Some(tr!(
                "The graphics driver changed, so the old shader cache was cleared. The game rebuilds shaders while you play; the first minutes may stutter."
            ));
        }
        Ok(false) => {}
        Err(e) => log(&format!("shader cache check: {e}")),
    }
    if let Err(e) = shaders::record_driver(hub_game_dir, &fingerprint) {
        log(&format!("cannot record the graphics driver: {e}"));
    }
    note
}

impl Session {
    /// Takes the game's lock first (before the start-up repairs touch anything), then opens the
    /// session. Err: the message when another Recomp Hub has this game open.
    fn open(ctx: GameContext, hub_dir: &Path) -> Result<Session, String> {
        let lock = match hub_core::instance::acquire(hub_dir, ctx.id()) {
            Ok(lock) => Some(lock),
            Err(hub_core::InstanceError::AlreadyOpen) => {
                log(&format!("{} is already open in another Recomp Hub", ctx.id()));
                return Err(already_open_text(&ctx.manifest.game.name));
            }
            Err(e) => {
                // Not a second instance: the lock file cannot be used (read-only folder...).
                // Recomp Hub still opens; only the protection against a second window is missing,
                // and the player is told so once.
                log(&format!("single-instance lock not taken: {e}"));
                None
            }
        };
        let mut session = Session::new(ctx, hub_dir);
        if lock.is_none() {
            session.startup_notes.push(lock_unavailable_text());
        }
        session._lock = lock;
        Ok(session)
    }

    fn new(ctx: GameContext, hub_dir: &Path) -> Session {
        let state_path = state::game_state_path(hub_dir, ctx.id());
        let hub_game_dir = state_path.parent().unwrap().to_path_buf();
        let startup_notes = repair_on_start(&ctx, &hub_game_dir);
        let state: GameState = state::load_json(&state_path);
        let log_dir = hub_game_dir.join("logs");
        let m = &ctx.manifest;
        let mut pages = vec![Page::Welcome];
        if m.install.is_some() && !state.setup_complete && !install_screen::is_installed_copy(&ctx, &state) {
            pages.push(Page::Install);
        }
        pages.extend((0..m.inputs.len()).map(Page::Locate));
        if m.prepare.is_some() {
            pages.push(Page::Prepare);
        }
        if shaders::can_prepare(&ctx) {
            pages.push(Page::Shaders);
        }
        pages.push(Page::Finish);
        Session {
            ctx,
            state,
            state_path,
            hub_game_dir,
            log_dir,
            pages,
            page: 0,
            process: None,
            safe_run: false,
            preset_choice: 0,
            startup_notes,
            upd: UpdateUi::default(),
            diag: DiagUi::default(),
            mods: ModsUi::default(),
            comp: components_screen::ComponentsUi::default(),
            opts: options_screens::OptionsUi::default(),
            _lock: None,
        }
    }

    fn has_mods(&self) -> bool {
        hub_mods::is_configured(&self.ctx)
    }

    fn has_updates(&self) -> bool {
        self.ctx.manifest.updates.is_some() && self.ctx.manifest.features.updates
    }

    /// Graphics presets can be offered (the game's settings file is known).
    fn has_presets(&self) -> bool {
        self.ctx.manifest.graphics.as_ref().is_some_and(|g| !g.presets.is_empty()) && self.config_path().is_some()
    }

    /// The launcher's menu under Play: what the game offers.
    fn menu(&self) -> Vec<MenuItem> {
        let m = &self.ctx.manifest;
        let idle = self.process.is_none() && !self.updating();
        let mut items = Vec::new();
        let mut add = |key: String, label: String, enabled: bool| items.push(MenuItem { key: s(key), label: s(label), enabled });
        let categories = m.options.iter().flat_map(|o| &o.categories);
        // Presets are a row of the game's own Graphics page when it has one.
        if self.has_presets() && !categories.clone().any(|c| c.id == GRAPHICS_CATEGORY) {
            add("presets".into(), tr!("Graphics"), idle);
        }
        for c in categories {
            add(format!("cat:{}", c.id), c.label.clone(), true);
        }
        if self.has_online() {
            add("online".into(), game_label(m.online.as_ref().map(|o| o.label.as_str()).unwrap_or_default()), true);
        }
        if self.has_mods() {
            add("mods".into(), tr!("Mods"), true);
        }
        if !m.components.is_empty() {
            add("components".into(), tr!("Components"), true);
        }
        if shaders::can_prepare(&self.ctx) {
            add("shaders".into(), tr!("Compile Shaders"), idle);
        }
        if self.has_updates() {
            add("updates".into(), tr!("Updates"), true);
        }
        items
    }

    fn has_diagnostics(&self) -> bool {
        self.ctx.manifest.features.diagnostics
    }

    fn offers_experimental(&self) -> bool {
        self.ctx.manifest.updates.as_ref().is_some_and(|u| u.channels.contains(&hub_manifest::Channel::Experimental))
    }

    fn updating(&self) -> bool {
        matches!(self.upd.busy, UpdateBusy::Installing | UpdateBusy::RollingBack)
    }

    fn busy(&self) -> Busy {
        Busy {
            updating: self.updating(),
            probing: self.upd.probing,
            repairing: self.diag.repairing,
            mods: self.mods.busy.is_some(),
            components: self.comp.busy.is_some(),
        }
    }

    /// The home screen notice: a restart is due after an update, or a newer version was found and
    /// the player did not skip it.
    fn update_notice(&self) -> Option<String> {
        if !self.has_updates() || self.updating() {
            return None;
        }
        // The notice opens the Updates page, which has the button.
        if hub_update::launcher::restart_needed() {
            return Some(tr!("Restart to finish the update"));
        }
        let available = self.state.updates.available.as_ref()?;
        if self.state.updates.skipped.as_ref() == Some(available) {
            return None;
        }
        if let Some(Some(installed)) = &self.upd.installed
            && !hub_update::version::is_newer(available, installed)
        {
            return None;
        }
        Some(tr!("Update available: {version}", version = available))
    }

    fn save(&self) {
        if let Err(e) = state::save_json(&self.state_path, &self.state) {
            log(&format!("cannot save {}: {e}", self.state_path.display()));
        }
    }

    fn status(&self) -> Status {
        status::check(&self.ctx, &self.state)
    }

    /// The game's settings file (the AppImage location when that is what runs).
    fn config_path(&self) -> Option<PathBuf> {
        self.ctx.config_path().ok().flatten()
    }
}

enum BrowsePurpose {
    Input(usize),
    GameFolder,
    /// A mod to add to this kind.
    AddMod(String),
    /// The player's own background picture (Settings > Background picture).
    ThemeBackground,
    /// Where first-time setup puts the game.
    InstallPlace,
}

struct App {
    ui: slint::Weak<AppWindow>,
    hub_dir: PathBuf,
    settings: HubSettings,
    game: Option<Session>,
    browser: Option<(Browser, BrowsePurpose)>,
    /// The folder the last game file was chosen from (this run only): the browser opens there
    /// when the game has no saved choice, e.g. after the game refused the file.
    last_input_dir: Option<PathBuf>,
    pad_names: Vec<String>,
    pad_style: gamepad::Style,
    /// The last button pressed was taken by the controller page: ignore it while it is held.
    held_for_capture: bool,
    task_cancel: Arc<AtomicBool>,
    task_busy: bool,
    poll_timer: slint::Timer,
    toast_generation: u64,
    /// Expires the "Press again to confirm" state of a destructive button.
    armed_generation: u64,
    /// The game is being copied to its install location.
    copying: bool,
    /// Setup's install location: the folder the game's folder goes into, and whether the copy
    /// keeps its saves beside itself.
    install_parent: Option<PathBuf>,
    install_portable: bool,
    /// The launcher's menu (updated in place so the focus stays where it is).
    menu: Rc<VecModel<MenuItem>>,
    /// The graphics presets were opened from the game's Graphics page.
    presets_from_page: bool,
    /// Where Back leads from the updates and diagnostics screens (home or settings).
    return_screen: i32,
    /// The window was closed during a Safe Mode run: quit once the game ended and its settings
    /// were put back.
    quit_after_game: bool,
    /// The Mods screen's rows (updated in place so the focus stays where it is).
    mods_rows: Rc<VecModel<ModRow>>,
    /// Where the file browser opens for the next mod to add.
    mods_last_dir: Option<PathBuf>,
    /// The program's folder (third-party notices are read from there).
    exe_dir: PathBuf,
    /// The button that left each screen, focused again when the screen is shown again.
    focus_memory: RefCell<ui_logic::FocusMemory>,
    /// Clears `Focus.restore` once the restored screen has created its buttons.
    restore_generation: Cell<u64>,
    /// The choice list (screen 12) shows the language list (else a Recomp Options list).
    pick_language: bool,
    /// The on-screen keyboard of the text field.
    keyboard: Option<Keyboard>,
    /// The game's interface sounds (`[sounds.prepared]`).
    sounds: sounds::Sounds,
    /// The game's moving background (`background_frames`).
    animation: RefCell<background_anim::BackgroundAnimation>,
    /// The screen the open-a-link step returns to, and the address it opens.
    link: Option<(i32, String)>,
}

/// The on-screen keyboard's state while it is open.
struct Keyboard {
    keys: Vec<ui_logic::KeyKind>,
    row_lengths: Vec<usize>,
    rows: Vec<Vec<ui_logic::KeyKind>>,
    shift: bool,
    max_length: usize,
    /// The field's text when the keyboard opened (Cancel puts it back).
    before: String,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Recomp Hub's log file. Global (not per thread), so worker threads (mods, updates, reports)
/// write their errors to it too.
static LOG_PATH: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.borrow_mut().as_mut().map(f))
}

/// Runs `f` on the UI thread (from worker threads).
fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with_app(f);
    });
}

fn log(message: &str) {
    // Held while writing, so lines from several threads never interleave.
    let guard = LOG_PATH.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = guard.as_ref()
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(f, "[{}] {message}", launch::unix_now());
    }
}

fn set_log_path(path: Option<PathBuf>) {
    *LOG_PATH.lock().unwrap_or_else(|e| e.into_inner()) = path;
}

/// "Recomp Hub is already open for <game>" (the second process says it and exits).
fn already_open_text(game: &str) -> String {
    tr!("Recomp Hub is already open for {game}. Use the window that is already open; this one starts nothing.", game = game)
}

/// Start-up note when the game's lock file cannot be used (not a second window).
fn lock_unavailable_text() -> String {
    tr!("Recomp Hub could not check whether it is already open for this game. Close any other Recomp Hub window for it before playing.")
}

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

/// A game's label, translated when it is hub-manifest's English default (the manifest left it
/// out): game texts are shown as written, but these defaults are Recomp Hub's own words.
pub(crate) fn game_label(label: &str) -> String {
    match label {
        hub_manifest::DEFAULT_ONLINE_LABEL => tr!("Multiplayer"),
        hub_manifest::DEFAULT_SUPPORT_LABEL => tr!("Support the developer"),
        hub_manifest::DEFAULT_SAFE_MODE_LABEL => tr!("Play in Safe Mode"),
        other => other.to_string(),
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

// ------------------------------------------------------------------------------- startup

struct Args {
    game: Option<PathBuf>,
    show_hub: bool,
}

fn parse_args() -> Args {
    let mut args = Args { game: None, show_hub: false };
    let mut it = std::env::args_os().skip(1);
    while let Some(arg) = it.next() {
        match arg.to_string_lossy().as_ref() {
            "--game" => args.game = it.next().map(PathBuf::from),
            "--show-hub" => args.show_hub = true,
            "--version" => {
                println!("Recomp Hub {VERSION}");
                std::process::exit(0);
            }
            "--help" | "-h" => {
                println!(
                    "Recomp Hub {VERSION}\n\nUsage: recomp-hub [--game <folder>] [--show-hub]\n\n  --game <folder>  the game folder (holding recomp-hub.toml)\n  --show-hub       show the launcher even when \"Skip the launcher\" is on"
                );
                std::process::exit(0);
            }
            other => {
                // A folder given without --game (e.g. dropped onto the executable).
                let p = PathBuf::from(other);
                if p.is_dir() {
                    args.game = Some(p);
                }
            }
        }
    }
    args
}

/// Undoes an update of `dir` that was cut off, before its manifest is read (the update may have
/// been replacing just that file). The message for the player goes to `notes`.
fn recover_folder(dir: &Path, notes: &mut Vec<String>) {
    match hub_update::recover_before_load(dir) {
        Ok(Some(message)) => {
            log(&format!("update recovery before opening: {message}"));
            notes.push(message);
        }
        Ok(None) => {}
        // Told to the player when the game is opened, which tries again.
        Err(e) => log(&format!("update recovery before opening failed: {e}")),
    }
}

/// The game folder: --game, the executable's folder, the current folder, the last one opened.
fn find_game_dir(args: &Args, exe_dir: &Path, settings: &HubSettings, notes: &mut Vec<String>) -> Option<PathBuf> {
    let mut has = |d: &Path| {
        recover_folder(d, notes);
        hub_core::context::is_game_folder(d)
    };
    if let Some(dir) = &args.game {
        has(dir);
        return Some(dir.clone());
    }
    let cwd = std::env::current_dir().ok();
    [Some(exe_dir.to_path_buf()), cwd, settings.last_game_dir.clone()].into_iter().flatten().find(|d| has(d))
}

/// "Skip the launcher": no window; Recomp Hub waits for the game so Steam and
/// other front ends see one continuous run. Returns the game's exit code, `None` when the player
/// asked for the launcher in the game, or a message when the launcher should open instead.
fn direct_launch(ctx: &GameContext, state: &GameState, hub_game_dir: &Path, log_dir: &Path) -> Result<Option<i32>, String> {
    // No window: the shader note is only logged (shader_launch_check logs it).
    let _ = shader_launch_check(ctx, hub_game_dir);
    let mut game = launch::launch(ctx, state, log_dir).map_err(|e| tr!("The game could not be started: {error}", error = e))?;
    log(&format!("direct launch, pid {}", game.id()));
    loop {
        match game.poll() {
            Some(Exit::FailedToStart { code }) => {
                return Err(failed_to_start_text(code, &game.log_path));
            }
            Some(Exit::Ended { .. }) if game.take_return_request() => return Ok(None),
            Some(Exit::Ended { code, .. }) => return Ok(Some(code.unwrap_or(0))),
            None => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// "The game closed right after starting (exit code 1). Its output is in <file>."
fn failed_to_start_text(code: Option<i32>, log_path: &Path) -> String {
    match code {
        Some(code) => tr!(
            "The game closed right after starting (exit code {code}). Its output is in {file}.",
            code = code,
            file = log_path.display()
        ),
        None => tr!("The game closed right after starting (exit code unknown). Its output is in {file}.", file = log_path.display()),
    }
}

/// The program's folder: next to the AppImage file when running as an AppImage (its own
/// executable lives in a temporary mount), else next to the executable.
fn program_dir(exe: Option<PathBuf>, appimage: Option<PathBuf>) -> PathBuf {
    if let Some(image) = appimage.filter(|p| p.is_file())
        && let Some(dir) = image.parent()
    {
        return dir.to_path_buf();
    }
    exe.and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// Sets the language of Rust's texts: the pseudo-locale for testing, else the player's choice,
/// else the system's.
/// The launcher goes by the game's own name ("<game> Launcher", or the manifest's
/// `launcher_name`) in its texts, window title, header and footer; About still credits Recomp Hub.
fn apply_launcher_name(ui: &AppWindow, game: &hub_manifest::Game) {
    let name = ui_logic::launcher_name_for(&game.name, &game.launcher_name);
    hub_i18n::set_launcher_name(&name);
    let brand = ui.global::<Brand>();
    brand.set_name(s(hub_i18n::launcher_name()));
    brand.set_custom(!name.is_empty());
    ui.set_footer(s(format!(
        "{} {VERSION} · {} {}",
        hub_i18n::launcher_name(),
        if cfg!(windows) { "Windows" } else { "Linux" },
        std::env::consts::ARCH
    )));
}

fn apply_language(settings: &HubSettings) {
    hub_i18n::set_language(language_for(settings));
}

/// The language for the settings: the pseudo-locale when requested for testing, else the
/// player's choice, else the system's.
fn language_for(settings: &HubSettings) -> &'static str {
    if hub_i18n::pseudo_locale_requested() {
        hub_i18n::PSEUDO_LOCALE
    } else {
        hub_i18n::choose_language(settings.language.as_deref())
    }
}

/// Selects the same language for the window's own texts (bundled translations; "" is English).
fn select_ui_language() {
    let code = hub_i18n::current_language();
    let bundle = if code == hub_i18n::ENGLISH { "" } else { code };
    if let Err(e) = slint::select_bundled_translation(bundle) {
        // The pseudo-locale has no bundle; the window keeps English then.
        log(&format!("interface language {code}: {e}"));
    }
}

/// Starts the launcher again for `game_dir`, from its own file (which an update may have
/// replaced). The caller has released the game's lock and quits afterwards.
fn start_again(game_dir: &Path) -> std::io::Result<()> {
    let program = hub_update::launcher::program_path()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "the launcher's file is not known"))?;
    let mut command = std::process::Command::new(program);
    command.arg("--game").arg(game_dir).arg("--show-hub");
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    command.spawn().map(|_| ())
}

fn main() {
    // Remembered now: Linux reports another place once an update moved the file.
    let _ = hub_update::launcher::program_path();
    let args = parse_args();
    let exe_dir = program_dir(std::env::current_exe().ok(), std::env::var_os("APPIMAGE").map(PathBuf::from));
    let system = SystemDirs::from_env();
    let beside = GameContext::load(&exe_dir).ok();
    let mut hub_dir = state::choose_hub_dir(&exe_dir, &system, beside.as_ref().map(|c| c.id()));
    let _ = std::fs::create_dir_all(&hub_dir);
    set_log_path(Some(hub_dir.join("recomp-hub.log")));
    log(&format!("Recomp Hub {VERSION} starting ({} {})", std::env::consts::OS, std::env::consts::ARCH));
    let mut settings: HubSettings = state::load_json(&state::settings_path(&hub_dir));
    apply_language(&settings);
    let mut recovered = Vec::new();
    let mut found = find_game_dir(&args, &exe_dir, &settings, &mut recovered).map(|d| GameContext::load(&d));
    // The folder a game was installed from opens the installed copy (not with --game: that names
    // the folder to open).
    if args.game.is_none() {
        found = found.map(|loaded| {
            loaded.map(|ctx| {
                let (opened, dir) = install_screen::follow_install(ctx, &hub_dir);
                if dir != hub_dir {
                    hub_dir = dir;
                    set_log_path(Some(hub_dir.join("recomp-hub.log")));
                    settings = state::load_json(&state::settings_path(&hub_dir));
                }
                opened
            })
        });
    }
    let settings_file = state::settings_path(&hub_dir);
    // First run: the system's "high contrast" becomes the starting choice (once; after that the
    // player's own choice wins). Reduced motion starts off; the player turns it on in Settings.
    let system_prefs = hub_core::system_accessibility();
    if settings.apply_system_preferences_once(system_prefs.high_contrast.unwrap_or(false))
        && let Err(e) = state::save_json(&settings_file, &settings)
    {
        log(&format!("settings not saved: {e}"));
    }
    apply_language(&settings);

    let mut session = None;
    let mut no_game_text = tr!(
        "Recomp Hub opens a game from its folder. Place Recomp Hub in a game folder that contains recomp-hub.toml or recomplauncher.json, start it with --game <folder>, or choose the folder now."
    );
    let mut no_game_title = String::new();
    let mut already_open = false;
    match found {
        Some(Ok(ctx)) => match Session::open(ctx, &hub_dir) {
            Err(message) => {
                // Another Recomp Hub has this game open: say so and start nothing (also no
                // direct launch).
                if std::env::var(NO_DIALOG_ENV).is_ok_and(|v| v == "1") {
                    eprintln!("{message}");
                    std::process::exit(EXIT_ALREADY_OPEN);
                }
                no_game_title = tr!("Already open");
                no_game_text = message;
                already_open = true;
            }
            Ok(mut s) => {
            s.startup_notes.splice(0..0, recovered);
            if !args.show_hub
                && s.state.direct_launch
                && s.ctx.manifest.launch.supports_direct_launch
                && s.status().is_ready()
            {
                match direct_launch(&s.ctx, &s.state, &s.hub_game_dir, &s.log_dir) {
                    Ok(Some(code)) => std::process::exit(code),
                    Ok(None) => log("the game asked for the launcher"),
                    Err(message) => {
                        log(&message);
                        s.startup_notes.push(message);
                    }
                }
            }
            session = Some(s);
            }
        },
        Some(Err(e)) => {
            log(&format!("manifest: {e}"));
            no_game_text = tr!("The game folder's recomp-hub.toml could not be used.\n\n{error}", error = e);
        }
        None => {}
    }

    let ui = match open_window(AppWindow::new) {
        Ok(ui) => ui,
        Err(e) => {
            log(&format!("cannot open the window: {e}"));
            eprintln!("Recomp Hub cannot open its window: {e}");
            std::process::exit(EXIT_NO_WINDOW);
        }
    };
    ui.set_no_game_text(s(&no_game_text));
    ui.set_no_game_title(s(&no_game_title));
    ui.set_no_game_can_browse(!already_open);
    select_ui_language();
    APP.with(|cell| {
        *cell.borrow_mut() = Some(App {
            ui: ui.as_weak(),
            hub_dir,
            settings,
            game: None,
            browser: None,
            last_input_dir: None,
            pad_names: vec![],
            pad_style: gamepad::Style::Keyboard,
            held_for_capture: false,
            task_cancel: Arc::new(AtomicBool::new(false)),
            task_busy: false,
            copying: false,
            install_parent: None,
            install_portable: false,
            menu: Rc::new(VecModel::default()),
            presets_from_page: false,
            poll_timer: slint::Timer::default(),
            toast_generation: 0,
            armed_generation: 0,
            return_screen: SCREEN_HOME,
            quit_after_game: false,
            mods_rows: Rc::new(VecModel::default()),
            mods_last_dir: None,
            exe_dir,
            focus_memory: RefCell::new(ui_logic::FocusMemory::default()),
            restore_generation: Cell::new(0),
            pick_language: false,
            keyboard: None,
            sounds: sounds::Sounds::default(),
            animation: RefCell::default(),
            link: None,
        })
    });
    with_app(|app| {
        ui.set_mods_rows(ModelRc::from(app.mods_rows.clone()));
        ui.set_menu(ModelRc::from(app.menu.clone()));
    });
    wire_callbacks(&ui);
    with_app(|app| {
        app.apply_theme();
        match session {
            Some(s) => app.open_session(s),
            None => app.show_screen(9),
        }
    });

    let weak = ui.as_weak();
    std::thread::Builder::new()
        .name("controller".into())
        .spawn(move || {
            gamepad::run(move |message| {
                let weak = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = weak.upgrade() else { return };
                    match message {
                        gamepad::Message::Press { button, action } => {
                            // The controller page may be waiting for this button.
                            let taken = with_app(|app| {
                                let taken = app.capture_press(button);
                                app.held_for_capture = taken;
                                taken
                            });
                            if let Some(action) = action.filter(|_| taken != Some(true)) {
                                on_pad_action(&ui, action);
                            }
                        }
                        gamepad::Message::Direction { action, repeat } => {
                            // No moving while the page waits, nor by a direction button that was
                            // just assigned and is still held.
                            let ignored = with_app(|app| {
                                app.held_for_capture &= repeat;
                                app.held_for_capture || app.capturing()
                            });
                            if ignored != Some(true) {
                                on_pad_action(&ui, action);
                            }
                        }
                        gamepad::Message::Controllers { names, style } => {
                            with_app(|app| {
                                app.pad_names = names;
                                app.pad_style = if app.pad_names.is_empty() { gamepad::Style::Keyboard } else { style };
                                app.update_prompts();
                                // The controller page names the buttons of the controller in use.
                                if ui.get_screen() == options_screens::SCREEN_CONTROLLER && !app.capturing() {
                                    app.options_refresh_if_shown();
                                }
                            });
                        }
                    }
                });
            })
        })
        .ok();

    ui.window().on_close_requested(|| match with_app(|app| app.request_close()).unwrap_or(CloseAction::Quit) {
        CloseAction::KeepOpen => slint::CloseRequestResponse::KeepWindowShown,
        CloseAction::WaitForGame => slint::CloseRequestResponse::HideWindow,
        CloseAction::Quit => {
            slint::quit_event_loop().ok();
            slint::CloseRequestResponse::HideWindow
        }
    });
    if let Err(e) = ui.show() {
        log(&format!("cannot show the window: {e}"));
        eprintln!("Recomp Hub cannot open its window: {e}");
        std::process::exit(EXIT_NO_WINDOW);
    }
    keep_on_screen(ui.as_weak(), 40);
    // Some systems make the window only here, so a missing OpenGL shows up as an error of the loop.
    let result = slint::run_event_loop_until_quit();
    if let Err(e) = &result {
        log(&format!("event loop: {e}"));
        eprintln!("Recomp Hub cannot open its window: {e}");
    }
    log("Recomp Hub closed");
    if result.is_err() {
        std::process::exit(EXIT_NO_WINDOW);
    }
}

// ----------------------------------------------------------------------------- input

fn send_key(ui: &AppWindow, key: slint::platform::Key) {
    let text: SharedString = key.into();
    ui.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
    ui.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
}

/// Moves and, if needed, shrinks the new window when it reaches past the screen's free area. The
/// system makes the window only once the event loop runs; until then Slint says it is at 0, 0 with
/// its smallest size, so this looks again for up to `tries` times 50 ms.
fn keep_on_screen(ui: slint::Weak<AppWindow>, tries: u32) {
    let Some(area) = hub_core::system::work_area() else { return };
    slint::Timer::single_shot(Duration::from_millis(50), move || {
        let Some(strong) = ui.upgrade() else { return };
        let window = strong.window();
        let (at, size) = (window.position(), window.size());
        if (at.x, at.y) == (0, 0) {
            if tries > 1 {
                keep_on_screen(ui, tries - 1);
            }
            return;
        }
        // Slint gives the size without the frame: title bar and borders, generously.
        let scale = window.scale_factor();
        let (frame_w, frame_h) = ((16.0 * scale).ceil() as i32, (40.0 * scale).ceil() as i32);
        let outer = (at.x, at.y, size.width as i32 + frame_w, size.height as i32 + frame_h);
        if let Some((x, y, w, h)) = ui_logic::fit_window(outer, area) {
            window.set_size(slint::PhysicalSize::new((w - frame_w).max(1) as u32, (h - frame_h).max(1) as u32));
            window.set_position(slint::PhysicalPosition::new(x, y));
            log(&format!("window moved into the screen's free area: {outer:?} -> {:?}", (x, y, w, h)));
        }
    });
}

/// Creates the window. On Linux the window library panics when a system library is missing
/// (libxkbcommon-x11 on X11); that becomes an error, so it reaches the log like any other.
fn open_window<T>(create: impl FnOnce() -> Result<T, slint::PlatformError>) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(create)) {
        Ok(Ok(window)) => Ok(window),
        Ok(Err(e)) => Err(e.to_string()),
        Err(panic) => Err(panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
            .unwrap_or_else(|| "internal error".to_string())),
    }
}

fn on_pad_action(ui: &AppWindow, action: gamepad::Action) {
    // While the game runs, the controller belongs to the game.
    if with_app(|app| app.playing()).unwrap_or(false) {
        return;
    }
    use slint::platform::Key;
    let keyboard_open = ui.get_kb_open();
    let columns = ui.get_screen() == options_screens::SCREEN_CONTROLLER;
    match action {
        // The on-screen keyboard is a grid: directions move between keys.
        gamepad::Action::Up if keyboard_open => send_key(ui, Key::UpArrow),
        gamepad::Action::Down if keyboard_open => send_key(ui, Key::DownArrow),
        gamepad::Action::Left if keyboard_open => send_key(ui, Key::LeftArrow),
        gamepad::Action::Right if keyboard_open => send_key(ui, Key::RightArrow),
        // The controller page has two columns: directions move as on screen.
        gamepad::Action::Up if columns => send_key(ui, Key::UpArrow),
        gamepad::Action::Down if columns => send_key(ui, Key::DownArrow),
        gamepad::Action::Left if columns => send_key(ui, Key::LeftArrow),
        gamepad::Action::Right if columns => send_key(ui, Key::RightArrow),
        gamepad::Action::Confirm => {
            // Confirm on a text field opens Recomp Hub's keyboard, unless Steam's own keyboard
            // is there (it types into the field; Confirm then saves).
            let opened = ui.get_screen() == options_screens::SCREEN_TEXT
                && ui.get_text_focused()
                && !keyboard_open
                && !ui_logic::steam_keyboard_available(|k| std::env::var(k).ok())
                && with_app(|app| app.open_keyboard()).unwrap_or(false);
            if !opened {
                send_key(ui, Key::Return);
            }
        }
        gamepad::Action::Back => {
            with_app(|app| app.back());
        }
        direction => {
            with_app(|app| app.sound(sounds::Cue::Navigate));
            send_key(ui, if direction.backwards() == Some(true) { Key::Backtab } else { Key::Tab });
        }
    }
}

fn wire_callbacks(ui: &AppWindow) {
    let weak = ui.as_weak();
    ui.global::<Nav>().on_move(move |delta| {
        with_app(|app| app.sound(sounds::Cue::Navigate));
        let weak = weak.clone();
        // Not from inside the key handler that called us.
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak.upgrade() {
                send_key(&ui, if delta < 0 { slint::platform::Key::Backtab } else { slint::platform::Key::Tab });
            }
        });
    });
    ui.global::<Nav>().on_back(|| {
        with_app(|app| app.back());
    });
    ui.global::<Nav>().on_sound(|cue| {
        with_app(|app| app.sound(if cue == 0 { sounds::Cue::Navigate } else { sounds::Cue::Confirm }));
    });
    ui.global::<Nav>().on_zoom(|step| {
        with_app(|app| app.zoom(step));
    });
    ui.on_play(|| {
        with_app(|app| app.play());
    });
    ui.on_open_setup(|| {
        with_app(|app| app.open_setup(true));
    });
    ui.on_open_settings(|| {
        with_app(|app| {
            // "Automatic (125%)" follows the window's size: read it again.
            app.refresh_settings();
            app.show_screen(SCREEN_SETTINGS);
        });
    });
    ui.on_open_info(|| {
        with_app(|app| app.open_info());
    });
    ui.on_menu_action(|i| {
        with_app(|app| app.menu_action(i.max(0) as usize));
    });
    ui.on_install_browse(|| {
        with_app(|app| app.install_browse());
    });
    ui.on_install_start(|| {
        with_app(|app| app.install_start());
    });
    ui.on_install_keep(|| {
        with_app(|app| {
            if app.install_portable {
                app.keep_data_here();
            }
            app.setup_next();
        });
    });
    ui.on_install_toggle_portable(|| {
        with_app(|app| app.install_toggle_portable());
    });
    ui.on_start_shaders(|| {
        with_app(|app| app.start_shaders());
    });
    ui.on_go_home(|| {
        with_app(|app| app.go_home());
    });
    ui.on_setup_next(|| {
        with_app(|app| app.setup_next());
    });
    ui.on_setup_back(|| {
        with_app(|app| app.setup_back());
    });
    ui.on_browse_input(|| {
        with_app(|app| app.browse_input());
    });
    ui.on_cancel_task(|| {
        with_app(|app| app.task_cancel.store(true, Ordering::Relaxed));
    });
    ui.on_start_prepare(|| {
        with_app(|app| app.start_prepare());
    });
    ui.on_select_preset(|i| {
        with_app(|app| app.select_preset(i as usize));
    });
    ui.on_apply_preset(|| {
        with_app(|app| {
            if app.apply_preset() {
                app.leave_graphics();
            }
        });
    });
    ui.on_setting_action(|i| {
        with_app(|app| app.setting_action(i));
    });
    let restored = ui.as_weak();
    ui.on_window_restored(move || {
        if let Some(ui) = restored.upgrade() {
            ui.window().request_redraw();
        }
    });
    ui.on_open_folder(|i| {
        with_app(|app| app.open_folder(i as usize));
    });
    ui.on_open_link(|i| {
        with_app(|app| app.open_link(i as usize));
    });
    ui.on_open_support(|| {
        with_app(|app| app.open_support());
    });
    ui.on_open_hub_discord(|| {
        with_app(|app| app.ask_open_link(&tr!("Join 8bitninja64 on Discord"), HUB_DISCORD_URL));
    });
    ui.on_open_hub_support(|| {
        with_app(|app| app.ask_open_link(&tr!("Buy me a coffee"), HUB_SUPPORT_URL));
    });
    ui.on_browse_move(|d| {
        with_app(|app| {
            if let Some((b, _)) = app.browser.as_mut() {
                b.move_by(d as i64);
            }
            app.sound(sounds::Cue::Navigate);
            app.show_browser();
        });
    });
    ui.on_browse_activate(|| {
        with_app(|app| app.browse_activate(None));
    });
    ui.on_browse_click(|i| {
        with_app(|app| app.browse_activate(Some(i as usize)));
    });
    ui.on_browse_cancel(|| {
        with_app(|app| app.browse_cancel());
    });
    ui.on_browse_game_folder(|| {
        with_app(|app| app.browse_game_folder());
    });
    ui.on_quit(|| {
        let action = with_app(|app| app.request_close()).unwrap_or(CloseAction::Quit);
        match action {
            CloseAction::KeepOpen => {}
            CloseAction::WaitForGame => {
                with_app(|app| {
                    let _ = app.ui().hide();
                });
            }
            CloseAction::Quit => {
                slint::quit_event_loop().ok();
            }
        }
    });
    ui.on_open_updates(|| {
        with_app(|app| app.open_updates());
    });
    ui.on_open_diagnostics(|| {
        with_app(|app| app.open_diagnostics());
    });
    ui.on_update_action(|i| {
        with_app(|app| app.update_action(i));
    });
    ui.on_diag_action(|i| {
        with_app(|app| app.diag_action(i));
    });
    ui.on_component_action(|i, button| {
        with_app(|app| app.component_action(i.max(0) as usize, button));
    });
    ui.on_mods_action(|row, button| {
        with_app(|app| app.mods_action(row.max(0) as usize, button));
    });
    ui.on_mods_confirm(|yes| {
        with_app(|app| app.mods_confirm(yes));
    });
    ui.on_page_action(|i| {
        with_app(|app| app.options_page_action(i.max(0) as usize));
    });
    ui.on_pad_action(|i| {
        with_app(|app| app.pad_row_action(i.max(0) as usize));
    });
    ui.on_pad_reset(|| {
        with_app(|app| app.pad_reset());
    });
    ui.on_pick_choose(|i| {
        with_app(|app| {
            if app.pick_language {
                app.choose_language(i.max(0) as usize);
            } else {
                app.options_pick(i.max(0) as usize);
            }
        });
    });
    ui.on_kb_press(|i| {
        with_app(|app| app.kb_press(i.max(0) as usize));
    });
    ui.on_kb_nav(|i, dx, dy| {
        with_app(|app| {
            app.sound(sounds::Cue::Navigate);
            app.kb_nav(i.max(0) as usize, dx, dy);
        });
    });
    ui.on_open_about(|| {
        with_app(|app| app.open_about());
    });
    ui.on_open_notices(|| {
        with_app(|app| app.open_notices());
    });
    ui.on_open_source(|| {
        with_app(|app| app.open_source());
    });
    ui.on_link_answer(|open| {
        with_app(|app| app.link_answer(open));
    });
    ui.on_text_edited(|text| {
        with_app(|app| app.options_text_edited(&text));
    });
    ui.on_text_save(|text| {
        with_app(|app| app.options_text_save(&text));
    });
    ui.on_ask_answer(|yes| {
        with_app(|app| app.options_ask_answer(yes));
    });
    ui.on_mods_cancel(|| {
        with_app(|app| {
            if let Some(g) = &app.game
                && g.mods.cancellable
            {
                g.mods.cancel.store(true, Ordering::Relaxed);
                log("mods: cancel requested");
            }
        });
    });
}

// ------------------------------------------------------------------------------- the app

impl App {
    fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("the window exists while the app runs")
    }

    fn playing(&self) -> bool {
        self.game.as_ref().is_some_and(|g| g.process.is_some())
    }

    fn save_settings(&self) {
        let _ = state::save_json(&state::settings_path(&self.hub_dir), &self.settings);
    }

    /// The window is being closed (or Quit was chosen): what to do, with a message or a log line.
    fn request_close(&mut self) -> CloseAction {
        if self.copying {
            self.toast(tr!("The game is being copied. Wait until it is finished, or cancel it first."));
            return CloseAction::KeepOpen;
        }
        let (updating, mods_busy, safe_run_playing) = self
            .game
            .as_ref()
            .map(|g| (g.updating(), g.mods.busy.is_some(), g.process.is_some() && g.safe_run))
            .unwrap_or_default();
        let action = close_action(updating, mods_busy, safe_run_playing);
        match action {
            CloseAction::KeepOpen if updating => {
                // Closing during an install would stop it half way (it would be rolled back at the
                // next start); ask the player to wait or cancel instead.
                self.toast(tr!("An update is being installed. Wait until it is finished, or cancel it first."));
            }
            CloseAction::KeepOpen => {
                // A mod being copied or moved: quitting would leave it for the start-up recovery.
                let cancellable = self.game.as_ref().is_some_and(|g| g.mods.cancellable);
                self.toast(if cancellable {
                    tr!("A mod is being added. Wait until it is finished, or cancel it first.")
                } else {
                    tr!("A mod change is running. Wait a moment until it is finished.")
                });
            }
            CloseAction::WaitForGame => {
                log("window closed during a safe mode run: quitting when the game ends");
                self.quit_after_game = true;
            }
            CloseAction::Quit => {}
        }
        action
    }

    fn toast(&mut self, text: impl AsRef<str>) {
        let text = text.as_ref();
        self.toast_generation += 1;
        let generation = self.toast_generation;
        let ui = self.ui();
        ui.set_toast(s(text));
        ui.set_toast_shown(true);
        let seconds = 3 + (text.len() / 40) as u64;
        slint::Timer::single_shot(Duration::from_secs(seconds.min(9)), move || {
            with_app(|app| {
                if app.toast_generation == generation {
                    // Fade out, then remove.
                    app.ui().set_toast_shown(false);
                    slint::Timer::single_shot(Duration::from_millis(TOAST_FADE_MS), move || {
                        with_app(|app| {
                            if app.toast_generation == generation {
                                app.ui().set_toast(s(""));
                            }
                        });
                    });
                }
            });
        });
    }

    /// The theme of the open game (or Recomp Hub's own without a game) for the player's choices.
    fn resolved_theme(&self) -> theme::Resolved {
        match &self.game {
            Some(g) => theme::resolve(Some(&g.ctx), &g.state.theme),
            None => theme::resolve(None, &theme::ThemeChoice::default()),
        }
    }

    /// Reads the game's sound files again when they changed (made by preparation, say).
    fn refresh_sounds(&self) {
        let files = match &self.game {
            Some(g) => g.ctx.manifest.sounds.prepared.all().map(|(_, t)| t.and_then(|t| g.ctx.resolve_path(t).ok())),
            None => Default::default(),
        };
        self.sounds.set_files(files);
    }

    /// Plays an interface sound at the player's volume (nothing while the game runs).
    fn sound(&self, cue: sounds::Cue) {
        if !self.playing() {
            self.sounds.play(cue, self.settings.sound_volume);
        }
    }

    /// Background, logo and window icon from the theme's layers. A picture the decoder still
    /// refuses is left out (the window falls back to no picture), and logged.
    fn apply_pictures(&self, resolved: &theme::Resolved) {
        let ui = self.ui();
        let load = |pic: &Option<theme::Picture>| {
            let pic = pic.as_ref()?;
            match slint::Image::load_from_path(&pic.path) {
                Ok(img) => Some(img),
                Err(_) => {
                    log(&format!("theme: {} could not be decoded", pic.path.display()));
                    None
                }
            }
        };
        match load(&resolved.background_picture) {
            Some(img) => {
                ui.set_background_art(img);
                ui.set_has_background(true);
            }
            None => ui.set_has_background(false),
        }
        match load(&resolved.logo) {
            Some(img) => {
                ui.set_logo_art(img);
                ui.set_has_logo(true);
            }
            None => ui.set_has_logo(false),
        }
        // The window icon: the game's icon when it loads, else Recomp Hub's.
        match load(&resolved.icon) {
            Some(img) => {
                ui.set_window_icon(img);
                ui.set_has_window_icon(true);
            }
            None => ui.set_has_window_icon(false),
        }
        for problem in &resolved.problems {
            log(&format!("theme: {problem}"));
        }
        // A moving background shows over the static one once its frames are read.
        self.update_animation(resolved.background_animation.as_ref());
    }

    fn apply_theme(&self) {
        self.refresh_sounds();
        let ui = self.ui();
        let t = ui.global::<Theme>();
        t.set_auto_scale(self.settings.ui_scale_auto);
        t.set_scale(self.settings.ui_scale.clamp(50, 300) as f32 / 100.0);
        t.set_reduced_motion(self.settings.reduced_motion);
        t.set_high_contrast(self.settings.high_contrast);
        let resolved = self.resolved_theme();
        let p = if self.settings.high_contrast {
            ui_logic::high_contrast_palette()
        } else {
            // The theme's colors, corrected where text or the accent would be hard to read.
            let rgb = |hex: Option<&str>| hex.and_then(hub_manifest::parse_color).map(|(r, g, b)| ui_logic::Rgb(r, g, b));
            ui_logic::palette(rgb(resolved.primary.hex.as_deref()), rgb(resolved.accent.hex.as_deref()), rgb(resolved.background.hex.as_deref()))
        };
        // The game's menu capitals go with the game's own colors, its font with its pictures. High
        // contrast keeps the system's font, which is the easier one to read.
        let style = self.game.as_ref().filter(|g| g.state.theme.preset.is_none()).map(|g| &g.ctx.manifest.theme);
        t.set_capitals(style.is_some_and(|m| m.capitals));
        let font = resolved.font.as_ref().filter(|_| !self.settings.high_contrast).and_then(|f| {
            let family = fonts::family(&f.path);
            if family.is_none() {
                log(&format!("theme: {} is not a usable font", f.path.display()));
            }
            family
        });
        t.set_font(s(font.unwrap_or_default()));
        self.apply_pictures(&resolved);
        let c = |v: ui_logic::Rgb| slint::Color::from_rgb_u8(v.0, v.1, v.2);
        t.set_bg(c(p.bg));
        t.set_surface(c(p.surface));
        t.set_surface_2(c(p.surface_2));
        t.set_primary(c(p.primary));
        t.set_accent(c(p.accent));
        t.set_on_accent(c(p.on_accent));
        t.set_text(c(p.text));
        t.set_muted(c(p.muted));
        t.set_ok(c(p.ok));
        t.set_warn(c(p.warn));
        t.set_danger(c(p.danger));
        t.set_focus(c(p.focus));
        t.set_focus_surface(c(p.focus_surface));
        t.set_accent_focus(c(p.accent_focus));
        t.set_selected(c(p.selected));
    }

    fn update_prompts(&self) {
        let ui = self.ui();
        let (confirm, back) = self.pad_style.glyphs();
        ui.set_pad_style(self.pad_style as i32);
        ui.set_confirm_glyph(s(confirm));
        ui.set_back_glyph(s(back));
    }

    fn show_screen(&self, screen: i32) {
        let ui = self.ui();
        // A pending "Press again to confirm" never carries over to another screen.
        ui.set_armed(s(""));
        let old = ui.get_screen();
        if old != screen {
            // Focus restoration: remember the button that left this screen, and focus the one
            // that left the new screen when it was last shown (if it is there now).
            let focus = ui.global::<Focus>();
            let mut memory = self.focus_memory.borrow_mut();
            memory.leave(old, &focus.get_current());
            let key = memory.enter(screen);
            let key = if self.restore_available(&key) { key } else { String::new() };
            focus.set_restore(s(&key));
            if !key.is_empty() {
                let generation = self.restore_generation.get() + 1;
                self.restore_generation.set(generation);
                // The screen's buttons are created at the next frame; after that the screens'
                // own autofocus applies again (lists that are rebuilt).
                slint::Timer::single_shot(Duration::from_millis(RESTORE_WINDOW_MS), move || {
                    with_app(|app| {
                        if app.restore_generation.get() == generation {
                            app.ui().global::<Focus>().set_restore(s(""));
                        }
                    });
                });
            }
        }
        ui.set_screen(screen);
    }

    /// The button `key` is on its screen now and can take the focus (else the screen's own first
    /// control does).
    fn restore_available(&self, key: &str) -> bool {
        let ui = self.ui();
        let idle = !ui.get_playing();
        match key {
            "" => false,
            "home.update" => !ui.get_update_notice().is_empty(),
            "home.setup" => ui.get_has_setup() && idle,
            _ if key.starts_with("menu:") => self.menu.iter().any(|i| i.enabled && i.key == key[5..]),
            "settings.diagnostics" => ui.get_has_diagnostics(),
            "info.support" | "about.support" => ui.get_support_visible(),
            "home.coffee" | "home.discord" => ui.get_hub_support_visible(),
            "about.source" => !ui.get_about_source_url().is_empty(),
            "diag.report" => !ui.get_diag_busy(),
            _ => true,
        }
    }

    /// The two-press confirmation of destructive buttons: the first press turns the button into
    /// "Press again to confirm" for a few seconds; true when this press is the confirmation.
    fn confirm(&mut self, key: &str) -> bool {
        let ui = self.ui();
        if ui.get_armed() == key {
            ui.set_armed(s(""));
            return true;
        }
        ui.set_armed(s(key));
        self.armed_generation += 1;
        let generation = self.armed_generation;
        slint::Timer::single_shot(CONFIRM_WINDOW, move || {
            with_app(|app| {
                if app.armed_generation == generation {
                    app.ui().set_armed(s(""));
                }
            });
        });
        false
    }

    fn open_session(&mut self, mut session: Session) {
        let notes = std::mem::take(&mut session.startup_notes);
        let ui = self.ui();
        ui.set_has_diagnostics(session.has_diagnostics());
        let auto_check = session.has_updates()
            && session.state.updates.auto_check
            && auto_check_due(launch::unix_now(), session.state.updates.last_check_unix);
        let ctx = &session.ctx;
        let m = &ctx.manifest;
        ui.set_game_name(s(&m.game.name));
        apply_launcher_name(&ui, &m.game);
        let mut subtitle = Vec::new();
        if !m.game.platform.is_empty() {
            // TRANSLATORS: {platform} is the game's original console, from its manifest.
            subtitle.push(tr!("Native PC port · originally on {platform}", platform = m.game.platform));
        }
        if !m.game.version.is_empty() {
            subtitle.push(tr!("Version {version}", version = m.game.version));
        }
        ui.set_game_subtitle(s(subtitle.join("  ·  ")));
        ui.set_game_description(s(&m.game.description));
        // Pictures and colors: apply_theme, below (theme::resolve picks each layer).
        ui.set_has_setup(m.features.first_time_setup || !m.inputs.is_empty() || m.prepare.is_some());
        ui.set_can_direct_launch(m.launch.supports_direct_launch);
        ui.set_setup_steps(model(
            session
                .pages
                .iter()
                .map(|p| StepItem {
                    label: s(match p {
                        // TRANSLATORS: the steps of the setup screen, shown in a list beside it.
                        Page::Welcome => tr!("Welcome"),
                        Page::Locate(_) => tr!("Game Files"),
                        Page::Install => tr!("Install"),
                        Page::Prepare => tr!("Prepare"),
                        Page::Shaders => tr!("Shaders"),
                        // TRANSLATORS: the last setup step ("finished"), not the keyboard's Done key.
                        Page::Finish => tr!("setup step" => "Done"),
                    }),
                })
                .collect(),
        ));
        self.settings.last_game_dir = Some(session.ctx.game_dir.clone());
        self.save_settings();
        log(&format!("game: {} ({})", m.game.name, ctx.game_dir.display()));
        self.install_portable = hub_core::install::can_keep_data_here(&session.ctx);
        // The installer comes first; the launcher opens when setup is finished.
        let needs_setup = session.needs_setup();
        ui.set_installer(needs_setup);
        self.game = Some(session);
        self.apply_theme();
        self.update_prompts();
        self.refresh_settings();
        if needs_setup {
            self.open_setup(false);
        } else {
            self.go_home();
        }
        if !notes.is_empty() {
            self.toast(notes.join(" "));
        }
        if auto_check {
            // In the background, once the window is open (never in direct launch, which does
            // not get here when the game starts).
            slint::Timer::single_shot(Duration::from_secs(2), || {
                with_app(|app| {
                    if !app.playing() {
                        app.start_check(true);
                    }
                });
            });
        }
    }

    fn refresh_home(&self) {
        // After preparation or a game run the game may have made its sound files.
        self.refresh_sounds();
        // The moving background stops while the game runs and goes on after it.
        self.animation_playback();
        let ui = self.ui();
        let Some(g) = &self.game else { return };
        ui.set_update_notice(s(g.update_notice().unwrap_or_default()));
        let (text, kind, detail, label, enabled) = if g.process.is_some() {
            // TRANSLATORS: the status shown on the home screen while the game runs.
            (tr!("Playing"), 3, tr!("The game is running."), tr!("Playing..."), false)
        } else if g.updating() {
            (tr!("Updating"), 3, tr!("An update is being installed. Play is available again when it is finished."), tr!("Updating…"), false)
        } else {
            match g.status() {
                Status::Ready => (tr!("Ready to Play"), 0, String::new(), tr!("Play"), true),
                Status::SetupRequired(why) => (tr!("Setup Required"), 1, why, tr!("Set Up"), true),
                Status::Problem(why) => (tr!("Installation Problem"), 2, why, tr!("Details"), true),
            }
        };
        ui.set_status_text(s(text));
        ui.set_status_kind(kind);
        ui.set_status_detail(s(detail));
        ui.set_play_label(s(label));
        ui.set_play_enabled(enabled);
        ui.set_playing(g.process.is_some());
        let items = g.menu();
        if self.menu.iter().map(|i| i.key).eq(items.iter().map(|i| i.key.clone())) {
            for (row, item) in items.into_iter().enumerate() {
                if self.menu.row_data(row).as_ref() != Some(&item) {
                    self.menu.set_row_data(row, item);
                }
            }
        } else {
            self.menu.set_vec(items);
        }
    }

    /// An entry of the launcher's menu.
    fn menu_action(&mut self, index: usize) {
        let Some(item) = self.menu.row_data(index).filter(|i| i.enabled) else { return };
        match item.key.as_str() {
            "presets" => {
                self.presets_from_page = false;
                self.open_graphics();
            }
            "online" => self.open_online(),
            "mods" => self.open_mods(),
            "components" => self.open_components(),
            "shaders" => self.open_shaders(),
            "updates" => self.open_updates(),
            key => {
                if let Some(id) = key.strip_prefix("cat:") {
                    self.open_category(id);
                }
            }
        }
    }

    /// Back from the graphics presets.
    fn leave_graphics(&mut self) {
        if std::mem::take(&mut self.presets_from_page) {
            self.show_options_page();
        } else {
            self.go_home();
        }
    }

    fn go_home(&mut self) {
        if self.task_busy {
            self.toast(tr!("Wait for the current step to finish, or cancel it first."));
            return;
        }
        self.refresh_home();
        if self.ui().get_installer() {
            // There is no launcher to go to yet.
            return self.show_screen(SCREEN_SETUP);
        }
        self.show_screen(if self.game.is_some() { 0 } else { 9 });
    }

    fn back(&mut self) {
        match self.ui().get_screen() {
            1 => self.setup_back(),
            2 | 3 | install_screen::SCREEN_SHADERS => self.go_home(),
            SCREEN_GRAPHICS => self.leave_graphics(),
            4 => self.browse_cancel(),
            SCREEN_UPDATES => self.leave_to(self.return_screen),
            SCREEN_DIAGNOSTICS => {
                self.cancel_diagnostics();
                self.leave_to(self.return_screen);
            }
            SCREEN_REPORT => self.show_screen(SCREEN_DIAGNOSTICS),
            SCREEN_MODS => {
                if self.game.as_ref().is_some_and(|g| g.mods.confirm.is_some()) {
                    self.mods_confirm(false);
                } else {
                    self.go_home();
                }
            }
            options_screens::SCREEN_PICK if self.pick_language => {
                self.pick_language = false;
                self.leave_to(SCREEN_SETTINGS);
            }
            // Back on the on-screen keyboard is its Cancel.
            options_screens::SCREEN_TEXT if self.ui().get_kb_open() => self.close_keyboard(false),
            options_screens::SCREEN_PAGE
            | options_screens::SCREEN_CONTROLLER
            | options_screens::SCREEN_PICK
            | options_screens::SCREEN_TEXT | options_screens::SCREEN_ASK => {
                self.options_back()
            }
            SCREEN_ABOUT => self.leave_to(SCREEN_SETTINGS),
            components_screen::SCREEN_COMPONENTS => self.go_home(),
            SCREEN_NOTICES => self.show_screen(SCREEN_ABOUT),
            SCREEN_LINK => self.link_answer(false),
            _ => return,
        }
        self.sound(sounds::Cue::Back);
    }

    fn leave_to(&mut self, screen: i32) {
        if screen == SCREEN_SETTINGS {
            self.refresh_settings();
            self.show_screen(SCREEN_SETTINGS);
        } else {
            self.go_home();
        }
    }

    // ---------------------------------------------------------------- play

    fn play(&mut self) {
        self.play_mode(false);
    }

    /// Starts the game; `safe` runs it once in Safe Mode (manifest `[safe_mode]`).
    fn play_mode(&mut self, safe: bool) {
        let Some(g) = &mut self.game else { return };
        if g.process.is_some() {
            return;
        }
        if let Some(why) = start_blocker(g.busy()) {
            return self.toast(why);
        }
        match g.status() {
            Status::SetupRequired(_) => return self.open_setup(false),
            Status::Problem(_) => return self.open_info(),
            Status::Ready => {}
        }
        let mut notes = Vec::new();
        notes.extend(shader_launch_check(&g.ctx, &g.hub_game_dir));
        if safe {
            match safe_mode::apply(&g.ctx, &g.hub_game_dir) {
                Ok(_) => log("safe mode settings applied"),
                Err(e) => {
                    log(&format!("safe mode could not be applied: {e}"));
                    notes.push(tr!("Safe Mode could not change the game's settings ({error}). The game was not started.", error = e));
                    return self.toast(notes.join(" "));
                }
            }
        }
        match launch::launch_mode(&g.ctx, &g.state, &g.log_dir, safe) {
            Ok(process) => {
                log(&format!("started the game{}, pid {}", if safe { " in safe mode" } else { "" }, process.id()));
                self.sounds.play(sounds::Cue::Start, self.settings.sound_volume);
                g.state.last_launch_unix = Some(launch::unix_now());
                g.save();
                g.process = Some(process);
                g.safe_run = safe;
                let behaviour = g.state.while_playing;
                self.refresh_home();
                self.show_screen(0);
                if !notes.is_empty() {
                    self.toast(notes.join(" "));
                }
                let ui = self.ui();
                match behaviour {
                    WhilePlaying::Minimize => ui.window().set_minimized(true),
                    WhilePlaying::Close => {
                        let _ = ui.hide();
                    }
                    WhilePlaying::Stay => {}
                }
                self.poll_timer.start(slint::TimerMode::Repeated, Duration::from_millis(300), || {
                    with_app(|app| app.poll_game());
                });
            }
            Err(e) => {
                log(&format!("launch failed: {e}"));
                notes.insert(0, tr!("The game could not be started: {error}", error = e));
                if safe {
                    // Nothing ran: put the settings back right away.
                    if let Some(note) = finish_safe_run(&g.hub_game_dir) {
                        notes.push(note);
                    }
                }
                self.toast(notes.join(" "));
                self.refresh_home();
            }
        }
    }

    fn poll_game(&mut self) {
        let Some(g) = &mut self.game else { return };
        let Some(process) = &mut g.process else { return };
        let Some(exit) = process.poll() else { return };
        let log_path = process.log_path.clone();
        let wants_launcher = matches!(exit, Exit::Ended { .. }) && process.take_return_request();
        g.process = None;
        let behaviour = g.state.while_playing;
        self.poll_timer.stop();
        log(&format!("game ended: {exit:?}"));
        let safe_note = if std::mem::take(&mut g.safe_run) { finish_safe_run(&g.hub_game_dir) } else { None };
        if wants_launcher {
            log("the game asked for the launcher");
            self.quit_after_game = false;
            let _ = self.ui().show();
        }
        if self.quit_after_game {
            // The window was closed during the run; the settings are put back now.
            if let Some(note) = &safe_note {
                log(note);
            }
            slint::quit_event_loop().ok();
            return;
        }
        let ui = self.ui();
        match exit {
            Exit::FailedToStart { code } => {
                let _ = ui.show();
                ui.window().set_minimized(false);
                self.refresh_home();
                let message = failed_to_start_text(code, &log_path);
                self.ui().set_status_text(s(tr!("Could Not Start")));
                self.ui().set_status_kind(2);
                self.ui().set_status_detail(s(&message));
                self.show_screen(0);
                if let Some(note) = safe_note {
                    self.toast(&note);
                }
            }
            Exit::Ended { code, .. } => {
                if behaviour == WhilePlaying::Close && !wants_launcher {
                    slint::quit_event_loop().ok();
                    return;
                }
                ui.window().set_minimized(false);
                self.refresh_home();
                let mut notes = Vec::new();
                if let Some(code) = code.filter(|c| *c != 0) {
                    notes.push(tr!("The game ended with exit code {code}. Its output is in {file}.", code = code, file = log_path.display()));
                }
                notes.extend(safe_note);
                if !notes.is_empty() {
                    self.toast(notes.join(" "));
                }
            }
        }
        // Screens that show "not while playing" states.
        match self.ui().get_screen() {
            SCREEN_UPDATES => {
                self.ensure_installed_version();
                self.refresh_updates();
            }
            SCREEN_DIAGNOSTICS => self.refresh_diagnostics(),
            // Changes are possible again, and the game's log has news.
            SCREEN_MODS => self.refresh_mods(),
            components_screen::SCREEN_COMPONENTS => self.refresh_components(),
            // Settings can be changed again; the game may have rewritten its settings file.
            options_screens::SCREEN_PAGE | options_screens::SCREEN_CONTROLLER => self.options_refresh_if_shown(),
            install_screen::SCREEN_SHADERS => self.show_shader_state(),
            _ => {}
        }
    }

    // --------------------------------------------------------------- setup

    fn open_setup(&mut self, from_home: bool) {
        let Some(g) = &mut self.game else { return };
        if g.process.is_some() {
            return;
        }
        if g.updating() {
            return self.toast(tr!("An update is being installed. Setup is available again when it is finished."));
        }
        // Resume an interrupted setup where it stopped; Setup & Repair starts at the beginning.
        let resume = match g.state.setup_step {
            _ if from_home || g.state.setup_complete => SetupStep::Welcome,
            // Steps of earlier versions, near the end.
            SetupStep::Controller | SetupStep::Graphics => SetupStep::Finish,
            step => step,
        };
        g.page = g.pages.iter().position(|p| p.step() == resume).unwrap_or(0);
        self.show_screen(1);
        self.show_page();
    }

    fn show_page(&mut self) {
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let page = g.pages[g.page];
        ui.set_setup_index(g.page as i32);
        ui.set_setup_page(page.ui_id());
        g.state.setup_step = page.step();
        g.save();
        let m = &g.ctx.manifest;
        match page {
            Page::Welcome => {
                let mut text = tr!("Recomp Hub will get {game} ready in a few short steps.", game = m.game.name);
                if !m.inputs.is_empty() {
                    text.push(' ');
                    text.push_str(&tr!(
                        "You need your own, legally obtained copy of the original game: nothing of the game is included or downloaded, and your files are never changed."
                    ));
                }
                if m.prepare.is_some() {
                    text.push(' ');
                    text.push_str(&tr!("The game is then prepared once from your copy."));
                }
                text.push_str("\n\n");
                text.push_str(&where_things_go(g, &self.hub_dir));
                ui.set_welcome_text(s(text));
            }
            Page::Locate(i) => {
                let input = &m.inputs[i];
                let mut label = input.label.clone();
                if m.inputs.len() > 1 {
                    label = tr!("{label} ({number} of {count})", label = label, number = i + 1, count = m.inputs.len());
                }
                ui.set_input_label(s(label));
                ui.set_input_help(s(&input.help));
                match g.state.inputs.get(&input.id) {
                    Some(chosen) if state::stamp(&chosen.path) == Some((chosen.size, chosen.modified)) => {
                        ui.set_chosen_path(s(chosen.path.display().to_string()));
                        ui.set_verify_state(2);
                        ui.set_verify_text(s(match &chosen.recognized {
                            Some(name) => tr!("Checked. Recognized: {name}.", name = name),
                            None => tr!("Checked."),
                        }));
                    }
                    Some(chosen) => {
                        ui.set_chosen_path(s(chosen.path.display().to_string()));
                        ui.set_verify_state(3);
                        ui.set_verify_text(s(tr!("This file is missing or changed since it was checked. Choose it again.")));
                    }
                    None => {
                        ui.set_chosen_path(s(""));
                        ui.set_verify_state(0);
                        ui.set_verify_text(s(""));
                    }
                }
            }
            Page::Prepare => {
                let prepare = m.prepare.as_ref().unwrap();
                ui.set_prepare_label(s(&prepare.label));
                ui.set_prepare_detail(s(""));
                if prepare::is_prepared(&g.ctx, &g.state) {
                    ui.set_prepare_state(2);
                    ui.set_prepare_progress(1.0);
                    ui.set_prepare_text(s(tr!("Already prepared. Choose Back and Start again only if the game has problems.")));
                } else {
                    ui.set_prepare_state(0);
                    ui.set_prepare_progress(0.0);
                    ui.set_prepare_text(s(tr!("Choose Start when you are ready. You can keep using your computer meanwhile.")));
                }
            }
            Page::Install => self.show_install_page(),
            Page::Shaders => self.show_shader_state(),
            Page::Finish => {
                let status = g.status();
                // Only what was checked on disk counts as installed.
                if status.is_ready() {
                    g.state.setup_complete = true;
                    g.save();
                }
                ui.set_finish_ready(status.is_ready());
                match status {
                    Status::Ready => {
                        let mut text = tr!(
                            "Everything is set up and checked. Recomp Hub remembers your choices; use Setup & Repair in the launcher if anything changes."
                        );
                        if g.is_installed_copy() {
                            text.push(' ');
                            text.push_str(&tr!("The game is in {folder}: start Recomp Hub from there next time.", folder = g.ctx.game_dir.display()));
                        }
                        ui.set_finish_title(s(tr!("{game} is ready", game = g.ctx.manifest.game.name)));
                        ui.set_finish_text(s(text));
                        ui.set_installer(false);
                    }
                    Status::SetupRequired(why) | Status::Problem(why) => {
                        ui.set_finish_title(s(tr!("Not finished yet")));
                        ui.set_finish_text(s(tr!("One thing still needs attention: {problem}", problem = why)));
                    }
                }
                // Preparing may have made the game's pictures, font and sounds.
                self.apply_theme();
            }
        }
    }

    fn setup_next(&mut self) {
        let Some(g) = &self.game else { return };
        // With an install page the player decides there.
        if g.pages[g.page] == Page::Welcome && !g.state.setup_complete && !g.pages.contains(&Page::Install) && !g.is_installed_copy() {
            self.keep_data_here();
        }
        let Some(g) = &mut self.game else { return };
        if g.page + 1 < g.pages.len() {
            g.page += 1;
            self.show_page();
        }
    }

    fn setup_back(&mut self) {
        if self.task_busy {
            return;
        }
        let Some(g) = &mut self.game else { return };
        if g.page == 0 {
            if !self.ui().get_installer() {
                self.go_home();
            }
        } else {
            g.page -= 1;
            self.show_page();
        }
    }

    // ------------------------------------------------------- choosing files

    fn browse_input(&mut self) {
        let Some(g) = &self.game else { return };
        let Page::Locate(i) = g.pages[g.page] else { return };
        let input = &g.ctx.manifest.inputs[i];
        let target = Target {
            files: input.kinds.contains(&hub_manifest::InputKind::File),
            folders: input.kinds.contains(&hub_manifest::InputKind::Folder),
            extensions: input.extensions.clone(),
            folder_markers: input.folder_requires.first().cloned().into_iter().collect(),
        };
        let saved = g.state.inputs.get(&input.id).and_then(|c| c.path.parent().map(Path::to_path_buf));
        let start = ui_logic::browse_start(saved, self.last_input_dir.clone());
        let title = input.label.clone();
        let hint = match (target.files, target.folders) {
            (true, true) => tr!(
                "Choose a {extensions} file, or open the game's folder and choose \"Use this folder\".",
                extensions = ext_list(&target.extensions)
            ),
            (true, false) => tr!("Choose a {extensions} file.", extensions = ext_list(&target.extensions)),
            _ => tr!("Open the folder and choose \"Use this folder\"."),
        };
        self.browser = Some((Browser::new(target, start), BrowsePurpose::Input(i)));
        let ui = self.ui();
        ui.set_browse_title(s(title));
        ui.set_browse_hint(s(hint));
        self.show_screen(4);
        self.show_browser();
    }

    fn browse_game_folder(&mut self) {
        let target = Target {
            files: false,
            folders: true,
            extensions: vec![],
            folder_markers: vec![hub_manifest::FILE_NAME.into(), hub_manifest::compat::FILE_NAME.into()],
        };
        let start = self.settings.last_game_dir.clone();
        self.browser = Some((Browser::new(target, start), BrowsePurpose::GameFolder));
        let ui = self.ui();
        ui.set_browse_title(s(tr!("Choose the game's folder")));
        ui.set_browse_hint(s(tr!("Open the folder of a game release that contains recomp-hub.toml or recomplauncher.json, then choose \"Use this folder\".")));
        self.show_screen(4);
        self.show_browser();
    }

    fn show_browser(&self) {
        let Some((b, _)) = &self.browser else { return };
        let ui = self.ui();
        ui.set_browse_path(s(match &b.error {
            Some(e) => format!("{}  —  {e}", b.location()),
            None => b.location(),
        }));
        let rows: Vec<BrowseRow> = b
            .visible()
            .iter()
            .map(|r| BrowseRow {
                label: s(&r.label),
                detail: s(&r.detail),
                kind: match r.kind {
                    browser::RowKind::Folder => 0,
                    browser::RowKind::File => 1,
                    browser::RowKind::UseFolder => 2,
                    browser::RowKind::Up => 3,
                    browser::RowKind::Place => 4,
                },
            })
            .collect();
        ui.set_browse_rows(model(rows));
        ui.set_browse_selected((b.selected - b.top) as i32);
    }

    fn browse_activate(&mut self, clicked: Option<usize>) {
        let Some((b, _)) = self.browser.as_mut() else { return };
        let result = match clicked {
            Some(i) => b.click(i),
            None => b.activate(),
        };
        match result {
            Activated::Moved | Activated::Nothing => self.show_browser(),
            Activated::Chosen(path) => {
                let (_, purpose) = self.browser.take().unwrap();
                match purpose {
                    BrowsePurpose::Input(i) => {
                        self.last_input_dir = path.parent().map(Path::to_path_buf);
                        self.show_screen(1);
                        self.show_page();
                        self.verify_choice(i, path);
                    }
                    BrowsePurpose::GameFolder => match GameContext::load(&path).map(|ctx| Session::open(ctx, &self.hub_dir)) {
                        Ok(Ok(session)) => {
                            self.focus_memory.borrow_mut().clear();
                            self.open_session(session);
                        }
                        Ok(Err(message)) => {
                            // Another Recomp Hub has that game open: this one may choose another.
                            self.ui().set_no_game_text(s(message));
                            self.show_screen(SCREEN_NO_GAME);
                        }
                        Err(e) => {
                            self.ui().set_no_game_text(s(tr!(
                                "{file} could not be used.\n\n{error}",
                                file = path.display(),
                                error = e
                            )));
                            self.show_screen(SCREEN_NO_GAME);
                        }
                    },
                    BrowsePurpose::InstallPlace => self.install_place_chosen(Some(path)),
                    BrowsePurpose::AddMod(kind) => {
                        self.mods_last_dir = path.parent().map(Path::to_path_buf);
                        self.show_mods();
                        self.start_mods_op(ModOp::Add { kind, source: path, replace: false });
                    }
                    BrowsePurpose::ThemeBackground => {
                        self.leave_to(SCREEN_SETTINGS);
                        match theme::check_picture(&path) {
                            Ok(()) => {
                                if let Some(g) = &mut self.game {
                                    g.state.theme.background = Some(path);
                                    g.save();
                                }
                                self.apply_theme();
                                self.refresh_settings();
                            }
                            Err(e) => {
                                log(&format!("theme: {}: {e}", path.display()));
                                self.toast(picture_error(&e));
                            }
                        }
                    }
                }
            }
        }
    }

    fn browse_cancel(&mut self) {
        let Some((_, purpose)) = self.browser.take() else { return };
        match purpose {
            BrowsePurpose::Input(_) => {
                self.show_screen(1);
                self.show_page();
            }
            BrowsePurpose::GameFolder => self.show_screen(9),
            BrowsePurpose::InstallPlace => self.install_place_chosen(None),
            BrowsePurpose::AddMod(_) => self.show_mods(),
            BrowsePurpose::ThemeBackground => self.leave_to(SCREEN_SETTINGS),
        }
    }

    fn verify_choice(&mut self, index: usize, path: PathBuf) {
        let Some(g) = &self.game else { return };
        let input = g.ctx.manifest.inputs[index].clone();
        let ui = self.ui();
        ui.set_chosen_path(s(path.display().to_string()));
        ui.set_verify_state(1);
        ui.set_verify_progress(0.0);
        ui.set_verify_text(s(tr!("Checking your files...")));
        self.task_cancel.store(false, Ordering::Relaxed);
        self.task_busy = true;
        let cancel = self.task_cancel.clone();
        std::thread::spawn(move || {
            let mut last_post = Instant::now();
            let mut progress = |f: f32| {
                if last_post.elapsed() > Duration::from_millis(80) {
                    last_post = Instant::now();
                    post(move |app| app.ui().set_verify_progress(f));
                }
            };
            let result = verify::verify_input(&input, &path, &mut progress, &cancel);
            post(move |app| {
                app.task_busy = false;
                let ui = app.ui();
                let Some(g) = &mut app.game else { return };
                match result {
                    Ok(v) => {
                        let (size, modified) = state::stamp(&path).unwrap_or((0, 0));
                        let previous = g.state.inputs.get(&input.id).map(|c| c.path.clone());
                        g.state.inputs.insert(
                            input.id.clone(),
                            ChosenInput { path: path.clone(), size, modified, recognized: v.recognized.clone() },
                        );
                        g.save();
                        log(&format!("input {} accepted: {}", input.id, v.summary));
                        ui.set_verify_state(2);
                        let mut text = v.summary;
                        if previous.is_some_and(|p| p != path) && g.ctx.manifest.prepare.is_some() {
                            text.push(' ');
                            text.push_str(&tr!(
                                "You chose different files than before: prepare the game again in the next step if it does not start."
                            ));
                        }
                        ui.set_verify_text(s(text));
                    }
                    Err(e) => {
                        log(&format!("input {} refused: {e}", input.id));
                        ui.set_verify_state(3);
                        ui.set_verify_text(s(tr!("This was not accepted: {error}", error = e)));
                    }
                }
            });
        });
    }

    // ------------------------------------------------------------- prepare

    fn start_prepare(&mut self) {
        let Some(g) = &self.game else { return };
        if self.task_busy {
            return;
        }
        let ctx = g.ctx.clone();
        let inputs = launch::input_paths(&g.state);
        let mut stamps = g.state.prepare_stamps.clone();
        let log_path = g.log_dir.join("prepare.log");
        let ui = self.ui();
        ui.set_prepare_state(1);
        ui.set_prepare_progress(if ctx.manifest.prepare.as_ref().unwrap().progress == hub_manifest::ProgressProtocol::None { -1.0 } else { 0.0 });
        ui.set_prepare_text(s(tr!("Starting...")));
        ui.set_prepare_detail(s(""));
        self.task_cancel.store(false, Ordering::Relaxed);
        self.task_busy = true;
        let cancel = self.task_cancel.clone();
        log("preparation started");
        std::thread::spawn(move || {
            let mut last_detail = Instant::now();
            let mut on_event = |event: prepare::Event| match event {
                prepare::Event::Progress { fraction, text } => post(move |app| {
                    let ui = app.ui();
                    ui.set_prepare_progress(fraction);
                    if !text.is_empty() {
                        ui.set_prepare_text(s(text));
                    }
                }),
                prepare::Event::Line(line) => {
                    if last_detail.elapsed() > Duration::from_millis(60) {
                        last_detail = Instant::now();
                        post(move |app| app.ui().set_prepare_detail(s(line)));
                    }
                }
                prepare::Event::Step { index, count, label, skipped } => post(move |app| {
                    let (n, count) = (index + 1, count);
                    let text = if skipped {
                        tr!("Step {n} of {count}: {label}. Done and unchanged, so it is skipped.", n = n, count = count, label = label)
                    } else {
                        tr!("Step {n} of {count}: {label}", n = n, count = count, label = label)
                    };
                    let ui = app.ui();
                    ui.set_prepare_text(s(text));
                    ui.set_prepare_detail(s(""));
                    if skipped && ui.get_prepare_progress() >= 0.0 {
                        ui.set_prepare_progress(n as f32 / count as f32);
                    }
                }),
            };
            let result = prepare::run(&ctx, &inputs, &mut stamps, &log_path, &mut on_event, &cancel);
            post(move |app| {
                app.task_busy = false;
                // Steps that succeeded keep their stamps whatever happened after them.
                let mut pending = None;
                if let Some(g) = &mut app.game {
                    g.state.prepare_stamps = stamps;
                    if result.is_ok() {
                        // Prepared: the version the last update installed works now.
                        if let Some(v) = g.state.updates.prepare_pending.take() {
                            log(&format!("update: {v} is prepared, another update may replace the backup now"));
                        }
                    } else if g.state.updates.prepare_pending.is_some() {
                        pending = hub_update::backup_version(&g.ctx.game_dir);
                    }
                    g.save();
                }
                let ui = app.ui();
                match result {
                    Ok(()) => {
                        log("preparation finished");
                        ui.set_prepare_state(2);
                        ui.set_prepare_progress(1.0);
                        ui.set_prepare_text(s(tr!("Done. The game is prepared.")));
                        ui.set_prepare_detail(s(""));
                    }
                    Err(prepare::PrepareError::WrongInput { input, message }) => {
                        log(&format!("preparation refused input {input}: {message}"));
                        // The game knows best: send the player back to choosing that input.
                        if let Some(g) = &mut app.game
                            && let Some(i) = g.ctx.manifest.inputs.iter().position(|x| x.id == input)
                        {
                            g.state.inputs.remove(&input);
                            g.save();
                            g.page = g.pages.iter().position(|p| *p == Page::Locate(i)).unwrap_or(g.page);
                            app.show_page();
                            let ui = app.ui();
                            ui.set_verify_state(3);
                            ui.set_verify_text(s(tr!("The game could not use this: {error}", error = message)));
                            return;
                        }
                        ui.set_prepare_state(3);
                        ui.set_prepare_text(s(message));
                    }
                    Err(e) => {
                        log(&format!("preparation failed: {e}"));
                        ui.set_prepare_state(3);
                        ui.set_prepare_text(s(tr!("The game could not be prepared: {error}", error = e)));
                        let mut detail = tr!("Full output: {file}", file = log_path.display());
                        if let Some(backup) = pending {
                            detail.push('\n');
                            detail.push_str(&tr!("Version {version} is still kept: you can return to it under Updates.", version = backup));
                        }
                        ui.set_prepare_detail(s(detail));
                    }
                }
            });
        });
    }

    // ------------------------------------------------------------ graphics

    fn open_graphics(&mut self) {
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let Some(graphics) = &g.ctx.manifest.graphics else { return };
        let items: Vec<ChoiceItem> = graphics.presets.iter().map(|p| ChoiceItem { label: s(&p.label), description: s(&p.description) }).collect();
        ui.set_presets(model(items));
        // Select the preset the settings file currently matches, if any (the same matching as
        // Recomp Options rows).
        let current = current_preset(g).ok().flatten();
        g.preset_choice = current.map(|i| i + 1).unwrap_or(0);
        ui.set_selected_preset(current.map(|i| i as i32).unwrap_or(-1));
        ui.set_graphics_text(s(preset_text(g)));
        self.show_screen(SCREEN_GRAPHICS);
    }

    fn select_preset(&mut self, index: usize) {
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        ui.set_selected_preset(index as i32);
        g.preset_choice = index + 1;
    }

    /// Writes the chosen preset into the game's settings file. False (with a message) on failure.
    fn apply_preset(&mut self) -> bool {
        let Some(g) = &mut self.game else { return false };
        if g.preset_choice == 0 {
            return true;
        }
        if g.process.is_some() {
            self.toast(tr!("Close the game first: it would overwrite the change when it exits."));
            return false;
        }
        let Some(preset) = g.ctx.manifest.graphics.as_ref().and_then(|gr| gr.presets.get(g.preset_choice - 1)).cloned() else { return true };
        let Some(path) = g.config_path() else { return true };
        // A pending Safe Mode restore would put its values back over the preset.
        let held = hub_core::options::SafeModeHold::load(&g.hub_game_dir);
        if let Some(key) = preset.set.keys().find(|k| held.holds(k)) {
            self.toast(tr!(
                "The preset was not applied: {error}",
                error = hub_core::options::OptionsError::HeldBySafeMode { key: key.clone() }
            ));
            return false;
        }
        let header = format!(
            "; {} settings, created by Recomp Hub with the {} preset.\n; Delete this file to let the game write its complete default settings.",
            g.ctx.manifest.game.name, preset.label
        );
        match hub_core::ini::apply_file(&path, &preset.set, &header) {
            Ok(backup) => {
                g.state.graphics_preset = Some(preset.id.clone());
                g.save();
                log(&format!("graphics preset {} written to {}", preset.id, path.display()));
                let mut message = tr!("{preset} settings applied.", preset = preset.label);
                if let Some(b) = backup {
                    message.push(' ');
                    message.push_str(&tr!("Your earlier settings are kept in {file}.", file = b.file_name().unwrap_or_default().to_string_lossy()));
                }
                self.toast(&message);
                true
            }
            Err(e) => {
                self.toast(tr!("The settings could not be written to {file}: {error}", file = path.display(), error = e));
                false
            }
        }
    }

    // ------------------------------------------------------------ settings

    fn refresh_settings(&self) {
        let ui = self.ui();
        let on_off = |b: bool| s(if b { tr!("On") } else { tr!("Off") });
        if let Some(g) = &self.game {
            ui.set_direct_launch_value(on_off(g.state.direct_launch));
            ui.set_while_playing_value(s(match g.state.while_playing {
                WhilePlaying::Minimize => tr!("Minimize Recomp Hub"),
                WhilePlaying::Stay => tr!("Keep it open"),
                WhilePlaying::Close => tr!("Close Recomp Hub"),
            }));
        }
        ui.set_direct_launch_on(self.game.as_ref().is_some_and(|g| g.state.direct_launch));
        self.refresh_theme_rows();
        ui.set_reduced_motion_value(on_off(self.settings.reduced_motion));
        ui.set_reduced_motion_on(self.settings.reduced_motion);
        ui.set_high_contrast_value(on_off(self.settings.high_contrast));
        ui.set_high_contrast_on(self.settings.high_contrast);
        ui.set_ui_scale_value(s(if self.settings.ui_scale_auto {
            let percent = (ui.global::<Theme>().get_auto_value() * 100.0).round();
            tr!("Automatic ({percent}%)", percent = percent)
        } else {
            tr!("{percent}%", percent = self.settings.ui_scale)
        }));
        ui.set_language_value(s(match self.settings.language.as_deref() {
            Some(code) => ui_logic::language_name(hub_i18n::resolve(code)).to_string(),
            None => tr!("System ({language})", language = ui_logic::language_name(hub_i18n::system_language())),
        }));
        let named_sounds = self.game.as_ref().is_some_and(|g| g.ctx.manifest.sounds.prepared.any());
        ui.set_has_game_sounds(named_sounds);
        ui.set_sound_volume_value(s(match self.settings.sound_volume {
            0 => tr!("Off"),
            v => tr!("{percent}%", percent = v),
        }));
        let loaded = self.sounds.loaded();
        ui.set_sounds_hint(s(if loaded.ready == 0 {
            tr!("Sounds the game makes from your game files. It has not made them yet: they come with preparing the game.")
        } else {
            trn!(
                "Sounds the game makes from your game files. {n} of {total} is ready.",
                "Sounds the game makes from your game files. {n} of {total} are ready.",
                loaded.ready as i64,
                total = loaded.named
            )
        }));
        ui.set_support_links_value(on_off(self.settings.show_support_links));
        ui.set_support_links_on(self.settings.show_support_links);
        self.fill_support();
    }

    /// Settings > theme rows: the current choices and where each picture comes from.
    fn refresh_theme_rows(&self) {
        let ui = self.ui();
        ui.set_has_game_theme(self.game.is_some());
        let Some(g) = &self.game else { return };
        let choice = &g.state.theme;
        let resolved = self.resolved_theme();
        ui.set_theme_value(s(match choice.preset.as_deref() {
            None => tr!("Game colors"),
            Some(id) => theme_name(id),
        }));
        ui.set_accent_value(s(match choice.accent.as_deref() {
            None => tr!("Theme's own"),
            Some(hex) => accent_name(hex),
        }));
        ui.set_game_art_value(s(if choice.game_art { tr!("On") } else { tr!("Off") }));
        ui.set_game_art_on(choice.game_art);
        let source = |p: &Option<theme::Picture>| match p.as_ref().map(|p| p.source) {
            None => tr!("none"),
            Some(theme::Source::GameFiles) => tr!("made from your game files"),
            Some(theme::Source::Release) => tr!("from the game's release"),
            Some(theme::Source::Player) => tr!("your picture"),
            Some(theme::Source::BuiltIn) => tr!("Recomp Hub"),
        };
        let background = if self.animation.borrow().showing() {
            tr!("moving, made from your game files")
        } else {
            source(&resolved.background_picture)
        };
        let mut hint = tr!(
            "Pictures of the game: from its release, or made by the game from your own game files. They stay on this PC. Background: {background}. Logo: {logo}.",
            background = background,
            logo = source(&resolved.logo)
        );
        if !resolved.problems.is_empty() {
            // The details (paths, reasons) are in Recomp Hub's log.
            hint.push(' ');
            hint.push_str(&trn!(
                "{n} theme choice or picture could not be used; Recomp Hub's log says why.",
                "{n} theme choices or pictures could not be used; Recomp Hub's log says why.",
                resolved.problems.len()
            ));
        }
        ui.set_game_art_hint(s(hint));
        ui.set_background_value(s(match &choice.background {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            None => tr!("Theme's own"),
        }));
        ui.set_has_player_background(choice.background.is_some());
        ui.set_theme_customized(*choice != theme::ThemeChoice::default());
    }

    /// The game's support link for Game Info and About (hidden when the manifest has none or the
    /// player turned support links off). Under the button: the fixed "voluntary" line (in the
    /// window), then the maintainer's message.
    fn fill_support(&self) {
        let ui = self.ui();
        ui.set_hub_support_visible(ui_logic::hub_support_shown(HUB_SUPPORT_URL, self.settings.show_support_links));
        let support = self.game.as_ref().and_then(|g| ui_logic::support_link(g.ctx.manifest.support.as_ref(), self.settings.show_support_links));
        match support {
            Some(support) => {
                ui.set_support_visible(true);
                ui.set_support_label(s(game_label(&support.label)));
                ui.set_support_message(s(&support.message));
            }
            None => {
                ui.set_support_visible(false);
                ui.set_support_label(s(""));
                ui.set_support_message(s(""));
            }
        }
    }

    fn setting_action(&mut self, action: i32) {
        match action {
            0 | 1 => {
                let Some(g) = &mut self.game else { return };
                if action == 0 {
                    g.state.direct_launch = !g.state.direct_launch;
                } else {
                    g.state.while_playing = match g.state.while_playing {
                        WhilePlaying::Minimize => WhilePlaying::Stay,
                        WhilePlaying::Stay => WhilePlaying::Close,
                        WhilePlaying::Close => WhilePlaying::Minimize,
                    };
                }
                g.save();
            }
            2 => self.settings.reduced_motion = !self.settings.reduced_motion,
            3 => self.settings.high_contrast = !self.settings.high_contrast,
            4 => {
                (self.settings.ui_scale_auto, self.settings.ui_scale) =
                    ui_logic::next_scale(self.settings.ui_scale_auto, self.settings.ui_scale);
            }
            5 => return self.open_language_pick(),
            6 => self.settings.show_support_links = !self.settings.show_support_links,
            7..=12 => return self.theme_action(action),
            13 => self.settings.sound_volume = ui_logic::next_volume(self.settings.sound_volume),
            _ => {}
        }
        self.save_settings();
        self.apply_theme();
        self.refresh_settings();
        if action == 13 {
            // How loud it is now (replaces the press sound at the old volume).
            self.sound(sounds::Cue::Confirm);
        }
    }

    /// Settings > theme rows (per game): 7 theme, 8 accent color, 9 game pictures, 10 choose a
    /// background picture, 11 remove it, 12 reset the theme.
    fn theme_action(&mut self, action: i32) {
        let Some(g) = &mut self.game else { return };
        let t = &mut g.state.theme;
        match action {
            7 => t.preset = ui_logic::next_in_cycle(t.preset.as_deref(), &theme::BUILT_IN.iter().map(|b| b.id).collect::<Vec<_>>()).map(str::to_string),
            8 => t.accent = ui_logic::next_in_cycle(t.accent.as_deref(), theme::ACCENTS).map(str::to_string),
            9 => t.game_art = !t.game_art,
            10 => return self.browse_theme_background(),
            11 => t.background = None,
            12 => *t = theme::ThemeChoice::default(),
            _ => return,
        }
        g.save();
        self.apply_theme();
        self.refresh_settings();
    }

    fn browse_theme_background(&mut self) {
        let Some(g) = &self.game else { return };
        let target = Target {
            files: true,
            folders: false,
            extensions: theme::PLAYER_PICTURE_EXTENSIONS.iter().map(|e| e.to_string()).collect(),
            folder_markers: vec![],
        };
        let start = g.state.theme.background.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        self.browser = Some((Browser::new(target, start), BrowsePurpose::ThemeBackground));
        let ui = self.ui();
        ui.set_browse_title(s(tr!("Choose a background picture")));
        ui.set_browse_hint(s(tr!("Choose a .png or .jpg picture. It stays where it is: Recomp Hub only reads it.")));
        self.show_screen(4);
        self.show_browser();
    }

    /// Ctrl +/-/0: the next larger or smaller interface size, or Automatic.
    fn zoom(&mut self, step: i32) {
        let ui = self.ui();
        let in_use = (ui.global::<Theme>().get_chosen_scale() * 100.0).round() as u32;
        let current = if self.settings.ui_scale_auto { in_use } else { self.settings.ui_scale };
        let (auto, percent) = ui_logic::zoom_scale(step, current);
        self.settings.ui_scale_auto = auto;
        if !auto {
            self.settings.ui_scale = percent;
        }
        self.save_settings();
        self.apply_theme();
        self.refresh_settings();
        let limited = ui.global::<Theme>().get_limited();
        let size = ui.get_ui_scale_value().to_string();
        self.toast(&if limited {
            tr!("Interface size {size} (fitted to the window: make the window larger to see all of it)", size = size)
        } else {
            tr!("Interface size {size}", size = size)
        });
    }

    /// Settings > Language: the choice list (screen 12).
    fn open_language_pick(&mut self) {
        let ui = self.ui();
        let choices = ui_logic::language_choices();
        let selected = choices.iter().position(|(code, _)| *code == self.settings.language.as_deref().map(hub_i18n::resolve)).unwrap_or(0);
        self.pick_language = true;
        ui.set_pick_title(s(tr!("Language")));
        ui.set_pick_text(s(tr!("The language of Recomp Hub. The game has its own language setting.")));
        ui.set_pick_items(model(choices.into_iter().map(|(_, label)| ChoiceItem { label: s(label), description: s("") }).collect()));
        ui.set_pick_selected(selected as i32);
        self.show_screen(options_screens::SCREEN_PICK);
    }

    /// A language was chosen: switches the window and Rust's texts at once, then shows the
    /// settings again (filled in the new language).
    fn choose_language(&mut self, index: usize) {
        let Some((code, _)) = ui_logic::language_choices().into_iter().nth(index) else { return };
        self.pick_language = false;
        self.settings.language = code.map(str::to_string);
        self.save_settings();
        apply_language(&self.settings);
        select_ui_language();
        log(&format!("language: {}", hub_i18n::current_language()));
        self.refill_texts();
        self.leave_to(SCREEN_SETTINGS);
    }

    /// Fills the texts Rust sets again (after a language change).
    fn refill_texts(&mut self) {
        if let Some(game) = &self.game {
            apply_launcher_name(&self.ui(), &game.ctx.manifest.game);
        }
        self.update_prompts();
        self.refresh_settings();
        if self.game.is_some() {
            self.refresh_home();
        } else {
            let ui = self.ui();
            if ui.get_no_game_title().is_empty() {
                ui.set_no_game_text(s(tr!(
                    "Recomp Hub opens a game from its folder. Place Recomp Hub in a game folder that contains recomp-hub.toml or recomplauncher.json, start it with --game <folder>, or choose the folder now."
                )));
            }
        }
        self.fill_about();
    }

    // --------------------------------------------------------------- about

    fn fill_about(&self) {
        let ui = self.ui();
        ui.set_about_version(s(VERSION));
        ui.set_about_commit(s(ui_logic::commit_text(option_env!("RECOMP_HUB_COMMIT"))));
        ui.set_about_platform(s(ui_logic::platform_text()));
        ui.set_about_source_url(s(if SOURCE_URL.starts_with("https://") { SOURCE_URL } else { "" }));
    }

    fn open_about(&mut self) {
        self.fill_about();
        self.fill_support();
        self.show_screen(SCREEN_ABOUT);
    }

    fn open_notices(&mut self) {
        let text = ui_logic::read_notices(&self.exe_dir);
        if text.is_none() {
            log("THIRD_PARTY_NOTICES.txt not found next to the program");
        }
        self.ui().set_notices_text(s(text.unwrap_or_default()));
        self.show_screen(SCREEN_NOTICES);
    }

    fn open_source(&mut self) {
        if SOURCE_URL.starts_with("https://") {
            self.open_url(SOURCE_URL);
        }
    }

    // ----------------------------------------------------- open-a-link step

    /// Shows the address before the support link is opened (opening takes a second press).
    fn ask_open_link(&mut self, title: &str, url: &str) {
        if !url.starts_with("https://") {
            return;
        }
        let ui = self.ui();
        self.link = Some((ui.get_screen(), url.to_string()));
        ui.set_link_title(s(title));
        ui.set_link_url(s(url));
        let code = qr::image(url);
        ui.set_link_has_qr(code.is_some());
        ui.set_link_kofi(url == HUB_SUPPORT_URL);
        ui.set_link_qr(code.unwrap_or_default());
        self.show_screen(SCREEN_LINK);
    }

    fn link_answer(&mut self, open: bool) {
        let Some((screen, url)) = self.link.take() else { return self.go_home() };
        self.show_screen(screen);
        if open {
            self.open_url(&url);
        }
    }

    // ---------------------------------------------------- on-screen keyboard

    /// Opens Recomp Hub's keyboard for the text field (only the characters its rule allows).
    /// False when there is no text being edited.
    fn open_keyboard(&mut self) -> bool {
        let Some(rule) = self.text_rule() else { return false };
        let rows = ui_logic::keyboard_layout(&rule);
        let ui = self.ui();
        self.keyboard = Some(Keyboard {
            keys: rows.iter().flatten().copied().collect(),
            row_lengths: rows.iter().map(Vec::len).collect(),
            rows,
            shift: false,
            max_length: rule.max_length,
            before: ui.get_text_value().to_string(),
        });
        ui.set_kb_focus(0);
        self.render_keyboard();
        ui.set_kb_open(true);
        true
    }

    fn render_keyboard(&self) {
        let Some(kb) = &self.keyboard else { return };
        let mut index = 0;
        let rows = kb
            .rows
            .iter()
            .map(|row| {
                let keys = row
                    .iter()
                    .map(|key| {
                        let cap = KeyCap {
                            label: s(ui_logic::key_label(*key, kb.shift)),
                            index,
                            wide: !matches!(key, ui_logic::KeyKind::Char(_)),
                            primary: *key == ui_logic::KeyKind::Done || (*key == ui_logic::KeyKind::Shift && kb.shift),
                        };
                        index += 1;
                        cap
                    })
                    .collect();
                KeyRow { keys: model(keys) }
            })
            .collect();
        self.ui().set_kb_rows(model(rows));
    }

    fn kb_press(&mut self, index: usize) {
        let Some(kb) = &self.keyboard else { return };
        let Some(key) = kb.keys.get(index).copied() else { return };
        match key {
            ui_logic::KeyKind::Done => return self.close_keyboard(true),
            ui_logic::KeyKind::Cancel => return self.close_keyboard(false),
            _ => {}
        }
        let ui = self.ui();
        let (text, shift) = ui_logic::press_key(&ui.get_text_value(), key, kb.shift, kb.max_length);
        let shift_changed = shift != kb.shift;
        if let Some(kb) = &mut self.keyboard {
            kb.shift = shift;
        }
        ui.set_text_value(s(&text));
        self.options_text_edited(&text);
        if shift_changed {
            self.render_keyboard();
        }
    }

    fn kb_nav(&mut self, index: usize, dx: i32, dy: i32) {
        let Some(kb) = &self.keyboard else { return };
        let target = ui_logic::key_neighbor(&kb.row_lengths, index, dx, dy);
        self.ui().set_kb_focus(target as i32);
    }

    /// Done (save the text) or Cancel (the field's text as it was before the keyboard opened).
    fn close_keyboard(&mut self, save: bool) {
        let Some(kb) = self.keyboard.take() else { return };
        let ui = self.ui();
        ui.set_kb_open(false);
        if save {
            let text = ui.get_text_value().to_string();
            if ui.get_text_can_save() {
                self.options_text_save(&text);
            }
        } else {
            ui.set_text_value(s(&kb.before));
            self.options_text_edited(&kb.before);
        }
    }

    // ---------------------------------------------------------------- info

    fn folder_list(&self) -> Vec<(String, PathBuf)> {
        let Some(g) = &self.game else { return vec![] };
        let p = &g.ctx.manifest.paths;
        // TRANSLATORS: the folder buttons of Game Info (each opens that folder).
        let mut list = vec![(tr!("Game folder"), g.ctx.game_dir.clone())];
        if let Ok(data) = g.ctx.data_dir() {
            list.push((tr!("Game data"), data));
        }
        let resolve = |template: &Option<String>| template.as_deref().and_then(|t| g.ctx.resolve_path(t).ok());
        // The mods folder: the AppImage location when that is what runs.
        let mods = g.ctx.mods_path().ok().flatten();
        for (label, path) in [(tr!("Saves"), resolve(&p.saves)), (tr!("Mods"), mods), (tr!("Game logs"), resolve(&p.logs))] {
            if let Some(path) = path
                && !list.iter().any(|(_, existing)| *existing == path)
            {
                list.push((label, path));
            }
        }
        // Always last (open_folder creates it when it is missing).
        list.push((tr!("Recomp Hub logs"), g.log_dir.clone()));
        list
    }

    fn open_info(&mut self) {
        let Some(g) = &self.game else { return };
        let m = &g.ctx.manifest;
        let ui = self.ui();
        let mut text = Vec::new();
        if !m.game.description.is_empty() {
            text.push(m.game.description.clone());
        }
        match g.status() {
            Status::Problem(why) => text.push(tr!("Problem: {problem}", problem = why)),
            Status::SetupRequired(why) => text.push(tr!("Setup required: {problem}", problem = why)),
            Status::Ready => {}
        }
        let f = &m.features;
        // TRANSLATORS: these fill {features} in "This game has {features} in its own menus."
        let unmanaged: Vec<String> = [
            // Updates and diagnostics have their own screens when the manifest configures them.
            (f.updates && !g.has_updates(), tr!("updates")),
            (f.mods && !g.has_mods(), tr!("mods")),
            (f.multiplayer && !g.has_online(), tr!("online play")),
            (f.shader_preparation && !shaders::can_prepare(&g.ctx), tr!("shader preparation")),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        if !unmanaged.is_empty() {
            text.push(tr!(
                "This game has {features} in its own menus. This version of Recomp Hub does not manage them yet.",
                features = unmanaged.join(", ")
            ));
        }
        ui.set_info_text(s(text.join("\n\n")));
        ui.set_folders(model(
            self.folder_list().into_iter().map(|(label, path)| LinkItem { label: s(label), detail: s(path.display().to_string()) }).collect(),
        ));
        ui.set_links(model(m.links.iter().map(|l| LinkItem { label: s(&l.label), detail: s(&l.url) }).collect()));
        self.fill_support();
        self.show_screen(3);
    }

    fn open_folder(&mut self, index: usize) {
        let list = self.folder_list();
        // Recomp Hub's own logs are the last entry.
        let own_logs = index + 1 == list.len();
        let Some((label, path)) = list.into_iter().nth(index) else { return };
        if own_logs {
            let _ = std::fs::create_dir_all(&path);
        }
        self.open_path(&label, &path);
    }

    /// Shows a folder in the system's file manager.
    fn open_path(&mut self, label: &str, path: &Path) {
        if !path.is_dir() {
            self.toast(tr!("{folder} does not exist yet. The game creates it when it needs it.", folder = label));
            return;
        }
        if let Err(e) = open::that_detached(path) {
            self.toast(tr!("Could not open {folder}: {error}", folder = path.display(), error = e));
        }
    }

    fn open_url(&mut self, url: &str) {
        // Manifests only contain https links (validated); checked again before opening.
        if !url.starts_with("https://") {
            return;
        }
        match open::that_detached(url) {
            Ok(()) => self.toast(tr!("Opened in your web browser.")),
            Err(e) => self.toast(tr!("Could not open the browser: {error}", error = e)),
        }
    }

    fn open_link(&mut self, index: usize) {
        let url = self.game.as_ref().and_then(|g| g.ctx.manifest.links.get(index)).map(|l| l.url.clone());
        if let Some(url) = url {
            self.open_url(&url);
        }
    }

    /// The support button: shows the address first (Open in your browser / Back).
    fn open_support(&mut self) {
        let link = self
            .game
            .as_ref()
            .and_then(|g| ui_logic::support_link(g.ctx.manifest.support.as_ref(), self.settings.show_support_links))
            .map(|s| (s.label.clone(), s.url.clone()));
        if let Some((label, url)) = link {
            self.ask_open_link(&label, &url);
        }
    }
}

// --------------------------------------------------------------------------- updates

impl App {
    /// The game session for a worker's result, if it is still the one the worker started for.
    fn session_for(&mut self, game_dir: &Path) -> Option<&mut Session> {
        self.game.as_mut().filter(|g| g.ctx.game_dir == game_dir)
    }

    fn open_updates(&mut self) {
        let Some(g) = &self.game else { return };
        if !g.has_updates() {
            return;
        }
        let current = self.ui().get_screen();
        if current == SCREEN_HOME || current == SCREEN_SETTINGS {
            self.return_screen = current;
        }
        self.ensure_installed_version();
        self.refresh_updates();
        self.show_screen(SCREEN_UPDATES);
    }

    /// Asks the game for its version once per session, on a worker (it runs the game's program),
    /// never while the game runs or while an update is busy.
    fn ensure_installed_version(&mut self) {
        let Some(g) = &mut self.game else { return };
        if g.upd.installed.is_some() || g.upd.probing || g.process.is_some() || g.upd.busy != UpdateBusy::Idle {
            return;
        }
        g.upd.probing = true;
        let ctx = g.ctx.clone();
        std::thread::spawn(move || {
            let probe = probe_versions(&ctx);
            post(move |app| {
                if let Some(g) = app.session_for(&ctx.game_dir) {
                    g.upd.probing = false;
                    log(&format!("installed version: {:?}, previous version kept: {:?}", probe.0, probe.1));
                    g.upd.installed = Some(probe.0);
                    g.upd.backup = Some(probe.1);
                }
                app.refresh_updates();
                app.refresh_home();
            });
        });
    }

    fn refresh_updates(&self) {
        let Some(g) = &self.game else { return };
        if !g.has_updates() {
            return;
        }
        let ui = self.ui();
        let u = &g.upd;
        let st = &g.state.updates;
        ui.set_upd_installed(s(match &u.installed {
            Some(Some(v)) => tr!("Installed version: {version}", version = v),
            Some(None) => tr!("Installed version: unknown (the game does not report it)."),
            None if u.probing => tr!("Installed version: asking the game..."),
            None if g.process.is_some() => tr!("Installed version: shown when the game is closed."),
            None => tr!("Installed version: not known yet."),
        }));
        ui.set_upd_latest(s(match (&u.latest, &st.available) {
            (Some(latest), _) => tr!("Newest version for this system: {version}", version = latest),
            (None, Some(available)) => tr!("Found at the last check: {version}", version = available),
            (None, None) => String::new(),
        }));
        ui.set_upd_checked(s(match st.last_check_unix {
            // TRANSLATORS: {when} is "just now" or "5 minutes ago" and similar.
            Some(t) => tr!("Last checked {when}.", when = ago(launch::unix_now().saturating_sub(t))),
            None => tr!("Not checked yet."),
        }));
        let pending = match (&st.prepare_pending, &u.backup) {
            (Some(v), Some(Some(backup))) if u.message.is_empty() => prepare_first_text(v, backup),
            _ => u.message.clone(),
        };
        let restart = u.busy == UpdateBusy::Idle && hub_update::launcher::restart_needed();
        ui.set_upd_restart(restart);
        ui.set_upd_message(s(if restart { with_restart_text(&pending) } else { pending }));
        ui.set_upd_error(s(st.last_error.clone().unwrap_or_default()));
        ui.set_upd_busy(match u.busy {
            UpdateBusy::Idle => 0,
            UpdateBusy::Checking => 1,
            UpdateBusy::Installing => 2,
            UpdateBusy::RollingBack => 3,
        });
        match &u.candidate {
            Some(c) => {
                ui.set_upd_install_label(s(tr!("Install {version}", version = c.release.tag)));
                ui.set_upd_release_title(s(release_title(&c.release)));
                ui.set_upd_release_notes(s(release_notes(&c.release.notes)));
            }
            None => {
                ui.set_upd_install_label(s(""));
                ui.set_upd_release_title(s(""));
                ui.set_upd_release_notes(s(""));
            }
        }
        let on_off = |b: bool| s(if b { tr!("On") } else { tr!("Off") });
        ui.set_upd_auto_value(on_off(st.auto_check));
        ui.set_upd_has_experimental(g.offers_experimental());
        ui.set_upd_experimental_value(on_off(st.experimental));
        ui.set_upd_backup_label(s(match &u.backup {
            Some(Some(v)) => backup_label(v),
            _ => String::new(),
        }));
        let rolling_back = u.busy == UpdateBusy::RollingBack;
        let (text, progress, can_cancel) = match &u.stage {
            Some(stage) => stage_view(stage, rolling_back),
            None if rolling_back => (tr!("Returning to the previous version..."), -1.0, false),
            None => (tr!("Starting..."), -1.0, false),
        };
        ui.set_upd_stage(s(text));
        ui.set_upd_progress(progress);
        ui.set_upd_can_cancel(can_cancel && u.busy == UpdateBusy::Installing);
    }

    fn update_action(&mut self, action: i32) {
        match action {
            0 => self.start_check(false),
            1 => self.start_install(),
            2 => {
                let Some(g) = &mut self.game else { return };
                let Some(tag) = g.upd.candidate.as_ref().map(|c| c.release.tag.clone()) else { return };
                g.state.updates.skipped = Some(tag.clone());
                g.save();
                g.upd.message = tr!("Version {version} is no longer shown on the home screen. You can still install it here.", version = tag);
                log(&format!("update: the player skipped {tag}"));
            }
            3 => {
                let Some(g) = &mut self.game else { return };
                g.state.updates.auto_check = !g.state.updates.auto_check;
                g.save();
                log(&format!("update: automatic checks {}", if g.state.updates.auto_check { "on" } else { "off" }));
            }
            4 => {
                let Some(g) = &mut self.game else { return };
                if !g.offers_experimental() {
                    return;
                }
                g.state.updates.experimental = !g.state.updates.experimental;
                g.save();
                // The choice of releases changed: what was found no longer applies.
                g.upd.candidate = None;
                g.upd.latest = None;
                g.upd.message = tr!("Choose Check for updates to look again.");
                log(&format!("update: test versions {}", if g.state.updates.experimental { "included" } else { "not included" }));
            }
            5 => self.start_rollback(),
            7 => return self.restart(),
            6 => {
                let Some(g) = &self.game else { return };
                if g.upd.busy == UpdateBusy::Installing {
                    g.upd.cancel.store(true, Ordering::Relaxed);
                    log("update: cancel requested");
                }
            }
            _ => {}
        }
        self.refresh_updates();
        self.refresh_home();
    }

    /// Starts the launcher again after an update replaced it or the game's manifest.
    fn restart(&mut self) {
        if self.playing() {
            return self.toast(game_running_text());
        }
        // The same rules as closing the window (a copy, a mod change or an update is running).
        if !matches!(self.request_close(), CloseAction::Quit) {
            return;
        }
        let Some(g) = &mut self.game else { return };
        let game_dir = g.ctx.game_dir.clone();
        // The new launcher takes the game's lock.
        let lock = g._lock.take();
        let had_lock = lock.is_some();
        drop(lock);
        match start_again(&game_dir) {
            Ok(()) => {
                log("restarting after an update");
                slint::quit_event_loop().ok();
            }
            Err(e) => {
                log(&format!("restart failed: {e}"));
                if had_lock {
                    g._lock = hub_core::instance::acquire(&self.hub_dir, g.ctx.id()).ok();
                }
                self.toast(tr!("Recomp Hub could not start again: {error}. Close it and open it yourself.", error = e));
            }
        }
    }

    /// Asks GitHub for a newer release. `automatic`: the once-a-day check at start-up (quiet).
    fn start_check(&mut self, automatic: bool) {
        let playing = self.playing();
        let Some(g) = &mut self.game else { return };
        if !g.has_updates() || g.upd.busy != UpdateBusy::Idle {
            return;
        }
        if g.upd.probing {
            if !automatic {
                self.toast(tr!("One moment: Recomp Hub is asking the game for its version."));
            }
            return;
        }
        let probe_needed = g.upd.installed.is_none();
        if probe_needed && playing {
            // Without the installed version any release would look new.
            if !automatic {
                self.toast(tr!("Close the game first: Recomp Hub asks the game for its version before checking."));
            }
            return;
        }
        g.upd.busy = UpdateBusy::Checking;
        g.upd.probing = probe_needed;
        g.upd.message.clear();
        let installed = g.upd.installed.clone().flatten();
        let experimental = g.state.updates.experimental && g.offers_experimental();
        let ctx = g.ctx.clone();
        log(&format!("update: checking GitHub ({})", if automatic { "automatic" } else { "chosen by the player" }));
        std::thread::spawn(move || {
            let probe = probe_needed.then(|| probe_versions(&ctx));
            let installed = match &probe {
                Some((v, _)) => v.clone(),
                None => installed,
            };
            let result = hub_update::check(&ctx, &GitHub::new(), installed.as_deref(), experimental);
            post(move |app| app.check_done(&ctx.game_dir, probe, result));
        });
        self.refresh_updates();
    }

    fn check_done(&mut self, game_dir: &Path, probe: Option<(Option<String>, Option<String>)>, result: Result<CheckResult, UpdateError>) {
        let Some(g) = self.session_for(game_dir) else { return };
        g.upd.busy = UpdateBusy::Idle;
        if let Some((installed, backup)) = probe {
            g.upd.probing = false;
            g.upd.installed = Some(installed);
            g.upd.backup = Some(backup);
        }
        let st = &mut g.state.updates;
        st.last_check_unix = Some(launch::unix_now());
        match result {
            Ok(CheckResult::UpToDate { latest, .. }) => {
                log(&format!("update check: up to date (newest {latest})"));
                st.available = None;
                st.last_error = None;
                g.upd.candidate = None;
                g.upd.latest = Some(latest);
                g.upd.message = tr!("You have the newest version.");
            }
            Ok(CheckResult::Available(candidate)) => {
                let tag = candidate.release.tag.clone();
                log(&format!("update check: {tag} available ({})", candidate.asset.name));
                st.available = Some(tag.clone());
                st.last_error = None;
                g.upd.latest = Some(tag.clone());
                g.upd.message = tr!("Version {version} is available.", version = tag);
                g.upd.candidate = Some(candidate);
            }
            Ok(CheckResult::NothingForThisSystem) => {
                log("update check: no release has a file for this system");
                st.available = None;
                st.last_error = None;
                g.upd.candidate = None;
                g.upd.latest = None;
                g.upd.message = tr!("No release has a file for this system yet.");
            }
            Err(e) => {
                log(&format!("update check failed: {e}"));
                st.last_error = Some(tr!("The check for updates failed: {error}", error = e));
            }
        }
        g.save();
        self.refresh_updates();
        self.refresh_home();
    }

    fn start_install(&mut self) {
        if self.playing() {
            return self.toast(game_running_text());
        }
        if self.task_busy {
            return self.toast(tr!("Wait for the current step to finish, or cancel it first."));
        }
        let Some(g) = &mut self.game else { return };
        if g.upd.busy != UpdateBusy::Idle || g.upd.probing {
            return;
        }
        if g.diag.repairing {
            return self.toast(tr!("Wait for the repair step to finish."));
        }
        if g.mods.busy.is_some() {
            return self.toast(tr!("Wait for the current mod change to finish."));
        }
        if g.comp.busy.is_some() {
            return self.toast(tr!("Wait for the current component change to finish."));
        }
        let Some(candidate) = g.upd.candidate.clone() else { return };
        let prepared = prepare::is_prepared(&g.ctx, &g.state);
        let backup = hub_update::backup_version(&g.ctx.game_dir);
        match hub_update::prepare_first(g.state.updates.prepare_pending.as_deref(), prepared, backup.as_deref()) {
            Some(pending) => {
                log(&format!("update: refused, {pending} is not prepared yet and the backup holds {backup:?}"));
                let text = prepare_first_text(pending, backup.as_deref().unwrap_or_default());
                g.upd.message = text.clone();
                self.refresh_updates();
                return self.toast(&text);
            }
            None if g.state.updates.prepare_pending.is_some() => {
                // Prepared meanwhile, or the backup is gone: nothing is pending any more.
                g.state.updates.prepare_pending = None;
                g.save();
            }
            None => {}
        }
        // Only a game that was prepared before can need preparing again because of the update.
        let was_prepared = g.ctx.manifest.prepare.is_some() && prepared;
        let state = g.state.clone();
        g.upd.busy = UpdateBusy::Installing;
        g.upd.stage = None;
        g.upd.message.clear();
        g.upd.cancel = Arc::new(AtomicBool::new(false));
        let cancel = g.upd.cancel.clone();
        let ctx = g.ctx.clone();
        let work_dir = g.hub_game_dir.join("downloads");
        log(&format!("update: installing {} from {}", candidate.release.tag, candidate.asset.name));
        std::thread::spawn(move || {
            let mut on_stage = stage_poster();
            let result = hub_update::update(&ctx, &GitHub::new(), &candidate, &work_dir, &mut on_stage, &cancel);
            // Ask the game again only now: the files changed (or were put back).
            let probe = probe_versions(&ctx);
            let redo = if was_prepared && result.is_ok() { prepare::steps_to_redo(&ctx, &state) } else { Vec::new() };
            post(move |app| app.install_done(&ctx.game_dir, result, probe, redo));
        });
        self.refresh_updates();
        self.refresh_home();
    }

    fn update_stage(&mut self, stage: Stage) {
        let Some(g) = &mut self.game else { return };
        if !g.updating() {
            return;
        }
        g.upd.stage = Some(stage);
        self.refresh_updates();
    }

    /// `redo`: the preparation steps the new version needs run again (only when the game was
    /// prepared before the update).
    fn install_done(&mut self, game_dir: &Path, result: Result<hub_update::InstallRecord, UpdateError>, probe: (Option<String>, Option<String>), redo: Vec<String>) {
        let Some(g) = self.session_for(game_dir) else { return };
        g.upd.busy = UpdateBusy::Idle;
        g.upd.stage = None;
        g.upd.installed = Some(probe.0);
        g.upd.backup = Some(probe.1);
        let toast = match result {
            Ok(record) => {
                log(&format!("update: version {} installed and checked ({} files)", record.version, record.files.len()));
                g.state.updates.available = None;
                g.state.updates.last_error = None;
                g.upd.candidate = None;
                g.upd.message = tr!("Version {version} is installed. Its files were checked.", version = record.version);
                if redo.is_empty() {
                    tr!("Updated to version {version}. The installed files were checked.", version = record.version)
                } else {
                    log(&format!("update: {} needs preparing again: {}", record.version, redo.join(", ")));
                    g.state.updates.prepare_pending = Some(record.version.clone());
                    let text = prepare_again_text(&record.version, &redo);
                    g.upd.message = format!("{}\n{text}", g.upd.message);
                    text
                }
            }
            Err(UpdateError::Cancelled) => {
                log("update: cancelled");
                let text = tr!("Update cancelled. Nothing was installed.");
                g.upd.message = text.clone();
                text
            }
            Err(e) => {
                log(&format!("update failed: {e}"));
                let text = tr!("The update failed: {error}", error = e);
                g.state.updates.last_error = Some(text.clone());
                text
            }
        };
        g.save();
        self.toast(if hub_update::launcher::restart_needed() { with_restart_text(&toast) } else { toast });
        self.refresh_updates();
        self.refresh_home();
        // A settings page shown meanwhile says "an update is being installed": read it again.
        self.options_refresh_if_shown();
    }

    fn start_rollback(&mut self) {
        if self.playing() {
            return self.toast(game_running_text());
        }
        if self.task_busy {
            return self.toast(tr!("Wait for the current step to finish, or cancel it first."));
        }
        let Some(g) = &self.game else { return };
        if g.upd.busy != UpdateBusy::Idle || g.upd.probing || !matches!(g.upd.backup, Some(Some(_))) {
            return;
        }
        if g.diag.repairing {
            return self.toast(tr!("Wait for the repair step to finish."));
        }
        if g.mods.busy.is_some() {
            return self.toast(tr!("Wait for the current mod change to finish."));
        }
        if g.comp.busy.is_some() {
            return self.toast(tr!("Wait for the current component change to finish."));
        }
        if !self.confirm("rollback") {
            return;
        }
        let Some(g) = &mut self.game else { return };
        g.upd.busy = UpdateBusy::RollingBack;
        g.upd.stage = None;
        g.upd.message.clear();
        let ctx = g.ctx.clone();
        log(&format!("update: returning to the previous version {:?}", g.upd.backup));
        std::thread::spawn(move || {
            let mut on_stage = stage_poster();
            let result = hub_update::rollback(&ctx, &mut on_stage);
            let probe = probe_versions(&ctx);
            post(move |app| app.rollback_done(&ctx.game_dir, result, probe));
        });
        self.refresh_updates();
        self.refresh_home();
    }

    fn rollback_done(&mut self, game_dir: &Path, result: Result<Option<String>, UpdateError>, probe: (Option<String>, Option<String>)) {
        let Some(g) = self.session_for(game_dir) else { return };
        g.upd.busy = UpdateBusy::Idle;
        g.upd.stage = None;
        let reported = probe.0.clone();
        g.upd.installed = Some(probe.0);
        g.upd.backup = Some(probe.1);
        // What was found at the last check is compared again with the version now installed.
        g.upd.candidate = None;
        g.upd.latest = None;
        let toast = match result {
            Ok(restored) => {
                log(&format!("update: previous version put back (recorded {restored:?}, now reads {reported:?})"));
                g.state.updates.last_error = None;
                // The version waiting for preparation is gone.
                g.state.updates.prepare_pending = None;
                // The version is claimed only when it was read back after the rollback.
                let text = rollback_message(restored.as_deref(), reported.as_deref());
                g.upd.message = text.clone();
                text
            }
            Err(e) => {
                log(&format!("returning to the previous version failed: {e}"));
                let text = tr!("The previous version could not be put back: {error}", error = e);
                g.state.updates.last_error = Some(text.clone());
                text
            }
        };
        g.save();
        self.toast(if hub_update::launcher::restart_needed() { with_restart_text(&toast) } else { toast });
        self.refresh_updates();
        self.refresh_home();
        self.options_refresh_if_shown();
    }
}

/// `text`, then that the launcher has to be restarted because its own files changed.
fn with_restart_text(text: &str) -> String {
    let restart = tr!("Recomp Hub's own files changed too. Restart it to use them.");
    if text.is_empty() { restart } else { format!("{text}\n{restart}") }
}

/// After an update: the steps the new version has to run again before playing.
fn prepare_again_text(version: &str, steps: &[String]) -> String {
    tr!(
        "Version {version} has to be prepared again before playing ({steps}). Choose Set Up on the home screen. A step whose files did not really change is skipped.",
        version = version,
        steps = steps.join(", ")
    )
}

/// Why another update waits until the version installed last is prepared.
fn prepare_first_text(pending: &str, backup: &str) -> String {
    tr!(
        "Prepare version {version} first (Set Up on the home screen), or return to version {backup}. Installing another update now would replace the kept copy of version {backup}, the last one that was prepared.",
        version = pending,
        backup = backup
    )
}

/// The installed version (asks the game) and the version kept for "Return to". Worker only.
fn probe_versions(ctx: &GameContext) -> (Option<String>, Option<String>) {
    (hub_update::installed_version(ctx), hub_update::backup_version(&ctx.game_dir))
}

/// A progress callback for workers: posts stages to the window, at most every 100 ms for the
/// same kind of stage (a new kind is always shown).
fn stage_poster() -> impl FnMut(Stage) {
    let mut last = Instant::now();
    let mut last_kind = None;
    move |stage: Stage| {
        let kind = std::mem::discriminant(&stage);
        if last_kind != Some(kind) || last.elapsed() >= Duration::from_millis(100) {
            last = Instant::now();
            last_kind = Some(kind);
            post(move |app| app.update_stage(stage));
        }
    }
}

/// Text, progress (0..1, or -1 when unknown) and whether Cancel works, for an update stage.
fn stage_view(stage: &Stage, rolling_back: bool) -> (String, f32, bool) {
    let fraction = |done: u64, total: u64| if total == 0 { -1.0 } else { (done as f64 / total as f64).clamp(0.0, 1.0) as f32 };
    // Each stage is one whole sentence, with and without the amount, so it can be translated.
    let amount = |done: u64, total: u64, plain: String, counted: fn(String, String) -> String| {
        if total == 0 { plain } else { counted(size_text(done), size_text(total)) }
    };
    match *stage {
        Stage::Downloading { done, total } => (
            amount(done, total, tr!("Downloading"), |done, total| tr!("Downloading: {done} of {total}", done = done, total = total)),
            fraction(done, total),
            true,
        ),
        Stage::Verifying => (tr!("Checking the download..."), -1.0, false),
        Stage::Extracting { done, total } => (
            amount(done, total, tr!("Unpacking"), |done, total| tr!("Unpacking: {done} of {total}", done = done, total = total)),
            fraction(done, total),
            true,
        ),
        Stage::Installing { done, total } if rolling_back => (
            amount(done, total, tr!("Putting back the previous version"), |done, total| {
                tr!("Putting back the previous version: {done} of {total}", done = done, total = total)
            }),
            fraction(done, total),
            false,
        ),
        Stage::Installing { done, total } => (
            amount(done, total, tr!("Installing"), |done, total| tr!("Installing: {done} of {total}", done = done, total = total)),
            fraction(done, total),
            false,
        ),
        Stage::CheckingVersion => (tr!("Checking the installed version..."), -1.0, false),
    }
}

/// The lead sentence when the game runs during an update or rollback.
fn game_running_text() -> String {
    tr!("The game is running. Close it first.")
}

/// What closing the window (or Quit) does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseAction {
    /// An update is being installed or undone, or a mod is being copied or moved: stopping now
    /// would cut it half way.
    KeepOpen,
    /// A Safe Mode run is going on: hide the window and quit once the game has ended and its
    /// settings were put back.
    WaitForGame,
    Quit,
}

/// `updating`: an update install/rollback is running; `mods_busy`: a mod change is running.
fn close_action(updating: bool, mods_busy: bool, safe_run_playing: bool) -> CloseAction {
    if updating || mods_busy {
        CloseAction::KeepOpen
    } else if safe_run_playing {
        CloseAction::WaitForGame
    } else {
        CloseAction::Quit
    }
}

/// Work that changes or reads the game's files in the background.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Busy {
    /// An update is being installed or undone.
    updating: bool,
    /// The game's program is being asked for its version.
    probing: bool,
    /// A repair step (clear a cache, reset or restore settings) is running.
    repairing: bool,
    /// A mod is being added, moved or switched.
    mods: bool,
    /// A component is being downloaded, checked or removed.
    components: bool,
}

/// Why the game (or an update or rollback) cannot start now, or None.
fn start_blocker(busy: Busy) -> Option<String> {
    if busy.updating {
        Some(tr!("An update is being installed. Play is available again when it is finished."))
    } else if busy.probing {
        Some(tr!("One moment: Recomp Hub is asking the game for its version."))
    } else if busy.repairing {
        Some(tr!("Wait for the repair step to finish."))
    } else if busy.mods {
        Some(tr!("Wait for the current mod change to finish."))
    } else if busy.components {
        Some(tr!("Wait for the current component change to finish."))
    } else {
        None
    }
}

/// The message after a rollback. `restored`: the version the backup recorded; `reported`: the
/// version asked afterwards (from the game, else from the restored install record).
fn rollback_message(restored: Option<&str>, reported: Option<&str>) -> String {
    let restored = restored.filter(|v| *v != "unknown");
    match (restored, reported) {
        (Some(r), Some(now)) if hub_update::version::same(r, now) => tr!("Returned to version {version}.", version = r),
        (_, Some(now)) => tr!("The previous files were put back. The installed version now reads {version}.", version = now),
        (Some(r), None) => tr!("The previous files were put back (version {version}, as recorded before the update).", version = r),
        (None, None) => tr!("The previous files were put back."),
    }
}

/// The "Return to" button for the version kept by the last update.
fn backup_label(version: &str) -> String {
    if version == "unknown" {
        tr!("Return to the previous version")
    } else {
        tr!("Return to {version}", version = version)
    }
}

/// "12.5 MB", "1.2 GB" (the number is formatted first: placeholders take no format specs).
fn size_text(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 {
        tr!("{size} GB", size = format!("{:.1}", mb / 1024.0))
    } else if mb >= 100.0 {
        tr!("{size} MB", size = format!("{mb:.0}"))
    } else {
        tr!("{size} MB", size = format!("{mb:.1}"))
    }
}

/// "just now", "5 minutes ago", "3 hours ago", "2 days ago".
fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => tr!("just now"),
        60..3600 => trn!("{n} minute ago", "{n} minutes ago", seconds / 60),
        3600..86400 => trn!("{n} hour ago", "{n} hours ago", seconds / 3600),
        _ => trn!("{n} day ago", "{n} days ago", seconds / 86400),
    }
}

/// Whether the once-a-day automatic check is due.
fn auto_check_due(now: u64, last_check: Option<u64>) -> bool {
    match last_check {
        None => true,
        // A clock set back counts as due as well.
        Some(t) => t > now || now - t >= AUTO_CHECK_INTERVAL,
    }
}

/// "Release name  ·  2026-12-01".
fn release_title(release: &hub_update::Release) -> String {
    let name = if release.name.trim().is_empty() { &release.tag } else { &release.name };
    let date: String = release.published_at.chars().take(10).collect();
    if date.len() == 10 && date.chars().all(|c| c.is_ascii_digit() || c == '-') {
        format!("{}  ·  {date}", cap_chars(name, 200))
    } else {
        cap_chars(name, 200)
    }
}

/// Release notes as plain text (never rendered), cut to a sane length.
fn release_notes(notes: &str) -> String {
    let text = notes.replace("\r\n", "\n");
    let text = text.trim();
    if text.is_empty() {
        return tr!("This release has no notes.");
    }
    if text.chars().count() > NOTES_MAX_CHARS {
        format!("{}\n\n{}", cap_chars(text, NOTES_MAX_CHARS), tr!("(The notes are longer; the rest is on the release page.)"))
    } else {
        text.to_string()
    }
}

/// At most `max` characters (never splits a character).
fn cap_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

// ----------------------------------------------------------------------- diagnostics

impl App {
    fn open_diagnostics(&mut self) {
        let Some(g) = &self.game else { return };
        if !g.has_diagnostics() {
            return;
        }
        let current = self.ui().get_screen();
        if current == SCREEN_HOME || current == SCREEN_SETTINGS {
            self.return_screen = current;
        }
        self.start_diagnostics_check();
        self.show_screen(SCREEN_DIAGNOSTICS);
    }

    /// Runs the installation check (and reads the system and the shader cache) on a worker.
    fn start_diagnostics_check(&mut self) {
        let Some(g) = &mut self.game else { return };
        g.diag.cancel.store(true, Ordering::Relaxed);
        g.diag.cancel = Arc::new(AtomicBool::new(false));
        g.diag.generation += 1;
        g.diag.checking = true;
        g.diag.items = None;
        let generation = g.diag.generation;
        let cancel = g.diag.cancel.clone();
        let ctx = g.ctx.clone();
        let state = g.state.clone();
        let hub_game_dir = g.hub_game_dir.clone();
        log("diagnostics: installation check started");
        std::thread::spawn(move || {
            let info = system::info();
            let fingerprint = system::driver_fingerprint(&info);
            let shader = shaders::status(&ctx, &hub_game_dir, &fingerprint);
            let items = hub_diagnostics::check::run(&ctx, &state, &hub_game_dir, &cancel);
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            post(move |app| {
                let Some(g) = app.session_for(&ctx.game_dir) else { return };
                if g.diag.generation != generation {
                    return;
                }
                let problems = items.iter().filter(|i| i.level == CheckLevel::Problem).count();
                let warnings = items.iter().filter(|i| i.level == CheckLevel::Warning).count();
                log(&format!("diagnostics: {} checks, {problems} problems, {warnings} warnings", items.len()));
                g.diag.checking = false;
                g.diag.items = Some(items);
                g.diag.system = Some(info);
                g.diag.fingerprint = Some(fingerprint);
                g.diag.shader = shader;
                app.refresh_diagnostics();
            });
        });
        self.refresh_diagnostics();
    }

    fn cancel_diagnostics(&mut self) {
        let Some(g) = &mut self.game else { return };
        if g.diag.checking {
            g.diag.cancel.store(true, Ordering::Relaxed);
            g.diag.checking = false;
            g.diag.generation += 1;
            log("diagnostics: check cancelled");
        }
    }

    fn refresh_diagnostics(&self) {
        let Some(g) = &self.game else { return };
        let ui = self.ui();
        let m = &g.ctx.manifest;
        let d = &g.diag;
        ui.set_diag_summary(s(match &d.items {
            None if d.checking => tr!("Checking the installation..."),
            None => tr!("The installation check did not run."),
            Some(items) => check_summary(items),
        }));
        ui.set_diag_items(model(
            d.items
                .iter()
                .flatten()
                .map(|i| CheckRow {
                    label: s(&i.label),
                    detail: s(&i.detail),
                    level: match i.level {
                        CheckLevel::Ok => 0,
                        CheckLevel::Warning => 1,
                        CheckLevel::Problem => 2,
                    },
                })
                .collect(),
        ));
        ui.set_diag_busy(d.busy);
        ui.set_diag_has_issues(issues_url(g).is_some());
        ui.set_diag_has_shaders(m.shaders.is_some());
        ui.set_diag_shader_value(s(match &d.shader {
            Some(c) if c.exists && c.files > 0 => {
                trn!("{size} · {n} file", "{size} · {n} files", c.files, size = size_text(c.bytes))
            }
            // TRANSLATORS: the shader cache holds no files.
            Some(_) => tr!("Empty"),
            None => String::new(),
        }));
        ui.set_diag_has_cache(m.paths.cache.is_some());
        ui.set_diag_has_config(g.config_path().is_some());
        ui.set_diag_has_settings_backup(g.config_path().is_some() && maintenance::has_settings_backup(&g.ctx));
        match &m.safe_mode {
            Some(safe) => {
                ui.set_diag_has_safe_mode(true);
                ui.set_diag_safe_label(s(game_label(&safe.label)));
                ui.set_diag_safe_hint(s(if safe.description.is_empty() {
                    tr!("Starts the game once for troubleshooting. Settings changed for that run are put back when the game closes.")
                } else {
                    safe.description.clone()
                }));
            }
            None => ui.set_diag_has_safe_mode(false),
        }
    }

    fn diag_action(&mut self, action: i32) {
        match action {
            0 => self.build_report(),
            1 => {
                let Some(url) = self.game.as_ref().and_then(issues_url) else { return };
                log("diagnostics: opened the issue page");
                self.open_url(&url);
            }
            2 => self.maintenance("shaders", |ctx| {
                shaders::clear(ctx)
                    .map(|freed| {
                        tr!(
                            "Shader cache cleared ({size} freed). The game rebuilds shaders while you play; the first minutes may stutter.",
                            size = size_text(freed)
                        )
                    })
                    .map_err(|e| tr!("The shader cache could not be cleared: {error}", error = e))
            }),
            3 => self.maintenance("cache", |ctx| {
                maintenance::clear_cache(ctx)
                    .map(|freed| tr!("Cache cleared ({size} freed).", size = size_text(freed)))
                    .map_err(|e| tr!("The cache could not be cleared: {error}", error = e))
            }),
            4 => self.maintenance("reset", |ctx| {
                maintenance::reset_settings(ctx)
                    .map(|kept| tr!("Game settings reset. Your old settings file was kept as {file}.", file = kept.display()))
                    .map_err(|e| tr!("The game settings could not be reset: {error}", error = e))
            }),
            5 => self.maintenance("restore", |ctx| {
                maintenance::restore_settings_backup(ctx)
                    .map(|_| tr!("Your settings from before Recomp Hub are back. The file they replaced was renamed, not deleted."))
                    .map_err(|e| tr!("The settings could not be restored: {error}", error = e))
            }),
            6 => {
                if self.game.as_ref().is_some_and(|g| g.ctx.manifest.safe_mode.is_some()) {
                    log("diagnostics: play in safe mode");
                    self.cancel_diagnostics();
                    self.play_mode(true);
                }
            }
            7 => self.save_report_zip(),
            _ => {}
        }
    }

    /// A repair step with the two-press confirmation, run on a worker. `key` names the button.
    fn maintenance(&mut self, key: &'static str, job: fn(&GameContext) -> Result<String, String>) {
        if self.playing() {
            return self.toast(tr!("Close the game first: it uses these files while it runs."));
        }
        let Some(g) = &self.game else { return };
        if g.diag.busy || g.updating() {
            return;
        }
        if g.mods.busy.is_some() {
            return self.toast(tr!("Wait for the current mod change to finish."));
        }
        if g.comp.busy.is_some() {
            return self.toast(tr!("Wait for the current component change to finish."));
        }
        if !self.confirm(key) {
            return;
        }
        let Some(g) = &mut self.game else { return };
        g.diag.busy = true;
        g.diag.repairing = true;
        let ctx = g.ctx.clone();
        let hub_game_dir = g.hub_game_dir.clone();
        let fingerprint = g.diag.fingerprint.clone();
        log(&format!("diagnostics: {key} started"));
        std::thread::spawn(move || {
            let result = job(&ctx);
            let shader = fingerprint.and_then(|f| shaders::status(&ctx, &hub_game_dir, &f));
            post(move |app| {
                let Some(g) = app.session_for(&ctx.game_dir) else { return };
                g.diag.busy = false;
                g.diag.repairing = false;
                if shader.is_some() {
                    g.diag.shader = shader;
                }
                let text = match result {
                    Ok(text) => {
                        log(&format!("diagnostics: {key} done"));
                        text
                    }
                    Err(e) => {
                        log(&format!("diagnostics: {key} failed: {e}"));
                        e
                    }
                };
                app.toast(&text);
                app.refresh_diagnostics();
                // A settings page shown meanwhile says "wait for the repair": read it again.
                app.options_refresh_if_shown();
            });
        });
        self.refresh_diagnostics();
    }

    /// Builds the report (redacted) on a worker and shows the preview.
    fn build_report(&mut self) {
        let Some(g) = &mut self.game else { return };
        if g.diag.busy {
            return;
        }
        g.diag.busy = true;
        let ctx = g.ctx.clone();
        let state = g.state.clone();
        let hub_game_dir = g.hub_game_dir.clone();
        let hub_dir = self.hub_dir.clone();
        let known_items = g.diag.items.clone();
        let known_system = g.diag.system.clone();
        let cancel = g.diag.cancel.clone();
        let inputs: Vec<PathBuf> = g.state.inputs.values().map(|c| c.path.clone()).collect();
        log("diagnostics: building the report");
        std::thread::spawn(move || {
            let info = known_system.unwrap_or_else(system::info);
            let items = known_items.unwrap_or_else(|| hub_diagnostics::check::run(&ctx, &state, &hub_game_dir, &cancel));
            let redactor = Redactor::from_env(inputs);
            let report = hub_diagnostics::report::build(&ctx, &state, &info, &items, &hub_dir, &redactor);
            post(move |app| {
                let Some(g) = app.session_for(&ctx.game_dir) else { return };
                g.diag.busy = false;
                let preview = cap_chars(&report.text, REPORT_PREVIEW_MAX_CHARS);
                g.diag.report = Some((report, redactor));
                log("diagnostics: report ready for preview");
                let ui = app.ui();
                ui.set_report_text(s(preview));
                if ui.get_screen() == SCREEN_DIAGNOSTICS {
                    app.show_screen(SCREEN_REPORT);
                }
                app.refresh_diagnostics();
            });
        });
        self.refresh_diagnostics();
    }

    /// Writes the diagnostic ZIP into `<hub>/diagnostics` and shows that folder.
    fn save_report_zip(&mut self) {
        let Some(g) = &mut self.game else { return };
        if g.diag.busy {
            return;
        }
        let Some((report, redactor)) = g.diag.report.clone() else { return };
        g.diag.busy = true;
        let ctx = g.ctx.clone();
        let hub_dir = self.hub_dir.clone();
        let hub_game_dir = g.hub_game_dir.clone();
        let out_dir = hub_dir.join("diagnostics");
        log("diagnostics: saving the report ZIP");
        std::thread::spawn(move || {
            let result = std::fs::create_dir_all(&out_dir)
                .and_then(|_| hub_diagnostics::bundle::write(&ctx, &report, &hub_dir, &hub_game_dir, &out_dir, &redactor));
            post(move |app| {
                if let Some(g) = app.session_for(&ctx.game_dir) {
                    g.diag.busy = false;
                }
                match result {
                    Ok(path) if path.is_file() => {
                        log(&format!("diagnostics: report saved as {}", path.display()));
                        app.open_path(&tr!("The diagnostics folder"), &out_dir);
                        app.toast(tr!("Saved {file}. Attach it to your bug report; it is not sent anywhere.", file = path.display()));
                    }
                    Ok(path) => {
                        log(&format!("diagnostics: report missing after saving: {}", path.display()));
                        app.toast(tr!("The report could not be saved: the file is missing after writing it."));
                    }
                    Err(e) => {
                        log(&format!("diagnostics: saving the report failed: {e}"));
                        app.toast(tr!("The report could not be saved: {error}", error = e));
                    }
                }
                app.refresh_diagnostics();
            });
        });
        self.refresh_diagnostics();
    }
}

// ------------------------------------------------------------------------------- mods

fn mods_read_panic() -> String {
    tr!("The mods could not be read: Recomp Hub hit an internal error. Details are in recomp-hub.log.")
}

fn mods_op_panic() -> String {
    tr!("Recomp Hub hit an internal error during this change. The list shows what is on disk now; details are in recomp-hub.log.")
}

impl App {
    /// The Mods page (only when the manifest describes the game's mod system).
    fn open_mods(&mut self) {
        let Some(g) = &mut self.game else { return };
        if !g.has_mods() {
            return;
        }
        g.mods.confirm = None;
        g.mods.focus = None;
        if g.mods.busy.is_none() {
            g.mods.message.clear();
        }
        self.refresh_mods();
        self.show_mods();
    }

    fn show_mods(&mut self) {
        if let Some(g) = &mut self.game {
            g.mods.rebuild = true;
        }
        self.render_mods();
        self.show_screen(SCREEN_MODS);
    }

    /// Reads every kind's mods, switch, removed mods and the last run's report again from disk,
    /// on a worker (counting files and finding overlaps can take a moment).
    fn refresh_mods(&mut self) {
        let Some(g) = &mut self.game else { return };
        g.mods.generation += 1;
        g.mods.loading = true;
        let generation = g.mods.generation;
        let ctx = g.ctx.clone();
        let hub_game_dir = g.hub_game_dir.clone();
        std::thread::spawn(move || {
            let view = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_mods(&ctx, &hub_game_dir)))
                .unwrap_or_else(|_| ModsView { error: Some(mods_read_panic()), ..ModsView::default() });
            post(move |app| {
                let Some(g) = app.session_for(&ctx.game_dir) else { return };
                if g.mods.generation != generation {
                    return;
                }
                if let Some(e) = &view.error {
                    log(&format!("mods: {e}"));
                }
                g.mods.loading = false;
                g.mods.view = Some(view);
                app.render_mods();
            });
        });
        self.render_mods();
    }

    fn render_mods(&mut self) {
        let playing = self.playing();
        let ui = self.ui();
        let Some(g) = &mut self.game else { return };
        let blocker = mods_view::write_blocker(playing, g.updating(), g.diag.repairing, false);
        let can_change = blocker.is_none();
        let now = launch::unix_now();
        let rows = g.mods.view.as_ref().map(|v| mods_view::rows(v, now)).unwrap_or_default();
        // While an add can be cancelled, its Cancel button holds the focus (rows created meanwhile
        // must not take it).
        let cancel_has_focus = g.mods.busy.is_some() && g.mods.cancellable;
        let focus = if cancel_has_focus { None } else { mods_view::focus_target(&rows, g.mods.focus.as_ref(), can_change) };
        let items: Vec<ModRow> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| mod_row_ui(r, can_change, focus.filter(|f| f.0 == i).map(|f| f.1).unwrap_or(-1)))
            .collect();
        // In place when the rows are the same list (a switch was flipped): the focused button
        // stays focused. Rebuilt otherwise; the rebuilt rows focus `focus`.
        let model = &self.mods_rows;
        if std::mem::take(&mut g.mods.rebuild) || model.row_count() != items.len() || rows_changed(&g.mods.rows, &rows) {
            model.set_vec(items);
        } else {
            for (i, item) in items.into_iter().enumerate() {
                if model.row_data(i).as_ref() != Some(&item) {
                    model.set_row_data(i, item);
                }
            }
        }
        g.mods.rows = rows;
        let m = &g.mods;
        ui.set_mods_has_focus(focus.is_some() || cancel_has_focus);
        ui.set_mods_blocked(s(blocker.unwrap_or_default()));
        ui.set_mods_loading(m.loading && m.view.is_none());
        ui.set_mods_busy_text(s(m.busy.clone().unwrap_or_default()));
        ui.set_mods_busy_cancel(m.busy.is_some() && m.cancellable);
        ui.set_mods_message(s(&m.message));
        ui.set_mods_message_level(m.message_level);
        let (title, text, label) = match &m.confirm {
            Some(Pending::Row(action)) => mods_view::confirm_text(action).unwrap_or_default(),
            Some(Pending::Replace { name, .. }) => mods_view::replace_text(name),
            None => Default::default(),
        };
        ui.set_mods_confirm_title(s(title));
        ui.set_mods_confirm_text(s(text));
        ui.set_mods_confirm_label(s(label));
        let view = m.view.as_ref();
        ui.set_mods_log_visible(view.is_some_and(|v| v.log_prefix.is_some()));
        ui.set_mods_log_note(s(view.map(|v| mods_view::last_run_note(v, now)).unwrap_or_default()));
        ui.set_mods_log_text(s(view.and_then(|v| v.last.as_ref()).map(|l| l.lines.join("\n")).unwrap_or_default()));
    }

    /// A button of row `row`: 0 the row itself, 1 and 2 the buttons beside it.
    fn mods_action(&mut self, row: usize, button: i32) {
        let playing = self.playing();
        let Some(g) = &mut self.game else { return };
        let Some(r) = g.mods.rows.get(row) else { return };
        let Some(action) = r.action(button).cloned() else { return };
        let key = r.key.clone();
        // A mod leaves the list: afterwards the focus goes to the next mod, else the previous one.
        g.mods.after_removal = if matches!(action, Action::Remove { .. } | Action::Delete { .. }) {
            let items: Vec<String> =
                g.mods.rows.iter().filter(|r| matches!(r.style, mods_view::Style::Item)).map(|r| r.key.clone()).collect();
            items.iter().position(|k| *k == key).and_then(|p| ui_logic::neighbor_after_removal(&items, p)).map(|k| (k, 0))
        } else {
            None
        };
        g.mods.focus = Some((key, button));
        if let Action::OpenFolder { kind } = &action {
            let found = g.mods.view.as_ref().and_then(|v| v.kinds.iter().find(|k| k.kind.id() == kind));
            if let Some((label, folder)) = found.map(|k| (k.kind.def.label.clone(), k.kind.folder.clone())) {
                self.open_path(&label, &folder);
            }
            return;
        }
        if let Some(why) = row_blocker(playing, g.updating(), g.diag.repairing, g.mods.busy.is_some(), g.mods.loading) {
            return self.toast(why);
        }
        if let Action::Add { kind } = action {
            return self.browse_mod(kind);
        }
        if action.needs_confirm() {
            g.mods.confirm = Some(Pending::Row(action));
            self.render_mods();
            return;
        }
        self.start_mods_op(ModOp::Row(action));
    }

    /// The confirmation screen's answer.
    fn mods_confirm(&mut self, yes: bool) {
        let playing = self.playing();
        let Some(g) = &mut self.game else { return };
        let Some(pending) = g.mods.confirm.take() else { return };
        g.mods.rebuild = true;
        if !yes {
            if let Pending::Replace { name, .. } = &pending {
                // Say what happened to the mod that was being added.
                g.mods.message = tr!("{name} was not added. Nothing was changed.", name = name);
                g.mods.message_level = mods_view::LEVEL_MUTED;
            }
            return self.render_mods();
        }
        let op = match pending {
            Pending::Row(action) => ModOp::Row(action),
            Pending::Replace { kind, source, .. } => ModOp::Add { kind, source, replace: true },
        };
        if let Some(why) = mods_view::write_blocker(playing, g.updating(), g.diag.repairing, g.mods.busy.is_some()) {
            self.render_mods();
            return self.toast(why);
        }
        self.start_mods_op(op);
    }

    /// The in-app file browser, filtered to what the kind accepts.
    fn browse_mod(&mut self, kind_id: String) {
        let Some(g) = &self.game else { return };
        let Some(def) = g.mods.view.as_ref().and_then(|v| v.kinds.iter().find(|k| k.kind.id() == kind_id)).map(|k| k.kind.def.clone())
        else {
            return;
        };
        let start = self.mods_last_dir.clone().or_else(|| SystemDirs::from_env().home.map(|h| h.join("Downloads")));
        self.browser = Some((Browser::new(mods_view::browse_target(&def), start), BrowsePurpose::AddMod(kind_id)));
        let ui = self.ui();
        ui.set_browse_title(s(tr!("Add to {kind}", kind = def.label)));
        ui.set_browse_hint(s(mods_view::browse_hint(&def)));
        self.show_screen(4);
        self.show_browser();
    }

    /// Runs a change on a worker; the screen shows its progress and then what is on disk.
    fn start_mods_op(&mut self, op: ModOp) {
        let playing = self.playing();
        let Some(g) = &mut self.game else { return };
        if let Some(why) = mods_view::write_blocker(playing, g.updating(), g.diag.repairing, g.mods.busy.is_some()) {
            self.render_mods();
            return self.toast(why);
        }
        g.mods.busy = Some(op_progress(&op));
        g.mods.cancellable = matches!(op, ModOp::Add { .. });
        g.mods.cancel = Arc::new(AtomicBool::new(false));
        g.mods.message.clear();
        let cancel = g.mods.cancel.clone();
        let ctx = g.ctx.clone();
        let hub_game_dir = g.hub_game_dir.clone();
        log(&format!("mods: {op:?}"));
        std::thread::spawn(move || {
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_mod_op(&ctx, &hub_game_dir, &op, playing, &cancel)))
                    .unwrap_or_else(|_| ModOutcome::Failed(mods_op_panic()));
            post(move |app| app.mods_op_done(&ctx.game_dir, op, outcome));
        });
        self.render_mods();
    }

    fn mods_op_done(&mut self, game_dir: &Path, op: ModOp, outcome: ModOutcome) {
        let on_mods_screen = self.ui().get_screen() == SCREEN_MODS;
        let Some(g) = self.session_for(game_dir) else { return };
        g.mods.busy = None;
        g.mods.cancellable = false;
        // The rows change; focus the row the change is about.
        g.mods.rebuild = true;
        let toast = match outcome {
            ModOutcome::Done(text, focus) => {
                log(&format!("mods: done: {text}"));
                if let Some(next) = g.mods.after_removal.take() {
                    g.mods.focus = Some(next);
                } else if focus.is_some() {
                    g.mods.focus = focus;
                }
                g.mods.message = text.clone();
                g.mods.message_level = mods_view::LEVEL_OK;
                Some(text)
            }
            ModOutcome::Failed(text) => {
                g.mods.after_removal = None;
                log(&format!("mods: {op:?} failed: {text}"));
                g.mods.message = text.clone();
                g.mods.message_level = mods_view::LEVEL_PROBLEM;
                Some(text)
            }
            ModOutcome::AskReplace { kind, source, name } if on_mods_screen => {
                log(&format!("mods: {name} exists; asking whether to replace it"));
                g.mods.confirm = Some(Pending::Replace { kind, source, name });
                None
            }
            ModOutcome::AskReplace { name, .. } => {
                // The player left the Mods screen while it was checked: opening Mods again clears
                // a pending question, so say now that nothing was added.
                log(&format!("mods: {name} exists; not added (the Mods screen was left)"));
                let text = not_added_text(&name);
                g.mods.message = text.clone();
                g.mods.message_level = mods_view::LEVEL_WARN;
                Some(text)
            }
        };
        if let Some(text) = toast {
            self.toast(&text);
        }
        self.refresh_mods();
        // A settings page shown meanwhile says "wait for the mod change": read it again.
        self.options_refresh_if_shown();
    }
}

/// One row for the window.
fn mod_row_ui(r: &mods_view::Row, can_change: bool, focus: i32) -> ModRow {
    let button = |i: usize| r.buttons.get(i).map(|(label, a)| (s(label), mods_view::enabled(a, can_change))).unwrap_or_default();
    let (b1, b1_enabled) = button(0);
    let (b2, b2_enabled) = button(1);
    ModRow {
        style: r.style as i32,
        title: s(&r.title),
        hint: s(&r.hint),
        value: s(&r.value),
        note: s(&r.note),
        level: r.level,
        main: r.main.is_some(),
        main_enabled: r.main.as_ref().is_some_and(|a| mods_view::enabled(a, can_change)),
        b1,
        b1_enabled,
        b2,
        b2_enabled,
        focus,
    }
}

/// Why a button of a mods row cannot change anything now, or None: [`mods_view::write_blocker`],
/// and also while the list is read again (after a change it still shows the state before it, so
/// an on/off button would set the state it already has).
fn row_blocker(playing: bool, updating: bool, repairing: bool, busy: bool, loading: bool) -> Option<String> {
    mods_view::write_blocker(playing, updating, repairing, busy)
        .or_else(|| loading.then(|| tr!("One moment: Recomp Hub is reading the mods again from disk.")))
}

/// The rows are not the same list as before (another row at some position): they must be
/// created again, so no button keeps a row index that now means another mod.
fn rows_changed(old: &[mods_view::Row], new: &[mods_view::Row]) -> bool {
    old.len() != new.len() || old.iter().zip(new).any(|(a, b)| a.key != b.key || a.style != b.style)
}

/// An added mod has the name of one that is there, and the player was no longer on the Mods
/// screen to choose Replace.
fn not_added_text(name: &str) -> String {
    tr!(
        "{name} was not added: a mod with that name is already there. Add it again from Mods to choose Replace or Cancel.",
        name = name
    )
}

/// Everything the Mods screen shows, read from disk. Worker only.
fn read_mods(ctx: &GameContext, hub_game_dir: &Path) -> ModsView {
    let log_prefix = ctx.manifest.mods.as_ref().and_then(|m| m.log_prefix.clone());
    let last = log_prefix.as_ref().and_then(|_| hub_mods::report::last_run(ctx, hub_game_dir));
    let mut view = ModsView { log_prefix: log_prefix.clone(), last: last.clone(), ..ModsView::default() };
    let kinds = match Kind::all(ctx, hub_game_dir) {
        Ok(kinds) => kinds,
        Err(e) => {
            view.error = Some(e.to_string());
            return view;
        }
    };
    let prefix = log_prefix.unwrap_or_default();
    let mut known = std::collections::HashSet::new();
    for kind in kinds {
        let mut conflicts_error = None;
        let mods = hub_mods::scan::list(&kind).map_err(|e| e.to_string()).map(|mut mods| {
            if let Some(last) = &last {
                hub_mods::report::apply(&mut mods, last);
            }
            let conflicts = hub_mods::conflicts::find(&kind, &mods).unwrap_or_else(|e| {
                conflicts_error = Some(e.to_string());
                vec![]
            });
            mods.into_iter()
                .map(|m| {
                    let conflicts = (m.place == hub_mods::Place::Active && m.source == hub_mods::Source::Folder)
                        .then(|| conflicts.iter().find(|c| c.name == m.name).cloned())
                        .flatten();
                    let log = last
                        .as_ref()
                        .map(|l| hub_mods::report::lines_for(&m, l, &prefix).into_iter().map(String::from).collect())
                        .unwrap_or_default();
                    mods_view::ListedMod { m, conflicts, log }
                })
                .collect()
        });
        let switch = hub_mods::ops::switch_state(ctx, hub_game_dir, &kind).map_err(|e| e.to_string());
        let removed = hub_mods::store::list_removed_of(hub_game_dir, kind.id()).map_err(|e| e.to_string());
        if let Ok(list) = &removed {
            known.extend(list.iter().map(|r| r.id.clone()));
        }
        view.kinds.push(mods_view::KindView { kind, mods, conflicts_error, switch, removed });
    }
    if let Ok(all) = hub_mods::store::list_removed(hub_game_dir) {
        view.orphans = all.into_iter().filter(|r| !known.contains(&r.id)).collect();
    }
    view
}

/// Runs one change and describes what was read back from disk. Worker only.
fn run_mod_op(ctx: &GameContext, hub_game_dir: &Path, op: &ModOp, game_running: bool, cancel: &AtomicBool) -> ModOutcome {
    let result = (|| -> Result<(String, Option<(String, i32)>), ModError> {
        let kind = |id: &str| Kind::get(ctx, hub_game_dir, id);
        match op {
            ModOp::Add { kind: id, source, replace } => {
                let k = kind(id)?;
                let how = if *replace { hub_mods::OnExisting::Replace } else { hub_mods::OnExisting::Refuse };
                let added = hub_mods::ops::add(&k, hub_game_dir, source, how, game_running, cancel)?;
                let focus = (mods_view::mod_key(id, added.added.place, &added.added.name), 0);
                Ok((added_message(&added), Some(focus)))
            }
            ModOp::Row(Action::SetEnabled { kind: id, name, on }) => {
                let k = kind(id)?;
                let m = hub_mods::ops::set_enabled(&k, hub_game_dir, name, *on, game_running)?;
                if m.enabled != *on {
                    return Err(ModError::Verify(mod_still_reads(&m.name, m.enabled)));
                }
                let focus = (mods_view::mod_key(id, m.place, &m.name), 0);
                let text = if m.enabled {
                    tr!("{name} is now on. The game uses this at its next start.", name = m.name)
                } else {
                    tr!("{name} is now off. The game uses this at its next start.", name = m.name)
                };
                Ok((text, Some(focus)))
            }
            ModOp::Row(Action::SetSwitch { kind: id, on }) => {
                let k = kind(id)?;
                let st = hub_mods::ops::set_switch(ctx, hub_game_dir, &k, *on, game_running)?;
                if st.on != *on {
                    return Err(ModError::Verify(mod_still_reads(&st.key, st.on)));
                }
                // TRANSLATORS: {kind} is a kind of mod named by the game (from its manifest); {key}
                // is the name of a line in the game's settings file.
                let text = if st.on {
                    tr!("{kind}: all on now ({key} in the game's settings).", kind = k.def.label, key = st.key)
                } else {
                    tr!("{kind}: all off now ({key} in the game's settings).", kind = k.def.label, key = st.key)
                };
                Ok((text, None))
            }
            ModOp::Row(Action::Remove { kind: id, name, place }) => {
                let k = kind(id)?;
                hub_mods::ops::remove(&k, hub_game_dir, name, *place, game_running)?;
                Ok((tr!("{name} was moved to Removed mods. You can put it back from there.", name = name), Some((format!("k:{id}"), 1))))
            }
            ModOp::Row(Action::KeepOne { kind: id, name, place }) => {
                let k = kind(id)?;
                let m = hub_mods::ops::keep_one(&k, hub_game_dir, name, *place, game_running)?;
                let focus = (mods_view::mod_key(id, m.place, &m.name), 0);
                Ok((tr!("Kept one copy of {name}. The other copy is in Removed mods.", name = m.name), Some(focus)))
            }
            ModOp::Row(Action::PutBack { kind: id, id: removed_id, .. }) => {
                let k = kind(id)?;
                let m = hub_mods::store::put_back(&k, hub_game_dir, removed_id, game_running)?;
                let focus = (mods_view::mod_key(id, m.place, &m.name), 0);
                let text = if m.enabled {
                    tr!("{name} is back and on. The game uses it at its next start.", name = m.name)
                } else {
                    tr!("{name} is back and off. The game uses it at its next start.", name = m.name)
                };
                Ok((text, Some(focus)))
            }
            ModOp::Row(Action::Delete { id, name }) => {
                if game_running {
                    return Err(ModError::GameRunning);
                }
                hub_mods::store::delete_for_good(hub_game_dir, id)?;
                Ok((tr!("{name} was deleted for good.", name = name), None))
            }
            ModOp::Row(Action::Add { .. } | Action::OpenFolder { .. }) => Err(ModError::Refused("nothing to change".into())),
        }
    })();
    match result {
        Ok((text, focus)) => {
            // For the report's "changes apply at the next start" (the game's own files changed).
            if !matches!(op, ModOp::Row(Action::Delete { .. })) {
                let _ = hub_mods::store::record_change(hub_game_dir);
            }
            ModOutcome::Done(text, focus)
        }
        Err(ModError::Exists { name }) => match op {
            ModOp::Add { kind, source, replace: false } => ModOutcome::AskReplace { kind: kind.clone(), source: source.clone(), name },
            _ => ModOutcome::Failed(mod_failed_text(&ModError::Exists { name })),
        },
        Err(e) => ModOutcome::Failed(mod_failed_text(&e)),
    }
}

/// A failed mod change: a translated lead sentence, then the error's (English) detail.
fn mod_failed_text(e: &ModError) -> String {
    tr!("The mod change was not made: {error}", error = e)
}

/// The progress text while a change runs.
fn op_progress(op: &ModOp) -> String {
    match op {
        ModOp::Add { source, .. } => tr!(
            "Checking and copying {file}... A large mod can take a while.",
            file = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| source.display().to_string())
        ),
        ModOp::Row(Action::SetEnabled { name, on: true, .. }) => tr!("Switching {name} on...", name = name),
        ModOp::Row(Action::SetEnabled { name, on: false, .. }) => tr!("Switching {name} off...", name = name),
        ModOp::Row(Action::SetSwitch { .. }) => tr!("Changing the game's setting..."),
        ModOp::Row(Action::Remove { name, .. }) => tr!("Moving {name} to Removed mods...", name = name),
        ModOp::Row(Action::KeepOne { name, .. }) => tr!("Keeping one copy of {name}...", name = name),
        ModOp::Row(Action::PutBack { name, .. }) => tr!("Putting {name} back...", name = name),
        ModOp::Row(Action::Delete { name, .. }) => tr!("Deleting {name}...", name = name),
        ModOp::Row(Action::Add { .. } | Action::OpenFolder { .. }) => tr!("Working..."),
    }
}

/// The message after adding a mod (its state as listed again from disk).
fn added_message(added: &hub_mods::Added) -> String {
    let m = &added.added;
    let mut text = if m.enabled {
        tr!("{name} was added and is on. The game uses it at its next start.", name = m.name)
    } else {
        tr!("{name} was added and is off. The game uses it at its next start.", name = m.name)
    };
    if added.replaced.is_some() {
        text.push(' ');
        text.push_str(&tr!("The one it replaced is in Removed mods."));
    }
    for warning in &added.warnings {
        // TRANSLATORS: {warning} is a detail from the mod check, in English.
        text.push(' ');
        text.push_str(&tr!("Note: {warning}", warning = warning));
    }
    text
}

/// The manifest's issue page, if it is an https link.
fn issues_url(g: &Session) -> Option<String> {
    let url = g.ctx.manifest.diagnostics.as_ref()?.issues_url.as_ref()?;
    url.starts_with("https://").then(|| url.clone())
}

fn check_summary(items: &[CheckItem]) -> String {
    let problems = items.iter().filter(|i| i.level == CheckLevel::Problem).count();
    let warnings = items.iter().filter(|i| i.level == CheckLevel::Warning).count();
    if items.is_empty() {
        return tr!("The installation check did not finish.");
    }
    match (problems, warnings) {
        (0, 0) => trn!("The check is fine.", "All {n} checks are fine.", items.len()),
        (0, w) => trn!("{n} warning found. Everything else is fine.", "{n} warnings found. Everything else is fine.", w),
        (p, 0) => trn!("{n} problem found.", "{n} problems found.", p),
        (p, w) => {
            // TRANSLATORS: {problems} is "1 problem" or "2 problems"; {warnings} likewise.
            let problems = trn!("{n} problem", "{n} problems", p);
            let warnings = trn!("{n} warning", "{n} warnings", w);
            tr!("{problems} and {warnings} found.", problems = problems, warnings = warnings)
        }
    }
}

/// The graphics preset the settings file holds now, matched like Recomp Options rows
/// (`hub_core::options::current_choice`). Err: the file cannot be read safely.
fn current_preset(g: &Session) -> Result<Option<usize>, String> {
    let Some(graphics) = &g.ctx.manifest.graphics else { return Ok(None) };
    let Some(path) = g.config_path() else { return Ok(None) };
    let text = match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| settings_not_text(&path))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let sets: Vec<&hub_core::ini::Values> = graphics.presets.iter().map(|p| &p.set).collect();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hub_core::options::current_choice(&text, &sets)))
        .map_err(|_| options_screens::panic_text())?
        .map_err(|e| e.to_string())
}

fn settings_not_text(path: &Path) -> String {
    // TRANSLATORS: {file} is the path of the game's settings file.
    tr!("{file} is not a text settings file", file = path.display())
}

/// The read-back after a mod switch did not show the requested state.
fn mod_still_reads(name: &str, on: bool) -> String {
    // TRANSLATORS: {name} is a mod or the name of a line in the game's settings file.
    if on { tr!("{name} is still on", name = name) } else { tr!("{name} is still off", name = name) }
}

/// Setup's first page: every folder that setup and the game write to.
fn where_things_go(g: &Session, hub_dir: &Path) -> String {
    let game_dir = &g.ctx.game_dir;
    let folder = game_dir.display();
    if g.pages.contains(&Page::Install) {
        return tr!("You choose where the game is installed in the next step.");
    }
    let stays = !g.state.setup_complete && !g.is_installed_copy() && hub_core::install::can_keep_data_here(&g.ctx);
    let data = g.ctx.data_dir().ok().filter(|d| !stays && !d.starts_with(game_dir));
    let mut text = match data {
        None => tr!("Everything is kept in this folder: {folder}", folder = folder),
        Some(data) => tr!(
            "The game stays in this folder: {folder}\nIt keeps its own data (such as saves and settings) in: {data}",
            folder = folder,
            data = data.display()
        ),
    };
    if !hub_dir.starts_with(game_dir) {
        text.push('\n');
        text.push_str(&tr!("Recomp Hub keeps its own settings in: {folder}", folder = hub_dir.display()));
    }
    text
}

fn preset_text(g: &Session) -> String {
    let path = g.config_path();
    let file = path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    let labels: Vec<String> = g.ctx.manifest.graphics.iter().flat_map(|gr| gr.presets.iter().map(|p| p.label.clone())).collect();
    let state = options_view::preset_state_text(&current_preset(g), &labels, path.is_some_and(|p| p.is_file()));
    let intro = tr!(
        "A preset sets a few options in the game's own settings file ({file}). Fine-tune them later in the game's settings menu; the game and Recomp Hub share that file.",
        file = file
    );
    format!("{intro}\n\n{state}")
}

fn ext_list(exts: &[String]) -> String {
    exts.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(" / ")
}

/// The translated name of a built-in theme.
fn theme_name(id: &str) -> String {
    match id {
        "recomp-hub" => tr!("Recomp Hub"),
        "night" => tr!("Night"),
        "ember" => tr!("Ember"),
        "forest" => tr!("Forest"),
        "violet" => tr!("Violet"),
        "paper" => tr!("Paper (light)"),
        other => other.to_string(),
    }
}

/// The translated name of an offered accent color (`theme::ACCENTS`).
fn accent_name(hex: &str) -> String {
    match hex {
        "#F2B84B" => tr!("Gold"),
        "#FF7A59" => tr!("Coral"),
        "#E85D75" => tr!("Rose"),
        "#C792EA" => tr!("Lilac"),
        "#7FB2FF" => tr!("Sky"),
        "#4FC3C9" => tr!("Teal"),
        "#8FD694" => tr!("Mint"),
        other => other.to_string(),
    }
}

/// Why a chosen picture is refused, in the player's language.
fn picture_error(e: &theme::PictureError) -> String {
    use theme::PictureError as P;
    match e {
        P::NotFound | P::NotAFile => tr!("This picture cannot be used: the file was not found."),
        P::TooLarge(mb) => tr!("This picture cannot be used: it is larger than {mb} MB.", mb = mb),
        P::Unreadable => tr!("This picture cannot be used: it cannot be read."),
        P::NotAPicture => tr!("This picture cannot be used: it is not a PNG or JPEG picture, or it is damaged."),
        P::TooManyPixels(w, h) => tr!(
            "This picture cannot be used: it is {width}x{height} pixels, and at most {max} on each side are allowed.",
            width = w,
            height = h,
            max = theme::MAX_PICTURE_SIDE
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_while_opening_the_window_is_an_error() {
        assert_eq!(open_window(|| Ok(5)), Ok(5));
        assert_eq!(open_window::<()>(|| Err("no display".into())), Err("no display".to_string()));
        // As the window library does for a missing system library (an `expect` with a fixed text).
        assert_eq!(open_window::<()>(|| panic!("Library x could not be loaded.")), Err("Library x could not be loaded.".to_string()));
        assert_eq!(open_window::<()>(|| panic!("{} missing", "y")), Err("y missing".to_string()));
    }

    #[test]
    fn program_dir_is_next_to_the_appimage_when_there_is_one() {
        let tmp = tempfile::tempdir().unwrap();
        let image = tmp.path().join("Recomp_Hub.AppImage");
        std::fs::write(&image, b"").unwrap();
        let exe = PathBuf::from("/tmp/.mount_abc/usr/bin/recomp-hub");
        assert_eq!(program_dir(Some(exe.clone()), Some(image)), tmp.path());
        // APPIMAGE naming a file that is not there: the executable's folder.
        assert_eq!(program_dir(Some(exe.clone()), Some(tmp.path().join("missing.AppImage"))), exe.parent().unwrap());
        assert_eq!(program_dir(Some(exe.clone()), None), exe.parent().unwrap());
        assert_eq!(program_dir(None, None), PathBuf::new());
    }

    /// A manifest without its own label gets hub-manifest's English default, which the app
    /// shows as its own (translatable) words; a game's own label is shown as written.
    #[test]
    fn default_game_labels_are_recomp_hubs_own_words() {
        assert_eq!(game_label(hub_manifest::DEFAULT_SUPPORT_LABEL), tr!("Support the developer"));
        assert_eq!(game_label(hub_manifest::DEFAULT_ONLINE_LABEL), tr!("Multiplayer"));
        assert_eq!(game_label(hub_manifest::DEFAULT_SAFE_MODE_LABEL), tr!("Play in Safe Mode"));
        assert_eq!(game_label("Support the port"), "Support the port");
    }

    #[test]
    fn an_unusable_lock_file_is_told_to_the_player() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/test-game/recomp-hub.toml");
        std::fs::copy(example, game.join("recomp-hub.toml")).unwrap();
        let ctx = GameContext::load(&game).unwrap();
        let hub = tmp.path().join("hub");
        // A folder where the lock file belongs: the lock cannot be taken (not a second window).
        std::fs::create_dir_all(hub.join("games").join(ctx.id()).join("hub.lock")).unwrap();
        let session = Session::open(ctx, &hub).expect("Recomp Hub still opens");
        assert!(session._lock.is_none());
        assert!(session.startup_notes.contains(&lock_unavailable_text()), "{:?}", session.startup_notes);
    }

    /// Details Recomp Hub writes itself (not core-crate errors) are translated.
    #[test]
    fn app_made_error_details_are_translated() {
        hub_i18n::set_thread_language(Some("x-pseudo"));
        let texts = [
            settings_not_text(Path::new("Game.ini")),
            mod_still_reads("Example", true),
            mod_still_reads("Example", false),
            options_screens::panic_text(),
            lock_unavailable_text(),
        ];
        hub_i18n::set_thread_language(None);
        for text in texts {
            assert!(text.starts_with('['), "not through tr!: {text}");
        }
        assert_eq!(settings_not_text(Path::new("Game.ini")), "Game.ini is not a text settings file");
        assert_eq!(mod_still_reads("Example", false), "Example is still off");
    }

    #[test]
    fn already_open_names_the_game() {
        assert!(already_open_text("Example Game").starts_with("Recomp Hub is already open for Example Game."));
    }

    #[test]
    fn source_link_is_https() {
        assert!(SOURCE_URL.starts_with("https://"), "{SOURCE_URL}");
    }

    #[test]
    fn ago_reads_naturally() {
        assert_eq!(ago(0), "just now");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(150), "2 minutes ago");
        assert_eq!(ago(3 * 3600 + 100), "3 hours ago");
        assert_eq!(ago(3600), "1 hour ago");
        assert_eq!(ago(86400), "1 day ago");
        assert_eq!(ago(5 * 86400), "5 days ago");
    }

    #[test]
    fn automatic_check_at_most_once_a_day() {
        let now = 1_000_000;
        assert!(auto_check_due(now, None));
        assert!(!auto_check_due(now, Some(now - 60)));
        assert!(!auto_check_due(now, Some(now - AUTO_CHECK_INTERVAL + 1)));
        assert!(auto_check_due(now, Some(now - AUTO_CHECK_INTERVAL)));
        // A clock that went backwards does not block checks forever.
        assert!(auto_check_due(now, Some(now + 10)));
    }

    #[test]
    fn stage_texts_and_progress() {
        let (text, progress, cancel) = stage_view(&Stage::Downloading { done: 5 * 1024 * 1024, total: 10 * 1024 * 1024 }, false);
        assert_eq!(text, "Downloading: 5.0 MB of 10.0 MB");
        assert!((progress - 0.5).abs() < 1e-6);
        assert!(cancel);
        let (text, progress, cancel) = stage_view(&Stage::Downloading { done: 5, total: 0 }, false);
        assert_eq!(text, "Downloading");
        assert!(progress < 0.0);
        assert!(cancel);
        assert!(stage_view(&Stage::Extracting { done: 1, total: 2 }, false).2);
        assert!(!stage_view(&Stage::Verifying, false).2);
        assert!(!stage_view(&Stage::Installing { done: 1, total: 2 }, false).2);
        assert!(!stage_view(&Stage::CheckingVersion, false).2);
        assert!(stage_view(&Stage::Installing { done: 1, total: 2 }, true).0.starts_with("Putting back"));
        // Never more than complete, even if a stage reports too much.
        assert_eq!(stage_view(&Stage::Installing { done: 9, total: 2 }, false).1, 1.0);
    }

    #[test]
    fn sizes() {
        assert_eq!(size_text(0), "0.0 MB");
        assert_eq!(size_text(1536 * 1024), "1.5 MB");
        assert_eq!(size_text(250 * 1024 * 1024), "250 MB");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    fn release(name: &str, date: &str, notes: &str) -> hub_update::Release {
        hub_update::Release {
            tag: "v1.2.0".into(),
            name: name.into(),
            prerelease: false,
            published_at: date.into(),
            notes: notes.into(),
            html_url: "https://github.com/o/r/releases/tag/v1.2.0".into(),
            assets: vec![],
        }
    }

    #[test]
    fn release_title_and_notes_are_plain_and_capped() {
        assert_eq!(release_title(&release("Big update", "2026-12-01T10:00:00Z", "")), "Big update  ·  2026-12-01");
        assert_eq!(release_title(&release("  ", "2026-12-01T10:00:00Z", "")), "v1.2.0  ·  2026-12-01");
        assert_eq!(release_title(&release("X", "garbage", "")), "X");
        assert_eq!(release_notes(""), "This release has no notes.");
        assert_eq!(release_notes("a\r\nb\r\n"), "a\nb");
        // Markup is shown as written, never interpreted.
        assert_eq!(release_notes("<b>bold</b> **x**"), "<b>bold</b> **x**");
        let long = "é".repeat(NOTES_MAX_CHARS + 50);
        let shown = release_notes(&long);
        assert!(shown.starts_with(&"é".repeat(NOTES_MAX_CHARS)));
        assert!(shown.ends_with("(The notes are longer; the rest is on the release page.)"));
        assert_eq!(cap_chars("héllo", 2), "hé");
    }

    #[test]
    fn safe_mode_messages() {
        assert_eq!(safe_restore_message(&[]), "Your mod settings were restored after Safe Mode.");
        let kept = safe_restore_message(&["Mods/enabled".to_string(), "Video/fps".to_string()]);
        assert!(kept.contains("Mods/enabled, Video/fps"));
    }

    #[test]
    fn a_damaged_restore_file_is_not_promised_a_retry() {
        let dir = std::env::temp_dir().join(format!("rh-damaged-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(safe_mode::RESTORE_FILE), b"{ damaged").unwrap();
        let message = finish_safe_run(&dir).unwrap();
        // The file was moved aside: nothing is retried, and nothing claims it was restored.
        assert!(!safe_mode::pending(&dir));
        assert!(!message.contains("tries again"), "{message}");
        assert!(!message.contains("were restored"), "{message}");
        assert!(message.contains("could not be put back"), "{message}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn row(key: &str, style: mods_view::Style) -> mods_view::Row {
        mods_view::Row { key: key.into(), style, ..mods_view::Row::default() }
    }

    #[test]
    fn mod_buttons_wait_for_the_list_read_after_a_change() {
        assert_eq!(row_blocker(false, false, false, false, false), None);
        // The rows still show the state before the change: an on/off button would repeat it.
        assert!(row_blocker(false, false, false, false, true).unwrap().contains("reading the mods again"));
        // The game running is said first (it is the reason that lasts).
        assert!(row_blocker(true, false, false, false, true).unwrap().contains("The game is running"));
        assert!(row_blocker(false, false, false, true, false).unwrap().contains("current mod change"));
    }

    #[test]
    fn rows_are_created_again_when_another_mod_is_at_a_position() {
        use mods_view::Style::{Heading, Item, Note};
        let before = [row("k:files", Heading), row("m:files:a:A", Item), row("m:files:a:B", Item)];
        // Same list (a mod switched on or off): updated in place, the focus stays.
        assert!(!rows_changed(&before, &before.clone()));
        // A removed (the row count is unchanged as "Removed" gained a row): B is now where A was.
        let after = [row("k:files", Heading), row("m:files:a:B", Item), row("r:1-files-A", Item)];
        assert!(rows_changed(&before, &after));
        // The empty-list note replaced by the first mod.
        assert!(rows_changed(&[row("k:files", Heading), row("n:files:empty", Note)], &[row("k:files", Heading), row("m:files:a:A", Item)]));
        assert!(rows_changed(&before, &before[..2]));
    }

    #[test]
    fn an_add_that_needs_replace_says_it_was_not_added_off_screen() {
        let text = not_added_text("Cool Mod");
        assert!(text.starts_with("Cool Mod was not added"), "{text}");
        assert!(text.contains("Replace"), "{text}");
    }

    #[test]
    fn closing_never_cuts_a_mod_change() {
        // A mod half copied or moved would be left to the start-up recovery: the window stays.
        assert_eq!(close_action(false, true, false), CloseAction::KeepOpen);
        assert_eq!(close_action(false, true, true), CloseAction::KeepOpen);
    }

    #[test]
    fn closing_never_skips_an_install_or_a_safe_mode_restore() {
        // An install would be cut half way: the window stays.
        assert_eq!(close_action(true, false, false), CloseAction::KeepOpen);
        assert_eq!(close_action(true, false, true), CloseAction::KeepOpen);
        // A Safe Mode run: the settings are put back only after the game ends, so Recomp Hub
        // must outlive the game (hidden) instead of quitting now.
        assert_eq!(close_action(false, false, true), CloseAction::WaitForGame);
        assert_eq!(close_action(false, false, false), CloseAction::Quit);
    }

    #[test]
    fn nothing_starts_while_a_repair_or_update_changes_files() {
        let idle = Busy::default();
        assert_eq!(start_blocker(idle), None);
        for busy in [
            Busy { updating: true, ..idle },
            Busy { probing: true, ..idle },
            Busy { repairing: true, ..idle },
            Busy { mods: true, ..idle },
            Busy { components: true, ..idle },
        ] {
            assert!(start_blocker(busy).is_some(), "{busy:?}");
        }
    }

    #[test]
    fn rollback_message_says_only_what_was_checked() {
        // The version asked afterwards is the one that was put back.
        assert_eq!(rollback_message(Some("1.0.0"), Some("v1.0.0")), "Returned to version 1.0.0.");
        // The game reports something else: say so, never claim the recorded version.
        let other = rollback_message(Some("1.0.0"), Some("1.1.0"));
        assert!(other.contains("1.1.0") && !other.starts_with("Returned to version 1.0.0."), "{other}");
        // The game does not report a version: the files were put back, the version is as recorded.
        let unknown = rollback_message(Some("1.0.0"), None);
        assert!(unknown.contains("files were put back") && unknown.contains("1.0.0"), "{unknown}");
        assert_eq!(rollback_message(None, None), "The previous files were put back.");
        assert_eq!(rollback_message(Some("unknown"), None), "The previous files were put back.");
        assert_eq!(backup_label("1.0.0"), "Return to 1.0.0");
        assert_eq!(backup_label("unknown"), "Return to the previous version");
    }

    #[test]
    fn mod_change_texts() {
        let add = ModOp::Add { kind: "files".into(), source: PathBuf::from("/dl/Cool Mod.zip"), replace: false };
        assert_eq!(op_progress(&add), "Checking and copying Cool Mod.zip... A large mod can take a while.");
        let off = ModOp::Row(Action::SetEnabled { kind: "files".into(), name: "A".into(), on: false });
        assert_eq!(op_progress(&off), "Switching A off...");
        let delete = ModOp::Row(Action::Delete { id: "1-files-A".into(), name: "A".into() });
        assert_eq!(op_progress(&delete), "Deleting A...");
        let m = hub_mods::Mod {
            kind: "files".into(),
            name: "Cool Mod".into(),
            source: hub_mods::Source::Zip,
            place: hub_mods::Place::Active,
            path: PathBuf::from("/g/mods/files/Cool Mod.zip"),
            size: 10,
            files: 1,
            count_complete: true,
            modified: None,
            enabled: false,
            other_ini_lines: 0,
            state: hub_mods::ModState::Ok,
        };
        let mut added = hub_mods::Added { added: m, replaced: None, warnings: vec![] };
        assert_eq!(added_message(&added), "Cool Mod was added and is off. The game uses it at its next start.");
        added.replaced = Some(hub_mods::Removed {
            id: "1-files-Cool Mod".into(),
            dir: PathBuf::from("/h/r/1-files-Cool Mod"),
            entry: PathBuf::from("/h/r/1-files-Cool Mod/Cool Mod.zip"),
            info: None,
        });
        added.warnings.push("The game does not read ZIP64 archives.".into());
        let text = added_message(&added);
        assert!(text.contains("The one it replaced is in Removed mods."), "{text}");
        assert!(text.ends_with("Note: The game does not read ZIP64 archives."), "{text}");
    }

    #[test]
    fn check_summaries() {
        let item = |level| CheckItem { level, label: "L".into(), detail: "D".into() };
        assert_eq!(check_summary(&[]), "The installation check did not finish.");
        assert_eq!(check_summary(&[item(CheckLevel::Ok)]), "The check is fine.");
        assert_eq!(check_summary(&[item(CheckLevel::Ok), item(CheckLevel::Ok)]), "All 2 checks are fine.");
        assert_eq!(check_summary(&[item(CheckLevel::Ok), item(CheckLevel::Warning)]), "1 warning found. Everything else is fine.");
        assert_eq!(check_summary(&[item(CheckLevel::Problem), item(CheckLevel::Problem)]), "2 problems found.");
        assert_eq!(
            check_summary(&[item(CheckLevel::Problem), item(CheckLevel::Warning), item(CheckLevel::Warning)]),
            "1 problem and 2 warnings found."
        );
    }
}
