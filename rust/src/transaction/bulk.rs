//! Independent files can be staged in parallel. Only new additions can be
//! published concurrently. Replacements and removals keep their journal order.
//! All workers finish before the caller can roll back or publish a commit marker.
use super::*;
use crate::archive::Member;
use crate::job::files::parallel;
use std::{collections::HashMap, ops::Range, sync::Mutex};

/// A new path in the candidate can come from the archive or from the
/// reviewed download directory. Both must match the digest shown at review.
#[derive(Clone, Copy)]
pub(crate) enum Addition<'a> {
    Archive(&'a Member),
    Download {
        root: &'a Root,
        name: &'a str,
        bytes: u64,
        hash: &'a str,
    },
}

impl<'a> Addition<'a> {
    fn hash(self) -> &'a str {
        match self {
            Self::Archive(member) => &member.hash,
            Self::Download { hash, .. } => hash,
        }
    }

    fn copy(self, out: &mut File, job: &Job) -> Result<()> {
        match self {
            Self::Archive(member) => member.copy(out, job),
            Self::Download {
                root,
                name,
                bytes,
                hash,
            } => {
                crate::archive::copy_verified(File::open(root.child(name)?)?, out, bytes, hash, job)
            }
        }
    }
}

impl Batch {
    /// Compare an extracted backup to the live folder. Matches remain inputs
    /// to the final review but require no write, even temporarily. Stage each
    /// change independently, then append it in the original restore order.
    pub(crate) fn restore_copies(&mut self, from: &Root, paths: &[&str], job: &Job) -> Result<()> {
        for &path in paths {
            job.check()?;
            admissible(path)?;
            ensure!(
                self.names.insert(path.to_lowercase()),
                "Duplicate destination {path}"
            );
        }
        let checked = job.map_files(paths.len(), "Comparing backup files", |i| {
            let path = paths[i];
            let before = fingerprint(&self.root.child(path)?)?;
            let after =
                fingerprint(&from.child(path)?)?.context("Missing extracted backup file")?;
            Ok((before, after))
        })?;
        let mut changes = Vec::new();
        for (&path, (before, after)) in paths.iter().zip(checked) {
            if before.as_ref() == Some(&after) {
                self.unchanged.push((path.into(), before));
            } else {
                changes.push(Entry {
                    path: path.into(),
                    before,
                    after: Some(after),
                    files: Default::default(),
                });
            }
        }
        let start = self.journal.entries.len();
        let stage = Root::open(self.temp.path())?;
        job.map_files(changes.len(), "Preparing restored files", |i| {
            let entry = &changes[i];
            let slot = stage.child(&format!("{}.new", start + i))?;
            let mut out = File::create_new(&slot)?;
            io::copy(&mut File::open(from.child(&entry.path)?)?, &mut out)?;
            out.sync_all()?;
            drop(out);
            ensure!(
                fingerprint(&slot)? == entry.after,
                "Backup file changed while preparing {}",
                entry.path
            );
            Ok(())
        })?;
        // These may be replacements. Keep them out of the range of new
        // additions that can be published in parallel.
        self.journal.entries.extend(changes);
        Ok(())
    }

    // Group only an absent top-level directory with consistent path casing.
    // Never move a whole folder over an existing or shared one.
    fn fresh_folders<'a>(&self, files: &[(&'a str, Addition<'_>)]) -> Result<HashSet<&'a str>> {
        let mut fresh = HashSet::new();
        if !cfg!(windows) {
            return Ok(fresh);
        }
        let mut blocked: HashSet<_> = self
            .names
            .iter()
            .map(|name| name.split('/').next().unwrap().to_owned())
            .collect();
        let mut counts = HashMap::new();
        let mut casing = HashMap::new();
        for &(path, _) in files {
            let Some((top, _)) = path.split_once('/') else {
                continue;
            };
            *counts.entry(top).or_insert(0usize) += 1;
            for (end, _) in path.match_indices('/') {
                let dir = &path[..end];
                if *casing.entry(dir.to_lowercase()).or_insert(dir) != dir {
                    blocked.insert(top.to_lowercase());
                }
            }
        }
        for (top, count) in counts {
            if count >= 16
                && !top.starts_with('.')
                && !blocked.contains(&top.to_lowercase())
                && !self.root.child(top)?.try_exists()?
            {
                fresh.insert(top);
            }
        }
        Ok(fresh)
    }

