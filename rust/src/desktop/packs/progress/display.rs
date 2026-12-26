use super::*;
use lifecycle::panel;

fn active_stage(job: &Job, label: &str, flow: crate::job::Traffic) -> &'static str {
    if job.check().is_err() {
        "Cancelling…"
    } else if label == crate::backup::FINISHING_RESTORE {
        crate::backup::FINISHING_RESTORE
    } else if job.committing() {
        match label {
            "Validating installed server" => "Starting server",
            "Stopping validation server" => "Stopping test server",
            "Checking server files" => "Checking server files",
            s if s.starts_with("Verifying ") => "Checking server files",
            _ => "Saving server files",
        }
    } else if label == "Verifying the server copy" || label == "Stopping validation server" {
        "Testing server locally"
    } else if label == "Checking server files" {
        "Checking server files"
    } else if label == "Applying changes" || label == "Publishing server files" {
        "Saving server files"
    } else if flow.reusing() {
        "Checking local copy"
    } else if flow.transferring() || label.starts_with("Downloading") {
        "Downloading files"
    } else if label.starts_with("Verifying") {
        "Checking files"
    } else if label.starts_with("Back") || label.starts_with("Creating restore") {
        "Creating restore point"
    } else if label.is_empty() {
        "Preparing…"
    } else {
        "Preparing files"
    }
}

#[test]
fn final_restore_cleanup_is_not_reported_as_a_startup_check() -> Result<()> {
    let job = Job::observed();
    job.begin_commit()?;
    for phase in ["Checking server files", "Verifying server.jar"] {
        assert_eq!(
            active_stage(&job, phase, job.traffic()),
            "Checking server files"
        );
    }
    assert_eq!(
        active_stage(&job, crate::backup::FINISHING_RESTORE, job.traffic()),
        "Finishing restore"
    );
    Ok(())
}

#[test]
fn active_download_heading_survives_parallel_java_and_file_checks() {
    let job = Job::observed();
    let _stream = job.response(Some(100), "Mojang").unwrap();
    for label in ["Downloading files", "Extracting Java", "Checking assets"] {
        assert_eq!(
            active_stage(&job, label, job.traffic()),
            "Downloading files"
        );
    }
    job.cancel();
    assert_eq!(
        active_stage(&job, "Extracting Java", job.traffic()),
        "Cancelling…"
    );
}

fn verification_label(verify: Option<&observations::Summary>) -> &'static str {
    match verify {
        None => "Verification result unavailable",
        Some(result) if result.differences == 0 => "Verified healthy",
        Some(result) if !result.needs_attention() => "Only local settings changed",
        _ => "Differences found",
    }
}
fn verification(ui: &mut Ui, v: &observations::Summary) {
    let n = v.differences;
    let count = v.rows.len().min(6);
    guided::text(ui, &v.counts());
    if let Some(reason) = &v.runtime_error {
        guided::text(ui, reason);
    }
    if v.settings > 0 {
        guided::text(
            ui,
            "Mods can update settings when Minecraft starts. Your changes are kept.",
        );
    }
    for difference in v.rows.iter().take(count) {
        guided::text(ui, &difference.label);
    }
    if n > count {
        guided::text(
            ui,
            "See Last verification in the modpack overview for more details.",
        );
    }
}

fn activity(ui: &mut Ui, task: &Task) {
    let progress = task.job.progress();
    let flow = task.job.traffic();
    let sources = transfer_summary(&task.job);
    let fraction = if progress.backup.is_none() && flow.transferring() {
        flow.fraction()
    } else if progress.total > 1 || progress.backup.is_some() && progress.total > 0 {
        Some(progress.fraction())
    } else {
        None
    };
    let backup = backup_summary(&progress);
    let label = if let Some((_, detail)) = &backup {
        detail.clone()
    } else if !sources.is_empty() {
        sources
    } else if matches!(
        progress.label.as_str(),
        "Validating installed server" | "Verifying the server copy"
    ) {
        format!(
            "{}:{:02} elapsed",
            progress.completed / 60,
            progress.completed % 60
        )
    } else if progress.total > 1 {
        format!(
            "{} / {}",
            number(progress.completed),
            number(progress.total)
        )
    } else {
        String::new()
    };
    let top = row(ui, 46.);
    truncate(
        ui,
        at(top.left(), top.top(), top.width() - 110., top.height()),
        backup
            .as_ref()
            .filter(|_| task.job.check().is_ok())
            .map_or_else(
                || active_stage(&task.job, &progress.label, flow),
                |(title, _)| *title,
            ),
        bold(25.),
        WHITE,
        Align::Min,
    );
    if !task.job.committing()
        && task.job.check().is_ok()
        && pack_button(
            ui,
            at(top.right() - 105., top.top(), 105., 42.),
            "Cancel",
            false,
            true,
        )
    {
        task.job.request_cancel();
    }
    row(ui, 15.);
    let r = row(ui, 8.);
    surface(ui, r, 4, BUTTON, Stroke::NONE);
    let fill = if let Some(f) = fraction {
        at(r.left(), r.top(), r.width() * f.clamp(0., 1.), r.height())
    } else {
        let time = ui.input(|i| i.time);
        let f = 0.5 - (time * 3.4).cos() as f32 * 0.5;
        at(
            r.left() + f * r.width() * 0.66,
            r.top(),
            r.width() * 0.34,
            8.,
        )
    };
    surface(ui, fill, 4, CORAL, Stroke::NONE);
    if !label.is_empty() {
        let line = row(ui, 40.);
        truncate(ui, line, &label, medium(16.), DIM, Align::Min);
    }
    ui.ctx().request_repaint_after(Duration::from_millis(75));
}

