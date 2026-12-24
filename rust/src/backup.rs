use crate::{job::Job, storage::Root};
pub(crate) mod lifecycle;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Full,
    World,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub name: String,
    pub scope: Scope,
    pub size: u64,
    pub timestamp: i64,
    pub automatic: bool,
    pub trigger: String,
    /// The identity shown by the desktop and browser when requesting confirmation.
    pub revision: String,
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Retention {
    pub max_count: Option<usize>,
    pub max_age: Option<u64>,
    pub max_size: Option<u64>,
    pub min_keep: usize,
}
use crate::{
    archive,
    properties::Properties,
    storage::{atomic, read_json, sha256, simple_name, write_json},
    transaction::{self, Batch},
};
use anyhow::{Context, ensure};
use chrono::{DateTime, Local, Utc};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::Path};

impl Backup {
    pub(crate) fn eligible_for_cleanup(&self) -> bool {
        self.automatic && matches!(self.trigger.as_str(), "auto" | "manual-auto" | "app-launch")
    }
}

impl Retention {
    pub fn preview(&self, items: &[Backup], now: i64) -> Result<Vec<String>> {
        ensure!(
            self.max_count != Some(0) && self.max_size != Some(0) && self.max_age != Some(0),
            "Retention limits must be positive"
        );
        let mut autos: Vec<_> = items.iter().filter(|b| b.eligible_for_cleanup()).collect();
        autos.sort_by_key(|b| b.timestamp);
        let mut size = autos.iter().map(|b| b.size as u128).sum::<u128>();
        let mut result = vec![];
        for (i, b) in autos.iter().enumerate() {
            let left = autos.len() - i;
            if left <= self.min_keep.max(1) {
                break;
            }
            if self
                .max_age
                .is_some_and(|limit| now.saturating_sub(b.timestamp).max(0) as u64 > limit)
                || self.max_size.is_some_and(|limit| size > limit as u128)
                || self.max_count.is_some_and(|limit| left > limit)
            {
                result.push(b.name.clone());
                size -= b.size as u128;
            } else {
                break;
            }
        }
        Ok(result)
    }
}

pub fn world_names(root: &Root) -> Result<[String; 3]> {
    let properties = Properties::load(root)?;
    let level = properties
        .get("level-name")
        .filter(|s| !s.is_empty())
        .unwrap_or("world");
    simple_name(level)?;
    let key = level.to_lowercase();
    ensure!(
        !matches!(
            key.as_str(),
            "backups"
                | "logs"
                | "config"
                | "mods"
                | "libraries"
                | "versions"
                | "runtime"
                | "assets"
                | "plugins"
                | "saves"
        ) && !key.starts_with('.'),
        "Invalid world folder"
    );
    Ok([
        level.into(),
        format!("{level}_nether"),
        format!("{level}_the_end"),
    ])
}

fn allowed(name: &str, scope: Scope, worlds: &[String]) -> bool {
    let first = name.split('/').next().unwrap_or_default();
    if transaction::internal(name)
        || first.eq_ignore_ascii_case("backups")
        || name.ends_with("/session.lock")
    {
        return false;
    }
    scope == Scope::Full || worlds.iter().any(|w| first.eq_ignore_ascii_case(w))
}

fn managed(root: &Root) -> Result<bool> {
    crate::packs::state::active(root, crate::profile::Kind::Server)
}

fn paths(name: &str) -> Result<(String, String)> {
    simple_name(name)?;
    let stem = name.strip_suffix(".zip").context("Choose a ZIP backup")?;
    simple_name(stem)?;
    Ok((format!("backups/{name}"), format!("backups/{stem}.json")))
}

