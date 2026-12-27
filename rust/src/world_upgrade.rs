//! Upgrade older world layouts on filesystems where Minecraft's temporary
//! hard-link test can succeed but linking existing cloud files cannot.
mod cloud;
mod converter;
#[cfg(test)]
mod tests;
mod working;
use working::working_copy;

use crate::{
    archive, backup, install,
    job::Job,
    packs::plan::Space,
    profile::{Server, world_header},
    storage::{Root, sha256},
    transaction::{Addition, Batch},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
};
use tempfile::TempDir;

pub(crate) fn before_start(root: &Root, config: &Server, java: &Path, job: &Job) -> Result<()> {
    if !cloud::restricted(root.path()) {
        return Ok(());
    }
    let game = match &config.version {
        Some(v) => v.clone(),
        None => install::server_version(root)?.context("Missing server version")?,
    };
    on_restricted_volume(root, &game, java, job)?;
    Ok(())
}

fn on_restricted_volume(root: &Root, game: &str, java: &Path, job: &Job) -> Result<bool> {
    convert(root, game, java, job, Destination::Live)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    Live,
    Unpublished,
}

/// The enclosing pack transaction keeps the original tree intact and
/// discards this directory if preparation or either launch fails.
pub(crate) fn before_publication(root: &Root, game: &str, java: &Path, job: &Job) -> Result<()> {
    if cloud::restricted(root.path()) {
        convert(root, game, java, job, Destination::Unpublished)?;
    }
    Ok(())
}

fn convert(
    root: &Root,
    game: &str,
    java: &Path,
    job: &Job,
    destination: Destination,
) -> Result<bool> {
    job.check()?;
    let [level, ..] = backup::world_names(root)?;
    let path = root.child(&format!("{level}/level.dat"))?;
    if !path.try_exists()? {
        return Ok(false);
    }
    let Some(original) = world_header::header(&path)?.data_version else {
        return Ok(false);
    };
    let Some(bundle) = converter::candidate(root, game, original)? else {
        return Ok(false);
    };
    if destination == Destination::Unpublished {
        ensure!(
            install::eula_accepted(root)?,
            "Accept the Minecraft EULA first"
        );
    }
    job.report("Checking the world format", 0, 0);
    let scratch = local_temp(root)?;
    let temp = Root::open(scratch.path())?;
    let mut batch = Batch::start(root)?;
    for name in [
        bundle.name.as_str(),
        install::RECORD,
        "server.properties",
        crate::profile::SERVER_CONFIG,
    ] {
        if let Some(hash) = crate::storage::fingerprint(&root.child(name)?)? {
            batch.expect_unchanged(name.to_owned(), hash)?;
        }
    }
    if !bundle.prepare(root, &temp, game, original, job)? {
        return Ok(false);
    }
    match converter::run(java, &temp, original, None, job)?.as_str() {
        "false" => return Ok(false),
        "true" => (),
        _ => anyhow::bail!("Minecraft could not confirm the required world upgrade"),
    }
    job.world_upgrade(true);
    let result = (|| {
        let _locks = lock_worlds(root)?;
        let _guard = root.guard(".minecraft-core-backup.lock")?;
        check_source(root, &level, original)?;
        let work = match destination {
            Destination::Live => working_copy(root, &temp, &level, job)?,
            Destination::Unpublished => working::private_copy(root, &temp, &level, job)?,
        };
        let (sandbox, before) = (&work.sandbox, &work.before);
        check_level(sandbox, &level, original)?;
        job.report("Converting a local copy with Minecraft", 0, 0);
        let converted = converter::run(java, &temp, original, Some(&level), job)?;
        ensure!(
            converted == bundle.target.to_string(),
            "Minecraft returned an unexpected world version"
        );
        check_level(sandbox, &level, bundle.target)?;
        let after = snapshot(sandbox, &level, job)?;
        ensure!(!after.is_empty(), "Missing converted world");
        stage(&mut batch, sandbox, before, &after, job)?;
        job.check()?;
        check_source(root, &level, original)?;
        // Per-file fingerprints are verified by the transaction. This extra
        // inventory also catches a late sync of an entirely new file.
        ensure!(
            names(root, &level, job)?
                .iter()
                .map(|(n, _)| n)
                .eq(before.keys()),
            "World files changed during conversion. Wait for sync to finish and retry"
        );
        let verify = |installed: &Root| -> Result<()> {
            check_level(installed, &level, bundle.target)?;
            ensure!(
                backup::world_names(installed)?[0] == level,
                "The active world changed"
            );
            ensure!(
                snapshot(installed, &level, job)? == after,
                "The upgraded files could not be verified"
            );
            Ok(())
        };
        match destination {
            Destination::Live => batch.commit_checked(job, verify)?,
            Destination::Unpublished => {
                // The outer publication owns the final commit and Cancel button.
                batch.commit(job)?;
                verify(root)?;
            }
        }
        Ok(true)
    })();
    job.world_upgrade(false);
    result
}

