//! New games have a proposed parent and a name. An explicitly opened folder
//! is an exact path, even if the user later edits its display name.
use super::*;
use crate::profile::ownership::FolderId;
use crate::storage::{optional_meta, overlaps, simple_name};
use std::fs;

pub(super) struct Prepared {
    path: PathBuf,
    created: Option<std::time::SystemTime>,
    identity: Option<FolderId>,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        // Review can be abandoned. Only discard our still-empty leaf, never
        // recurse, remove a user's chosen directory or touch a replaced link.
        if let Some(time) = self.created
            && optional_meta(&self.path)
                .ok()
                .flatten()
                .is_some_and(|m| m.is_dir() && m.created().ok() == Some(time))
        {
            let _ = fs::remove_dir(&self.path);
        }
    }
}

pub(super) const GAME_FOLDER: &str = if crate::update::enabled() {
    "Core Launcher"
} else if ALPHA.is_some() {
    "Core Launcher Alpha"
} else {
    "Core Launcher Preview"
};

fn game_directory(profile: &Path) -> PathBuf {
    if let (Some(roaming), Some(local)) = (
        std::env::var_os("APPDATA"),
        std::env::var_os("LOCALAPPDATA"),
    ) {
        let normal = PathBuf::from(roaming).join(native::PROFILE);
        if profile == normal || dunce::canonicalize(&normal).as_deref().ok() == Some(profile) {
            return PathBuf::from(local).join(GAME_FOLDER);
        }
    }
    // Custom --profile sessions must never create production instances.
    let mut sibling = profile.file_name().unwrap_or_default().to_os_string();
    sibling.push(" Instances");
    profile.with_file_name(sibling)
}

#[test]
fn normal_launch_keeps_game_downloads_in_local_appdata_by_channel() {
    let normal = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join(native::PROFILE);
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    let expected = match native::PROFILE {
        "Minecraft Core Rust" => "Core Launcher",
        "Core Launcher Alpha" => "Core Launcher Alpha",
        "Minecraft Core Rust Preview" => "Core Launcher Preview",
        _ => panic!("Unknown launcher channel"),
    };
    assert_eq!(game_directory(&normal), local.join(expected));
}

// The parent may be an entire drive. Only the named child can ever become
// an instance root with file management and removal actions.
fn existing_parent(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Choose a game location.");
    let parent = dunce::canonicalize(path).context(
        "This location is unavailable. Reconnect the drive or choose a different folder.",
    )?;
    ensure!(parent.is_dir(), "Choose a folder for game files.");
    Ok(parent)
}

fn folder_name(name: &str) -> Result<String> {
    let name = crate::profile::valid_name(name)?;
    ensure!(
        !name.contains(';') && simple_name(&name).is_ok(),
        "Choose a valid Windows folder name without special characters or a trailing dot."
    );
    Ok(name)
}

impl Wizard {
    pub(in crate::desktop) fn record_created_folder(&self, item: &mut Instance) {
        if let Some(prepared) = &self.prepared
            && item.path == prepared.path
        {
            item.record_creation(prepared.identity.as_ref());
        }
    }

    pub(in crate::desktop) fn destination(&self) -> Result<PathBuf> {
        if let Some(path) = &self.folder {
            crate::profile::valid_name(&self.name)?;
            return Ok(path.clone());
        }
        let parent = self
            .custom_parent
            .as_ref()
            .or(self.parent.as_ref())
            .context("Choose a location first.")?;
        Ok(parent.join(folder_name(&self.name)?))
    }
    pub(in crate::desktop) fn reset_destination(&mut self) {
        self.folder = None;
        self.prepared = None;
        self.client_stamp = None;
        self.paired = None;
        self.connection_log.clear();
        self.connection_error = None;
    }
    pub(in crate::desktop) fn set_parent(&mut self, path: Option<PathBuf>) -> Result<()> {
        let next = path.as_deref().map(existing_parent).transpose()?;
        if self.folder.is_some() && self.prepared.is_none() {
            // The EULA may have come from the previously opened folder.
            self.accept = false;
        }
        self.reset_destination();
        self.custom_parent = next;
        Ok(())
    }
}

impl Desktop {
    pub(super) fn default_parent(&self, kind: Kind) -> PathBuf {
        game_directory(self.profile.root.path()).join(match kind {
            Kind::Server => "Servers",
            Kind::Client => "Clients",
        })
    }

