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
        data.insert(
            "elapsedMs".into(),
            json!(self.started.elapsed().as_millis()),
        );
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
        if !cancelled && facts.is_empty() {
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
