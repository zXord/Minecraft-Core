//! Native equivalent of the Downloads panel used by the two mod managers
//! and Play. A retry replays the captured, reviewed operation on its original
//! instance. It may never operate on the next selection or on an edited plan.
use super::*;
use crate::job::downloads::{Entry, Origin, Stage, Summary, Tracker};
use egui::{Rect, Stroke, pos2};
mod error;
mod panel;

const EDGE: Color32 = LINE;

#[derive(Default)]
pub(super) struct Drawer {
    tracker: Tracker,
    active: bool,
    finished: Option<Instant>,
    collapsed: bool,
    error_entry: Option<u64>,
    details: bool,
    error: Option<String>,
    retry: Option<Callback>,
}
impl Drawer {
    pub(super) fn forget_server_retry(&mut self) {
        if self.retry.is_some()
            && self
                .tracker
                .entries()
                .iter()
                .any(|e| e.origin == Origin::Server)
        {
            self.retry = None;
        }
    }
    pub(super) fn next_operation(&mut self) {
        if !self.active && self.finished.is_some() {
            *self = Self::default();
        }
    }
    pub(super) fn visible(&self) -> bool {
        (self.active && !self.tracker.is_empty())
            || self.details
            || (self.finished.is_some() && !self.collapsed)
    }
    pub(super) fn finish(&mut self, error: Option<&anyhow::Error>, cancelled: bool) -> bool {
        if !self.active {
            return false;
        }
        if self.tracker.is_empty() {
            *self = Self::default();
            return false;
        }
        self.active = false;
        self.finished = Some(Instant::now());
        self.collapsed = true;
        self.tracker
            .finish(error.is_none(), cancelled && error.is_some());
        if !cancelled && let Some(problem) = error {
            let raw = format!("{problem:#}");
            let safe = crate::diagnostics::scrub(&raw);
            // Never place the raw cause in the UI or on the clipboard.
            self.error = Some(if safe == "[Private sign-in data omitted]" {
                self.tracker
                    .summary()
                    .failure
                    .map(|_| format!("{}: {safe}", error::category(&raw)))
                    .unwrap_or(safe)
            } else {
                safe
            });
            true
        } else {
            self.retry = None;
            cancelled && error.is_some()
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Collapse,
    Close,
    Cancel,
    Retry,
    Prioritize(usize),
    Details,
    Back,
    Copy,
    Log,
}
fn source(origin: Origin) -> &'static str {
    match origin {
        Origin::Server => "Your server",
        Origin::Provider(label) => label,
        Origin::Cache => "This PC",
    }
}

impl Desktop {
    pub(super) fn run_download<T, F, D>(&mut self, label: &'static str, work: F, done: D)
    where
        T: Send + 'static,
        F: FnOnce(Hub, Job) -> Result<T> + Clone + Send + 'static,
        D: FnOnce(&mut Self, T) -> Result<()> + Clone + Send + 'static,
    {
        if self.busy() || self.quit {
            return;
        }
        let (again, accept) = (work.clone(), done.clone());
        let retry = move |app: &mut Desktop| -> Result<()> {
            ensure!(!app.busy(), "Wait for the current operation to finish.");
            ensure!(
                app.kind() != Some(Kind::Client) || !app.hub.active(&app.id()),
                "Stop the client before changing mods"
            );
            app.run_download(label, again, accept);
            Ok(())
        };
        let tracker = Tracker::default();
        let copy = tracker.clone();
        self.run(
            label,
            move |hub, mut job| {
                job.watch_downloads(copy);
                work(hub, job)
            },
            done,
        );
        self.downloads = Drawer {
            active: true,
            retry: Some(Box::new(retry)),
            tracker,
            ..Default::default()
        };
    }
    pub(super) fn record_download_failure(&mut self, error: &anyhow::Error, task: Option<&Task>) {
        if error.is::<crate::management::DownloadsDisabled>() {
            self.update_download_access(false);
            self.downloads.retry = None;
        }
        let (_, id) = self.record_task_error(error, task);
        self.downloads.error_entry = Some(id);
    }
    // Occupy dedicated space, never the next file's Download or Disable button.
    pub(super) fn download_strip(&mut self, ui: &mut Ui, bounds: Rect) -> f32 {
        let d = &mut self.downloads;
        if !d.collapsed
            || d.tracker.is_empty()
            || self.preferences.open
            || self.confirm.is_some()
            || self.notifications_open
            || self.sidebar
            || self.updates.popup
        {
            return 0.;
        }
        let event = panel::strip(
            ui,
            bounds,
            d.tracker.summary(),
            d,
            self.task.as_ref().map(|t| &t.job),
            self.task.is_none() && d.retry.is_some(),
        );
        if let Some(action) = event {
            self.transfer_action(ui.ctx(), action);
        }
        59.
    }

    pub(super) fn show_content_downloads(&mut self, ctx: &Context) {
        let d = &mut self.downloads;
        if (!d.active && d.finished.is_none())
            || self.preferences.open
            || self.confirm.is_some()
            || self.notifications_open
            || self.sidebar
            || self.updates.popup
        {
            return;
        }
        if let Some(t) = d.finished {
            if d.collapsed
                && !d.details
                && t.elapsed() >= Duration::from_secs(5)
                && d.error.is_none()
            {
                *d = Drawer::default();
                return;
            }
            let remaining = Duration::from_secs(5).saturating_sub(t.elapsed());
            if !remaining.is_zero() {
                ctx.request_repaint_after(remaining);
            }
        }
        if d.active {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if d.collapsed && !d.details {
            return;
        }
        let rows = d.tracker.entries();
        if rows.is_empty() {
            return;
        }
        let retry = !d.active && self.task.is_none() && d.retry.is_some();
        let cancel = d.active
            && self
                .task
                .as_ref()
                .is_some_and(|task| !task.job.committing() && task.job.check().is_ok());
        let event = if d.details {
            rows.iter()
                .find(|r| r.stage == Stage::Failed)
                .zip(d.error.as_deref())
                .and_then(|(file, reason)| {
                    error::modal(ctx, file, reason, retry, d.error_entry.is_some())
                })
        } else {
            panel::draw(
                ctx,
                d,
                &rows,
                cancel,
                retry,
                self.task.as_ref().map(|t| &t.job),
            )
        };
        if let Some(action) = event {
            self.transfer_action(ctx, action);
        }
    }

    fn transfer_action(&mut self, ctx: &Context, action: Action) {
        let d = &mut self.downloads;
        match action {
            Action::Collapse => {
                d.collapsed = !d.collapsed;
                if d.collapsed && d.finished.is_some() {
                    d.finished = Some(Instant::now());
                }
            }
            Action::Close if d.active => d.collapsed = true,
            Action::Close => *d = Drawer::default(),
            Action::Details => d.details = true,
            Action::Back => d.details = false,
            Action::Prioritize(index) => d.tracker.prioritize(index),
            Action::Cancel => {
                if d.active
                    && let Some(task) = &self.task
                    && !task.job.committing()
                {
                    task.job.request_cancel();
                }
            }
            Action::Retry => {
                if !d.active
                    && self.task.is_none()
                    && let Some(again) = d.retry.take()
                {
                    d.details = false;
                    let result = again(self);
                    self.handle(result);
                }
            }
            Action::Copy => {
                if let Some((file, reason)) = d
                    .tracker
                    .entries()
                    .iter()
                    .find(|r| r.stage == Stage::Failed)
                    .zip(d.error.as_deref())
                {
                    ctx.copy_text(error::report(file, reason));
                }
            }
            Action::Log => {
                if let Some(id) = d.error_entry {
                    d.details = false;
                    self.open_log_entry(id);
                }
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
impl Desktop {
    pub(super) fn set_fixture_download_age(&mut self, elapsed: Duration, pause: Duration) {
        // Sample the intended pause regardless of the time it took to paint.
        self.downloads.tracker.sample_progress_age(pause);
        if let Some(finished) = &mut self.downloads.finished {
            let now = Instant::now();
            *finished = now.checked_sub(elapsed).unwrap_or(now);
        }
    }

    pub(super) fn fixture_bulk_downloads(&mut self, count: usize, prepared: usize) -> Tracker {
        let mut job = Job::observed();
        let d = &mut self.downloads;
        *d = Drawer {
            active: true,
            ..Drawer::default()
        };
        job.watch_downloads(d.tracker.clone());
        let names: Vec<_> = (0..count).map(|n| format!("File-{n:04}.jar")).collect();
        let queue = job.schedule(count, |i| (&names[i], Origin::Server, Some(1 << 20)));
        for _ in 0..prepared {
            queue.claim().unwrap().1.stage_file(Stage::Staged);
        }
        let (first, worker) = queue.claim().unwrap();
        worker.cached();
        worker.stage_file(Stage::Verifying);
        d.tracker.sample(|rows| rows[first].bytes = 1 << 19);
        d.tracker.clone()
    }

    pub(super) fn fixture_downloads(&mut self, name: &str) -> Result<()> {
        self.fixture_mods("mods-collapsed")?;
        let error_id = if matches!(name, "transfers-error" | "transfers-failed") {
            Some(self.record_error(&anyhow::anyhow!("Connection closed")).1)
        } else {
            None
        };
        let mut job = Job::observed();
        let d = &mut self.downloads;
        d.active = true;
        d.error_entry = error_id;
        d.retry = Some(Box::new(|_| Ok(())));
        d.collapsed = name == "transfers-mini";
        job.watch_downloads(d.tracker.clone());
        let queue = job.schedule(if name == "transferring" { 1 } else { 2 }, |i| {
            if i == 0 {
                (
                    "Blue-Skies-1.2.0.jar",
                    Origin::Provider("Modrinth"),
                    Some(10485760),
                )
            } else {
                ("Core-Library-1.2.jar", Origin::Server, None)
            }
        });
        queue.claim();
        d.tracker.sample(|v| {
            v[0].bytes = 4404019;
            v[0].speed = 1572864;
        });
        if matches!(
            name,
            "transfers-complete" | "transfers-failed" | "transfers-error"
        ) {
            queue.claim();
            d.tracker.sample(|v| {
                v[0].stage = Stage::Completed;
                v[1].bytes = 22;
                v[1].size = Some(100);
            });
            if name != "transfers-complete" {
                d.tracker.sample(|v| {
                    v[1].stage = Stage::Failed;
                });
                d.error = Some("Connection closed".into());
                d.details = name == "transfers-error";
                d.collapsed = true;
                d.active = false;
                d.finished = Some(Instant::now());
            }
        }
        if matches!(name, "transfers-partial" | "transfers-slow") {
            queue.claim();
            d.tracker.sample(|rows| {
                for (row, (bytes, size)) in rows
                    .iter_mut()
                    .zip([(4096, 2_085_418), (2_183_650, 2_183_651)])
                {
                    row.origin = Origin::Server;
                    row.speed = 0;
                    row.bytes = bytes;
                    row.size = Some(size);
                }
                if name == "transfers-slow" {
                    rows[0].attempt = 2;
                    rows[1].bytes += 1;
                    rows[1].sample_write();
                }
            });
        }
        if name == "transfers-done" {
            d.finish(None, false);
        }
        if d.active {
            self.task = Some(Task {
                label: "Installing files".into(),
                job,
                started: Instant::now(),
            });
        }
        Ok(())
    }
}
