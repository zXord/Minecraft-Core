//! Bounded file work. Preserve input order even when a large JAR takes
//! longer than its neighbours. A failed or cancelled pass returns no rows.
use super::Job;
use anyhow::{Context, Result};
use std::{
    ops::Range,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

const WORKERS: usize = 8;

// Large staged writes spend most of their time waiting for local flushes.
// Keep CPU-bound scans, catalog work and downloads on their own limits.
fn staging_workers(count: usize) -> usize {
    if count >= 1024 {
        thread::available_parallelism().map_or(WORKERS, |n| n.get().clamp(WORKERS, 32))
    } else {
        WORKERS
    }
}

pub(crate) fn parallel(
    range: Range<usize>,
    job: &Job,
    run: impl Fn(usize) -> Result<()> + Sync,
) -> Result<()> {
    parallel_with_limit(range, job, WORKERS, run)
}

fn parallel_with_limit(
    range: Range<usize>,
    job: &Job,
    limit: usize,
    run: impl Fn(usize) -> Result<()> + Sync,
) -> Result<()> {
    job.check()?;
    if range.len() <= 1 {
        for index in range {
            run(index)?;
        }
        return job.check();
    }
    let next = AtomicUsize::new(range.start);
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..limit.min(range.len()) {
            handles.push(
                thread::Builder::new().spawn_scoped(scope, || -> Result<()> {
                    while !stop.load(Ordering::Acquire) {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= range.end {
                            break;
                        }
                        if let Err(error) = job.check().and_then(|_| run(i)) {
                            stop.store(true, Ordering::Release);
                            return Err(error);
                        }
                    }
                    Ok(())
                })?,
            );
        }
        for handle in handles {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("File worker stopped"))??;
        }
        job.check()
    })
}

impl Job {
    /// Stage independent archive members while the installer builds its
    /// runtime. Both paths share cancellation, but only one owns progress at
    /// a time. Do not let a late cancellation mask the original error.
    pub(crate) fn prepare_files<T>(
        &self,
        label: &str,
        count: usize,
        write: impl Fn(&Job, usize) -> Result<()> + Sync,
        runtime: impl FnOnce(&Job) -> Result<T>,
    ) -> Result<T> {
        self.check()?;
        if count == 0 {
            return runtime(self);
        }
        let task = Self {
            cancelled: self.cancelled.child_token(),
            ..self.clone()
        };
        let error = OnceLock::new();
        let fail = |cause| {
            let _ = error.set(cause);
            task.cancel();
        };
        let show = |done| task.report(label, done, count as u64);
        let completed = Mutex::new(0);
        let visible = AtomicBool::new(false);
        let result = thread::scope(|scope| -> Result<_> {
            let files = thread::Builder::new().spawn_scoped(scope, || {
                let workers = staging_workers(count);
                let staged = parallel_with_limit(0..count, &task, workers, |i| {
                    if let Err(cause) = write(&task, i) {
                        // The pool joins its workers before returning. Stop
                        // sibling queues now and preserve this first error.
                        fail(cause);
                        return task.check();
                    }
                    let mut done = completed.lock().unwrap_or_else(|e| e.into_inner());
                    *done += 1;
                    if visible.load(Ordering::Acquire) {
                        show(*done);
                    }
                    Ok(())
                });
                if let Err(cause) = staged {
                    fail(cause);
                }
            })?;
            let value = match runtime(&task) {
                Ok(value) => {
                    let done = completed.lock().unwrap_or_else(|e| e.into_inner());
                    visible.store(true, Ordering::Release);
                    if *done < count as u64 {
                        show(*done);
                    }
                    Some(value)
                }
                Err(cause) => {
                    fail(cause);
                    None
                }
            };
            files
                .join()
                .map_err(|_| anyhow::anyhow!("Pack staging stopped"))?;
            Ok(value)
        })?;
        if let Some(cause) = error.into_inner() {
            return Err(cause);
        }
        self.check()?;
        result.context("Runtime setup stopped")
    }

    pub(crate) fn map_files<T: Send + Sync>(
        &self,
        count: usize,
        label: &str,
        scan: impl Fn(usize) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        self.map_with_limit(count, label, WORKERS, scan)
    }

    pub(crate) fn stage_files<T: Send + Sync>(
        &self,
        count: usize,
        label: &str,
        write: impl Fn(usize) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        self.map_with_limit(count, label, staging_workers(count), write)
    }

