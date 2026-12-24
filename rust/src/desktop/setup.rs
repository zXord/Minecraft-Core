use super::*;
use crate::{
    control, install,
    management::{Invite, Session},
    profile::Server,
    runtime::Runtime,
};
use std::path::PathBuf;
mod connection;
mod destination;
mod installation;
mod previous;
mod screens;
mod versions;
struct Pairing {
    invite: Invite,
    name: String,
    folder: PathBuf,
}
impl Pairing {
    fn matches(&self, wizard: &Wizard) -> bool {
        wizard.destination().as_ref().ok() == Some(&self.folder)
            && wizard.name.trim() == self.name
            && Invite::parse(&wizard.invite).is_ok_and(|invite| invite == self.invite)
    }
}

pub(super) struct Wizard {
    pub(super) focus_invite: bool,
    focus_name: bool,
    has_history: bool,
    show_previous: bool,
    previous: Option<Vec<previous::Entry>>,
    previous_visible: usize,
    unconfirmed: Option<crate::packs::operations::Ticket>,
    discovery_failed: bool,
    pub(super) recovering: Option<crate::packs::operations::Ticket>,
    pub folder: Option<PathBuf>,
    parent: Option<PathBuf>,
    pub(super) custom_parent: Option<PathBuf>,
    prepared: Option<destination::Prepared>,
    pub name: String,
    pub config: Server,
    pub accept: bool,
    pub existing: bool,
    pub mc: String,
    pub loader: String,
    pub version: String,
    pub releases: Vec<String>,
    pub loaders: Vec<String>,
    pub(super) mod_support_from: Option<Page>,
    pub invite: String,
    pub(super) player: Option<crate::auth::Account>,
    suggested_player: Option<(String, String)>,
    paired: Option<Pairing>,
    connection_log: Vec<String>,
    connection_details: bool,
    connection_error: Option<String>,
    client_stamp: Option<String>,
    invitation_edited: bool,
    pub snapshots: bool,
    installation: installation::Installation,
}
impl Default for Wizard {
    fn default() -> Self {
        Self {
            focus_invite: false,
            focus_name: false,
            has_history: false,
            show_previous: false,
            previous: None,
            previous_visible: 50,
            unconfirmed: None,
            discovery_failed: false,
            recovering: None,
            folder: None,
            parent: None,
            custom_parent: None,
            prepared: None,
            name: String::new(),
            config: Default::default(),
            accept: false,
            existing: false,
            mc: String::new(),
            loader: "vanilla".into(),
            version: String::new(),
            releases: vec![],
            loaders: vec![],
            mod_support_from: None,
            invite: String::new(),
            player: None,
            suggested_player: None,
            paired: None,
            connection_log: vec![],
            connection_details: false,
            connection_error: None,
            client_stamp: None,
            invitation_edited: false,
            snapshots: false,
            installation: Default::default(),
        }
    }
}
impl Wizard {
    pub fn use_runtime(&mut self, rt: &Runtime) {
        self.mc = rt.minecraft_version.clone();
        self.loader = rt.loader_family.clone();
        self.version = rt.loader_version.clone();
    }
    pub fn runtime(&self) -> Result<Runtime> {
        Runtime::new(
            self.mc.trim(),
            &self.loader,
            if self.loader == "vanilla" {
                ""
            } else {
                self.version.trim()
            },
        )
    }
    pub fn folder_instance(&self, kind: Kind) -> Result<Instance> {
        Instance::new(
            kind,
            &self.name,
            self.folder.as_deref().context("Choose a folder first")?,
        )
    }
}

pub(super) fn eula(ui: &mut Ui, accept: &mut bool) {
    let r = row(ui, 28.);
    let label = "I accept the Minecraft EULA";
    let w = width(ui, label, regular(13.6)) + 21.;
    check(
        ui,
        at(r.left(), r.top(), w, r.height()),
        accept,
        label,
        true,
        13.6,
    );
    let link = hit(
        ui,
        at(r.left() + w + 10., r.top(), 72., r.height()),
        "Read EULA",
        true,
    );
    let text = left(
        ui,
        link.rect.left_center(),
        "Read EULA",
        regular(13.6),
        LIGHT,
    );
    if link.hovered() {
        rule(ui, text.left(), text.bottom(), text.width(), LIGHT);
    }
    if link.clicked() {
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab("https://www.minecraft.net/eula"));
    }
    focus(ui, &link);
}

