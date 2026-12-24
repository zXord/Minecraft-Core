use super::Entry;
use crate::profile::Data;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    All,
    Debug,
    #[default]
    Info,
    Warn,
    Error,
    Fatal,
}

impl Level {
    pub const VALUES: [Self; 5] = [
        Self::Debug,
        Self::Info,
        Self::Warn,
        Self::Error,
        Self::Fatal,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Debug => "Debug",
            Self::Info => "Info",
            Self::Warn => "Warning",
            Self::Error => "Error",
            Self::Fatal => "Fatal",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Json,
    Csv,
    Txt,
}
impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Txt => "txt",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub max_logs: usize,
    pub log_level: Level,
    pub export_format: Format,
    pub max_file_size: u64,
    pub max_files: usize,
    pub retention_days: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            max_logs: 1000,
            log_level: Level::All,
            export_format: Format::Json,
            max_file_size: 50,
            max_files: 5,
            retention_days: 7,
        }
    }
}
impl Settings {
    pub fn read(profile: &Data) -> Result<Self> {
        let cfg: Self = match profile.extra.get("loggerSettings") {
            None => Self::default(),
            Some(data) => serde_json::from_value(data.clone())?,
        };
        cfg.validate()?;
        Ok(cfg)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (100..=10_000).contains(&self.max_logs)
                && (1..=1000).contains(&self.max_file_size)
                && (1..=50).contains(&self.max_files)
                && (1..=365).contains(&self.retention_days),
            "Invalid diagnostic history limits"
        );
        Ok(())
    }
    pub fn write(&self, profile: &mut Data) -> Result<()> {
        self.validate()?;
        let options = profile
            .extra
            .entry("loggerSettings".into())
            .or_insert_with(|| serde_json::json!({}));
        options
            .as_object_mut()
            .context("Expected logger settings")?
            .extend(serde_json::to_value(self)?.as_object().unwrap().clone());
        Ok(())
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Filter {
    /// Hide the current view up to this record without deleting history.
    pub after: Option<u64>,
    pub levels: BTreeSet<Level>,
    pub instances: BTreeSet<String>,
    pub categories: BTreeSet<String>,
    pub start: String,
    pub end: String,
    pub query: String,
}
impl Filter {
    pub fn from_level(minimum: Level) -> Self {
        let mut filter = Self::default();
        if minimum != Level::All {
            filter
                .levels
                .extend(Level::VALUES.into_iter().filter(|level| *level >= minimum));
        }
        filter
    }
    pub fn validate(&self) -> Result<()> {
        for date in [&self.start, &self.end] {
            if !date.is_empty() {
                ensure!(
                    match date.len() {
                        10 => chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok(),
                        16 => chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M").is_ok(),
                        19 =>
                            chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M:%S").is_ok(),
                        _ => false,
                    },
                    "Use YYYY-MM-DD with an optional HH:MM time"
                );
            }
        }
        ensure!(
            self.end.is_empty()
                || self.start.get(..self.end.len()).unwrap_or(&self.start) <= self.end.as_str(),
            "Check the date range"
        );
        Ok(())
    }
    pub fn matches(&self, entry: &Entry) -> bool {
        let start = entry.at.get(..self.start.len()).unwrap_or(&entry.at);
        let end = entry.at.get(..self.end.len()).unwrap_or(&entry.at);
        let query = self.query.trim();
        self.after
            .is_none_or(|cut| entry.details.id.is_some_and(|id| id > cut))
            && (self.levels.is_empty() || self.levels.contains(&entry.level))
            && (self.instances.is_empty() || self.instances.contains(&entry.instance))
            && (self.categories.is_empty() || self.categories.contains(&entry.category))
            && (self.start.is_empty() || start >= self.start.as_str())
            && (self.end.is_empty() || end <= self.end.as_str())
            && (query.is_empty() || {
                let query = query.to_lowercase();
                [
                    &*entry.text,
                    &entry.instance,
                    &entry.category,
                    entry.level.name(),
                    entry.details.source.as_deref().unwrap_or_default(),
                    entry.details.stack_trace.as_deref().unwrap_or_default(),
                ]
                .iter()
                .any(|s| s.to_lowercase().contains(&query))
                    || entry
                        .details
                        .data
                        .as_ref()
                        .is_some_and(|data| data.to_string().to_lowercase().contains(&query))
            })
    }
}
