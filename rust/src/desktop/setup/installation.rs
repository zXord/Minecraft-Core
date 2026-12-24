use super::*;
use egui::{Rect, Stroke};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Installation {
    lines: VecDeque<String>,
    error: Option<(String, u64)>,
    reveal: bool,
    details: bool,
}
impl Installation {
    pub(super) fn retrying(&self) -> bool {
        self.error.is_some()
    }

    pub(super) fn start(&mut self) {
        self.error = None;
        self.lines = [
            "Starting server setup...".to_owned(),
            "Saving configuration...".to_owned(),
        ]
        .into();
        self.reveal = false;
        self.details = false;
    }
    fn note(&mut self, text: &str) {
        if text.is_empty() || self.lines.back().is_some_and(|line| line == text) {
            return;
        }
        if self.lines.len() >= 100 {
            self.lines.pop_front();
        }
        self.lines.push_back(crate::diagnostics::scrub(text));
    }
    fn failed(&mut self, (message, id): (String, u64)) {
        self.note(&format!("Error: {message}"));
        let summary = message.lines().next().unwrap_or_default();
        let summary = if summary.chars().count() > 170 {
            format!("{}…", summary.chars().take(169).collect::<String>())
        } else {
            summary.to_owned()
        };
        self.error = Some((summary, id));
        self.reveal = true;
    }
    pub(super) fn update(&mut self, job: &Job) {
        for message in job.take_steps() {
            self.note(&message);
        }
    }
    fn error_h(&self, ui: &Ui) -> f32 {
        self.error.as_ref().map_or(0., |(s, _)| {
            56. + lines_height(ui, Desktop::form_width(ui) - 32., s, regular(15.), 22.)
        })
    }
    pub(super) fn height(&self, ui: &Ui, installing: bool) -> f32 {
        if !installing && self.error.is_none() {
            return 0.;
        }
        let progress = if installing { 71. } else { self.error_h(ui) };
        79. + progress + if self.details { 182. } else { 0. }
    }

    pub(super) fn draw(&mut self, ui: &mut Ui, button: Rect, task: Option<&Task>) -> Option<u64> {
        if task.is_none() && self.error.is_none() {
            return None;
        }
        let x = button.left();
        let w = button.width();
        let y = button.bottom() + 14.;
        let top = if let Some(task) = task {
            let progress = task.job.progress();
            let network = task.job.traffic();
            let fraction = if network.transferring() {
                network.fraction()
            } else {
                (progress.total > 0).then(|| progress.fraction())
            };
            let bar = at(x, y + 45., w, 8.);
            surface(ui, bar, 5, BUTTON, Stroke::NONE);
            if let Some(fraction) = fraction {
                surface(
                    ui,
                    at(x, bar.top(), w * fraction.clamp(0., 1.), 8.),
                    5,
                    CORAL,
                    Stroke::NONE,
                );
                end(
                    ui,
                    bar.right_top() - vec2(0., 27.),
                    format!("{:.0}%", (fraction * 100.).floor()),
                    medium(16.),
                    WHITE,
                );
            }
            let source = transfer_summary(&task.job);
            let label = if !source.is_empty() {
                source
            } else if progress.label.is_empty() {
                "Preparing server…".into()
            } else {
                progress.label
            };
            truncate(
                ui,
                at(x, y, w - 73., 34.),
                &label,
                medium(16.),
                DIM,
                Align::Min,
            );
            y + 66.
        } else if let Some((error, _)) = &self.error {
            let r = at(x, y, w, self.error_h(ui));
            surface(ui, r, 9, rgb(0x39232c), Stroke::new(1_f32, rgb(0x834453)));
            left(
                ui,
                r.left_top() + vec2(16., 21.),
                "Server setup failed",
                bold(17.),
                ERROR,
            );
            paragraph(
                ui,
                at(x + 16., y + 39., w - 32., r.height() - 39.),
                error,
                regular(15.),
                WHITE,
                22.,
                false,
            );
            if self.reveal {
                self.reveal = false;
                ui.scroll_to_rect(r.union(at(x, r.bottom(), w, 56.)), None);
            }
            r.bottom() + 12.
        } else {
            return None;
        };
        if pack_button(
            ui,
            at(x, top, 173., 40.),
            if self.details {
                "Hide details"
            } else {
                "Show details"
            },
            false,
            true,
        ) {
            self.details = !self.details;
        }
        if let Some(task) = task {
            let stopping = task.job.check().is_err();
            if pack_button(
                ui,
                at(button.right() - 154., top, 154., 40.),
                if stopping { "Cancelling…" } else { "Cancel" },
                false,
                !stopping && !task.job.committing(),
            ) {
                task.job.request_cancel();
            }
        }
        if let Some((_, id)) = &self.error
            && ActionStyle::Secondary.button(
                ui,
                at(button.right() - 146., top, 146., 40.),
                Some(Icon::Terminal),
                "Open log",
                true,
                15.,
            )
        {
            return Some(*id);
        }
        if self.details {
            let r = at(x, top + 52., w, 166.);
            surface(ui, r, 10, DARK, Stroke::new(1_f32, BORDER));
            child(ui, r.shrink(12.), "installation-log", |ui| {
                ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .max_height(r.height() - 24.)
                    .show(ui, |ui| {
                        for line in &self.lines {
                            let font = egui::FontId::monospace(14.);
                            let h = lines_height(ui, ui.available_width(), line, font.clone(), 21.);
                            let line_box = row(ui, h + 4.);
                            paragraph(ui, line_box, line, font, DIM, 21., false);
                        }
                    });
            });
        }
        None
    }
}

