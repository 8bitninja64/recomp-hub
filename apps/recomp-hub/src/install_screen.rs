//! First-time setup's install location (`hub_core::install`), and compiling shaders ahead of
//! play (a setup step, and a page of the launcher).

use super::*;
use hub_core::install::{self, InstallError, InstallRecord, Place};

pub const SCREEN_SHADERS: i32 = 19;

// `AppWindow.install-state`
const CHOOSE: i32 = 0;
const COPYING: i32 = 1;
const REFUSED: i32 = 2;
const THERE: i32 = 3;

/// `dir` in the copy at `to`, when it lies inside `from` (Recomp Hub's portable data and program
/// folder); else `dir` itself.
pub(crate) fn moved_dir(dir: &Path, from: &Path, to: &Path) -> PathBuf {
    let (Ok(real), Ok(base)) = (std::fs::canonicalize(dir), std::fs::canonicalize(from)) else {
        return dir.to_path_buf();
    };
    match real.strip_prefix(&base) {
        Ok(rest) if rest.as_os_str().is_empty() => to.to_path_buf(),
        Ok(rest) => to.join(rest),
        Err(_) => dir.to_path_buf(),
    }
}

/// The folder a game was installed from opens its installed copy: that game's context and
/// Recomp Hub's data folder for it.
pub(crate) fn follow_install(ctx: GameContext, hub_dir: &Path) -> (GameContext, PathBuf) {
    let state: GameState = state::load_json(&state::game_state_path(hub_dir, ctx.id()));
    match install::installed_copy(&ctx, &state) {
        Some(copy) => {
            let dir = moved_dir(hub_dir, &ctx.game_dir, &copy.game_dir);
            (copy, dir)
        }
        None => (ctx, hub_dir.to_path_buf()),
    }
}

/// `ctx` is the copy first-time setup made.
pub(crate) fn is_installed_copy(ctx: &GameContext, state: &GameState) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    state.install.as_ref().is_some_and(|r| real(&r.to).is_some() && real(&r.to) == real(&ctx.game_dir))
}

impl Session {
    pub fn is_installed_copy(&self) -> bool {
        is_installed_copy(&self.ctx, &self.state)
    }

    /// The game is not set up yet: only first-time setup is shown, the launcher comes after it.
    pub fn needs_setup(&self) -> bool {
        !self.state.setup_complete
            && match self.status() {
                Status::SetupRequired(_) => true,
                // Nothing is missing, but the player has not chosen where the game goes.
                Status::Ready => self.ctx.manifest.install.is_some() && !self.is_installed_copy(),
                Status::Problem(_) => false,
            }
    }
}

impl App {
    // ------------------------------------------------------ install location

    /// Shows the chosen place and whether it can be used.
    pub fn show_install_page(&mut self) {
        let ui = self.ui();
        let Some(g) = &self.game else { return };
        ui.set_install_intro(s(tr!(
            "Recomp Hub copies the game from {folder} to the place you choose and checks every file. The folder you opened stays as it is.",
            folder = g.ctx.game_dir.display()
        )));
        ui.set_install_can_portable(g.ctx.manifest.paths.portable_marker.is_some());
        ui.set_install_portable(self.install_portable);
        ui.set_install_text(s(""));
        if self.install_parent.is_none() {
            self.install_parent = install::default_parent(&g.ctx.system);
        }
        let Some(parent) = &self.install_parent else {
            ui.set_install_path(s(""));
            ui.set_install_state(CHOOSE);
            return;
        };
        let target = install::target(&g.ctx, parent).unwrap_or_default();
        ui.set_install_path(s(target.display().to_string()));
        match install::check_place(&g.ctx, parent) {
            Ok(Place::Free(_)) => ui.set_install_state(CHOOSE),
            Ok(Place::Existing(_)) => {
                ui.set_install_state(THERE);
                ui.set_install_text(s(tr!("This game is already in that folder.")));
            }
            Err(e) => self.refuse_install(&e),
        }
    }

    fn refuse_install(&self, e: &InstallError) {
        log(&format!("install: {e}"));
        let ui = self.ui();
        ui.set_install_state(REFUSED);
        ui.set_install_text(s(tr!("The game cannot be installed there: {error}", error = e)));
    }

