//! The profile owns the account and worlds. Each runtime keeps its own
//! mods, settings and game files. Only Minecraft converts world formats.
#[cfg(feature = "desktop")]
mod worlds;
use super::*;
#[cfg(feature = "desktop")]
use crate::{control::Client, transaction};
use crate::{packs::personal::Origin, runtime::Runtime};

const LIBRARY: &str = "versionLibrary";
const FOLDER: &str = ".core-versions";
const PENDING: &str = "pendingWorldMove";
#[cfg(feature = "desktop")]
const VERSION_ID: &str = "versionFolderId";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Version {
    // None identifies the original game in the registered folder.
    folder: Option<Uuid>,
    pub runtime: Runtime,
    pub pack: Option<Origin>,
}

#[derive(Default, Serialize, Deserialize)]
struct Library {
    active: Option<Version>,
    saved: Vec<Version>,
}

impl Library {
    fn key(&self) -> Option<Uuid> {
        self.active.as_ref().and_then(|v| v.folder)
    }
}

fn relative(id: Uuid) -> String {
    format!("{FOLDER}/{}", id.simple())
}

impl Instance {
    fn library(&self) -> Result<Library> {
        if !self.is_standalone() {
            return Ok(Library::default());
        }
        let Some(value) = self.extra.get(LIBRARY) else {
            return Ok(Library::default());
        };
        let book: Library = Library::deserialize(value).context("Cannot read saved versions")?;
        let mut ids = HashSet::from([book.key()]);
        ensure!(
            book.saved.iter().all(|v| ids.insert(v.folder)) && ids.contains(&None),
            "Invalid saved version folders"
        );
        Ok(book)
    }

    // Only a UUID may select a child of the fixed versions directory.
    // Settings never supply an arbitrary path to launch, open or move.
    pub(crate) fn game_path(&self) -> Result<PathBuf> {
        Ok(match self.library()?.key() {
            Some(id) => self.path.join(FOLDER).join(id.simple().to_string()),
            None => self.path.clone(),
        })
    }

    fn version_root(&self, key: Option<Uuid>) -> Result<Root> {
        let base = self.base_root()?;
        let Some(id) = key else { return Ok(base) };
        let path = base.child(&relative(id))?;
        let game = Root::open(&path)
            .context("This version's folder is missing. Restore it or choose another version.")?;
        ensure!(game.path() == path, "The game folder has moved.");
        Ok(game)
    }

    pub fn root(&self) -> Result<Root> {
        ensure!(
            !self.extra.contains_key("pendingClientMove"),
            "A folder move was interrupted. Reconnect the drive and reopen this profile."
        );
        ensure!(
            !self.extra.contains_key(PENDING),
            "A world switch was interrupted. Resolve the saves conflict before playing."
        );
        self.version_root(self.library()?.key())
    }

