//! Native desktop shell. Each task captures the current view generation, so a
//! late result cannot overwrite another instance's fields after navigation.
mod activity;
mod closing;
mod content;
mod copies;
mod data_import;
mod downloads;
mod friend;
#[cfg(any(all(windows, feature = "distribution"), test))]
mod installer;
mod market;
mod packs;
mod picker;
mod preferences;
mod recovery;
mod screenshots;
mod server;
mod setup;
mod startup;
mod status;
mod style;
mod terminal;
mod updates;

#[cfg(test)]
mod appearance;
#[cfg(test)]
mod test_surface;
#[cfg(test)]
mod sample_pack {
    use crate as minecraft_core;
    include!("../tests/fixtures/pack.rs");
}

use crate::{
    control::Hub,
    job::Job,
    profile::{Instance, Kind, Profile, Settings},
    storage::Root,
};
use anyhow::{Context as _, Result, ensure};
use egui::{self, Align, Color32, Context, Frame, Margin, ScrollArea, Ui, vec2};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use style::*;

// Only set while packaging a numbered portable test build.
const ALPHA: Option<&str> = option_env!("CORE_LAUNCHER_ALPHA");
const BUG_REPORT_URL: &str = "https://github.com/zXord/Minecraft-Core/issues/new";
const MINECRAFT_NOTICE: &str =
    "Unofficial Minecraft launcher. Not affiliated with or approved by Mojang or Microsoft.";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
enum Page {
    Home,
    Choose,
    Method,
    Custom,
    Standalone,
    ClientSetup,
    PackSetup,
    PersonalPack,
    Dashboard,
    Players,
    Mods,
    Modpack,
    Backups,
    Settings,
    Play,
    Screenshots,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Hash)]
enum PlayPanel {
    #[default]
    Home,
    Launch,
    Extras,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Hash)]
enum ProfileTab {
    #[default]
    Overview,
    Versions,
    Properties,
    Connection,
    Files,
    Remove,
}
const HOST_TABS: &[(Page, &str)] = &[
    (Page::Dashboard, "Dashboard"),
    (Page::Players, "Players"),
    (Page::Mods, "Mods"),
    (Page::Modpack, "Modpack"),
    (Page::Backups, "Backups"),
    (Page::Settings, "Settings"),
];
const CLIENT_TABS: &[(Page, &str)] = &[
    (Page::Play, "Play"),
    (Page::Mods, "Mods"),
    (Page::Screenshots, "Screenshots"),
    (Page::Settings, "Settings"),
];

