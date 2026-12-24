//! Optional diagnostic fields use the logger's original names. Sanitize
//! before making them available to the viewer, clipboard or exports.
use super::{Entry, scrub};
#[cfg(feature = "desktop")]
use chrono::NaiveDateTime;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_trace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    // Older log records stored stringified JSON here.
    #[serde(skip_serializing)]
    raw_data: Option<String>,
}

fn private_key(name: &str) -> bool {
    let normalized = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    [
        "token",
        "password",
        "secret",
        "authorization",
        "devicecode",
        "usercode",
        "credential",
        "cookie",
        "apikey",
        "sessionid",
        "privatekey",
        "codeverifier",
        "codechallenge",
        "oauthstate",
        "rpsticket",
        "invitekey",
        "redirecturi",
    ]
    .iter()
    .any(|term| normalized.contains(term))
        || matches!(normalized.as_str(), "code" | "state" | "assertion")
}

fn clean(value: Value, depth: usize) -> Value {
    if depth >= 12 {
        return Value::String("[Nested data omitted]".into());
    }
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .take(128)
                .filter(|(k, _)| !private_key(k))
                .map(|(k, v)| (scrub(&k), clean(v, depth + 1)))
                .collect(),
        ),
        Value::Array(list) => Value::Array(
            list.into_iter()
                .take(128)
                .map(|v| clean(v, depth + 1))
                .collect(),
        ),
        Value::String(text) => Value::String(scrub(&text)),
        other => other,
    }
}

impl Details {
    pub(super) fn sanitize(&mut self) {
        self.source = self.source.as_deref().map(scrub);
        self.stack_trace = self.stack_trace.as_deref().map(scrub);
        let raw = self.raw_data.take();
        self.data = self
            .data
            .take()
            .or_else(|| serde_json::from_str(raw.as_deref()?).ok())
            .filter(|v| !v.is_null())
            .map(|v| clean(v, 0));
        if self
            .data
            .as_ref()
            .is_some_and(|v| v.to_string().len() > 8192)
        {
            self.data = Some(Value::String("[Large context omitted]".into()));
        }
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn from_error(error: &anyhow::Error) -> Self {
        let causes = error
            .chain()
            .skip(1)
            .take(8)
            .map(|e| scrub(&e.to_string()))
            .collect::<Vec<_>>();
        let trace = error.backtrace();
        Self {
            data: (!causes.is_empty()).then(|| serde_json::json!({"causes":causes})),
            stack_trace: (trace.status() == std::backtrace::BacktraceStatus::Captured)
                .then(|| trace.to_string()),
            ..Default::default()
        }
    }
}

impl Entry {
    pub(super) fn sanitize(&mut self) {
        self.text = scrub(&self.text);
        self.category = scrub(&self.category);
        self.instance = scrub(&self.instance);
        self.at = DateTime::parse_from_rfc3339(&self.at)
            .map(|t| {
                t.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|_| scrub(&self.at));
        self.details.sanitize();
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn clipboard(&self) -> String {
        let timestamp = NaiveDateTime::parse_from_str(&self.at, "%Y-%m-%d %H:%M:%S")
            .ok()
            .and_then(|t| t.and_local_timezone(Local).single())
            .map(|t| {
                t.to_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            })
            .unwrap_or_else(|| self.at.clone());
        let value = serde_json::json!({
            "id":self.details.id,"timestamp":timestamp,"level":self.level,
            "instanceId":self.instance,"category":self.category,"message":self.text,
            "stackTrace":self.details.stack_trace,"source":self.details.source,"data":self.details.data,
        });
        serde_json::to_string_pretty(&value).expect("log fields are JSON values")
    }
}