impl Desktop {
    fn saved_player(&self) -> Option<(String, String)> {
        self.hub
            .instances()
            .into_iter()
            .filter(|i| i.kind == Kind::Client)
            .find_map(|i| {
                Some((
                    i.id.clone(),
                    crate::auth::Account::load(&self.hub.profile, &i.id)
                        .ok()??
                        .login
                        .name,
                ))
            })
    }
    pub(super) fn folder_selected(&mut self, path: PathBuf, kind: Kind) -> Result<()> {
        let root = Root::open(&path)?;
        self.profile.check_folder(&root, kind)?;
        ensure!(
            root != self.profile.root && !self.profile.root.path().starts_with(root.path()),
            "Choose a separate instance folder"
        );
        if let Some(item) = self
            .profile
            .data
            .instances
            .iter()
            .find(|i| i.kind == kind && i.path == root.path())
        {
            ensure!(
                self.page != Page::PackSetup,
                "Choose an empty destination folder"
            );
            if kind == Kind::Client {
                self.check_client_mode(item.is_standalone())?;
            }
            return self.select(&item.id.clone());
        }
        let name = root
            .path()
            .file_name()
            .context("Select a folder")?
            .to_string_lossy()
            .to_string();
        let mut wizard = Wizard {
            name,
            folder: Some(root.path().to_path_buf()),
            ..Default::default()
        };
        let from_method = kind == Kind::Server && self.page == Page::Method;
        if crate::transaction::needs_recovery(&root)? {
            if from_method {
                self.go(Page::Custom);
            }
            self.recovery = Some(recovery::Pending::new(root, Some(kind), None));
            self.setup = wizard;
            return Ok(());
        }
        if kind == Kind::Server {
            wizard.config = Server::load(&root)?;
            wizard.existing = (wizard.config.loader.is_some() && wizard.config.version.is_some())
                || crate::runtime::plain_jar(&root)?.is_some()
                || root.child(install::MANAGED)?.is_file();
            if self.page == Page::PackSetup {
                ensure!(
                    std::fs::read_dir(root.path())?.next().is_none(),
                    "Choose an empty destination folder"
                );
                wizard.config.max_ram = self.setup.config.max_ram;
                wizard.config.port = self.setup.config.port;
                wizard.config.management_port = self.setup.config.management_port;
                wizard.config.network_access = self.setup.config.network_access.clone();
                wizard.mc = self.setup.mc.clone();
                wizard.loader = self.setup.loader.clone();
                wizard.version = self.setup.version.clone();
            }
            wizard.accept = install::eula_accepted(&root)?;
            if !wizard.existing && self.page != Page::PackSetup {
                // Plain servers need no loader lookup. Fetch builds only after a modded loader is selected.
                wizard.loader = wizard
                    .config
                    .loader
                    .clone()
                    .unwrap_or_else(|| "vanilla".into());
                wizard.mc = wizard.config.version.clone().unwrap_or_default();
                wizard.version = wizard.config.loader_version.clone().unwrap_or_default();
                self.suggest_ports(&mut wizard.config);
            }
        } else {
            let cfg = control::Client::load(&root)?;
            self.check_client_mode(cfg.standalone_runtime.is_some())?;
            if cfg.standalone_runtime.is_some() {
                let label = cfg
                    .extra
                    .get("clientName")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(&wizard.name);
                let item = Instance::reopen_standalone(label, &root, &cfg)?;
                return self.register(item);
            }
            // A changed folder invalidates the test, not the link the player just pasted.
            wizard.invite.clone_from(&self.setup.invite);
            wizard.invitation_edited = self.setup.invitation_edited;
            wizard.focus_invite = wizard.invite.is_empty();
            wizard.player = self.setup.player.take();
            // Reuse only after an explicit choice, including on shared PCs.
            wizard.suggested_player = self.saved_player();
            wizard.client_stamp = cfg.stamp;
            if wizard.client_stamp.is_some() {
                let saved = cfg.extra;
                wizard.existing = saved
                    .get("serverIp")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
                    && saved.contains_key("serverPort")
                    && saved
                        .get("serverProtocol")
                        .is_some_and(serde_json::Value::is_string)
                    && saved
                        .get("inviteSecret")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty());
            }
        }
        if wizard.existing {
            return self.register(wizard.folder_instance(kind)?);
        }
        if from_method {
            self.go(Page::Custom);
        }
        wizard.parent = Some(self.default_parent(kind));
        self.setup = wizard;
        if kind == Kind::Server && self.page == Page::Custom {
            self.get_versions();
        }
        Ok(())
    }
    fn check_client_mode(&self, standalone: bool) -> Result<()> {
        ensure!(
            self.page != Page::Standalone || standalone,
            "Choose a Minecraft profile created in Play Minecraft. For a new profile, use Change to select its location."
        );
        ensure!(
            self.page != Page::ClientSetup || !standalone,
            "Open this profile from Play Minecraft. Use a separate folder for the invite."
        );
        Ok(())
    }
    pub(super) fn suggest_ports(&self, config: &mut Server) {
        let mut reserved = std::collections::HashSet::new();
        for other in &self.profile.data.instances {
            if other.kind == Kind::Server
                && let Ok(server) = other.root().and_then(|r| Server::load(&r))
            {
                reserved.insert(server.port);
                reserved.insert(server.management_port);
            }
        }
        for value in [&mut config.port, &mut config.management_port] {
            while reserved.contains(value) && *value < u16::MAX {
                *value += 1;
            }
            reserved.insert(*value);
        }
    }
    pub(super) fn choose_folder(&mut self, kind: Kind) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(match kind {
                Kind::Client => "Choose your Minecraft folder",
                Kind::Server if self.page == Page::PackSetup => {
                    "Choose an empty folder for this modpack"
                }
                Kind::Server => "Choose an empty folder or open an existing server",
            })
            .pick_folder()
        {
            self.stop_setup_lookup();
            let result = self.folder_selected(path, kind);
            self.handle(result);
        }
    }
    pub(super) fn get_versions(&mut self) {
        let snapshots = self.setup.snapshots;
        if !snapshots
            && let Some((stamp, list)) = &self.setup_versions
            && stamp.elapsed() < Duration::from_secs(600)
        {
            self.offer_versions(list.clone());
            return;
        }
        self.run(
            "Loading Minecraft versions",
            move |hub, _| install::versions(&hub.web, snapshots),
            move |app, list| {
                if snapshots != app.setup.snapshots {
                    return Ok(());
                }
                if !snapshots && !list.is_empty() {
                    app.setup_versions = Some((Instant::now(), list.clone()));
                }
                app.offer_versions(list);
                Ok(())
            },
        );
    }
    fn offer_versions(&mut self, list: Vec<String>) {
        self.setup.releases = list;
        if self.setup.mc.is_empty() {
            self.setup.mc = self.setup.releases.first().cloned().unwrap_or_default();
        } else if !self.setup.releases.contains(&self.setup.mc) {
            self.setup.releases.insert(0, self.setup.mc.clone());
        }
        self.get_loaders();
    }
    pub(super) fn get_loaders(&mut self) {
        let (mc, loader) = (self.setup.mc.clone(), self.setup.loader.clone());
        self.setup.loaders.clear();
        self.setup.version.clear();
        if mc.is_empty() || loader == "vanilla" {
            return;
        }
        self.run(
            "Loading mod loaders",
            move |hub, _| {
                let list = install::loaders(&hub.web, &loader, &mc)?;
                Ok((mc, loader, list))
            },
            |app, (mc, loader, list)| {
                if app.setup.mc != mc || app.setup.loader != loader {
                    return Ok(());
                }
                app.setup.loaders = list;
                if app.setup.mod_support_from.is_some() {
                    app.setup.version = app.setup.loaders.first().cloned().unwrap_or_default();
                }
                if app.setup.loaders.is_empty() {
                    app.notify("No builds are available for this Minecraft version.");
                }
                Ok(())
            },
        );
    }

    fn custom_install(&mut self) -> Result<()> {
        let config = self.setup.config.clone();
        let rt = self.setup.runtime()?;
        let accept = self.setup.accept;
        ensure!(accept, "Accept the Minecraft EULA first.");
        control::check_ports(&self.hub.instances(), "", &config, None)?;
        self.ensure_destination(Kind::Server)?;
        let instance = self.setup.folder_instance(Kind::Server)?;
        self.setup.installation.start();
        self.run(
            "Installing server",
            move |hub, job| {
                let root = instance.root()?;
                install::install_server(&root, &hub.web, &config, &rt, accept, &job)?;
                Ok(instance)
            },
            |app, item| {
                app.register_setup(item)?;
                app.notify("Server installed.");
                Ok(())
            },
        );
        Ok(())
    }

    pub(super) fn setup_ui(&mut self, ui: &mut Ui) -> Result<()> {
        match self.page {
            Page::Home | Page::Choose => self.welcome(ui),
            Page::Method => self.method(ui),
            Page::ClientSetup => self.client_connection(ui)?,
            Page::Custom | Page::Standalone => self.custom_versions(ui)?,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests;

#[cfg(all(test, windows))]
mod walkthrough;