// Include file timestamps independently of the displayed date from legacy
// metadata. Listing backups must not stream gigabytes of archive data.
// Restoration separately verifies the full archive against its checksum.
fn revision(name: &str, info: &fs::Metadata, metadata: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    let state = (
        name,
        info.len(),
        info.modified()?,
        info.created().ok(),
        metadata,
    );
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&state)?)))
}
fn read_info(root: &Root, name: &str) -> Result<(Backup, Value)> {
    let (zip, meta) = paths(name)?;
    let info = root.child(&zip)?.metadata()?;
    ensure!(info.is_file(), "Missing backup");
    let path = root.child(&meta)?;
    if let Some(metadata) = lifecycle::metadata(root, name)? {
        let json = metadata.summary();
        let timestamp = DateTime::parse_from_rfc3339(
            json["createdAt"]
                .as_str()
                .context("Missing creation date")?,
        )?
        .timestamp_millis();
        return Ok((
            Backup {
                name: name.into(),
                timestamp,
                revision: revision(name, &info, &json)?,
                trigger: "pre-update".into(),
                automatic: false,
                scope: Scope::Full,
                size: info.len(),
            },
            json,
        ));
    }
    let json: Value = if path.try_exists()? {
        read_json(&path)?
    } else {
        json!({})
    };
    ensure!(
        json["kind"] != lifecycle::KIND,
        "The restore point name does not match its metadata"
    );
    ensure!(
        json.get("status").is_none_or(|s| s == "complete"),
        "Backup did not finish"
    );
    let trigger = json["trigger"]
        .as_str()
        .or(json["source"].as_str())
        .unwrap_or("manual")
        .to_owned();
    let scope = match json["type"].as_str() {
        Some("full") => Scope::Full,
        Some("world") => Scope::World,
        _ if name.starts_with("backup-full-") => Scope::Full,
        _ => Scope::World,
    };
    let timestamp = json["timestamp"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis())
        .unwrap_or(DateTime::<Utc>::from(info.modified()?).timestamp_millis());
    let automatic = json["automated"].as_bool().unwrap_or(matches!(
        trigger.as_str(),
        "auto" | "app-launch" | "manual-auto"
    ));
    let backup = Backup {
        name: name.into(),
        scope,
        size: info.len(),
        timestamp,
        automatic,
        trigger,
        revision: revision(name, &info, &json)?,
    };
    Ok((backup, json))
}

pub fn list(root: &Root) -> Result<Vec<Backup>> {
    let dir = root.child("backups")?;
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut items = vec![];
    for item in fs::read_dir(dir)? {
        let entry = item?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|s| s.ends_with(".zip")) else {
            continue;
        };
        if let Ok((info, _)) = read_info(root, name) {
            items.push(info);
        }
    }
    items.sort_by(|a, b| {
        b.timestamp
            .cmp(&a.timestamp)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(items)
}

fn backup_files(root: &Root, scope: Scope, job: &Job) -> Result<Vec<(String, std::path::PathBuf)>> {
    let worlds = world_names(root)?;
    archive::files(root, |name| allowed(name, scope, &worlds), job)
}

pub fn create(root: &Root, scope: Scope, trigger: &str, job: &Job) -> Result<Backup> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    let files = backup_files(root, scope, job)?;
    publish(root, scope, trigger, job, &files)
}

fn publish(
    root: &Root,
    scope: Scope,
    trigger: &str,
    job: &Job,
    items: &[(String, std::path::PathBuf)],
) -> Result<Backup> {
    ensure!(!items.is_empty(), "No files to back up");
    if trigger == "pre-update" && scope == Scope::Full {
        return lifecycle::publish(root, job, items);
    }
    root.dir("backups")?;
    let stamp = Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let label = if scope == Scope::Full {
        "full"
    } else {
        "world"
    };
    let mut suffix = String::new();
    let (name, zip, meta) = loop {
        let name = format!("backup-{label}-{stamp}{suffix}.zip");
        let (zip, meta) = paths(&name)?;
        let (zip, meta) = (root.child(&zip)?, root.child(&meta)?);
        if !zip.try_exists()? && !meta.try_exists()? {
            break (name, zip, meta);
        }
        suffix = format!("-{}", uuid::Uuid::new_v4().simple());
    };
    let level = if trigger == "pre-update" { 1 } else { 5 };
    let automated = matches!(trigger, "auto" | "manual-auto" | "app-launch");
    atomic(&zip, |out| archive::compress(out, items, level, job))?;
    let size = zip.metadata()?.len();
    let json = json!({"type":scope,"timestamp":Utc::now().to_rfc3339(),"size":size,"sha256":sha256(&zip)?,"trigger":trigger,
        "automated":automated,"source":trigger,"compressionLevel":level,"status":"complete"});
    write_json(&meta, &json)?;
    Ok(read_info(root, &name)?.0)
}

