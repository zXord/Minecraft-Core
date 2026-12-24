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
#[derive(Clone, Default, Debug)]
pub struct Progress {
    pub(crate) pack_step: Option<PackStep>,
    pub label: String,
    pub completed: u64,
    pub total: u64,
}
impl Progress {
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
    cancelled: CancellationToken,
    progress: Arc<Mutex<Progress>>,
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
    pub fn report(&self, label: impl Into<String>, completed: u64, total: u64) {
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        let label = label.into();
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
            pack_step: p.pack_step,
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
