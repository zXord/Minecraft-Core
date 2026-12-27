//! Process and profile coordination shared by desktop and browser controls.
mod companion;
use crate::{
    job::Job,
    net::Web,
    process::Process,
    profile::{Instance, Server},
    properties::Properties,
    storage::Root,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Modrinth,
    Server,
}
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub primary_source: Source,
    pub fallback_source: Source,
    #[serde(skip)]
    configured: bool,
}
impl Preferences {
    fn from_config<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let mut preferences = Self::deserialize(deserializer)?;
        preferences.configured = true;
        Ok(preferences)
    }
    // A metadata update without a loaded profile (for example, a shared
    // resource pack selection) must not replace an older profile preference.
    fn implicit(&self) -> bool {
        !self.configured && self.primary_source == Source::Modrinth
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn choose(&mut self, source: Source) {
        self.primary_source = source;
        self.fallback_source = source.other();
        self.configured = true;
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn inherit(&mut self, previous: Option<Source>) {
        if self.implicit()
            && let Some(source) = previous
        {
            self.choose(source);
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Client {
    pub max_memory: f64,
    #[serde(
        deserialize_with = "Preferences::from_config",
        skip_serializing_if = "Preferences::implicit"
    )]
    pub download_preferences: Preferences,
    pub content_revision: u64,
    pub auto_connect: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standalone_runtime: Option<Runtime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub personal_pack: Option<crate::packs::personal::Origin>,
    pub show_console: bool,
    // Preserve unknown keys from older clients, including the old display
    // name. Client settings never supply the identity for play.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
    #[serde(skip)]
    pub stamp: Option<String>,
}
impl Default for Client {
    fn default() -> Self {
        Self {
            max_memory: 2.,
            download_preferences: Preferences {
                primary_source: Source::Modrinth,
                fallback_source: Source::Server,
                configured: false,
            },
            content_revision: 0,
            auto_connect: true,
            standalone_runtime: None,
            personal_pack: None,
            show_console: false,
            extra: BTreeMap::new(),
            stamp: None,
        }
    }
}

struct Services {
    closing: bool,
    instances: Vec<Instance>,
    processes: HashMap<String, Process>,
    hosts: HashMap<String, crate::management::Management>,
}
impl Services {
    fn running(&self, id: &str) -> bool {
        self.hosts.contains_key(id) || self.processes.get(id).is_some_and(Process::active)
    }
}
#[derive(Clone)]
pub struct Hub {
    pub profile: Root,
    pub web: Web,
    services: Arc<Mutex<Services>>,
}

use crate::{
    auth::Account,
    backup::{self, Backup, Scope},
    client, install,
    management::{self, Management, Session},
    packs::state,
    players::List,
    process::Launch,
    profile::{CLIENT_CONFIG, Kind},
    runtime::{self, Runtime},
    storage::{Settings, fingerprint, write_settings},
    transaction::Batch,
};
use anyhow::{Context, ensure};
use std::{
    net::{Ipv4Addr, SocketAddr},
    thread,
    time::{Duration, Instant},
};

impl Source {
    pub fn other(self) -> Self {
        match self {
            Self::Server => Self::Modrinth,
            Self::Modrinth => Self::Server,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Server => "Server",
            Self::Modrinth => "Modrinth",
        }
    }
}
impl Client {
    pub(crate) fn standalone(name: &str, rt: Runtime) -> Self {
        let mut settings = Self {
            auto_connect: false,
            standalone_runtime: Some(rt),
            ..Default::default()
        };
        settings.extra.insert("clientName".into(), name.into());
        settings
    }

    pub fn local_runtime(&self, item: &Instance) -> Result<Runtime> {
        ensure!(
            item.is_standalone(),
            "This profile requires a server invite."
        );
        let root = item.root()?;
        let saved = Self::load(&root)?;
        ensure!(
            self.stamp == saved.stamp
                && self.standalone_runtime == saved.standalone_runtime
                && self.personal_pack == saved.personal_pack,
            "Profile changed. Reopen it before playing."
        );
        ensure!(
            !Session::has_pairing(item)
                && ![
                    "serverIp",
                    "serverPort",
                    "serverProtocol",
                    "inviteSecret",
                    "sessionToken"
                ]
                .iter()
                .any(|key| saved.extra.contains_key(*key))
                && !state::active(&root, Kind::Client)?,
            "This folder contains a server connection. Open a separate Minecraft profile."
        );
        let rt = saved
            .standalone_runtime
            .context("Missing Minecraft version. Reopen this profile.")?;
        rt.validate()?;
        Ok(rt)
    }

    fn game_args(
        &self,
        root: &Root,
        version: &Value,
        account: &Account,
        endpoint: Option<&client::Target>,
        job: &Job,
    ) -> Result<Vec<String>> {
        let args = client::args(
            root,
            version,
            &account.login,
            self.max_memory,
            endpoint.filter(|_| self.auto_connect),
        )?;
        job.check()?;
        if let Some(target) = endpoint {
            client::add_server(root, target)?;
        } else {
            // A loader can also supply unconditional game arguments. Never
            // let those skip the menu for an independent profile.
            ensure!(
                !args.iter().any(|arg| matches!(
                    arg.split('=').next(),
                    Some(
                        "--server"
                            | "--port"
                            | "--quickPlayMultiplayer"
                            | "--quickPlayRealms"
                            | "--quickPlaySingleplayer"
                    )
                )),
                "This version tries to join a game automatically. Choose a different version."
            );
        }
        Ok(args)
    }

    pub fn load(root: &Root) -> Result<Self> {
        let path = root.child(CLIENT_CONFIG)?;
        Self::from_settings(&Settings::open(&path)?)
    }
    pub(crate) fn from_settings(settings: &Settings<'_>) -> Result<Self> {
        let mut cfg: Self = settings.read()?;
        cfg.stamp = settings.stamp();
        cfg.download_preferences.fallback_source = cfg.download_preferences.primary_source.other();
        Ok(cfg)
    }
    pub fn save(&mut self, root: &Root) -> Result<()> {
        let _write = crate::transaction::writer(root)?;
        let _lock = root.guard(".minecraft-core-settings.lock")?;
        let path = root.child(CLIENT_CONFIG)?;
        let mut next = self.revised(root)?;
        next.stamp = Some(write_settings(&path, &next)?);
        *self = next;
        Ok(())
    }
    pub(crate) fn revised(&self, root: &Root) -> Result<Self> {
        let path = root.child(CLIENT_CONFIG)?;
        ensure!(
            self.stamp == fingerprint(&path)?,
            "Client settings have changed. Reload before saving."
        );
        client::memory_mb(self.max_memory)?;
        let mut next = self.clone();
        next.download_preferences.fallback_source =
            next.download_preferences.primary_source.other();
        next.content_revision = next
            .content_revision
            .checked_add(1)
            .context("Revision overflow")?;
        Ok(next)
    }
}

/// Bind and release a TCP socket, without advertising a listening service.
fn probe_port(ip: Ipv4Addr, port: u16) -> std::io::Result<socket2::Socket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    socket.bind(&SocketAddr::from((ip, port)).into())?;
    Ok(socket)
}

pub fn check_ports(
    instances: &[Instance],
    id: &str,
    config: &Server,
    previous: Option<&Server>,
) -> Result<()> {
    config.validate()?;
    for (port, old) in [
        (config.port, previous.map(|s| s.port)),
        (config.management_port, previous.map(|s| s.management_port)),
    ] {
        if old == Some(port) && previous.is_some_and(|s| s.network_access == config.network_access)
        {
            continue;
        }
        for item in instances
            .iter()
            .filter(|i| i.id != id && i.kind == Kind::Server)
        {
            if let Ok(other) = item.root().and_then(|r| Server::load(&r)) {
                ensure!(
                    port != other.port && port != other.management_port,
                    "Port {port} is assigned to {}",
                    item.name
                );
            }
        }
        // Windows can permit a wildcard bind while a loopback listener
        // owns the same port. Test both independently.
        for ip in [Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED] {
            if ip.is_unspecified() && config.network_access == "loopback" {
                continue;
            }
            let _available =
                probe_port(ip, port).with_context(|| format!("Port {port} is already in use"))?;
        }
    }
    Ok(())
}

pub(crate) fn invite_host(config: &Server) -> String {
    let configured = config.management_invite_host.trim();
    if !configured.is_empty() {
        return configured.to_string();
    }
    if config.network_access == "loopback" {
        return "127.0.0.1".into();
    }
    (|| -> std::io::Result<String> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
        socket.connect("192.0.2.1:9")?;
        Ok(socket.local_addr()?.ip().to_string())
    })()
    .unwrap_or_else(|_| "127.0.0.1".into())
}

