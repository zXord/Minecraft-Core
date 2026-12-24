//! The old profile stored display units under a Base64 key per server.
//! The timer belongs to the server folder in both formats. Read the original
//! settings without changing either file until an ordinary save takes place.
use super::{Root, Schedule, Server, limits::Limits};
use crate::storage::read_or_default;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

const UNITS: [&str; 3] = ["days", "weeks", "months"];

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct DisplaySettings {
    size_retention_enabled: Option<bool>,
    max_size_value: Option<u32>,
    max_size_unit: Option<String>,
    age_retention_enabled: Option<bool>,
    max_age_value: Option<u32>,
    max_age_unit: Option<String>,
    count_retention_enabled: Option<bool>,
    max_count_value: Option<u32>,
}

impl Limits {
    pub(crate) fn display_settings(self) -> Value {
        json!({
            "sizeRetentionEnabled":self.use_size,"maxSizeValue":self.size,"maxSizeUnit":if self.tb{"TB"}else{"GB"},
            "ageRetentionEnabled":self.use_age,"maxAgeValue":self.age,"maxAgeUnit":UNITS[self.unit],
            "countRetentionEnabled":self.use_count,"maxCountValue":self.count
        })
    }
    pub(crate) fn with_settings(self, input: &Value) -> Result<Self> {
        ensure!(input.is_object(), "Invalid retention settings");
        let settings: DisplaySettings = serde_json::from_value(input.clone())?;
        let mut limits = self;
        limits.use_size = settings.size_retention_enabled.unwrap_or(limits.use_size);
        limits.use_age = settings.age_retention_enabled.unwrap_or(limits.use_age);
        limits.use_count = settings.count_retention_enabled.unwrap_or(limits.use_count);
        limits.size = settings.max_size_value.unwrap_or(limits.size);
        limits.age = settings.max_age_value.unwrap_or(limits.age);
        limits.count = settings.max_count_value.unwrap_or(limits.count);
        if let Some(unit) = settings.max_size_unit {
            ensure!(matches!(unit.as_str(), "GB" | "TB"), "Invalid size unit");
            limits.tb = unit == "TB";
        }
        if let Some(unit) = settings.max_age_unit {
            limits.unit = UNITS
                .iter()
                .position(|s| *s == unit)
                .context("Invalid age unit")?;
        }
        ensure!(
            limits.size > 0 && limits.count > 0 && limits.age > 0,
            "Choose positive backup limits"
        );
        Ok(limits)
    }
}

fn original_settings(profile: &Root, path: &Path) -> Result<Option<Value>> {
    let data: Value = read_or_default(&profile.child("config/minecraft-core-config.json")?)?;
    let Some(map) = data.as_object() else {
        return Ok(None);
    };
    let path = path.to_str().context("Invalid server path")?;
    let key = format!("retentionSettings_{}", STANDARD.encode(path));
    if let Some(value) = map.get(&key) {
        return Ok(Some(value.clone()));
    }
    // Windows canonicalization can normalize case and separators. Never
    // match by server name alone or apply a different folder's rules.
    let normalized = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let expected = normalized(path);
    let mut found = None;
    for (key, value) in map {
        let Some(bytes) = key
            .strip_prefix("retentionSettings_")
            .and_then(|v| STANDARD.decode(v).ok())
        else {
            continue;
        };
        if std::str::from_utf8(&bytes).is_ok_and(|s| normalized(s) == expected) {
            ensure!(
                found.is_none(),
                "Several retention policies match this server"
            );
            found = Some(value.clone());
        }
    }
    Ok(found)
}

impl Schedule {
    pub(crate) fn resolve(profile: &Root, root: &Root, cfg: &Server) -> Result<(Self, Limits)> {
        let mut clock = Self::read(cfg)?;
        if clock.retention.is_some()
            || cfg
                .extra
                .get("backupAutomation")
                .is_some_and(|s| s["displayLimits"].is_object())
        {
            let limits = Limits::from_clock(&clock, cfg);
            return Ok((clock, limits));
        }
        // The original scheduled cleaner stopped enforcing old low counts.
        // Explicit advanced count limits, including small ones, still win.
        if (1..50).contains(&clock.retention_count) {
            clock.retention_count = 100;
        }
        if let Some(settings) = original_settings(profile, root.path())? {
            let mut limits = Limits::default().with_settings(&settings)?;
            if limits.use_age || limits.use_size || limits.use_count {
                clock.retention = Some(limits.update_policy(Limits::default(), &clock.policy()));
            } else if let Some(cap) = clock.policy().max_count {
                limits.use_count = true;
                limits.count = cap.min(u32::MAX as usize) as u32;
            }
            return Ok((clock, limits));
        }
        let limits = Limits::from_clock(&clock, cfg);
        Ok((clock, limits))
    }
}
