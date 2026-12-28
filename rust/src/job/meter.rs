//! Collect progress only for jobs with an observer. A response that is
//! cancelled or retried releases its unread bytes when its stream is dropped.
use super::Job;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default, Clone, Copy, Debug)]
pub struct Traffic {
    pub active: usize,
    pub received: u64,
    pub remaining: u64,
    pub bytes_per_second: u64,
    /// Files staged out of the entire scheduled group, including cache hits.
    pub files: Option<(u64, u64)>,
    /// Bytes received in this file batch, including completed responses.
    pub batch_received: u64,
    pub quiet_seconds: u64,
    pub local_writes: usize,
    /// Only the live responses contribute bytes towards the current step.
    pub current: u64,
    unknown: usize,
    // Local reads never contribute to provider byte counts or throughput.
    local_current: u64,
    local_total: u64,
}
impl Traffic {
    pub fn fraction(&self) -> Option<f32> {
        if let Some((staged, total)) = self.files {
            return Some(staged as f32 / total as f32);
        }
        self.bytes()
            .map(|(current, total)| current as f32 / total as f32)
    }
    pub fn bytes(&self) -> Option<(u64, u64)> {
        if self.files.is_none() && self.reusing() {
            return Some((self.local_current, self.local_total));
        }
        let total = self.current.saturating_add(self.remaining);
        (self.files.is_none() && total > 0 && self.unknown == 0).then_some((self.current, total))
    }
    pub fn transferring(&self) -> bool {
        self.files.is_some() || self.active > 0 || self.reusing()
    }
    pub fn reusing(&self) -> bool {
        self.active == 0 && self.local_total > 0
    }
}
// Preserve throughput across the many small responses in a modpack. After
// a pause, start a new sample instead of counting the idle time as traffic.
pub(super) const SILENCE: Duration = Duration::from_secs(2);
const WINDOW: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct Meter {
    pub(super) labels: VecDeque<String>,
    #[cfg(feature = "desktop")]
    pub(super) diagnostics: serde_json::Map<String, serde_json::Value>,
    #[cfg(feature = "desktop")]
    worker: Option<(Instant, Instant)>,
    totals: Traffic,
    batches: usize,
    sources: BTreeMap<&'static str, usize>,
    last: Option<(Instant, u64)>,
    batch_start: Option<(Instant, u64)>,
    movement: Option<Instant>,
    longest_gap: Duration,
    local_gap: bool,
}
impl Meter {
    fn moved(&mut self) {
        if let Some(previous) = self.movement.as_mut() {
            let now = Instant::now();
            let gap = now.duration_since(*previous);
            if gap > self.longest_gap {
                self.longest_gap = gap;
                self.local_gap = self.totals.local_writes != 0;
            }
            *previous = now;
        }
    }
}

pub(crate) struct LocalWrite(Arc<Mutex<Meter>>, Option<super::downloads::Tracker>);
impl Drop for LocalWrite {
    fn drop(&mut self) {
        if let Some(tracker) = &self.1 {
            tracker.current(|entry| entry.writing = false);
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.moved();
        state.totals.local_writes -= 1;
    }
}
struct CachedReader<T> {
    source: T,
    tracker: Option<super::downloads::Tracker>,
    meter: Option<Arc<Mutex<Meter>>>,
    size: u64,
    read: u64,
}

impl<T: std::io::Read> std::io::Read for CachedReader<T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.source.read(buf)?;
        let delta = (n as u64).min(self.size - self.read);
        self.read += delta;
        if let Some(tracker) = &self.tracker {
            tracker.current(|item| item.bytes = self.read);
        }
        if let Some(meter) = &self.meter
            && delta > 0
        {
            let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
            state.totals.local_current += delta;
            state.moved();
        }
        Ok(n)
    }
}

impl<T> Drop for CachedReader<T> {
    fn drop(&mut self) {
        if let Some(meter) = &self.meter {
            let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
            state.totals.local_current -= self.read;
            state.totals.local_total -= self.size;
        }
    }
}

