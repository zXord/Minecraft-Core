use super::*;

#[derive(Clone, Copy)]
enum Action {
    Details,
    Back,
    Continue,
    Update,
    Disable,
    Close,
}

impl Desktop {
    pub(in crate::desktop) fn show_compatibility(&mut self, ctx: &Context) {
        let check = &self.friend.compatibility;
        if self.busy()
            || self.confirm.is_some()
            || self.preferences.open
            || self.recovery.is_some()
            || !check.visible
            || !matches!(self.page, Page::Mods | Page::Play)
            || self.kind() != Some(Kind::Client)
            || self.friend.matching()
        {
            return;
        }
        let Some(report) = check.report.as_ref() else {
            return;
        };
        let enabled = !self.hub.active(&self.id());
        let event = compatibility_dialog(
            ctx,
            report,
            check.previous.as_deref(),
            enabled,
            check.details,
        );
        let Some(action) = event else {
            return;
        };
        let check = &mut self.friend.compatibility;
        match action {
            Action::Details => check.details = true,
            Action::Back => check.details = false,
            Action::Close => check.visible = false,
            Action::Continue => {
                check.visible = false;
                check.continued = true;
            }
            Action::Update | Action::Disable => {
                check.visible = false;
                let outcome = self.change_personal_mods(matches!(action, Action::Disable));
                self.handle(outcome);
            }
        }
    }
}

fn compatibility_dialog(
    ctx: &Context,
    report: &Review,
    previous: Option<&str>,
    writable: bool,
    details: bool,
) -> Option<Action> {
    let updates = report.updates.len();
    let incompatible = report.incompatible.len();
    let unknown = report.unknown.len() + report.errors.len();
    let categories = [updates, incompatible, unknown]
        .into_iter()
        .filter(|n| *n > 0)
        .count();
    let summary_height = 202. + (categories.max(1) as f32) * 74.;
    let height = if details { 582. } else { summary_height };
    let size = vec2(632., height.min(ctx.content_rect().height() - 48.));
    let name = if details {
        "personal-mods"
    } else {
        "compatibility-summary"
    };
    let (closed, event) = overlay(ctx, name, size, 166, |ui, r| {
        surface(ui, r, 16, PANEL, Stroke::new(1_f32, BORDER));
        let inset = r.shrink(25.);
        let p = inset.min + vec2(0., 15.);
        let mc = &report.target.minecraft_version;
        let target = if let Some(old) = previous.filter(|v| *v != mc) {
            format!("Minecraft {old} → {mc}")
        } else {
            format!("Minecraft {mc}")
        };
        let title = if details {
            "Mod compatibility"
        } else {
            "Review client mods"
        };
        left(ui, p, title, bold(24.), WHITE);
        let sub = at(p.x, p.y + 21., inset.width() - 38., 24.);
        truncate(ui, sub, &target, regular(16.), MUTED, Align::Min);
        if close_button(ui, at(inset.right() - 34., r.top() + 20., 36., 36.), true) {
            return Some(Action::Close);
        }
        let body = at(
            inset.left(),
            r.top() + 99.,
            inset.width(),
            r.height() - 185.,
        );
        let result = scroll_box(ui, body, name, |ui| {
            if details {
                detail_rows(ui, report);
                return None;
            }
            if categories == 0 {
                let done = row(ui, 66.);
                left(
                    ui,
                    done.left_center(),
                    "All checked mods are compatible.",
                    medium(17.),
                    GOOD,
                );
            }
            for (n, label, tint, choice) in [
                (
                    incompatible,
                    "Incompatible mods",
                    ERROR,
                    Some(("Disable incompatible", Action::Disable)),
                ),
                (
                    updates,
                    "Updates available",
                    GOOD,
                    Some(("Update mods", Action::Update)),
                ),
                (unknown, "Compatibility unknown", WARN, None),
            ] {
                if n == 0 {
                    continue;
                }
                let row_box = row(ui, 63.);
                surface(ui, row_box, 9, DARK, Stroke::NONE);
                mid(
                    ui,
                    row_box.left_center() + vec2(39., 0.),
                    n.to_string(),
                    bold(21.),
                    tint,
                );
                left(
                    ui,
                    row_box.left_center() + vec2(74., 0.),
                    label,
                    medium(16.),
                    WHITE,
                );
                if let Some((button, event)) = choice {
                    if pack_button(
                        ui,
                        at(row_box.right() - 205., row_box.center().y - 20., 192., 40.),
                        button,
                        matches!(event, Action::Update),
                        writable,
                    ) {
                        return Some(event);
                    }
                } else {
                    end(
                        ui,
                        row_box.right_center() - vec2(22., 0.),
                        "Check manually",
                        regular(15.),
                        MUTED,
                    );
                }
                row(ui, 11.);
            }
            None
        });
        if result.is_some() {
            return result;
        }
        let y = inset.bottom() - 42.;
        if pack_button(
            ui,
            at(inset.left(), y, 150., 42.),
            if details { "Back" } else { "View Details" },
            false,
            true,
        ) {
            return Some(if details {
                Action::Back
            } else {
                Action::Details
            });
        }
        if pack_button(
            ui,
            at(inset.right() - 198., y, 198., 42.),
            if categories == 0 {
                "Done"
            } else {
                "Continue Anyway"
            },
            categories == 0,
            true,
        ) {
            return Some(Action::Continue);
        }
        None
    });
    event.or_else(|| closed.then_some(if details { Action::Back } else { Action::Close }))
}
fn detail_rows(ui: &mut Ui, report: &Review) {
    let mc = &report.target.minecraft_version;
    for (key, label, n, tint) in [
        (2, "Incompatible Mods", report.incompatible.len(), ERROR),
        (1, "Updates", report.updates.len(), LIGHT),
        (3, "Unknown Compatibility", report.unknown.len(), WARN),
        (4, "Couldn’t check", report.errors.len(), WARN),
        (0, "Compatible Mods", report.compatible.len(), GOOD),
    ] {
        if n == 0 {
            continue;
        }
        let group = row(ui, 39.);
        surface(ui, group, 7, DARK, Stroke::NONE);
        left(
            ui,
            group.left_center() + vec2(13., 0.),
            format!("{label} ({n})"),
            medium(16.),
            tint,
        );
        for j in 0..n {
            let r = row(ui, 45.);
            if !ui.is_rect_visible(r) {
                continue;
            }
            let (item, reason) = match key {
                0 => (&report.compatible[j], "Compatible".to_owned()),
                1 => (
                    &report.updates[j].0,
                    format!("Update to {}", report.updates[j].1.number),
                ),
                2 => (
                    &report.incompatible[j],
                    format!("No version for Minecraft {mc}"),
                ),
                3 => (&report.unknown[j], "Missing project ID".to_owned()),
                _ => (
                    &report.errors[j].0,
                    crate::diagnostics::scrub(&report.errors[j].1),
                ),
            };
            let mut title = r.shrink2(vec2(12., 0.));
            let mut note = title;
            title.max.x = r.center().x - 15.;
            note.min.x = title.right() + 15.;
            truncate(ui, title, &item.name, medium(15.), WHITE, Align::Min);
            truncate(ui, note, &reason, regular(14.5), DIM, Align::Max);
            ui.interact(r, ui.id().with((key, j)), egui::Sense::hover())
                .on_hover_text(format!("{}\n{reason}", item.file));
        }
        row(ui, 10.);
    }
}
