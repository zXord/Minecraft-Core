//! Startup health is reported only when a service actually failed. The
//! native extractor is linked into the application and has no helper EXE.
use super::*;
use egui::Stroke;

#[derive(Default)]
pub(super) struct Health {
    issue: Option<Issue>,
    message: String,
    pub(super) hidden: bool,
    entry: Option<u64>,
    pub(super) relaunch: bool,
}
struct Issue {
    summary: &'static str,
    hint: &'static str,
    scope: String,
    technical: String,
    recovery: bool,
}

impl Health {
    pub(super) fn inspect(&mut self, profile: &Profile, inbox: Option<&anyhow::Error>) {
        self.issue = if let Some((all, count)) = profile.startup_block() {
            let scope = if all {
                "Server starts and edits are paused until recovery finishes.".into()
            } else if count == 1 {
                "One server is paused. Other instances are available.".into()
            } else if count > 1 {
                format!("{count} servers are paused. Other instances are available.")
            } else {
                "Other instances can still be used.".into()
            };
            Some(Issue {
                recovery: true,
                summary: "Modpack recovery needed",
                hint: "Finish recovery with the version that started the operation, then restart Core Launcher.",
                scope,
                technical: format!("Recovery check: {count} blocked server(s), global block {all}"),
            })
        } else {
            inbox.map(|problem| Issue {
                recovery: false,
                summary: "Modpack notifications paused",
                hint: "",
                scope: "Couldn’t read notification history. You can still play and host.".into(),
                technical: crate::diagnostics::scrub(&format!("{problem:#}"))
                    .chars()
                    .take(500)
                    .collect(),
            })
        };
    }
    pub(super) fn summary(&self) -> Option<&'static str> {
        self.issue.as_ref().map(|i| i.summary)
    }
}

#[derive(Clone, Copy)]
enum Action {
    Update,
    Restart,
    Log,
    Copy,
    Retry,
}

impl Desktop {
    pub(super) fn load_inbox(&mut self) {
        let result = crate::packs::notices::Inbox::open(&self.profile.root);
        self.health.inspect(&self.profile, result.as_ref().err());
        let mut entry = None;
        match result {
            Ok(inbox) => self.inbox = Some(inbox),
            Err(e) => {
                let error = e.context("Could not read modpack notifications");
                self.record_for(
                    &format!("{error:#}"),
                    crate::diagnostics::Level::Error,
                    "Modpack",
                    "",
                    crate::diagnostics::Details::from_error(&error),
                );
                entry = Some(self.logs.latest_id());
            }
        }
        if let Some(issue) = &self.health.issue
            && issue.recovery
        {
            let report = format!("{} · {}", issue.summary, issue.technical);
            self.record_for(
                &report,
                crate::diagnostics::Level::Error,
                "Modpack",
                "",
                Default::default(),
            );
            entry = Some(self.logs.latest_id());
        }
        self.health.entry = entry;
    }

    // Keep full instructions on blocked servers and in Settings > Diagnostics.
    // Healthy instances can continue without an unrelated interruption.
    pub(super) fn startup_banner(&mut self, ui: &mut Ui) {
        let Some(problem) = self.health.issue.as_ref() else {
            return;
        };
        let (update, status) = self.startup_update_text();
        let updating = problem.recovery && self.updates.enabled;
        let message = if updating && self.health.message.is_empty() {
            status
        } else {
            self.health.message.clone()
        };
        let downloading = updating && self.downloading_update();
        let mut click = None;
        egui::Frame::new()
            .fill(DARK)
            .stroke(Stroke::new(1_f32, BORDER))
            .corner_radius(12)
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let top = row(ui, 31.);
                glyph(
                    ui,
                    top.left_center() + vec2(10., 0.),
                    Icon::TriangleAlert,
                    21.,
                    WARN,
                );
                left(
                    ui,
                    top.left_center() + vec2(31., 0.),
                    problem.summary,
                    bold(18.),
                    WARN,
                );
                for text in [&problem.scope[..], problem.hint, &message] {
                    if text.is_empty() {
                        continue;
                    }
                    let h = lines_height(ui, ui.available_width(), text, regular(15.), 22.);
                    let r = row(ui, h + 2.);
                    paragraph(ui, r, text, regular(15.), DIM, 22., false);
                }
                if downloading {
                    let r = row(ui, 69.);
                    self.download_progress(ui, r);
                }
                let actions = row(ui, 53.);
                let mut x = actions.left();
                let actions_enabled =
                    !self.busy() && !(self.preferences.open && self.settings_changed());
                let mut button = |action, width: f32, label: &str, style: ActionStyle, enabled| {
                    let r = at(x, actions.bottom() - 40., width, 40.);
                    if style.button(ui, r, None, label, enabled, 14.) {
                        click = Some(action);
                    }
                    x += width + 8.;
                };
                if updating {
                    button(
                        Action::Update,
                        (actions.width() - 338.).min(252.),
                        &update,
                        ActionStyle::Secondary,
                        actions_enabled,
                    );
                } else if !problem.recovery {
                    button(
                        Action::Retry,
                        110.,
                        "Try again",
                        ActionStyle::Secondary,
                        !self.busy(),
                    );
                }
                button(Action::Log, 101., "Open log", ActionStyle::Secondary, true);
                button(Action::Copy, 114., "Copy details", ActionStyle::Quiet, true);
                button(
                    Action::Restart,
                    91.,
                    "Restart",
                    ActionStyle::Quiet,
                    actions_enabled,
                );
            });
        row(ui, 10.);
        match click {
            Some(Action::Retry) => {
                self.load_inbox();
                if self.inbox.is_some() {
                    self.notify("Modpack notifications restored.");
                } else {
                    self.health.message =
                        "Still unable to read the file. Open the log for details.".into();
                }
            }
            Some(Action::Update) => {
                self.health.message.clear();
                self.startup_update();
            }
            Some(Action::Restart) => {
                if self.running() {
                    self.confirm(
                        crate::desktop::Confirmation::Destructive,
                        "Restart Core Launcher",
                        "Stop running servers and clients and restart Core Launcher?",
                        "Stop and restart",
                        |app| {
                            app.health.relaunch = true;
                            app.quit = true;
                            Ok(())
                        },
                    );
                } else {
                    self.health.relaunch = true;
                    self.quit = true;
                }
            }
            Some(Action::Log) => {
                if let Some(id) = self.health.entry {
                    self.open_log_entry(id);
                } else {
                    self.open_logger();
                }
            }
            Some(Action::Copy) => {
                let report = format!(
                    "Core Launcher startup health\nStatus: degraded\nProblem: {}\nWhat to do: {}\n{}\nTechnical details: {}",
                    problem.summary,
                    if problem.hint.is_empty() {
                        "Check the app log and retry reading notification history."
                    } else {
                        problem.hint
                    },
                    problem.scope,
                    problem.technical
                );
                ui.ctx().copy_text(report);
                self.health.message = "Details copied.".into();
            }
            _ => {}
        }
    }
}
