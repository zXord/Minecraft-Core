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
    storage::{read_json, simple_name},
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
    world_names_for(level)
}

pub(crate) fn world_names_for(level: &str) -> Result<[String; 3]> {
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
fn revision(name: &str, file: &fs::File, info: &fs::Metadata, metadata: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    let state = (
        name,
        transaction::archive_identity(file)?,
        info.len(),
        info.modified()?,
        info.created().ok(),
        metadata,
    );
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&state)?)))
}
// Listing is read-only. A ZIP can be in use by another application while
// Windows still permits access to its identity and timestamps. Require the
// usual data access and exclusive writer check at cleanup, export or restore.
fn inspect_archive(root: &Root, zip: &str) -> Result<(fs::File, fs::Metadata)> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };
        let name = zip
            .strip_prefix("backups/")
            .context("Expected a backup file")?;
        let path = root.child("backups")?.join(simple_name(name)?);
        let file = fs::File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        // Verify this exact handle, including its link count and resolved path.
        transaction::check_archive(&file, &path)?;
        file
    };
    #[cfg(not(windows))]
    let file = fs::File::open(root.child(zip)?)?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && !crate::storage::linked(&info),
        "Missing backup"
    );
    Ok((file, info))
}

fn read_info(root: &Root, name: &str) -> Result<(Backup, Value)> {
    let (backup, summary, _) = read_record(root, name)?;
    Ok((backup, summary))
}

// History, pin checks and the visible summary must refer to the same
// validated sidecar. Large maps can have hundreds of thousands of entries.
fn read_record(root: &Root, name: &str) -> Result<(Backup, Value, Option<lifecycle::Summary>)> {
    let (zip, meta) = paths(name)?;
    let (file, info) = inspect_archive(root, &zip)?;
    if let Some(metadata) = lifecycle::Summary::read(root, name, &meta, info.len())? {
        let json = metadata.revision_fields();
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
                revision: revision(name, &file, &info, &json)?,
                trigger: "pre-update".into(),
                automatic: false,
                scope: Scope::Full,
                size: info.len(),
            },
            json,
            Some(metadata),
        ));
    }
    let path = root.child(&meta)?;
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
        revision: revision(name, &file, &info, &json)?,
    };
    Ok((backup, json, None))
}

pub fn list(root: &Root) -> Result<Vec<Backup>> {
    list_with_job(root, &Job::default())
}

pub(crate) fn list_with_job(root: &Root, job: &Job) -> Result<Vec<Backup>> {
    job.check()?;
    let dir = root.child("backups")?;
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut items = vec![];
    let mut ordinary = vec![];
    for item in fs::read_dir(dir)? {
        job.check()?;
        let name = item?.file_name();
        let Some(name) = name.to_str().filter(|s| s.ends_with(".zip")) else {
            continue;
        };
        // Restore points may hold full maps of large worlds. Never decode
        // multiple large maps at once, even on a many-core machine.
        if !name.starts_with("restore-point-") {
            ordinary.push(name.to_owned());
        } else if let Ok((info, _)) = read_info(root, name) {
            items.push(info);
        }
    }
    let history = job.map_files(ordinary.len(), "Reading backups", |i| {
        Ok(read_info(root, &ordinary[i]).ok().map(|(info, _)| info))
    })?;
    items.extend(history.into_iter().flatten());
    items.sort_by(|a, b| {
        b.timestamp
            .cmp(&a.timestamp)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(items)
}

pub(crate) fn backup_files(root: &Root, scope: Scope, job: &Job) -> Result<archive::Sources> {
    let worlds = world_names(root)?;
    archive::Sources::scan(root, |name| allowed(name, scope, &worlds), job)
}

pub fn create(root: &Root, scope: Scope, trigger: &str, job: &Job) -> Result<Backup> {
    create_with_resume(root, scope, trigger, job, || {})
}

pub(crate) fn create_with_resume(
    root: &Root,
    scope: Scope,
    trigger: &str,
    job: &Job,
    resume: impl FnOnce(),
) -> Result<Backup> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    #[cfg(feature = "desktop")]
    let started = std::time::Instant::now();
    let files = backup_files(root, scope, job)?;
    #[cfg(feature = "desktop")]
    job.annotate(json!({"backupFiles":files.len(), "backupScanMs":started.elapsed().as_millis()}));
    let backup = publish(root, scope, trigger, job, &files, resume)?;
    #[cfg(feature = "desktop")]
    job.annotate(json!({"backupBytes":backup.size, "backupMs":started.elapsed().as_millis()}));
    job.backup_step(crate::job::BackupStep::Ready, backup.size, backup.size);
    Ok(backup)
}

/// Hash the completed ZIP (including its patched local headers and directory).
/// This used to be an opaque, uncancellable read of the entire archive.
pub(crate) fn archive_digest(file: &mut fs::File, job: &Job) -> Result<String> {
    use crate::job::BackupStep;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek};
    file.rewind()?;
    let size = file.metadata()?.len();
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut bytes = 0;
    let mut progress = archive::BackupBytes::new(job, BackupStep::Verify, size);
    loop {
        job.check()?;
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hash.update(&buf[..read]);
        bytes += read as u64;
        progress.add(job, read);
    }
    ensure!(bytes == size, "Archive changed during verification");
    Ok(hex::encode(hash.finalize()))
}