    /// Reserve one contiguous set of journal slots. The reviewed destination
    /// must still be absent here, at preflight, and at the non-replacing move.
    #[cfg(test)]
    pub(crate) fn add_members(&mut self, files: &[(&str, &Member)], job: &Job) -> Result<()> {
        let entries: Vec<_> = files
            .iter()
            .map(|&(path, member)| (path, Addition::Archive(member)))
            .collect();
        self.add_members_with(&entries, job, |_, _| Ok(()))
    }

    pub(crate) fn add_members_with<T>(
        &mut self,
        files: &[(&str, Addition<'_>)],
        job: &Job,
        runtime: impl FnOnce(&Self, &Job) -> Result<T>,
    ) -> Result<T> {
        job.check()?;
        if files.is_empty() {
            return runtime(self, job);
        }
        ensure!(
            self.additions.is_empty(),
            "Pack files have already been staged"
        );
        let start = self.journal.entries.len();
        let dir = Root::open(self.temp.path())?;
        let fresh = self.fresh_folders(files)?;
        let mut groups = HashMap::new();
        let mut entries: Vec<Entry> = Vec::new();
        let mut targets = Vec::with_capacity(files.len());
        let mut parents = HashSet::new();
        for &(path, member) in files {
            job.check()?;
            admissible(path)?;
            ensure!(
                self.names.insert(path.to_lowercase()),
                "Duplicate destination {path}"
            );
            if let Some((top, relative)) = path.split_once('/')
                && fresh.contains(top)
            {
                let slot = *groups.entry(top).or_insert_with(|| {
                    entries.push(Entry {
                        path: top.into(),
                        before: None,
                        after: None,
                        files: Default::default(),
                    });
                    entries.len() - 1
                });
                entries[slot]
                    .files
                    .insert(relative.into(), member.hash().to_owned());
                let target = format!("{}.new/{relative}", start + slot);
                let parent = target.rsplit_once('/').unwrap().0;
                if parents.insert(parent.to_string()) {
                    dir.dir(parent)?;
                }
                targets.push(target);
            } else {
                targets.push(format!("{}.new", start + entries.len()));
                entries.push(Entry {
                    path: path.into(),
                    before: None,
                    after: Some(member.hash().to_owned()),
                    files: Default::default(),
                });
            }
        }
        for slot in groups.values() {
            let entry = &mut entries[*slot];
            entry.after = Some(folder::digest(&entry.files)?);
        }
        let prepared = job.prepare_files(
            "Preparing pack files",
            files.len(),
            |job, index| {
                let (path, member) = files[index];
                if !targets[index].contains('/') {
                    ensure!(
                        !self.root.child(path)?.try_exists()?,
                        "{path} changed after review"
                    );
                }
                let mut out = File::create_new(dir.child(&targets[index])?)?;
                member.copy(&mut out, job)?;
                out.sync_all()?;
                Ok(())
            },
            |job| runtime(self, job),
        )?;
        if !groups.is_empty() {
            self.journal.version = 2;
        }
        self.additions = start..start + entries.len();
        self.journal.entries.extend(entries);
        Ok(prepared)
    }
}

impl Journal {
    pub(super) fn apply_entries(
        &self,
        dest: &Root,
        additions: Range<usize>,
        job: &Job,
        label: &str,
        apply: impl Fn(usize, &Entry) -> Result<()> + Sync,
    ) -> Result<()> {
        let total = self.entries.len() as u64;
        let done = Mutex::new(0u64);
        let visit = |index: usize| -> Result<()> {
            job.check()?;
            let e = &self.entries[index];
            if !additions.contains(&index)
                && e.after.is_some()
                && let Some((parent, _)) = e.path.rsplit_once('/')
            {
                dest.dir(parent)?;
            }
            apply(index, e)?;
            let mut completed = done.lock().unwrap_or_else(|e| e.into_inner());
            *completed += 1;
            job.report(label, *completed, total);
            Ok(())
        };
        job.report(label, 0, total);
        for i in 0..additions.start {
            visit(i)?;
        }
        // Prepare each parent once. Each move still walks its destination to
        // reject links and validate the final file, including concurrent edits.
        let mut dirs = HashSet::new();
        for e in &self.entries[additions.clone()] {
            job.check()?;
            if let Some((dir, _)) = e.path.rsplit_once('/')
                && dirs.insert(dir)
            {
                dest.dir(dir)?;
            }
        }
        if !additions.is_empty() {
            parallel(additions.clone(), job, visit)?;
        }
        for i in additions.end..self.entries.len() {
            visit(i)?;
        }
        job.check()
    }
}