pub fn rename(root: &Root, name: &str, new_name: &str) -> Result<()> {
    rename_reviewed(root, &read_info(root, name)?.0, new_name)
}
pub(crate) fn rename_reviewed(root: &Root, item: &Backup, new_name: &str) -> Result<()> {
    let name = item.name.as_str();
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    let target = format!(
        "{}.zip",
        new_name
            .trim()
            .strip_suffix(".zip")
            .unwrap_or(new_name.trim())
    );
    ensure!(
        !name.starts_with("restore-point-") && !target.starts_with("restore-point-"),
        "Lifecycle restore point names are immutable"
    );
    ensure!(
        read_info(root, name)?.0 == *item,
        "Backup changed. Refresh the list before renaming."
    );
    if name == target {
        return Ok(());
    }
    let (old, meta) = paths(name)?;
    let (new, new_meta) = paths(&target)?;
    let (old, meta, new, new_meta) = (
        root.child(&old)?,
        root.child(&meta)?,
        root.child(&new)?,
        root.child(&new_meta)?,
    );
    ensure!(
        old.is_file() && !new.try_exists()? && !new_meta.try_exists()?,
        "Backup missing or name in use"
    );
    let has_meta = meta.try_exists()?;
    fs::rename(&old, &new)?;
    if has_meta && let Err(e) = fs::rename(&meta, &new_meta) {
        fs::rename(&new, &old)?;
        return Err(e.into());
    }
    Ok(())
}

pub fn delete(root: &Root, name: &str) -> Result<()> {
    delete_group(root, &[name.to_owned()], &Job::default())
}

pub fn delete_group(root: &Root, names: &[String], job: &Job) -> Result<()> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    remove_entries(root, names, None, job)
}

pub(crate) fn delete_reviewed(root: &Root, items: &[Backup], job: &Job) -> Result<()> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    let mut names = Vec::with_capacity(items.len());
    for item in items {
        job.check()?;
        ensure!(
            read_info(root, &item.name)?.0 == *item,
            "Backup changed. Refresh the list before deleting."
        );
        names.push(item.name.clone());
    }
    remove_entries(root, &names, None, job)
}

const SAVED: &str = "backups/.minecraft-core-retention.json";

pub fn storage_saved(root: &Root) -> Result<u64> {
    crate::storage::read_or_default(&root.child(SAVED)?)
}

/// Recheck the inventory under the same lock as publication and rename. Only
/// automatic archives in the reviewed inventory are eligible for pruning.
pub(crate) fn prune(root: &Root, items: &[Backup], names: &[String], job: &Job) -> Result<()> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    ensure!(
        list(root)? == items,
        "The backup list changed. Preview the policy again."
    );
    let mut saved = storage_saved(root)?;
    for name in names {
        let item = items
            .iter()
            .find(|b| &b.name == name && b.eligible_for_cleanup())
            .context("Only automatic backups can be pruned")?;
        saved = saved.saturating_add(item.size);
    }
    remove_entries(root, names, Some(saved), job)
}

fn remove_entries(root: &Root, names: &[String], saved: Option<u64>, job: &Job) -> Result<()> {
    ensure!(!names.is_empty(), "Choose backups first");
    let mut batch = Batch::live(root)?;
    if let Some(saved) = saved {
        batch.json(SAVED, &saved)?;
    }
    for name in names {
        job.check()?;
        let (zip, meta) = paths(name)?;
        ensure!(root.child(&zip)?.is_file(), "Backup not found: {name}");
        if let Some(point) = lifecycle::metadata(root, name)? {
            ensure!(
                !point.pinned(),
                "This restore point is pinned and cannot be deleted"
            );
        } else {
            read_info(root, name)?;
        }
        batch.remove(&zip)?;
        batch.remove(&meta)?;
    }
    batch.commit(job)
}

pub fn export(root: &Root, name: &str, destination: &Path, job: &Job) -> Result<()> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    let (item, meta) = read_info(root, name)?;
    let file = fs::File::open(root.child(&paths(name)?.0)?)?;
    let dir = Root::open(
        destination
            .parent()
            .context("Choose a destination folder")?,
    )?;
    let path = dir.child(simple_name(
        destination
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid destination")?,
    )?)?;
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            && !path.try_exists()?,
        "Choose an unused ZIP file name"
    );
    ensure!(
        !crate::storage::overlaps(root.path(), &path),
        "Export the backup outside the server folder"
    );
    let mut copy = tempfile::NamedTempFile::new_in(dir.path())?;
    ensure!(
        archive::copy_bounded(file, copy.as_file_mut(), item.size, job)? == item.size,
        "Backup changed during export"
    );
    copy.as_file().sync_all()?;
    if let Some(hash) = meta["sha256"].as_str() {
        ensure!(sha256(copy.path())? == hash, "Export checksum mismatch");
    }
    job.check()?;
    copy.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn assert_world_idle(root: &Root) -> Result<()> {
    for world in world_names(root)? {
        let path = root.child(&format!("{world}/session.lock"))?;
        if path.try_exists()? {
            let file = fs::OpenOptions::new().read(true).write(true).open(&path)?;
            file.try_lock()
                .map_err(|_| anyhow::anyhow!("The world is open in another server"))?;
        }
    }
    Ok(())
}

