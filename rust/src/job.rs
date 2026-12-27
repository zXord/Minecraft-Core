//! A job may be observed or cancelled from the UI without blocking its thread.
pub(crate) mod downloads;
pub(crate) mod files;
mod meter;
use anyhow::{Result, ensure};
pub(crate) use meter::ResponseProgress;
pub use meter::Traffic;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

/// Phase of a pack inspection or review. Counts are local to the phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackStep {
    Asset,
    Workspace,
    Verify,
    Archive,
    Safety,
    Classify,
    Destination,
    Assemble,
    Downloads,
    Hash,
    Scan,
    Restore,
    Changes,
    Capacity,
}
/// Discovery has no denominator. Writing, extraction and contents checks
/// count uncompressed bytes. Copy and checksum count bytes in the ZIP.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackupStep {
    Scan,
    Write { files: usize, count: usize },
    Seal,
    Contents,
    Extract,
    Export,
    Verify,
    Ready,
}

#[derive(Clone, Default, Debug)]
pub struct Progress {
    pub(crate) world_upgrade: bool,
    pub(crate) pack_step: Option<PackStep>,
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub(crate) backup: Option<BackupStep>,
    pub(crate) catalog: bool,
    pub label: String,
    pub completed: u64,
    pub total: u64,
}
impl Progress {
    pub(crate) fn percent(&self) -> Option<u64> {
        self.completed
            .saturating_mul(100)
            .checked_div(self.total)
            .map(|n| n.min(100))
    }
    /// Progress through distinct catalog projects, once the total is known.
    pub fn catalog_percent(&self) -> Option<u64> {
        if self.catalog { self.percent() } else { None }
    }
    pub fn fraction(&self) -> f32 {
        (self.completed as f32 / self.total.max(1) as f32).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Commit {
    #[default]
    Pending,
    Started,
    Restored,
}

#[derive(Clone, Default)]
pub struct Job {
    downloads: Option<downloads::Tracker>,
    meter: Option<Arc<Mutex<meter::Meter>>>,
    counted_download: bool,
    cancelled: CancellationToken,
    progress: Arc<Mutex<Progress>>,
    catalog_range: Option<(u64, u64)>,
    committing: Arc<Mutex<Commit>>,
}
impl Job {
    /// Serialize cancellation from the operation screen with entry into
    /// publication. Shutdown can still force rollback via cancel().
    pub fn request_cancel(&self) -> bool {
        let started = self.committing.lock().unwrap_or_else(|e| e.into_inner());
        if *started != Commit::Pending {
            return false;
        }
        self.cancel();
        true
    }
    pub fn committing(&self) -> bool {
        *self.committing.lock().unwrap_or_else(|e| e.into_inner()) != Commit::Pending
    }
    pub(crate) fn mark_restored(&self) {
        *self.committing.lock().unwrap_or_else(|e| e.into_inner()) = Commit::Restored;
    }
    pub fn restored(&self) -> bool {
        *self.committing.lock().unwrap_or_else(|e| e.into_inner()) == Commit::Restored
    }
    pub(crate) fn begin_commit(&self) -> Result<()> {
        let mut started = self.committing.lock().unwrap_or_else(|e| e.into_inner());
        self.check()?;
        *started = Commit::Started;
        Ok(())
    }
    /// Job clones refer to the same worker. A late result must never retire
    /// another worker, even if both were started from the same view.
    #[cfg(feature = "desktop")]
    pub(crate) fn same_operation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.progress, &other.progress)
    }

    pub fn cancel(&self) {
        self.cancelled.cancel();
    }
    pub(crate) async fn cancelled(&self) {
        self.cancelled.cancelled().await
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled.is_cancelled(), "Operation cancelled");
        Ok(())
    }
    pub(crate) fn pack_step(&self, step: PackStep) {
        let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        *progress = Progress {
            pack_step: Some(step),
            ..Default::default()
        };
    }
    #[cfg(windows)]
    pub(crate) fn world_upgrade(&self, active: bool) {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .world_upgrade = active;
    }
    pub fn report(&self, label: impl Into<String>, completed: u64, total: u64) {
        self.set_progress(label.into(), completed, total, false, None);
    }
    pub(crate) fn backup_step(&self, step: BackupStep, done: u64, total: u64) {
        let label = match step {
            BackupStep::Scan => "Scanning files",
            BackupStep::Write { .. } => "Creating restore point",
            BackupStep::Seal => "Finishing archive",
            BackupStep::Contents => "Checking backup files",
            BackupStep::Extract => "Extracting backup",
            BackupStep::Export => "Copying backup",
            BackupStep::Verify => "Checking backup",
            BackupStep::Ready => "Backup complete",
        };
        self.set_progress(label.into(), done, total, false, Some(step));
    }
    /// Share the cancellation token and meter while counting distinct projects
    /// across multiple libraries. Reading local files is a separate phase.
    #[cfg(feature = "desktop")]
    pub(crate) fn catalog_range(&self, offset: u64, total: u64) -> Self {
        Self {
            catalog_range: Some((offset, total)),
            ..self.clone()
        }
    }
    pub(crate) fn catalog_step(&self, label: String, done: u64, count: u64) {
        let (offset, total) = self.catalog_range.unwrap_or((0, count));
        self.set_progress(
            label,
            offset.saturating_add(done).min(total),
            total,
            true,
            None,
        );
    }
    fn set_progress(
        &self,
        label: String,
        completed: u64,
        total: u64,
        catalog: bool,
        backup: Option<BackupStep>,
    ) {
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        if label != p.label
            && let Some(meter) = &self.meter
        {
            let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
            if state.labels.len() >= 128 {
                state.labels.pop_front();
            }
            state.labels.push_back(label.clone());
        }
        *p = Progress {
            world_upgrade: p.world_upgrade,
            pack_step: p.pack_step,
            backup,
            catalog,
            label,
            completed,
            total,
        };
    }
    pub fn progress(&self) -> Progress {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}
