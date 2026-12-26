//! Settings > Components (`[[components]]`, docs/MANIFEST.md "Components").
//!
//! One list: each component with what is on disk (`hub_update::components::status`, sizes only),
//! the download it comes from, its folder and licence file, and one main button (Install,
//! Update, Repair or Check files) plus Remove once Recomp Hub placed it. Downloads and removals
//! are confirmed by pressing the button again. The work runs on a worker; one at a time, never
//! while the game runs, an update or a mod change is busy.

use super::*;
use hub_core::state::ComponentRecord;
use hub_update::components::{self, Status};
use std::collections::BTreeMap;

pub const SCREEN_COMPONENTS: i32 = 18;

#[derive(Default)]
pub struct ComponentsUi {
    /// The component being worked on.
    pub busy: Option<usize>,
    pub stage: String,
    pub progress: f32,
    pub cancellable: bool,
    pub message: String,
    pub cancel: Arc<AtomicBool>,
    /// Files the last full check found changed, by component index (Repair is offered then).
    pub changed: BTreeMap<usize, Vec<String>>,
    /// PCI vendor ids of this PC's graphics: None until asked, empty while the report runs.
    pub gpu_vendors: Option<Vec<String>>,
}

enum Job {
    Install,
    Check,
    Remove,
}

enum Done {
    Installed(Result<ComponentRecord, UpdateError>),
    Checked(Result<Vec<String>, UpdateError>),
    Removed(Result<Vec<String>, UpdateError>),
}

/// "github.com/owner/repository" of a component's address.
fn source(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    rest.split('/').take(3).collect::<Vec<_>>().join("/")
}

fn file_list(files: &[String]) -> String {
    let mut text = files.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > 5 {
        text.push_str(&trn!(" and {n} more file", " and {n} more files", (files.len() - 5) as i64));
    }
    text
}

impl App {
    pub fn open_components(&mut self) {
        let Some(g) = &mut self.game else { return };
        if g.ctx.manifest.components.is_empty() {
            return;
        }
        // Graphics vendors only matter for components that name some: the report is read once.
        if g.comp.gpu_vendors.is_none() && g.ctx.manifest.components.iter().any(|c| !c.gpu.is_empty()) {
            g.comp.gpu_vendors = Some(Vec::new());
            let game_dir = g.ctx.game_dir.clone();
            std::thread::spawn(move || {
                let ids: Vec<String> = system::info().gpus.into_iter().filter_map(|gpu| gpu.vendor_id).collect();
                post(move |app| {
                    if let Some(g) = app.session_for(&game_dir) {
                        g.comp.gpu_vendors = Some(ids);
                    }
                    app.refresh_components();
                });
            });
        }
        self.refresh_components();
        self.show_screen(SCREEN_COMPONENTS);
    }

