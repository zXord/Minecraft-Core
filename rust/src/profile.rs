use super::storage::{Root, Settings as SettingsFile, fingerprint, write_settings};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{
    collections::HashSet,
    fs::{self, File},
};
use uuid::Uuid;
#[cfg(feature = "desktop")]
pub(crate) mod deletion;
#[cfg(feature = "desktop")]
pub(crate) mod legacy;
#[cfg(feature = "desktop")]
pub(crate) mod ownership;
mod recovery;
#[cfg(feature = "desktop")]
pub(crate) mod relocation;
#[cfg(any(all(windows, feature = "distribution"), all(test, feature = "desktop")))]
pub(crate) mod removal;
pub(crate) mod versions;
#[cfg(any(windows, feature = "desktop"))]
pub(crate) mod world_header;

type Extras = BTreeMap<String, Value>;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Server,
    Client,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Instance {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(skip)]
    pub(crate) blocked: bool,
    pub name: String,
    pub path: PathBuf,
    #[serde(flatten)]
    pub extra: Extras,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub minimize_to_tray: bool,
    pub start_minimized: bool,
    pub start_on_startup: bool,
    pub window_size: String,
    pub custom_width: u32,
    pub custom_height: u32,
    #[serde(flatten)]
    pub extra: Extras,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            minimize_to_tray: false,
            start_minimized: false,
            start_on_startup: false,
            window_size: "medium".into(),
            custom_width: 1200,
            custom_height: 800,
            extra: Extras::new(),
        }
    }
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Data {
    pub instances: Vec<Instance>,
    pub last_server_path: Option<PathBuf>,
    pub current_instance_id: Option<String>,
    #[serde(rename = "appSettings")]
    pub settings: Settings,
    #[serde(flatten)]
    pub extra: Extras,
}

