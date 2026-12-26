//! Reopening Backups or Content must not rebuild a six-figure inventory
//! for every restore point. Keep only the fields used by the list and
//! history. An actual restore always loads and verifies the full inventory.
use super::*;
use std::{collections::VecDeque, sync::Mutex};

#[derive(Clone)]
pub(in crate::backup) struct History {
    id: String,
    operation_id: String,
    sha256: String,
    source_revision: u64,
    source_runtime: Option<Runtime>,
    total_bytes: u64,
}

impl From<&Metadata> for History {
    fn from(data: &Metadata) -> Self {
        Self {
            id: data.id.clone(),
            operation_id: data.operation_id.clone(),
            sha256: data.sha256.clone(),
            source_revision: data.source_revision,
            source_runtime: data.source_runtime.clone(),
            total_bytes: data.scope.total_bytes,
        }
    }
}

impl History {
    pub(in crate::backup) fn verify_history(&self, root: &Root) -> Result<()> {
        self.link(&crate::packs::state::history(root)?)?;
        Ok(())
    }

    pub(super) fn link(&self, records: &[Value]) -> Result<usize> {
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
                    .is_some_and(|text| text == self.total_bytes.to_string())),
            "The recorded operation does not match its restore point"
        );
        Ok(i)
    }
}

#[derive(Clone)]
pub(in crate::backup) struct Summary {
    name: String,
    size: u64,
    created_at: String,
    manifest: [u8; 32],
    pub(in crate::backup) pinned: bool,
    pub(in crate::backup) history: History,
}

impl Summary {
    pub(in crate::backup) fn read(
        root: &Root,
        name: &str,
        meta: &str,
        size: u64,
    ) -> Result<Option<Self>> {
        if !name.starts_with("restore-point-") {
            return Ok(None);
        }
        // Always reopen both files and check the pending marker. A timestamp
        // or file ID alone cannot detect edits to the pin list or history.
        static RECENT: Mutex<VecDeque<Summary>> = Mutex::new(VecDeque::new());
        let bytes = read_manifest(root, meta)?;
        let manifest: [u8; 32] = Sha256::digest(&bytes).into();
        let large = bytes.len() >= 64 << 10;
        if large
            && let Some(summary) = RECENT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|s| s.manifest == manifest && s.name == name && s.size == size)
                .cloned()
        {
            return Ok(Some(summary));
        }
        let data = parse_manifest(&bytes, name, size)?;
        let summary = Self {
            history: History::from(&data),
            name: data.name,
            size: data.size,
            created_at: data.created_at,
            manifest,
            pinned: !data.pins.is_empty(),
        };
        // Validation bounds every other retained string. Never keep the raw
        // bytes, individual pins or per-file entries alive between visits.
        if large && summary.created_at.len() <= 128 {
            let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
            recent.push_front(summary.clone());
            recent.truncate(32);
        }
        Ok(Some(summary))
    }

    pub(in crate::backup) fn revision_fields(&self) -> Value {
        json!({
            "createdAt":self.created_at,
            "sha256":self.history.sha256,
            "kind":KIND,
            "manifestSha256":hex::encode(self.manifest)
        })
    }
}