    pub fn refresh_components(&self) {
        let Some(g) = &self.game else { return };
        let ui = self.ui();
        let items: Vec<ComponentItem> = g
            .ctx
            .manifest
            .components
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let record = g.state.components.get(&c.id);
                let size = size_text(c.size);
                let changed = g.comp.changed.get(&i).filter(|f| !f.is_empty());
                let (state, tone, action) = match components::status(&g.ctx, c, record) {
                    Status::NotInstalled => (tr!("Not installed"), 0, tr!("Install ({size})", size = size)),
                    Status::Installed => match changed {
                        Some(files) => (
                            trn!("{n} file was changed since it was placed: {files}", "{n} files were changed since they were placed: {files}", files.len() as i64, files = file_list(files)),
                            1,
                            tr!("Repair ({size})", size = size),
                        ),
                        None => (tr!("Installed"), 3, tr!("Check files")),
                    },
                    Status::UpdateAvailable => (tr!("A new version is available."), 1, tr!("Update ({size})", size = size)),
                    Status::Damaged(why) => (tr!("Damaged: {problem}", problem = why), 2, tr!("Repair ({size})", size = size)),
                    Status::Blocked(why) => (tr!("Not installed: {problem}. Recomp Hub leaves these files alone.", problem = why), 2, String::new()),
                };
                let mut detail = Vec::new();
                if !c.description.is_empty() {
                    detail.push(c.description.clone());
                }
                detail.push(tr!("Downloaded from {source} ({size}).", source = source(&c.url), size = size));
                match components::folder(&g.ctx, c) {
                    Ok(dir) => {
                        detail.push(tr!("Folder: {folder}", folder = dir.display()));
                        detail.push(tr!("License: {file}", file = dir.join(&c.license).display()));
                    }
                    Err(e) => detail.push(e.to_string()),
                }
                let vendors = g.comp.gpu_vendors.clone().unwrap_or_default();
                if components::gpu_matches(&c.gpu, &vendors) == Some(false) {
                    let names: Vec<&str> = c.gpu.iter().map(|v| match v.as_str() {
                        "nvidia" => "NVIDIA",
                        "amd" => "AMD",
                        "intel" => "Intel",
                        other => other,
                    }).collect();
                    detail.push(tr!("Made for {vendors} graphics; this PC has none of them.", vendors = names.join(", ")));
                }
                ComponentItem {
                    label: s(&c.label),
                    state: s(state),
                    tone,
                    detail: s(detail.join("\n")),
                    action: s(action),
                    removable: record.is_some(),
                }
            })
            .collect();
        ui.set_comp_items(model(items));
        let busy = &g.comp;
        ui.set_comp_busy(busy.busy.map(|i| i as i32).unwrap_or(-1));
        ui.set_comp_stage(s(&busy.stage));
        ui.set_comp_progress(busy.progress);
        ui.set_comp_can_cancel(busy.cancellable);
        ui.set_comp_message(s(&busy.message));
    }

    /// `button`: 0 the main button, 1 Remove, 2 Cancel.
    pub fn component_action(&mut self, index: usize, button: i32) {
        if button == 2 {
            if let Some(g) = &self.game
                && g.comp.busy == Some(index)
            {
                g.comp.cancel.store(true, Ordering::Relaxed);
                log("components: cancel requested");
            }
            return;
        }
        if self.playing() {
            return self.toast(game_running_text());
        }
        if self.task_busy {
            return self.toast(tr!("Wait for the current step to finish, or cancel it first."));
        }
        let Some(g) = &self.game else { return };
        let Some(c) = g.ctx.manifest.components.get(index) else { return };
        if g.comp.busy.is_some() {
            return;
        }
        if let Some(why) = start_blocker(g.busy()) {
            return self.toast(why);
        }
        let record = g.state.components.get(&c.id);
        let job = match button {
            1 if record.is_some() => Job::Remove,
            1 => return,
            _ => match components::status(&g.ctx, c, record) {
                Status::Blocked(_) => return,
                Status::Installed if !g.comp.changed.get(&index).is_some_and(|f| !f.is_empty()) => Job::Check,
                _ => Job::Install,
            },
        };
        // A download and a removal are confirmed; reading the files is not.
        let key = match job {
            Job::Install => Some(format!("component-{index}")),
            Job::Remove => Some(format!("component-remove-{index}")),
            Job::Check => None,
        };
        if let Some(key) = key
            && !self.confirm(&key)
        {
            return;
        }
        self.start_component_job(index, job);
    }

    fn start_component_job(&mut self, index: usize, job: Job) {
        let Some(g) = &mut self.game else { return };
        let Some(c) = g.ctx.manifest.components.get(index).cloned() else { return };
        let record = g.state.components.get(&c.id).cloned();
        let ctx = g.ctx.clone();
        let work_dir = g.hub_game_dir.join("downloads");
        g.comp.busy = Some(index);
        g.comp.message.clear();
        g.comp.progress = -1.0;
        g.comp.cancel = Arc::new(AtomicBool::new(false));
        g.comp.cancellable = matches!(job, Job::Install);
        g.comp.stage = match job {
            Job::Install => tr!("Downloading {name}...", name = c.label),
            Job::Check => tr!("Checking the files of {name}...", name = c.label),
            Job::Remove => tr!("Removing {name}...", name = c.label),
        };
        let cancel = g.comp.cancel.clone();
        log(&format!(
            "components: {} {}",
            match job {
                Job::Install => "installing",
                Job::Check => "checking",
                Job::Remove => "removing",
            },
            c.id
        ));
        std::thread::spawn(move || {
            let done = match job {
                Job::Install => {
                    let mut last = Instant::now();
                    let mut on_progress = |done: u64, total: u64| {
                        if last.elapsed() >= Duration::from_millis(100) || done == total {
                            last = Instant::now();
                            let fraction = if total > 0 { done as f32 / total as f32 } else { -1.0 };
                            let text = tr!("Downloading: {done} of {total}", done = size_text(done), total = size_text(total));
                            post(move |app| app.component_progress(fraction, text));
                        }
                    };
                    Done::Installed(components::install(&ctx, &GitHub::new(), &c, record.as_ref(), &work_dir, &mut on_progress, &cancel))
                }
                Job::Check => Done::Checked(match &record {
                    Some(r) => components::check(&ctx, &c, r),
                    None => Ok(Vec::new()),
                }),
                Job::Remove => Done::Removed(match &record {
                    Some(r) => components::remove(&ctx, &c, r),
                    None => Ok(Vec::new()),
                }),
            };
            post(move |app| app.component_done(&ctx.game_dir, index, c, done));
        });
        self.refresh_components();
    }

    fn component_progress(&mut self, fraction: f32, text: String) {
        let Some(g) = &mut self.game else { return };
        if g.comp.busy.is_none() {
            return;
        }
        g.comp.progress = fraction;
        g.comp.stage = text;
        self.refresh_components();
    }

    fn component_done(&mut self, game_dir: &Path, index: usize, c: hub_manifest::Component, done: Done) {
        let Some(g) = self.session_for(game_dir) else { return };
        g.comp.busy = None;
        g.comp.cancellable = false;
        g.comp.stage.clear();
        let message = match done {
            Done::Installed(Ok(record)) => {
                log(&format!("components: {} placed ({} files)", c.id, record.files.len()));
                g.state.components.insert(c.id.clone(), record);
                g.comp.changed.remove(&index);
                tr!("{name} is installed. The download matched its checksum, and its license file is in place.", name = c.label)
            }
            Done::Installed(Err(UpdateError::Cancelled)) => tr!("Cancelled. Nothing was changed."),
            Done::Installed(Err(e)) => {
                log(&format!("components: installing {} failed: {e}", c.id));
                tr!("{name} could not be installed: {error}", name = c.label, error = e)
            }
            Done::Checked(Ok(changed)) if changed.is_empty() => {
                g.comp.changed.remove(&index);
                tr!("All files of {name} are as they were placed.", name = c.label)
            }
            Done::Checked(Ok(changed)) => {
                log(&format!("components: {} has changed files: {}", c.id, changed.join(", ")));
                g.comp.changed.insert(index, changed);
                tr!("Some files of {name} changed. Choose Repair to place them again.", name = c.label)
            }
            Done::Checked(Err(e)) => tr!("The files of {name} could not be checked: {error}", name = c.label, error = e),
            Done::Removed(Ok(kept)) => {
                log(&format!("components: {} removed, kept {kept:?}", c.id));
                g.state.components.remove(&c.id);
                g.comp.changed.remove(&index);
                if kept.is_empty() {
                    tr!("{name} was removed.", name = c.label)
                } else {
                    tr!(
                        "{name} was removed. These files stay, because Recomp Hub did not place them or they were changed: {files}",
                        name = c.label,
                        files = file_list(&kept)
                    )
                }
            }
            Done::Removed(Err(e)) => {
                log(&format!("components: removing {} failed: {e}", c.id));
                tr!("{name} could not be removed completely: {error}", name = c.label, error = e)
            }
        };
        g.comp.message = message.clone();
        g.save();
        self.toast(&message);
        self.refresh_components();
    }
}
