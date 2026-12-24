use crate::{
    backup::{Retention, Scope},
    profile::Server,
};
use anyhow::Result;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Schedule {
    pub enabled: bool,
    pub frequency: i64,
    #[serde(rename = "type")]
    pub scope: Scope,
    pub retention_count: usize,
    pub run_on_launch: bool,
    pub hour: u32,
    pub minute: u32,
    pub day: u32,
    pub last_run: Option<String>,
    pub retention: Option<Retention>,
}
impl Default for Schedule {
    fn default() -> Self {
        Self {
            enabled: false,
            frequency: 86_400_000,
            scope: Scope::World,
            retention_count: 100,
            run_on_launch: false,
            hour: 3,
            minute: 0,
            day: 0,
            last_run: None,
            retention: None,
        }
    }
}
use crate::{backup, job::Job, storage::Root};
use anyhow::{Context, ensure};
use chrono::{Datelike, Days, Duration, TimeZone};

pub const FREQUENCIES: &[(i64, &str)] = &[
    (900_000, "Every 15 minutes"),
    (1_800_000, "Every 30 minutes"),
    (3_600_000, "Hourly"),
    (21_600_000, "Every 6 hours"),
    (86_400_000, "Daily"),
    (604_800_000, "Weekly"),
];

impl Schedule {
    pub fn read(server: &Server) -> Result<Self> {
        if let Some(data) = server
            .extra
            .get("backupAutomation")
            .or_else(|| server.extra.get("backupSettings"))
            .filter(|v| !v.is_null())
        {
            Ok(serde_json::from_value(data.clone())?)
        } else {
            Ok(Self::default())
        }
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            FREQUENCIES.iter().any(|(ms, _)| *ms == self.frequency)
                && self.hour < 24
                && self.minute < 60
                && self.day < 7,
            "Invalid backup schedule"
        );
        if let Some(policy) = &self.retention {
            policy.preview(&[], 0)?;
        }
        Ok(())
    }
    pub fn write(&self, server: &mut Server) -> Result<()> {
        self.validate()?;
        let data = server
            .extra
            .entry("backupAutomation".into())
            .or_insert_with(|| serde_json::json!({}));
        if !data.is_object() {
            *data = serde_json::json!({});
        }
        data.as_object_mut()
            .unwrap()
            .extend(serde_json::to_value(self)?.as_object().unwrap().clone());
        Ok(())
    }
    pub fn next(&self, now: DateTime<Local>) -> Result<Option<DateTime<Local>>> {
        if !self.enabled {
            return Ok(None);
        }
        self.validate()?;
        let last = self
            .last_run
            .as_ref()
            .map(|s| DateTime::parse_from_rfc3339(s).map(|d| d.with_timezone(&Local)))
            .transpose()?;
        if self.frequency < 86_400_000 {
            return Ok(Some(
                (last.unwrap_or(now) + Duration::milliseconds(self.frequency)).max(now),
            ));
        }
        for n in 0..=14 {
            let date = now
                .date_naive()
                .checked_add_days(Days::new(n))
                .context("Invalid date")?;
            if self.frequency == 604_800_000 && date.weekday().num_days_from_sunday() != self.day {
                continue;
            }
            if last.is_some_and(|d| d.date_naive() == date) {
                continue;
            }
            let nominal = date
                .and_hms_opt(self.hour, self.minute, 0)
                .context("Invalid time")?;
            if let Some(when) = Local
                .from_local_datetime(&nominal)
                .earliest()
                .filter(|d| *d >= now)
            {
                return Ok(Some(when));
            }
        }
        Ok(None)
    }
    pub fn policy(&self) -> Retention {
        self.retention.clone().unwrap_or(Retention {
            max_count: (self.retention_count > 0).then_some(self.retention_count),
            min_keep: 1,
            ..Default::default()
        })
    }
}

/// Capture exactly the revision advanced by this backup. Looking up a revision
/// again on the UI thread could accept a later, unrelated settings edit.
pub(crate) fn complete(
    profile: &Root,
    root: &Root,
    job: &Job,
    published: impl FnOnce(Option<String>, Server),
) -> Result<()> {
    let mut config = Server::load(root)?;
    let previous = config.stamp.clone();
    let (mut current, limits) = Schedule::resolve(profile, root, &config)?;
    let now = Local::now();
    current.last_run = Some(now.to_rfc3339());
    current.write(&mut config)?;
    limits.store(&mut config);
    config.save(root)?;
    let prune = || {
        let items = backup::list(root)?;
        let expired = current.policy().preview(&items, now.timestamp_millis())?;
        if !expired.is_empty() {
            backup::prune(root, &items, &expired, job)?;
        }
        Ok(())
    };
    let result = prune();
    // A retention failure leaves both the new archive and the clock on disk.
    published(previous, config);
    result
}
/// Initialising an interval on every tick would push its deadline into the
/// future indefinitely. Keep the deadline until settings or last_run change.
#[derive(Default)]
pub struct Timer {
    stamp: Option<serde_json::Value>,
    due: Option<DateTime<Local>>,
}
impl Timer {
    pub fn poll(&mut self, schedule: &Schedule, now: DateTime<Local>) -> Result<Option<Scope>> {
        let stamp = serde_json::to_value(schedule)?;
        if self.stamp.as_ref() != Some(&stamp) {
            self.due = schedule.next(now)?;
            self.stamp = Some(stamp);
        }
        if self.due.is_some_and(|due| now >= due) {
            let mut following = schedule.clone();
            following.last_run = Some(now.to_rfc3339());
            self.due = following.next(now)?;
            return Ok(Some(schedule.scope));
        }
        Ok(None)
    }
}

mod legacy;
pub(crate) mod limits;