    pub fn install_browse(&mut self) {
        if self.task_busy {
            return;
        }
        // No markers: every folder can be chosen.
        let target = Target { files: false, folders: true, extensions: vec![], folder_markers: vec![] };
        let start = self.install_parent.as_ref().and_then(|p| p.ancestors().find(|a| a.is_dir()).map(Path::to_path_buf));
        self.browser = Some((Browser::new(target, start), BrowsePurpose::InstallPlace));
        let ui = self.ui();
        let folder = self.game.as_ref().and_then(|g| g.ctx.manifest.install.as_ref()).map(|i| i.folder.clone()).unwrap_or_default();
        ui.set_browse_title(s(tr!("Choose where to install")));
        ui.set_browse_hint(s(tr!(
            "Open the folder the game should go into and choose \"Use this folder\". A folder named {folder} is made there.",
            folder = folder
        )));
        self.show_screen(4);
        self.show_browser();
    }

    /// The browser was closed: with a folder, or with None (nothing changes).
    pub fn install_place_chosen(&mut self, parent: Option<PathBuf>) {
        if parent.is_some() {
            self.install_parent = parent;
        }
        self.show_screen(SCREEN_SETUP);
        self.show_page();
    }

    /// Makes the game keep its data in its own folder, when it can and has none elsewhere yet.
    pub fn keep_data_here(&mut self) {
        let Some(g) = &self.game else { return };
        if !install::can_keep_data_here(&g.ctx) {
            return;
        }
        match install::keep_data_here(&g.ctx) {
            Ok(()) => log("the game keeps its data in its own folder"),
            Err(e) => {
                log(&format!("the game's folder cannot hold its data: {e}"));
                let data = g.ctx.data_dir().map(|d| d.display().to_string()).unwrap_or_default();
                self.toast(tr!("The game's folder cannot be written to, so its data goes to {folder}.", folder = data));
            }
        }
    }

    pub fn install_toggle_portable(&mut self) {
        self.install_portable = !self.install_portable;
        self.ui().set_install_portable(self.install_portable);
    }

    /// Copies the game to the chosen place, or opens the copy that is already there.
    pub fn install_start(&mut self) {
        if self.task_busy {
            return;
        }
        let (Some(g), Some(parent)) = (&self.game, &self.install_parent) else { return };
        let target = match install::check_place(&g.ctx, parent) {
            Ok(Place::Existing(copy)) => return self.open_copy(copy),
            Ok(Place::Free(target)) => target,
            Err(e) => return self.refuse_install(&e),
        };
        let ui = self.ui();
        ui.set_install_state(COPYING);
        ui.set_install_progress(0.0);
        ui.set_install_text(s(tr!("Copying and checking the game's files...")));
        self.task_cancel.store(false, Ordering::Relaxed);
        self.task_busy = true;
        self.copying = true;
        let (ctx, cancel, portable) = (g.ctx.clone(), self.task_cancel.clone(), self.install_portable);
        log(&format!("installing to {}", target.display()));
        std::thread::spawn(move || {
            let mut last_post = Instant::now();
            let mut progress = |f: f32| {
                if last_post.elapsed() > Duration::from_millis(80) {
                    last_post = Instant::now();
                    post(move |app| app.ui().set_install_progress(f));
                }
            };
            let result = install::plan(&ctx).and_then(|plan| install::run(&ctx, &plan, &target, portable, &mut progress, &cancel));
            post(move |app| {
                app.task_busy = false;
                app.copying = false;
                match result {
                    Ok(()) => {
                        log("installed: every file was read back and matches");
                        app.open_copy(target);
                    }
                    Err(InstallError::Cancelled) => {
                        log("install cancelled");
                        app.show_install_page();
                        app.toast(tr!("Cancelled. Nothing was installed."));
                    }
                    Err(e) => app.refuse_install(&e),
                }
            });
        });
    }

