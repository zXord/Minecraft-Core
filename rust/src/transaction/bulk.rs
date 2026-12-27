//! Independent files can be staged in parallel. Only new additions can be
//! published concurrently. Replacements and removals keep their journal order.
//! All workers finish before the caller can roll back or publish a commit marker.
use super::*;
use crate::archive::Member;
use crate::job::files::parallel;
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
    sync::Mutex,
};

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
    /// Existing members can use the hashes from the safety copy and the
    /// incoming ZIP. Flush and independently check all private slots before
    /// returning. Commit still checks the live file and staged bytes again.
    pub(crate) fn extract_restore<'a>(
        &mut self,
        plan: crate::archive::Selection,
        out: &Root,
        job: &Job,
        purpose: crate::archive::Extraction,
        saved: impl Fn(&str) -> Option<&'a str>,
    ) -> Result<crate::archive::Extracted> {
        use std::io::Write;

        let stage = Root::open(self.temp.path())?;
        let start = self.journal.entries.len();
        let extracted = plan.extract(out, job, purpose, saved, |item| {
            admissible(item.path)?;
            ensure!(
                self.names.insert(item.path.to_lowercase()),
                "Duplicate destination {}",
                item.path
            );
            let file = stage.child(&format!("{}.new", self.journal.entries.len()))?;
            File::create_new(file)?.write_all(item.bytes)?;
            self.journal.entries.push(Entry {
                path: item.path.into(),
                before: Some(item.before.into()),
                after: Some(item.after),
                files: Default::default(),
            });
            Ok(())
        })?;
        let pending = &self.journal.entries[start..];
        if !pending.is_empty() {
            job.stage_files(pending.len(), "Preparing restored files", |i| {
                let path = stage.child(&format!("{}.new", start + i))?;
                File::options().write(true).open(&path)?.sync_all()?;
                ensure!(
                    fingerprint(&path)? == pending[i].after,
                    "File changed while preparing {}",
                    pending[i].path
                );
                Ok(())
            })?;
        }
        Ok(extracted)
    }

    /// The caller already has a digest from a reviewed copy. Reserve the
    /// destination now, then recheck its bytes in parallel at commit.
    pub(crate) fn expect_unchanged(&mut self, path: String, digest: String) -> Result<()> {
        admissible(&path)?;
        ensure!(
            self.names.insert(path.to_lowercase()),
            "Duplicate destination {path}"
        );
        self.unchanged.push((path, Some(digest)));
        Ok(())
    }

    /// Refuse to overwrite any file that did not make it into the safety
    /// copy, even if it was edited after compression but before staging.
    pub(crate) fn guard_restore(
        &mut self,
        mut saved: HashMap<String, String>,
        reused: Vec<(String, String)>,
    ) -> Result<()> {
        for (path, digest) in reused {
            self.expect_unchanged(path, digest)?;
        }
        for (path, before) in self
            .journal
            .entries
            .iter()
            .map(|e| (&e.path, &e.before))
            .chain(self.unchanged.iter().map(|(p, b)| (p, b)))
        {
            let expected = saved.remove(&path.to_lowercase());
            ensure!(
                &expected == before,
                "{path} changed during restore. Try again."
            );
        }
        ensure!(
            saved.is_empty(),
            "Server files changed during restore. Try again."
        );
        Ok(())
    }

    /// Only a private extraction that nobody needs after the restore can be
    /// consumed here. Managed rollbacks still inspect their extracted state.
    pub(crate) fn restore_extracted(
        &mut self,
        temp: &TempDir,
        paths: &[&str],
        job: &Job,
    ) -> Result<()> {
        job.check()?;
        // Compare the paths as created before canonicalizing the child.
        // On Windows only the child may need the long-path prefix.
        let name = temp
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid restore folder")?;
        ensure!(
            name.starts_with(".minecraft-core-stage-")
                && temp.path() != self.temp.path()
                && self.root.child(name)? == temp.path(),
            "Expected a private restore folder"
        );
        let from = Root::open(temp.path())?;
        let fresh = self.fresh_folders(paths.iter().copied(), &folder::Grouping::default())?;
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        let mut files = Vec::new();
        for &path in paths {
            job.check()?;
            if let Some((top, relative)) = path.split_once('/')
                && fresh.contains(top)
            {
                admissible(path)?;
                ensure!(
                    self.names.insert(path.to_lowercase()),
                    "Duplicate destination {path}"
                );
                groups.entry(top).or_default().push(relative);
            } else {
                files.push(path);
            }
        }
        for (top, paths) in groups {
            ensure!(
                self.names.insert(top.to_lowercase()),
                "Duplicate destination {top}"
            );
            let source = from.child(top)?;
            let folder = Root::open(&source)?;
            let hashes = job.stage_files(paths.len(), "Preparing restored files", |i| {
                let path = folder.child(paths[i])?;
                // These are the original extracted bytes, not a new copy.
                // Keep the same flush guarantee as ordinary staged writes.
                File::options().write(true).open(&path)?.sync_all()?;
                sha256(&path)
            })?;
            let files = paths.into_iter().map(String::from).zip(hashes).collect();
            let entry = Entry {
                path: top.into(),
                before: None,
                after: Some(folder::digest(&files)?),
                files,
            };
            // Never publish extra files, unreviewed subdirectories or links.
            // Commit checks the whole tree again before the no-replace move.
            ensure!(
                entry.observed(&source, false, job)? == entry.after,
                "Restore folder changed"
            );
            let slot = self
                .temp
                .path()
                .join(format!("{}.new", self.journal.entries.len()));
            move_new(&from.child(top)?, &slot)?;
            self.journal.version = 2;
            self.journal.entries.push(entry);
        }
        self.restore_copies(&from, &files, job)
    }

    pub(crate) fn restore_copies(&mut self, from: &Root, paths: &[&str], job: &Job) -> Result<()> {
        self.stage_differences(
            from,
            paths,
            job,
            "Comparing backup files",
            "Preparing restored files",
        )
    }

    /// Compare a prepared folder to live files. Keep matching files in the
    /// final verification without rewriting them. Preserve input order for
    /// the rollback journal, even when workers finish out of order.
    pub(crate) fn stage_differences(
        &mut self,
        from: &Root,
        paths: &[&str],
        job: &Job,
        compare: &str,
        prepare: &str,
    ) -> Result<()> {
        for &path in paths {
            job.check()?;
            admissible(path)?;
            ensure!(
                self.names.insert(path.to_lowercase()),
                "Duplicate destination {path}"
            );
        }
        let checked = job.map_files(paths.len(), compare, |i| {
            let path = paths[i];
            let before = fingerprint(&self.root.child(path)?)?;
            let after =
                fingerprint(&from.child(path)?)?.with_context(|| format!("Missing file {path}"))?;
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
        job.map_files(changes.len(), prepare, |i| {
            let entry = &changes[i];
            let slot = stage.child(&format!("{}.new", start + i))?;
            let mut out = File::create_new(&slot)?;
            io::copy(&mut File::open(from.child(&entry.path)?)?, &mut out)?;
            out.sync_all()?;
            drop(out);
            ensure!(
                fingerprint(&slot)? == entry.after,
                "File changed while preparing {}",
                entry.path
            );
            Ok(())
        })?;
        // A missing map or a fresh destination can have thousands of new
        // files. Reuse the same bounded publication as pack additions only
        // when this entire set is new. Never reorder a mixed replacement.
        if changes.len() >= 16
            && self.additions.is_empty()
            && changes.iter().all(|entry| entry.before.is_none())
        {
            self.additions = start..start + changes.len();
        }
        self.journal.entries.extend(changes);
        Ok(())
    }

    // Group only an absent directory with consistent path casing.
    // Never move a whole folder over an existing or shared one.
    fn fresh_folders<'a>(
        &self,
        paths: impl Iterator<Item = &'a str>,
        grouping: &folder::Grouping,
    ) -> Result<HashSet<&'a str>> {
        let mut fresh = HashSet::new();
        if !cfg!(windows) {
            return Ok(fresh);
        }
        let mut blocked: HashSet<_> = self
            .names
            .iter()
            .map(|name| {
                grouping
                    .split(name)
                    .map_or(name.as_str(), |(top, _)| top)
                    .to_owned()
            })
            .collect();
        let mut counts = HashMap::new();
        let mut casing = HashMap::new();
        for path in paths {
            let Some((top, _)) = grouping.split(path) else {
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
            if count >= folder::MIN_TREE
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
        let grouping = folder::Grouping::pack(&self.root, files, job)?;
        self.stage_additions(files, job, "Preparing pack files", grouping, runtime)
    }

    /// Stage recovery copies and new files before touching any destination.
    /// Existing files remain subject to the normal journal's before and after
    /// checks, including the old contents of a world being replaced.
    #[cfg(any(feature = "desktop", windows))]
    pub(crate) fn import_files(
        &mut self,
        additions: &[(&str, Addition<'_>)],
        edits: &[(&str, &str, Option<Addition<'_>>)],
        job: &Job,
    ) -> Result<()> {
        let grouping = folder::Grouping::import(&self.root, additions)?;
        self.stage_additions(additions, job, "Copying files", grouping, |_, _| Ok(()))?;
        self.stage_edits(edits, job)
    }

    /// Reserve journal positions in review order, then prepare independent
    /// payloads concurrently. A removal needs only its reviewed digest.
    /// Commit still verifies every destination and the bytes being published.
    pub(crate) fn stage_edits(
        &mut self,
        edits: &[(&str, &str, Option<Addition<'_>>)],
        job: &Job,
    ) -> Result<()> {
        if edits.is_empty() {
            return job.check();
        }
        let start = self.journal.entries.len();
        for &(path, digest, source) in edits {
            job.check()?;
            admissible(path)?;
            ensure!(
                self.names.insert(path.to_lowercase()),
                "Duplicate destination {path}"
            );
            self.journal.entries.push(Entry {
                path: path.into(),
                before: Some(digest.to_owned()),
                after: source.map(|s| s.hash().to_owned()),
                files: Default::default(),
            });
        }
        if edits.iter().all(|(_, _, source)| source.is_none()) {
            return Ok(());
        }
        let stage = Root::open(self.temp.path())?;
        job.stage_files(edits.len(), "Preparing replacements", |i| {
            if let Some(source) = edits[i].2 {
                let mut output = File::create_new(stage.child(&format!("{}.new", start + i))?)?;
                source.copy(&mut output, job)?;
                output.sync_all()?;
            }
            Ok(())
        })?;
        Ok(())
    }

    fn stage_additions<T>(
        &mut self,
        files: &[(&str, Addition<'_>)],
        job: &Job,
        label: &str,
        grouping: folder::Grouping,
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
        let fresh = self.fresh_folders(files.iter().map(|&(path, _)| path), &grouping)?;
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
            if let Some((top, relative)) = grouping.split(path)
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
            label,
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
            self.journal.version =
                grouping.journal_version(groups.keys().any(|name| name.contains('/')));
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
