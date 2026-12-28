//! Same-volume file transactions for instance data. The durable journal is the
//! boundary between disposable staging and recovery. An interrupted publish is
//! rolled back unless its commit marker has reached disk.
use crate::{
    job::Job,
    storage::{
        Root, atomic, fingerprint, optional_meta, read_json, relative, sha256, write_bytes,
        write_json,
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    path::Path,
    sync::Arc,
};
use tempfile::{Builder, TempDir};

mod archive_removal;
mod bulk;
pub(crate) use archive_removal::archive_identity;
#[cfg(windows)]
pub(crate) use archive_removal::check_archive;
pub(crate) use bulk::Addition;
mod folder;
mod publication;
#[cfg(test)]
mod tests;
const TRANSACTION: &str = ".minecraft-core-transaction";
const LOCK: &str = ".minecraft-core-write.lock";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    before: Option<String>,
    after: Option<String>,
    #[serde(default, skip_serializing_if = "folder::Members::is_empty")]
    files: folder::Members,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    entries: Vec<Entry>,
}
impl Journal {
    // A full restore can replace hundreds of thousands of files. Their two
    // digests alone can exceed the ordinary settings limit. Restrict this
    // larger budget to the transaction journal, on both write and recovery.
    const LIMIT: u64 = 128 << 20;

    fn save(&self, path: &Path) -> Result<()> {
        use std::io::{BufWriter, Write};
        atomic(path, |file| {
            let mut output = BufWriter::new(&mut *file);
            serde_json::to_writer(&mut output, self)?;
            output.flush()?;
            drop(output);
            ensure!(
                file.metadata()?.len() <= Self::LIMIT,
                "Too many changes for a safe recovery journal"
            );
            Ok(())
        })
    }
    fn load(path: &Path) -> Result<Self> {
        let bytes = crate::storage::bytes(path, Self::LIMIT)?;
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
            .context("Invalid transaction journal")
    }
}

pub fn internal(path: &str) -> bool {
    let first = path
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    first == TRANSACTION
        || first.starts_with(".minecraft-core-stage-")
        || first.starts_with(".minecraft-core-") && first.ends_with(".lock")
}

fn admissible(name: &str) -> Result<()> {
    relative(name)?;
    ensure!(!internal(name), "Reserved transaction path");
    Ok(())
}

pub fn needs_recovery(root: &Root) -> Result<bool> {
    Ok(root.child(TRANSACTION)?.try_exists()?)
}

/// Display hint only. Never skip full journal and content validation on recovery.
#[cfg(feature = "desktop")]
pub(crate) fn cleanup_pending(root: &Root) -> Result<bool> {
    let stage = Root::open(&root.child(TRANSACTION)?)?;
    let marker = stage.child("committed")?;
    if !marker.try_exists()? || crate::storage::bytes(&marker, 1)? != b"1" {
        return Ok(false);
    }
    let journal = stage.child("journal.json")?.is_file();
    let publication = stage.child(publication::RECORD)?.is_file();
    Ok(journal != publication
        && (!publication
            || (publication::has(&stage, "publishing")?
                && !publication::has(&stage, "restoring")?)))
}

pub(crate) fn ensure_ready(root: &Root) -> Result<()> {
    ensure!(
        !needs_recovery(root)?,
        "An interrupted change requires recovery"
    );
    Ok(())
}

/// Standalone saves share the same write gate as staged replacements.
pub(crate) fn writer(root: &Root) -> Result<File> {
    let lock = root.guard(LOCK)?;
    ensure_ready(root)?;
    Ok(lock)
}

/// Only an exclusive batch can lend the installer access to the runtime.
/// A worker can hold the lease without borrowing the mutable journal.
pub(crate) struct RuntimeLease {
    root: Root,
    lock: File,
}

impl RuntimeLease {
    pub(crate) fn root(&self) -> &Root {
        &self.root
    }
}

pub struct Batch {
    root: Root,
    temp: TempDir,
    journal: Journal,
    additions: std::ops::Range<usize>,
    names: HashSet<String>,
    unchanged: Vec<(String, Option<String>)>,
    archive_guards: Vec<File>,
    _lock: File,
    runtime: Option<Arc<RuntimeLease>>,
}

