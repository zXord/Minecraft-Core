use super::*;
#[cfg(test)]
mod tests;

use crate::storage::{linked, portable, simple_name};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use walkdir::WalkDir;

pub(super) const RECORD: &str = "publication.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    version: u8,
    destination: PathBuf,
    previous: Vec<String>,
    candidate: Vec<String>,
    digest: String,
}

// Private staging and lock files are never pack files. The managed JRE is
// shared by old and new installations, and restore points stay independently
// available throughout a swap.
fn included(name: &str) -> bool {
    let top = name.split('/').next().unwrap_or_default();
    !internal(name)
        && !["backups", "java"]
            .iter()
            .any(|v| top.eq_ignore_ascii_case(v))
}

fn top(root: &Root) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(root.path())? {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid server path"))?;
        if !included(&name) {
            continue;
        }
        root.child(simple_name(&name)?)?;
        out.push(name);
    }
    out.sort();
    Ok(out)
}

fn available(to: &Root, name: &str) -> Result<PathBuf> {
    simple_name(name)?;
    ensure!(included(name), "Unexpected server item");
    let destination = to.child(name)?;
    ensure!(
        !destination.try_exists()?,
        "A new file is blocking publication: {name}"
    );
    Ok(destination)
}

fn transfer(from: &Root, to: &Root, names: &[String], job: Option<&Job>) -> Result<()> {
    if job.is_none() {
        // Recovery may be retried after another interruption. Do not move
        // anything if one of the quarantine or restore paths is occupied.
        for name in names {
            available(to, name)?;
        }
    }
    for name in names {
        if let Some(job) = job {
            job.check()?;
        }
        let destination = available(to, name)?;
        fs::rename(from.child(name)?, destination)
            .with_context(|| format!("Could not move {name} during server publication"))?;
    }
    Ok(())
}

/// Include directories and names in the fingerprint, so a folder added during
/// the private boot cannot be silently replaced. Never follow junctions.
fn snapshot(root: &Root, job: &Job, copy_to: Option<&Root>) -> Result<String> {
    snapshot_for(root, job, copy_to, None)
}
fn snapshot_for(
    root: &Root,
    job: &Job,
    copy_to: Option<&Root>,
    only: Option<&[String]>,
) -> Result<String> {
    let mut hash = Sha256::new();
    let mut walk = WalkDir::new(root.path())
        .follow_links(false)
        .min_depth(1)
        .sort_by_file_name()
        .into_iter();
    while let Some(item) = walk.next() {
        job.check()?;
        let item = item?;
        let name = portable(item.path().strip_prefix(root.path())?)?;
        if !included(&name)
            || only.is_some_and(|names| {
                let top = name.split('/').next().unwrap_or_default();
                names.binary_search_by(|n| n.as_str().cmp(top)).is_err()
            })
        {
            if item.file_type().is_dir() {
                walk.skip_current_dir();
            }
            continue;
        }
        record_item(&mut hash, root, &name, copy_to)?;
    }
    Ok(hex::encode(hash.finalize()))
}

fn record_item(hash: &mut Sha256, root: &Root, name: &str, copy_to: Option<&Root>) -> Result<()> {
    let path = root.child(name)?;
    let meta = fs::symlink_metadata(&path)?;
    ensure!(!linked(&meta), "Linked server item: {name}");
    hash.update((name.len() as u64).to_be_bytes());
    hash.update(name.as_bytes());
    hash.update([u8::from(meta.is_dir())]);
    if meta.is_dir() {
        if let Some(dest) = copy_to {
            dest.dir(name)?;
        }
    } else {
        ensure!(meta.is_file(), "Unsupported server item: {name}");
        if let Some(dest) = copy_to {
            let target = dest.child(name)?;
            fs::copy(&path, &target)?;
            hash.update(sha256(&target)?);
        } else {
            hash.update(sha256(&path)?);
        }
    }
    Ok(())
}

// An interruption can split the old server between two roots. Replay the
// original top-level order and each subtree's sorted traversal, ignoring new
// unrelated items. Require exactly one original at every recorded location.
fn check_split_restore(
    root: &Root,
    prior: &Root,
    plan: &Publication,
    staged: &[String],
) -> Result<()> {
    let live = top(root)?;
    let mut hash = Sha256::new();
    for name in &plan.previous {
        let saved = staged.binary_search(name).is_ok();
        ensure!(
            saved != live.binary_search(name).is_ok(),
            "Missing or conflicting original server item: {name}"
        );
        let source = if saved { prior } else { root };
        let base = source.child(name)?;
        for item in WalkDir::new(base)
            .follow_root_links(false)
            .sort_by_file_name()
        {
            let path = item?.into_path();
            let relative = portable(path.strip_prefix(source.path())?)?;
            record_item(&mut hash, source, &relative, None)?;
        }
    }
    ensure!(
        hex::encode(hash.finalize()) == plan.digest,
        "Previous server files changed during recovery"
    );
    Ok(())
}

