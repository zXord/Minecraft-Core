use super::*;
use crate::{
    backup, control, install, management,
    packs::{
        companion::{self, Descriptor},
        input::{Choice, FileTotals},
        operations::{Outcome, Purpose, Ticket},
        plan::{self, Action, Decision, Decisions, Review, ServerOptions},
        remote::{self, Github, Identity, Release, Selected, Source},
        state::{self, Installed, Verification},
    },
    profile::Server,
    runtime::Runtime,
    transaction,
};
use market::{Picker, Route};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};
mod catalog_ui;
mod conflicts;
pub(super) mod coverage;
mod file_list;
mod github;
mod guided;
mod lifecycle;
mod matching;
mod memory;
mod observations;
mod pairing;
mod personal;
mod preparation;
mod progress;
mod recovery_panel;
mod sources;
pub(super) use observations::Observations;

/// Host and guest use the same caption. An older host may only send
/// the repository and version. The label never influences a pairing.
pub(super) fn pack_label(title: &Value, repo: &Value, version: &Value) -> Option<String> {
    fn field(value: &Value) -> Option<&str> {
        value.as_str().map(str::trim).filter(|s| {
            !s.is_empty()
                && s.len() <= 512
                && !s.contains(char::is_control)
                && !s.contains(['/', '\\'])
        })
    }
    let version = field(version)?;
    let name = field(title)
        .filter(|s| *s != version)
        .or_else(|| field(repo))
        .unwrap_or("Modpack");
    let full = name.strip_suffix(version).is_some_and(|prefix| {
        prefix.is_empty() || prefix.ends_with([' ', '-', '_']) || prefix.ends_with(" v")
    });
    Some(if full {
        name.to_owned()
    } else {
        format!("{name} {version}")
    })
}

#[derive(Default)]
pub(super) struct Packs {
    pub choosing: bool,
    pub open_notifications: bool,
    operation: Option<progress::Operation>,
    memory: Option<memory::Choice>,
    client_issue: Option<String>,
    expanded_sections: std::collections::BTreeSet<String>,
    additions_summary: String,
    show_changes: bool,
    files_only: bool,
    tab: usize,
    sourcing: bool,
    rollback: bool,
    selected_point: Option<String>,
    history_limit: usize,
    restore: Option<guided::Restore>,
    inactive: Option<Value>,