impl Batch {
    pub(crate) fn runtime_lease(&self) -> Result<Arc<RuntimeLease>> {
        self.runtime
            .clone()
            .context("Runtime setup requires an exclusive instance")
    }
    pub fn start(root: &Root) -> Result<Self> {
        Self::guarded(root, Some(root.guard(".minecraft-core-runtime.lock")?))
    }
    /// Only for operations permitted while a server runs (metadata, backups
    /// and standalone server mods). Client content always uses start().
    pub(crate) fn live(root: &Root) -> Result<Self> {
        Self::guarded(root, None)
    }
    fn guarded(root: &Root, runtime: Option<File>) -> Result<Self> {
        let lock = writer(root)?;
        let temp = Builder::new()
            .prefix(".minecraft-core-stage-")
            .tempdir_in(root.path())?;
        Ok(Self {
            root: root.clone(),
            temp,
            journal: Journal {
                version: 1,
                entries: vec![],
            },
            additions: 0..0,
            names: HashSet::new(),
            unchanged: Vec::new(),
            archive_guards: Vec::new(),
            _lock: lock,
            runtime: runtime.map(|lock| {
                Arc::new(RuntimeLease {
                    root: root.clone(),
                    lock,
                })
            }),
        })
    }
    fn stage(
        &mut self,
        path: &str,
        producer: impl FnOnce(&Path) -> Result<Option<String>>,
    ) -> Result<()> {
        admissible(path)?;
        let key = path.to_lowercase();
        ensure!(!self.names.contains(&key), "Duplicate destination {path}");
        let before = fingerprint(&self.root.child(path)?)?;
        let staged = self
            .temp
            .path()
            .join(format!("{}.new", self.journal.entries.len()));
        let after = producer(&staged)?;
        self.names.insert(key);
        if before == after {
            if after.is_some() {
                fs::remove_file(staged)?;
            }
            self.unchanged.push((path.into(), before));
            return Ok(());
        }
        self.journal.entries.push(Entry {
            path: path.into(),
            before,
            after,
            files: Default::default(),
        });
        Ok(())
    }
    pub(crate) fn staged_digest(&self, path: &str) -> Option<&str> {
        if let Some(e) = self.journal.entries.iter().rev().find(|e| e.path == path) {
            e.after.as_deref()
        } else {
            self.unchanged
                .iter()
                .rev()
                .find(|(name, _)| name == path)
                .and_then(|(_, value)| value.as_deref())
        }
    }
    /// Read the exact payload this transaction will publish. For a local
    /// match, recheck it at commit before retiring the old copy.
    pub(crate) fn verified_input(
        &mut self,
        path: &str,
        digest: &str,
    ) -> Result<std::path::PathBuf> {
        admissible(path)?;
        if let Some((i, entry)) = self
            .journal
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.path == path)
        {
            ensure!(
                entry.after.as_deref() == Some(digest),
                "The staged mod changed. Refresh first."
            );
            return Ok(self.temp.path().join(format!("{i}.new")));
        }
        let file = self.root.child(path)?;
        ensure!(
            fingerprint(&file)?.as_deref() == Some(digest),
            "The installed mod changed. Refresh first."
        );
        self.unchanged.push((path.into(), Some(digest.to_owned())));
        Ok(file)
    }
    pub fn put(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        self.stage(path, |p| {
            write_bytes(p, bytes)?;
            Ok(Some(sha256(p)?))
        })
    }
    pub(crate) fn put_checked(
        &mut self,
        path: &str,
        data: &[u8],
        expected: Option<&str>,
    ) -> Result<()> {
        self.put(path, data)?;
        self.check_before(path, expected)
    }
    /// Validate both ends of a reviewed copy against what actually made it
    /// into the journal. Commit will check the destination again.
    pub(crate) fn copy_checked(
        &mut self,
        path: &str,
        src: &Path,
        before: Option<&str>,
        after: &str,
    ) -> Result<()> {
        self.copy(path, src)?;
        self.check_before(path, before)?;
        ensure!(
            self.staged_digest(path) == Some(after),
            "Prepared file changed during installation"
        );
        Ok(())
    }
    /// A reviewed member hashes the bytes as they are written. This file is
    /// private until commit, which independently checks it against the journal.
    pub(crate) fn stage_member(
        &mut self,
        path: &str,
        member: &crate::archive::Member,
        before: Option<&str>,
        after: &str,
        job: &Job,
    ) -> Result<()> {
        ensure!(member.hash == after, "Review no longer matches the archive");
        self.stage(path, |p| {
            let mut out = File::create_new(p)?;
            member.copy(&mut out, job)?;
            out.sync_all()?;
            Ok(Some(member.hash.clone()))
        })?;
        self.check_before(path, before)
    }

    fn check_before(&self, path: &str, expected: Option<&str>) -> Result<()> {
        let before = if let Some(entry) = self.journal.entries.last().filter(|e| e.path == path) {
            &entry.before
        } else {
            &self
                .unchanged
                .last()
                .filter(|(name, _)| name == path)
                .context("Missing staged file")?
                .1
        };
        ensure!(
            before.as_deref() == expected,
            "{path} has changed. Reload before saving."
        );
        Ok(())
    }
    pub fn json(&mut self, path: &str, value: &impl Serialize) -> Result<()> {
        let data = serde_json::to_vec_pretty(value)?;
        ensure!(
            data.len() as u64 <= crate::storage::JSON_LIMIT,
            "Metadata exceeds file size limit"
        );
        self.put(path, &data)
    }
    pub(crate) fn json_checked(
        &mut self,
        path: &str,
        value: &impl Serialize,
        expected: Option<&str>,
    ) -> Result<()> {
        self.json(path, value)?;
        self.check_before(path, expected)
    }
    pub fn copy(&mut self, path: &str, src: &Path) -> Result<()> {
        self.stage(path, |p| {
            atomic(p, |out| {
                io::copy(&mut File::open(src)?, out)?;
                Ok(())
            })?;
            Ok(Some(sha256(p)?))
        })
    }
    /// Keep downloads on this volume so a verified payload can move directly
    /// into the transaction. The caller must close the workspace before commit.
    pub(crate) fn download_workspace(&self) -> Result<tempfile::TempDir> {
        Ok(Builder::new()
            .prefix("downloads-")
            .tempdir_in(self.temp.path())?)
    }
    pub(crate) fn adopt_download(
        &mut self,
        path: &str,
        source: &Path,
        before: Option<&str>,
        digest: &str,
    ) -> Result<()> {
        ensure!(
            source.starts_with(self.temp.path()),
            "Foreign staged download"
        );
        self.stage(path, |staged| {
            fs::rename(source, staged)?;
            Ok(Some(digest.to_owned()))
        })?;
        // Publication independently verifies this digest before the move.
        self.check_before(path, before)
    }
    pub(crate) fn remove_checked(&mut self, path: &str, digest: &str) -> Result<()> {
        self.remove(path)?;
        self.check_before(path, Some(digest))
    }
    /// Retire a reviewed file reversibly. A previous identical recovery copy
    /// is reusable, but a different one must never be overwritten.
    pub(crate) fn preserve_checked(
        &mut self,
        path: &str,
        digest: &str,
        target: &str,
    ) -> Result<()> {
        match fingerprint(&self.root.child(target)?)? {
            None => self.copy_checked(target, &self.root.child(path)?, None, digest)?,
            Some(existing) => {
                ensure!(
                    existing == digest,
                    "A saved copy of {path} is different. Check the recovery folder."
                );
                self.verified_input(target, digest)?;
            }
        }
        self.remove_checked(path, digest)
    }
    pub fn remove(&mut self, path: &str) -> Result<()> {
        self.stage(path, |_| Ok(None))
    }
    pub fn commit(self, job: &Job) -> Result<()> {
        self.commit_inner(job, None, |_| Ok(()))
    }

    /// Only the last batch of an operation can retire its Cancel button.
    /// Intermediate writes may still be followed by cancellable work.
    pub(crate) fn commit_final(self, job: &Job, phase: &'static str) -> Result<()> {
        self.commit_inner(job, Some(phase), |_| Ok(()))
    }

    /// Run read-only checks while every replaced file can still be rolled
    /// back. A process that can write arbitrary files must use publish.
    pub(crate) fn commit_checked(
        self,
        job: &Job,
        check: impl FnOnce(&Root) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            self.runtime.is_some(),
            "File checks require a stopped instance"
        );
        self.commit_inner(job, Some("Saving server files"), check)
    }

    fn commit_inner(
        self,
        job: &Job,
        phase: Option<&'static str>,
        check: impl FnOnce(&Root) -> Result<()>,
    ) -> Result<()> {
        job.check()?;
        let seal = || -> Result<()> {
            if let Some(label) = phase {
                job.begin_commit()?;
                job.report(label, 0, 0);
            }
            Ok(())
        };
        // A no-op copy can still be an input to other files (for example
        // a manifest). It has no journal entry, so check it once here.
        job.map_files(self.unchanged.len(), "Checking unchanged files", |i| {
            let (path, expected) = &self.unchanged[i];
            ensure!(
                &fingerprint(&self.root.child(path)?)? == expected,
                "{path} changed after review"
            );
            Ok(())
        })?;
        if self.journal.entries.is_empty() {
            check(&self.root)?;
            return seal();
        }
        let Self {
            root,
            temp,
            journal,
            additions,
            archive_guards,
            _lock,
            runtime: _runtime,
            ..
        } = self;
        journal.validate_folders()?;
        journal.validate_archive_removals()?;
        job.map_files(journal.entries.len(), "Checking destinations", |i| {
            let e = &journal.entries[i];
            check_destination(&root.child(&e.path)?, e)
        })?;
        journal.save(&temp.path().join("journal.json"))?;
        job.check()?;
        let target = root.child(TRANSACTION)?;
        ensure!(!target.try_exists()?, "Another operation requires recovery");
        fs::rename(temp.path(), &target)?;
        let stage = Root::open(&target)?;
        let apply = || -> Result<()> {
            journal.apply_entries(&root, additions, job, "Applying changes", |i, e| {
                let dest = root.child(&e.path)?;
                check_destination(&dest, e)?;
                if e.before.is_some() {
                    let backup = stage.child(&format!("{i}.old"))?;
                    fs::rename(&dest, &backup)?;
                    ensure!(
                        e.file_state(&backup)? == e.before,
                        "File changed before rename"
                    );
                }
                if e.after.is_some() {
                    let source = stage.child(&format!("{i}.new"))?;
                    ensure!(
                        e.observed(&source, false, job)? == e.after,
                        "Staged file was changed"
                    );
                    move_new(&source, &root.child(&e.path)?)?;
                }
                Ok(())
            })?;
            check(&root)?;
            // A cancellation that won the race still rolls back every entry.
            // After this boundary only the marker and local cleanup remain.
            seal()?;
            write_bytes(&stage.child("committed")?, b"1")
        };
        if let Err(error) = apply() {
            rollback(&root, &stage, &journal)
                .with_context(|| format!("{error}. The operation needs recovery."))?;
            return Err(error);
        }
        // The reviewed ZIPs are now in private, committed staging. Release
        // these handles before removing the staging folder on Windows.
        drop(archive_guards);
        // Do not report a failed installation when only cleanup failed.
        if let Err(e) = cleanup(&stage, &journal, true) {
            job.report(format!("Saved. Recovery files retained: {e}"), 1, 1);
        }
        Ok(())
    }
}