impl Operation {
    fn header(&mut self, ui: &mut Ui, task: Option<&Task>) {
        if self.outcome != Outcome::Pending {
            return;
        }
        if let Some(task) = task {
            for step in task.job.take_steps() {
                self.note(&step);
            }
            self.note(&task.job.progress().label);
            panel(ui, |ui| activity(ui, task));
        } else {
            guided::text(ui, "Waiting to start…");
        }
    }

    fn summary(
        &self,
        ui: &mut Ui,
        verify: Option<&observations::Summary>,
        enabled: bool,
        repair: bool,
    ) -> Option<Request> {
        let setup = self.ticket.purpose.new_server();
        let (heading, body) = match self.outcome {
            Outcome::Completed if self.ticket.purpose == Purpose::Verify => {
                (verification_label(verify), "")
            }
            Outcome::Completed if self.ticket.purpose == Purpose::Restore => {
                ("Server restored", "The snapshot passed verification.")
            }
            Outcome::Completed if setup => (
                "Server files installed",
                "Open this server to add it to your list.",
            ),
            Outcome::Completed => (
                match self.action {
                    Some(Action::FilesOnly) => "Files imported",
                    Some(Action::Install) => "Modpack installed",
                    Some(Action::Repair) => "Modpack repaired",
                    Some(Action::Uninstall) => "Managed files removed",
                    Some(Action::Detach) => "Modpack detached",
                    Some(Action::Switch) => "Modpack changed",
                    Some(Action::Downgrade) => "Older version installed",
                    Some(Action::Update) | None => "Modpack updated",
                },
                "",
            ),
            Outcome::RolledBack => (
                "Update failed. Server restored.",
                "The original server and world passed verification.",
            ),
            Outcome::Cancelled | Outcome::Failed if self.removed => ("Downloaded file removed", ""),
            Outcome::Cancelled | Outcome::Failed if self.retained.is_some() => (
                "Download saved",
                "The file is available for manual use and may be removed after seven days.",
            ),
            Outcome::Cancelled if self.before_commit => {
                ("Cancelled", "No server files were replaced.")
            }
            Outcome::Failed if self.before_commit => {
                ("Couldn’t finish", "No server files were replaced.")
            }
            Outcome::Cancelled => ("Cancelled", ""),
            Outcome::Failed => ("Couldn’t finish", ""),
            Outcome::Recovery => (
                "Recovery required",
                "Recover this server before starting it or changing files.",
            ),
            Outcome::Pending => return None,
        };
        ui.add_space(16.);
        let edge = match self.outcome {
            Outcome::Failed | Outcome::Recovery => rgb(0x81464b),
            Outcome::Completed
                if self.ticket.purpose != Purpose::Verify
                    || verify.is_some_and(|result| !result.needs_attention()) =>
            {
                rgb(0x357054)
            }
            _ => rgb(0x73613d),
        };
        lifecycle::outlined_panel(ui, edge, |ui| {
            let h = lines_height(ui, ui.available_width(), heading, bold(20.8), 31.2);
            let r = row(ui, h);
            paragraph(ui, r, heading, bold(20.8), WHITE, 31.2, false);
            ui.add_space(16.);
            if self.ticket.purpose == Purpose::Verify && self.outcome == Outcome::Completed {
                if let Some(report) = verify {
                    verification(ui, report);
                } else {
                    guided::text(ui, "Check incomplete. Run Verify again under Content.");
                }
            } else if !body.is_empty() {
                guided::text(ui, body);
            }
            if let Some(text) = &self.issue {
                ui.add_space(16.);
                lifecycle::strip(ui, "", text);
            }
            ui.add_space(9.);
            self.buttons(ui, enabled, repair)
        })
    }

