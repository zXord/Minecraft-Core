//! Both desktop implementations can read the same immutable history. The
//! native sidecar adds display names and local ZIP links without changing
//! the original file format or making old archives privileged input.
use super::*;
use crate::{profile::Server, storage};
use std::{cmp::Reverse, fs};

pub(crate) const AUDIT_DIRECTORY: &str = ".minecraft-core-state/history";
const MAX_SAFE: u64 = 9_007_199_254_740_991;
const KINDS: [(&str, &str); 9] = [
    ("Install", "install"),
    ("Update", "upgrade"),
    ("Downgrade", "downgrade"),
    ("Switch", "switch"),
    ("Repair", "repair"),
    ("Detach", "detach"),
    ("Uninstall", "uninstall"),
    ("Rollback", "rollback"),
    ("Import files only", "import-files-only"),
];

fn records(root: &Root) -> Result<Vec<Value>> {
    let dir = root.child(AUDIT_DIRECTORY)?;
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut rows = vec![];
    let mut seen = HashSet::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Unreadable history path"))?;
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        identifier(id)?;
        let path = root.child(&format!("{AUDIT_DIRECTORY}/{name}"))?;
        let row: Value = serde_json::from_slice(&storage::bytes(&path, 64 << 10)?)?;
        let sequence = row["sequence"]
            .as_u64()
            .context("Missing history sequence")?;
        ensure!(
            row["schemaVersion"] == 1
                && row["operationId"] == id
                && (1..=MAX_SAFE).contains(&sequence)
                && seen.insert(sequence)
                && KINDS.iter().any(|(_, kind)| row["kind"] == *kind)
                && matches!(
                    row["outcome"].as_str(),
                    Some("completed" | "rolled-back" | "failed" | "recovery-required")
                )
                && ["sourceRevision", "targetRevision"]
                    .iter()
                    .all(|key| row[*key].as_u64().is_some_and(|n| n <= MAX_SAFE))
                && row["timestamp"]
                    .as_str()
                    .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_ok()),
            "Invalid modpack history record {name}"
        );
        rows.push(row);
    }
    rows.sort_by_key(|item| Reverse(item["sequence"].as_u64()));
    Ok(rows)
}

fn local(root: &Root) -> Result<Vec<Value>> {
    let items: Vec<Value> = read_or_default(&root.child(HISTORY)?)?;
    ensure!(
        items.iter().all(|v| v["action"].is_string()),
        "Invalid operation history"
    );
    Ok(items)
}

pub fn history(root: &Root) -> Result<Vec<Value>> {
    let mut rows = records(root)?;
    let annotations = local(root)?;
    let mut mapped = BTreeMap::new();
    for item in &annotations {
        if let Some(id) = item["operationId"].as_str() {
            mapped.insert(id, item);
        }
    }
    for row in &mut rows {
        let original = row["operationId"].as_str().and_then(|id| mapped.get(id));
        let action = KINDS
            .iter()
            .find(|(_, key)| row["kind"] == *key)
            .context("Unknown operation kind")?
            .0;
        row["action"] = action.into();
        row["at"] = row["timestamp"].clone();
        if let Some(item) = original {
            for key in ["title", "version", "restorePoint", "safetyPoint"] {
                row[key] = item[key].clone();
            }
        }
    }
    // Pre-migration Rust previews have no immutable record or operation ID.
    rows.extend(
        annotations
            .into_iter()
            .filter(|v| v.get("operationId").is_none()),
    );
    Ok(rows)
}

pub(in crate::packs) struct Audit<'a> {
    pub action: &'a str,
    pub title: &'a str,
    pub version: &'a str,
    pub point: Option<&'a str>,
    pub safety: Option<&'a str>,
    pub revision: u64,
    pub runtime: Option<&'a Runtime>,
}

impl Audit<'_> {
    pub(in crate::packs) fn append(self, batch: &mut Batch, root: &Root) -> Result<()> {
        let mut items = local(root)?;
        let sequence = records(root)?
            .first()
            .and_then(|v| v["sequence"].as_u64())
            .unwrap_or(0)
            + 1;
        let source = Server::load(root)?.content_revision;
        ensure!(
            sequence <= MAX_SAFE && source <= MAX_SAFE && self.revision <= MAX_SAFE,
            "Modpack revision overflow"
        );
        let archive = self
            .safety
            .map(|name| crate::backup::lifecycle::metadata(root, name))
            .transpose()?
            .flatten();
        let id = archive.as_ref().map_or_else(
            || Uuid::new_v4().to_string(),
            |item| item.operation_id().to_owned(),
        );
        let timestamp = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let kind = KINDS
            .iter()
            .find(|(name, _)| *name == self.action)
            .context("Unknown operation")?
            .1;
        let mut event = json!({"schemaVersion":1,"operationId":id,"sequence":sequence,"kind":kind,"outcome":"completed",
            "timestamp":timestamp,"sourceRevision":source,"targetRevision":self.revision});
        let state: Value = read_or_default(&root.child(install::MANAGED)?)?;
        if let Ok(rt) = serde_json::from_value::<Runtime>(state["runtime"].clone()) {
            event["sourceRuntime"] = json!(rt);
        }
        if let Some(rt) = self.runtime {
            event["targetRuntime"] = json!(rt);
        }
        if let Some(archive) = archive {
            archive.attach(&mut event)?;
        }
        let name = format!("{AUDIT_DIRECTORY}/{id}.json");
        ensure!(
            !root.child(&name)?.try_exists()?,
            "The operation ID already exists"
        );
        batch.json(&name, &event)?;
        items.insert(
            0,
            json!({"operationId":id,"action":self.action,"at":timestamp,"title":self.title,
            "version":self.version,"restorePoint":self.point,"safetyPoint":self.safety}),
        );
        items.truncate(250);
        batch.json(HISTORY, &items)
    }
}