pub struct Profile {
    pub data: Data,
    pub root: Root,
    path: PathBuf,
    stamp: Option<String>,
    _lock: File,
    gate: recovery::Gate,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Restart {
    pub enabled: bool,
    pub delay: u32,
    pub max_crashes: u32,
    #[serde(flatten)]
    pub extra: Extras,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Server {
    #[serde(skip)]
    pub stamp: Option<String>,
    #[serde(skip)]
    pub damaged: bool,
    pub content_revision: u64,
    pub version: Option<String>,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub port: u16,
    pub management_port: u16,
    pub max_ram: u32,
    pub auto_start_minecraft: bool,
    pub auto_start_management: bool,
    pub auto_restart: Restart,
    pub network_access: String,
    pub management_invite_host: String,
    pub allow_server_downloads: bool,
    #[serde(flatten)]
    pub extra: Extras,
}

impl Profile {
    pub fn open(dir: &Path) -> Result<Self> {
        let root = Root::create(dir)?;
        let config = root.dir("config")?;
        let lock = config.guard(".rust-profile.lock")?;
        let path = config.child("minecraft-core-config.json")?;
        let settings = SettingsFile::open(&path)?;
        let stamp = settings.stamp();
        let mut data: Data = settings.read()?;
        data.validate()?;
        let gate = recovery::Gate::inspect(&root);
        gate.apply(&mut data);
        for item in &mut data.instances {
            if !item.blocked
                && item.game_path().is_ok_and(|path| {
                    path.join(".minecraft-core-state/operations")
                        .try_exists()
                        .unwrap_or(true)
                })
                && let Ok(root) = item.root()
                && crate::transaction::needs_recovery(&root).is_ok_and(|v| !v)
            {
                item.blocked = recovery::check_journals(&root).is_err();
            }
        }
        Ok(Self {
            gate,
            data,
            root,
            path,
            stamp,
            _lock: lock,
        })
    }

    /// The connection name lives in the client folder as well as the
    /// sidebar. Stage the client change before touching either live file.
    pub fn rename_instance(&mut self, id: &str, name: &str) -> Result<()> {
        let name = valid_name(name)?;
        let index = self.data.index(id)?;
        let before = self.data.instances[index].clone();
        if before.kind == Kind::Server {
            return self.edit(|data| data.rename(id, &name));
        }
        ensure!(
            before.is_standalone() || name.len() <= 128,
            "This client name is too long to register with the server"
        );
        let root = before.root()?;
        let mut batch = crate::transaction::Batch::live(&root)?;
        let _lock = root.guard(".minecraft-core-settings.lock")?;
        let path = root.child(CLIENT_CONFIG)?;
        let settings = SettingsFile::open(&path)?;
        let stamp = settings.stamp();
        let mut config: serde_json::Map<String, Value> = settings.read()?;
        let client_id = [config.get("clientId"), before.extra.get("clientId")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|v| !v.is_empty())
            .unwrap_or(id)
            .to_owned();
        config.insert("clientName".into(), name.clone().into());
        if !before.is_standalone() {
            config.insert("clientId".into(), client_id.into());
        }
        let bytes = serde_json::to_vec_pretty(&config)?;
        ensure!(
            bytes.len() as u64 <= crate::storage::JSON_LIMIT,
            "Client configuration is too large"
        );
        batch.put_checked(CLIENT_CONFIG, &bytes, stamp.as_deref())?;
        self.edit(|data| data.rename(id, &name))?;
        if let Err(error) = batch.commit(&Default::default()) {
            self.edit(move |data| {
                data.instances[index] = before;
                Ok(())
            })
            .context(
                "Could not restore the sidebar name. Reopen the profile to check the client name.",
            )?;
            return Err(error);
        }
        Ok(())
    }

    /// Publish the in-memory snapshot only after the complete file is on disk.
    pub fn edit(&mut self, update: impl FnOnce(&mut Data) -> Result<()>) -> Result<()> {
        let mut next = self.data.clone();
        update(&mut next)?;
        next.validate()?;
        self.gate.apply(&mut next);
        let existing = self
            .data
            .instances
            .iter()
            .map(|i| ((&i.id, &i.path), i.kind))
            .collect::<BTreeMap<_, _>>();
        for item in next
            .instances
            .iter()
            .filter(|i| existing.get(&(&i.id, &i.path)) != Some(&i.kind))
        {
            ensure!(!item.blocked, "{}", recovery::BLOCK);
            if let Ok(root) = item.root() {
                self.check_folder(&root, item.kind)?;
            }
        }
        ensure!(
            fingerprint(&self.path)? == self.stamp,
            "Profile changed in another application. Reopen Core Launcher."
        );
        self.stamp = Some(write_settings(&self.path, &next)?);
        self.data = next;
        Ok(())
    }
}

pub(crate) fn valid_name(name: &str) -> Result<String> {
    let text = name.trim();
    ensure!(
        !text.is_empty() && text.chars().count() <= 128 && !text.chars().any(char::is_control),
        "Enter a name of 1–128 characters"
    );
    Ok(text.into())
}

impl Instance {
    // A missing or expired invite must never change the launch mode.
    pub fn is_standalone(&self) -> bool {
        self.kind == Kind::Client
            && self.extra.get("clientMode").and_then(Value::as_str) == Some("standalone")
    }
    pub(crate) fn standalone(name: &str, path: &Path) -> Result<Self> {
        let mut item = Self::new(Kind::Client, name, path)?;
        item.extra.insert("clientMode".into(), "standalone".into());
        Ok(item)
    }

    pub fn new(kind: Kind, name: &str, path: &Path) -> Result<Self> {
        let prefix = match kind {
            Kind::Server => "server",
            Kind::Client => "client",
        };
        let id = format!("{prefix}-{}", Uuid::new_v4());
        Ok(Self {
            kind,
            blocked: false,
            name: valid_name(name)?,
            path: Root::open(path)?.path().into(),
            id,
            extra: Extras::default(),
        })
    }
    pub(crate) fn base_root(&self) -> Result<Root> {
        ensure!(!self.blocked, "{}", recovery::BLOCK);
        Root::open(&self.path)
    }
}

impl Data {
    pub fn validate(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for row in &self.instances {
            ensure!(
                !row.id.trim().is_empty() && ids.insert(&row.id),
                "Duplicate or empty instance ID"
            );
            ensure!(row.path.is_absolute(), "Invalid folder for {}", row.name);
        }
        Ok(())
    }
    pub fn selected(&self) -> Option<&Instance> {
        self.instances
            .iter()
            .find(|i| Some(&i.id) == self.current_instance_id.as_ref())
            .or_else(|| {
                self.instances.iter().find(|i| {
                    i.kind == Kind::Server && Some(&i.path) == self.last_server_path.as_ref()
                })
            })
            .or_else(|| self.instances.first())
    }
    pub fn index(&self, id: &str) -> Result<usize> {
        self.instances
            .iter()
            .position(|i| i.id == id)
            .context("Instance is no longer registered")
    }
    pub fn select(&mut self, id: &str) -> Result<()> {
        let instance = &self.instances[self.index(id)?];
        if instance.kind == Kind::Server {
            self.last_server_path = Some(instance.path.clone());
        }
        self.current_instance_id = Some(id.into());
        Ok(())
    }
    pub fn register(&mut self, i: Instance) -> Result<()> {
        if let Some(existing) = self
            .instances
            .iter()
            .find(|other| other.kind == i.kind && other.path == i.path)
        {
            return self.select(&existing.id.clone());
        }
        let id = i.id.clone();
        self.instances.push(i);
        self.select(&id)
    }
    pub fn rename(&mut self, id: &str, name: &str) -> Result<()> {
        let index = self.index(id)?;
        let item = &mut self.instances[index];
        item.name = valid_name(name)?;
        if item.kind == Kind::Client {
            item.extra
                .insert("clientName".into(), item.name.clone().into());
        }
        Ok(())
    }
    pub fn reorder(&mut self, id: &str, index: usize) -> Result<()> {
        ensure!(index < self.instances.len(), "Position outside list");
        let src = self.index(id)?;
        let item = self.instances.remove(src);
        self.instances.insert(index, item);
        Ok(())
    }
    pub fn forget(&mut self, id: &str) -> Result<()> {
        let index = self.index(id)?;
        let item = self.instances.remove(index);
        if self.current_instance_id.as_deref() == Some(id) {
            self.current_instance_id = None;
        }
        if item.kind == Kind::Server && self.last_server_path.as_ref() == Some(&item.path) {
            self.last_server_path = self
                .instances
                .iter()
                .find(|i| i.kind == Kind::Server)
                .map(|i| i.path.clone());
        }
        Ok(())
    }
}

impl Default for Restart {
    fn default() -> Self {
        Self {
            enabled: false,
            delay: 10,
            max_crashes: 3,
            extra: Extras::new(),
        }
    }
}

impl Default for Server {
    fn default() -> Self {
        Self {
            stamp: None,
            damaged: false,
            content_revision: 0,
            version: None,
            loader: None,
            loader_version: None,
            port: 25565,
            management_port: 8080,
            max_ram: 4,
            auto_start_minecraft: false,
            auto_start_management: false,
            auto_restart: Restart::default(),
            network_access: "pack-default".into(),
            management_invite_host: String::new(),
            allow_server_downloads: true,
            extra: Extras::new(),
        }
    }
}

pub const SERVER_CONFIG: &str = ".minecraft-core.json";
pub const CLIENT_CONFIG: &str = "client-config.json";

impl Server {
    /// Check the saved setting at the file boundary. Legacy JSON without a
    /// switch retains its behavior. Missing, damaged or unreadable JSON grants
    /// no access, including while a settings change is being recovered.
    pub(crate) fn downloads_enabled(root: &Root) -> bool {
        root.child(SERVER_CONFIG)
            .and_then(|path| SettingsFile::open(&path)?.read::<Option<Self>>())
            .is_ok_and(|config| config.is_some_and(|c| c.allow_server_downloads))
    }

    pub fn load(root: &Root) -> Result<Self> {
        let path = root.child(SERVER_CONFIG)?;
        let settings = SettingsFile::open(&path)?;
        let stamp = settings.stamp();
        let (mut server, damaged) = settings.legacy::<Self>()?;
        if damaged {
            ensure!(
                !root.child(crate::install::MANAGED)?.try_exists()?
                    && !crate::transaction::needs_recovery(root)?,
                "Recover the managed server settings before opening this instance"
            );
        }
        server.stamp = stamp;
        server.damaged = damaged;
        if server.stamp.is_none() || damaged {
            crate::install::discover(root, &mut server)?;
            // A new, empty instance keeps the default. If an existing server
            // lost its settings, unrelated saves must not reopen file access.
            if damaged
                || server.version.is_some()
                || root.child("client")?.is_dir()
                || root.child("server.properties")?.is_file()
                || root.child("server.jar")?.is_file()
            {
                server.allow_server_downloads = false;
            }
        }
        if server.loader.is_none() {
            if let Some(fabric) = server
                .extra
                .get("fabric")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                server.loader = Some("fabric".into());
                server.loader_version = Some(fabric.into());
            } else if root.child("fabric-server-launch.jar")?.is_file() {
                server.loader = Some("fabric".into());
            }
        }
        Ok(server)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.port != 0 && self.management_port != 0 && self.port != self.management_port,
            "Choose two different ports between 1 and 65535"
        );
        ensure!((1..=1024).contains(&self.max_ram), "Invalid RAM allocation");
        ensure!(
            matches!(self.network_access.as_str(), "pack-default" | "loopback"),
            "Invalid network policy"
        );
        Ok(())
    }
    pub fn next(&self, root: &Root) -> Result<Self> {
        self.validate()?;
        let path = root.child(SERVER_CONFIG)?;
        ensure!(
            fingerprint(&path)? == self.stamp,
            "Settings were updated. Reload before saving."
        );
        let mut next = self.clone();
        next.content_revision = self
            .content_revision
            .checked_add(1)
            .context("Revision overflow")?;
        Ok(next)
    }
    fn preserve(&self, root: &Root) -> Result<()> {
        if self.damaged {
            crate::storage::preserve_unreadable(root, SERVER_CONFIG, self.stamp.as_deref())?;
        }
        Ok(())
    }
    pub(crate) fn stage(&self, root: &Root, batch: &mut crate::transaction::Batch) -> Result<()> {
        self.preserve(root)?;
        batch.json(SERVER_CONFIG, self)
    }
    pub fn save(&mut self, root: &Root) -> Result<()> {
        let _write = crate::transaction::writer(root)?;
        let _lock = root.guard(".minecraft-core-settings.lock")?;
        let path = root.child(SERVER_CONFIG)?;
        let mut next = self.next(root)?;
        next.preserve(root)?;
        next.damaged = false;
        next.stamp = Some(write_settings(&path, &next)?);
        *self = next;
        Ok(())
    }
    pub fn loader_name(&self) -> &str {
        match self.loader.as_deref().unwrap_or("vanilla") {
            "neo-forge" | "neo_forge" | "neo.forge" | "neoForge" => "neoforge",
            "quilt-loader" | "quiltloader" => "quilt",
            "fabricloader" | "fabric-loader" | "fabric_mc" => "fabric",
            "forge-loader" | "forge_client" => "forge",
            "" => "vanilla",
            other => other,
        }
    }
}