    fn map_with_limit<T: Send + Sync>(
        &self,
        count: usize,
        label: &str,
        workers: usize,
        scan: impl Fn(usize) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        self.check()?;
        if count < 16 {
            return (0..count)
                .map(|i| {
                    self.check()?;
                    let result = scan(i)?;
                    self.check()?;
                    Ok(result)
                })
                .collect();
        }
        let slots: Vec<_> = (0..count).map(|_| OnceLock::new()).collect();
        let completed = Mutex::new(0u64);
        self.report(label, 0, count as u64);
        parallel_with_limit(0..count, self, workers, |i| {
            let value = scan(i)?;
            slots[i]
                .set(value)
                .map_err(|_| anyhow::anyhow!("Repeated file result"))?;
            let mut n = completed.lock().unwrap_or_else(|e| e.into_inner());
            *n += 1;
            self.report(label, *n, count as u64);
            Ok(())
        })?;
        slots
            .into_iter()
            .map(|s| s.into_inner().context("Incomplete file list"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_writes_are_bounded_and_preserve_order_across_the_large_batch_threshold() -> Result<()>
    {
        let job = Job::observed();
        assert_eq!(staging_workers(1023), WORKERS);
        for count in [1023, 1024, 4096] {
            assert!((WORKERS..=32).contains(&staging_workers(count)));
            let rows = job.stage_files(count, "Staging", |i| Ok(count - i))?;
            assert!(rows.into_iter().eq((1..=count).rev()));
            assert_eq!(job.progress().completed, count as u64);
        }
        assert!(
            job.stage_files(4096, "Staging", |i| {
                if i == 200 {
                    job.cancel();
                }
                Ok(i)
            })
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn preserves_order_and_returns_no_partial_results_on_error_or_cancellation() -> Result<()> {
        let job = Job::observed();
        for count in [0, 1, 15, 16, 400, 1000] {
            let rows = job.map_files(count, "Checking mods", |i| Ok(i * 2))?;
            assert_eq!(rows, (0..count).map(|i| i * 2).collect::<Vec<_>>());
        }
        assert!(
            job.map_files(400, "Checking", |i| {
                anyhow::ensure!(i != 12, "broken file");
                Ok(i)
            })
            .is_err()
        );
        assert!(
            job.map_files(400, "Checking", |i| {
                if i == 32 {
                    job.cancel();
                }
                Ok(i)
            })
            .is_err()
        );
        assert!(job.map_files(0, "Checking", Ok::<usize, _>).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod preparation_tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn pack_and_runtime_overlap_and_show_only_one_kind_of_progress() -> Result<()> {
        let job = Job::default();
        let (open, ready) = mpsc::channel();
        let (release, allowed) = mpsc::channel();
        let allowed = Mutex::new(allowed);
        let n = job.prepare_files(
            "Staging",
            2,
            |_, i| {
                if i == 0 {
                    open.send(())?;
                    allowed
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))?;
                }
                Ok(())
            },
            |task| {
                task.report("Installing Minecraft", 1, 2);
                ready.recv_timeout(Duration::from_secs(5))?;
                assert_eq!(job.progress().label, "Installing Minecraft");
                release.send(())?;
                Ok(42)
            },
        )?;
        assert_eq!(n, 42);
        Ok(())
    }

    #[test]
    fn failed_staging_interrupts_runtime_and_preserves_the_first_error() {
        let job = Job::default();
        let result: Result<()> = job.prepare_files(
            "Staging",
            8,
            |_, _| anyhow::bail!("archive changed"),
            |task| {
                let start = std::time::Instant::now();
                while start.elapsed() < Duration::from_secs(5) {
                    task.check()?;
                    thread::yield_now();
                }
                panic!("runtime did not receive cancellation");
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "archive changed");
        assert!(job.check().is_ok());
    }
    #[test]
    fn a_failed_group_cancels_active_siblings_before_waiting_for_them() {
        let job = Job::default();
        let (started, ready) = mpsc::channel();
        let ready = Mutex::new(ready);
        let interrupted = AtomicBool::new(false);
        let result = job.prepare_files(
            "Game files",
            2,
            |task, i| {
                if i == 0 {
                    ready.lock().unwrap().recv_timeout(Duration::from_secs(5))?;
                    anyhow::bail!("invalid client checksum");
                }
                started.send(())?;
                let start = std::time::Instant::now();
                while start.elapsed() < Duration::from_secs(5) {
                    if let Err(error) = task.check() {
                        interrupted.store(true, Ordering::Release);
                        return Err(error);
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Ok(())
            },
            |_| Ok(()),
        );
        assert_eq!(result.unwrap_err().to_string(), "invalid client checksum");
        assert!(interrupted.load(Ordering::Acquire));
        assert!(job.check().is_ok());
    }

    #[test]
    fn failed_runtime_and_user_cancellation_stop_staging_before_return() {
        let job = Job::default();
        let stopped = AtomicBool::new(false);
        let (tx, rx) = mpsc::channel();
        let result: Result<()> = job.prepare_files(
            "Staging",
            1,
            |task, _| {
                tx.send(())?;
                let start = std::time::Instant::now();
                while start.elapsed() < Duration::from_secs(5) {
                    if task.check().is_err() {
                        stopped.store(true, Ordering::Release);
                        return task.check();
                    }
                    thread::yield_now();
                }
                anyhow::bail!("staging did not receive cancellation")
            },
            |_| {
                rx.recv_timeout(Duration::from_secs(5))?;
                anyhow::bail!("loader failed")
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "loader failed");
        assert!(stopped.load(Ordering::Acquire));
        job.cancel();
        assert!(
            job.prepare_files("Staging", 1, |_, _| panic!(), |_| Ok(()))
                .is_err()
        );
    }
}