    fn buttons(&self, ui: &mut Ui, enabled: bool, repair: bool) -> Option<Request> {
        use Request::*;
        let mut choice = None;
        let mut r = row(ui, 45.81);
        let mut x = r.left();
        let mut button = |name: &str, action: Request, primary: bool| {
            let w = width(ui, name, bold(16.)) + 36.;
            if x + w > r.right() + 0.1 && x > r.left() {
                ui.add_space(10.4);
                r = row(ui, 45.81);
                x = r.left();
            }
            let rect = at(x, r.top(), w, r.height());
            let pressed = if action == Remove {
                ActionStyle::Stop.button(ui, rect, None, name, enabled, 16.)
            } else {
                pack_button(ui, rect, name, primary, enabled)
            };
            if pressed {
                choice = Some(action);
            }
            x += w + 10.4;
        };
        match self.outcome {
            Outcome::Recovery => {
                button("Review recovery", Recover, true);
            }
            Outcome::RolledBack => {
                button("Modpack overview", Return, true);
                button("Review restore point", Restore, false);
            }
            Outcome::Failed | Outcome::Cancelled if self.retained.is_some() || self.removed => {
                if let Some(saved) = &self.retained {
                    button("Open folder", Open, false);
                    if saved.single() {
                        button("Remove download", Remove, false);
                    }
                }
                button("Choose another file", Change, true);
            }
            Outcome::Failed | Outcome::Cancelled => {
                if self.retry {
                    button(
                        if self.ticket.purpose == Purpose::Verify {
                            "Verify again"
                        } else {
                            "Review again"
                        },
                        Retry,
                        true,
                    );
                }
                if self.ticket.purpose == Purpose::Verify || self.ticket.purpose == Purpose::Restore
                {
                    button("Modpack overview", Return, !self.retry);
                } else {
                    button("Change selection", Change, !self.retry);
                }
            }
            _ if repair => {
                button("Review repair", Repair, true);
                button("Modpack overview", Return, false);
            }
            Outcome::Completed if self.action == Some(Action::Detach) => {
                button("Edit mods", Mods, true);
                button("Modpack overview", Return, false);
            }
            _ if self.ticket.purpose.new_server() => button("Open server", Return, true),
            _ => button("Modpack overview", Return, true),
        }
        choice
    }

    fn details(&mut self, ui: &mut Ui) {
        ui.add_space(16.);
        panel(ui, |ui| {
            let r = row(ui, 24.);
            let label = "Activity log";
            let response = hit(ui, r, label, true);
            left(
                ui,
                r.left_center(),
                if self.expanded { "▼" } else { "▶" },
                regular(13.),
                WHITE,
            );
            left(
                ui,
                r.left_center() + vec2(16., 0.),
                label,
                regular(16.),
                WHITE,
            );
            if response.clicked() {
                self.expanded = !self.expanded;
            }
            focus(ui, &response);
            if !self.expanded {
                return;
            }
            ui.add_space(12.8);
            guided::text(ui, &format!("Job {}", self.ticket.id));
            let h = (self.rows.len().max(1) as f32 * 25.1).min(238.);
            let box_rect = row(ui, h);
            scroll_box(ui, box_rect, ("job-log", self.ticket.id), |ui| {
                if self.rows.is_empty() {
                    guided::text(ui, "No events yet.");
                }
                for (timestamp, label) in &self.rows {
                    let text = format!("{timestamp}  {label}");
                    let font = egui::FontId::monospace(13.33);
                    let r = row(
                        ui,
                        lines_height(ui, ui.available_width(), &text, font.clone(), 19.) + 6.,
                    );
                    paragraph(
                        ui,
                        r.translate(vec2(0., 3.)),
                        &text,
                        font,
                        MP_FADE,
                        19.,
                        false,
                    );
                }
            });
        });
    }
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        task: Option<&Task>,
        verify: Option<&observations::Summary>,
        repair: bool,
    ) -> Option<Request> {
        self.header(ui, task);
        let action = self.summary(ui, verify, task.is_none(), repair);
        self.details(ui);
        action
    }
}
