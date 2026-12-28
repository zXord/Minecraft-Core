//! Keep the action, outcome and supporting details in a single searchable entry.
//! A completion can immediately schedule the next job. Only read the finished
//! task's observer, never the new task or whatever project is now selected.
use super::*;
use crate::diagnostics::{Details, Level};
use serde_json::{Value, json};

impl Job {
    // Preserve failed lookups even when the result is shown inline.
    pub(super) fn note_failure(&self, err: &anyhow::Error) {
        let status = err.downcast_ref::<crate::net::ProviderStatus>();
        self.annotate(json!({
            "outcome":"failed","reason":crate::diagnostics::scrub(&err.to_string()),
            "httpStatus":status.map(|s|s.code.as_u16()),
            "retryAfterSeconds":status.and_then(|s|s.retry_after).map(|d|d.as_secs())
        }));
    }
}

impl Task {
    pub(super) fn report(&self, outcome: &str, error: Option<&anyhow::Error>) -> Details {
        let mut data = self.job.facts();
        let mut details = error.map(Details::from_error).unwrap_or_default();
        if let Some(Value::Object(causes)) = details.data.take() {
            data.extend(causes);
        }
        if let Some(status) = error.and_then(|e| e.downcast_ref::<crate::net::ProviderStatus>()) {
            data.insert("httpStatus".into(), json!(status.code.as_u16()));
            if let Some(delay) = status.retry_after {
                data.insert("retryAfterSeconds".into(), json!(delay.as_secs()));
            }
        }
        let net = self.job.traffic();
        if net.received > 0 {
            data.insert("receivedBytes".into(), json!(net.received));
        }
        if let Some((done, total)) = net.files {
            data.insert("filesStaged".into(), json!(done));
            data.insert("filesTotal".into(), json!(total));
        }
        data.insert("version".into(), json!(env!("CARGO_PKG_VERSION")));
        if let Some(alpha) = ALPHA {
            data.insert("alpha".into(), json!(alpha));
        }
        data.insert("operation".into(), json!(self.label));
        let now = Instant::now();
        data.insert("elapsedMs".into(), json!((now - self.started).as_millis()));
        // Include dispatch and applying the result in the last interval.
        // This distinguishes a slow operation from a window slow to show it.
        if let Some((start, end)) = self.job.work_times() {
            data.insert(
                "beforeWorkerMs".into(),
                json!((start - self.started).as_millis()),
            );
            data.insert("workerMs".into(), json!((end - start).as_millis()));
            data.insert("afterWorkerMs".into(), json!((now - end).as_millis()));
        }
        if outcome != "completed" || !data.contains_key("outcome") {
            data.insert("outcome".into(), json!(outcome));
        }
        details.source = data
            .get("provider")
            .and_then(Value::as_str)
            .map(str::to_owned);
        details.data = Some(Value::Object(data));
        details
    }
}

impl Desktop {
    pub(super) fn log_completion(&mut self, task: &Task, cancelled: bool) {
        let facts = task.job.facts();
        // Ordinary local reads already have a start entry. Do not double the
        // number of messages or write one message for each file or version.
        if !cancelled && facts.is_empty() && task.started.elapsed().as_secs() == 0 {
            return;
        }
        let outcome = if cancelled {
            "cancelled"
        } else {
            facts
                .get("outcome")
                .and_then(Value::as_str)
                .unwrap_or("completed")
        };
        let mut message = format!("{} · {outcome}", task.label);
        if let Some(project) = facts
            .get("project")
            .or_else(|| facts.get("projectId"))
            .and_then(Value::as_str)
        {
            message.push_str(&format!(" · {project}"));
        }
        let rejected = facts.get("rejected").and_then(Value::as_u64).unwrap_or(0);
        if rejected > 0 {
            message.push_str(&format!(" · {rejected} unverified releases skipped"));
        }
        let level = if outcome == "failed" {
            Level::Error
        } else if rejected > 0 {
            Level::Warn
        } else {
            Level::Info
        };
        self.record_details(&message, level, task.report(outcome, None));
    }
}

#[test]
#[ignore = "Compare dispatch time when writing a transfer summary inline or in the background"]
fn timed_download_summary_in_event_loop() -> Result<()> {
    for background in [false, true] {
        let temp = tempfile::tempdir()?;
        let mut app = Desktop::open(temp.path(), &Context::default())?;
        if background {
            app.logs.write_in_background();
        }
        let before = app.logs.entries().len();
        let task = Task {
            label: "Downloading Mods".into(),
            job: Job::observed(),
            started: Instant::now(),
        };
        task.job.annotate(json!({
            "batchFiles":2, "batchReceivedBytes":4_269_069, "batchStaged":2,
            "clientReviewMs":35, "hostListingMs":28, "longestFileCheckMs":12,
            "longestFileWriteMs":8, "longestServerReadMs":3,
            "longestServerResponseMs":1, "refreshClientMs":50, "sharedCommitMs":48
        }));
        task.job.finished_work(task.started, Instant::now());
        let mut times = Vec::new();
        for _ in 0..60 {
            let start = Instant::now();
            app.log_completion(&task, false);
            times.push(start.elapsed().as_micros());
        }
        app.logs.drain_writer();
        assert_eq!(app.logs.entries().len(), before + times.len());
        assert!(!app.logs.unsaved());
        times.sort_unstable();
        eprintln!(
            "SUMMARY background={background} p50_us={} p95_us={} max_us={}",
            times[29], times[56], times[59]
        );
    }
    Ok(())
}

#[test]
fn slow_local_work_leaves_one_timing_record_while_fast_reads_stay_quiet() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut app = Desktop::open(temp.path(), &Context::default())?;
    let before = app.logs.entries().len();
    let mut task = Task {
        label: "Reading installed content".into(),
        job: Job::observed(),
        started: Instant::now(),
    };
    app.log_completion(&task, false);
    assert_eq!(app.logs.entries().len(), before);
    task.started -= std::time::Duration::from_secs(3);
    let start = task.started + std::time::Duration::from_millis(250);
    task.job
        .finished_work(start, start + std::time::Duration::from_secs(2));
    app.log_completion(&task, false);
    assert_eq!(app.logs.entries().len(), before + 1);
    let row = app.logs.entries().back().unwrap();
    let data = row.details.data.as_ref().unwrap();
    assert!(data["elapsedMs"].as_u64().unwrap() >= 3000);
    assert_eq!(data["beforeWorkerMs"], 250);
    assert_eq!(data["workerMs"], 2000);
    assert!(data["afterWorkerMs"].as_u64().unwrap() >= 750);
    assert_eq!(data["operation"], task.label);
    Ok(())
}
