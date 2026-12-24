use super::*;
use crate::{diagnostics::scrub, packs::retained::Download};
use egui::Stroke;
use std::collections::VecDeque;
mod actions;
mod display;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Return,
    Mods,
    Retry,
    Open,
    Remove,
    Repair,
    Change,
    Recover,
    Restore,
}

pub(in crate::desktop) struct Operation {
    ticket: Ticket,
    outcome: Outcome,
    action: Option<Action>,
    issue: Option<String>,
    expanded: bool,
    before_commit: bool,
    retained: Option<Download>,
    removed: bool,
    retry: bool,
    rows: VecDeque<(String, String)>,
}

impl Operation {
    fn new(ticket: Ticket) -> Self {
        Self {
            outcome: ticket.outcome,
            action: None,
            ticket,
            issue: None,
            expanded: false,
            before_commit: false,
            retained: None,
            removed: false,
            retry: false,
            rows: VecDeque::new(),
        }
    }
    fn note(&mut self, label: &str) {
        if label.is_empty() || self.rows.back().is_some_and(|(_, s)| s == label) {
            return;
        }
        if self.rows.len() == 256 {
            self.rows.pop_front();
        }
        self.rows.push_back((
            chrono::Local::now().format("%-I:%M:%S %p").to_string(),
            scrub(label),
        ));
    }
    fn issue(&mut self, text: &str) {
        let text = scrub(text);
        self.note(&text);
        match &mut self.issue {
            Some(current) if !current.contains(&text) => {
                current.push('\n');
                current.push_str(&text);
            }
            None => self.issue = Some(text),
            _ => {}
        }
    }
}

impl Packs {
    pub(in crate::desktop) fn operation_active(&self) -> bool {
        self.operation
            .as_ref()
            .is_some_and(|s| s.outcome == Outcome::Pending)
    }
    pub(in crate::desktop) fn operation_id(&self) -> Option<uuid::Uuid> {
        self.operation.as_ref().map(|s| s.ticket.id)
    }
}

