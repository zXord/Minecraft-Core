//! A content transfer can contain related mods, dependencies and manifests.
//! Reordering affects only work that hasn't started yet. Success is published
//! by the owner after the entire file transaction has been committed.
use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Server,
    Provider(&'static str),
    Cache,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Queued,
    Downloading,
    Verifying,
    Staged,
    Failed,
    #[cfg(any(feature = "desktop", test))]
    Completed,
    #[cfg(any(feature = "desktop", test))]
    Cancelled,
}

#[derive(Clone)]
pub(crate) struct Entry {
    #[cfg(any(feature = "desktop", test))]
    pub name: Arc<str>,
    pub origin: Origin,
    pub stage: Stage,
    pub bytes: u64,
    pub(super) writing: bool,
    #[cfg(any(feature = "desktop", test))]
    pub size: Option<u64>,
    pub speed: u64,
    pub attempt: u8,
    #[cfg(any(feature = "desktop", test))]
    pub position: usize,
    sampled_at: Instant,
    last_progress: Instant,
    measured: u64,
}

impl Entry {
    fn new(name: &str, origin: Origin, size: Option<u64>, position: usize) -> Self {
        #[cfg(not(any(feature = "desktop", test)))]
        let _ = (name, size, position);
        let now = Instant::now();
        Self {
            #[cfg(any(feature = "desktop", test))]
            name: name.into(),
            #[cfg(any(feature = "desktop", test))]
            size,
            #[cfg(any(feature = "desktop", test))]
            position,
            origin,
            stage: Stage::Queued,
            bytes: 0,
            writing: false,
            attempt: 1,
            speed: 0,
            sampled_at: now,
            last_progress: now,
            measured: 0,
        }
    }
    fn start(&mut self, attempt: u8) {
        self.attempt = attempt;
        self.stage = Stage::Downloading;
        self.sampled_at = Instant::now();
        self.last_progress = self.sampled_at;
        self.measured = 0;
        self.bytes = 0;
        self.writing = false;
        self.speed = 0;
    }
    fn received(&mut self, n: usize) {
        if self.stage != Stage::Downloading || n == 0 {
            return;
        }
        self.bytes = self.bytes.saturating_add(n as u64);
        self.last_progress = Instant::now();
        let elapsed = self.last_progress - self.sampled_at;
        if elapsed >= Duration::from_millis(350) {
            self.speed = if elapsed >= meter::SILENCE {
                0
            } else {
                ((self.bytes - self.measured) as f64 / elapsed.as_secs_f64()) as u64
            };
            self.sampled_at = self.last_progress;
            self.measured = self.bytes;
        }
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn slow_action(&self) -> Option<&'static str> {
        if self.stage != Stage::Downloading || self.last_progress.elapsed() < meter::SILENCE {
            return None;
        }
        Some(if self.writing {
            "Saving file…"
        } else if self.origin == Origin::Cache {
            "Checking local copy"
        } else if self.size.is_some_and(|size| self.bytes >= size) {
            "Finishing file…"
        } else {
            "Waiting for data…"
        })
    }
    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn sample_write(&mut self) {
        self.writing = true;
    }
}

