//! Last verification for each server in this session. Navigation can
//! redisplay it after checking the ticket. No mutation depends on it.
use super::*;
use crate::diagnostics::scrub;
use chrono::{SecondsFormat, Utc};
use egui::Stroke;
use std::collections::VecDeque;

#[derive(Default)]
pub(in crate::desktop) struct Observations(VecDeque<Attempt>);

struct Attempt {
    ticket: Ticket,
    outcome: Outcome,
    time: String,
    report: Option<Arc<Summary>>,
    available: bool,
    expanded: bool,
}

pub(super) struct Difference {
    pub(super) label: String,
    history: String,
}

impl Difference {
    fn new(label: String, context: &str) -> Self {
        Self {
            history: format!("{label} ({context})"),
            label,
        }
    }
}

pub(super) struct Summary {
    revision: u64,
    pub(super) checked: usize,
    verified_at: chrono::DateTime<Utc>,
    pub(super) runtime_error: Option<String>,
    pub(super) differences: usize,
    pub(super) settings: usize,
    pub(super) rows: Vec<Difference>,
}

impl Summary {
    pub(super) fn needs_attention(&self) -> bool {
        self.differences > self.settings
    }

    pub(super) fn counts(&self) -> String {
        let count = |n, one, many| {
            let label = if n == 1 { one } else { many };
            format!("{} {label}", number(n as u64))
        };
        let mut text = format!("{} checked", count(self.checked, "file", "files"));
        if self.needs_attention() || self.settings == 0 {
            text.push_str(&format!(
                "  ·  {}",
                count(
                    self.differences - self.settings,
                    "difference",
                    "differences"
                )
            ));
        }
        if self.settings > 0 {
            text.push_str(&format!(
                "  ·  {}",
                count(self.settings, "local setting", "local settings")
            ));
        }
        text
    }

    pub(super) fn from_report(report: &Verification) -> Self {
        let mut summary = Self {
            revision: report.revision,
            checked: report.checked,
            verified_at: report.verified_at,
            runtime_error: report
                .runtime_error
                .as_deref()
                .map(|e| scrub(e).chars().take(2048).collect()),
            differences: report.absent.len()
                + report.modified.len()
                + usize::from(report.runtime_error.is_some()),
            settings: report.settings.len(),
            rows: Vec::new(),
        };
        let mut budget = 11 * 1024;
        if report.runtime_error.is_some() {
            let row = Difference::new(
                "Minecraft runtime — unavailable or changed".into(),
                "runtime",
            );
            budget -= row.history.len();
            summary.rows.push(row);
        }
        // Put actionable issues first, even with hundreds of rewritten config files.
        for (items, local, status) in [
            (&report.absent, false, "missing"),
            (&report.modified, false, "modified"),
            (&report.absent, true, "settings migrated"),
            (&report.modified, true, "local settings"),
        ] {
            for path in items
                .iter()
                .filter(|p| report.settings.contains(*p) == local)
            {
                if summary.rows.len() >= 64 {
                    return summary;
                }
                if path.len() > 1024 {
                    continue;
                }
                let row = Difference::new(
                    format!("{} — {status}", scrub(path)),
                    &format!("pack · {}", state::managed_role(path)),
                );
                if row.history.len() > budget {
                    return summary;
                }
                budget -= row.history.len();
                summary.rows.push(row);
            }
        }
        summary
    }
}

impl Observations {
    pub(super) fn record(
        &mut self,
        ticket: &Ticket,
        outcome: Outcome,
        report: Option<&Arc<Summary>>,
    ) {
        self.0.retain(|r| r.ticket.server_id != ticket.server_id);
        self.0.push_front(Attempt {
            ticket: ticket.clone(),
            outcome,
            time: report
                .map_or_else(Utc::now, |r| r.verified_at)
                .to_rfc3339_opts(SecondsFormat::Millis, true),
            report: report.cloned(),
            available: ticket.outcome == outcome
                && (outcome != Outcome::Completed || report.is_some()),
            expanded: false,
        });
        self.0.truncate(128);
    }
    fn get(&mut self, item: &Instance) -> Option<&mut Attempt> {
        self.0
            .iter_mut()
            .find(|r| r.ticket.server_id == item.id && r.ticket.path == item.path)
    }
    pub(super) fn reopen(&mut self, profile: &Root, item: &Instance) {
        if let Some(last) = self.get(item) {
            last.recheck(profile);
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui, profile: &Root, item: &Instance) {
        let Some(last) = self.get(item) else { return };
        Frame::new()
            .fill(MP_CARD)
            .stroke(Stroke::new(1_f32, MP_BORDER))
            .inner_margin(Margin {
                top: 13,
                bottom: 12,
                left: 16,
                right: 16,
            })
            .corner_radius(12)
            .shadow(egui::Shadow {
                offset: [0, 8],
                blur: 26,
                spread: 0,
                color: Color32::from_black_alpha(41),
            })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                last.draw(ui, profile);
            });
        ui.add_space(16.);
    }
}