type Callback<T = ()> = Box<dyn FnOnce(&mut Desktop) -> Result<T> + Send>;
enum Event {
    Completed(u64, Job, Result<Callback<recovery::Checked>>),
    Peer(u64, Instant, Result<friend::Check>),
    Browser(u64, String),
    Background {
        work: &'static str,
        instance: String,
        result: Result<String>,
    },
    AutomaticBackup(String, Option<String>, Box<crate::profile::Server>),
    BackupHistory(Job, Result<(Vec<crate::backup::Backup>, u64)>),
    Availability(String, Vec<serde_json::Value>),
    Release(Result<Option<crate::update::Release>>),
    MinecraftVersions(server::VersionChoices),
    FolderStatus(Instance, bool),
    FolderSize(String, Result<u64>),
}
struct Task {
    label: String,
    job: Job,
    started: Instant,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirmation {
    Standard,
    Destructive,
    // Backdrop clicks must not dismiss a world or instance removal.
    Protected,
}
struct Confirm {
    kind: Confirmation,
    title: String,
    body: String,
    button: String,
    focus_before: Option<egui::Id>,
    opened: bool,
    action: ConfirmAction,
}
enum ConfirmAction {
    Plain(Callback),
    // Either choice has an effect. Dismissing the dialog takes the secondary one.
    Choice {
        secondary: &'static str,
        apply: ChoiceCallback,
    },
    WithOption {
        label: &'static str,
        checked: bool,
        checked_button: Option<&'static str>,
        apply: ChoiceCallback,
    },
}
type ChoiceCallback = Box<dyn FnOnce(&mut Desktop, bool) -> Result<()> + Send>;

/// A worker may outlive a particular rendering window. Its wakeups always
/// target the current context, including after a restore from the tray.
#[derive(Clone, Default)]
struct Repaint(std::sync::Arc<std::sync::Mutex<Context>>);
impl Repaint {
    fn set(&self, ctx: &Context) {
        *self.0.lock().unwrap() = ctx.clone();
    }
    fn request_repaint(&self) {
        let ctx = self.0.lock().unwrap().clone();
        ctx.request_repaint();
    }
}

pub struct Desktop {
    repaint: Repaint,
    health: startup::Health,
    updates: updates::Updates,
    inbox: Option<crate::packs::notices::Inbox>,
    notifications_open: bool,
    availability: content::Alerts,
    missing_folders: std::collections::HashSet<String>,
    profile: Profile,
    hub: Hub,
    ctx: Context,
    sender: Sender<Event>,
    receiver: Receiver<Event>,
    epoch: u64,
    page: Page,
    sidebar: bool,
    legacy_source: Option<Root>,
    legacy_prompt_pending: bool,
    legacy_rows: Option<Vec<crate::profile::legacy::Candidate>>,
    host_tools: bool,
    play_panel: PlayPanel,
    profile_tab: ProfileTab,
    rename: Option<(String, String)>,
    drag: Option<String>,
    settings: Settings,
    recovery: Option<recovery::Pending>,
    instance: Option<Instance>,
    setup: setup::Wizard,
    data_import: Option<data_import::Dialog>,
    folder_picker: Option<picker::Pending>,
    picker_owner: std::sync::Weak<egui_winit::winit::window::Window>,
    setup_versions: Option<(Instant, Vec<String>)>,
    server: server::ServerView,
    recent_checks: content::Recent,
    server_catalog: server::Catalog,
    friend: friend::Friend,
    gallery: screenshots::Gallery,
    content: content::Content,
    searches: market::Cache,
    downloads: downloads::Drawer,
    pack: packs::Packs,
    // Invitations may prepare the same release once per session. Cancelling
    // or changing pages must never cause a second automatic transfer.
    prepared_invites: std::collections::HashSet<(String, String, String)>,
    verifications: packs::Observations,
    copies: copies::Copies,
    preferences: preferences::Preferences,
    #[cfg(test)]
    fixture_time: Option<scene::sky::Moment>,
    terminals: std::collections::BTreeMap<String, terminal::Terminal>,
    logger_focus: bool,
    task: Option<Task>,
    confirm: Option<Confirm>,
    notice: Option<status::Notice>,
    earlier_notices: std::collections::VecDeque<status::Notice>,
    logs: crate::diagnostics::Log,
    panel: Option<crate::panel::Panel>,
    worker: Option<background::Worker>,
    pub(crate) quit: bool,
    closing_since: Option<Instant>,
    closing_failures: Vec<Instance>,
    pub(crate) hidden: bool,
    pub(crate) tray_available: bool,
}

impl Desktop {
    pub fn open(path: &Path, ctx: &Context) -> Result<Self> {
        style::configure(ctx);
        Self::with_profile(Profile::open(path)?, ctx)
    }
    fn with_profile(profile: Profile, ctx: &Context) -> Result<Self> {
        let repaint = Repaint::default();
        repaint.set(ctx);
        let hub = Hub::new(&profile.root, &profile.data.instances)?;
        let settings = profile.data.settings.clone();
        let logging = crate::diagnostics::Settings::read(&profile.data)
            .and_then(|cfg| crate::diagnostics::Log::configured(&profile.root, cfg));
        let (logs, log_error) = match logging {
            Ok(log) => (log, None),
            Err(e) => (crate::diagnostics::Log::default(), Some(e)),
        };
        let (sender, receiver) = mpsc::channel();
        let mut app = Self {
            legacy_source: None,
            legacy_prompt_pending: false,
            legacy_rows: None,
            repaint,
            health: Default::default(),
            updates: Default::default(),
            inbox: None,
            notifications_open: false,
            availability: Default::default(),
            missing_folders: Default::default(),
            profile,
            hub,
            ctx: ctx.clone(),
            sender,
            receiver,
            epoch: 0,
            page: Page::Home,
            sidebar: false,
            host_tools: false,
            play_panel: PlayPanel::Home,
            profile_tab: ProfileTab::default(),
            rename: None,
            drag: None,
            recovery: None,
            instance: None,
            setup: Default::default(),
            data_import: None,
            folder_picker: None,
            picker_owner: Default::default(),
            setup_versions: None,
            server: Default::default(),
            recent_checks: Default::default(),
            server_catalog: Default::default(),
            friend: Default::default(),
            gallery: Default::default(),
            content: Default::default(),
            searches: Default::default(),
            downloads: Default::default(),
            pack: Default::default(),
            prepared_invites: Default::default(),
            verifications: Default::default(),
            copies: Default::default(),
            preferences: Default::default(),
            #[cfg(test)]
            fixture_time: None,
            terminals: Default::default(),
            logger_focus: false,
            settings,
            task: None,
            confirm: None,
            notice: None,
            earlier_notices: Default::default(),
            logs,
            panel: None,
            worker: None,
            quit: false,
            closing_since: None,
            closing_failures: Vec::new(),
            hidden: false,
            tray_available: false,
        };
        app.reload();
        if let Some(error) = log_error {
            app.error(error.context("Could not open the application log"));
        }
        app.load_inbox();
        if let Some(source) = Self::legacy_source(&app.profile.root) {
            app.set_legacy_source(source);
        }
        Ok(app)
    }
    pub fn profile_path(&self) -> &Path {
        self.profile.root.path()
    }
    pub fn settings(&self) -> &Settings {
        &self.profile.data.settings
    }
    pub fn busy(&self) -> bool {
        self.task.is_some() || self.folder_picker.is_some() && !self.quit
    }
    pub fn running(&self) -> bool {
        !self.hub.running().is_empty()
    }
    pub fn shutdown(&self) {
        self.copies.cancel_read();
        self.friend.cancel();
        self.server.pending.stop();
        if let Some(task) = &self.task {
            task.job.cancel();
        }
        if let Some(worker) = &self.worker {
            worker.stop();
        }
        self.hub.shutdown();
    }