#[derive(Default)]
struct Queue {
    rows: Vec<Entry>,
    // A runtime and its pack can prepare at the same time. Each order
    // claims indices only within its own group in the shared drawer.
    pending: BTreeMap<usize, VecDeque<usize>>,
}
#[cfg(feature = "desktop")]
#[derive(Default)]
pub(crate) struct Summary {
    pub failure: Option<Origin>,
    pub common: Option<Origin>,
    pub remaining: usize,
    pub done: usize,
    pub reused: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Tracker {
    data: Arc<Mutex<Queue>>,
    active: Option<usize>,
}
impl Tracker {
    #[cfg(feature = "desktop")]
    pub fn is_empty(&self) -> bool {
        self.lock().rows.is_empty()
    }
    /// The collapsed strip only needs counters and source labels. Do not
    /// copy filenames, calculate queue positions or hold the lock to paint.
    #[cfg(feature = "desktop")]
    pub fn summary(&self) -> Summary {
        let state = self.lock();
        let mut summary = Summary {
            common: state.rows.first().map(|v| v.origin),
            ..Summary::default()
        };
        for item in &state.rows {
            if summary.common != Some(item.origin) {
                summary.common = None;
            }
            match item.stage {
                Stage::Queued | Stage::Downloading | Stage::Verifying => summary.remaining += 1,
                Stage::Completed => {
                    summary.done += 1;
                    summary.reused |= item.origin == Origin::Cache;
                }
                Stage::Failed if summary.failure.is_none() => summary.failure = Some(item.origin),
                _ => {}
            }
        }
        summary
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn sample(&self, edit: impl FnOnce(&mut [Entry])) {
        edit(&mut self.lock().rows);
    }
    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn sample_progress_age(&self, age: Duration) {
        let now = Instant::now() - age;
        for row in &mut self.lock().rows {
            if row.stage == Stage::Downloading {
                row.last_progress = now;
            }
        }
    }
    pub(super) fn current(&self, f: impl FnOnce(&mut Entry)) {
        if let Some(index) = self.active {
            let mut queue = self.lock();
            if let Some(item) = queue.rows.get_mut(index) {
                f(item);
            }
        }
    }
    #[cfg(any(feature = "desktop", test))]
    pub fn entries(&self) -> Vec<Entry> {
        let state = self.lock();
        let mut entries = state.rows.clone();
        for group in state.pending.values() {
            for (rank, i) in group.iter().enumerate() {
                entries[*i].position = rank + 1;
            }
        }
        drop(state);
        for row in &mut entries {
            if row.speed > 0 && row.last_progress.elapsed() >= meter::SILENCE {
                row.speed = 0;
            }
        }
        entries
    }
    #[cfg(any(feature = "desktop", test))]
    pub fn prioritize(&self, index: usize) {
        let mut state = self.lock();
        if let Some((_, pending)) = state.pending.range_mut(..=index).next_back()
            && let Some(at) = pending.iter().position(|i| *i == index)
        {
            pending.remove(at);
            pending.push_front(index);
        }
    }
    #[cfg(any(feature = "desktop", test))]
    pub fn finish(&self, ok: bool, cancelled: bool) {
        let mut state = self.lock();
        state.pending.clear();
        let problem = state
            .rows
            .iter()
            .position(|r| r.stage == Stage::Failed)
            .or_else(|| {
                state
                    .rows
                    .iter()
                    .position(|r| matches!(r.stage, Stage::Downloading | Stage::Verifying))
            })
            .unwrap_or(0);
        for (i, row) in state.rows.iter_mut().enumerate() {
            row.stage = if ok {
                Stage::Completed
            } else if cancelled {
                Stage::Cancelled
            } else if i == problem {
                Stage::Failed
            } else if row.stage == Stage::Staged {
                Stage::Staged
            } else {
                Stage::Cancelled
            };
        }
    }
}
pub(crate) struct Order {
    job: Job,
    offset: usize,
    count: usize,
    next: AtomicUsize,
    batch: Option<meter::Batch>,
}
impl Order {
    /// A failed transfer cancels its in-flight siblings without marking the
    /// parent's job as user-cancelled. Return results in the original order
    /// even when the player moves a waiting file to the front.
    pub fn run<'a, T: Send + Sync>(
        self,
        workers: usize,
        name: impl Fn(usize) -> &'a str + Sync,
        fetch: impl Fn(usize, &Job) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        use anyhow::Context;
        use std::{sync::OnceLock, thread};
        self.job.check()?;
        let slots: Vec<_> = (0..self.count).map(|_| OnceLock::new()).collect();
        let stop = self.job.cancelled.child_token();
        let error = OnceLock::new();
        let completed = Mutex::new(0u64);
        if self.count > 1 {
            self.job.report("Downloading files", 0, self.count as u64);
        }
        thread::scope(|scope| -> Result<()> {
            let mut handles = Vec::new();
            for _ in 0..workers.max(1).min(self.count) {
                let result = thread::Builder::new().spawn_scoped(scope, || {
                    while !stop.is_cancelled() {
                        let Some((i, mut worker)) = self.claim() else {
                            break;
                        };
                        worker.cancelled = stop.clone();
                        match fetch(i, &worker) {
                            Ok(value) => {
                                if slots[i].set(value).is_err() {
                                    let _ = error.set(anyhow::anyhow!("Repeated download result"));
                                    stop.cancel();
                                    break;
                                }
                                worker.stage_file(Stage::Staged);
                                let mut n = completed.lock().unwrap_or_else(|e| e.into_inner());
                                *n += 1;
                                self.job.report(
                                    format!("Downloading {}", name(i)),
                                    *n,
                                    self.count as u64,
                                );
                            }
                            Err(e) => {
                                if error.set(e).is_ok() {
                                    worker.stage_file(Stage::Failed);
                                    stop.cancel();
                                }
                                break;
                            }
                        }
                    }
                });
                match result {
                    Ok(handle) => handles.push(handle),
                    Err(e) => {
                        let _ = error.set(e.into());
                        stop.cancel();
                        break;
                    }
                }
            }
            for handle in handles {
                if handle.join().is_err() {
                    let _ = error.set(anyhow::anyhow!("Download worker stopped"));
                    stop.cancel();
                }
            }
            Ok(())
        })?;
        if let Some(cause) = error.into_inner() {
            return Err(cause);
        }
        self.job.check()?;
        slots
            .into_iter()
            .map(|v| v.into_inner().context("Incomplete download queue"))
            .collect()
    }