pub(super) fn has(stage: &Root, name: &str) -> Result<bool> {
    let file = stage.child(name)?;
    if !file.try_exists()? {
        return Ok(false);
    }
    ensure!(
        crate::storage::bytes(&file, 1)? == b"1",
        "Invalid {name} marker"
    );
    Ok(true)
}

fn undo(root: &Root, stage: &Root, plan: &Publication, interrupted: bool) -> Result<()> {
    let prior = Root::open(&stage.child("prior")?)?;
    let publishing = has(stage, "publishing")?;
    let start_restore = publishing && !has(stage, "restoring")?;
    if start_restore {
        // A boot can create hundreds of unlisted files and rewrite existing
        // ones. Quarantine these separately from the untouched prior tree.
        ensure!(
            top(&prior)? == plan.previous
                && snapshot(&prior, &Job::default(), None)? == plan.digest,
            "Previous server tree changed during publication"
        );
        let failed = stage.dir("failed")?;
        let mut failed_items = top(root)?;
        if interrupted {
            // No process owns this journal after a restart. Move only recorded
            // destinations. A user may have added unrelated files since then.
            failed_items.retain(|n| {
                plan.candidate.binary_search(n).is_ok() || plan.previous.binary_search(n).is_ok()
            });
        }
        transfer(root, &failed, &failed_items, None)?;
        write_bytes(&stage.child("restoring")?, b"1")?;
    }
    let names = top(&prior)?;
    ensure!(
        names.iter().all(|n| plan.previous.contains(n)),
        "Unexpected files in the prior server"
    );
    if interrupted && !start_restore {
        check_split_restore(root, &prior, plan, &names)?;
    }
    transfer(&prior, root, &names, None)?;
    ensure!(
        snapshot_for(root, &Job::default(), None, Some(&plan.previous))? == plan.digest,
        "Some server files changed during recovery. Retaining both copies."
    );
    Ok(())
}

fn retain(root: &Root, stage: &Root) -> Result<()> {
    let recovery = root.dir("backups")?;
    let path = recovery.child(&format!("recovered-publication-{}", uuid::Uuid::new_v4()))?;
    fs::rename(stage.path(), path)?;
    Ok(())
}

pub(super) fn recover(root: &Root, stage: &Root) -> Result<bool> {
    if !stage.child(RECORD)?.try_exists()? {
        return Ok(false);
    }
    ensure!(
        !stage.child("journal.json")?.try_exists()?,
        "Ambiguous recovery data"
    );
    let plan: Publication = read_json(&stage.child(RECORD)?)?;
    ensure!(
        plan.version == 1
            && plan.destination == root.path()
            && plan.digest.len() == 64
            && plan.digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "Unrecognized server publication"
    );
    for names in [&plan.previous, &plan.candidate] {
        ensure!(names.is_sorted(), "Unrecognized server publication order");
        let mut seen = HashSet::new();
        for name in names {
            ensure!(
                included(simple_name(name)?) && seen.insert(name.to_lowercase()),
                "Unexpected item in the server publication"
            );
        }
    }
    let publishing = has(stage, "publishing")?;
    let committed = has(stage, "committed")?;
    let restoring = has(stage, "restoring")?;
    ensure!(
        !(committed && restoring) && (!committed && !restoring || publishing),
        "Inconsistent publication state"
    );
    if !committed {
        undo(root, stage, &plan, true)?;
    }
    // A crash loses our private TempDir ownership. Recovered data is moved
    // intact to backups and never recursively removed from a loaded journal.
    retain(root, stage)?;
    Ok(true)
}

fn clean_publication(stage: &Root, plan: &Publication) -> Result<bool> {
    for entry in fs::read_dir(stage.path())? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Ok(false);
        };
        let meta = fs::symlink_metadata(entry.path())?;
        if linked(&meta) {
            return Ok(false);
        }
        match name {
            "prior" | "next" if meta.is_dir() => {}
            RECORD | "publishing" | "committed" if meta.is_file() => {}
            _ => return Ok(false),
        }
    }
    let next = Root::open(&stage.child("next")?)?;
    for entry in fs::read_dir(next.path())? {
        let entry = entry?;
        // A completed world conversion leaves its writer and backup locks
        // alongside the private launcher's runtime lock. Only these empty,
        // regular files may be discarded with the verified prior tree.
        let name = entry.file_name();
        let Some(name @ (LOCK | ".minecraft-core-runtime.lock" | ".minecraft-core-backup.lock")) =
            name.to_str()
        else {
            return Ok(false);
        };
        let meta = fs::symlink_metadata(next.child(name)?)?;
        if !meta.is_file() || linked(&meta) || meta.len() != 0 {
            return Ok(false);
        }
    }
    let prior = Root::open(&stage.child("prior")?)?;
    for entry in fs::read_dir(prior.path())? {
        if !included(&entry?.file_name().to_string_lossy()) {
            return Ok(false);
        }
    }
    Ok(snapshot(&prior, &Job::default(), None)? == plan.digest)
}

