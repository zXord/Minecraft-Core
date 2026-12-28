use super::*;
use mods::dependencies::{Issue, Problem, Report};

const BG: Color32 = NIGHT;
const TITLE: Color32 = DIM;

impl Desktop {
    pub(super) fn check_mod_requirements(&mut self) -> Result<()> {
        let target = self.selected()?.clone();
        self.content.inspection = None;
        self.run(
            "Checking mod compatibility...",
            move |hub, job| Report::inspect(&target.root()?, &hub.web, &job),
            |app, report| {
                if report.checked == 0 {
                    app.notify("No enabled mods with project information found");
                } else {
                    app.content.inspection = Some(report);
                }
                Ok(())
            },
        );
        Ok(())
    }

    fn download_requirements(&mut self, index: Option<usize>) -> Result<()> {
        let instance = self.selected()?.clone();
        ensure!(
            instance.kind == Kind::Server && !self.hub.active(&instance.id),
            "Stop the server before installing dependencies"
        );
        let report = self
            .content
            .inspection
            .clone()
            .context("Check compatibility again.")?;
        self.run_download(
            "Downloading dependencies",
            move |hub, job| {
                ensure!(
                    !hub.active(&instance.id),
                    "Stop the server before installing dependencies"
                );
                report.install(&instance.root()?, &hub.web, index, &job)
            },
            |app, ()| {
                app.refresh_content();
                app.content.recheck = true;
                Ok(())
            },
        );
        Ok(())
    }

    pub(super) fn dependency_results(&mut self, ui: &mut Ui, writable: bool) -> Result<()> {
        let Some(report) = &self.content.inspection else {
            return Ok(());
        };
        let on = writable && !self.hub.active(&self.id());
        let missing = report
            .groups
            .iter()
            .filter(|v| v.download.is_some())
            .count();
        let ok = report.groups.is_empty();
        let list = report
            .groups
            .iter()
            .map(|g| height(g) + 8.)
            .sum::<f32>()
            .min(275.);
        let mut request = None;
        row(ui, 10.);
        let r = row(ui, 65. + list);
        surface(ui, r, 12, DARK, Stroke::new(1_f32, BORDER));
        let midline = r.top() + 32.;
        let close = close_button(ui, at(r.right() - 45., midline - 17., 34., 34.), true);
        let mut edge = r.right() - 54.;
        if missing > 1 {
            edge -= 225.;
            let label = format!("Download missing ({missing})");
            if ActionStyle::Primary.button(
                ui,
                at(edge, midline - 19., 225., 38.),
                Some(if on {
                    Icon::Download
                } else {
                    Icon::LockKeyhole
                }),
                &label,
                on,
                15.,
            ) {
                request = Some(None);
            }
        }
        let mark = pos2(r.left() + 26., midline);
        glyph(
            ui,
            mark,
            if ok {
                Icon::CircleCheck
            } else {
                Icon::TriangleAlert
            },
            22.,
            if ok { GOOD } else { WARN },
        );
        let mods = if report.checked == 1 { "mod" } else { "mods" };
        let issues = if report.count == 1 { "issue" } else { "issues" };
        let text = if ok {
            format!("{} {mods} checked  ·  No dependency issues", report.checked)
        } else {
            let affected = if report.affected == 1 { "mod" } else { "mods" };
            format!(
                "{} {issues} across {} {affected}  ·  {} checked",
                report.count, report.affected, report.checked
            )
        };
        let slot = at(mark.x + 23., r.top(), edge - mark.x - 37., 64.);
        truncate(
            ui,
            slot,
            &text,
            medium(16.),
            if ok { GOOD } else { WHITE },
            Align::Min,
        );
        if !ok {
            let body = at(r.left() + 12., r.top() + 61., r.width() - 24., list);
            scroll_box(ui, body, "installed-compatibility", |ui| {
                for (i, issue) in report.groups.iter().enumerate() {
                    let r = row(ui, height(issue));
                    if ui.is_rect_visible(r) && group(ui, r, i, issue, on) {
                        request = Some(Some(i));
                    }
                    row(ui, 8.);
                }
            });
        }
        if close {
            self.content.inspection = None;
        }
        if let Some(index) = request {
            self.download_requirements(index)?;
        }
        Ok(())
    }
}
fn height(issue: &Issue) -> f32 {
    if matches!(issue.problem, Problem::Missing | Problem::Disabled) {
        73.
    } else {
        97.
    }
}
fn group(ui: &mut Ui, r: Rect, i: usize, issue: &Issue, on: bool) -> bool {
    let (kind, color) = match issue.problem {
        Problem::Missing => ("Missing dependency", ERROR),
        Problem::Disabled => ("Disabled dependency", WARN),
        Problem::Mismatch => ("Version mismatch", WARN),
        Problem::Update => ("Update available", LIGHT),
        Problem::Conflict => ("Incompatible", ERROR),
        Problem::Unknown => ("Compatibility unknown", WARN),
    };
    surface(ui, r, 9, BG, Stroke::NONE);
    let x = r.left() + 16.;
    let y = r.top() + 10.;
    let right = r.right() - 14.;
    let end = right - if issue.download.is_some() { 132. } else { 0. };
    let label = left(ui, pos2(x, y + 14.), kind, medium(15.), color);
    let title = at(label.right() + 12., y, end - label.right() - 15., 26.);
    let name = if issue.versions.is_empty() {
        issue.name.clone()
    } else {
        format!("{}  ·  {}", issue.name, issue.versions)
    };
    truncate(ui, title, &name, bold(16.), TITLE, Align::Min);
    ui.interact(title, ui.id().with(("library", i)), egui::Sense::hover())
        .on_hover_text(name);
    let list = at(x, y + 27., end - x, 23.);
    let description = format!("Affects {}", issue.affected.join(", "));
    truncate(ui, list, &description, regular(14.), DIM, Align::Min);
    ui.interact(list, ui.id().with(("requires", i)), egui::Sense::hover())
        .on_hover_text(format!("{description}\n{}", issue.message));
    if !matches!(issue.problem, Problem::Missing | Problem::Disabled) {
        let reason = at(x, y + 51., end - x, 23.);
        truncate(ui, reason, &issue.message, regular(14.), DIM, Align::Min);
        ui.interact(reason, ui.id().with(("reason", i)), egui::Sense::hover())
            .on_hover_text(&issue.message);
    }
    issue.download.is_some()
        && ActionStyle::Secondary.button(
            ui,
            at(right - 117., r.center().y - 18., 117., 36.),
            Some(Icon::Download),
            "Download",
            on,
            14.,
        )
}