impl Desktop {
    pub(super) fn begin_operation(
        &mut self,
        target: &Instance,
        purpose: Purpose,
    ) -> Result<Ticket> {
        ensure!(
            !self.busy() && !self.quit,
            "Finish the previous operation first"
        );
        let ticket = Ticket::begin(&self.profile.root, target, purpose)?;
        let mut view = Operation::new(ticket.clone());
        if !matches!(purpose, Purpose::Verify | Purpose::Restore) {
            view.action = self.pack.review.as_deref().map(|plan| plan.action);
        }
        view.note("Queued");
        if purpose == Purpose::Verify {
            self.verifications.record(&ticket, Outcome::Pending, None);
        }
        self.pack.operation = Some(view);
        Ok(ticket)
    }
    // Record the worker outcome before sidebar registration or any page
    // change. An installation that finished as the app quit is discoverable.
    pub(in crate::desktop) fn finish_operation(
        &mut self,
        failure: Option<&anyhow::Error>,
    ) -> Option<Operation> {
        let job = &self.task.as_ref()?.job;
        let mut op = self
            .pack
            .operation
            .take_if(|v| v.outcome == Outcome::Pending)?;
        for step in job.take_steps() {
            op.note(&step);
        }
        op.note(&job.progress().label);
        op.outcome = if let Some(error) = failure {
            if job.committing() || job.check().is_ok() {
                op.issue(&format!("{error:#}"));
            } else {
                op.note(&format!("{error:#}"));
            }
            if op
                .ticket
                .target()
                .and_then(|t| transaction::needs_recovery(&t.root()?))
                .unwrap_or(false)
            {
                Outcome::Recovery
            } else if job.restored() && !op.ticket.purpose.new_server() {
                Outcome::RolledBack
            } else if !job.committing() && job.check().is_err() {
                Outcome::Cancelled
            } else {
                Outcome::Failed
            }
        } else {
            Outcome::Completed
        };
        match op.ticket.finish(&self.profile.root, op.outcome) {
            Ok(settled) => {
                op.ticket = settled;
                if !job.committing() && matches!(op.outcome, Outcome::Cancelled | Outcome::Failed) {
                    op.before_commit = op.ticket.purpose != Purpose::Verify;
                    if matches!(
                        op.ticket.purpose,
                        Purpose::Setup | Purpose::Import | Purpose::Change | Purpose::Files
                    ) && let Some(selected) = &self.pack.selected
                    {
                        match Download::retain(&self.profile.root, &op.ticket, &selected.bundle) {
                            Ok(archive) => op.retained = archive,
                            Err(error) => {
                                op.issue(&format!("Could not retain the archive. {error:#}"))
                            }
                        }
                    }
                    op.retry = op.retained.is_none()
                        && (op.ticket.purpose == Purpose::Verify
                            || self.pack.selected.is_some()
                            || self.pack.removing().is_some());
                }
            }
            Err(e) => {
                let text = format!("Could not record the operation outcome. {e:#}");
                self.log(text.clone(), true);
                op.issue(&text);
            }
        }
        op.note(match op.outcome {
            Outcome::Completed => "Completed",
            Outcome::Failed => "Failed",
            Outcome::RolledBack => "Update failed; server restored successfully",
            Outcome::Cancelled => "Cancelled",
            Outcome::Recovery => "Recovery is required",
            Outcome::Pending => unreachable!(),
        });
        Some(op)
    }
    pub(in crate::desktop) fn show_operation_result(
        &mut self,
        mut op: Operation,
        result: Result<()>,
    ) {
        if let Err(error) = result {
            self.log(format!("{error:#}"), op.outcome != Outcome::Cancelled);
            if op.outcome != Outcome::Cancelled {
                op.issue(&format!("{error:#}"));
            }
        }
        if let Some((text, error, _)) = self.notice.take() {
            if error.is_some() {
                op.issue(&text);
            } else {
                op.note(&text);
            }
        }
        if op.ticket.purpose == Purpose::Verify {
            self.verifications
                .record(&op.ticket, op.outcome, self.pack.checking.as_ref());
        }
        self.pack.operation = Some(op);
    }
    pub(super) fn operation_ui(&mut self, ui: &mut Ui) -> Result<()> {
        let mut view = self
            .pack
            .operation
            .take()
            .context("No operation selected")?;
        let repair = view.outcome == Outcome::Completed
            && view.ticket.purpose == Purpose::Verify
            && self
                .pack
                .checking
                .as_ref()
                .is_some_and(|result| result.needs_attention())
            && self.pack.source().is_ok();
        let choice = view.draw(
            ui,
            self.task.as_ref(),
            self.pack.checking.as_deref(),
            repair,
        );
        ui.add_space(if view.ticket.purpose == Purpose::Verify {
            64.
        } else {
            48.
        });
        self.operation_action(view, choice);
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(super) fn fixture_completed(&mut self, ticket: Ticket) {
        self.pack.operation = Some(Operation::new(ticket));
    }
    pub(in crate::desktop) fn fixture_operation(&mut self, name: &str) -> Result<()> {
        self.go(Page::Modpack);
        let ticket = self.begin_operation(&self.selected()?.clone(), Purpose::Change)?;
        let current = self.pack.operation.as_mut().unwrap();
        current.expanded = name.ends_with("-log");
        let outcome = match name {
            "pack-completed" => Outcome::Completed,
            "pack-rolled-back" => Outcome::RolledBack,
            "pack-cancelled" => Outcome::Cancelled,
            "download-retained" | "pack-removed" => Outcome::Failed,
            _ => Outcome::Pending,
        };
        if outcome != Outcome::Pending {
            let settled = ticket.finish(&self.profile.root, outcome)?;
            current.outcome = outcome;
            current.before_commit = matches!(outcome, Outcome::Cancelled | Outcome::Failed);
            current.retry = name == "pack-cancelled";
            if name == "download-retained" {
                let bundle = crate::packs::retained::tests::example(&self.profile.root)?;
                current.retained = Download::retain(&self.profile.root, &settled, &bundle)?;
            }
            current.removed = name == "pack-removed";
        } else {
            let job = Job::default();
            if name == "pack-starting" {
                job.report("Verifying the server copy", 74, 0);
            } else {
                job.report("Preparing the server copy", 0, 1);
            }
            self.task = Some(Task {
                label: "Applying pack changes".into(),
                job,
                started: Instant::now(),
            });
        }
        current.ticket.id = "bb27c233-3501-4d41-ae8e-b8b222afa3dc".parse()?;
        Ok(())
    }
}