fn publish(
    root: &Root,
    scope: Scope,
    trigger: &str,
    job: &Job,
    items: &archive::Sources,
    resume: impl FnOnce(),
) -> Result<Backup> {
    ensure!(items.len() != 0, "No files to back up");
    if trigger == "pre-update" && scope == Scope::Full {
        let backup = lifecycle::publish(root, job, items)?;
        resume();
        return Ok(backup);
    }
    let pending = compress(root, trigger, job, items)?;
    // All readers are finished. Hashing and publishing use the private ZIP
    // only, so a live server can save again while the writer lease stays held.
    resume();
    publish_archive(root, scope, trigger, job, pending)
}

// Keep the safety copy private until every selected member, including the
// files we reuse in place, passes extraction. Cancellation or a corrupt
// legacy ZIP leaves no extra entry in Saved backups.
struct PendingArchive {
    temp: tempfile::NamedTempFile,
    level: i64,
}

fn compress(
    root: &Root,
    trigger: &str,
    job: &Job,
    items: &archive::Sources,
) -> Result<PendingArchive> {
    let level = if matches!(
        trigger,
        "before-version-change" | "before-world-upgrade" | "pre-update" | "pre-restore"
    ) {
        1
    } else {
        5
    };
    let mut temp = crate::storage::temp_file_in(root.dir("backups")?.path())?;
    items.write(temp.as_file_mut(), level, job, false)?;
    Ok(PendingArchive { temp, level })
}

/// Block external deletion or writes to the recovery ZIP and sidecar until
/// the entire world transaction finishes, including any rollback.
#[cfg(windows)]
pub(crate) fn pin_world_copy(
    root: &Root,
    item: &Backup,
    verify: bool,
    job: &Job,
) -> Result<[fs::File; 2]> {
    let (zip, meta) = paths(&item.name)?;
    let mut file = open_source(&root.child(&zip)?)?;
    let sidecar = open_source(&root.child(&meta)?)?;
    let (current, meta) = read_info(root, &item.name)?;
    ensure!(
        current == *item && !current.automatic,
        "World backup changed"
    );
    if verify {
        let digest = meta["sha256"].as_str().context("Missing backup checksum")?;
        ensure!(
            archive_digest(&mut file, job)? == digest,
            "World backup checksum mismatch"
        );
    }
    Ok([file, sidecar])
}

/// The caller holds the backup lock through extraction and publication
/// of the converted world. Record exactly what was read into each ZIP member.
#[cfg(windows)]
pub(crate) fn world_upgrade_copy(
    root: &Root,
    files: &mut archive::Sources,
    job: &Job,
) -> Result<Backup> {
    files.track_saved_bytes();
    let trigger = "before-world-upgrade";
    let archive = compress(root, trigger, job, files)?;
    publish_archive(root, Scope::World, trigger, job, archive)
}

fn publish_archive(
    root: &Root,
    scope: Scope,
    trigger: &str,
    job: &Job,
    pending: PendingArchive,
) -> Result<Backup> {
    let PendingArchive { mut temp, level } = pending;
    temp.as_file().sync_all()?;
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
    let automated = matches!(trigger, "auto" | "manual-auto" | "app-launch");
    let size = temp.as_file().metadata()?.len();
    let digest = archive_digest(temp.as_file_mut(), job)?;
    let json = json!({"type":scope,"timestamp":Utc::now().to_rfc3339(),"size":size,"sha256":digest,"trigger":trigger,
        "automated":automated,"source":trigger,"compressionLevel":level,"status":"complete"});
    publish_pair(temp, &zip, &meta, &serde_json::to_vec(&json)?, job)?;
    Ok(read_info(root, &name)?.0)
}

// Listing uses .zip as the publication marker. Finish both files before that
// marker appears, and never overwrite a concurrent backup.
fn publish_pair(
    temp: tempfile::NamedTempFile,
    zip: &Path,
    meta: &Path,
    data: &[u8],
    job: &Job,
) -> Result<()> {
    use std::io::Write;
    let mut record = crate::storage::temp_file_in(meta.parent().context("No backup directory")?)?;
    record.write_all(data)?;
    record.as_file().sync_all()?;
    job.check()?;
    let metadata = crate::storage::publish_new(record, meta)?;
    if let Err(e) = crate::storage::publish_new(temp, zip) {
        drop(metadata);
        if crate::storage::bytes(meta, data.len() as u64).is_ok_and(|bytes| bytes == data) {
            let _ = fs::remove_file(meta);
        }
        return Err(e.into());
    }
    Ok(())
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
    remove_entries(root, names, None, None, job)
}

pub(crate) fn delete_reviewed(root: &Root, items: &[Backup], job: &Job) -> Result<()> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    let names: Vec<_> = items.iter().map(|item| item.name.clone()).collect();
    remove_entries(root, &names, Some(items), None, job)
}

const SAVED: &str = "backups/.minecraft-core-retention.json";
pub(crate) const FINISHING_CLEANUP: &str = "Finishing cleanup";

