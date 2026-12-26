//! The pack manager's restore points are full, immutable snapshots. A
//! completed operation identifies exactly one archive and its byte digest.
//! Regular world backups and legacy full backups use a separate contract.
use super::*;
use crate::{profile::Server, runtime::Runtime, storage};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

mod catalog;
pub(super) use catalog::Summary;

pub(super) const KIND: &str = "minecraft-core-lifecycle-restore-point";
// Each file needs its own path, size and hexadecimal digest. Even a map
// with ordinary short paths outgrows 8 MiB at about 60,000 files. Keep
// this allowance specific to restore points, never to ordinary settings.
const LIMIT: u64 = 64 << 20;
const MAX_ENTRIES: usize = 200_000;

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
struct Entry {
    // Property order is significant for JSON.stringify(scope.entries).
    path: String,
    #[serde(rename = "type")]
    kind: String,
    size: u64,
    sha256: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Contents {
    schema_version: u8,
    entries: Vec<Entry>,
    total_bytes: u64,
    file_count: usize,
    scope_sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Metadata {
    schema_version: u8,
    kind: String,
    id: String,
    name: String,
    sha256: String,
    size: u64,
    scope_sha256: String,
    scope: Contents,
    source_revision: u64,
    source_runtime: Option<Runtime>,
    operation_id: String,
    created_at: String,
    pins: Vec<String>,
}

fn identifier(text: &str) -> bool {
    text.len() <= 128
        && text
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}
fn digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn entries_digest(entries: &[Entry]) -> Result<String> {
    // Hash the canonical JSON in bounded chunks. Avoid constructing a
    // second copy of a large manifest while validating the first one.
    use std::io::{BufWriter, Write};
    let mut digest = Sha256::new();
    let mut out = BufWriter::new(&mut digest);
    serde_json::to_writer(&mut out, entries)?;
    out.flush()?;
    drop(out);
    Ok(hex::encode(digest.finalize()))
}

// Count the same explicit parent entries as the ZIP writer. An oversized
// inventory must fail before compressing gigabytes of server data.
fn check_capacity<'a>(names: impl Iterator<Item = &'a str>, job: &Job) -> Result<()> {
    let mut parents = HashSet::new();
    for (i, name) in names.enumerate() {
        job.check()?;
        for (end, _) in name.match_indices('/') {
            parents.insert(&name[..end]);
        }
        ensure!(
            i + parents.len() < MAX_ENTRIES,
            "A modpack restore point can contain up to 200,000 files and folders"
        );
    }
    Ok(())
}
fn entries(path: &Path, job: &Job) -> Result<Vec<Entry>> {
    let files = archive::verified_entries(path, job)?;
    Ok(files
        .into_iter()
        .map(|(item, sha256)| Entry {
            path: if item.dir {
                format!("{}/", item.path)
            } else {
                item.path
            },
            kind: if item.dir { "directory" } else { "file" }.into(),
            size: item.size,
            sha256,
        })
        .collect())
}

impl Metadata {
    pub(super) fn validate(&self, name: &str, size: u64) -> Result<()> {
        ensure!(
            self.schema_version == 1
                && self.kind == KIND
                && self.name == name
                && name.starts_with("restore-point-")
                && name.ends_with(".zip")
                && name.len() <= 198
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                && identifier(&self.id)
                && identifier(&self.operation_id)
                && self.source_revision <= 9_007_199_254_740_991
                && self.size == size
                && size > 0
                && digest(&self.sha256)
                && self.scope.schema_version == 1
                && self.scope.entries.len() <= MAX_ENTRIES
                && self.scope_sha256 == self.scope.scope_sha256
                && self.scope_sha256 == entries_digest(&self.scope.entries)?,
            "Invalid restore point metadata"
        );
        ensure!(
            DateTime::parse_from_rfc3339(&self.created_at).is_ok(),
            "Invalid restore point time"
        );
        if let Some(rt) = &self.source_runtime {
            rt.validate()?;
        }
        let mut pins = HashSet::new();
        ensure!(
            self.pins.iter().all(|id| identifier(id) && pins.insert(id)),
            "Invalid restore point pins"
        );
        let mut names = HashSet::new();
        let mut bytes = 0_u64;
        let mut count = 0;
        for entry in &self.scope.entries {
            let key = entry.path.strip_suffix('/').unwrap_or(&entry.path);
            storage::relative(key)?;
            ensure!(
                names.insert(key.to_lowercase())
                    && !transaction::internal(key)
                    && !key
                        .split('/')
                        .next()
                        .unwrap_or_default()
                        .eq_ignore_ascii_case("backups"),
                "Invalid restore point path"
            );
            if entry.kind == "file" {
                ensure!(
                    !entry.path.ends_with('/') && entry.sha256.as_ref().is_some_and(|s| digest(s)),
                    "Invalid restore point file"
                );
                count += 1;
                bytes = bytes
                    .checked_add(entry.size)
                    .context("Archive size overflow")?;
            } else {
                ensure!(
                    entry.kind == "directory"
                        && entry.path.ends_with('/')
                        && entry.sha256.is_none()
                        && entry.size == 0,
                    "Invalid restore point folder"
                );
            }
        }
        ensure!(
            count == self.scope.file_count && bytes == self.scope.total_bytes,
            "Invalid restore point size"
        );
        Ok(())
    }
    pub(super) fn verify_history(&self, root: &Root) -> Result<()> {
        catalog::History::from(self).verify_history(root)
    }
    pub(super) fn verify_contents(&self, path: &Path, job: &Job) -> Result<()> {
        let mut expected = self
            .scope
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry))
            .collect::<BTreeMap<_, _>>();
        for entry in entries(path, job)? {
            ensure!(
                expected.remove(entry.path.as_str()) == Some(&entry),
                "Restore point file mismatch: {}",
                entry.path
            );
        }
        ensure!(expected.is_empty(), "Incomplete restore point");
        Ok(())
    }
    pub(crate) fn attach(&self, record: &mut Value) -> Result<()> {
        ensure!(
            record["sourceRevision"] == self.source_revision,
            "The server revision changed after snapshotting"
        );
        record["operationId"] = self.operation_id.clone().into();
        record["restorePointId"] = self.id.clone().into();
        record["restorePointSha256"] = self.sha256.clone().into();
        record["restorePointTotalBytes"] = self.scope.total_bytes.to_string().into();
        if let Some(runtime) = &self.source_runtime {
            record["sourceRuntime"] = json!(runtime);
        }
        Ok(())
    }
    pub(crate) fn operation_id(&self) -> &str {
        &self.operation_id
    }
}

