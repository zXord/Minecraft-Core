//! The Windows uninstaller can only remove the items from its own review.
//! Neither a directory name nor a row in the profile list establishes ownership.
use super::{ownership::FolderId, *};
use crate::storage::{linked, optional_meta, overlaps};

const DATA: &[&str] = &[
    "accounts",
    "cache",
    "client-packs",
    "identities",
    "logs",
    "modpack-lifecycle",
    "rust-pack-jobs",
    "updates",
    "config",
];

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Choices {
    pub data: bool,
    pub games: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Folder {
    path: PathBuf,
    identity: FolderId,
}

pub(crate) struct Review {
    profile: Option<Profile>,
    folders: Vec<Folder>,
    pub games: Vec<Instance>,
    pub kept: usize,
    pub host_keys: bool,
}

fn has_host_keys(profile: &Profile) -> Result<bool> {
    let dir = profile.root.child("identities")?;
    if dir.try_exists()? {
        for file in fs::read_dir(dir)? {
            if file?
                .path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn app_folders(profile: &Profile) -> Result<Vec<Folder>> {
    let root = &profile.root;
    let mut folders = Vec::new();
    for &name in DATA {
        let path = root.child(name)?;
        if optional_meta(&path)?.is_some() {
            ensure!(
                !profile
                    .data
                    .instances
                    .iter()
                    .any(|item| overlaps(&item.path, &path)),
                "A game is stored inside launcher data. Move it before removing data."
            );
            folders.push(Folder {
                identity: FolderId::read(&path)?,
                path,
            });
        }
    }
    Ok(folders)
}

fn owned(profile: &Profile, item: &Instance) -> Result<Folder> {
    let identity = item.created_folder()?;
    ensure!(
        profile.removal_set(&item.id)?.len() == 1,
        "Shared instance folder."
    );
    Ok(Folder {
        path: item.path.clone(),
        identity,
    })
}

impl Review {
    pub fn inspect(path: &Path) -> Result<Self> {
        let mut review = Self {
            profile: None,
            folders: vec![],
            games: vec![],
            kept: 0,
            host_keys: false,
        };
        if optional_meta(path)?.is_none() {
            return Ok(review);
        }
        FolderId::read(path)?;
        // Profile::open creates a lock and config directory for new profiles.
        // Looking at uninstall options must never adopt a same-named directory.
        let lock = Root::open(path)?.child("config/.rust-profile.lock")?;
        if !lock.is_file() {
            return Ok(review);
        }
        let profile = Profile::open(path)?;
        review.folders = app_folders(&profile)?;
        review.host_keys = has_host_keys(&profile)?;
        for item in &profile.data.instances {
            if owned(&profile, item).is_ok() {
                review.games.push(item.clone());
            } else {
                review.kept += 1;
            }
        }
        review.profile = Some(profile);
        Ok(review)
    }

    pub fn data_path(&self) -> Option<&Path> {
        self.profile.as_ref().map(|p| p.root.path())
    }

    /// Validate the entire selection before moving the first directory.
    fn targets(&self, choices: Choices) -> Result<Vec<Folder>> {
        let profile = self.profile.as_ref().context("No launcher data found.")?;
        ensure!(
            fingerprint(&profile.path)? == profile.stamp,
            "The profile list changed. Review it again."
        );
        let mut targets = Vec::new();
        if choices.games {
            ensure!(!self.games.is_empty(), "No verified game folders.");
            for item in &self.games {
                targets.push(owned(profile, item)?);
            }
            let version = env!("CARGO_PKG_VERSION");
            crate::update::install_ready(
                &profile.root,
                &self.games,
                version,
                version,
                false,
                false,
            )?;
        }
        if choices.data {
            ensure!(
                self.folders == app_folders(profile)? && self.host_keys == has_host_keys(profile)?,
                "The launcher data changed."
            );
            use crate::packs::operations::{Outcome, previous};
            ensure!(
                previous(&profile.root)?
                    .iter()
                    .all(|ticket| ticket.outcome != Outcome::Pending),
                "Check unfinished server setups in Core Launcher before removing data."
            );
            for name in ["modpack-lifecycle/active", "client-packs/transactions"] {
                let path = profile.root.child(name)?;
                ensure!(
                    !path.try_exists()? || fs::read_dir(&path)?.next().is_none(),
                    "Finish the interrupted modpack operation before removing data."
                );
            }
            targets.extend(self.folders.iter().cloned());
        }
        Ok(targets)
    }

    pub fn check(&self, choices: Choices) -> Result<()> {
        self.checked_targets(choices).map(drop)
    }

    fn checked_targets(&self, choices: Choices) -> Result<Vec<Folder>> {
        if choices == Choices::default() {
            return Ok(Vec::new());
        }
        let targets = self.targets(choices)?;
        for folder in &targets {
            // Never traverse a link or a junction, even inside a selected game.
            let data = self.folders.contains(folder);
            for entry in walkdir::WalkDir::new(&folder.path)
                .follow_links(false)
                .follow_root_links(false)
            {
                let entry = entry?;
                ensure!(
                    !linked(&entry.metadata()?),
                    "A linked file was found in {}. Files kept.",
                    folder.path.display()
                );
                #[cfg(windows)]
                check_removable(entry.path())?;
                let name = entry.file_name().to_string_lossy();
                if data {
                    ensure!(
                        ![CLIENT_CONFIG, SERVER_CONFIG, "level.dat", "saves"]
                            .iter()
                            .any(|protected| name.eq_ignore_ascii_case(protected)),
                        "Move game files out of launcher data before removing it."
                    );
                } else if name.eq_ignore_ascii_case("session.lock") && entry.file_type().is_file() {
                    File::open(entry.path())?
                        .try_lock_shared()
                        .context("Close the open world first.")?;
                }
            }
        }
        Ok(targets)
    }

    pub fn apply(mut self, choices: Choices) -> Result<()> {
        if choices == Choices::default() {
            return Ok(());
        }
        let targets = self.checked_targets(choices)?;
        let mut profile = self.profile.take().context("No launcher data.")?;
        let base = profile.root.path().to_owned();
        let mut parked = Vec::new();
        for folder in targets.iter().filter(|f| !self.folders.contains(f)) {
            parked.push(Parked::new(folder)?);
        }
        // A games-only uninstall keeps the preferences and the registrations
        // for every retained folder. All moves are reversible until commit.
        if !choices.data {
            profile.edit(|d| {
                for game in &self.games {
                    d.forget(&game.id)?;
                }
                Ok(())
            })?;
        }
        // Windows needs the profile lock closed to move the config folder.
        drop(profile);
        for folder in targets.iter().filter(|f| self.folders.contains(f)) {
            parked.push(Parked::new(folder)?);
        }
        for dir in parked {
            dir.delete()?;
        }
        if choices.data {
            // Ignore a non-empty parent. Files outside the allowlist stay put.
            let _ = fs::remove_dir(base);
        }
        Ok(())
    }
}

// Request the right to delete, without marking anything for deletion. A
// handle held without FILE_SHARE_DELETE otherwise fails too late, after
// earlier folders could already have been removed.
#[cfg(windows)]
fn check_removable(path: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    fs::OpenOptions::new()
        .access_mode(DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .with_context(|| format!("Close programs using {}", path.display()))?;
    Ok(())
}

/// A failed move restores every previously staged folder. No recursive delete
/// is ever run on a configured path or on a parent containing other games.
struct Parked<'a> {
    folder: &'a Folder,
    temp: PathBuf,
    committed: bool,
}

impl<'a> Parked<'a> {
    fn new(folder: &'a Folder) -> Result<Self> {
        let parent = folder.path.parent().context("Missing parent")?;
        let temp = parent.join(format!(".core-removal-{}", Uuid::new_v4()));
        ensure!(
            FolderId::read(&folder.path)? == folder.identity && optional_meta(&temp)?.is_none(),
            "A folder changed since review."
        );
        fs::rename(&folder.path, &temp)
            .with_context(|| format!("Close programs using {}", folder.path.display()))?;
        let parked = Self {
            folder,
            temp,
            committed: false,
        };
        parked.verify()?;
        Ok(parked)
    }
    fn verify(&self) -> Result<()> {
        ensure!(
            FolderId::read(&self.temp)? == self.folder.identity,
            "Folder changed during removal."
        );
        Ok(())
    }
    fn delete(mut self) -> Result<()> {
        self.verify()?;
        self.committed = true;
        fs::remove_dir_all(&self.temp)
            .with_context(|| format!("Some files remain in {}", self.temp.display()))
    }
}

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        if !self.committed
            && self.verify().is_ok()
            && matches!(optional_meta(&self.folder.path), Ok(None))
        {
            let _ = fs::rename(&self.temp, &self.folder.path);
        }
    }
}

#[cfg(test)]
mod tests;