impl Batch {
    #[cfg(test)]
    pub(crate) fn publish<T>(
        self,
        job: &Job,
        check_candidate: bool,
        validate: impl Fn(&Root, Option<&File>) -> Result<T>,
    ) -> Result<T> {
        self.publish_prepared(job, check_candidate, |_| Ok(()), validate)
    }

    /// Prepare a private tree, swap only after successful validation, then boot
    /// at the final path while holding both the writer and runtime leases.
    /// The final check may hand off a running server together with its lease.
    pub(crate) fn publish_prepared<T>(
        self,
        job: &Job,
        check_candidate: bool,
        prepare: impl FnOnce(&Root) -> Result<()>,
        validate: impl Fn(&Root, Option<&File>) -> Result<T>,
    ) -> Result<T> {
        self.journal.validate_folders()?;
        let root = &self.root;
        let runtime = self
            .runtime
            .as_ref()
            .context("Publication requires a stopped instance")?;
        job.check()?;
        let stage = Root::open(self.temp.path())?;
        let next = stage.dir("next")?;
        stage.dir("prior")?;
        let previous = top(root)?;
        job.report("Preparing the server copy", 0, 1);
        let digest = snapshot(root, job, Some(&next))?;
        for (name, hash) in &self.unchanged {
            job.check()?;
            ensure!(
                fingerprint(&next.child(name)?)? == *hash,
                "{name} changed after review"
            );
        }
        self.journal.apply_entries(
            &next,
            self.additions.clone(),
            job,
            "Preparing the server copy",
            |i, e| {
                ensure!(
                    included(&e.path),
                    "A runtime file cannot replace application storage"
                );
                let dest = next.child(&e.path)?;
                check_destination(&dest, e)?;
                if e.before.is_some() {
                    fs::remove_file(&dest)?;
                }
                if e.after.is_some() {
                    let staged = stage.child(&format!("{i}.new"))?;
                    ensure!(
                        e.observed(&staged, false, job)? == e.after,
                        "Prepared file changed"
                    );
                    move_new(&staged, &next.child(&e.path)?)?;
                }
                Ok(())
            },
        )?;
        // Prepare only the disposable tree. This includes upgrades that must
        // finish before either the optional test or the first real launch.
        prepare(&next)?;
        job.check()?;
        if check_candidate {
            drop(validate(&next, None)?);
            job.check()?;
        }
        ensure!(
            snapshot(root, job, None)? == digest,
            "The server changed while validating the private copy. Review again."
        );
        let plan = Publication {
            version: 1,
            destination: root.path().to_owned(),
            previous,
            candidate: top(&next)?,
            digest,
        };
        write_json(&stage.child(RECORD)?, &plan)?;
        let location = root.child(TRANSACTION)?;
        ensure!(
            !location.try_exists()?,
            "Another operation requires recovery"
        );
        job.begin_commit()?;
        fs::rename(stage.path(), &location)?;
        let stage = Root::open(&location)?;
        let apply = || -> Result<T> {
            let prior = Root::open(&stage.child("prior")?)?;
            let next = Root::open(&stage.child("next")?)?;
            job.report("Publishing server files", 0, 1);
            transfer(root, &prior, &plan.previous, Some(job))?;
            write_bytes(&stage.child("publishing")?, b"1")?;
            transfer(&next, root, &plan.candidate, Some(job))?;
            let ready = validate(root, Some(&runtime.lock))?;
            job.check()?;
            write_bytes(&stage.child("committed")?, b"1")?;
            Ok(ready)
        };
        match apply() {
            Ok(ready) => {
                // Reclaim only our own private directory, after verifying the
                // exact previous tree. If cleanup fails, preserve it for recovery.
                let safe = clean_publication(&stage, &plan).unwrap_or(false);
                if !safe || fs::rename(stage.path(), self.temp.path()).is_err() {
                    let _ = retain(root, &stage);
                }
                Ok(ready)
            }
            Err(error) => {
                undo(root, &stage, &plan, false)
                    .with_context(|| format!("{error}. Server publication needs recovery."))?;
                if has(&stage, "publishing")? {
                    retain(root, &stage)?;
                } else {
                    fs::rename(stage.path(), self.temp.path())?;
                }
                job.mark_restored();
                Err(error)
            }
        }
    }
}