    pub(in crate::desktop) fn suggest_destination(&mut self, kind: Kind, label: &str) {
        let parent = self.default_parent(kind);
        let label = label
            .trim()
            .chars()
            .map(|ch| {
                if ch.is_control() || "<>:\"/\\|?*;".contains(ch) {
                    '-'
                } else {
                    ch
                }
            })
            .take(80)
            .collect::<String>();
        let stem = folder_name(label.trim_end_matches([' ', '.'])).unwrap_or_else(|_| match kind {
            Kind::Server => "My server".into(),
            Kind::Client => "Minecraft".into(),
        });
        let base = self.setup.custom_parent.as_ref().unwrap_or(&parent);
        let mut name = stem.clone();
        for i in 2..=1000 {
            let path = base.join(&name);
            if !path.try_exists().unwrap_or(false)
                && !self
                    .profile
                    .data
                    .instances
                    .iter()
                    .any(|other| other.path == path)
            {
                break;
            }
            name = format!("{stem} {i}");
        }
        self.setup.parent = Some(parent);
        self.setup.name = name;
    }

    pub(in crate::desktop) fn prepare_setup(&mut self, page: Page) {
        match page {
            Page::Standalone => self.suggest_destination(Kind::Client, "Minecraft"),
            Page::ClientSetup => {
                self.suggest_destination(Kind::Client, "My client");
                self.setup.suggested_player = self.saved_player();
                return;
            }
            Page::Custom => {
                self.suggest_destination(Kind::Server, "My server");
                let mut config = Server::default();
                self.suggest_ports(&mut config);
                self.setup.config = config;
            }
            _ => return,
        }
        self.setup.focus_name = true;
        self.get_versions();
    }

    fn check_location(&self, path: &Path) -> Result<()> {
        ensure!(
            path.is_absolute() && !path.to_string_lossy().contains(';'),
            "Choose a location without a semicolon."
        );
        ensure!(
            !overlaps(path, self.profile.root.path()),
            "Choose a location outside the launcher settings."
        );
        for item in &self.profile.data.instances {
            ensure!(
                !overlaps(path, &item.path),
                "Choose a separate folder from {}.",
                item.name
            );
        }
        Ok(())
    }

    pub(super) fn validate_destination(&self, kind: Kind) -> Result<PathBuf> {
        let path = self.setup.destination()?;
        if self.setup.folder.is_some() {
            let root = Root::open(&path)?;
            ensure!(root.path() == path, "The folder changed. Choose it again.");
            self.profile.check_folder(&root, kind)?;
            return Ok(path);
        }
        self.check_location(&path)?;
        ensure!(
            optional_meta(&path)?.is_none(),
            "That folder already exists. Change the name or location."
        );
        let parent = path.parent().context("Choose a game location.")?;
        if self.setup.custom_parent.is_some() {
            ensure!(
                existing_parent(parent)? == parent,
                "The location changed. Choose it again."
            );
        }
        for dir in parent.ancestors() {
            if let Some(meta) = optional_meta(dir)? {
                ensure!(meta.is_dir(), "Choose a folder for game files.");
                break;
            }
        }
        Ok(path)
    }

    // Personal packs populate a private sibling directory before the new
    // folder becomes visible. Leave the final path unclaimed until then.
    pub(in crate::desktop) fn new_destination(&self, kind: Kind) -> Result<PathBuf> {
        ensure!(self.setup.folder.is_none(), "Choose a new folder.");
        let path = self.validate_destination(kind)?;
        let parent = path.parent().context("Choose a game location.")?;
        if self.setup.custom_parent.is_none() {
            fs::create_dir_all(parent)?;
        }
        let canonical = existing_parent(parent)?.join(folder_name(&self.setup.name)?);
        ensure!(canonical == path, "The location changed. Choose it again.");
        self.check_location(&canonical)?;
        Ok(canonical)
    }

    pub(in crate::desktop) fn ensure_destination(&mut self, kind: Kind) -> Result<()> {
        if self.setup.folder.is_some() {
            self.validate_destination(kind)?;
            return Ok(());
        }
        let canonical = self.new_destination(kind)?;
        fs::create_dir(&canonical).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                anyhow::anyhow!("That folder already exists. Change the name or location.")
            } else {
                anyhow::Error::from(e).context("Could not create this folder.")
            }
        })?;
        let prepared = Prepared {
            path: canonical.clone(),
            created: fs::metadata(&canonical)?.created().ok(),
            identity: FolderId::read(&canonical).ok(),
        };
        let root = Root::open(&canonical)?;
        ensure!(
            root.path() == canonical && fs::read_dir(&canonical)?.next().is_none(),
            "Choose an empty game folder."
        );
        self.profile.check_folder(&root, kind)?;
        self.setup.prepared = Some(prepared);
        self.setup.folder = Some(canonical);
        Ok(())
    }

    pub(super) fn create_standalone(&mut self) -> Result<()> {
        ensure!(
            self.page == Page::Standalone && !self.busy(),
            "Finish setup before creating a profile."
        );
        let rt = self.setup.runtime()?;
        self.ensure_destination(Kind::Client)?;
        let item = Instance::standalone(&self.setup.name, &self.setup.destination()?)?;
        let root = item.root()?;
        ensure!(
            fs::read_dir(root.path())?.next().is_none(),
            "Use a new folder for this profile."
        );
        control::Client::standalone(&item.name, rt).save(&root)?;
        self.register_setup(item)
    }
}
