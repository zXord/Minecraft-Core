//! Serialize only requests for the same cache entry. A second destination
//! can use the first worker's verified download, even across independent jobs.
use crate::job::Job;
use anyhow::Result;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Condvar, LazyLock, Mutex},
    time::Duration,
};

static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);
static RELEASED: Condvar = Condvar::new();

pub(super) struct Slot<'a>(&'a Path);

impl<'a> Slot<'a> {
    pub(super) fn acquire(path: &'a Path, job: &Job) -> Result<Self> {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        while active.contains(path) {
            job.check()?;
            // A cancelled waiter must not wait for another job's HTTP timeout.
            active = RELEASED
                .wait_timeout(active, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        job.check()?;
        active.insert(path.to_owned());
        Ok(Self(path))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        active.remove(self.0);
        RELEASED.notify_all();
    }
}