/// Never treat a system directory, a user profile or its standard folders as
/// an instance, even if a game configuration has been copied into it.
fn check_dedicated_folder(path: &Path) -> Result<()> {
    for key in [
        "WINDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "PROGRAMDATA",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "HOME",
    ] {
        if let Some(value) = std::env::var_os(key) {
            let folder = Path::new(&value);
            ensure!(
                !folder.starts_with(path) && !crate::storage::same_path(path, folder),
                "Protected folder"
            );
            if matches!(key, "USERPROFILE" | "HOME") {
                for name in [
                    "Desktop",
                    "Documents",
                    "Downloads",
                    "Pictures",
                    "Videos",
                    "Music",
                ] {
                    ensure!(
                        !crate::storage::same_path(path, &folder.join(name)),
                        "Protected folder"
                    );
                }
            }
        }
    }
    ensure!(
        !std::env::current_exe()?.starts_with(path),
        "This folder contains the application"
    );
    Ok(())
}

impl Profile {
    /// Include every registered instance in the folder. Older clients could
    /// share a directory with a server. Permanent deletion requires a single
    /// dedicated folder and separate proof that this launcher created it.
    pub fn removal_set(&self, id: &str) -> Result<Vec<Instance>> {
        let item = &self.data.instances[self.data.index(id)?];
        let root = item.base_root()?;
        let path = root.path();
        ensure!(
            path.parent().is_some_and(|p| p.parent().is_some()),
            "Choose a dedicated instance folder"
        );
        ensure!(
            item.path == path && !super::storage::overlaps(path, self.root.path()),
            "Cannot remove the profile folder or a linked folder"
        );
        check_dedicated_folder(path)?;
        let config = if item.kind == Kind::Server {
            SERVER_CONFIG
        } else {
            CLIENT_CONFIG
        };
        ensure!(
            root.child(config)?.is_file(),
            "This folder is not a recognized instance. Remove the registration only."
        );
        let mut affected = vec![item.clone()];
        for other in &self.data.instances {
            if other.id == id || !super::storage::overlaps(path, &other.path) {
                continue;
            }
            ensure!(
                item.kind == Kind::Client
                    && other.kind == Kind::Server
                    && other.path.starts_with(path)
                    && other.root()?.path() == other.path,
                "The folder overlaps {}",
                other.name
            );
            affected.push(other.clone());
        }
        Ok(affected)
    }
    pub fn remove_with_files(&mut self, id: &str) -> Result<PathBuf> {
        let item = self.data.instances[self.data.index(id)?].clone();
        self.move_reviewed(&[item])
    }
    pub(crate) fn move_reviewed(&mut self, reviewed: &[Instance]) -> Result<PathBuf> {
        let item = reviewed.first().context("Select an instance")?;
        let affected = self.removal_set(&item.id)?;
        ensure!(
            reviewed.len() == affected.len()
                && reviewed.iter().zip(&affected).all(|(a, b)| {
                    a.id == b.id
                        && a.kind == b.kind
                        && a.name == b.name
                        && a.path == b.path
                        && a.extra == b.extra
                }),
            "The affected instances changed. Review removal again."
        );
        let _guards = removal_guards(&affected)?;
        let path = &item.path;
        let parent = path.parent().context("Select a dedicated folder")?;
        let target = parent.join(format!(
            "Core Launcher - removed {}",
            Uuid::new_v4().simple()
        ));
        ensure!(!target.try_exists()?, "Destination exists");
        // Windows rejects moving a directory with open file handles. The
        // hub still owns the service registry throughout the atomic rename.
        #[cfg(windows)]
        drop(_guards);
        fs::rename(path, &target).context("Close other programs using this instance folder")?;
        if let Err(error) = self.edit(|data| {
            for entry in &affected {
                data.forget(&entry.id)?;
            }
            Ok(())
        }) {
            fs::rename(&target, path).with_context(|| {
                format!(
                    "Restore the saved folder manually from {}",
                    target.display()
                )
            })?;
            return Err(error);
        }
        Ok(target)
    }
}

fn removal_guards(affected: &[Instance]) -> Result<Vec<File>> {
    let mut guards = Vec::new();
    let mut locked = HashSet::new();
    for instance in affected {
        for root in instance.installation_roots()? {
            if locked.insert(root.path().to_path_buf()) {
                for name in ["runtime", "write", "backup", "settings", "java"] {
                    guards.push(root.guard(&format!(".minecraft-core-{name}.lock"))?);
                }
                ensure!(
                    !crate::transaction::needs_recovery(&root)?
                        && !root.child(crate::client::PENDING)?.try_exists()?,
                    "Complete recovery before moving or removing files"
                );
            }
            if instance.kind == Kind::Server || root.child(SERVER_CONFIG)?.is_file() {
                crate::backup::assert_world_idle(&root)?;
            }
        }
    }
    Ok(guards)
}

#[cfg(all(test, windows, feature = "desktop"))]
fn test_junction(junction: &Path, target: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let status = std::process::Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe")
    )
    .creation_flags(0x08000000)
    .args(["-NoProfile", "-NonInteractive", "-Command",
        "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_TARGET | Out-Null"])
    .env("TEST_LINK", junction)
    .env("TEST_TARGET", target)
    .status()?;
    assert!(status.success());
    Ok(())
}