    selected: Option<Arc<Selected>>,
    pub(super) personal: Option<Arc<crate::packs::personal::Personal>>,
    switching: Option<personal::Switch>,
    draft: Option<Box<setup::Wizard>>,
    current: Option<Arc<Installed>>,
    mode: usize,
    github: github::History,
    change: Option<Action>,
    pub picker: Picker,
    url: String,
    releases: Vec<Release>,
    page: usize,
    include_prerelease: bool,
    versions: bool,
    requested_version: Option<String>,
    repair: bool,
    choices: Vec<String>,
    totals: Option<FileTotals>,
    review: Option<Arc<Review>>,
    destination_changed: bool,
    target: Option<Instance>,
    decisions: Decisions,
    allow_world: bool,
    eula: bool,
    needs_eula: bool,
    start_after: bool,
    test_before_update: bool,
    file_browser: conflicts::Browser,
    resolved: bool,
    acknowledge_digest: bool,
    acknowledge_downgrade: bool,
    paired: Option<Descriptor>,
    pairing: pairing::Pairing,
    checking: Option<Arc<observations::Summary>>,
    history: Vec<Value>,
    points: Vec<backup::Backup>,
    recovery: bool,
    error: Option<String>,
}
impl Packs {
    // The selection can span thousands of files. A repaint never needs
    // to walk the index again until the user picks a file or a new archive.
    fn totals(&mut self) -> Result<FileTotals> {
        if let Some(totals) = self.totals {
            return Ok(totals);
        }
        let pack = self
            .personal
            .as_ref()
            .map(|p| p.selected())
            .or(self.selected.as_deref())
            .context("Choose a pack")?;
        let totals = pack.bundle.totals(&self.choices)?;
        self.totals = Some(totals);
        Ok(totals)
    }
    fn select_files(&mut self, files: &[Choice], enabled: bool) {
        self.totals = None;
        if enabled {
            self.choices
                .extend(files.iter().map(|file| file.id.clone()));
        } else {
            let ids: std::collections::HashSet<_> = files.iter().map(|file| &file.id).collect();
            self.choices.retain(|id| !ids.contains(id));
        }
    }
    fn current(&self) -> Result<Arc<Installed>> {
        self.current.clone().context("No managed pack installed")
    }
    fn source(&self) -> Result<Source> {
        self.current()?.source.clone().context("No server source")
    }
    fn history_source(&self) -> Result<Source> {
        if let Some(change) = &self.switching {
            return change
                .source
                .clone()
                .context("Choose the original project.");
        }
        self.source()
    }
    fn load(&mut self, item: &Instance, profile: &Root) -> Result<()> {
        let root = item.root()?;
        self.recovery = transaction::needs_recovery(&root)?;
        self.current = None;
        self.inactive = None;
        self.paired = None;
        self.pairing = Default::default();
        self.error = None;
        if self.recovery {
            return Ok(());
        }
        self.current = state::read(&root, item.kind)?.map(Arc::new);
        if item.kind == Kind::Server {
            if self.current.is_none() && root.child(install::MANAGED)?.try_exists()? {
                let mut data: Value = crate::storage::read_json(&root.child(install::MANAGED)?)?;
                if data.get("lifecycleMode").is_none()
                    && let Some(id) = data["manifestId"].as_str()
                {
                    let manifest: Value =
                        crate::storage::read_json(&root.child(&state::manifest(id)?)?)?;
                    let n = manifest["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|v| {
                            v["managementPolicy"] == "replaceable-managed"
                                && matches!(v["origin"].as_str(), Some("pack" | "runtime"))
                        })
                        .count();
                    data["managedFileCount"] = n.into();
                    data["lifecycleMode"] = "detached".into();
                }
                self.inactive = Some(data);
            }
            self.history = state::history(&root)?;
            self.history_limit = 50;
            self.points = backup::lifecycle::available(&root, &mut self.history)?;
            if let Some(current) = &self.current {
                match current.advertised(profile, &item.id) {
                    Ok(snapshot) => self.paired = Some(snapshot),
                    Err(error) => self.pairing.failed(&error),
                }
            }
        }
        Ok(())
    }
}
fn with_stopped_instance(
    hub: &Hub,
    item: &Instance,
    new: bool,
    job: &crate::job::Job,
    work: impl FnOnce() -> Result<plan::Installation>,
) -> Result<(plan::Installation, Option<anyhow::Error>)> {
    job.check()?;
    if item.kind == Kind::Client {
        ensure!(
            !hub.active(&item.id),
            "Close Minecraft before changing the pack."
        );
    } else if !new {
        hub.stop_and_wait(&item.id, job)?;
    }
    let hosted = !new && item.kind == Kind::Server && hub.hosting(&item.id);
    if hosted {
        hub.stop_host(&item.id)?;
    }
    let result = work();
    // Reattach management before the validated process is handed to Hub.
    // A failure here must not discard a successful installation.
    let warning = if hosted {
        hub.start_host(&item.id)
            .context("Could not resume the management server")
            .err()
    } else {
        None
    };
    match (result, warning) {
        (Ok(value), warning) => Ok((value, warning)),
        (Err(error), Some(problem)) => Err(error.context(format!("{problem:#}"))),
        (Err(error), None) => Err(error),
    }
}

