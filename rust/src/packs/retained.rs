//! An interrupted server install can offer the original verified downloads.
//! Local imports are never moved or removed. A receipt is tied to a single
//! failed or cancelled job in this profile, independent of the object cache.
use super::{
    input::Bundle,
    operations::{Outcome, Ticket},
    remote,
    volumes::Part,
};
use crate::{
    job::Job,
    profile::Kind,
    storage::{self, Root},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::PathBuf};
use uuid::Uuid;

const FOLDER: &str = "cache/retained-packs";
const RECORD: &str = "receipt.json";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Archive {
    name: String,
    bytes: u64,
    sha256: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Download {
    id: Uuid,
    saved: DateTime<Utc>,
    files: Vec<Archive>,
}

pub(super) fn stage(profile: &Root) -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("pending-")
        .tempdir_in(profile.dir(FOLDER)?.path())?)
}
impl Download {
    fn folder(&self, profile: &Root) -> Result<Root> {
        Root::open(&profile.child(&format!("{FOLDER}/{}", self.id))?)
    }
    pub(crate) fn single(&self) -> bool {
        self.files.len() == 1
    }
    pub(crate) fn retain(
        profile: &Root,
        ticket: &Ticket,
        archive: &Bundle,
    ) -> Result<Option<Self>> {
        let Some(source) = &archive.download else {
            return Ok(None);
        };
        let base = profile.dir(FOLDER)?;
        let _lease = base.guard("archives.lock")?;
        ensure!(
            archive.side == Kind::Server && source.path().parent() == Some(base.path()),
            "Unexpected download folder"
        );
        let saved = Self {
            id: ticket.id,
            saved: Utc::now(),
            files: archive
                .parts
                .iter()
                .map(|p| Archive {
                    name: p.name.clone(),
                    bytes: p.size,
                    sha256: p.sha256.clone(),
                })
                .collect(),
        };
        saved.authorize(profile, ticket)?;
        let original = Root::open(source.path())?;
        saved.inspect(&original, None)?;
        let dest = base.child(&ticket.id.to_string())?;
        ensure!(!dest.try_exists()?, "Archive already retained");
        let tmp = tempfile::Builder::new()
            .prefix("receipt-")
            .tempdir_in(base.path())?;
        let dir = Root::open(tmp.path())?;
        storage::write_json(&dir.child(RECORD)?, &saved)?;
        fs::rename(original.path(), dir.child("archives")?)?;
        fs::rename(dir.path(), dest)?;
        Ok(Some(saved))
    }
    fn authorize(&self, profile: &Root, ticket: &Ticket) -> Result<()> {
        ticket.check(profile)?;
        ensure!(
            self.id == ticket.id
                && matches!(ticket.outcome, Outcome::Cancelled | Outcome::Failed)
                && !self.files.is_empty()
                && self.files.len() <= 1024,
            "This operation has no retained archive"
        );
        Ok(())
    }
    pub(crate) fn load(profile: &Root, ticket: &Ticket) -> Result<Option<Self>> {
        let path = profile.child(&format!("{FOLDER}/{}/{RECORD}", ticket.id))?;
        if !path.try_exists()? {
            return Ok(None);
        }
        let saved: Self = storage::read_json(&path)?;
        saved.authorize(profile, ticket)?;
        Ok(Some(saved))
    }
    fn inspect(&self, dir: &Root, verify: Option<&Job>) -> Result<()> {
        let mut names = BTreeSet::new();
        ensure!(
            fs::read_dir(dir.path())?.count() == self.files.len(),
            "The download folder changed"
        );
        for part in &self.files {
            let name = storage::simple_name(&part.name)?;
            ensure!(
                remote::accepted(name) && names.insert(name.to_lowercase()),
                "Invalid archive name"
            );
            let path = dir.child(name)?;
            ensure!(
                path.is_file() && part.bytes == path.metadata()?.len(),
                "The archive size changed"
            );
            if let Some(job) = verify {
                let (checked, _file) = Part::read(&path, job)?;
                ensure!(
                    checked.sha256 == part.sha256,
                    "The retained download changed"
                );
            }
        }
        Ok(())
    }
    fn checked(&self, profile: &Root, ticket: &Ticket, job: &Job) -> Result<Root> {
        job.check()?;
        ensure!(
            Self::load(profile, ticket)?.as_ref() == Some(self),
            "The retained download changed"
        );
        let folder = self.folder(profile)?;
        let files = Root::open(&folder.child("archives")?)?;
        self.inspect(&files, Some(job))?;
        job.check()?;
        Ok(files)
    }
    pub(crate) fn open(&self, profile: &Root, ticket: &Ticket, job: &Job) -> Result<PathBuf> {
        let _lease = profile.dir(FOLDER)?.guard("archives.lock")?;
        Ok(self.checked(profile, ticket, job)?.path().to_owned())
    }
    pub(crate) fn remove(&self, profile: &Root, ticket: &Ticket, job: &Job) -> Result<()> {
        ensure!(self.single(), "Keep all volumes of the archive together");
        self.purge(profile, ticket, job, true)
    }
    fn purge(&self, profile: &Root, ticket: &Ticket, job: &Job, manual: bool) -> Result<()> {
        let _lease = profile.dir(FOLDER)?.guard("archives.lock")?;
        let files = self.checked(profile, ticket, job)?;
        let folder = self.folder(profile)?;
        if manual {
            job.begin_commit()?;
        }
        for entry in &self.files {
            fs::remove_file(files.child(&entry.name)?)?;
        }
        fs::remove_dir(files.path())?;
        fs::remove_file(folder.child(RECORD)?)?;
        fs::remove_dir(folder.path())?;
        Ok(())
    }
}

pub(crate) fn expire(profile: &Root, now: DateTime<Utc>, job: &Job) -> Result<()> {
    let dir = profile.child(FOLDER)?;
    if !dir.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        job.check()?;
        let Some(id) = entry?
            .file_name()
            .to_str()
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            continue;
        };
        let Ok(ticket) = Ticket::read(profile, id) else {
            continue;
        };
        if let Ok(Some(saved)) = Download::load(profile, &ticket)
            && now.signed_duration_since(saved.saved) >= chrono::Duration::days(7)
        {
            // Altered or unrecognized files stay in place for manual review.
            let _ = saved.purge(profile, &ticket, job, false);
        }
    }
    Ok(())
}
#[cfg(test)]
pub(crate) mod tests;