fn check_level(root: &Root, name: &str, version: i32) -> Result<()> {
    ensure!(
        !root.child(&format!("{name}/filefix"))?.try_exists()?,
        "Minecraft left an incomplete world conversion. Check your backup before retrying"
    );
    ensure!(
        world_header::header(&root.child(&format!("{name}/level.dat"))?)?.data_version
            == Some(version),
        "The world version changed during conversion"
    );
    Ok(())
}

fn check_source(root: &Root, name: &str, version: i32) -> Result<()> {
    ensure!(
        backup::world_names(root)?[0] == name,
        "The active world changed"
    );
    check_level(root, name, version)
}

fn local_temp(root: &Root) -> Result<TempDir> {
    let paths = [
        Some(std::env::temp_dir()),
        std::env::var_os("LOCALAPPDATA").map(|app| std::path::PathBuf::from(app).join("Temp")),
    ];
    for parent in paths.into_iter().flatten() {
        let Ok(path) = Root::open(&parent) else {
            continue;
        };
        if path.path().starts_with(root.path())
            || cloud::synced(path.path())
            || !matches!(path.path().components().next(),Some(std::path::Component::Prefix(p))
                if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
        {
            continue;
        }
        if let Ok(temp) = tempfile::Builder::new()
            .prefix("core-world-")
            .tempdir_in(path.path())
        {
            return Ok(temp);
        }
    }
    anyhow::bail!("World upgrade needs a local Windows temporary folder outside cloud sync")
}

fn check_space(free: Option<u64>, bytes: u64, copies: u64) -> Result<()> {
    let required = bytes
        .checked_mul(copies)
        .and_then(|n| n.checked_add(512 << 20))
        .context("World is too large")?;
    if let Some(free) = free {
        ensure!(
            free >= required,
            "Free another {} MiB for the backup and temporary world upgrade",
            required.saturating_sub(free).div_ceil(1 << 20)
        );
    }
    Ok(())
}

// Keep Minecraft's file lock for the entire read / convert / publish interval.
// The lock itself must stay in place and must never go into the backup.
fn lock_worlds(root: &Root) -> Result<Vec<File>> {
    let mut locks = Vec::new();
    for name in backup::world_names(root)? {
        if root.child(&name)?.is_dir() {
            locks.push(
                root.guard(&format!("{name}/session.lock"))
                    .context("Close the other server before upgrading this world")?,
            );
        }
    }
    Ok(locks)
}

#[derive(PartialEq, Eq)]
struct Item {
    hash: String,
    bytes: u64,
}
type Snapshot = BTreeMap<String, Item>;

fn belongs(path: &str, level: &str) -> bool {
    path.split('/')
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case(level))
        && !path.ends_with("/session.lock")
}

fn names(root: &Root, level: &str, job: &Job) -> Result<Vec<(String, std::path::PathBuf)>> {
    archive::files(root, |name| belongs(name, level), job)
}

fn snapshot(root: &Root, level: &str, job: &Job) -> Result<Snapshot> {
    let files = names(root, level, job)?;
    let checked = job.map_files(files.len(), "Verifying world files", |i| {
        let (name, path) = &files[i];
        let bytes = fs::metadata(path)?.len();
        let hash = sha256(path)?;
        Ok((name.clone(), Item { hash, bytes }))
    })?;
    Ok(checked.into_iter().collect())
}

fn stage(
    batch: &mut Batch,
    copy: &Root,
    before: &Snapshot,
    after: &Snapshot,
    job: &Job,
) -> Result<()> {
    let mut adds = Vec::new();
    let mut edits = Vec::new();
    // Never infer removals outside the exact inventory that was backed up.
    for (path, old) in before {
        if !after.contains_key(path) {
            edits.push((path.as_str(), old.hash.as_str(), None));
        }
    }
    for (path, item) in after {
        let new = Addition::Download {
            root: copy,
            name: path,
            hash: &item.hash,
            bytes: item.bytes,
        };
        match before.get(path) {
            Some(old) if old == item => batch.expect_unchanged(path.clone(), old.hash.clone())?,
            Some(old) => edits.push((path.as_str(), old.hash.as_str(), Some(new))),
            None => adds.push((path.as_str(), new)),
        }
    }
    batch.import_files(&adds, &edits, job)
}