pub(crate) fn point(root: &Root, name: &str) -> Result<(std::path::PathBuf, String)> {
    let (item, meta) = read_info(root, name)?;
    ensure!(
        item.scope == Scope::Full && item.trigger == "pre-update",
        "Select a full server restore point"
    );
    if let Some(point) = lifecycle::metadata(root, name)? {
        point.verify_history(root)?;
    }
    let hash = meta["sha256"]
        .as_str()
        .context("Restore point has no checksum")?;
    Ok((root.child(&paths(name)?.0)?, hash.to_owned()))
}

pub(crate) fn verify_snapshot(root: &Root, name: &str, path: &Path, job: &Job) -> Result<()> {
    if let Some(point) = lifecycle::metadata(root, name)? {
        point.verify_history(root)?;
        point.verify_contents(path, job)?;
    }
    Ok(())
}

pub fn restore(root: &Root, name: &str, scope: Scope, job: &Job) -> Result<Option<Backup>> {
    restore_reviewed(root, &read_info(root, name)?.0, scope, job)
}
pub(crate) fn restore_reviewed(
    root: &Root,
    item: &Backup,
    scope: Scope,
    job: &Job,
) -> Result<Option<Backup>> {
    restore_with(
        root,
        &item.name,
        scope,
        job,
        Review::Archive(item),
        |batch, _, previous| {
            batch.commit(job)?;
            Ok(previous)
        },
    )
}

pub(crate) enum Review<'a> {
    Archive(&'a Backup),
    Rollback(Option<&'a str>),
}
pub(crate) fn restore_with<T>(
    root: &Root,
    name: &str,
    scope: Scope,
    job: &Job,
    review: Review<'_>,
    finish: impl FnOnce(Batch, &Root, Option<Backup>) -> Result<T>,
) -> Result<T> {
    let rollback = matches!(review, Review::Rollback(_));
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    assert_world_idle(root)?;
    if scope == Scope::Full && managed(root)? && !rollback {
        bail!("Open Content → Modpack → Actions to choose a restore point or detach the modpack.");
    }
    let (item, meta) = read_info(root, name)?;
    match review {
        Review::Archive(expected) => ensure!(
            item == *expected,
            "Backup changed. Refresh the list before restoring."
        ),
        Review::Rollback(expected) => ensure!(
            expected.is_none_or(|hash| meta["sha256"] == hash),
            "The restore point changed after review"
        ),
    }
    ensure!(
        rollback || scope != Scope::Full || meta["kind"] != lifecycle::KIND,
        "Review this restore point in the Modpack tab"
    );
    ensure!(
        scope != Scope::Full || item.scope == Scope::Full,
        "A world backup cannot replace a full server"
    );
    if rollback {
        ensure!(
            item.trigger == "pre-update" && meta["sha256"].is_string(),
            "Invalid restore point"
        );
    }
    let zip = root.child(&paths(name)?.0)?;
    #[cfg(windows)]
    let _archive_lease = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&zip)?
    };
    if let Some(hash) = meta["sha256"].as_str() {
        ensure!(sha256(&zip)? == hash, "Backup checksum mismatch");
        verify_snapshot(root, name, &zip, job)?;
    }
    let staging = tempfile::Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(root.path())?;
    let extracted = Root::open(staging.path())?;
    let files = archive::extract(&zip, &extracted, job)?;
    let worlds = world_names(root)?;
    let mut selected = vec![];
    for path in &files {
        ensure!(
            !transaction::internal(path)
                && !path
                    .split('/')
                    .next()
                    .unwrap_or_default()
                    .eq_ignore_ascii_case("backups"),
            "Invalid backup contents"
        );
        if allowed(path, scope, &worlds) {
            selected.push(path);
        }
    }
    ensure!(!selected.is_empty(), "No matching files in this backup");
    if scope == Scope::Full {
        ensure!(
            selected.iter().any(|s| s.as_str() == "server.properties"
                || s.as_str() == "server.jar"
                || s.as_str() == ".minecraft-core.json"),
            "Missing server files"
        );
    }
    let existing = backup_files(root, scope, job)?;
    let mut batch = Batch::start(root)?;
    let previous = if existing.is_empty() {
        None
    } else {
        Some(publish(
            root,
            scope,
            if rollback {
                "pre-update"
            } else {
                "pre-restore"
            },
            job,
            &existing,
        )?)
    };
    // Managed rollback owns these records separately. Keep shared Java
    // installations and the current history, and advance the revision in
    // the same transaction as the restored files.
    let protected = |path: &str| {
        rollback
            && (path
                .split('/')
                .next()
                .is_some_and(|p| p.eq_ignore_ascii_case("java"))
                || path.rsplit_once('/').is_some_and(|(folder, _)| {
                    folder.eq_ignore_ascii_case(crate::packs::state::AUDIT_DIRECTORY)
                })
                || [
                    crate::packs::state::HISTORY,
                    crate::profile::SERVER_CONFIG,
                    crate::install::MANAGED,
                ]
                .iter()
                .any(|n| path.eq_ignore_ascii_case(n)))
    };
    let incoming: HashSet<_> = selected.iter().map(|s| s.to_lowercase()).collect();
    for (path, _) in &existing {
        if !protected(path) && !incoming.contains(&path.to_lowercase()) {
            batch.remove(path)?;
        }
    }
    let mut copies = Vec::with_capacity(selected.len());
    for path in selected {
        job.check()?;
        if protected(path) {
            continue;
        }
        // Lost settings grant no permission. Restoring an older grant must
        // also respect an explicit denial. Keep the original backup intact.
        if scope == Scope::Full
            && path.eq_ignore_ascii_case(crate::profile::SERVER_CONFIG)
            && !crate::profile::Server::downloads_enabled(root)
        {
            let mut settings: serde_json::Map<String, Value> =
                crate::storage::read_json(&extracted.child(path)?)?;
            settings.insert("allowServerDownloads".into(), false.into());
            batch.json(path, &settings)?;
        } else {
            copies.push(path.as_str());
        }
    }
    batch.restore_copies(&extracted, &copies, job)?;
    assert_world_idle(root)?;
    finish(batch, &extracted, previous)
}