    /// Goes on with setup in the copy at `target`.
    fn open_copy(&mut self, target: PathBuf) {
        let Some(g) = &mut self.game else { return };
        let ctx = match GameContext::load(&target) {
            Ok(ctx) => ctx,
            Err(e) => {
                log(&format!("the copy cannot be opened: {e}"));
                let ui = self.ui();
                ui.set_install_state(REFUSED);
                ui.set_install_text(s(tr!("The copy in {folder} cannot be opened: {error}", folder = target.display(), error = e)));
                return;
            }
        };
        let from = g.ctx.game_dir.clone();
        g.state.install = Some(InstallRecord { from: from.clone(), to: target.clone() });
        g.state.setup_step = g.pages.get(g.page + 1).map_or(SetupStep::Finish, |p| p.step());
        g.save();
        let state = g.state.clone();
        // Portable data inside the old folder: the copy gets its own.
        let hub_dir = moved_dir(&self.hub_dir, &from, &target);
        if hub_dir != self.hub_dir {
            let state_path = state::game_state_path(&hub_dir, ctx.id());
            if !state_path.is_file()
                && let Err(e) = state::save_json(&state_path, &state)
            {
                log(&format!("cannot save {}: {e}", state_path.display()));
            }
            self.hub_dir = hub_dir;
            set_log_path(Some(self.hub_dir.join("recomp-hub.log")));
            self.save_settings();
        }
        self.exe_dir = moved_dir(&self.exe_dir, &from, &target);
        // Lets go of the game's lock before it is taken again.
        self.game = None;
        match Session::open(ctx, &self.hub_dir) {
            Ok(session) => {
                self.focus_memory.borrow_mut().clear();
                self.open_session(session);
                self.toast(tr!("Installed in {folder}.", folder = target.display()));
            }
            Err(message) => {
                self.ui().set_no_game_text(s(message));
                self.show_screen(SCREEN_NO_GAME);
            }
        }
    }

    // ------------------------------------------------------- compile shaders

    /// The launcher's Compile Shaders page.
    pub fn open_shaders(&mut self) {
        if !self.game.as_ref().is_some_and(|g| shaders::can_prepare(&g.ctx)) {
            return;
        }
        self.show_shader_state();
        self.show_screen(SCREEN_SHADERS);
    }

    /// Fills the page from disk: compiled for this graphics driver, or not.
    pub fn show_shader_state(&self) {
        let Some(g) = &self.game else { return };
        let ui = self.ui();
        let step = g.ctx.manifest.shaders.as_ref().and_then(|sh| sh.prepare.as_ref());
        ui.set_shader_label(s(step.map(|p| p.label.as_str()).unwrap_or_default()));
        ui.set_shader_detail(s(""));
        ui.set_shader_can_start(g.process.is_none() && start_blocker(g.busy()).is_none());
        let built = shaders::is_built(&g.ctx, &g.hub_game_dir, &system::driver_fingerprint(&system::info()));
        ui.set_shader_state(if built { 2 } else { 0 });
        ui.set_shader_progress(if built { 1.0 } else { 0.0 });
        ui.set_shader_text(s(if built { tr!("The shaders are compiled for your graphics driver.") } else { String::new() }));
    }