fn check_destination(path: &Path, entry: &Entry) -> Result<()> {
    if entry.before.is_some() {
        // Windows may allow a rename even though replacing this file in
        // place is forbidden. Do not move or clear the read-only attribute.
        ensure!(
            !path.metadata()?.permissions().readonly(),
            "{} is read-only",
            entry.path
        );
    }
    ensure!(
        entry.file_state(path)? == entry.before,
        "{} changed during the operation",
        entry.path
    );
    Ok(())
}

pub(crate) fn move_new(src: &Path, dest: &Path) -> Result<()> {
    ensure!(
        !dest.try_exists()?,
        "Refusing to overwrite {}",
        dest.display()
    );
    #[cfg(windows)]
    {
        use crate::storage::win32_file_path;
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
        let (from, to) = (win32_file_path(src)?, win32_file_path(dest)?);
        // SAFETY: both strings are live and NUL-terminated, replacement is disabled.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    #[cfg(not(windows))]
    {
        fs::hard_link(src, dest)?;
        fs::remove_file(src)?;
    }
    Ok(())
}

enum Rollback {
    Done,
    Restore {
        remove_live: bool,
        has_original: bool,
    },
}

fn rollback_step(
    e: &Entry,
    old: &Option<String>,
    live: &Option<String>,
    staged: bool,
) -> Result<Rollback> {
    if *live == e.before && old.is_none() {
        return Ok(Rollback::Done);
    }
    ensure!(
        *old == e.before,
        "Original copy cannot be verified for {}",
        e.path
    );
    ensure!(
        live.is_none() || *live == e.after && !staged,
        "{} changed since interruption",
        e.path
    );
    Ok(Rollback::Restore {
        remove_live: live.is_some(),
        has_original: old.is_some(),
    })
}

fn rollback(root: &Root, stage: &Root, journal: &Journal) -> Result<()> {
    for (i, e) in journal.entries.iter().enumerate().rev() {
        let dest = root.child(&e.path)?;
        let backup = stage.child(&format!("{i}.old"))?;
        let new = stage.child(&format!("{i}.new"))?;
        if let Rollback::Restore {
            remove_live,
            has_original,
        } = rollback_step(
            e,
            &e.file_state(&backup)?,
            &e.observed(&dest, false, &Job::default())?,
            new.try_exists()?,
        )? {
            if remove_live {
                move_new(&dest, &new)?;
            }
            if has_original {
                move_new(&backup, &dest)?;
            }
        }
    }
    cleanup(stage, journal, false)
}

// A user may have edited several files while the app was closed. Check *all*
// live and staged bytes before moving the first file or discarding any copies.
// Rollback and cleanup still recheck each item immediately before changing it.
fn check_recovery_files(
    root: &Root,
    stage: &Root,
    journal: &Journal,
    committed: bool,
) -> Result<()> {
    let mut expected = 1 + usize::from(committed);
    for (i, e) in journal.entries.iter().enumerate() {
        let live = e.observed(&root.child(&e.path)?, false, &Job::default())?;
        let old = e.file_state(&stage.child(&format!("{i}.old"))?)?;
        let new = e.observed(
            &stage.child(&format!("{i}.new"))?,
            !committed && live.is_none(),
            &Job::default(),
        )?;
        ensure!(
            old.is_none() || old == e.before,
            "Original copy changed for {}",
            e.path
        );
        ensure!(
            new.is_none() || new == e.after,
            "Recovery copy changed for {}",
            e.path
        );
        expected += usize::from(old.is_some()) + usize::from(new.is_some());
        if committed {
            ensure!(live == e.after, "Committed content has been edited");
        } else {
            rollback_step(e, &old, &live, new.is_some())?;
        }
    }
    let mut actual = 0;
    for entry in fs::read_dir(stage.path())? {
        entry?;
        actual += 1;
    }
    ensure!(actual == expected, "Unexpected files in recovery directory");
    Ok(())
}

fn cleanup(stage: &Root, journal: &Journal, committed: bool) -> Result<()> {
    // Never recursively delete a recovered directory. Remove only the files
    // the journal identifies, checking the recorded content or ZIP identity.
    for (i, e) in journal.entries.iter().enumerate() {
        for (suffix, expected) in [("new", &e.after), ("old", &e.before)] {
            let path = stage.child(&format!("{i}.{suffix}"))?;
            if suffix == "new" && !e.files.is_empty() {
                ensure!(
                    !committed || !path.try_exists()?,
                    "Unexpected pending folder after commit"
                );
                e.discard_folder(&path)?;
                continue;
            }
            if e.discard_archive(&path, suffix, committed)? {
                continue;
            }
            if let Some(hash) = fingerprint(&path)? {
                ensure!(Some(&hash) == expected.as_ref(), "Recovery copy changed");
                fs::remove_file(path)?;
            }
        }
    }
    let expected = if committed { 2 } else { 1 };
    ensure!(
        fs::read_dir(stage.path())?.count() == expected,
        "Unexpected files in recovery directory"
    );
    // Move out of the live position first so a crash during final cleanup
    // cannot turn a committed transaction into an uncommitted one.
    let parent = stage.path().parent().context("No parent")?;
    let detached = parent.join(format!(".minecraft-core-stage-{}", uuid::Uuid::new_v4()));
    fs::rename(stage.path(), &detached)?;
    fs::remove_file(detached.join("journal.json"))?;
    if committed {
        fs::remove_file(detached.join("committed"))?;
    }
    fs::remove_dir(detached)?;
    Ok(())
}

pub fn recover(root: &Root) -> Result<()> {
    let _runtime = root.guard(".minecraft-core-runtime.lock")?;
    let _lock = root.guard(LOCK)?;
    ensure!(needs_recovery(root)?, "No pending recovery");
    let stage = Root::open(&root.child(TRANSACTION)?)?;
    if publication::recover(root, &stage)? {
        return Ok(());
    }
    let journal = Journal::load(&stage.child("journal.json")?)?;
    ensure!(
        matches!(journal.version, 1..=4) && !journal.entries.is_empty(),
        "Unknown transaction format"
    );
    journal.validate_folders()?;
    journal.validate_archive_removals()?;
    let mut names = HashSet::new();
    for e in &journal.entries {
        admissible(&e.path)?;
        ensure!(
            e.before != e.after && names.insert(e.path.to_lowercase()),
            "Invalid journal entry"
        );
        for hash in [e.original_digest(), e.after.as_deref()]
            .into_iter()
            .flatten()
        {
            ensure!(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid recovery digest"
            );
        }
    }
    let marker = stage.child("committed")?;
    let committed = optional_meta(&marker)?.is_some();
    if committed && crate::storage::bytes(&marker, 1)? != b"1" {
        bail!("Invalid commit marker");
    }
    check_recovery_files(root, &stage, &journal, committed)?;
    if committed {
        cleanup(&stage, &journal, true)
    } else {
        rollback(root, &stage, &journal)
    }
}
