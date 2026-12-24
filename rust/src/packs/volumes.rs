//! Fingerprint every selected volume while reading the archive. Keep the
//! file handle open during extraction so the path cannot be replaced on Windows.
use crate::{
    job::Job,
    storage::{self, simple_name},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek},
    path::Path,
};

#[derive(Clone, Debug)]
pub(super) struct Part {
    pub name: String,
    pub size: u64,
    pub updated: String,
    pub sha256: String,
    pub sha512: String,
}

impl Part {
    pub fn read(path: &Path, job: &Job) -> Result<(Self, File)> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
            options.share_mode(FILE_SHARE_READ);
        }
        let name = simple_name(
            path.file_name()
                .and_then(|v| v.to_str())
                .context("Invalid archive name")?,
        )?
        .to_string();
        ensure!(
            !storage::linked(&std::fs::symlink_metadata(path)?),
            "Choose the archive itself"
        );
        let mut file = options.open(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 16 << 30,
            "Invalid archive file"
        );
        let updated = chrono::DateTime::<chrono::Utc>::from(meta.modified()?)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let mut buf = vec![0; 128 << 10];
        let (mut short, mut long) = (Sha256::new(), Sha512::new());
        let mut size = 0;
        loop {
            job.check()?;
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            short.update(&buf[..n]);
            long.update(&buf[..n]);
            size += n as u64;
            ensure!(size <= meta.len(), "Archive changed during inspection");
        }
        ensure!(size == meta.len(), "Archive changed during inspection");
        file.rewind()?;
        Ok((
            Self {
                name,
                size,
                updated,
                sha256: hex::encode(short.finalize()),
                sha512: hex::encode(long.finalize()),
            },
            file,
        ))
    }

    pub fn verify(&self, _path: &Path) -> Result<()> {
        #[cfg(not(windows))]
        ensure!(
            storage::sha256(_path)? == self.sha256,
            "Archive changed during inspection"
        );
        Ok(())
    }
}
