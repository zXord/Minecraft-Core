//! The pack manager's restore points are full, immutable snapshots. A
//! completed operation identifies exactly one archive and its byte digest.
//! Regular world backups and legacy full backups use a separate contract.
use super::*;
use crate::{profile::Server, runtime::Runtime, storage};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::PathBuf};
use uuid::Uuid;

pub(super) const KIND: &str = "minecraft-core-lifecycle-restore-point";
const LIMIT: u64 = 8 << 20;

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
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(entries)?)))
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
                && self.scope.entries.len() <= 200_000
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
    pub(super) fn summary(&self) -> Value {
        json!({"createdAt":self.created_at,"sha256":self.sha256,"kind":self.kind})
    }
    pub(super) fn pinned(&self) -> bool {
        !self.pins.is_empty()
    }
    pub(super) fn verify_history(&self, root: &Root) -> Result<()> {
        let records = crate::packs::state::history(root)?;
        self.link(&records)?;
        Ok(())
    }
    fn link(&self, records: &[Value]) -> Result<usize> {
        let mut rows = records
            .iter()
            .enumerate()
            .filter(|(_, v)| v["restorePointId"] == self.id);
        let (i, row) = rows
            .next()
            .context("This restore point has no linked operation")?;
        ensure!(
            rows.next().is_none()
                && row["outcome"] == "completed"
                && row["operationId"] == self.operation_id
                && row["restorePointSha256"] == self.sha256
                && row["sourceRevision"] == self.source_revision
                && row["sourceRuntime"] == json!(self.source_runtime)
                && row.get("restorePointTotalBytes").is_none_or(|v| v
                    .as_str()
                    .is_some_and(|text| text == self.scope.total_bytes.to_string())),
            "The recorded operation does not match its restore point"
        );
        Ok(i)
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
        if name.starts_with("restore-point-") {
            let Ok(Some(point)) = metadata(root, name) else {
                continue;
            };
            let Ok(i) = point.link(history) else {
                continue;
            };
            history[i]["safetyPoint"] = name.into();
            items.push(read_info(root, name)?.0);
        } else if let Ok((backup, data)) = read_info(root, name)
            && backup.scope == Scope::Full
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
    let pending = format!(
        "{}.pending.json",
        meta.strip_suffix(".json")
            .context("Missing metadata path")?
    );
    ensure!(
        !root.child(&pending)?.try_exists()?,
        "There is an unfinished restore point"
    );
    let data: Metadata = serde_json::from_slice(&storage::bytes(&root.child(&meta)?, LIMIT)?)?;
    data.validate(name, root.child(&zip)?.metadata()?.len())?;
    Ok(Some(data))
}

pub(super) fn publish(root: &Root, job: &Job, items: &[(String, PathBuf)]) -> Result<Backup> {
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
    archive::write_zip(temp.as_file_mut(), items, 1, job, true)?;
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
        sha256: sha256(temp.path())?,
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
        "Restore point metadata exceeds 8 MiB"
    );
    job.check()?;
    temp.persist_noclobber(&archive_path)?;
    storage::write_bytes(&metadata_path, &json)?;
    Ok(read_info(root, &name)?.0)
}