pub fn storage_saved(root: &Root) -> Result<u64> {
    crate::storage::read_or_default(&root.child(SAVED)?)
}

/// Recheck the inventory under the same lock as publication and rename. Only
/// automatic archives in the reviewed inventory are eligible for pruning.
pub(crate) fn prune(root: &Root, items: &[Backup], names: &[String], job: &Job) -> Result<()> {
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    ensure!(
        list_with_job(root, job)? == items,
        "The backup list changed. Preview the policy again."
    );
    remove_entries(root, names, Some(items), Some(storage_saved(root)?), job)
}

fn remove_entries(
    root: &Root,
    names: &[String],
    reviewed: Option<&[Backup]>,
    previous_savings: Option<u64>,
    job: &Job,
) -> Result<()> {
    ensure!(!names.is_empty(), "Choose backups first");
    let mut batch = Batch::live(root)?;
    let reviewed = reviewed.map(|items| {
        items
            .iter()
            .map(|item| (item.name.as_str(), item))
            .collect::<std::collections::HashMap<_, _>>()
    });
    let mut bytes = 0u64;
    for (index, name) in names.iter().enumerate() {
        job.check()?;
        job.report("Checking backups", index as u64, names.len() as u64);
        let (zip, meta) = paths(name)?;
        batch.remove_backup_zip(&zip)?;
        batch.remove(&meta)?;
        let (current, _, point) = read_record(root, name)?;
        ensure!(
            reviewed
                .as_ref()
                .is_none_or(|items| items.get(name.as_str()).copied() == Some(&current)),
            "Backup changed. Refresh the list before deleting."
        );
        ensure!(
            previous_savings.is_none() || current.eligible_for_cleanup(),
            "Only automatic backups can be pruned"
        );
        bytes = bytes.saturating_add(current.size);
        if let Some(point) = point {
            ensure!(
                !point.pinned,
                "This restore point is pinned and cannot be deleted"
            );
        }
    }
    if let Some(saved) = previous_savings {
        batch.json(SAVED, &saved.saturating_add(bytes))?;
    }
    batch.commit_final(job, FINISHING_CLEANUP)?;
    #[cfg(feature = "desktop")]
    job.annotate(json!({"backupsRemoved":names.len(), "removedBytes":bytes}));
    Ok(())
}

/// Keep the source pinned from before the revision check through the
/// last read. A backup that is still being written may be listed, but
/// cannot be exported or restored until its writer closes it.
fn open_source(path: &Path) -> Result<fs::File> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options
        .open(path)
        .context("Cannot open the backup. Close any program writing to it and try again.")?;
    #[cfg(windows)]
    transaction::check_archive(&file, path)?;
    Ok(file)
}

pub fn export(root: &Root, name: &str, destination: &Path, job: &Job) -> Result<()> {
    export_reviewed(root, &read_info(root, name)?.0, destination, job)
}

pub(crate) fn export_reviewed(
    root: &Root,
    item: &Backup,
    destination: &Path,
    job: &Job,
) -> Result<()> {
    job.check()?;
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    let file = open_source(&root.child(&paths(&item.name)?.0)?)?;
    let (current, meta) = read_info(root, &item.name)?;
    ensure!(
        current == *item,
        "Backup changed. Refresh the list before exporting."
    );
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
    let mut copy = crate::storage::temp_file_in(dir.path())?;
    let mut progress = archive::BackupBytes::new(job, crate::job::BackupStep::Export, item.size);
    ensure!(
        archive::copy_progress(
            file,
            copy.as_file_mut(),
            item.size,
            job,
            Some(&mut progress)
        )? == item.size,
        "Backup changed during export"
    );
    copy.as_file().sync_all()?;
    if let Some(hash) = meta["sha256"].as_str() {
        ensure!(
            archive_digest(copy.as_file_mut(), job)? == hash,
            "Export checksum mismatch"
        );
    }
    job.check()?;
    crate::storage::publish_new(copy, &path)?;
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
    let (item, meta, point) = read_record(root, name)?;
    ensure!(
        item.scope == Scope::Full && item.trigger == "pre-update",
        "Select a full server restore point"
    );
    if let Some(point) = point {
        point.history.verify_history(root)?;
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

pub(crate) const FINISHING_RESTORE: &str = "Finishing restore";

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
        |batch, staging, previous| {
            release_extraction(root, staging, job)?;
            batch.commit_final(job, FINISHING_RESTORE)?;
            Ok(previous)
        },
    )
}