    pub fn claim(&self) -> Option<(usize, Job)> {
        let mut job = self.job.clone();
        // A parallel single-file request uses byte progress. It must not
        // advance the file counter of another order sharing the meter.
        job.counted_download = self.batch.is_some();
        let i = if let Some(tracker) = &mut job.downloads {
            let index = {
                let mut state = tracker.lock();
                let pending = state.pending.get_mut(&self.offset)?;
                let index = pending.pop_front()?;
                if pending.is_empty() {
                    state.pending.remove(&self.offset);
                }
                state.rows[index].start(1);
                index
            };
            tracker.active = Some(index);
            index - self.offset
        } else {
            self.next.fetch_add(1, Ordering::Relaxed)
        };
        (i < self.count).then_some((i, job))
    }
}

impl Job {
    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn watch_downloads(&mut self, tracker: Tracker) {
        self.downloads = Some(tracker);
    }
    pub(crate) fn schedule<'a>(
        &self,
        count: usize,
        entry: impl Fn(usize) -> (&'a str, Origin, Option<u64>),
    ) -> Order {
        let mut offset = 0;
        if let Some(observer) = &self.downloads {
            let mut state = observer.lock();
            offset = state.rows.len();
            if count > 0 {
                state
                    .pending
                    .insert(offset, (offset..offset + count).collect());
            }
            state.rows.reserve(count);
            for i in 0..count {
                let (name, origin, size) = entry(i);
                state.rows.push(Entry::new(name, origin, size, i + 1));
            }
        }
        Order {
            job: self.clone(),
            offset,
            count,
            next: AtomicUsize::new(0),
            batch: self.batch(count),
        }
    }
    pub(crate) fn file_received(&self, n: usize) {
        if let Some(m) = &self.downloads {
            m.current(|v| v.received(n));
        }
    }
    pub(crate) fn attempt(&self, n: u8) {
        if let Some(m) = &self.downloads {
            m.current(|v| v.start(n));
        }
    }
    pub(crate) fn provider(&self, name: &'static str) {
        if let Some(m) = &self.downloads {
            m.current(|v| v.origin = Origin::Provider(name));
        }
    }
    pub(crate) fn cached(&self) {
        if let Some(m) = &self.downloads {
            m.current(|v| v.origin = Origin::Cache);
        }
    }
    pub(crate) fn stage_file(&self, stage: Stage) {
        if stage == Stage::Staged && self.counted_download {
            self.staged();
        }
        if let Some(m) = &self.downloads {
            m.current(|v| {
                v.stage = stage;
                if stage != Stage::Downloading {
                    v.speed = 0;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "desktop")]
    #[test]
    fn when_the_last_byte_has_arrived_the_job_is_no_longer_waiting_for_data() {
        let mut item = Entry::new("example.jar", Origin::Server, Some(1200), 0);
        item.start(1);
        item.received(1200);
        item.last_progress = Instant::now() - Duration::from_secs(3);
        assert_eq!(item.slow_action(), Some("Finishing file…"));
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn a_stall_only_changes_the_label_for_the_affected_download() {
        let tracker = Tracker::default();
        let mut job = Job::observed();
        job.watch_downloads(tracker.clone());
        let queue = job.schedule(2, |_| ("file", Origin::Server, Some(2 << 20)));
        let (_, writing) = queue.claim().unwrap();
        let (_, waiting) = queue.claim().unwrap();
        writing.file_received(4096);
        waiting.file_received(8192);
        assert!(tracker.entries().iter().all(|f| f.slow_action().is_none()));
        let save = writing.placing_file().unwrap();
        tracker.sample(|files| {
            for file in files {
                file.sampled_at = Instant::now() - Duration::from_secs(3);
                file.last_progress = file.sampled_at;
                file.speed = 5 << 20;
            }
        });
        let paused = tracker.entries();
        assert_eq!(paused[0].slow_action(), Some("Saving file…"));
        assert_eq!(paused[1].slow_action(), Some("Waiting for data…"));
        assert!(paused.iter().all(|f| f.speed == 0));
        drop(save);
        waiting.file_received(4096);
        writing.stage_file(Stage::Verifying);
        assert!(tracker.entries().iter().all(|f| f.slow_action().is_none()));
        assert_eq!(tracker.entries()[1].bytes, 12288);
        assert_eq!(job.traffic().local_writes, 0);
    }
    #[test]
    fn bounded_downloads_preserve_order_after_reprioritizing_and_leave_no_stale_batch() -> Result<()>
    {
        let mut job = Job::observed();
        let tracker = Tracker::default();
        job.watch_downloads(tracker.clone());
        let queue = job.schedule(40, |_| ("a", Origin::Server, None));
        tracker.prioritize(39);
        let received = queue.run(4, |_| "a", |i, _| Ok(i))?;
        assert_eq!(received, (0..40).collect::<Vec<_>>());
        assert_eq!(job.progress().completed, 40);
        assert!(job.traffic().files.is_none());
        assert!(tracker.entries().iter().all(|e| e.stage == Stage::Staged));
        let queue = job.schedule(40, |_| ("b", Origin::Server, None));
        let failure = queue
            .run(
                3,
                |_| "b",
                |i, _| {
                    ensure!(i != 4, "incomplete archive");
                    Ok(())
                },
            )
            .unwrap_err();
        assert_eq!(failure.to_string(), "incomplete archive");
        assert_eq!(tracker.entries()[44].stage, Stage::Failed);
        assert!(job.traffic().files.is_none());
        job.check()
    }

    #[test]
    fn priority_tracks_bytes_for_exactly_one_worker_and_is_only_effective_before_claim() {
        let mut job = Job::observed();
        let tracker = Tracker::default();
        job.watch_downloads(tracker.clone());
        let order = job.schedule(3, |i| {
            (["first", "second", "third"][i], Origin::Server, Some(24))
        });
        let (first, a) = order.claim().unwrap();
        assert_eq!(first, 0);
        tracker.prioritize(0);
        tracker.prioritize(2);
        assert_eq!(tracker.entries()[2].position, 1);
        let (p, b) = order.claim().unwrap();
        assert_eq!(p, 2);
        b.file_received(19);
        b.attempt(2);
        b.file_received(9);
        a.file_received(16);
        a.stage_file(Stage::Verifying);
        a.stage_file(Stage::Staged);
        let rows = tracker.entries();
        assert_eq!((rows[0].bytes, rows[1].bytes, rows[2].bytes), (16, 0, 9));
        assert_eq!(rows[2].name.as_ref(), "third");
        assert_eq!(rows[2].size, Some(24));
        assert_eq!(rows[2].attempt, 2);
        assert_eq!(rows[0].stage, Stage::Staged);
        assert_eq!(order.claim().unwrap().0, 1);
        assert!(order.claim().is_none());
        b.stage_file(Stage::Failed);
        tracker.finish(false, false);
        assert_eq!(tracker.entries()[2].stage, Stage::Failed);
        assert!(
            tracker
                .entries()
                .iter()
                .all(|r| r.stage != Stage::Completed)
        );
    }
    #[test]
    fn overlapping_orders_keep_their_files_and_priority_separate() {
        let mut job = Job::observed();
        let tracker = Tracker::default();
        job.watch_downloads(tracker.clone());
        let mods = job.schedule(3, |_| ("Mod.jar", Origin::Server, Some(16)));
        let resources = job.schedule(2, |_| ("Map.zip", Origin::Provider("Modrinth"), None));
        tracker.prioritize(4);
        tracker.prioritize(2);
        assert_eq!(mods.claim().unwrap().0, 2);
        assert_eq!(resources.claim().unwrap().0, 1);
        assert_eq!(mods.claim().unwrap().0, 0);
        assert_eq!(resources.claim().unwrap().0, 0);
        assert!(resources.claim().is_none());
        assert_eq!(mods.claim().unwrap().0, 1);
        assert!(mods.claim().is_none());
    }

    #[test]
    fn queue_counts_local_bytes_without_stale_or_invented_network_speed() -> Result<()> {
        use std::io::Read;
        let mut job = Job::observed();
        let tracker = Tracker::default();
        job.watch_downloads(tracker.clone());
        let order = job.schedule(2, |_| ("Mod.jar", Origin::Provider("Modrinth"), Some(1000)));
        let (_, first) = order.claim().unwrap();
        tracker.lock().rows[0].sampled_at = Instant::now() - Duration::from_millis(500);
        first.file_received(500);
        assert!(tracker.entries()[0].speed > 0);
        tracker.lock().rows[0].sampled_at = Instant::now() - Duration::from_secs(3);
        // A throughput sample can be older than the last received fragment.
        assert!(tracker.entries()[0].speed > 0);
        tracker.lock().rows[0].last_progress = Instant::now() - Duration::from_secs(3);
        assert_eq!(tracker.entries()[0].speed, 0);
        #[cfg(feature = "desktop")]
        {
            tracker.sample_progress_age(Duration::ZERO);
            assert!(tracker.entries()[0].speed > 0);
        }
        first.stage_file(Stage::Verifying);
        assert_eq!(tracker.entries()[0].speed, 0);

        let (_, local) = order.claim().unwrap();
        let mut reader = local.read_cached(&[5u8; 1000][..], 1000);
        reader.read_exact(&mut [0; 200])?;
        let row = tracker.entries().remove(1);
        assert_eq!(row.stage, Stage::Verifying);
        assert_eq!(row.origin, Origin::Cache);
        assert_eq!((row.bytes, row.speed), (200, 0));
        assert_eq!(
            (job.traffic().received, job.traffic().bytes_per_second),
            (0, 0)
        );
        drop(reader);
        local.provider("GitHub");
        local.attempt(1);
        local.file_received(50);
        let row = tracker.entries().remove(1);
        assert_eq!(row.origin, Origin::Provider("GitHub"));
        assert_eq!(row.bytes, 50);
        Ok(())
    }

    #[test]
    fn sequential_groups_keep_distinct_sources_and_do_not_publish_early() {
        let mut job = Job::observed();
        let tracker = Tracker::default();
        job.watch_downloads(tracker.clone());
        let one = job.schedule(1, |_| ("Server.jar", Origin::Server, None));
        one.claim().unwrap().1.stage_file(Stage::Staged);
        let two = job.schedule(2, |_| ("Local.jar", Origin::Provider("Modrinth"), Some(30)));
        let (i, work) = two.claim().unwrap();
        assert_eq!(i, 0);
        work.cached();
        work.stage_file(Stage::Staged);
        two.claim().unwrap().1.stage_file(Stage::Staged);
        let rows = tracker.entries();
        assert_eq!(
            [rows[0].origin, rows[1].origin, rows[2].origin],
            [Origin::Server, Origin::Cache, Origin::Provider("Modrinth")]
        );
        assert!(rows.iter().all(|r| r.stage == Stage::Staged));
        tracker.finish(true, false);
        assert!(
            tracker
                .entries()
                .iter()
                .all(|r| r.stage == Stage::Completed)
        );
    }
}
