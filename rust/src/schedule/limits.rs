//! Shared retention policy input and presentation units.
use super::{Retention, Schedule, Server};
use serde::{Deserialize, Serialize};
pub(crate) const GIB: u64 = 1 << 30;
pub(crate) const DAY: u64 = 86_400_000;
const AGES: [u64; 3] = [DAY, 7 * DAY, 30 * DAY];

/// Keep the presentation units and inactive values across sessions. The
/// scheduler uses the actual byte and millisecond limits saved alongside them.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Limits {
    pub(crate) use_size: bool,
    pub(crate) size: u32,
    pub(crate) tb: bool,
    pub(crate) use_age: bool,
    pub(crate) age: u32,
    pub(crate) unit: usize,
    pub(crate) use_count: bool,
    pub(crate) count: u32,
    pub(crate) keep: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            use_size: false,
            size: 10,
            tb: false,
            use_age: false,
            age: 30,
            unit: 0,
            use_count: false,
            count: 14,
            keep: 1,
        }
    }
}

impl Limits {
    pub(crate) fn from_clock(schedule: &Schedule, config: &Server) -> Self {
        let mut draft = config
            .extra
            .get("backupAutomation")
            .and_then(|v| v.get("displayLimits"))
            .and_then(|v| serde_json::from_value::<Self>(v.clone()).ok())
            .filter(|d| d.unit < 3 && d.age > 0 && d.size > 0 && d.count > 0 && d.keep > 0)
            .unwrap_or_default();
        let policy = schedule.policy();
        draft.use_size = policy.max_size.is_some();
        // The default clock still enforces a 100-copy cap.
        draft.use_count = policy.max_count.is_some();
        draft.use_age = policy.max_age.is_some();
        draft.keep = policy.min_keep.max(1).min(u32::MAX as usize) as u32;
        if let Some(n) = policy.max_count.filter(|_| draft.use_count) {
            draft.count = n.min(u32::MAX as usize) as u32;
        }
        if let Some(n) = policy.max_size
            && n != draft.size_bytes()
        {
            draft.tb = n.is_multiple_of(1024 * GIB);
            draft.size = n
                .div_ceil(if draft.tb { 1024 * GIB } else { GIB })
                .min(u32::MAX as u64) as u32;
        }
        if let Some(n) = policy.max_age
            && n != draft.age_ms()
        {
            draft.unit = 0;
            draft.age = n.div_ceil(DAY).min(u32::MAX as u64) as u32;
        }
        draft
    }
    pub(crate) fn store(&self, cfg: &mut Server) {
        if let Some(data) = cfg
            .extra
            .get_mut("backupAutomation")
            .filter(|v| v.is_object())
        {
            data["displayLimits"] = serde_json::json!(self);
        }
    }
    pub(crate) fn age_ms(self) -> u64 {
        u64::from(self.age).saturating_mul(AGES[self.unit])
    }
    pub(crate) fn size_bytes(self) -> u64 {
        u64::from(self.size).saturating_mul(if self.tb { 1024 * GIB } else { GIB })
    }
    pub(crate) fn update_policy(self, old: Self, base: &Retention) -> Retention {
        // A legacy policy can have a finer unit. Preserve untouched values.
        Retention {
            max_count: self.use_count.then_some(self.count as usize),
            max_age: if !self.use_age {
                None
            } else if old.use_age && self.age_ms() == old.age_ms() {
                base.max_age
            } else {
                Some(self.age_ms())
            },
            max_size: if !self.use_size {
                None
            } else if old.use_size && self.size_bytes() == old.size_bytes() {
                base.max_size
            } else {
                Some(self.size_bytes())
            },
            min_keep: self.keep as usize,
        }
    }
    pub(crate) fn description(self) -> String {
        self.conditions("Remove automatic backups when")
    }
    pub(crate) fn conditions(self, intro: &str) -> String {
        let mut rules = vec![];
        if self.use_size {
            rules.push(format!(
                "total size exceeds {} {}",
                self.size,
                if self.tb { "TB" } else { "GB" }
            ));
        }
        if self.use_age {
            rules.push(format!(
                "backups are older than {} {}",
                self.age,
                ["days", "weeks", "months"][self.unit]
            ));
        }
        if self.use_count {
            rules.push(format!("more than {} backups exist", self.count));
        }
        let mut text = String::new();
        if !rules.is_empty() {
            text = format!("{intro} {}. ", rules.join(", OR "));
        }
        format!(
            "{text}At least {} recent backup{} will always be preserved.",
            self.keep,
            if self.keep == 1 { "" } else { "s" }
        )
    }
}