    fn standalone(&self) -> bool {
        self.instance.as_ref().is_some_and(Instance::is_standalone)
    }
    fn selected(&self) -> Result<&Instance> {
        self.instance.as_ref().context("Select an instance first")
    }
    fn root(&self) -> Result<Root> {
        self.selected()?.root()
    }
    fn id(&self) -> String {
        self.instance
            .as_ref()
            .map(|i| i.id.clone())
            .unwrap_or_default()
    }
    fn kind(&self) -> Option<Kind> {
        self.instance.as_ref().map(|i| i.kind)
    }
    fn log(&mut self, text: String, error: bool) {
        use crate::diagnostics::Level;
        self.record(&text, if error { Level::Error } else { Level::Info });
    }
    fn record(&mut self, text: &str, level: crate::diagnostics::Level) {
        self.record_details(text, level, Default::default());
    }
    fn record_details(
        &mut self,
        text: &str,
        level: crate::diagnostics::Level,
        details: crate::diagnostics::Details,
    ) {
        let (category, instance) = match self.page {
            Page::Home | Page::Choose => ("Application", ""),
            Page::Method | Page::Custom => ("Server setup", self.setup.name.as_str()),
            Page::ClientSetup => ("Join", self.setup.name.as_str()),
            Page::Standalone => ("Minecraft profile", self.setup.name.as_str()),
            Page::PackSetup | Page::PersonalPack => ("Modpack setup", self.setup.name.as_str()),
            page => {
                let category = match page {
                    Page::Dashboard => "Server",
                    Page::Players => "Players",
                    Page::Mods => "Mods",
                    Page::Modpack => "Modpack",
                    Page::Backups => "Backups",
                    Page::Settings => "Settings",
                    Page::Play => "Play",
                    Page::Screenshots => "Screenshots",
                    _ => "Application",
                };
                (
                    category,
                    self.instance.as_ref().map_or("", |item| item.name.as_str()),
                )
            }
        };
        let instance = instance.to_owned();
        self.record_for(text, level, category, &instance, details);
    }
    fn record_for(
        &mut self,
        text: &str,
        level: crate::diagnostics::Level,
        category: &str,
        instance: &str,
        details: crate::diagnostics::Details,
    ) {
        if let Err(error) = self
            .logs
            .record_details(text, level, category, instance, details)
        {
            eprintln!("Diagnostic log unavailable: {error}");
        }
        self.refresh_logger();
    }
    fn notify(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.log(text.clone(), false);
        self.enqueue_notice(text, None);
    }
    fn record_error(&mut self, err: &anyhow::Error) -> (String, u64) {
        self.record_task_error(err, None)
    }
    fn record_task_error(&mut self, err: &anyhow::Error, task: Option<&Task>) -> (String, u64) {
        let text = format!("{err:#}");
        self.record_details(
            &text,
            crate::diagnostics::Level::Error,
            task.map(|t| t.report("failed", Some(err)))
                .unwrap_or_else(|| crate::diagnostics::Details::from_error(err)),
        );
        (
            crate::diagnostics::scrub(&err.to_string()),
            self.logs.latest_id(),
        )
    }
    fn error(&mut self, err: anyhow::Error) {
        self.task_error(err, None)
    }
    fn task_error(&mut self, err: anyhow::Error, task: Option<&Task>) {
        if err.is::<crate::management::DownloadsDisabled>() {
            self.update_download_access(false);
        }
        let (message, id) = self.record_task_error(&err, task);
        if task.is_some_and(|t| {
            self.show_import_error(&t.label, &message)
                || self.show_launch_failure(&t.label, &message, id)
                || self.content.review_error(&t.label, &message)
        }) {
            return;
        }
        self.enqueue_notice(message, Some(id));
    }
    fn handle(&mut self, result: Result<()>) {
        if let Err(e) = result {
            self.error(e);
        }
    }
    fn confirm(
        &mut self,
        kind: Confirmation,
        title: &str,
        body: impl Into<String>,
        button: &str,
        action: impl FnOnce(&mut Self) -> Result<()> + Send + 'static,
    ) {
        self.confirm = Some(Confirm {
            kind,
            title: title.into(),
            body: body.into(),
            button: button.into(),
            focus_before: None,
            opened: false,
            action: ConfirmAction::Plain(Box::new(action)),
        });
    }
    fn confirm_with_option(
        &mut self,
        title: &str,
        body: String,
        button: &str,
        label: &'static str,
        action: impl FnOnce(&mut Self, bool) -> Result<()> + Send + 'static,
    ) {
        self.confirm = Some(Confirm {
            kind: Confirmation::Standard,
            title: title.to_owned(),
            body,
            button: button.to_owned(),
            focus_before: None,
            opened: false,
            action: ConfirmAction::WithOption {
                label,
                checked: true,
                checked_button: None,
                apply: Box::new(action),
            },
        });
    }
    fn run<T, F, D>(&mut self, label: &str, work: F, done: D)
    where
        T: Send + 'static,
        F: FnOnce(Hub, Job) -> Result<T> + Send + 'static,
        D: FnOnce(&mut Self, T) -> Result<()> + Send + 'static,
    {
        if self.quit {
            return;
        }
        if self.task.is_some() {
            self.notify("Wait for the current operation to finish.");
            return;
        }
        self.friend.stop_poll();
        self.downloads.next_operation();
        let job = Job::observed();
        let (tx, epoch, ctx, hub) = (
            self.sender.clone(),
            self.epoch,
            self.repaint.clone(),
            self.hub.for_job(&job),
        );
        self.task = Some(Task {
            label: label.into(),
            job: job.clone(),
            started: Instant::now(),
        });
        self.clear_notices();
        self.log(label.into(), false);
        let target = recovery::Checked::current(self).cloned();
        std::thread::spawn(move || {
            let started = Instant::now();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let value = work(hub, job.clone())?;
                let checked = recovery::Checked::inspect(target, &job);
                Ok(Box::new(move |app: &mut Self| {
                    done(app, value)?;
                    Ok(checked)
                }) as Callback<recovery::Checked>)
            }))
            .unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "A background operation stopped unexpectedly"
                ))
            });
            job.finished_work(started, Instant::now());
            let _ = tx.send(Event::Completed(epoch, job, result));
            ctx.request_repaint();
        });
    }
    fn report_exits(&mut self) {
        for (instance, snapshot) in self.hub.failed_exits() {
            let (category, what) = match instance.kind {
                Kind::Server => ("Server", "Server"),
                Kind::Client => ("Play", "Minecraft"),
            };
            let code = snapshot
                .exit
                .map(|n| format!(" (exit code {n})"))
                .unwrap_or_default();
            let message = if snapshot.shutdown_failed {
                crate::process::STOP_ERROR.to_owned()
            } else if let Some(failure) = &snapshot.server_failure {
                failure.summary()
            } else {
                format!("{what} closed unexpectedly{code}.")
            };
            self.record_for(
                &message,
                crate::diagnostics::Level::Error,
                category,
                &instance.name,
                Default::default(),
            );
            if snapshot.shutdown_failed && self.quit {
                self.closing_failures.push(instance);
            } else if !self.quit
                && (snapshot.shutdown_failed || snapshot.server_failure.is_some())
                && (self.id() != instance.id || self.page != Page::Dashboard)
            {
                self.enqueue_notice(
                    format!("{} · {message}", instance.name),
                    Some(self.logs.latest_id()),
                );
            }
        }
    }
    fn dispatch(&mut self) {
        self.report_exits();
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                // Retire only this worker. A view change can leave a cancelled
                // archive review winding down or a newer lookup in progress.
                Event::Completed(epoch, job, result)
                    if self
                        .task
                        .as_ref()
                        .is_some_and(|task| task.job.same_operation(&job)) =>
                {
                    let matching = self.matching_task().is_some();
                    let pairing = self.pairing_operation();
                    let version = self.version_task();
                    let custom = self.finish_installation_log();
                    if epoch == self.epoch {
                        self.update_registration_log();
                    }
                    let operation = self.finish_operation(result.as_ref().err());
                    let cancelled = self.task.as_ref().is_some_and(|t| t.job.check().is_err());
                    // A read may have completed immediately before the user left
                    // the selection. Never attach that result to a different view.
                    let abandoned = cancelled
                        && (self.showing_preparation()
                            || self.inspecting_companion()
                            || self.signing_in()
                            || self.checking_login());
                    let finished = self.task.take();
                    self.friend.browser = None;
                    if epoch == self.epoch
                        && !self.quit
                        && abandoned
                        && let Some(task) = &finished
                    {
                        self.log_completion(task, true);
                    }
                    if epoch == self.epoch && !self.quit && !abandoned {
                        let applied = result.and_then(|done| done(self));
                        let checked = applied.as_ref().is_ok_and(|scan| scan.covers(self));
                        let applied = applied.map(drop);
                        if (applied.is_ok() || cancelled)
                            && let Some(task) = &finished
                        {
                            self.log_completion(task, cancelled);
                        }
                        let handled = self.downloads.finish(applied.as_ref().err(), cancelled);
                        if handled && let Err(error) = &applied {
                            if cancelled {
                                self.log("Download cancelled".into(), false);
                            } else {
                                self.record_download_failure(error, finished.as_ref());
                            }
                        } else if custom
                            && self.epoch == epoch
                            && let Err(error) = &applied
                        {
                            if cancelled && error.root_cause().to_string() == "Operation cancelled"
                            {
                                self.setup_cancelled();
                            } else {
                                self.setup_failure(error);
                            }
                        } else if self.recovery.is_some()
                            && self.epoch == epoch
                            && let Err(error) = &applied
                        {
                            self.recovery_failure(error);
                        } else if let Some(updating) = version
                            && self.epoch == epoch
                            && let Err(error) = &applied
                        {
                            if cancelled && error.root_cause().to_string() == "Operation cancelled"
                            {
                                self.notify(if updating {
                                    "Server update cancelled"
                                } else {
                                    "Check cancelled"
                                });
                            } else {
                                self.version_failed(updating, error);
                            }
                        } else if pairing
                            && self.epoch == epoch
                            && let Err(error) = &applied
                        {
                            self.pairing_failure(error);
                        } else if matching
                            && self.epoch == epoch
                            && let Err(error) = &applied
                        {
                            self.matching_failed(error);
                        } else if let Some(operation) = operation
                            && self.epoch == epoch
                        {
                            self.show_operation_result(operation, applied);
                        } else if let Err(error) = applied
                            && !(cancelled
                                && error.root_cause().to_string() == "Operation cancelled")
                        {
                            self.task_error(error, finished.as_ref());
                        }
                        if !checked && !self.busy() {
                            self.check_interrupted();
                        }
                    }
                }
                Event::Peer(epoch, at, result) if epoch == self.epoch => {
                    self.peer_status(at, result)
                }
                Event::Browser(epoch, url)
                    if epoch == self.epoch
                        && self.signing_in()
                        && self.task.as_ref().is_some_and(|t| t.job.check().is_ok()) =>
                {
                    self.ctx.open_url(egui::OpenUrl::new_tab(url.clone()));
                    self.friend.browser = Some(url);
                }
                Event::Availability(id, rows) if !self.quit => {
                    let result = self.mod_availability(&id, &rows);
                    self.handle(result);
                }
                Event::MinecraftVersions(result) => self.catalog_arrived(result),
                Event::Release(result) => self.update_available(result, true),
                Event::FolderStatus(item, missing) => {
                    if self
                        .hub
                        .find(&item.id)
                        .is_ok_and(|i| i.game_path().ok() == item.game_path().ok())
                    {
                        let was_missing = self.folder_unavailable();
                        self.set_folder_status(&item, missing);
                        if was_missing
                            && !missing
                            && self.id() == item.id
                            && HOST_TABS
                                .iter()
                                .chain(CLIENT_TABS)
                                .any(|(p, _)| *p == self.page)
                        {
                            self.reload();
                        }
                    }
                }
                Event::FolderSize(id, result)
                    if self.preferences.measuring.as_ref() == Some(&id) =>
                {
                    self.preferences.measuring = None;
                    if id == self.id() {
                        match result {
                            Ok(size) => self.preferences.size = Some((id, size)),
                            Err(e) => self.record(&e.to_string(), crate::diagnostics::Level::Debug),
                        }
                    }
                }
                Event::BackupHistory(reader, result) => {
                    let result = self.finish_history(reader, result);
                    self.handle(result);
                }
                Event::AutomaticBackup(id, previous, saved) => {
                    let result = self.scheduled_backup(&id, previous, *saved);
                    self.handle(result);
                }
                Event::Background {
                    work,
                    instance,
                    result,
                } => {
                    self.background_notice(work, &instance, result);
                }
                _ => {}
            }
        }
    }
    fn reload(&mut self) {
        self.reload_with(None);
    }
    fn reload_with(&mut self, verified: Option<crate::management::Session>) {
        self.data_import = None;
        self.friend.stop_poll();
        self.epoch = self.epoch.wrapping_add(1);
        self.recovery = None;
        let worlds = self
            .profile
            .recover_client_move()
            .and_then(|()| self.profile.recover_world_move());
        self.hub.update(&self.profile.data.instances);
        self.missing_folders
            .retain(|id| self.profile.data.instances.iter().any(|i| i.id == *id));
        self.park_server_checks();
        self.instance = self.profile.data.selected().cloned();
        self.setup = Default::default();
        self.content = Default::default();
        self.searches = Default::default();
        self.downloads = Default::default();
        self.pack = Default::default();
        self.copies.stop_reading();
        self.copies = Default::default();
        self.server = Default::default();
        self.friend = Default::default();
        self.gallery.clear();
        self.sidebar = false;
        self.legacy_rows = None;
        self.host_tools = false;
        self.play_panel = PlayPanel::Home;
        self.profile_tab = ProfileTab::default();
        self.rename = None;
        self.drag = None;
        self.preferences.delete_files = false;
        self.page = match self.kind() {
            Some(Kind::Client) => Page::Play,
            Some(Kind::Server) => Page::Dashboard,
            None => Page::Home,
        };
        if let Err(error) = worlds {
            self.error(error);
            return;
        }
        self.refresh();
        self.restore_server_checks();
        self.restore_data_import();
        if self.kind() == Some(Kind::Client) && self.friend.paired() {
            self.friend.session = verified.filter(|s| s.client_id == self.id());
            self.reconnect();
        }
    }
    fn refresh(&mut self) {
        if self.instance.as_ref().is_some_and(|i| i.blocked) {
            return;
        }
        if let Some(item) = self.instance.clone() {
            self.set_folder_status(&item, item.folder_missing());
            if self.folder_unavailable() {
                return;
            }
        }
        self.check_interrupted();
        if self.recovery.is_some() {
            return;
        }
        if let Some(item) = self.instance.clone() {
            let result = match item.kind {
                Kind::Server => self.server.load(&item),
                Kind::Client => self.friend.load(&item, &self.hub, &self.profile.data),
            };
            self.handle(result);
        }
    }
    fn go(&mut self, page: Page) {
        if self.instance.as_ref().is_some_and(|i| i.blocked)
            && HOST_TABS
                .iter()
                .chain(CLIENT_TABS)
                .any(|(tab, _)| *tab == page)
        {
            return;
        }
        if self.recovery.is_some() {
            return;
        }
        if self.page == Page::Modpack && page != self.page && !self.pack.operation_active() {
            // The Svelte page discarded its review when unmounted. Keep
            // historical verification outside the current editor.
            self.pack = Default::default();
        }
        self.friend.stop_poll();
        if page != Page::Mods {
            self.stop_mod_check();
        }
        if page != Page::Backups {
            self.copies.stop_reading();
        }
        if page != Page::Screenshots {
            self.gallery.clear();
        }
        // A quick trip to the gallery or launch preferences does not invalidate
        // the file review. Edits and file actions update the in-memory state.
        // Packs/mods, a stale session and explicit Refresh still recheck it,
        // and launch itself checks live requirements independently.
        let recent_profile = matches!(self.page, Page::Settings | Page::Screenshots)
            && self.friend.recently_inspected();
        self.friend.returning_to_play =
            self.page == Page::Play && matches!(page, Page::Settings | Page::Screenshots);
        self.page = page;
        if page == Page::Settings {
            self.profile_tab = if self.kind() == Some(Kind::Client) {
                ProfileTab::Connection
            } else {
                ProfileTab::Overview
            };
        }
        self.preferences.delete_files = false;
        self.sidebar = false;
        self.host_tools = false;
        self.play_panel = PlayPanel::Home;
        self.clear_notices();
        match page {
            Page::Method => self.check_for_setups(),
            Page::ClientSetup => self.setup.focus_invite = true,
            Page::Backups => self.refresh_backups(),
            Page::Mods => self.refresh_content(),
            Page::Modpack => self.refresh_pack(),
            Page::Play if recent_profile => self.check_interrupted(),
            Page::Play => {
                self.refresh();
                if self.friend.paired() {
                    self.reconnect();
                }
            }
            Page::Settings if self.kind() == Some(Kind::Server) => {
                self.refresh();
                self.setup = Default::default();
                if !self.server.managed
                    && let Ok(root) = self.root()
                    && let Ok(rt) = crate::control::runtime(&root, &self.server.config)
                {
                    self.setup.use_runtime(&rt);
                }
                self.reset_server_versions();
            }
            Page::Dashboard | Page::Settings | Page::Players => self.refresh(),
            _ => {}
        }
    }
    fn select(&mut self, id: &str) -> Result<()> {
        ensure!(!self.busy(), "Finish or cancel the current task first");
        self.profile.edit(|d| d.select(id))?;
        self.reload();
        Ok(())
    }
    fn register_setup(&mut self, mut instance: Instance) -> Result<()> {
        self.setup.record_created_folder(&mut instance);
        self.setup.remember_import(&mut instance);
        self.register(instance)
    }
    fn register(&mut self, instance: Instance) -> Result<()> {
        self.profile.edit(move |d| d.register(instance))?;
        self.reload();
        Ok(())
    }
    fn open_setup(&mut self) {
        self.start_setup(Page::Choose);
    }
    fn start_setup(&mut self, page: Page) {
        self.data_import = None;
        self.recovery = None;
        self.setup = Default::default();
        self.pack = Default::default();
        self.go(page);
        if self.page == page {
            self.prepare_setup(page);
        }
    }
    fn stop_setup_lookup(&mut self) {
        if self.loading_versions()
            && let Some(task) = self.task.take()
        {
            task.job.cancel();
            self.epoch = self.epoch.wrapping_add(1);
            self.log_completion(&task, true);
        }
    }
    fn back_from_setup(&mut self) {
        self.stop_setup_lookup();
        if self.busy() {
            return;
        }
        if self.recovery.is_some() {
            self.leave_setup_recovery();
            return;
        }
        match self.page {
            Page::PackSetup | Page::PersonalPack => self.back_from_pack(),
            Page::Custom => self.start_setup(Page::Method),
            Page::Standalone | Page::ClientSetup | Page::Method => self.open_setup(),
            _ => self.cancel_setup(),
        }
    }
    fn cancel_setup(&mut self) {
        if !self.busy() {
            self.reload();
            self.clear_notices();
        }
    }
    pub fn draw(&mut self, ctx: &Context) {
        self.dispatch();
        self.poll_directory();
        if self.quit {
            self.closing(ctx);
            return;
        }
        self.panel_changes();
        if self.hidden {
            return;
        }
        self.offer_legacy_import(ctx);
        // Offscreen tests supply a single viewport. Draw the logger in the
        // active viewport, with the main window suspended behind it.
        if self.confirm.is_none()
            && !self.import_visible()
            && !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::L))
        {
            self.open_logger();
        }
        if self.worker.is_none() && self.logger_open() {
            self.show_logger(ctx);
            return;
        }
        if !self.folder_unavailable() && !self.import_visible() {
            self.poll_client();
            if self.worker.is_some() {
                self.poll_server_updates();
            }
        }
        self.interface(ctx);
        self.show_import(ctx);
        if !self.import_visible() {
            self.show_compatibility(ctx);
        }
        self.show_task(ctx);
        self.show_directory_wait(ctx);
        self.show_content_downloads(ctx);
        if !self.preferences.open
            && !self.import_visible()
            && self.confirm.is_none()
            && !self.downloads.visible()
            && !self.updates.popup
            && !self.sidebar
            && !self.notifications_open
        {
            self.availability.show(ctx);
        }
        self.preferences_ui(ctx);
        self.release_notifications(ctx);
        self.update_dialog(ctx);
        self.show_confirm(ctx);
        if self.running() {
            ctx.request_repaint_after(Duration::from_millis(500));
        } else if self.notice.is_some() || !self.earlier_notices.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}
mod background;
pub mod native;
mod navigation;

#[cfg(all(windows, feature = "distribution"))]
pub mod notifications;
