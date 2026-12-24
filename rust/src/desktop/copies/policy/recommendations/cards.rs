//! Keep the suggested change and its effect together. Preview the same
//! retention rules used by the scheduler, including the protected minimum.
use super::*;

fn range_line(value: Limits) -> String {
    let mut rules = vec![];
    if value.use_count {
        rules.push(format!("{} backups", value.count));
    }
    if value.use_age {
        rules.push(format!("{} {}", value.age, AGE_UNITS[value.unit]));
    }
    if value.use_size {
        rules.push(format!(
            "{} {}",
            value.size,
            if value.tb { "TB" } else { "GB" }
        ));
    }
    rules.join("  ·  ")
}

fn impact(app: &Desktop, next: Limits) -> Result<String> {
    let policy = next.update_policy(app.copies.limits, &app.server.clock.policy());
    let removed = policy.preview(&app.copies.items, Local::now().timestamp_millis())?;
    Ok(match removed.len() {
        0 => "Keeps all current backups".into(),
        1 => "Would remove 1 backup".into(),
        n => format!("Would remove {n} backups"),
    })
}

impl Report {
    pub(in crate::desktop::copies) fn show(
        &self,
        app: &mut Desktop,
        ui: &mut Ui,
        enabled: bool,
    ) -> Result<()> {
        let title = row(ui, 62.);
        left(ui, title.left_center(), "Suggestions", bold(20.), WHITE);
        if self.count == 0 {
            end(
                ui,
                title.right_center(),
                "No backups to analyze yet.",
                regular(15.),
                DIM,
            );
            return Ok(());
        }
        let description = format!(
            "{} eligible  ·  {}  ·  {}",
            self.count,
            bytes(self.size),
            self.trend
        );
        let stats = end(ui, title.right_center(), description, regular(15.), DIM);
        let [score, storage, balance, usage] = self.score.map(|n| (n * 100.).round());
        let hint = format!(
            "{}\nEstimated cleanup score {score}%\nStorage {storage}%   Balance {balance}%   Usage {usage}%\nSpace used relative to target {:.0}%",
            self.frequency,
            self.utilization * 100.
        );
        ui.interact(
            stats,
            ui.id().with("policy-estimates"),
            egui::Sense::hover(),
        )
        .on_hover_text(hint);
        for tip in &self.tips {
            ui.push_id(tip.title, |ui| -> Result<()> {
                let line = tile(ui, if tip.next.is_some() { 142. } else { 104. });
                let (icon, color) = match tip.severity {
                    Severity::Warning => (Icon::TriangleAlert, WARN),
                    Severity::Advisory => (Icon::Lightbulb, LIGHT),
                    Severity::Info => (Icon::Info, GOOD),
                };
                let p = line.min + vec2(11., 14.);
                glyph(ui, p, icon, 20., color);
                let title = left(ui, p + vec2(20., 0.), tip.title, bold(17.), WHITE);
                ui.interact(title, ui.id().with("explanation"), egui::Sense::hover())
                    .on_hover_text(format!("{}\n{}", tip.action, tip.impact));
                let dismiss = at(line.right() - 91., line.top() - 3., 91., 36.);
                if pack_button(ui, dismiss, "Dismiss", false, enabled) {
                    let mut cfg = app.server.config.clone();
                    let ignored = cfg
                        .extra
                        .entry("dismissedBackupRecommendations".into())
                        .or_insert_with(|| serde_json::json!({}));
                    ensure!(ignored.is_object(), "Invalid recommendation history");
                    ignored[tip.title] = tip.target.into();
                    app.server.config = app.hub.save(&app.id(), &cfg, None)?;
                }
                let detail = at(line.left(), line.top() + 34., line.width(), 27.);
                truncate(ui, detail, &tip.detail, regular(15.), DIM, Align::Min);
                ui.interact(detail, ui.id().with("tip-detail"), egui::Sense::hover())
                    .on_hover_text(&tip.detail);
                if let Some(next) = tip.next {
                    let target = format!(
                        "Set to {} {}",
                        tip.target,
                        if tip.unit.is_empty() {
                            "backups"
                        } else {
                            tip.unit
                        }
                    );
                    let note = impact(app, next)?;
                    left(
                        ui,
                        line.left_bottom() - vec2(0., 18.),
                        note,
                        medium(15.),
                        LIGHT,
                    );
                    if pack_button(
                        ui,
                        at(line.right() - 196., line.bottom() - 38., 196., 40.),
                        &target,
                        false,
                        enabled,
                    ) {
                        app.set_limits(next)?;
                    }
                }
                Ok(())
            })
            .inner?;
            row(ui, 9.);
        }
        let line = row(ui, 58.);
        left(ui, line.left_center(), "Cleanup presets", bold(19.), WHITE);
        end(
            ui,
            line.right_center(),
            "Applied at the next cleanup",
            regular(15.),
            DIM,
        );
        for (name, rule) in ["Conservative", "Balanced", "Aggressive"]
            .into_iter()
            .zip(self.presets)
        {
            let line = tile(ui, 119.);
            left(ui, line.min + vec2(0., 11.), name, bold(17.), WHITE);
            left(
                ui,
                line.min + vec2(0., 41.),
                range_line(rule),
                regular(15.),
                DIM,
            );
            let note = impact(app, rule)?;
            left(
                ui,
                line.min + vec2(0., 69.),
                &note,
                medium(15.),
                if note.starts_with("Would") {
                    WARN
                } else {
                    GOOD
                },
            );
            let selected = app.copies.limits == rule;
            let label = if selected {
                "Current preset".into()
            } else {
                format!("Use {}", name.to_lowercase())
            };
            if pack_button(
                ui,
                at(line.right() - 189., line.center().y - 21., 189., 42.),
                &label,
                false,
                enabled && !selected,
            ) {
                app.set_limits(rule)?;
            }
            row(ui, 9.);
        }
        Ok(())
    }
}
