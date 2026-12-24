use super::*;
use crate::schedule::limits::{DAY, GIB};
mod recommendations;

impl Limits {
    fn active(self) -> bool {
        self.use_age || self.use_count || self.use_size
    }
    fn controls(&mut self, ui: &mut Ui, r: Rect, enabled: bool) {
        let w = (r.width() - 32.) / 3.;
        let cell = |i: usize| r.left_top() + vec2(i as f32 * (w + 16.), 0.);
        for (i, (label, tick, amount, max)) in [
            ("Total size", &mut self.use_size, &mut self.size, 1000),
            ("Maximum age", &mut self.use_age, &mut self.age, 365),
            ("Backup count", &mut self.use_count, &mut self.count, 100),
        ]
        .into_iter()
        .enumerate()
        {
            let p = cell(i);
            toggle(ui, at(p.x, p.y, w, 33.), label, tick, enabled, 16.);
            let input = box_input(*tick && enabled, 16.);
            let field = at(p.x, p.y + 38., w - 104., 40.);
            input.number(ui, field, amount, 1..=max);
            let unit = at(field.right() + 8., field.top(), 96., 40.);
            match i {
                0 => {
                    let sizes = ["GB", "TB"];
                    if let Some(next) = dropdown(
                        ui,
                        unit,
                        sizes[usize::from(self.tb)],
                        &sizes,
                        input.enabled,
                        15.,
                    ) {
                        self.tb = next == 1;
                    }
                }
                1 => {
                    let units = ["Days", "Weeks", "Months"];
                    if let Some(next) =
                        dropdown(ui, unit, units[self.unit], &units, input.enabled, 15.)
                    {
                        self.unit = next;
                    }
                }
                _ => {
                    left(ui, unit.left_center(), "backups", regular(15.), MUTED);
                }
            }
        }
        let p = r.min + vec2(0., 107.);
        let start = left(ui, p, "Always keep the newest", medium(16.), DIM);
        let field = at(start.right() + 12., p.y - 19., 85., 38.);
        box_input(enabled, 16.).number(ui, field, &mut self.keep, 1..=10);
        left(
            ui,
            field.right_center() + vec2(11., 0.),
            if self.keep == 1 { "backup" } else { "backups" },
            regular(16.),
            DIM,
        );
        if self.use_count && self.keep > self.count {
            end(
                ui,
                pos2(r.right(), p.y),
                "Minimum overrides count",
                regular(14.),
                WARN,
            );
        }
    }
}

impl Desktop {
    pub(super) fn set_limits(&mut self, next: Limits) -> Result<()> {
        let old = self.copies.limits;
        if next == old {
            return Ok(());
        }
        let original = self.server.clock.clone();
        self.copies.limits = next;
        self.server.clock.retention = Some(next.update_policy(old, &original.policy()));
        if let Err(e) = self.save_schedule() {
            self.server.clock = original;
            self.copies.limits = old;
            return Err(e);
        }
        self.copies.preview = None;
        self.copies.status = Some(("Cleanup settings saved".into(), Instant::now()));
        Ok(())
    }

    pub(super) fn retention_ui(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = !self.busy();
        let r = tile(ui, 287.);
        let top = r.left_top() + vec2(0., 20.);
        left(ui, top, "Automatic cleanup", bold(20.), WHITE);
        let button = at(r.right() - 165., r.top(), 165., 41.);
        let label = if self.copies.optimize {
            "Hide suggestions"
        } else {
            "Suggestions"
        };
        if pack_button(ui, button, label, false, enabled) {
            self.copies.optimize = !self.copies.optimize;
        }
        left(
            ui,
            top + vec2(0., 30.),
            "Only automatic backups count. Manual backups and restore points stay.",
            regular(15.),
            DIM,
        );
        let mut limits = self.copies.limits;
        limits.controls(ui, at(r.left(), r.top() + 65., r.width(), 135.), enabled);
        self.set_limits(limits)?;
        let names = if limits.active() {
            self.plan_retention()?
        } else {
            vec![]
        };
        rule(ui, r.left(), r.bottom() - 53., r.width(), BORDER);
        let p = r.left_bottom() + vec2(11., -20.);
        let note = match names.len() {
            _ if !limits.active() => "No cleanup limits set".into(),
            0 => "No backups to remove".into(),
            1 => "1 backup is over the limit".into(),
            n => format!("{n} backups are over the limit"),
        };
        let warn = !names.is_empty();
        glyph(
            ui,
            p,
            if warn {
                Icon::TriangleAlert
            } else {
                Icon::CircleCheck
            },
            20.,
            if warn { WARN } else { GOOD },
        );
        left(
            ui,
            p + vec2(22., 0.),
            note,
            medium(16.),
            if warn { WARN } else { DIM },
        );
        if warn
            && pack_button(
                ui,
                at(r.right() - 184., p.y - 21., 184., 42.),
                "Review cleanup",
                true,
                enabled,
            )
        {
            self.copies.preview = Some(names);
        }
        if self.copies.optimize {
            let items = self
                .copies
                .items
                .iter()
                .filter(|b| b.eligible_for_cleanup())
                .cloned()
                .collect::<Vec<_>>();
            let report = recommendations::Report::build(&items, limits, &self.server.config);
            report.show(self, ui, enabled)?;
        }
        row(ui, 20.);
        Ok(())
    }

    // Only called by the review dialog's explicit Delete button. Invalidate
    // that review if a scheduled backup, external edit or date changed it.
    pub(super) fn apply_retention(&mut self, names: Vec<String>) -> Result<()> {
        ensure!(
            !names.is_empty() && names == self.plan_retention()?,
            "Review the updated cleanup first"
        );
        let state = self.server.config.stamp.clone();
        let items = self.copies.items.clone();
        let id = self.id();
        self.run(
            "Cleaning up backups",
            move |hub, job| {
                let root = hub.server(&id)?;
                ensure!(
                    Server::load(&root)?.stamp == state && backup::list(&root)? == items,
                    "Backups or settings changed. Review cleanup again."
                );
                backup::prune(&root, &items, &names, &job)
            },
            |app, ()| {
                app.refresh_backups();
                app.copies.status = Some(("Cleanup complete".into(), Instant::now()));
                Ok(())
            },
        );
        Ok(())
    }
}
