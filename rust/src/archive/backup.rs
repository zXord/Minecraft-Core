//! Backup discovery is a directory walk. Open each file once, when we
//! actually need its contents, and check the open handle before reading it.
use super::{MAX_FILES, MAX_ONE, MAX_TOTAL};
use crate::{
    job::{BackupStep, Job},
    storage::{Root, linked, relative},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, Metadata},
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

#[cfg(test)]
mod tests;
mod writer;

#[derive(Default)]
pub(crate) struct Sources {
    items: Vec<Source>,
    bytes: u64,
}

struct Source {
    name: String,
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    // Only safety copies need a per-file digest. The worker that compresses
    // this member records the exact bytes it read, including an empty file.
    saved: Option<Box<std::sync::OnceLock<[u8; 32]>>>,
}

impl Sources {
    pub(crate) fn scan(root: &Root, include: impl Fn(&str) -> bool, job: &Job) -> Result<Self> {
        job.check()?;
        job.backup_step(BackupStep::Scan, 0, 0);
        let mut files = Self::default();
        let mut last = Instant::now();
        super::walk(root, include, job, |name, path, meta| {
            if meta.is_file() {
                files.push(name, path, meta)?;
            }
            if last.elapsed() >= Duration::from_millis(100) {
                job.backup_step(BackupStep::Scan, files.len() as u64, 0);
                last = Instant::now();
            }
            Ok(())
        })?;
        job.backup_step(BackupStep::Scan, files.len() as u64, 0);
        files.items.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        job.check()?;
        Ok(files)
    }

    pub(super) fn from_paths(items: &[(String, PathBuf)], job: &Job) -> Result<Self> {
        let mut files = Self::default();
        for (name, path) in items {
            job.check()?;
            relative(name)?;
            files.push(name.clone(), path.clone(), &fs::symlink_metadata(path)?)?;
        }
        Ok(files)
    }

    fn push(&mut self, name: String, path: PathBuf, meta: &Metadata) -> Result<()> {
        ensure!(meta.is_file() && !linked(meta), "Unsupported item {name}");
        ensure!(self.len() < MAX_FILES, "Too many files");
        let size = meta.len();
        ensure!(
            size <= MAX_ONE && size <= MAX_TOTAL - self.bytes,
            "Backup exceeds archive limits"
        );
        self.bytes += size;
        self.items.push(Source {
            name,
            path,
            size,
            modified: meta.modified()?,
            saved: None,
        });
        Ok(())
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(windows)]
    pub(crate) fn total_bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn track_saved_bytes(&mut self) {
        for item in &mut self.items {
            item.saved = Some(Box::default());
        }
    }

    pub(crate) fn saved_files(&self) -> Result<std::collections::HashMap<String, String>> {
        let mut saved = std::collections::HashMap::with_capacity(self.items.len());
        for source in &self.items {
            let digest = source
                .saved
                .as_ref()
                .and_then(|cell| cell.get())
                .context("The safety copy did not finish")?;
            let old = saved.insert(source.name.to_lowercase(), hex::encode(digest));
            ensure!(old.is_none(), "Ambiguous server files in safety copy");
        }
        Ok(saved)
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.items.iter().map(|file| file.name.as_str())
    }
}

impl Source {
    fn open(&self) -> Result<File> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options
            .open(&self.path)
            .with_context(|| format!("Cannot open {}", self.name))?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && !linked(&meta),
            "Unsupported item {}",
            self.name
        );
        crate::storage::check_open_file(&file, &self.path)?;
        self.unchanged(&meta)?;
        Ok(file)
    }

    fn unchanged(&self, meta: &Metadata) -> Result<()> {
        ensure!(
            meta.len() == self.size && meta.modified()? == self.modified,
            "{} changed while being backed up",
            self.name
        );
        Ok(())
    }
}
