//! A Windows pack or restored world can have thousands of files in an absent
//! directory. Use one non-replacing, write-through move for the whole directory.
//! Existing directories always use ordinary per-file transactions. Recovery
//! journals retain every path and checksum, including for a partial cleanup.
use super::*;
use crate::storage::simple_name;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) type Members = BTreeMap<String, String>;

pub(super) const MIN_TREE: usize = 16;
// Bound the extra directory index for a deeply nested archive. Deeper
// descendants can still travel inside a shallower, completely new tree.
const INDEX_DEPTH: usize = 12;

fn pack_directory(path: &str) -> bool {
    use crate::{packs::input, profile::Kind};
    !path.split('/').any(|p| p.starts_with('.'))
        && input::check_path(Kind::Client, path)
            .is_ok_and(|key| !input::seed(Kind::Server, &key) && !input::seed(Kind::Client, &key))
}

// A new save or import recovery copy can be published as one unit, even when
// sibling worlds and archives already exist. Never group an existing tree.
fn import_child(parent: &str, name: &str) -> bool {
    !name.starts_with('.')
        && (parent == "saves" || (parent == "backups" && name.starts_with("Before import ")))
}

#[derive(Default)]
pub(super) struct Grouping {
    saves: bool,
    backups: bool,
    pack: HashSet<String>,
}
impl Grouping {
    /// The top-level folder often exists on an upgrade, but a whole tree
    /// below it may be new. Consider only the first missing component and
    /// keep all existing directories, even empty ones, in place.
    pub(super) fn pack(root: &Root, files: &[(&str, Addition<'_>)], job: &Job) -> Result<Self> {
        let mut result = Self::default();
        if !cfg!(windows) || files.len() < MIN_TREE {
            return Ok(result);
        }
        let mut counts = BTreeMap::new();
        for &(path, _) in files {
            job.check()?;
            for (i, _) in path.match_indices('/').take(INDEX_DEPTH) {
                *counts.entry(&path[..i]).or_insert(0usize) += 1;
            }
        }
        // Ordered keys put each parent before its descendants. If a
        // directory is absent it already covers every candidate under it.
        let mut existing = HashSet::new();
        for (dir, count) in counts {
            if count < MIN_TREE {
                continue;
            }
            job.check()?;
            let nested = dir.rsplit_once('/');
            if nested.is_some_and(|(parent, _)| !existing.contains(parent)) {
                continue;
            }
            if root.child(dir)?.try_exists()? {
                existing.insert(dir);
            } else if nested.is_some() && pack_directory(dir) {
                result.pack.insert(dir.to_lowercase());
            }
        }
        Ok(result)
    }

    pub(super) fn journal_version(&self, nested: bool) -> u8 {
        if !self.pack.is_empty() && nested {
            4
        } else {
            2
        }
    }

    #[cfg(any(feature = "desktop", windows))]
    pub(super) fn import(root: &Root, files: &[(&str, Addition<'_>)]) -> Result<Self> {
        let existing = |parent: &str| -> Result<bool> {
            Ok(cfg!(windows)
                && files
                    .iter()
                    .any(|(name, _)| name.split_once('/').is_some_and(|(top, _)| top == parent))
                && root.child(parent)?.is_dir())
        };
        Ok(Self {
            saves: existing("saves")?,
            backups: existing("backups")?,
            ..Default::default()
        })
    }

    pub(super) fn split<'a>(&self, path: &'a str) -> Option<(&'a str, &'a str)> {
        let (top, rest) = path.split_once('/')?;
        if !self.pack.is_empty() {
            for (i, _) in path.match_indices('/').take(INDEX_DEPTH).skip(1) {
                if self.pack.contains(&path[..i].to_lowercase()) {
                    return Some((&path[..i], &path[i + 1..]));
                }
            }
        }
        if ((self.saves && top == "saves") || (self.backups && top == "backups"))
            && let Some((child, member)) = rest.split_once('/')
            && import_child(top, child)
        {
            return Some((&path[..top.len() + 1 + child.len()], member));
        }
        Some((top, rest))
    }
}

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
                && matches!(version, 2 | 4)
                && self.before.is_none()
                && self.after.as_deref() == Some(&digest(&self.files)?)
                && self.files.len() <= crate::archive::MAX_FILES,
            "Invalid folder transaction"
        );
        if let Some((parent, child)) = self.path.split_once('/') {
            if version == 4 {
                ensure!(
                    self.files.len() >= MIN_TREE && pack_directory(&self.path),
                    "Unexpected pack folder"
                );
            } else {
                simple_name(child)?;
                ensure!(import_child(parent, child), "Unexpected nested folder");
            }
        } else {
            simple_name(&self.path)?;
        }
        ensure!(!self.path.starts_with('.'), "Reserved folder");
        let mut seen = HashSet::new();
        for (name, hash) in &self.files {
            let member = format!("{}/{name}", self.path);
            admissible(&member)?;
            if version == 4 && self.path.contains('/') {
                crate::packs::input::check_path(crate::profile::Kind::Client, &member)?;
            }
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
            return self.file_state(path);
        }
        let Some(meta) = optional_meta(path)? else {
            return Ok(None);
        };
        ensure!(meta.is_dir(), "Expected a folder at {}", self.path);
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
        let mut pending = Vec::new();
        let verify = |name: &str, hash: &str| -> Result<()> {
            let file = root.child(name)?;
            ensure!(sha256(&file)? == hash, "File changed: {}/{name}", self.path);
            if remove {
                fs::remove_file(file)?;
            }
            Ok(())
        };
        crate::archive::walk(
            &root,
            |_| true,
            job,
            |name, _, meta| {
                if meta.is_dir() {
                    ensure!(
                        parents.contains(name.as_str()),
                        "Unknown folder in {}",
                        self.path
                    );
                    if remove {
                        dirs.push(name);
                    }
                    return Ok(());
                }
                let (name, hash) = self
                    .files
                    .get_key_value(&name)
                    .context("Unknown file in staged folder")?;
                // Keep recovery cleanup serialized and recheck each file just
                // before removal. Only read-only checks can run concurrently.
                if remove || self.files.len() < 1024 {
                    verify(name, hash)?;
                } else {
                    pending.push((name, hash));
                }
                count += 1;
                Ok(())
            },
        )?;
        ensure!(
            partial || count == self.files.len(),
            "Missing files in {}",
            self.path
        );
        job.map_files(pending.len(), "Checking staged files", |i| {
            let (name, hash) = pending[i];
            verify(name, hash)
        })?;
        for dir in dirs.into_iter().rev() {
            fs::remove_dir(root.child(&dir)?)?;
        }
        Ok(())
    }
}

impl Journal {
    pub(super) fn validate_folders(&self) -> Result<()> {
        let mut folders = HashSet::new();
        let mut parents = HashSet::new();
        for e in &self.entries {
            if !e.files.is_empty() {
                e.validate_folder(self.version)?;
                ensure!(
                    folders.insert(e.path.to_lowercase()),
                    "Duplicate folder entry"
                );
                for (i, _) in e.path.match_indices('/') {
                    parents.insert(e.path[..i].to_lowercase());
                }
            }
        }
        ensure!(
            matches!(self.version, 2 | 4) == !folders.is_empty()
                && (self.version != 4 || !parents.is_empty()),
            "Invalid folder journal"
        );
        if folders.is_empty() {
            return Ok(());
        }
        for e in &self.entries {
            let path = e.path.to_lowercase();
            ensure!(
                !parents.contains(&path)
                    && (!e.files.is_empty() || !folders.contains(&path))
                    && !path
                        .match_indices('/')
                        .any(|(sep, _)| folders.contains(&path[..sep])),
                "Overlapping folder transaction"
            );
        }
        Ok(())
    }
}
