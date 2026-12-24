//! A new Windows pack often has thousands of files in one previously absent
//! directory. Use one non-replacing, write-through move for the whole directory.
//! Existing directories always use ordinary per-file transactions. Recovery
//! journals retain every path and checksum, including for a partial cleanup.
use super::*;
use crate::storage::{linked, portable, simple_name};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use walkdir::WalkDir;

pub(super) type Members = BTreeMap<String, String>;

pub(super) fn digest(files: &Members) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(files)?)))
}

impl Entry {
    pub(super) fn validate_folder(&self, version: u8) -> Result<()> {
        if self.files.is_empty() {
            return Ok(());
        }
        ensure!(
            cfg!(windows)
                && version == 2
                && self.before.is_none()
                && self.after.as_deref() == Some(&digest(&self.files)?)
                && self.files.len() <= 100_000,
            "Invalid folder transaction"
        );
        simple_name(&self.path)?;
        ensure!(!self.path.starts_with('.'), "Reserved folder");
        let mut seen = HashSet::new();
        for (name, hash) in &self.files {
            admissible(&format!("{}/{name}", self.path))?;
            ensure!(
                seen.insert(name.to_lowercase())
                    && hash.len() == 64
                    && hash.bytes().all(|v| v.is_ascii_hexdigit()),
                "Invalid folder entry"
            );
        }
        Ok(())
    }

    pub(super) fn observed(&self, path: &Path, partial: bool, job: &Job) -> Result<Option<String>> {
        if self.files.is_empty() {
            return fingerprint(path);
        }
        let Some(meta) = optional_meta(path)? else {
            return Ok(None);
        };
        ensure!(meta.is_dir(), "Expected a pack folder at {}", self.path);
        self.visit_folder(path, partial, false, job)?;
        Ok(self.after.clone())
    }

    /// Only exact recorded files may be removed. A prior cleanup could have
    /// removed some, so allow a subset only inside the inactive staging slot.
    pub(super) fn discard_folder(&self, path: &Path) -> Result<()> {
        if optional_meta(path)?.is_some() {
            let job = Job::default();
            self.observed(path, true, &job)?;
            self.visit_folder(path, true, true, &job)?;
            fs::remove_dir(path)?;
        }
        Ok(())
    }

    fn visit_folder(&self, path: &Path, partial: bool, remove: bool, job: &Job) -> Result<()> {
        let root = Root::open(path)?;
        let mut count = 0;
        let mut parents = HashSet::new();
        for name in self.files.keys() {
            for (n, _) in name.match_indices('/') {
                parents.insert(&name[..n]);
            }
        }
        let mut dirs = Vec::new();
        for item in WalkDir::new(root.path()).follow_links(false).min_depth(1) {
            job.check()?;
            let item = item?;
            let name = portable(item.path().strip_prefix(root.path())?)?;
            let meta = fs::symlink_metadata(item.path())?;
            ensure!(!linked(&meta), "Linked content in pack folder");
            if meta.is_dir() {
                ensure!(
                    parents.contains(name.as_str()),
                    "Unknown folder in {}",
                    self.path
                );
                if remove {
                    dirs.push(name);
                }
                continue;
            }
            let hash = self
                .files
                .get(&name)
                .context("Unknown file in pack folder")?;
            let file = root.child(&name)?;
            ensure!(
                meta.is_file() && sha256(&file)? == *hash,
                "Pack file changed: {}/{name}",
                self.path
            );
            if remove {
                fs::remove_file(file)?;
            }
            count += 1;
        }
        ensure!(
            partial || count == self.files.len(),
            "Missing files in {}",
            self.path
        );
        for dir in dirs.into_iter().rev() {
            fs::remove_dir(root.child(&dir)?)?;
        }
        Ok(())
    }
}

impl Journal {
    pub(super) fn validate_folders(&self) -> Result<()> {
        let mut folders = HashSet::new();
        for e in &self.entries {
            if !e.files.is_empty() {
                e.validate_folder(self.version)?;
                folders.insert(e.path.to_lowercase());
            }
        }
        ensure!(
            (self.version == 2) == !folders.is_empty(),
            "Invalid folder journal"
        );
        for e in &self.entries {
            if let Some((top, _)) = e.path.split_once('/') {
                ensure!(
                    !folders.contains(&top.to_lowercase()),
                    "Overlapping folder transaction"
                );
            }
        }
        Ok(())
    }
}
