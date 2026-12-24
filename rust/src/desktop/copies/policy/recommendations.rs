//! The recommendation thresholds, score and presets match the existing
//! retention-optimization module. A suggestion only edits the schedule.
use super::*;

mod cards;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Severity {
    Warning,
    Advisory,
    Info,
}
struct Tip {
    title: &'static str,
    detail: String,
    action: &'static str,
    impact: String,
    target: u32,
    unit: &'static str,
    next: Option<Limits>,
    severity: Severity,
}
const AGE_UNITS: [&str; 3] = ["days", "weeks", "months"];

pub(super) struct Report {
    score: [f64; 4],
    trend: &'static str,
    frequency: &'static str,
    tips: Vec<Tip>,
    presets: [Limits; 3],
    utilization: f64,
    count: usize,
    size: u64,
}

fn density(items: &[Backup]) -> f64 {
    let span = items
        .first()
        .zip(items.last())
        .map_or(1, |(a, b)| a.timestamp.abs_diff(b.timestamp).max(1));
    items.len() as f64 / span as f64
}

impl Report {
    pub(super) fn build(items: &[Backup], limits: Limits, cfg: &Server) -> Self {
        // The inventory is ordered by descending timestamp.
        let n = items.len();
        let size = total(items);
        let gb = size as f64 / GIB as f64;
        let average = gb / n.max(1) as f64;
        let age = items.last().map_or(0, |b| {
            Local::now()
                .timestamp_millis()
                .saturating_sub(b.timestamp)
                .max(0) as u64
        });
        let interval = items.first().zip(items.last()).map_or(0, |(a, b)| {
            a.timestamp.abs_diff(b.timestamp) / n.saturating_sub(1).max(1) as u64
        });
        let (frequency, pattern, days) = match interval {
            _ if n < 2 => ("Unknown frequency", "irregular", 120),
            1..=3_600_000 => ("Very Frequent (< 1 hour)", "very frequent", 14),
            3_600_001..=86_400_000 => ("Frequent (< 1 day)", "frequent", 30),
            86_400_001..=604_800_000 => ("Daily (1-7 days)", "daily", 45),
            604_800_001..=2_419_200_000 => ("Weekly (1-4 weeks)", "weekly", 60),
            2_419_200_001..=7_776_000_000 => ("Infrequent (> 1 month)", "infrequent", 90),
            _ => ("Irregular", "irregular", 120),
        };
        let trend = if n >= 4 {
            let (recent, older) = items.split_at(n.div_ceil(2));
            let ratio = density(recent) / density(older);
            if ratio > 1.2 {
                "Growing"
            } else if ratio < 0.8 {
                "Shrinking"
            } else {
                "Stable"
            }
        } else {
            "Stable"
        };
        let base = if limits.use_size {
            limits.size_bytes() as f64 / GIB as f64
        } else {
            (average * 20.).max(5.)
        };
        let utilization = (gb / base).min(1.5);
        let count_pressure = n as f64 / limits.count.max(1) as f64;
        let age_pressure = age as f64 / limits.age_ms().max(1) as f64;
        let mut active = 0;
        let mut sum = 0.;
        for (on, v) in [
            (limits.use_size, utilization),
            (limits.use_age, age_pressure),
            (limits.use_count, count_pressure),
        ] {
            if on {
                active += 1;
                sum += v.min(1.);
            }
        }
        let storage = (1. - utilization).max(0.);
        let balance = (active as f64 / 3.)
            * if active == 1 && n >= 2 && days != 90 {
                0.6
            } else {
                1.
            };
        let usage = if active > 0 {
            1. - sum / active as f64
        } else {
            0.
        };
        let score = if n > 0 {
            [(storage + balance + usage) / 3., storage, balance, usage]
        } else {
            [0.; 4]
        };
        let mut tips = vec![];
        if !limits.use_size && gb > 10. {
            let size = (gb * 0.8).ceil().max(5.) as u32;
            tips.push(Tip {
                title: "Enable size-based retention",
                detail: "Set a cap to limit how much space backups use.".into(),
                action: "Enable size retention and set a cap to keep storage predictable.",
                impact: format!("Keeps total storage near {size} GB (avg backup ~{average:.1} GB)"),
                target: size,
                unit: "GB",
                next: Some(Limits {
                    use_size: true,
                    tb: false,
                    size,
                    ..limits
                }),
                severity: Severity::Warning,
            });
        } else if limits.use_size && utilization >= 0.9 {
            // Scale the displayed unit once. A GiB value labelled TB would grow the policy 1024-fold.
            let size = (limits.size as f64 * 1.2).ceil() as u32;
            tips.push(Tip {
                title: if utilization > 1. {
                    "Over the backup size limit"
                } else if utilization >= 1. {
                    "At the backup size limit"
                } else {
                    "Size limit nearly reached"
                },
                detail: "Raise the size limit to keep more history.".into(),
                action: "Raise the size limit or enable additional retention rules.",
                impact: "Avoids future backup failures due to full storage.".into(),
                target: size,
                unit: if limits.tb { "TB" } else { "GB" },
                next: Some(Limits { size, ..limits }),
                severity: Severity::Warning,
            });
        }
        if !limits.use_count && n > 20 {
            let count = (n as f64 * 0.7).ceil().max(10.) as u32;
            tips.push(Tip {
                title: "Enable count-based retention",
                detail: format!("Backups are {pattern}. Keep just the newest copies."),
                action: "Enable count retention and cap the number of stored backups.",
                impact: format!("Keeps roughly the newest {count} backups automatically."),
                target: count,
                unit: "",
                next: Some(Limits {
                    use_count: true,
                    count,
                    ..limits
                }),
                severity: if days <= 30 {
                    Severity::Warning
                } else {
                    Severity::Advisory
                },
            });
        } else if limits.use_count && count_pressure >= 0.9 {
            let count = (limits.count as f64 * 1.2).ceil() as u32;
            tips.push(Tip {
                title: if count_pressure > 1. {
                    "Over the backup count limit"
                } else if count_pressure >= 1. {
                    "At the backup count limit"
                } else {
                    "Backup count limit nearly reached"
                },
                detail: "Raise the limit to keep more of your older backups.".into(),
                action: "Increase the count limit or enable size/age rules to balance storage.",
                impact: "Provides breathing room so automatic cleanup is less aggressive.".into(),
                target: count,
                unit: "",
                next: Some(Limits { count, ..limits }),
                severity: Severity::Advisory,
            });
        }
        if !limits.use_age && age > 120 * DAY {
            tips.push(Tip {
                title: "Enable age-based retention",
                detail: "Set an age limit to remove older backups.".into(),
                action: "Enable age retention so backups older than the limit are removed.",
                impact: format!(
                    "Backups older than about {days} days will be cleaned up automatically."
                ),
                target: days,
                unit: "days",
                next: Some(Limits {
                    use_age: true,
                    age: days,
                    unit: 0,
                    ..limits
                }),
                severity: Severity::Advisory,
            });
        } else if limits.use_age && age_pressure >= 0.9 {
            let age = (limits.age as f64 * 1.25).ceil() as u32;
            tips.push(Tip {
                title: "Age limit approaching",
                detail: "Extend the age limit to keep older backups.".into(),
                action: "Increase the age limit or rely on other retention policies.",
                impact: "Retains historical backups a bit longer when needed.".into(),
                target: age,
                unit: AGE_UNITS[limits.unit],
                next: Some(Limits { age, ..limits }),
                severity: Severity::Info,
            });
        }
        if tips.is_empty()
            && let Some(latest) = items.first()
        {
            let current = Local::now()
                .timestamp_millis()
                .saturating_sub(latest.timestamp)
                < DAY as i64;
            tips.push(Tip {
                title: "Retention policies look good",
                detail: if current {
                    "Retention policies look healthy and backups are current."
                } else {
                    "Retention policies look healthy, but ensure backups continue on schedule."
                }
                .into(),
                action: "Review again after major storage or schedule changes.",
                impact: "No immediate action required.".into(),
                target: 0,
                unit: "",
                next: None,
                severity: Severity::Info,
            });
        }
        let ignored = cfg.extra.get("dismissedBackupRecommendations");
        tips.retain(|tip| {
            !ignored.is_some_and(|v| v[tip.title].as_u64() == Some(u64::from(tip.target)))
        });
        let baseline = n.max(12) as f64;
        let cap = (gb * 0.85).ceil().max((average * 8.).ceil()).max(10.);
        let presets = [
            Limits {
                use_count: true,
                count: (baseline * 0.8).round().max(15.) as u32,
                use_size: limits.use_size || gb > 50.,
                size: limits.size.max(if limits.tb {
                    (cap / 1024.).ceil() as u32
                } else {
                    cap as u32
                }),
                ..limits
            },
            Limits {
                use_count: true,
                count: (baseline * 0.6).round().max(8.) as u32,
                use_size: true,
                size: (cap * 0.8).round().max(8.) as u32,
                tb: false,
                use_age: true,
                age: 90,
                unit: 0,
                ..limits
            },
            Limits {
                use_count: true,
                count: (baseline * 0.4).round().max(4.) as u32,
                use_size: true,
                size: (gb * 0.6).ceil().max((average * 4.).ceil()).max(5.) as u32,
                tb: false,
                use_age: true,
                age: 45,
                unit: 0,
                ..limits
            },
        ];
        Self {
            score,
            trend,
            frequency,
            tips,
            presets,
            utilization,
            count: n,
            size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn archive(timestamp: i64, size: u64) -> Backup {
        Backup {
            revision: String::new(),
            name: "archive.zip".into(),
            scope: Scope::World,
            size,
            timestamp,
            automatic: true,
            trigger: "auto".into(),
        }
    }

    #[test]
    fn suggested_actions_keep_the_displayed_unit_and_change_only_one_rule() {
        let now = Local::now().timestamp_millis();
        let items = (0..8)
            .map(|i| archive(now - (84 + i) * DAY as i64, 256 * GIB))
            .collect::<Vec<_>>();
        let limits = Limits {
            use_size: true,
            size: 2,
            tb: true,
            use_age: true,
            age: 3,
            unit: 2,
            ..Default::default()
        };
        let report = Report::build(&items, limits, &Server::default());
        assert_eq!(report.tips.len(), 2);
        assert_eq!(report.tips[0].unit, "TB");
        assert_eq!(report.tips[0].next, Some(Limits { size: 3, ..limits }));
        assert_eq!(report.tips[1].unit, "months");
        assert_eq!(report.tips[1].next, Some(Limits { age: 4, ..limits }));
        assert_eq!(report.presets[0].size_bytes(), 2 * 1024 * GIB);
    }
    #[test]
    fn healthy_and_empty_inventories_have_no_applicable_actions() {
        let now = Local::now().timestamp_millis();
        let items = [archive(now, 3 * GIB)];
        let report = Report::build(&items, Limits::default(), &Server::default());
        assert_eq!(report.frequency, "Unknown frequency");
        assert_eq!(report.tips.len(), 1);
        assert_eq!(report.tips[0].next, None);
        assert!(report.tips[0].detail.ends_with("backups are current."));
        let empty = Report::build(&[], Limits::default(), &Server::default());
        assert!(empty.tips.is_empty());
    }

    #[test]
    fn settings_and_score_match_the_original_three_archive_workload() {
        let now = Local::now().timestamp_millis();
        let items = (1..=3)
            .map(|i| Backup {
                revision: String::new(),
                name: format!("{i}.zip"),
                scope: Scope::World,
                size: 100 * i * 1024 * 1024,
                timestamp: now - (i * DAY) as i64,
                automatic: true,
                trigger: "auto".into(),
            })
            .collect::<Vec<_>>();
        let report = Report::build(
            &items,
            Limits {
                use_count: true,
                count: 2,
                ..Default::default()
            },
            &Server::default(),
        );
        assert!((report.score[0] - 0.3609375).abs() < 1e-9);
        assert_eq!(report.tips.len(), 1);
        assert_eq!(report.tips[0].target, 3);
        assert_eq!(report.presets.map(|p| p.count), [15, 8, 5]);
        assert_eq!(report.presets.map(|p| p.size), [10, 8, 5]);
        assert_eq!(report.presets.map(|p| p.age), [30, 90, 45]);
    }
}