#[cfg(feature = "desktop")]
pub(crate) fn available(root: &Root, history: &mut [Value]) -> Result<Vec<Backup>> {
    let dir = root.child("backups")?;
    if !dir.try_exists()? {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for file in fs::read_dir(dir)? {
        let name = file?.file_name();
        let Some(name) = name.to_str().filter(|n| n.ends_with(".zip")) else {
            continue;
        };
        let Ok((backup, data, point)) = read_record(root, name) else {
            continue;
        };
        if let Some(point) = point {
            let Ok(i) = point.history.link(history) else {
                continue;
            };
            history[i]["safetyPoint"] = name.into();
            items.push(backup);
        } else if backup.scope == Scope::Full
            && backup.trigger == "pre-update"
            && data["sha256"].as_str().is_some_and(digest)
        {
            items.push(backup);
        }
    }
    items.sort_by(|a, b| {
        b.timestamp
            .cmp(&a.timestamp)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(items)
}

pub(crate) fn metadata(root: &Root, name: &str) -> Result<Option<Metadata>> {
    let (zip, meta) = paths(name)?;
    if !name.starts_with("restore-point-") {
        return Ok(None);
    }
    let (_archive, info) = inspect_archive(root, &zip)?;
    let bytes = read_manifest(root, &meta)?;
    Ok(Some(parse_manifest(&bytes, name, info.len())?))
}

fn parse_manifest(bytes: &[u8], name: &str, length: u64) -> Result<Metadata> {
    let data: Metadata = serde_json::from_slice(bytes)?;
    data.validate(name, length)?;
    Ok(data)
}

fn read_manifest(root: &Root, meta: &str) -> Result<Vec<u8>> {
    let pending = format!(
        "{}.pending.json",
        meta.strip_suffix(".json")
            .context("Missing metadata path")?
    );
    ensure!(
        !root.child(&pending)?.try_exists()?,
        "There is an unfinished restore point"
    );
    storage::bytes(&root.child(meta)?, LIMIT)
}

pub(super) fn publish(root: &Root, job: &Job, items: &archive::Sources) -> Result<Backup> {
    check_capacity(items.names(), job)?;
    let dir = root.dir("backups")?;
    let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let token = Uuid::new_v4();
    let name = format!("restore-point-{}-{token}.zip", now.replace(':', "-"));
    let (archive_path, metadata_path) = paths(&name)?;
    let archive_path = root.child(&archive_path)?;
    let metadata_path = root.child(&metadata_path)?;
    ensure!(
        !archive_path.try_exists()? && !metadata_path.try_exists()?,
        "Restore point already exists"
    );
    let mut temp = tempfile::NamedTempFile::new_in(dir.path())?;
    items.write(temp.as_file_mut(), 1, job, true)?;
    temp.as_file().sync_all()?;
    let size = temp.as_file().metadata()?.len();
    let entries = entries(temp.path(), job)?;
    let scope_sha256 = entries_digest(&entries)?;
    let scope = Contents {
        schema_version: 1,
        scope_sha256: scope_sha256.clone(),
        total_bytes: entries.iter().map(|e| e.size).sum(),
        file_count: items.len(),
        entries,
    };
    let summary = Server::load(root)?;
    let prior: Value = storage::read_or_default(&root.child(crate::install::MANAGED)?)?;
    let runtime: Value =
        storage::read_or_default(&root.child(crate::install::RECORD)?).unwrap_or_default();
    let source_runtime = serde_json::from_value(prior["runtime"].clone())
        .ok()
        .or_else(|| serde_json::from_value(runtime["runtime"].clone()).ok());
    let metadata = Metadata {
        schema_version: 1,
        kind: KIND.into(),
        id: format!("restore-{token}"),
        name: name.clone(),
        sha256: archive_digest(temp.as_file_mut(), job)?,
        size,
        scope_sha256,
        scope,
        source_revision: summary.content_revision,
        source_runtime,
        operation_id: Uuid::new_v4().to_string(),
        created_at: now,
        pins: vec![],
    };
    metadata.validate(&name, size)?;
    let json = serde_json::to_vec(&metadata)?;
    ensure!(
        json.len() as u64 <= LIMIT,
        "Restore point metadata exceeds 64 MiB"
    );
    publish_pair(temp, &archive_path, &metadata_path, &json, job)?;
    Ok(read_info(root, &name)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_restore_point_invalidates_the_previous_review_even_at_the_same_size() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        Server::default().save(&root)?;
        let point = create(&root, Scope::Full, "pre-update", &Job::default())?;
        let (zip, json) = paths(&point.name)?;
        let zip = root.child(&zip)?;
        let json = root.child(&json)?;
        let mut data: Metadata = serde_json::from_slice(&fs::read(&json)?)?;
        // Keep length and timestamp constant. The ZIP and its digest never change.
        let write = |record: &Metadata| -> Result<()> {
            let mut bytes = serde_json::to_vec(record)?;
            bytes.resize(1 << 20, b' ');
            fs::write(&json, bytes)?;
            fs::File::options()
                .write(true)
                .open(&json)?
                .set_modified(std::time::SystemTime::UNIX_EPOCH)?;
            Ok(())
        };
        write(&data)?;
        let original = list(&root)?;
        assert_eq!(original.len(), 1);
        assert_eq!(list(&root)?, original);
        data.pins.push("in-use".into());
        write(&data)?;
        let pinned = list(&root)?;
        assert_eq!(pinned.len(), 1);
        assert!(delete_reviewed(&root, &pinned, &Job::default()).is_err());
        data.pins.clear();
        write(&data)?;
        assert!(delete_reviewed(&root, &pinned, &Job::default()).is_err());
        assert_eq!(list(&root)?, original);
        let pending = json.with_extension("pending.json");
        fs::write(&pending, b"{}")?;
        assert!(list(&root)?.is_empty());
        fs::remove_file(pending)?;
        let other = root.child("backups/restore-point-other.zip")?;
        fs::copy(&zip, &other)?;
        fs::copy(&json, other.with_extension("json"))?;
        assert_eq!(list(&root)?, original);
        data.scope.total_bytes += 1;
        write(&data)?;
        assert!(list(&root)?.is_empty());
        data.scope.total_bytes -= 1;
        write(&data)?;
        assert_eq!(list(&root)?, original);
        fs::File::options()
            .write(true)
            .open(&zip)?
            .set_len(point.size + 1)?;
        assert!(list(&root)?.is_empty());
        Ok(())
    }

    #[test]
    fn count_parent_directories_once_before_writing_a_restore_point() -> Result<()> {
        let job = Job::default();
        let leaf = "world/region/part.mca";
        let names = |n| std::iter::repeat_n(leaf, n);
        check_capacity(names(MAX_ENTRIES - 2), &job)?;
        assert!(check_capacity(names(MAX_ENTRIES - 1), &job).is_err());
        job.cancel();
        assert!(check_capacity(names(1), &job).is_err());
        Ok(())
    }
}
