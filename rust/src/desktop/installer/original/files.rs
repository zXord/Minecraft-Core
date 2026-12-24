//! Lock the exact files we inspected. Deletion uses the same handles so
//! a different file at the same path cannot become part of the upgrade.
use crate::storage::{self, Root};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FileDispositionInfo,
        GetFileInformationByHandle, SetFileInformationByHandle,
    },
};

#[derive(Default)]
pub(super) struct Batch(Vec<File>);

impl Batch {
    // Each row is versions, digest, byte count and relative path. No input
    // from AppData, the registry or a network response supplies a file name.
    pub(super) fn inspect(root: &Root, version: &str, manifest: &str) -> Result<Self> {
        let mut files = Self::default();
        let mut app = false;
        let mut uninstall = false;
        let mut rows = manifest.lines().collect::<Vec<_>>();
        // Try the two program images first. A busy app can then be reported
        // before reading large Electron archives.
        rows.sort_by_key(|line| match line.rsplit('\t').next() {
            Some(super::EXE) => 0,
            Some(super::UNINSTALL) => 1,
            _ => 2,
        });
        for line in rows {
            let mut fields = line.split('\t');
            let versions = fields.next().unwrap_or_default();
            if !versions.split(',').any(|v| v == version) {
                continue;
            }
            let hash = fields.next().context("Missing hash")?;
            let size = fields.next().context("Missing length")?.parse::<u64>()?;
            let name = fields.next().context("Missing filename")?;
            let path = root.child(name)?;
            if storage::optional_meta(&path)?.is_some_and(|m| m.is_file() && m.len() == size)
                && files.retain(&path, hash)?
            {
                app |= name == super::EXE;
                uninstall |= name == super::UNINSTALL;
            }
        }
        ensure!(
            app && uninstall,
            "This copy of Minecraft Core could not be verified. Check its installation before replacing it."
        );
        Ok(files)
    }

    pub(super) fn retain(&mut self, path: &Path, expected: &str) -> Result<bool> {
        // A mapped executable can still grant DELETE access on Windows.
        // Request write access without writing or truncating anything.
        // This also blocks another launch for the duration of the handoff.
        let mut access = GENERIC_READ | DELETE;
        if path.extension().is_some_and(|ext| ext == "exe") {
            access |= GENERIC_WRITE;
        }
        let mut file = OpenOptions::new()
            .access_mode(access)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .context("Close Minecraft Core, including its system tray icon, and retry setup.")?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the file stays open and info is writable for this call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            info.nNumberOfLinks == 1
                && info.dwFileAttributes & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_REPARSE_POINT)
                    == 0,
            "An original file is linked or read-only."
        );
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        if hex::encode(hash.finalize()) != expected {
            return Ok(false);
        }
        self.0.push(file);
        Ok(true)
    }

    pub(super) fn retire(self, unregister: impl FnOnce() -> Result<()>) -> Result<()> {
        // Windows applies the dispositions when we close the handles. Undo
        // every pending deletion if a file is in use or registration fails.
        let result = self
            .0
            .iter()
            .try_for_each(|f| disposition(f, true))
            .and_then(|()| unregister());
        if result.is_err() {
            for file in &self.0 {
                let _ = disposition(file, false);
            }
        }
        result
    }
}

fn disposition(file: &File, remove: bool) -> Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: remove };
    // SAFETY: this owned handle was opened with DELETE. The disposition
    // structure and its exact byte count stay valid through the call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
