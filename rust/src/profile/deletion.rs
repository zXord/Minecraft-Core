use super::{ownership::FolderId, *};
use crate::{job::Job, storage::linked};

/// A reviewed, launcher-created game folder. A path in settings alone is
/// never authority to recursively delete a directory.
pub(crate) struct Deletion {
    item: Instance,
    folder: FolderId,
    config: PathBuf,
    stamp: Option<String>,
}

impl Profile {
    pub(crate) fn review_deletion(&self, item: &Instance) -> Result<Deletion> {
        let affected = self.removal_set(&item.id)?;
        ensure!(
            affected.len() == 1,
            "This folder is shared. Remove the entry only."
        );
        let actual = &affected[0];
        ensure!(
            item.kind == actual.kind
                && item.path == actual.path
                && item.name == actual.name
                && item.extra == actual.extra
                && !item.blocked,
            "The profile changed. Review it again."
        );
        let folder = item.created_folder().context(
            "Core can only delete folders it created. Remove this entry to keep its files.",
        )?;
        Ok(Deletion {
            item: item.clone(),
            folder,
            config: self.path.clone(),
            stamp: self.stamp.clone(),
        })
    }
}

impl Deletion {
    fn validate(&self, hub: &crate::control::Hub) -> Result<()> {
        let item = &self.item;
        let actual = hub.find(&item.id)?;
        ensure!(
            !hub.active(&item.id) && !hub.hosting(&item.id),
            "Stop Minecraft and management first."
        );
        ensure!(
            actual.path == item.path
                && actual.kind == item.kind
                && actual.name == item.name
                && actual.extra == item.extra
                && !actual.blocked
                && fingerprint(&self.config)? == self.stamp
                && hub.profile.child("config/minecraft-core-config.json")? == self.config
                && item.created_folder()? == self.folder,
            "The folder or profile changed. Review removal again."
        );
        Ok(())
    }

    pub(crate) fn delete(self, hub: &crate::control::Hub, job: &Job) -> Result<()> {
        job.check()?;
        self.validate(hub)?;
        self.item.root()?;
        let _leases = removal_guards(std::slice::from_ref(&self.item))?;
        let path = &self.item.path;
        job.report("Checking for open files", 0, 1);
        inspect_tree(path, false, job)?;
        // Keep the runtime and writer leases through deletion. A host or
        // version change cannot start between the last check and removal.
        self.validate(hub)?;
        job.begin_commit()?;
        job.report("Deleting game files", 0, 1);
        fs::remove_dir_all(path).with_context(|| {
            format!(
                "Could not delete every file in {}. The entry was kept.",
                path.display()
            )
        })?;
        Ok(())
    }
}

pub(super) fn inspect_tree(path: &Path, data: bool, job: &Job) -> Result<()> {
    // Never traverse a link or a junction, even inside a selected game.
    for entry in walkdir::WalkDir::new(path)
        .follow_links(false)
        .follow_root_links(false)
    {
        job.check()?;
        let entry = entry?;
        ensure!(
            !linked(&entry.metadata()?),
            "A linked file was found in {}. Files kept.",
            path.display()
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
    Ok(())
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