pub(crate) struct ResponseProgress {
    state: Arc<Mutex<Meter>>,
    remaining: Option<u64>,
    received: u64,
    source: &'static str,
}
// The order lives until all its workers have joined. A dropped order (even
// after a failure or cancellation) must never leak into a later download.
pub(super) struct Batch(Arc<Mutex<Meter>>);
impl Drop for Batch {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.batches -= 1;
        if state.batches == 0 {
            state.moved();
            #[cfg(feature = "desktop")]
            if let Some((done, total)) = state.totals.files
                && let Some((started, initial)) = state.batch_start
                && (total >= 100 || state.longest_gap >= SILENCE)
                && state
                    .diagnostics
                    .get("batchFiles")
                    .and_then(|n| n.as_u64())
                    .unwrap_or(0)
                    <= total
            {
                // Keep one compact summary for the largest batch. No URLs,
                // local file names or per-object entries go into the log.
                let bytes = state.totals.received.saturating_sub(initial);
                let gap = state.longest_gap.as_millis();
                let local = state.local_gap;
                let facts = &mut state.diagnostics;
                facts.insert("batchFiles".into(), total.into());
                facts.insert("batchStaged".into(), done.into());
                facts.insert("batchReceivedBytes".into(), bytes.into());
                facts.insert(
                    "batchElapsedMs".into(),
                    serde_json::json!(started.elapsed().as_millis()),
                );
                facts.insert("longestPauseMs".into(), serde_json::json!(gap));
                facts.insert("localWriteDuringPause".into(), local.into());
            }
            state.movement = None;
            state.batch_start = None;
            state.totals.files = None;
        }
    }
}
impl Job {
    /// Track local writes separately from waiting for more network data.
    /// The drawer and meter are never locked together or during disk I/O.
    pub(crate) fn placing_file(&self) -> Option<LocalWrite> {
        let meter = self.meter.as_ref()?;
        if let Some(tracker) = &self.downloads {
            tracker.current(|entry| entry.writing = true);
        }
        let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
        state.moved();
        state.totals.local_writes += 1;
        Some(LocalWrite(meter.clone(), self.downloads.clone()))
    }
    /// Retain a fixed set of operation timings, never per-file details. Use
    /// the longest sample for parallel workers, whose work can overlap.
    pub(crate) fn measure_max<T>(&self, field: &'static str, work: impl FnOnce() -> T) -> T {
        #[cfg(not(feature = "desktop"))]
        let _ = field;
        #[cfg(feature = "desktop")]
        let started = Instant::now();
        let value = work();
        #[cfg(feature = "desktop")]
        if let Some(meter) = &self.meter {
            let ms = started.elapsed().as_millis() as u64;
            let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
            if state
                .diagnostics
                .get(field)
                .and_then(|v| v.as_u64())
                .is_none_or(|previous| ms > previous)
            {
                state.diagnostics.insert(field.into(), ms.into());
            }
        }
        value
    }
    pub(super) fn batch(&self, count: usize) -> Option<Batch> {
        let meter = self.meter.as_ref().filter(|_| count > 1)?;
        let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
        if state.batches == 0 {
            let now = Instant::now();
            state.batch_start = Some((now, state.totals.received));
            state.movement = Some(now);
            state.longest_gap = Duration::ZERO;
            state.local_gap = false;
        }
        state.batches += 1;
        let (_, total) = state.totals.files.get_or_insert((0, 0));
        *total += count as u64;
        Some(Batch(meter.clone()))
    }
    pub(super) fn staged(&self) {
        if let Some(meter) = &self.meter {
            let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((done, total)) = state.totals.files.as_mut() {
                *done = (*done + 1).min(*total);
                state.moved();
            }
        }
    }
    pub fn observed() -> Self {
        Self {
            meter: Some(Default::default()),
            ..Default::default()
        }
    }
    /// Small, allow-listed facts about the job. Never include raw responses,
    /// user input, destinations on disk, account identifiers or credentials.
    #[cfg(feature = "desktop")]
    pub(crate) fn annotate(&self, fields: serde_json::Value) {
        if let Some(meter) = &self.meter
            && let serde_json::Value::Object(data) = fields
        {
            let mut state = meter.lock().unwrap_or_else(|e| e.into_inner());
            state
                .diagnostics
                .extend(data.into_iter().filter(|(_, value)| !value.is_null()));
        }
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn facts(&self) -> serde_json::Map<String, serde_json::Value> {
        self.meter
            .as_ref()
            .map(|m| {
                m.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .diagnostics
                    .clone()
            })
            .unwrap_or_default()
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn finished_work(&self, start: Instant, end: Instant) {
        if let Some(meter) = &self.meter {
            meter.lock().unwrap_or_else(|e| e.into_inner()).worker = Some((start, end));
        }
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn work_times(&self) -> Option<(Instant, Instant)> {
        self.meter
            .as_ref()?
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .worker
    }
    /// Only provider labels are retained. Never put a URL, token, invite or
    /// a local address in the display meter.
    pub fn active_sources(&self) -> String {
        let Some(meter) = self.meter.as_ref() else {
            return String::new();
        };
        let guard = meter.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .sources
            .keys()
            .copied()
            .collect::<Vec<_>>()
            .join(" + ")
    }
    /// The original provider remains visible on the review screen. While
    /// validating a cached file, report its local origin independently.
    pub(crate) fn read_cached<T: std::io::Read>(
        &self,
        source: T,
        size: u64,
    ) -> impl std::io::Read + use<T> {
        if let Some(meter) = &self.meter {
            meter
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .totals
                .local_total += size;
        }
        if let Some(tracker) = &self.downloads {
            tracker.current(|item| {
                item.origin = super::downloads::Origin::Cache;
                item.stage = super::downloads::Stage::Verifying;
                item.speed = 0;
                item.bytes = 0;
                #[cfg(any(test, feature = "desktop"))]
                {
                    item.size = Some(size);
                }
            });
        }
        CachedReader {
            source,
            tracker: self.downloads.clone(),
            meter: self.meter.clone(),
            size,
            read: 0,
        }
    }
    pub(crate) fn response(
        &self,
        length: Option<u64>,
        source: &'static str,
    ) -> Option<ResponseProgress> {
        let meter = self.meter.as_ref()?;
        let mut s = meter.lock().unwrap_or_else(|e| e.into_inner());
        if s.last.is_none_or(|(last, _)| last.elapsed() >= SILENCE) {
            s.last = Some((Instant::now(), s.totals.received));
            s.totals.bytes_per_second = 0;
        }
        s.totals.active += 1;
        *s.sources.entry(source).or_default() += 1;
        if let Some(len) = length {
            s.totals.remaining = s.totals.remaining.saturating_add(len);
        } else {
            s.totals.unknown += 1;
        }
        Some(ResponseProgress {
            source,
            state: meter.clone(),
            remaining: length,
            received: 0,
        })
    }
    pub fn traffic(&self) -> Traffic {
        self.meter
            .as_ref()
            .map(|s| {
                let m = s.lock().unwrap_or_else(|e| e.into_inner());
                let mut totals = m.totals;
                if let Some((_, base)) = m.batch_start {
                    totals.batch_received = totals.received.saturating_sub(base);
                    totals.quiet_seconds = m.movement.map_or(0, |last| last.elapsed().as_secs());
                }
                if totals.active == 0 || m.last.is_none_or(|(last, _)| last.elapsed() >= SILENCE) {
                    totals.bytes_per_second = 0;
                }
                totals
            })
            .unwrap_or_default()
    }
    pub fn take_steps(&self) -> VecDeque<String> {
        self.meter
            .as_ref()
            .map(|s| {
                let mut meter = s.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut meter.labels)
            })
            .unwrap_or_default()
    }
}
impl ResponseProgress {
    pub fn received(&mut self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.moved();
        let n = bytes as u64;
        s.totals.received = s.totals.received.saturating_add(n);
        s.totals.current = s.totals.current.saturating_add(n);
        self.received = self.received.saturating_add(n);
        if let Some(left) = &mut self.remaining {
            let read = (*left).min(n);
            s.totals.remaining = s.totals.remaining.saturating_sub(read);
            *left -= read;
        }
        if let Some((last, previous)) = s.last
            && last.elapsed() >= WINDOW
        {
            s.totals.bytes_per_second =
                ((s.totals.received - previous) as f64 / last.elapsed().as_secs_f64()) as u64;
            s.last = Some((Instant::now(), s.totals.received));
        }
    }
}
impl Drop for ResponseProgress {
    fn drop(&mut self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.totals.active -= 1;
        s.totals.current = s.totals.current.saturating_sub(self.received);
        if let Some(count) = s.sources.get_mut(self.source) {
            *count -= 1;
            if *count == 0 {
                s.sources.remove(self.source);
            }
        }
        if let Some(left) = self.remaining {
            s.totals.remaining = s.totals.remaining.saturating_sub(left);
        } else {
            s.totals.unknown -= 1;
        }
    }
}

#[cfg(all(test, feature = "desktop"))]
impl ResponseProgress {
    // A deterministic sample for paint tests without sleeping on an active download.
    pub(crate) fn sample_rate(&self, rate: u64) {
        let mut meter = self.state.lock().unwrap();
        meter.moved();
        meter.last = Some((Instant::now(), meter.totals.received));
        meter.totals.bytes_per_second = rate;
    }
    pub(crate) fn sample_pause(&self, duration: Duration) {
        let mut meter = self.state.lock().unwrap();
        meter.movement = Some(Instant::now() - duration);
        meter.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "desktop")]
    #[test]
    fn a_wait_before_the_write_is_not_reported_as_a_disk_delay() {
        use crate::job::downloads::Origin;
        let job = Job::observed();
        let order = job.schedule(2, |_| ("secret-file", Origin::Server, Some(99)));
        let worker = order.claim().unwrap().1;
        let response = worker.response(Some(99), "Your server").unwrap();
        response.sample_pause(Duration::from_secs(4));
        drop(worker.placing_file());
        drop(order);
        assert_eq!(job.facts()["localWriteDuringPause"], false);
        assert!(job.facts()["longestPauseMs"].as_u64().unwrap() >= 4000);
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn two_slow_shared_files_leave_one_anonymous_pause_summary() {
        use crate::job::downloads::{Origin, Stage};
        let job = Job::observed();
        let order = job.schedule(2, |_| ("private.jar", Origin::Server, Some(4096)));
        for i in 0..2 {
            let worker = order.claim().unwrap().1;
            let mut response = worker.response(Some(4096), "Your server").unwrap();
            response.received(4096);
            if i == 0 {
                let write = worker.placing_file().unwrap();
                response.sample_pause(Duration::from_secs(3));
                drop(write);
            }
            worker.stage_file(Stage::Staged);
        }
        drop(order);
        let data = job.facts();
        assert_eq!(data.get("batchFiles"), Some(&serde_json::json!(2)));
        assert_eq!(data["batchReceivedBytes"], 8192);
        assert_eq!(data["localWriteDuringPause"], true);
        assert!(data["longestPauseMs"].as_u64().unwrap() >= 3000);
        assert!(!serde_json::to_string(&data).unwrap().contains("private"));
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn batch_meter_keeps_partial_bytes_and_records_a_local_pause_without_file_names() {
        use crate::job::downloads::{Origin, Stage};
        let job = Job::observed();
        let mut prior = job.response(Some(4), "Mojang").unwrap();
        prior.received(4);
        drop(prior);
        let queue = job.schedule(3577, |_| {
            ("private/asset", Origin::Provider("Mojang"), None)
        });
        let first = queue.claim().unwrap().1;
        let mut response = first.response(Some(65_536), "Mojang").unwrap();
        response.received(1024);
        assert_eq!(job.traffic().batch_received, 1024);
        assert_eq!(job.traffic().files, Some((0, 3577)));
        let write = first.placing_file().unwrap();
        response.sample_pause(Duration::from_secs(16));
        let paused = job.traffic();
        assert_eq!(paused.local_writes, 1);
        assert!(paused.quiet_seconds >= 16);
        drop(write);
        assert_eq!(job.traffic().local_writes, 0);
        response.received(64512);
        assert!(job.traffic().quiet_seconds < 3);
        drop(response);
        first.stage_file(Stage::Staged);
        assert_eq!(job.traffic().batch_received, 65536);
        drop(queue);
        assert_eq!(job.traffic().batch_received, 0);
        let summary = job.facts();
        assert_eq!(summary["batchStaged"], 1);
        assert_eq!(summary["batchFiles"], 3577);
        assert_eq!(summary["localWriteDuringPause"], true);
        assert!(summary["longestPauseMs"].as_u64().unwrap() >= 16_000);
        assert!(!serde_json::to_string(&summary).unwrap().contains("private"));
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn a_new_paint_sample_is_visible_even_after_a_slow_frame() {
        let job = Job::observed();
        let mut tr = job.response(Some(8000), "Mojang").unwrap();
        tr.received(512);
        tr.sample_rate(1024);
        tr.state.lock().unwrap().last = Some((Instant::now() - SILENCE, 512));
        assert_eq!(job.traffic().bytes_per_second, 0);
        tr.sample_rate(2048);
        assert_eq!(job.traffic().bytes_per_second, 2048);
        assert_eq!(job.traffic().received, 512);
        drop(tr);
        assert_eq!(job.traffic().bytes_per_second, 0);
    }

    #[test]
    fn local_files_report_progress_without_changing_network_totals_or_speed() {
        use std::io::Read;
        let job = Job::observed();
        let mut cache = job.read_cached(&b"abcdefgh"[..], 8);
        cache.read_exact(&mut [0; 3]).unwrap();
        let traffic = job.traffic();
        assert!(traffic.transferring() && traffic.reusing());
        assert_eq!(traffic.bytes(), Some((3, 8)));
        assert_eq!(
            (traffic.received, traffic.bytes_per_second, traffic.active),
            (0, 0, 0)
        );
        assert!(job.active_sources().is_empty());
        let mut net = job.response(Some(60), "GitHub").unwrap();
        net.received(24);
        assert!(!job.traffic().reusing());
        assert_eq!(job.traffic().bytes(), Some((24, 60)));
        cache.read_exact(&mut [0; 2]).unwrap();
        drop(net);
        assert_eq!(job.traffic().bytes(), Some((5, 8)));
        drop(cache);
        let traffic = job.traffic();
        assert!(!traffic.reusing() && !traffic.transferring());
        assert_eq!(traffic.bytes(), None);
        assert_eq!(traffic.received, 24);
    }

    #[test]
    fn a_new_response_does_not_inherit_the_previous_downloads_percentage() {
        let job = Job::observed();
        let mut first = job.response(Some(900), "GitHub").unwrap();
        first.received(900);
        drop(first);
        let mut second = job.response(Some(100), "Mojang").unwrap();
        second.received(10);
        assert_eq!(job.traffic().received, 910);
        assert_eq!(job.traffic().fraction(), Some(0.1));
        drop(second);
        assert_eq!(job.traffic().fraction(), None);
    }

    #[test]
    fn single_file_order_does_not_finish_a_parallel_download_group() {
        use crate::job::downloads::Origin;
        let job = Job::observed();
        let assets = job.schedule(2, |_| ("asset", Origin::Provider("Mojang"), None));
        let (_, first) = assets.claim().unwrap();
        first.stage_file(crate::job::downloads::Stage::Staged);
        assert_eq!(job.traffic().files, Some((1, 2)));
        job.schedule(1, |_| ("loader", Origin::Provider("Fabric"), None))
            .run(1, |_| "loader", |_, _| Ok(()))
            .unwrap();
        assert_eq!(job.traffic().files, Some((1, 2)));
        assets
            .claim()
            .unwrap()
            .1
            .stage_file(crate::job::downloads::Stage::Staged);
        assert_eq!(job.traffic().files, Some((2, 2)));
        drop(assets);
        assert!(!job.traffic().transferring());
    }

    #[test]
    fn a_complete_http_response_is_not_the_end_of_the_queue() {
        use crate::job::downloads::Origin;
        let job = Job::observed();
        let order = job.schedule(4, |_| ("asset", Origin::Provider("Mojang"), Some(900)));
        let (_, worker) = order.claim().unwrap();
        let mut first = worker.response(Some(900), "Mojang").unwrap();
        first.received(900);
        assert_eq!(job.traffic().fraction(), Some(0.));
        drop(first);
        worker.stage_file(crate::job::downloads::Stage::Staged);
        assert_eq!(job.traffic().fraction(), Some(0.25));
        drop(order);
        assert_eq!(job.traffic().fraction(), None);
    }

    #[test]
    fn short_files_keep_the_rate_of_the_same_download_batch() {
        let job = Job::observed();
        let mut first = job.response(Some(2000), "Mojang").unwrap();
        first.state.lock().unwrap().last = Some((Instant::now() - Duration::from_secs(1), 0));
        first.received(2000);
        let measured = job.traffic().bytes_per_second;
        assert!(measured > 0);
        drop(first);
        let mut next = job.response(Some(8000), "Mojang").unwrap();
        next.received(100);
        assert_eq!(job.traffic().received, 2100);
        assert_eq!(job.traffic().bytes_per_second, measured);
        next.state.lock().unwrap().last = Some((Instant::now() - Duration::from_secs(5), 2100));
        assert_eq!(job.traffic().bytes_per_second, 0);
    }

    #[test]
    fn overlapping_transfers_do_not_count_dropped_bytes_or_assume_unknown_sizes() {
        let job = Job::observed();
        let mut first = job.response(Some(100), "Modrinth").unwrap();
        let second = job.response(Some(20), "Modrinth").unwrap();
        assert_eq!(job.active_sources(), "Modrinth");
        first.received(30);
        assert_eq!(job.traffic().fraction(), Some(0.25));
        let mut third = job.response(None, "Your server").unwrap();
        third.received(20);
        assert_eq!(job.traffic().fraction(), None);
        assert_eq!(job.active_sources(), "Modrinth + Your server");
        drop(third);
        assert_eq!(job.active_sources(), "Modrinth");
        drop(second);
        assert_eq!(job.traffic().remaining, 70);
        assert_eq!(job.traffic().received, 50);
        drop(first);
        assert!(job.active_sources().is_empty());
        assert_eq!(job.traffic().active, 0);
        assert_eq!(job.traffic().remaining, 0);
    }
}