impl Desktop {
    // Progress replaces the form. A short window still has room for Cancel
    // and the log, and editing a failed setup keeps the current selections.
    pub(super) fn installation_status(&mut self, ui: &mut Ui, installing: bool) -> Result<()> {
        let extra = self.setup.installation.height(ui, installing);
        let title = if installing {
            "Installing server"
        } else {
            "Set up a server"
        };
        let Some(area) = self.setup_panel(ui, title, extra + if installing { 108. } else { 171. })
        else {
            return Ok(());
        };
        let label = format!(
            "{}  ·  Minecraft {}  ·  {}",
            self.setup.name,
            self.setup.mc,
            loader_title(&self.setup.loader)
        );
        let top = at(area.left(), area.top(), area.width(), 31.);
        truncate(ui, top, &label, bold(18.), WHITE, Align::Min);
        ui.interact(top, ui.id().with("installing-target"), egui::Sense::hover())
            .on_hover_text(label);
        if let Ok(dest) = self.setup.destination() {
            let path = dest.display().to_string();
            let line = at(area.left(), area.top() + 33., area.width(), 28.);
            path_label(ui, line, &path, 15., DIM);
            ui.interact(line, ui.id().with("installing-path"), egui::Sense::hover())
                .on_hover_text(path);
        }
        let row = at(
            area.left(),
            area.top() + if installing { 63. } else { 78. },
            area.width(),
            if installing { 0. } else { 48. },
        );
        if !installing {
            let enabled = !self.busy();
            if pack_button(
                ui,
                at(row.left(), row.top(), 158., row.height()),
                "Edit setup",
                false,
                enabled,
            ) {
                self.setup.installation = Default::default();
                return Ok(());
            }
            if pack_button(
                ui,
                at(
                    row.left() + 170.,
                    row.top(),
                    row.width() - 170.,
                    row.height(),
                ),
                "Try again",
                true,
                enabled,
            ) {
                if let Err(e) = self.custom_install() {
                    self.setup_failure(&e);
                }
                return Ok(());
            }
        }
        if let Some(id) =
            self.setup
                .installation
                .draw(ui, row, self.task.as_ref().filter(|_| installing))
        {
            self.open_log_entry(id);
        }
        Ok(())
    }

    pub(in crate::desktop) fn finish_installation_log(&mut self) -> bool {
        if let Some(task) = self
            .task
            .as_ref()
            .filter(|t| t.label == "Installing server" && self.page == Page::Custom)
        {
            self.setup.installation.update(&task.job);
            true
        } else {
            false
        }
    }
    pub(in crate::desktop) fn setup_failure(&mut self, error: &anyhow::Error) {
        let failure = self.record_error(error);
        self.setup.installation.failed(failure);
    }
    pub(in crate::desktop) fn setup_cancelled(&mut self) {
        self.setup.installation = Default::default();
        self.notify("Server setup cancelled.");
    }
}