pub fn delete_world(root: &Root, job: &Job) -> Result<Backup> {
    assert_world_idle(root)?;
    let mut batch = Batch::start(root)?;
    let snapshot = create(root, Scope::World, "pre-delete", job)?;
    for (path, _) in backup_files(root, Scope::World, job)? {
        batch.remove(&path)?;
    }
    assert_world_idle(root)?;
    batch.commit(job)?;
    Ok(snapshot)
}

pub fn folder_size(dir: &Path) -> Result<u64> {
    let mut size = 0u64;
    for entry in walkdir::WalkDir::new(dir).follow_links(false) {
        let entry = entry?;
        if entry.file_type().is_file() {
            size = size.saturating_add(entry.metadata()?.len());
        }
    }
    Ok(size)
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn replaced_archive_invalidates_every_open_action_without_touching_siblings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let job = Job::default();
        let world = root.dir("world")?.child("level.dat")?;
        fs::write(&world, b"before")?;
        let copy = create(&root, Scope::World, "manual", &job)?;
        let kept = create(&root, Scope::World, "manual", &job)?;
        let (_, path) = paths(&copy.name)?;
        let path = root.child(&path)?;
        let mut changed: Value = read_json(&path)?;
        changed["newOwner"] = json!(true);
        write_json(&path, &changed)?;
        fs::write(&world, b"after")?;
        assert!(rename_reviewed(&root, &copy, "new").is_err());
        assert!(restore_reviewed(&root, &copy, Scope::World, &job).is_err());
        assert!(delete_reviewed(&root, &[kept, copy], &job).is_err());
        assert_eq!(fs::read(world)?, b"after");
        assert_eq!(list(&root)?.len(), 2);
        Ok(())
    }
    #[test]
    fn prune_revalidates_the_review_and_counts_only_published_deletions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let job = Job::default();
        let path = root.dir("world")?.child("level.dat")?;
        std::fs::write(path, "fixture")?;
        let a = create(&root, Scope::World, "auto", &job)?;
        let old = list(&root)?;
        let manual = create(&root, Scope::World, "manual", &job)?;
        let first = std::slice::from_ref(&a.name);
        assert!(prune(&root, &old, first, &job).is_err());
        let current = list(&root)?;
        assert_eq!(current.len(), 2);
        assert!(prune(&root, &current, std::slice::from_ref(&manual.name), &job).is_err());
        assert_eq!(storage_saved(&root)?, 0);
        prune(&root, &current, first, &job)?;
        assert_eq!(list(&root)?, [manual]);
        assert_eq!(storage_saved(&root)?, a.size);
        Ok(())
    }
}