fn line(ui: &mut Ui, text: &str, color: Color32) {
    ui.add_space(6.);
    let h = lines_height(ui, ui.available_width(), text, regular(14.4), 21.6);
    let rect = row(ui, h);
    paragraph(ui, rect, text, regular(14.4), color, 21.6, false);
}

impl Attempt {
    fn recheck(&mut self, profile: &Root) {
        self.expanded = false;
        self.available = self.ticket.outcome == self.outcome
            && (self.outcome != Outcome::Completed || self.report.is_some())
            && self.ticket.check(profile).is_ok();
    }
    fn draw(&mut self, ui: &mut Ui, profile: &Root) {
        let top = row(ui, 40.);
        let heading = if self.available && self.outcome == Outcome::Completed {
            "Last verification"
        } else {
            "Last verification attempt"
        };
        let title = left(ui, top.left_center(), heading, bold(17.), WHITE);
        let when = super::lifecycle::date(&self.time);
        left(
            ui,
            title.right_center() + vec2(15., 0.),
            when,
            regular(14.),
            MUTED,
        );
        if !self.available {
            line(ui, "The saved result could not be read.", WARN);
            if pack_button(
                ui,
                at(top.right() - 115., top.top(), 115., 39.),
                "Retry",
                false,
                true,
            ) {
                self.recheck(profile);
            }
            return;
        }
        if let Some(report) = &self.report {
            let details = at(top.right() - 153., top.top(), 153., 39.);
            if pack_button(
                ui,
                details,
                if self.expanded {
                    "Hide details"
                } else {
                    "Show details"
                },
                false,
                true,
            ) {
                self.expanded = !self.expanded;
            }
            let n = report.differences;
            line(
                ui,
                &report.counts(),
                if report.needs_attention() { WARN } else { GOOD },
            );
            if self.expanded {
                line(ui, &format!("Job {}", self.ticket.id), MP_FADE);
                line(
                    ui,
                    &format!(
                        "Revision {}  ·  Run Verify again to check current files.",
                        report.revision
                    ),
                    DIM,
                );
                for difference in &report.rows {
                    line(ui, &difference.history, WHITE);
                }
                let shown = report.rows.len();
                if shown < n {
                    line(ui, &format!("Showing {shown} of {n} differences"), MP_FADE);
                }
            }
        } else {
            line(
                ui,
                match self.outcome {
                    Outcome::Pending => "Verification was still in progress.",
                    Outcome::Cancelled => "Verification was cancelled.",
                    Outcome::Failed => "Verification failed.",
                    _ => "Verification did not finish.",
                },
                WARN,
            );
        }
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_observation(&mut self, name: &str) -> Result<()> {
        self.fixture_lifecycle("pack-managed")?;
        let mut ticket = self
            .begin_operation(&self.selected()?.clone(), Purpose::Verify)?
            .finish(&self.profile.root, Outcome::Completed)?;
        ticket.id = "bb27c233-3501-4d41-ae8e-b8b222afa3dc".parse()?;
        let report = Verification {
            checked: 10,
            revision: 1,
            verified_at: "2026-12-18T12:30:00.000Z".parse()?,
            absent: vec!["mods/gone.jar".into()],
            modified: vec!["config/foo.txt".into()],
            ..Default::default()
        };
        let report = Arc::new(Summary::from_report(&report));
        self.verifications
            .record(&ticket, Outcome::Completed, Some(&report));
        if name == "pack-verification" {
            self.pack.checking = Some(report);
            self.fixture_completed(ticket);
        } else {
            self.pack.operation = None;
            self.verifications.0.front_mut().unwrap().expanded = name == "pack-differences";
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_settings_cannot_bury_a_broken_mod() {
        let mut report = Verification {
            checked: 152,
            ..Default::default()
        };
        report
            .modified
            .extend((0..150).map(|i| format!("config/{i}.toml")));
        report.settings.extend(report.modified.iter().cloned());
        let settings = Summary::from_report(&report);
        assert!(!settings.needs_attention());
        assert!(settings.counts().contains("150 local settings"));
        report.modified.push("mods/changed.jar".into());
        let summary = Summary::from_report(&report);
        assert!(summary.needs_attention());
        assert!(summary.counts().contains("1 difference"));
        assert_eq!(summary.rows[0].label, "mods/changed.jar — modified");
    }

    #[test]
    fn verification_views_preserve_names_and_share_the_same_bounded_results() {
        let mut report = Verification {
            runtime_error: Some("Authorization: Bearer example".into()),
            absent: vec![
                "mods/a (local copy).jar".into(),
                "mods/password=example.jar".into(),
            ],
            ..Default::default()
        };
        report
            .modified
            .extend((0..90).map(|i| format!("data/{i}.txt")));
        let summary = Summary::from_report(&report);
        assert_eq!(summary.differences, 93);
        assert_eq!(summary.rows.len(), 64);
        assert_eq!(summary.rows[1].label, "mods/a (local copy).jar — missing");
        assert!(
            summary.rows[1]
                .history
                .starts_with("mods/a (local copy).jar — missing (pack · ")
        );
        assert!(!summary.rows[2].label.contains("example"));
        assert!(!summary.runtime_error.unwrap().contains("example"));
    }
}