pub fn runtime(root: &Root, config: &Server) -> Result<Runtime> {
    if let Some(pack) = state::read(root, Kind::Server)? {
        return Ok(pack.runtime);
    }
    let version = if let Some(mc) = &config.version {
        mc.clone()
    } else {
        install::server_version(root)?.context("Choose a Minecraft version")?
    };
    let family = config.loader_name();
    let mut runtime = Runtime::new(
        &version,
        family,
        config.loader_version.as_deref().unwrap_or_default(),
    )?;
    runtime.java_major = install::server_java(root, &version)?;
    Ok(runtime)
}

impl Hub {
    pub fn new(profile: &Root, instances: &[Instance]) -> Result<Self> {
        Ok(Self {
            profile: profile.clone(),
            web: Web::new(profile)?,
            services: Arc::new(Mutex::new(Services {
                closing: false,
                instances: instances.to_vec(),
                processes: HashMap::new(),
                hosts: HashMap::new(),
            })),
        })
    }
    pub fn for_job(&self, job: &Job) -> Self {
        Self {
            web: self.web.for_job(job),
            ..self.clone()
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Services> {
        self.services.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn update(&self, instances: &[Instance]) {
        let mut services = self.lock();
        // Never adopt a stale view which would hide or retarget a live process.
        if services.instances.iter().any(|old| {
            services.running(&old.id)
                && !instances.iter().any(|next| {
                    old.id == next.id
                        && old.kind == next.kind
                        && old.game_path().ok() == next.game_path().ok()
                })
        }) {
            return;
        }
        services.instances = instances.to_vec();
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn change_version(
        &self,
        profile: &mut crate::profile::Profile,
        id: &str,
        change: impl FnOnce(&mut crate::profile::Profile) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            profile.data.selected().is_some_and(Instance::is_standalone),
            "Reopen the Minecraft profile."
        );
        self.change_client(profile, id, change)
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn change_client<T>(
        &self,
        profile: &mut crate::profile::Profile,
        id: &str,
        change: impl FnOnce(&mut crate::profile::Profile) -> Result<T>,
    ) -> Result<T> {
        ensure!(profile.root == self.profile, "The profile has changed");
        // Launch checks its game directory under this same lock. A launch
        // prepared for an earlier version must never start after a switch.
        let mut services = self.lock();
        ensure!(!services.closing, "The application is closing");
        ensure!(
            !services.running(id),
            "Close Minecraft before changing this profile."
        );
        ensure!(
            profile
                .data
                .selected()
                .is_some_and(|i| i.id == id && i.kind == Kind::Client),
            "Reopen the Minecraft profile."
        );
        let result = change(profile);
        // Even on failure, block stale launches if an interrupted move needs recovery.
        services.instances = profile.data.instances.clone();
        let value = result?;
        services.processes.remove(id);
        Ok(value)
    }
    pub fn forget(&self, profile: &mut crate::profile::Profile, id: &str) -> Result<()> {
        ensure!(profile.root == self.profile, "The profile has changed");
        // Launch and management startup recheck this list under the same
        // lock immediately before publishing a new process or listener.
        let mut services = self.lock();
        ensure!(!services.closing, "The application is closing");
        ensure!(!services.running(id), "Stop Minecraft and management first");
        profile.edit(|data| data.forget(id))?;
        services.processes.remove(id);
        services.instances = profile.data.instances.clone();
        Ok(())
    }
    pub fn instances(&self) -> Vec<Instance> {
        self.lock().instances.clone()
    }
    pub fn find(&self, id: &str) -> Result<Instance> {
        self.lock()
            .instances
            .iter()
            .find(|i| i.id == id)
            .cloned()
            .context("Select a registered instance")
    }
    pub fn server(&self, id: &str) -> Result<Root> {
        let item = self.find(id)?;
        ensure!(item.kind == Kind::Server, "Choose a server instance");
        item.root()
    }
    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn fixture_online(&self, id: String, lines: &[&str]) {
        let kind = self.find(&id).unwrap().kind;
        self.lock()
            .processes
            .insert(id, Process::fixture(kind, lines));
    }
    #[cfg(all(windows, test, feature = "distribution"))]
    pub(crate) fn fixture_server(&self, id: &str, args: Vec<String>) -> Result<Process> {
        self.launch(
            id,
            Launch {
                kind: Kind::Server,
                root: self.server(id)?,
                java: std::env::current_exe()?,
                args,
                restart: Default::default(),
            },
        )
    }
    /// A background server can fail while a different client is selected.
    /// Poll without waiting on a launch, and leave chat in the process console.
    #[cfg(feature = "desktop")]
    pub(crate) fn failed_exits(&self) -> Vec<(Instance, crate::process::Snapshot)> {
        let Ok(services) = self.services.try_lock() else {
            return Vec::new();
        };
        services
            .processes
            .iter()
            .filter_map(|(id, process)| {
                let snapshot = process.take_failure()?;
                let instance = services.instances.iter().find(|item| &item.id == id)?;
                Some((instance.clone(), snapshot))
            })
            .collect()
    }
    pub fn process(&self, id: &str) -> Option<Process> {
        self.lock().processes.get(id).cloned()
    }
    pub fn active(&self, id: &str) -> bool {
        self.process(id).is_some_and(|p| p.active())
    }
    pub fn hosting(&self, id: &str) -> bool {
        self.lock().hosts.contains_key(id)
    }
    pub fn peers(&self, id: &str) -> usize {
        self.lock().hosts.get(id).map_or(0, Management::count)
    }
    pub fn running(&self) -> Vec<Instance> {
        let data = self.lock();
        data.instances
            .iter()
            .filter(|i| data.running(&i.id))
            .cloned()
            .collect()
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn active_games(&self) -> Vec<(String, Process)> {
        let services = self.lock();
        services
            .instances
            .iter()
            .filter_map(|item| {
                let process = services.processes.get(&item.id).filter(|p| p.active())?;
                Some((item.name.clone(), process.clone()))
            })
            .collect()
    }

    /// Serialize the last check with game launches. The installer waits for
    /// our PID, so the normal exit path can drain the listeners after handoff.
    /// A failed handoff leaves the application and sharing available.
    #[cfg(feature = "desktop")]
    pub(crate) fn handoff_update(
        &self,
        checked: &[Instance],
        start: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let mut services = self.lock();
        ensure!(!services.closing, "Core Launcher is already closing.");
        ensure!(
            services.instances.len() == checked.len()
                && services
                    .instances
                    .iter()
                    .zip(checked)
                    .all(|(a, b)| a.id == b.id && a.path == b.path && a.kind == b.kind),
            "The profile list changed. Review the update again."
        );
        ensure!(
            !services.processes.values().any(Process::active),
            "Minecraft started while preparing the update. Select Install again."
        );
        start()?;
        services.closing = true;
        Ok(())
    }
    pub fn save(
        &self,
        id: &str,
        config: &Server,
        properties: Option<(&Properties, Option<String>)>,
    ) -> Result<Server> {
        let root = self.server(id)?;
        let mut batch = Batch::live(&root)?;
        let _settings = root.guard(".minecraft-core-settings.lock")?;
        let current = Server::load(&root)?;
        let changed_port =
            config.port != current.port || config.network_access != current.network_access;
        let changed_host = config.management_port != current.management_port
            || config.management_invite_host != current.management_invite_host;
        ensure!(
            !self.active(id) || !changed_port,
            "Stop Minecraft before changing its network settings"
        );
        ensure!(
            !self.hosting(id)
                || (config.management_port == current.management_port
                    && config.network_access == current.network_access),
            "Stop management before changing its network settings"
        );
        check_ports(&self.instances(), id, config, Some(&current))?;
        if changed_host && state::active(&root, Kind::Server)? {
            ensure!(
                !self.active(id),
                "Stop the managed server before changing invites"
            );
        }
        if !config.management_invite_host.is_empty() {
            client::Target {
                host: config.management_invite_host.clone(),
                port: config.management_port,
                name: String::new(),
            }
            .address()?;
        }
        let next = config.next(&root)?;
        if properties.is_some() || changed_port {
            let path = root.child("server.properties")?;
            let mut props = if let Some((props, ref stamp)) = properties {
                ensure!(
                    fingerprint(&path)? == *stamp,
                    "server.properties has changed. Reload before saving."
                );
                props.clone()
            } else {
                Properties::load(&root)?
            };
            props.network(config.port, config.network_access == "loopback")?;
            if current.network_access == "loopback"
                && config.network_access != "loopback"
                && props.get("server-ip") == Some("127.0.0.1")
            {
                props.set("server-ip", "")?;
            }
            if let Some(name) = props.get("level-name") {
                crate::storage::simple_name(name)?;
            }
            if let Some((_, stamp)) = properties {
                props.stage_edit(&root, &mut batch, stamp.as_deref())?;
            } else {
                batch.put("server.properties", &props.bytes())?;
            }
        }
        next.stage(&root, &mut batch)?;
        batch.commit(&Job::default())?;
        Server::load(&root)
    }

    pub fn start_host(&self, id: &str) -> Result<()> {
        ensure!(!self.lock().closing, "The application is closing");
        let root = self.server(id)?;
        // The listener uses the saved network settings and a profile-local
        // identity. Never race publication or start on an unreadable pack.
        let _write = crate::transaction::writer(&root)?;
        let config = Server::load(&root)?;
        config.validate()?;
        if state::active(&root, Kind::Server)? {
            state::read(&root, Kind::Server)?.context("Cannot read the managed server pack")?;
        }
        ensure!(!self.hosting(id), "Management is already running");
        let bind = SocketAddr::from((
            if config.network_access == "loopback" {
                Ipv4Addr::LOCALHOST
            } else {
                Ipv4Addr::UNSPECIFIED
            },
            config.management_port,
        ));
        let host = Management::start(&self.profile, &root, id, bind)?;
        let mut services = self.lock();
        ensure!(
            !services.closing
                && services
                    .instances
                    .iter()
                    .any(|i| i.id == id && i.path == root.path()),
            "The instance is closing"
        );
        ensure!(
            !services.hosts.contains_key(id),
            "Management is already running"
        );
        host.attach(services.processes.get(id).cloned());
        services.hosts.insert(id.into(), host);
        Ok(())
    }
    pub fn stop_host(&self, id: &str) -> Result<()> {
        // Stopping the listener must remain possible during a game or recovery.
        let host = self
            .lock()
            .hosts
            .remove(id)
            .context("Management is stopped")?;
        host.stop();
        Ok(())
    }
    pub fn has_invite(&self, id: &str) -> Result<bool> {
        self.server(id)?;
        crate::management::tls::Identity::exists(&self.profile, id)
    }
    pub fn invite(&self, id: &str, host: &str) -> Result<String> {
        if let Some(live) = self.lock().hosts.get(id) {
            return Ok(live.invite(host)?.link());
        }
        let port = Server::load(&self.server(id)?)?.management_port;
        Ok(Management::saved_invite(&self.profile, id, host, port)?.link())
    }
    pub fn rotate(&self, id: &str) -> Result<()> {
        let root = self.server(id)?;
        ensure!(
            !self.active(id) || !state::active(&root, Kind::Server)?,
            "Stop this server before changing the invite"
        );
        let running = self.hosting(id);
        if running {
            self.stop_host(id)?;
        }
        Management::rotate(&self.profile, id)?;
        if running {
            self.start_host(id)?;
        }
        Ok(())
    }
    pub fn adopt_validated(
        &self,
        id: &str,
        installation: &mut crate::packs::plan::Installation,
    ) -> Result<()> {
        let mut services = self.lock();
        ensure!(!services.closing, "The application is closing");
        let root = services
            .instances
            .iter()
            .find(|i| i.id == id && i.kind == Kind::Server)
            .context("Choose a registered server")?
            .root()?;
        ensure!(
            !services.processes.get(id).is_some_and(Process::active),
            "The server is already running"
        );
        let process = installation.handoff(&root)?;
        if let Some(host) = services.hosts.get(id) {
            host.attach(Some(process.clone()));
        }
        services.processes.insert(id.into(), process);
        Ok(())
    }
    pub fn start_server(&self, id: &str, job: &Job) -> Result<Process> {
        let root = self.server(id)?;
        crate::transaction::ensure_ready(&root)?;
        ensure!(!self.active(id), "The server is already running");
        Properties::load(&root)?.require_authentication()?;
        let config = Server::load(&root)?;
        config.validate()?;
        ensure!(
            install::eula_accepted(&root)?,
            "Accept the Minecraft EULA first"
        );
        let state = state::read(&root, Kind::Server)?;
        let major = if let Some(pack) = state {
            if root.child(install::RECORD)?.is_file() {
                ensure!(
                    install::verify_runtime(&root, job)?.as_ref() == Some(&pack.runtime),
                    "Verify the pack runtime before launch"
                );
            }
            ensure!(
                pack.runtime.matches(&config),
                "Server settings do not match the managed pack"
            );
            pack.runtime.java_major
        } else {
            let mc = match &config.version {
                Some(version) => version.clone(),
                None => install::server_version(&root)?.context("Missing server version")?,
            };
            install::server_java(&root, &mc)?
        };
        let args = runtime::server_args(&root, &config)?;
        let java = install::ensure_java(&root, major, &self.web, job)?;
        #[cfg(windows)]
        crate::world_upgrade::before_start(&root, &config, &java, job)?;
        job.check()?;
        ensure!(
            Server::load(&root)?.stamp == config.stamp,
            "Server settings changed before launch"
        );
        let spec = Launch {
            root,
            java,
            kind: Kind::Server,
            restart: config.auto_restart,
            args,
        };
        self.launch(id, spec)
    }
    fn launch(&self, id: &str, spec: Launch) -> Result<Process> {
        let mut services = self.lock();
        ensure!(!services.closing, "The application is closing");
        ensure!(
            services.instances.iter().any(|i| i.id == id
                && i.kind == spec.kind
                && i.root().as_ref().ok() == Some(&spec.root)),
            "The instance has changed"
        );
        ensure!(
            !services.processes.get(id).is_some_and(Process::active),
            "The instance is already running"
        );
        let process = Process::start(spec)?;
        if let Some(host) = services.hosts.get(id) {
            host.attach(Some(process.clone()));
        }
        services.processes.insert(id.into(), process.clone());
        Ok(process)
    }
    pub fn start_client(
        &self,
        id: &str,
        session: &Session,
        settings: &Client,
        job: &Job,
    ) -> Result<Process> {
        self.start_game(id, Some(session), settings, job)
    }

    pub fn start_standalone(&self, id: &str, settings: &Client, job: &Job) -> Result<Process> {
        self.start_game(id, None, settings, job)
    }

    fn start_game(
        &self,
        id: &str,
        session: Option<&Session>,
        settings: &Client,
        job: &Job,
    ) -> Result<Process> {
        let item = self.find(id)?;
        ensure!(
            item.kind == Kind::Client && !self.active(id),
            "Choose a stopped client"
        );
        let root = item.root()?;
        crate::transaction::ensure_ready(&root)?;
        let local = match session {
            Some(host) => {
                ensure!(
                    host.client_id == id
                        && !item.is_standalone()
                        && settings.standalone_runtime.is_none(),
                    "This connection belongs to another client"
                );
                None
            }
            None => Some(settings.local_runtime(&item)?),
        };
        // Both paths require a freshly verified Java Edition account.
        job.report("Verifying Java Edition…", 0, 0);
        let mut account = self.login(id, job)?;
        let (rt, connection) = if let Some(session) = session {
            let info = session.info_with(job)?;
            let rt = management::required_runtime(&info)?;
            let paired = state::read(&root, Kind::Client)?;
            if let Some(pack) = paired {
                ensure!(
                    info["clientModpack"] == serde_json::to_value(&pack.descriptor)?
                        && pack.runtime == rt,
                    "Update the matching client pack first"
                );
                if let Some(problem) = state::client_problems(&root, &pack, job)?.first() {
                    let cause = if problem.missing {
                        "is missing"
                    } else {
                        "has changed"
                    };
                    anyhow::bail!(
                        "{} {cause}. Review the client pack in Content.",
                        problem.path
                    );
                }
            } else {
                ensure!(
                    info["clientModpack"].is_null(),
                    "Install the matching client pack first"
                );
            }
            (rt, Some((session, info)))
        } else {
            (local.context("Choose a Minecraft version")?, None)
        };
        let game_id = match client::installed(&root, &rt)? {
            Some(id) => id,
            None => client::install(&root, &rt, &self.web, job)?,
        };
        let version = client::resolved(&root, &game_id)?;
        if connection.is_none()
            && let Some(required) = settings
                .personal_pack
                .as_ref()
                .and_then(|p| p.lwjgl.as_deref())
        {
            client::check_lwjgl(&version, required)?;
        }
        let java = install::ensure_java(
            &root,
            install::major_version(&version, &rt.minecraft_version),
            &self.web,
            job,
        )?;
        let endpoint = if let Some((session, info)) = &connection {
            let endpoint = management::endpoint(info, &session.invite.host)?;
            job.check()?;
            let live = session.info_with(job)?;
            ensure!(
                rt == management::required_runtime(&live)?
                    && info["clientModpack"] == live["clientModpack"]
                    && info["minecraftPort"] == live["minecraftPort"],
                "The server changed. Refresh before playing."
            );
            if live["clientModpack"].is_null() {
                let changes = management::changes(
                    &root,
                    "mods",
                    management::offered_mods(&live)?,
                    &settings.selection("mods")?,
                    job,
                )?;
                ensure!(changes.ready(), "Sync the host's mods before playing");
                session.verify_required_assets(&root, job)?;
            }
            Some(endpoint)
        } else {
            settings.local_runtime(&item)?;
            None
        };
        // A first-time installation can outlast the original session. This
        // is a local expiry check unless the session needs renewing.
        account.refresh(&self.profile, id, job)?;
        ensure!(
            !account.due(chrono::Utc::now().timestamp()),
            "Session expired. Sign in again."
        );
        let args = settings.game_args(&root, &version, &account, endpoint.as_ref(), job)?;
        job.check()?;
        self.launch(
            id,
            Launch {
                root,
                java,
                kind: Kind::Client,
                args,
                restart: Default::default(),
            },
        )
    }
    fn saved_account(&self, id: &str) -> Result<Account> {
        Account::load(&self.profile, id)?.context("Sign in with Microsoft to play Java Edition.")
    }
    pub fn login(&self, id: &str, job: &Job) -> Result<Account> {
        let mut account = self.saved_account(id)?;
        account.verify(&self.profile, id, job)?;
        Ok(account)
    }
    pub fn kick_player(&self, id: &str, name: &str) -> Result<()> {
        ensure!(
            crate::players::valid_name(name),
            "Invalid Minecraft player name"
        );
        self.server(id)?;
        let process = self.process(id).context("This server is not running")?;
        process.online_address(name)?;
        process.command(&format!("kick {name}"))
    }
    pub fn change_player(
        &self,
        id: &str,
        list: List,
        name: &str,
        add: bool,
        reason: &str,
    ) -> Result<()> {
        let root = self.server(id)?;
        let Some(p) = self.process(id).filter(Process::active) else {
            return list.edit(&root, name, add, reason);
        };
        ensure!(
            p.state() == crate::process::State::Running,
            "Wait for the server to finish starting or stopping"
        );
        let _players = root.guard(".minecraft-core-players.lock")?;
        let by_player = list == List::Addresses && add && name.parse::<std::net::IpAddr>().is_err();
        let (command, target) = if by_player {
            // Let Java resolve the connected player. Never substitute an
            // address from a previous session.
            let validated = List::Banned.command(name, true, reason)?;
            let command = validated.replacen("ban ", "ban-ip ", 1);
            let Some(ip) = p.online_address(name)? else {
                // Some hosts suppress source addresses in their logs.
                // In that case only Minecraft knows the association.
                return p.command(&command);
            };
            (command, ip.to_string())
        } else {
            (list.command(name, add, reason)?, name.to_owned())
        };
        if list.contains(&root, &target)? == add {
            return Ok(());
        }
        p.command(&command)?;
        // Enqueueing stdin does not mean Minecraft has accepted the command.
        // Retry transient reads while Java rewrites the JSON list.
        let start = Instant::now();
        loop {
            thread::sleep(Duration::from_millis(50));
            if list
                .contains(&root, &target)
                .is_ok_and(|present| present == add)
            {
                if list == List::Addresses {
                    crate::players::label_address(&root, &target, by_player.then_some(name))
                        .context(
                            "Minecraft changed its ban list but could not update the player label",
                        )?;
                }
                return Ok(());
            }
            ensure!(
                p.state() == crate::process::State::Running
                    && start.elapsed() < Duration::from_secs(6),
                "Minecraft did not confirm the change to {}. Check the server console.",
                list.file()
            );
        }
    }
    pub fn stop_and_wait(&self, id: &str, job: &Job) -> Result<()> {
        let Some(p) = self.process(id).filter(Process::active) else {
            return Ok(());
        };
        p.stop_and_wait(job)
    }
    pub fn remove_files(
        &self,
        profile: &mut crate::profile::Profile,
        reviewed: &[Instance],
    ) -> Result<std::path::PathBuf> {
        ensure!(self.profile == profile.root, "The profile has changed");
        let mut services = self.lock();
        ensure!(!services.closing, "The application is closing");
        for item in reviewed {
            ensure!(
                !services.running(&item.id),
                "Stop Minecraft and management for {} first",
                item.name
            );
        }
        let saved = profile.move_reviewed(reviewed)?;
        for item in reviewed {
            services.processes.remove(&item.id);
        }
        services.instances = profile.data.instances.clone();
        Ok(saved)
    }
    pub fn shutdown(&self) {
        let (hosts, processes) = {
            let mut services = self.lock();
            services.closing = true;
            let hosts = std::mem::take(&mut services.hosts);
            (
                hosts,
                services.processes.values().cloned().collect::<Vec<_>>(),
            )
        };
        for process in processes {
            if process.active() {
                let _ = process.stop();
            }
        }
        drop(hosts);
    }

    pub fn backup(&self, id: &str, scope: Scope, trigger: &str, job: &Job) -> Result<Backup> {
        self.backup_observed(id, scope, trigger, job, |_, _| {})
    }

    pub(crate) fn backup_observed(
        &self,
        id: &str,
        scope: Scope,
        trigger: &str,
        job: &Job,
        published: impl FnOnce(Option<String>, Server),
    ) -> Result<Backup> {
        let root = self.server(id)?;
        crate::transaction::ensure_ready(&root)?;
        let process = self.process(id).filter(Process::active);
        let stopped = if process.is_none() {
            let lease = root.guard(".minecraft-core-runtime.lock")?;
            backup::assert_world_idle(&root)?;
            Some(lease)
        } else {
            None
        };
        let write = crate::transaction::writer(&root)?;
        let started = chrono::Utc::now();
        let resume = process.as_ref().map(|p| p.pause_saving(job)).transpose()?;
        let item = backup::create_with_resume(&root, scope, trigger, job, || drop(resume))?;
        drop((write, stopped));
        if item.automatic {
            crate::schedule::complete(&self.profile, &root, job, started, &item, published)?;
        }
        Ok(item)
    }
}

impl Client {
    pub fn selection(&self, kind: &str) -> Result<Vec<String>> {
        ensure!(
            matches!(kind, "mods" | "shaderpacks" | "resourcepacks"),
            "Unknown content type"
        );
        let Some(value) = self.extra.get("contentSelection").and_then(|v| v.get(kind)) else {
            return Ok(vec![]);
        };
        let names: Vec<String> = serde_json::from_value(value.clone())?;
        for name in &names {
            management::check_content(kind, name)?;
        }
        Ok(names)
    }
    pub fn set_selection(&mut self, kind: &str, names: &[String]) -> Result<()> {
        ensure!(
            matches!(kind, "mods" | "shaderpacks" | "resourcepacks"),
            "Unknown content type"
        );
        ensure!(names.len() <= 10000, "Too many selections");
        for name in names {
            management::check_content(kind, name)?;
        }
        let map = self
            .extra
            .entry("contentSelection".into())
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .context("Invalid selection data")?;
        map.insert(kind.into(), serde_json::to_value(names)?);
        Ok(())
    }
}

#[cfg(test)]
mod standalone_tests;
#[cfg(test)]
mod port_tests {
    use super::*;
    #[test]
    fn testing_availability_never_opens_a_listening_service() -> Result<()> {
        let reserved = probe_port(Ipv4Addr::LOCALHOST, 0)?;
        let address = reserved.local_addr()?.as_socket().unwrap();
        assert!(
            std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err()
        );
        assert!(probe_port(Ipv4Addr::LOCALHOST, address.port()).is_err());
        drop(reserved);
        assert!(probe_port(Ipv4Addr::LOCALHOST, address.port()).is_ok());
        Ok(())
    }
}