    pub fn start_shaders(&mut self) {
        let Some(g) = &self.game else { return };
        if self.task_busy || g.process.is_some() {
            return;
        }
        if let Some(why) = start_blocker(g.busy()) {
            return self.toast(why);
        }
        let (ctx, hub_game_dir) = (g.ctx.clone(), g.hub_game_dir.clone());
        let Some(step) = ctx.manifest.shaders.as_ref().and_then(|sh| sh.prepare.clone()) else { return };
        let inputs = launch::input_paths(&g.state);
        let log_path = g.log_dir.join("shaders.log");
        let ui = self.ui();
        ui.set_shader_state(1);
        ui.set_shader_progress(if step.progress == hub_manifest::ProgressProtocol::None { -1.0 } else { 0.0 });
        ui.set_shader_text(s(tr!("Starting...")));
        ui.set_shader_detail(s(""));
        self.task_cancel.store(false, Ordering::Relaxed);
        self.task_busy = true;
        let cancel = self.task_cancel.clone();
        log("compiling shaders");
        std::thread::spawn(move || {
            let mut last_detail = Instant::now();
            let mut on_event = |event: prepare::Event| match event {
                prepare::Event::Progress { fraction, text } => post(move |app| {
                    let ui = app.ui();
                    ui.set_shader_progress(fraction);
                    if !text.is_empty() {
                        ui.set_shader_text(s(text));
                    }
                }),
                prepare::Event::Line(line) => {
                    if last_detail.elapsed() > Duration::from_millis(60) {
                        last_detail = Instant::now();
                        post(move |app| app.ui().set_shader_detail(s(line)));
                    }
                }
                prepare::Event::Step { .. } => {}
            };
            let result = prepare::run_shaders(&ctx, &inputs, &log_path, &mut on_event, &cancel);
            if result.is_ok()
                && let Err(e) = shaders::record_built(&ctx, &hub_game_dir, &system::driver_fingerprint(&system::info()))
            {
                log(&format!("cannot record the compiled shaders: {e}"));
            }
            post(move |app| {
                app.task_busy = false;
                let ui = app.ui();
                match result {
                    Ok(()) => {
                        log("shaders compiled");
                        // Read back from disk, not assumed.
                        app.show_shader_state();
                    }
                    Err(prepare::PrepareError::Cancelled) => {
                        log("compiling shaders cancelled");
                        ui.set_shader_state(3);
                        ui.set_shader_text(s(tr!("Cancelled. You can start again at any time.")));
                        ui.set_shader_detail(s(""));
                    }
                    Err(e) => {
                        log(&format!("compiling shaders failed: {e}"));
                        ui.set_shader_state(3);
                        ui.set_shader_text(s(tr!("The shaders could not be compiled: {error}", error = e)));
                        ui.set_shader_detail(s(tr!("Full output: {file}", file = log_path.display())));
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_data_moves_with_the_copy_and_other_folders_stay() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to, other) = (dir.path().join("download"), dir.path().join("Games"), dir.path().join("user"));
        for d in [from.join("recomp-hub-data"), to.clone(), other.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert_eq!(moved_dir(&from.join("recomp-hub-data"), &from, &to), to.join("recomp-hub-data"));
        assert_eq!(moved_dir(&from, &from, &to), to);
        assert_eq!(moved_dir(&other, &from, &to), other);
    }

    fn game(dir: &Path) -> GameContext {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("recomp-hub.toml"),
            "schema = 1\n[game]\nid = \"t\"\nname = \"T\"\n[launch.windows]\nprogram = [\"T.exe\"]\n[launch.linux]\nprogram = [\"T\"]\n[install]\nfolder = \"T\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("T.exe"), b"x").unwrap();
        std::fs::write(dir.join("T"), b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.join("T"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        GameContext::load(dir).unwrap()
    }

    /// Setup's state along the way: the location is asked once, the copy goes on without it, the
    /// first folder then opens the copy, and a deleted copy opens the first folder again.
    #[test]
    fn install_is_asked_once_and_the_first_folder_opens_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let hub = dir.path().join("hub");
        let ctx = game(&dir.path().join("download"));
        let first = Session::new(ctx.clone(), &hub);
        assert!(first.needs_setup(), "a ready game still asks where it goes");
        assert!(first.pages.contains(&Page::Install));

        let Place::Free(to) = install::check_place(&ctx, &dir.path().join("Games")).unwrap() else { panic!() };
        install::run(&ctx, &install::plan(&ctx).unwrap(), &to, false, &mut |_| {}, &AtomicBool::new(false)).unwrap();
        let mut saved = first.state.clone();
        saved.install = Some(InstallRecord { from: ctx.game_dir.clone(), to: to.clone() });
        state::save_json(&first.state_path, &saved).unwrap();

        let (opened, _) = follow_install(ctx.clone(), &hub);
        assert_eq!(opened.game_dir, to);
        let mut copy = Session::new(opened, &hub);
        assert!(!copy.pages.contains(&Page::Install));
        copy.state.setup_complete = true;
        copy.save();
        assert!(!Session::new(ctx.clone(), &hub).pages.contains(&Page::Install));

        std::fs::remove_dir_all(&to).unwrap();
        assert_eq!(follow_install(ctx.clone(), &hub).0.game_dir, ctx.game_dir);
    }
}