    pub(super) fn installation_roots(&self) -> Result<Vec<Root>> {
        let book = self.library()?;
        std::iter::once(book.key())
            .chain(book.saved.into_iter().map(|v| v.folder))
            .map(|id| self.version_root(id))
            .collect()
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn saved_versions(&self) -> Result<Vec<Version>> {
        Ok(self.library()?.saved)
    }

    /// Rebuild the picker when the user explicitly opens a previously
    /// unregistered or recovered folder. Reopen the game holding its saves.
    #[cfg(feature = "desktop")]
    pub(crate) fn reopen_standalone(name: &str, root: &Root, client: &Client) -> Result<Self> {
        let mut item = Self::standalone(name, root.path())?;
        let runtime = client.local_runtime(&item)?;
        let directory = root.child(FOLDER)?;
        if !directory.is_dir() {
            return Ok(item);
        }
        let mut book = Library::default();
        for entry in fs::read_dir(directory)? {
            let name = entry?.file_name();
            let Some(text) = name.to_str() else { continue };
            let Ok(id) = Uuid::parse_str(text) else {
                continue;
            };
            if id.simple().to_string() != text {
                continue;
            }
            // A partial installation or a copied folder with the wrong ID
            // must not hide the other saves, or become a launch target.
            let Some(version) = item.read_saved_version(id, text) else {
                continue;
            };
            let compatible = match (&client.personal_pack, &version.pack) {
                (None, None) => true,
                (Some(current), Some(next)) => {
                    Version::check_pack(current, &book.saved, next).is_ok()
                }
                _ => false,
            };
            if compatible {
                book.saved.push(version);
            }
        }
        if !book.saved.is_empty() {
            if !worlds::has_saves(root)?
                && let Some((index, _)) = item.previous_worlds(&book.saved)?
            {
                book.active = Some(book.saved.remove(index));
                book.saved.insert(
                    0,
                    Version {
                        folder: None,
                        runtime,
                        pack: client.personal_pack.clone(),
                    },
                );
            }
            item.extra
                .insert(LIBRARY.to_owned(), serde_json::to_value(book)?);
        }
        Ok(item)
    }

    #[cfg(feature = "desktop")]
    fn read_saved_version(&self, id: Uuid, name: &str) -> Option<Version> {
        let root = self.version_root(Some(id)).ok()?;
        let config = Client::load(&root).ok()?;
        if config.extra.get(VERSION_ID)?.as_str()? != name {
            return None;
        }
        let child = Self::standalone(&self.name, root.path()).ok()?;
        Some(Version {
            folder: Some(id),
            runtime: config.local_runtime(&child).ok()?,
            pack: config.personal_pack,
        })
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn original_version(&self) -> Option<Version> {
        self.saved_versions()
            .ok()?
            .into_iter()
            .find(|v| v.folder.is_none())
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn folder_missing(&self) -> bool {
        self.game_path()
            .is_ok_and(|path| matches!(path.try_exists(), Ok(false)))
    }
}

#[cfg(feature = "desktop")]
impl Version {
    pub(crate) fn check_pack(current: &Origin, saved: &[Version], next: &Origin) -> Result<()> {
        ensure!(
            current.accepts(next)
                && saved
                    .iter()
                    .all(|v| v.pack.as_ref().is_some_and(|saved| saved.accepts(next))),
            "Choose a release from the original project."
        );
        ensure!(
            !current.same_release(next),
            "You’re already using this release."
        );
        ensure!(
            !saved.iter().any(|v| v
                .pack
                .as_ref()
                .is_some_and(|saved| saved.same_release(next))),
            "This release is already saved. Return to Pack versions to switch back."
        );
        Ok(())
    }
}

#[cfg(feature = "desktop")]
pub(crate) struct NewVersion {
    target: Version,
    folder: tempfile::TempDir,
}

#[cfg(feature = "desktop")]
impl NewVersion {
    fn create(item: &Instance, runtime: Runtime, pack: Option<Origin>) -> Result<Self> {
        ensure!(item.is_standalone(), "This profile follows its server.");
        runtime.validate()?;
        let id = Uuid::new_v4();
        let dir = item.base_root()?.dir(FOLDER)?;
        let folder = tempfile::Builder::new()
            .prefix(&id.simple().to_string())
            .rand_bytes(0)
            .tempdir_in(dir.path())?;
        Ok(Self {
            target: Version {
                folder: Some(id),
                runtime,
                pack,
            },
            folder,
        })
    }

    pub(crate) fn pack(
        item: &Instance,
        config: &Client,
        personal: &crate::packs::personal::Personal,
    ) -> Result<Self> {
        config.local_runtime(item)?;
        let origin = personal.origin();
        let current = config
            .personal_pack
            .as_ref()
            .context("Select a personal modpack first.")?;
        Version::check_pack(current, &item.saved_versions()?, &origin)?;
        let selected = personal.selected();
        let runtime = selected
            .bundle
            .runtime
            .clone()
            .context("Missing Minecraft version.")?;
        selected.source.fingerprint(&runtime, &[])?;
        Self::create(item, runtime, Some(origin))
    }

    pub(crate) fn root(&self) -> Result<Root> {
        let root = Root::open(self.folder.path())?;
        ensure!(
            root.path() == self.folder.path(),
            "The destination changed."
        );
        Ok(root)
    }

    pub(crate) fn config(&self, item: &Instance, old: &Client) -> Client {
        let mut client = Client::standalone(&item.name, self.target.runtime.clone());
        client.max_memory = old.max_memory;
        client.show_console = old.show_console;
        if let Some(id) = self.target.folder {
            client
                .extra
                .insert(VERSION_ID.to_owned(), id.simple().to_string().into());
        }
        client
    }

    pub(crate) fn publish(
        self,
        profile: &mut Profile,
        item: &Instance,
        config: &Client,
    ) -> Result<()> {
        profile.activate_version(item, config, &self.target, Some(self.folder))
    }
}

#[cfg(feature = "desktop")]
impl Profile {
    fn inspect_version(&self, item: &Instance, config: &Client) -> Result<(Version, File, File)> {
        let root = item.root()?;
        self.check_folder(&root, Kind::Client)?;
        let runtime_guard = root.guard(".minecraft-core-runtime.lock")?;
        let write_guard = transaction::writer(&root)?;
        let version = Version {
            folder: item.library()?.key(),
            runtime: config.local_runtime(item)?,
            pack: config.personal_pack.clone(),
        };
        Ok((version, runtime_guard, write_guard))
    }

    pub(crate) fn use_version(
        &mut self,
        item: &Instance,
        config: &Client,
        target: &Version,
    ) -> Result<()> {
        self.activate_version(item, config, target, None)
    }

    /// Hold both game and writer locks across the save move and profile edit.
    fn activate_version(
        &mut self,
        item: &Instance,
        config: &Client,
        target: &Version,
        staged: Option<tempfile::TempDir>,
    ) -> Result<()> {
        let index = self.data.index(&item.id)?;
        let original = &self.data.instances[index];
        ensure!(
            item.is_standalone()
                && original.is_standalone()
                && original.path == item.path
                && original.extra == item.extra
                && original.name == item.name
                && !original.blocked,
            "Profile changed. Reopen it before switching versions."
        );
        let mut book = item.library()?;
        let _guards;
        let missing = item.folder_missing();
        let from = if missing {
            // If a child disappeared, preserve its record and let the user
            // explicitly return to the verified original. Never recreate it.
            let key = book
                .key()
                .context("Restore the missing game folder first.")?;
            ensure!(
                target.folder.is_none()
                    && !item.base_root()?.child(&relative(key))?.try_exists()?,
                "Check the profile folder again."
            );
            book.active.take().context("Missing version details")?
        } else {
            let (checked, game, writer) = self.inspect_version(item, config)?;
            _guards = (game, writer);
            ensure!(
                book.active.as_ref().is_none_or(|v| v == &checked),
                "This version was changed outside Core Launcher. Check the game files first."
            );
            checked
        };
        ensure!(
            from.folder != target.folder
                && match (&from.pack, &target.pack) {
                    (None, None) => true,
                    (Some(previous), Some(next)) => previous.accepts(next),
                    _ => false,
                },
            "Choose another version of this profile."
        );
        if let Some(index) = book.saved.iter().position(|v| v.folder == target.folder) {
            ensure!(
                staged.is_none() && book.saved.remove(index) == *target,
                "The saved version changed."
            );
        } else {
            ensure!(
                staged.is_some() && target.folder.is_some(),
                "Unknown game folder."
            );
        }
        book.active = Some(target.clone());
        book.saved.insert(0, from);
        let mut next = item.clone();
        next.extra
            .insert(LIBRARY.to_string(), serde_json::to_value(book)?);
        let root = next.root()?;
        ensure!(
            staged
                .as_ref()
                .is_none_or(|temp| temp.path() == root.path()),
            "The installation folder changed."
        );
        let (actual, _other_game, _other_writer) =
            self.inspect_version(&next, &Client::load(&root)?)?;
        ensure!(
            &actual == target,
            "The saved version changed on disk. Check its files first."
        );
        let source = if missing { None } else { item.worlds()? };
        self.commit_version(index, next, source, &root, staged)
    }

    pub(crate) fn switch_runtime(
        &mut self,
        item: &Instance,
        config: &Client,
        runtime: Runtime,
    ) -> Result<()> {
        runtime.validate()?;
        ensure!(
            matches!(
                runtime.loader_family.as_str(),
                "vanilla" | "fabric" | "forge"
            ),
            "Choose a supported mod loader."
        );
        ensure!(
            config.personal_pack.is_none(),
            "Choose a modpack release instead."
        );
        let current = config.local_runtime(item)?;
        ensure!(current != runtime, "This version is already selected.");
        if let Some(saved) = item
            .saved_versions()?
            .into_iter()
            .find(|v| v.runtime == runtime && v.pack.is_none())
        {
            return self.use_version(item, config, &saved);
        }
        let new = NewVersion::create(item, runtime, None)?;
        new.config(item, config).save(&new.root()?)?;
        new.publish(self, item, config)
    }
}
