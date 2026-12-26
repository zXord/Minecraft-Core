//! Deleting an explicitly selected ZIP does not need to decompress or hash
//! it. Keep a Windows handle that denies writers, and compare the volume,
//! file ID, length and timestamps before and after the same-volume rename.
//! Restores, other transaction types and old journals still use byte digests.
use super::*;

const PREFIX: &str = "backup-id:";

fn archive_name(path: &str) -> bool {
    path.strip_prefix("backups/")
        .and_then(|name| name.strip_suffix(".zip"))
        .is_some_and(|stem| crate::storage::simple_name(stem).is_ok())
}

#[cfg(windows)]
pub(crate) fn archive_identity(file: &File) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    let mut id = FILE_ID_INFO::default();
    // SAFETY: file owns the live handle and id is a writable FILE_ID_INFO.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 || id.FileId.Identifier == [0; 16] {
        // Some shares cannot supply stable file IDs. Use the byte path.
        return Ok(None);
    }
    let info = file.metadata()?;
    let stamp = (
        id.VolumeSerialNumber,
        id.FileId.Identifier,
        info.len(),
        info.created()?,
        info.modified()?,
    );
    Ok(Some(hex::encode(Sha256::digest(serde_json::to_vec(
        &stamp,
    )?))))
}

#[cfg(not(windows))]
pub(crate) fn archive_identity(_: &File) -> Result<Option<String>> {
    Ok(None)
}

// Old installations may have named this one directory "Backups". Windows
// can open it as "backups" but reports the on-disk spelling for its handle.
// Resolve that directory only. Keep the server root and filename exact,
// reject redirected parents and check the same handle and link count again.
#[cfg(windows)]
pub(crate) fn check_archive(file: &File, path: &Path) -> Result<()> {
    let Err(error) = crate::storage::check_open_file(file, path) else {
        return Ok(());
    };
    let Some(dir) = path.parent().filter(|p| p.ends_with("backups")) else {
        return Err(error);
    };
    let Some((root, name)) = dir.parent().zip(path.file_name()) else {
        return Err(error);
    };
    if !optional_meta(dir)?.is_some_and(|m| m.is_dir()) {
        return Err(error);
    }
    let actual = fs::canonicalize(dir)?;
    if !actual
        .parent()
        .is_some_and(|p| crate::storage::same_windows_target(p, root))
        || !actual
            .file_name()
            .is_some_and(|s| s != "backups" && s.eq_ignore_ascii_case("backups"))
    {
        return Err(error);
    }
    crate::storage::check_open_file(file, &actual.join(name))
}

#[cfg(windows)]
fn pin(path: &Path, final_removal: bool) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ,
    };
    // The transaction must be able to rename a pinned original. Once it
    // commits, prevent renames and retire the exact handle we verified.
    let (access, share) = if final_removal {
        (FILE_GENERIC_READ | DELETE, FILE_SHARE_READ)
    } else {
        (FILE_GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE)
    };
    let file = File::options()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .context("Backup is in use or cannot be opened. Try cleanup again.")?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && !crate::storage::linked(&info),
        "Invalid backup file"
    );
    check_archive(&file, path)?;
    Ok(file)
}

impl Batch {
    pub(crate) fn remove_backup_zip(&mut self, path: &str) -> Result<()> {
        ensure!(archive_name(path), "Expected a backup ZIP");
        #[cfg(windows)]
        {
            let pin = pin(&self.root.child(path)?, false)?;
            let identity = archive_identity(&pin)?;
            self.archive_guards.push(pin);
            if let Some(id) = identity {
                ensure!(self.names.insert(path.to_lowercase()), "Duplicate backup");
                self.journal.version = 3;
                self.journal.entries.push(Entry {
                    path: path.into(),
                    before: Some(format!("{PREFIX}{id}")),
                    after: None,
                    files: Default::default(),
                });
                return Ok(());
            }
        }
        self.remove(path)
    }
}

impl Entry {
    fn archive_id(&self) -> Option<&str> {
        self.before.as_deref()?.strip_prefix(PREFIX)
    }
    pub(super) fn original_digest(&self) -> Option<&str> {
        self.archive_id().or(self.before.as_deref())
    }
    pub(super) fn file_state(&self, path: &Path) -> Result<Option<String>> {
        #[cfg(windows)]
        if self.archive_id().is_some() {
            if optional_meta(path)?.is_none() {
                return Ok(None);
            }
            let id =
                archive_identity(&pin(path, false)?)?.context("Cannot verify backup identity")?;
            return Ok(Some(format!("{PREFIX}{id}")));
        }
        fingerprint(path)
    }
    pub(super) fn discard_archive(
        &self,
        path: &Path,
        suffix: &str,
        committed: bool,
    ) -> Result<bool> {
        if self.archive_id().is_none() {
            return Ok(false);
        }
        if optional_meta(path)?.is_some() {
            ensure!(
                committed && suffix == "old",
                "Unexpected backup in recovery"
            );
            #[cfg(windows)]
            {
                let held = pin(path, true)?;
                let id = archive_identity(&held)?.context("Cannot verify backup identity")?;
                ensure!(
                    Some(id.as_str()) == self.archive_id(),
                    "Recovery archive changed"
                );
                crate::storage::set_delete_on_close(&held, true)?;
            }
            #[cfg(not(windows))]
            bail!("This backup recovery requires Windows");
        }
        Ok(true)
    }
}

impl Journal {
    pub(super) fn validate_archive_removals(&self) -> Result<()> {
        let mut found = false;
        for e in &self.entries {
            if e.archive_id().is_some() {
                ensure!(
                    cfg!(windows)
                        && self.version == 3
                        && archive_name(&e.path)
                        && e.after.is_none()
                        && e.files.is_empty(),
                    "Invalid backup removal record"
                );
                found = true;
            }
        }
        ensure!(
            found == (self.version == 3),
            "Invalid backup removal journal"
        );
        Ok(())
    }
}