/// The batch now owns every replacement. Retire only this run's private
/// extraction before any change to live files. If Windows stops the app
/// during publication, journal recovery can then clean up all pending data.
pub(crate) fn release_extraction(root: &Root, staging: tempfile::TempDir, job: &Job) -> Result<()> {
    job.check()?;
    job.report("Clearing temporary restore files", 0, 0);
    staging
        .close()
        .context("Could not clear temporary restore files")?;
    job.check()?;
    assert_world_idle(root)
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
    finish: impl FnOnce(Batch, tempfile::TempDir, Option<Backup>) -> Result<T>,
) -> Result<T> {
    let rollback = matches!(review, Review::Rollback(_));
    let _lock = root.guard(".minecraft-core-backup.lock")?;
    assert_world_idle(root)?;
    if scope == Scope::Full && managed(root)? && !rollback {
        bail!("Open Content → Modpack → Actions to choose a restore point or detach the modpack.");
    }
    let zip = root.child(&paths(name)?.0)?;
    let mut archive = open_source(&zip)?;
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
    if let Some(hash) = meta["sha256"].as_str() {
        ensure!(
            archive_digest(&mut archive, job)? == hash,
            "Backup checksum mismatch"
        );
        verify_snapshot(root, name, &zip, job)?;
    }
    let staging = tempfile::Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(root.path())?;
    let extracted = Root::open(staging.path())?;
    let worlds = world_names(root)?;
    let purpose = if rollback {
        archive::Extraction::Rollback
    } else {
        archive::Extraction::Restore
    };
    let plan = archive::Selection::open(&zip, job, |path| {
        ensure!(
            !transaction::internal(path)
                && !path
                    .split('/')
                    .next()
                    .unwrap_or_default()
                    .eq_ignore_ascii_case("backups"),
            "Invalid backup contents"
        );
        Ok(allowed(path, scope, &worlds))
    })?;
    let incoming: HashSet<_> = plan.names().map(str::to_lowercase).collect();
    ensure!(!incoming.is_empty(), "No matching files in this backup");
    if scope == Scope::Full {
        ensure!(
            plan.names().any(|s| matches!(
                s,
                "server.properties" | "server.jar" | ".minecraft-core.json"
            )),
            "Missing server files"
        );
    }
    let mut existing = backup_files(root, scope, job)?;
    let mut batch = Batch::start(root)?;
    let (pending, saved) = if !rollback && existing.len() > 0 {
        existing.track_saved_bytes();
        let pending = compress(root, "pre-restore", job, &existing)?;
        (Some(pending), existing.saved_files()?)
    } else {
        (None, Default::default())
    };
    let archive::Extracted {
        files: selected,
        reused,
    } = batch.extract_restore(plan, &extracted, job, purpose, |path| {
        // Restore still needs to reconcile download permissions. Managed
        // rollback also needs every member for independent runtime checks.
        if saved.is_empty() || path.eq_ignore_ascii_case(crate::profile::SERVER_CONFIG) {
            return None;
        }
        saved.get(&path.to_lowercase()).map(String::as_str)
    })?;
    let previous = if let Some(pending) = pending {
        Some(publish_archive(root, scope, "pre-restore", job, pending)?)
    } else if rollback && existing.len() > 0 {
        Some(publish(root, scope, "pre-update", job, &existing, || {})?)
    } else {
        None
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
    for path in existing.names() {
        if !protected(path) && !incoming.contains(&path.to_lowercase()) {
            batch.remove(path)?;
        }
    }
    let mut copies = Vec::with_capacity(selected.len());
    for path in &selected {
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
    if rollback {
        batch.restore_copies(&extracted, &copies, job)?;
    } else {
        batch.restore_extracted(&staging, &copies, job)?;
        batch.guard_restore(saved, reused)?;
    }
    assert_world_idle(root)?;
    finish(batch, staging, previous)
}

pub fn delete_world(root: &Root, job: &Job) -> Result<Backup> {
    assert_world_idle(root)?;
    let mut batch = Batch::start(root)?;
    let snapshot = create(root, Scope::World, "pre-delete", job)?;
    for path in backup_files(root, Scope::World, job)?.names() {
        batch.remove(path)?;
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
mod measure;

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn history_can_be_cancelled_and_preserves_ties_and_partial_entries() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = Root::open(folder.path())?;
        let dir = root.dir("backups")?;
        for i in (0..32).rev() {
            fs::write(dir.child(&format!("test-{i:02}.zip"))?, [i])?;
            let status = if i == 17 { "writing" } else { "complete" };
            let meta = json!({"status":status,"timestamp":"2026-11-01T00:00:00Z"});
            fs::write(dir.child(&format!("test-{i:02}.json"))?, meta.to_string())?;
        }
        fs::write(dir.child("restore-point-incomplete.zip")?, b"partial")?;
        let job = Job::default();
        job.cancel();
        assert!(list_with_job(&root, &job).is_err());
        let history = list_with_job(&root, &Job::default())?;
        assert_eq!(history.len(), 31);
        assert!(history.windows(2).all(|pair| pair[0].name < pair[1].name));
        assert_eq!(history[17].name, "test-18.zip");
        assert_eq!(history, list(&root)?);
        Ok(())
    }

    #[test]
    fn restore_finishes_without_offering_cancellation_after_publication() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let world = root.dir("world")?.child("level.dat")?;
        fs::write(&world, "saved")?;
        let point = create(&root, Scope::World, "manual", &Job::default())?;
        fs::write(&world, "later")?;

        let cancelled = Job::observed();
        assert!(cancelled.request_cancel());
        assert!(restore(&root, &point.name, Scope::World, &cancelled).is_err());
        assert_eq!(fs::read(&world)?, b"later");

        for changed in [true, false] {
            let job = Job::observed();
            let safety = restore(&root, &point.name, Scope::World, &job)?;
            assert!(safety.is_some());
            assert_eq!(fs::read(&world)?, b"saved");
            let labels = job.take_steps();
            let cleared = labels
                .iter()
                .position(|s| s == "Clearing temporary restore files")
                .expect("discard the private extraction before replacing live files");
            let applied = labels.iter().position(|s| s == "Applying changes");
            assert_eq!(applied.is_some(), changed);
            if let Some(at) = applied {
                assert!(cleared < at);
            }
            assert_eq!(job.progress().label, "Finishing restore");
            assert_eq!(job.progress().total, 0);
            assert!(!job.request_cancel());
            assert!(!transaction::needs_recovery(&root)?);
        }
        Ok(())
    }

    #[test]
    fn backup_export_reports_both_stages_and_never_publishes_a_cancelled_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?.dir("server")?;
        fs::write(root.dir("world")?.child("level.dat")?, b"terrain")?;
        let item = create(&root, Scope::World, "manual", &Job::default())?;
        let dest = temp.path().join("world.zip");
        let job = Job::observed();
        job.cancel();
        assert!(export(&root, &item.name, &dest, &job).is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
        let job = Job::observed();
        export(&root, &item.name, &dest, &job)?;
        assert_eq!(fs::metadata(dest)?.len(), item.size);
        let steps = job.take_steps().into_iter().collect::<Vec<_>>();
        assert_eq!(steps, ["Copying backup", "Checking backup"]);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn an_active_zip_writer_blocks_export_and_restore_but_does_not_hide_the_backup() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?.dir("server")?;
        fs::write(root.dir("world")?.child("level.dat")?, b"terrain")?;
        let job = Job::default();
        let item = create(&root, Scope::World, "manual", &job)?;
        let dest = temp.path().join("world.zip");
        let writer = fs::File::options()
            .write(true)
            .open(root.child(&paths(&item.name)?.0)?)?;
        assert_eq!(list(&root)?.len(), 1);
        assert!(export(&root, &item.name, &dest, &job).is_err());
        assert!(restore(&root, &item.name, Scope::World, &job).is_err());
        assert!(!dest.exists());
        drop(writer);
        export(&root, &item.name, &dest, &job)?;
        assert_eq!(fs::metadata(dest)?.len(), item.size);
        Ok(())
    }

    #[test]
    fn cleanup_retires_cancel_only_after_the_last_reversible_deletion() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = Root::open(sandbox.path())?;
        fs::write(root.dir("world")?.child("level.dat")?, b"keep the world")?;
        let manual = create(&root, Scope::World, "manual", &Job::default())?;
        let auto = create(&root, Scope::World, "auto", &Job::default())?;
        let all = list(&root)?;
        let name = std::slice::from_ref(&auto.name);
        let cancelled = Job::observed();
        assert!(cancelled.request_cancel());
        assert!(prune(&root, &all, name, &cancelled).is_err());
        assert_eq!(list(&root)?, all);
        assert_eq!(storage_saved(&root)?, 0);
        for policy in [true, false] {
            let job = Job::observed();
            if policy {
                prune(&root, &all, name, &job)?;
                assert_eq!(list(&root)?.as_slice(), std::slice::from_ref(&manual));
            } else {
                delete_reviewed(&root, std::slice::from_ref(&manual), &job)?;
                assert!(list(&root)?.is_empty());
            }
            assert_eq!(job.progress().label, "Finishing cleanup");
            assert_eq!(job.progress().total, 0);
            assert!(!job.request_cancel());
            assert_eq!(storage_saved(&root)?, auto.size);
        }
        assert_eq!(fs::read(root.child("world/level.dat")?)?, b"keep the world");
        Ok(())
    }

    #[test]
    fn live_saves_resume_before_verification_without_changing_the_captured_world() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = Root::open(sandbox.path())?;
        let path = root.dir("world")?.child("level.dat")?;
        fs::write(&path, b"saved in snapshot")?;
        let job = Job::observed();
        let mut observed = None;
        let item = create_with_resume(&root, Scope::World, "manual", &job, || {
            observed = Some((job.progress().label, list(&root).unwrap().len()));
            fs::write(&path, b"next play session").unwrap();
        })?;
        assert_eq!(observed, Some(("Finishing archive".into(), 0)));
        assert_eq!(fs::read(&path)?, b"next play session");
        assert_eq!(list(&root)?.as_slice(), std::slice::from_ref(&item));
        let copy = root.dir("inspection")?;
        archive::extract(
            &root.child(&format!("backups/{}", item.name))?,
            &copy,
            &Job::default(),
        )?;
        assert_eq!(
            fs::read(copy.child("world/level.dat")?)?,
            b"saved in snapshot"
        );

        let stopped = Job::observed();
        let result = create_with_resume(&root, Scope::World, "auto", &stopped, || stopped.cancel());
        assert!(result.is_err());
        assert_eq!(list(&root)?, [item]);
        assert_eq!(fs::read(path)?, b"next play session");
        Ok(())
    }

    #[test]
    fn restore_cannot_overwrite_a_change_made_while_staging_the_safety_copy() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = Root::open(sandbox.path())?;
        let level = root.dir("world")?.child("level.dat")?;
        let job = Job::observed();
        for created in [false, true] {
            fs::write(&level, b"captured")?;
            let mut items = backup_files(&root, Scope::World, &job)?;
            items.track_saved_bytes();
            assert!(items.saved_files().is_err());
            let pending = compress(&root, "pre-restore", &job, &items)?;
            let expected = items.saved_files()?;
            let target = if created {
                root.child("world/new.dat")?
            } else {
                level.clone()
            };
            fs::write(&target, b"new data")?;
            {
                let mut batch = Batch::start(&root)?;
                batch.put("world/level.dat", b"from archive")?;
                if created {
                    batch.put("world/new.dat", b"replacing")?;
                }
                let error = batch.guard_restore(expected, Vec::new()).unwrap_err();
                assert!(error.to_string().contains("changed during restore"));
            }
            drop(pending);
            assert_eq!(fs::read(target)?, b"new data");
            assert!(list(&root)?.is_empty());
            assert!(!transaction::needs_recovery(&root)?);
        }
        Ok(())
    }

    #[test]
    fn full_restore_checks_large_members_and_identical_settings_before_reuse() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = Root::open(sandbox.path())?;
        let large = root.dir("world")?.child("bulk.dat")?;
        let size = (16 << 20) + 128;
        let bytes: Vec<u8> = (0..size).map(|k| (k % 37) as u8).collect();
        fs::write(&large, &bytes)?;
        fs::write(root.child("server.properties")?, b"level-name=world")?;
        fs::write(
            root.child(crate::profile::SERVER_CONFIG)?,
            br#"{"allowServerDownloads":false}"#,
        )?;
        assert!(!crate::profile::Server::downloads_enabled(&root));
        let job = Job::observed();
        let item = create(&root, Scope::Full, "manual", &job)?;
        fs::write(&large, vec![32; size])?;
        restore_with(
            &root,
            &item.name,
            Scope::Full,
            &job,
            Review::Archive(&item),
            |batch, scratch, safety| {
                let stage = Root::open(scratch.path())?;
                assert!(!stage.child("server.properties")?.exists());
                assert!(stage.child(crate::profile::SERVER_CONFIG)?.is_file());
                assert!(stage.child("world/bulk.dat")?.is_file());
                assert!(safety.is_some());
                batch.commit(&job)
            },
        )?;
        assert_eq!(fs::read(large)?, bytes);
        assert!(!crate::profile::Server::downloads_enabled(&root));
        Ok(())
    }

    #[test]
    fn changed_world_files_go_straight_to_verified_slots_with_no_intermediate_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        root.dir("world")?;
        let job = Job::default();
        let names = ["world/level.dat", "world/long.dat", "world/empty.dat"];
        let wanted: [&[u8]; 3] = [b"old", b"older data", b""];
        for (name, bytes) in names.iter().zip(wanted) {
            fs::write(root.child(name)?, bytes)?;
        }
        let archive = create(&root, Scope::World, "manual", &job)?;
        for name in names {
            fs::write(root.child(name)?, b"new")?;
        }
        let previous = restore_with(
            &root,
            &archive.name,
            Scope::World,
            &job,
            Review::Archive(&archive),
            |mut batch, scratch, safety| {
                let extracted = Root::open(scratch.path())?;
                for (name, bytes) in names.iter().zip(wanted) {
                    assert!(!extracted.child(name)?.exists(), "extra copy of {name}");
                    let digest = batch
                        .staged_digest(name)
                        .context("missing replacement")?
                        .to_owned();
                    assert_eq!(fs::read(batch.verified_input(name, &digest)?)?, bytes);
                    assert_eq!(fs::read(root.child(name)?)?, b"new");
                }
                release_extraction(&root, scratch, &job)?;
                batch.commit(&job)?;
                safety.context("missing safety copy")
            },
        )?;
        for (name, bytes) in names.iter().zip(wanted) {
            assert_eq!(fs::read(root.child(name)?)?, bytes);
        }
        restore(&root, &previous.name, Scope::World, &job)?;
        for name in names {
            assert_eq!(fs::read(root.child(name)?)?, b"new");
        }
        assert!(!transaction::needs_recovery(&root)?);
        Ok(())
    }

    #[test]
    fn staged_world_replacements_recheck_cancellation_and_both_copies() -> Result<()> {
        for action in ["cancel", "live edit", "slot edit"] {
            let sandbox = tempfile::tempdir()?;
            let root = Root::open(sandbox.path())?;
            let level = root.dir("world")?.child("level.dat")?;
            let job = Job::observed();
            fs::write(&level, b"archive")?;
            let original = create(&root, Scope::World, "manual", &job)?;
            fs::write(&level, b"current")?;
            restore_with(
                &root,
                &original.name,
                Scope::World,
                &job,
                Review::Archive(&original),
                |mut batch, scratch, previous| {
                    assert!(previous.is_some());
                    release_extraction(&root, scratch, &job)?;
                    let path = "world/level.dat";
                    let digest = batch
                        .staged_digest(path)
                        .context("missing staged data")?
                        .to_owned();
                    let staged = batch.verified_input(path, &digest)?;
                    match action {
                        "cancel" => job.cancel(),
                        "live edit" => fs::write(&level, b"new edit")?,
                        _ => fs::write(&staged, b"unreviewed")?,
                    }
                    assert!(batch.commit_final(&job, FINISHING_RESTORE).is_err());
                    Ok(())
                },
            )?;
            let expected = if action == "live edit" {
                "new edit"
            } else {
                "current"
            };
            assert_eq!(fs::read_to_string(&level)?, expected);
            // A changed private slot must stay recoverable for inspection.
            assert_eq!(transaction::needs_recovery(&root)?, action == "slot edit");
            if action == "slot edit" {
                assert!(transaction::recover(&root).is_err());
                assert_eq!(fs::read(&level)?, b"current");
            }
        }
        Ok(())
    }

    #[test]
    fn restore_reuses_matching_live_members_only_until_the_final_check() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = Root::open(sandbox.path())?;
        let same = root.dir("world/region")?.child("r.0.0.mca")?;
        let change = root.child("world/level.dat")?;
        let added = root.child("world/after.dat")?;
        let missing = root.child("world/before.dat")?;
        fs::write(&same, vec![42; 256 * 1024])?;
        fs::write(&change, b"old")?;
        fs::write(&missing, b"previous")?;
        fs::write(root.child("world/empty")?, [])?;
        let job = Job::observed();
        let item = create(&root, Scope::World, "manual", &job)?;
        fs::write(&change, b"new")?;
        fs::write(&added, b"extra")?;
        fs::remove_file(&missing)?;
        let previous = restore_with(
            &root,
            &item.name,
            Scope::World,
            &job,
            Review::Archive(&item),
            |mut batch, scratch, previous| {
                let staging = Root::open(scratch.path())?;
                assert!(
                    !staging.child("world/region/r.0.0.mca")?.exists(),
                    "a matching region was materialized"
                );
                assert!(!staging.child("world/empty")?.exists());
                assert!(!staging.child("world/level.dat")?.exists());
                let hash = batch
                    .staged_digest("world/level.dat")
                    .context("missing staged file")?
                    .to_owned();
                assert_eq!(
                    fs::read(batch.verified_input("world/level.dat", &hash)?)?,
                    b"old"
                );
                assert_eq!(fs::read(staging.child("world/before.dat")?)?, b"previous");
                fs::write(&same, b"changed after review")?;
                assert!(batch.commit(&job).is_err());
                previous.context("Missing safety point")
            },
        )?;
        assert_eq!(fs::read(&same)?, b"changed after review");
        assert_eq!(fs::read(&change)?, b"new");
        assert_eq!(fs::read(&added)?, b"extra");
        assert!(!missing.exists());
        restore(&root, &previous.name, Scope::World, &Job::default())?;
        assert_eq!(fs::read(&same)?, vec![42; 256 * 1024]);
        assert_eq!(fs::read(&change)?, b"new");
        assert!(!transaction::needs_recovery(&root)?);
        Ok(())
    }

    #[test]
    fn a_damaged_legacy_zip_cannot_publish_a_speculative_safety_copy() -> Result<()> {
        use std::io::Write;
        let sandbox = tempfile::tempdir()?;
        let root = Root::open(sandbox.path())?;
        let target = root.dir("world")?.child("level.dat")?;
        fs::write(&target, b"good")?;
        let archive = root.dir("backups")?.child("backup-world-legacy.zip")?;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer.start_file(
            "world/level.dat",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )?;
        writer.write_all(b"good")?;
        let mut data = writer.finish()?.into_inner();
        let i = data
            .windows(4)
            .position(|w| w == b"good")
            .context("missing payload")?;
        data[i] = b'b';
        fs::write(&archive, data)?;
        let before = list(&root)?;
        assert_eq!(before.len(), 1);
        let error = restore(&root, &before[0].name, Scope::World, &Job::default()).unwrap_err();
        assert!(
            format!("{error:#}").to_lowercase().contains("checksum")
                || format!("{error:#}").to_lowercase().contains("crc"),
            "{error:#}"
        );
        assert_eq!(before, list(&root)?);
        assert_eq!(fs::read_dir(root.child("backups")?)?.count(), 1);
        assert_eq!(fs::read(target)?, b"good");
        assert!(!transaction::needs_recovery(&root)?);
        Ok(())
    }

    #[test]
    fn restoring_only_the_world_never_materializes_the_rest_of_the_server() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let world = root.dir("world")?.child("level.dat")?;
        let map = root.dir("maps")?.child("tile.png")?;
        let module = root.dir("mods")?.child("example.jar")?;
        fs::write(&world, b"wanted")?;
        fs::write(&map, b"map")?;
        fs::write(&module, b"module")?;
        fs::write(root.child("server.properties")?, b"level-name=world\n")?;
        let job = Job::default();
        let full = create(&root, Scope::Full, "manual", &job)?;
        fs::write(&world, b"latest")?;
        fs::write(&map, b"current map")?;
        fs::write(&module, b"current module")?;
        let previous = restore_with(
            &root,
            &full.name,
            Scope::World,
            &job,
            Review::Archive(&full),
            |batch, scratch, previous| {
                let staging = Root::open(scratch.path())?;
                assert!(!staging.child("mods")?.exists());
                assert!(!staging.child("maps")?.exists());
                assert!(!staging.child("server.properties")?.exists());
                batch.commit(&job)?;
                previous.context("Expected a safety backup")
            },
        )?;
        assert_eq!(fs::read(&world)?, b"wanted");
        assert_eq!(fs::read(map)?, b"current map");
        assert_eq!(fs::read(module)?, b"current module");
        restore(&root, &previous.name, Scope::World, &job)?;
        assert_eq!(fs::read(&world)?, b"latest");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_rejects_a_different_zip_even_when_dates_and_size_match() -> Result<()> {
        use std::os::windows::fs::FileTimesExt;
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let file = root.dir("backups")?.child("save.zip")?;
        fs::write(&file, b"one")?;
        let before = list(&root)?;
        let recorded = file.metadata()?;
        let saved = root.child("original")?;
        fs::rename(&file, &saved)?;
        fs::write(&file, b"two")?;
        fs::File::options().write(true).open(&file)?.set_times(
            fs::FileTimes::new()
                .set_created(recorded.created()?)
                .set_modified(recorded.modified()?),
        )?;
        assert!(delete_reviewed(&root, &before, &Job::default()).is_err());
        assert_eq!(fs::read(file)?, b"two");
        assert_eq!(fs::read(saved)?, b"one");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn legacy_directory_case_keeps_archives_visible_and_deletable() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let path = root.dir("Backups")?.child("manual.zip")?;
        fs::write(&path, b"legacy")?;
        if !root.path().join("backups").try_exists()? {
            // The test directory uses case-sensitive names.
            return Ok(());
        }
        let review = list(&root)?;
        assert_eq!(review.len(), 1);
        delete_reviewed(&root, &review, &Job::default())?;
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn listing_a_busy_archive_needs_no_data_access_but_cleanup_still_waits() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let backups = root.dir("backups")?;
        let path = backups.child("example.zip")?;
        fs::write(&path, b"archive being scanned")?;
        fs::write(backups.child("example.json")?, br#"{"trigger":"manual"}"#)?;
        let before = list(&root)?;
        assert_eq!(before.len(), 1);
        let reader = fs::File::options().read(true).share_mode(0).open(&path)?;
        assert_eq!(list(&root)?, before);
        assert!(delete_reviewed(&root, &before, &Job::default()).is_err());
        drop(reader);
        assert_eq!(fs::read(path)?, b"archive being scanned");
        assert_eq!(list(&root)?, before);
        assert!(!transaction::needs_recovery(&root)?);
        Ok(())
    }

    #[test]
    fn listing_never_includes_archives_with_another_hard_link() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let backups = root.dir("backups")?;
        let path = backups.child("linked.zip")?;
        fs::write(&path, b"keep both")?;
        fs::hard_link(&path, root.child("outside")?)?;
        assert!(list(&root)?.is_empty());
        assert!(delete(&root, "linked.zip").is_err());
        assert_eq!(fs::read(path)?, b"keep both");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_never_moves_an_archive_held_by_a_writer_or_its_siblings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let backups = root.dir("backups")?;
        let files = ["a.zip", "b.zip"];
        for name in files {
            fs::write(backups.child(name)?, name)?;
        }
        let lock = fs::File::options()
            .write(true)
            .open(backups.child("b.zip")?)?;
        let review = list(&root)?;
        assert_eq!(review.len(), 2);
        assert!(delete_reviewed(&root, &review, &Job::default()).is_err());
        drop(lock);
        assert_eq!(list(&root)?, review);
        assert!(!transaction::needs_recovery(&root)?);
        delete_reviewed(&root, &review, &Job::default())?;
        assert!(list(&root)?.is_empty());
        Ok(())
    }

    #[test]
    fn publication_preserves_preexisting_files_and_discards_cancelled_pairs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let temp = || crate::storage::temp_file_in(dir.path());
        let zip = dir.path().join("test.zip");
        let meta = dir.path().join("test.json");
        let job = Job::default();
        job.cancel();
        assert!(publish_pair(temp()?, &zip, &meta, b"new", &job).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        fs::write(&zip, b"original")?;
        assert!(publish_pair(temp()?, &zip, &meta, b"new", &Job::default()).is_err());
        assert!(!meta.exists());
        assert_eq!(fs::read(&zip)?, b"original");
        fs::remove_file(&zip)?;
        fs::write(&meta, b"keep")?;
        assert!(publish_pair(temp()?, &zip, &meta, b"new", &Job::default()).is_err());
        assert_eq!(fs::read(meta)?, b"keep");
        assert!(!zip.exists());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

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
        crate::storage::write_json(&path, &changed)?;
        fs::write(&world, b"after")?;
        assert!(rename_reviewed(&root, &copy, "new").is_err());
        let export_dir = tempfile::tempdir()?;
        let target = export_dir.path().join("test.zip");
        let error = export_reviewed(&root, &copy, &target, &job).unwrap_err();
        assert!(error.to_string().contains("Backup changed"));
        assert!(!target.exists());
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
