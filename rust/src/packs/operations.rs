//! Keep setup identities independently of sidebar registration. The destination
//! receipt and the reviewed files commit in the same transaction. A tracker on
//! its own is never proof that a destination was published.
use crate::{
    install::MANAGED,
    profile::{Instance, Kind},
    storage::{self, Root},
    transaction::{self, Batch},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};
use uuid::Uuid;

const FOLDER: &str = "rust-pack-jobs";
const RECEIPT: &str = ".minecraft-core-state/rust-setup-receipt.json";

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Purpose {
    Setup,
    Import,
    Change,
    Files,
    Restore,
    Verify,
}

impl Purpose {
    pub fn new_server(self) -> bool {
        matches!(self, Self::Setup | Self::Import)
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Pending,
    Completed,
    Cancelled,
    Failed,
    RolledBack,
    Recovery,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ticket {
    version: u8,
    pub id: Uuid,
    pub purpose: Purpose,
    pub started: DateTime<Utc>,
    pub outcome: Outcome,
    pub name: String,
    pub server_id: String,
    pub path: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    id: Uuid,
    server_id: String,
    metadata_sha256: String,
}

impl Ticket {
    pub fn begin(profile: &Root, item: &Instance, purpose: Purpose) -> Result<Self> {
        ensure!(
            item.kind == Kind::Server && item.root()?.path() == item.path,
            "The selected server moved"
        );
        let record = Self {
            version: 1,
            id: Uuid::new_v4(),
            purpose,
            started: Utc::now(),
            outcome: Outcome::Pending,
            name: item.name.clone(),
            server_id: item.id.clone(),
            path: item.path.clone(),
        };
        record.validate()?;
        let folder = profile.dir(FOLDER)?;
        let _lease = folder.guard("jobs.lock")?;
        let path = folder.child(&record.file_name())?;
        ensure!(!path.try_exists()?, "Operation identity already exists");
        storage::write_json(&path, &record)?;
        Ok(record)
    }
    fn file_name(&self) -> String {
        format!("{}.json", self.id)
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.path.is_absolute()
                && self.path.parent().is_some()
                && !self.name.trim().is_empty()
                && self.name.chars().count() <= 128
                && !self.name.chars().any(char::is_control)
                && !self.server_id.is_empty()
                && self.server_id.len() <= 256
                && !self.server_id.chars().any(char::is_control),
            "Invalid operation record"
        );
        if self.purpose.new_server() {
            ensure!(
                self.server_id
                    .strip_prefix("server-")
                    .is_some_and(|s| Uuid::parse_str(s).is_ok()),
                "Invalid setup identity"
            );
        }
        Ok(())
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn read(profile: &Root, id: Uuid) -> Result<Self> {
        let record: Self = storage::read_json(&profile.child(&format!("{FOLDER}/{id}.json"))?)?;
        ensure!(record.id == id, "This operation changed");
        record.validate()?;
        Ok(record)
    }
    pub fn check(&self, profile: &Root) -> Result<()> {
        let current: Self =
            storage::read_json(&profile.child(&format!("{FOLDER}/{}", self.file_name()))?)?;
        ensure!(
            self == &current,
            "This setup changed. Refresh previous setups."
        );
        self.validate()
    }
    pub fn finish(&self, profile: &Root, outcome: Outcome) -> Result<Self> {
        ensure!(
            self.outcome == Outcome::Pending && outcome != Outcome::Pending,
            "Already settled"
        );
        let folder = profile.dir(FOLDER)?;
        let _lease = folder.guard("jobs.lock")?;
        self.check(profile)?;
        let settled = Self {
            outcome,
            ..self.clone()
        };
        storage::write_json(&folder.child(&self.file_name())?, &settled)?;
        Ok(settled)
    }
    pub(crate) fn receipt(&self, root: &Root, batch: &mut Batch) -> Result<()> {
        ensure!(
            self.outcome == Outcome::Pending
                && self.purpose.new_server()
                && root.path() == self.path,
            "Setup and destination differ"
        );
        let metadata_sha256 = batch
            .staged_digest(MANAGED)
            .context("Missing reviewed server metadata")?
            .to_owned();
        batch.json(
            RECEIPT,
            &Receipt {
                id: self.id,
                server_id: self.server_id.clone(),
                metadata_sha256,
            },
        )
    }
    /// Called on explicit selection only. Never trust a path alone, a metadata
    /// file from a different setup, or the staged half of an interrupted swap.
    pub fn recover_target(&self, profile: &Root) -> Result<Instance> {
        self.check(profile)?;
        ensure!(
            self.purpose.new_server()
                && matches!(
                    self.outcome,
                    Outcome::Pending | Outcome::Completed | Outcome::Recovery
                ),
            "This operation cannot add a server"
        );
        let item = self.target()?;
        let root = item.root()?;
        transaction::ensure_ready(&root)?;
        let receipt: Receipt = storage::read_json(&root.child(RECEIPT)?)?;
        ensure!(
            receipt.id == self.id
                && receipt.server_id == self.server_id
                && receipt.metadata_sha256 == storage::sha256(&root.child(MANAGED)?)?,
            "The destination no longer matches this setup"
        );
        Ok(item)
    }
    pub fn target(&self) -> Result<Instance> {
        self.validate()?;
        let mut item = Instance::new(Kind::Server, &self.name, &self.path)?;
        ensure!(item.path == self.path, "Server folder moved");
        item.id = self.server_id.clone();
        Ok(item)
    }
}

/// A cheap hint when entering server setup. Defer reading individual jobs
/// and checking their destinations until the user opens the history.
#[cfg(feature = "desktop")]
pub(crate) fn has_history(profile: &Root) -> bool {
    profile
        .child(FOLDER)
        .and_then(|p| Ok(p.try_exists()?))
        .unwrap_or(true)
}

/// Read only records owned by the preview profile. Discovery never probes
/// external destinations. Only explicit selection can do that.
pub fn previous(profile: &Root) -> Result<Vec<Ticket>> {
    let mut records = Vec::new();
    if !profile.child(FOLDER)?.try_exists()? {
        return Ok(records);
    }
    let folder = profile.dir(FOLDER)?;
    for file in fs::read_dir(folder.path())? {
        let name = file?.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name
            .strip_suffix(".json")
            .is_some_and(|s| Uuid::parse_str(s).is_ok())
        {
            continue;
        }
        let record: Ticket = storage::read_json(&folder.child(name)?)?;
        record.validate()?;
        ensure!(name == record.file_name(), "Operation identity changed");
        if record.purpose.new_server() {
            records.push(record);
        }
    }
    records.sort_by_key(|r| std::cmp::Reverse((r.started, r.id)));
    Ok(records)
}
#[cfg(test)]
mod tests;