fn archive_dialog(side: Kind) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new();
    match side {
        Kind::Server => dialog.add_filter("Modpacks", &["mrpack", "zip", "rar", "001"]),
        Kind::Client => dialog.add_filter("Modrinth or MultiMC", &["mrpack", "zip"]),
    }
    .pick_file()
}
impl Desktop {
    pub(super) fn refresh_pack(&mut self) {
        let Some(item) = self.instance.clone() else {
            return;
        };
        if item.kind == Kind::Server
            && let Ok(root) = item.root()
        {
            self.setup.accept = install::eula_accepted(&root).unwrap_or(false);
            self.verifications.reopen(&self.profile.root, &item);
        }
        if let Err(e) = self.pack.load(&item, &self.profile.root) {
            self.pack.error = Some(format!("{e:#}"));
        }
        self.pack.checking = None;
    }
    fn pack_side(&self) -> Kind {
        if self.page == Page::PersonalPack {
            Kind::Client
        } else {
            Kind::Server
        }
    }
    fn open_archive(&mut self, path: PathBuf) {
        let side = self.pack_side();
        self.pack.choosing = false;
        self.run(
            "Inspecting archive",
            move |hub, job| {
                remote::local_for(&path, side, &job)?.with_server_options(&hub.web, None, &job)
            },
            |app, selected| app.choose_pack(selected, false),
        );
    }
    fn choose_pack(&mut self, selected: Selected, repair: bool) -> Result<()> {
        if self.page == Page::PersonalPack {
            return self.choose_personal(selected);
        }
        if self.page == Page::PackSetup && self.setup.folder.is_none() {
            self.suggest_destination(Kind::Server, &selected.source.title);
            let mut defaults = Server {
                max_ram: self.server.config.max_ram.clamp(1, 64),
                ..Default::default()
            };
            self.suggest_ports(&mut defaults);
            self.setup.config = defaults;
            self.setup.loader.clear();
            self.setup.mc.clear();
            self.setup.version.clear();
        }
        if let Some(rt) = &selected.bundle.runtime {
            self.setup.use_runtime(rt);
        } else if repair {
            self.setup.use_runtime(&self.pack.current()?.runtime);
        } else {
            self.setup.loader.clear();
            self.setup.mc.clear();
            self.setup.version.clear();
        }
        self.pack.repair = repair;
        self.pack.destination_changed = false;
        self.pack.acknowledge_digest = false;
        self.pack.acknowledge_downgrade = false;
        self.pack.allow_world = false;
        self.pack.resolved = false;
        self.pack.target = None;
        self.pack.eula = false;
        if selected.bundle.side == Kind::Server && self.page != Page::PackSetup {
            self.pack.sourcing = true;
        }
        let optional = &selected.bundle.optional;
        self.pack.choices = self
            .pack
            .current
            .as_ref()
            .map(|pack| {
                pack.optional
                    .iter()
                    .filter(|id| optional.iter().any(|t| &&t.id == id))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        self.pack
            .choices
            .extend(selected.bundle.server_advice.recommended());
        self.pack.expanded_sections.clear();
        self.pack.memory = None;
        self.pack.totals = None;
        self.pack.selected = Some(Arc::new(selected));
        self.pack.checking = None;
        self.pack.review = None;
        Ok(())
    }
    fn pack_sources(&mut self, ui: &mut Ui) -> Result<()> {
        let side = self.pack_side();
        if self.pack.picker.filter.kind != "modpack" {
            self.pack.picker = Picker::modpacks(side);
        }
        match self.pack.mode {
            0 => {
                if let Some(status) = self.preparation() {
                    status.render(ui);
                }
                if let Some(release) = self.pack_browser(ui)? {
                    self.run(
                        "Reading Modrinth pack",
                        move |hub, job| remote::modrinth(&hub.web, &release, side, &job),
                        |app, data| app.choose_pack(data, false),
                    );
                }
            }
            1 => self.github_ui(ui)?,
            _ => {
                if let Some(status) = self.preparation() {
                    status.render(ui);
                } else if !self.busy() {
                    self.pack.choosing = false;
                }
            }
        }
        Ok(())
    }

    fn begin_review(&mut self, target: Instance, review: Review) -> Result<()> {
        ensure!(target.root()? == *review.root(), "Instance folder changed");
        self.pack.needs_eula = review.kind == Kind::Server
            && !matches!(
                review.action,
                Action::FilesOnly | Action::Detach | Action::Uninstall
            )
            && !install::eula_accepted(review.root())?;
        self.pack.destination_changed = false;
        self.pack.decisions = review.recommended_choices();
        self.pack.resolved = conflicts::answered(&review, &self.pack.decisions);
        self.pack.test_before_update = false;
        self.pack.file_browser = conflicts::Browser::new(&self.pack.decisions);
        self.pack.eula = false;
        self.pack.start_after = self.page == Page::PackSetup
            && review.action != Action::FilesOnly
            && !self.setup.import_after;
        self.pack.expanded_sections.clear();
        self.pack.show_changes = review.action == Action::Uninstall;
        self.pack.client_issue = None;
        self.pack.additions_summary = if review.kind == Kind::Client {
            file_list::additions_summary(&review.changes.additions)
        } else {
            String::new()
        };
        self.pack.review = Some(Arc::new(review));
        self.pack.allow_world = false;
        self.pack.target = Some(target);
        Ok(())
    }
    fn client_descriptor(&self) -> Result<Descriptor> {
        management::required_runtime(&self.friend.info)?;
        let descriptor: Descriptor =
            serde_json::from_value(self.friend.info["clientModpack"].clone())?;
        descriptor.validate()?;
        Ok(descriptor)
    }
    fn review_pack(&mut self) -> Result<()> {
        let new = self.page == Page::PackSetup;
        let instance = if new {
            self.setup.folder_instance(Kind::Server)?
        } else {
            self.selected()?.clone()
        };
        let root = instance.root()?;
        plan::check_layout(&instance, &self.hub.instances())?;
        let choices = self.pack.choices.clone();
        if instance.kind == Kind::Client {
            let descriptor = self.client_descriptor()?;
            let session = self.friend.host()?;
            let pack = self.pack.selected.clone().context("Choose a client pack")?;
            let count = self.pack.totals()?.mods;
            self.run(
                "Reviewing client pack",
                move |hub, job| {
                    let live = session.info_with(&job)?;
                    management::required_runtime(&live)?;
                    ensure!(
                        serde_json::to_value(&descriptor)? == live["clientModpack"],
                        "The host changed the required pack. Refresh first."
                    );
                    let review =
                        Review::client(&root, pack, &descriptor, &choices, &hub.web, &job)?;
                    let memory = if review.action == Action::Install {
                        memory::Choice::for_pack(count, &root)?
                    } else {
                        None
                    };
                    Ok((instance, review, memory))
                },
                |app, (instance, review, mut memory)| {
                    if let (Some(next), Some(old)) = (&mut memory, &app.pack.memory) {
                        next.carry_edit(old);
                    }
                    app.begin_review(instance, review)?;
                    app.pack.memory = memory;
                    Ok(())
                },
            );
        } else {
            if self.pack.files_only {
                let selected = self
                    .pack
                    .selected
                    .clone()
                    .context("Choose a server archive")?;
                self.run(
                    "Reviewing server files",
                    move |hub, job| {
                        let review = Review::files_only(&root, &selected, &hub.web, &job)?;
                        Ok((instance, review))
                    },
                    |app, (instance, review)| app.begin_review(instance, review),
                );
                return Ok(());
            }
            let config = if new {
                self.setup.config.clone()
            } else {
                Server::load(&root)?
            };
            control::check_ports(
                &self.hub.instances(),
                &instance.id,
                &config,
                (!new).then_some(&config),
            )?;
            let runtime = self.setup.runtime()?;
            let expected = if !self.pack.repair
                && let Some(current) = &self.pack.current
            {
                Some((
                    current.fingerprint()?,
                    self.pack.change.unwrap_or(Action::Switch),
                ))
            } else {
                None
            };
            let remember = if self.pack.github.remember && !self.pack.repair {
                self.pack.github.release.clone()
            } else {
                None
            };
            let options = ServerOptions {
                config,
                runtime,
                choices,
                accept: false,
                repair: self.pack.repair,
            };
            let selected = self.pack.selected.clone().context("Choose a server pack")?;
            self.run(
                "Reviewing server pack",
                move |hub, job| {
                    let mut review = Review::server(&root, &*selected, options, &hub.web, &job)?;
                    if let Some((fingerprint, action)) = expected {
                        review.select_change(&fingerprint, action)?;
                    }
                    if let Some(release) = remember {
                        review.remember_asset(&release, &selected)?;
                    }
                    Ok((instance, review))
                },
                |app, (instance, review)| app.begin_review(instance, review),
            );
        }
        Ok(())
    }
    pub(in crate::desktop) fn review_removal(&mut self, uninstall: bool) -> Result<()> {
        let instance = self.selected()?.clone();
        plan::check_layout(&instance, &self.hub.instances())?;
        self.run(
            "Reviewing installed files",
            move |_, job| {
                let review = Review::remove(&instance.root()?, instance.kind, uninstall, &job)?;
                Ok((instance, review))
            },
            |app, (instance, review)| app.begin_review(instance, review),
        );
        Ok(())
    }
    fn apply_pack(&mut self) -> Result<()> {
        let plan = self
            .pack
            .review
            .clone()
            .context("Review the changes first")?;
        let target = self.pack.target.clone().context("Missing instance")?;
        let new = self.page == Page::PackSetup;
        if new && (self.pack.destination_changed || !self.current_destination(&target, &plan)) {
            self.pack.destination_changed = true;
            return Ok(());
        }
        let choices = self.pack.decisions.clone();
        let memory = if plan.kind == Kind::Client && plan.action == Action::Install {
            self.pack.memory.as_ref().and_then(memory::Choice::change)
        } else {
            None
        };
        let import_before_start = new && self.setup.import_after && plan.action == Action::Install;
        let options = plan::Start {
            new_server: new,
            test_before_update: !new && plan.kind == Kind::Server && self.pack.test_before_update,
            // Existing acceptance belongs to the folder. Never convert it to
            // fresh consent, even if the file disappears before execution.
            accept: self.pack.needs_eula && self.pack.eula,
            running: self.pack.start_after && !import_before_start,
            import_before_start,
            allow_world: self.pack.allow_world,
        };
        if plan.kind == Kind::Server && !matches!(plan.action, Action::Detach | Action::Uninstall) {
            if let Some(selected) = &self.pack.selected {
                ensure!(
                    !self.needs_digest_ack(selected) || self.pack.acknowledge_digest,
                    "Review the missing provider digest"
                );
            }
            if plan.action != Action::FilesOnly && !options.accept {
                self.pack.needs_eula = !install::eula_accepted(plan.root())?;
                ensure!(!self.pack.needs_eula, "Accept the Minecraft EULA first");
            }
            ensure!(
                plan.action != Action::Downgrade || self.pack.acknowledge_downgrade,
                "Confirm the downgrade before installing"
            );
        }
        if new {
            let mut profile = self.profile.data.clone();
            profile.register(target.clone())?;
            profile.validate()?;
        }
        let session = if plan.kind == Kind::Client
            && matches!(
                plan.action,
                Action::Install | Action::Update | Action::Repair | Action::Detach
            ) {
            Some(self.friend.host()?)
        } else {
            None
        };
        let ticket = if plan.kind == Kind::Server {
            Some(self.begin_operation(
                &target,
                if !new
                    && matches!(
                        plan.action,
                        Action::FilesOnly | Action::Detach | Action::Uninstall
                    )
                {
                    Purpose::Files
                } else if !new {
                    Purpose::Change
                } else if plan.action == Action::FilesOnly {
                    Purpose::Import
                } else {
                    Purpose::Setup
                },
            )?)
        } else {
            None
        };
        if plan.kind == Kind::Client {
            self.pack.review = None;
            self.pack.decisions.clear();
            self.pack.client_issue = None;
            self.friend.verified = false;
        }
        self.run(
            "Applying pack changes",
            move |hub, job| {
                plan::check_layout(&target, &hub.instances())?;
                ensure!(
                    target.root()? == *plan.root(),
                    "Instance folder changed after review"
                );
                if !new && (hub.active(&target.id) || hub.hosting(&target.id)) {
                    // Avoid interrupting a live instance for an invalid review.
                    plan.verify_for(options, &job)?;
                }
                plan.validate_choices(&choices)?;
                if !new {
                    ensure!(
                        hub.find(&target.id)?.path == target.path,
                        "Instance moved after review"
                    );
                }
                if let Some(host) = session {
                    let data = host.info_with(&job)?;
                    let runtime = management::required_runtime(&data)?;
                    if plan.action == Action::Detach {
                        ensure!(
                            data["clientModpack"].is_null(),
                            "The host offers a pack again. Refresh before changing your files."
                        );
                    } else {
                        ensure!(
                            Some(&runtime) == plan.runtime()
                                && serde_json::to_value(plan.descriptor())?
                                    == data["clientModpack"],
                            "Client requirement changed. Refresh and review again."
                        );
                    }
                }
                let (installed, warning) = with_stopped_instance(&hub, &target, new, &job, || {
                    if let Some(record) = ticket.filter(|_| new) {
                        plan.install_new(&hub.web, &choices, options, &record, &job)
                    } else if let Some((gb, stamp)) = memory {
                        plan.install_client(&hub.web, &choices, gb, stamp.as_deref(), &job)
                    } else {
                        plan.install(&hub.web, &choices, options, &job)
                    }
                })?;
                Ok((target, installed, warning))
            },
            move |app, (item, mut installed, warning)| {
                app.pack = Default::default();
                if new {
                    app.register_setup(item.clone())?;
                }
                if installed.process().is_some() {
                    app.hub.adopt_validated(&item.id, &mut installed)?;
                }
                if !new {
                    app.refresh();
                    app.refresh_pack();
                    if item.kind == Kind::Client && app.friend.paired() {
                        app.reconnect();
                    }
                }
                if let Some(problem) = warning {
                    app.error(problem);
                } else if let Some(backup) = installed.backup.take() {
                    app.notify(format!(
                        "Pack changes applied. Restore point: {}",
                        backup.name
                    ));
                } else {
                    app.notify("Pack changes applied.");
                }
                Ok(())
            },
        );
        Ok(())
    }
    fn verify_pack(&mut self) -> Result<()> {
        let item = self.selected()?.clone();
        self.pack.checking = None;
        self.begin_operation(&item, Purpose::Verify)?;
        self.run(
            "Verifying files",
            move |_, job| state::verify(&item.root()?, item.kind, &job),
            |app, report| {
                app.pack.checking = Some(Arc::new(observations::Summary::from_report(&report)));
                Ok(())
            },
        );
        Ok(())
    }
    fn repair_pack(&mut self) -> Result<()> {
        let source = self.pack.source()?;
        let file = if matches!(source.identity, Identity::Local { .. }) {
            let Some(path) = archive_dialog(Kind::Server) else {
                return Ok(());
            };
            Some(path)
        } else {
            None
        };
        let root = self.root()?;
        let expected = self.pack.current()?.fingerprint()?;
        self.run(
            "Loading original release",
            move |hub, job| {
                ensure!(
                    state::read(&root, Kind::Server)?
                        .context("No installed pack")?
                        .fingerprint()?
                        == expected,
                    "The pack changed. Refresh before repairing."
                );
                plan::repair_selection(&root, &hub.web, file.as_deref(), &job)
            },
            |app, data| app.choose_pack(data, true),
        );
        Ok(())
    }
    fn available_versions(&mut self) -> Result<()> {
        let source = self.pack.history_source()?;
        self.pack.github = Default::default();
        self.pack.change = None;
        self.pack.releases.clear();
        self.pack.page = 0;
        self.pack.versions = true;
        self.pack.sourcing = true;
        self.pack.choosing = true;
        self.pack.tab = 1;
        match source.identity {
            Identity::Github {
                github_owner,
                github_repo,
                ..
            } => {
                self.pack.url = format!("https://github.com/{github_owner}/{github_repo}");
                self.pack.mode = 1;
                self.load_releases(1)?;
            }
            Identity::Modrinth { project_id, .. } => {
                self.pack.mode = 0;
                self.pack.picker = if self.page == Page::PersonalPack {
                    Picker::modpacks(Kind::Client)
                } else {
                    Picker::new("modpack")
                };
                self.market_versions(
                    Route::Pack,
                    crate::catalog::Hit {
                        title: source.title,
                        project_id,
                        ..Default::default()
                    },
                );
            }
            Identity::Local { .. } => {
                self.pack.mode = 2;
                self.pack.choosing = false;
            }
        }
        Ok(())
    }
    pub(super) fn match_pack(&mut self) -> Result<()> {
        let descriptor = self.client_descriptor()?;
        let session = self.friend.host()?;
        let from_server = self.friend.source() == control::Source::Server;
        self.discard_client_review();
        self.run(
            "Loading matching client pack",
            move |hub, job| {
                let latest = session.info_with(&job)?;
                management::required_runtime(&latest)?;
                ensure!(
                    serde_json::to_value(&descriptor)? == latest["clientModpack"],
                    "The host changed the matching pack. Refresh first."
                );
                if from_server {
                    session.download_pack(&descriptor, &latest, &hub.web, &job)
                } else {
                    descriptor.resolve(&hub.web, &job)
                }
            },
            |app, data| {
                app.choose_pack(data, false)?;
                app.review_pack()
            },
        );
        Ok(())
    }

    pub(super) fn pack_ui(&mut self, ui: &mut Ui) -> Result<()> {
        if self.page == Page::PersonalPack && self.pack.personal.is_some() {
            self.personal_review(ui)
        } else if matches!(self.page, Page::PackSetup | Page::PersonalPack) {
            self.setup_source(ui)
        } else {
            self.pack_lifecycle(ui)
        }
    }
}

impl Packs {
    pub fn picking_source(&self) -> bool {
        !self.choosing
            && self.operation.is_none()
            && self.selected.is_none()
            && self.personal.is_none()
            && self.review.is_none()
    }
    #[cfg(test)]
    pub(super) fn selected_digest(&self) -> Option<&str> {
        self.selected.as_ref().map(|s| s.bundle.sha256.as_str())
    }
    #[cfg(test)]
    pub(super) fn selected_options(&self) -> &[String] {
        &self.choices
    }
}
mod releases;
