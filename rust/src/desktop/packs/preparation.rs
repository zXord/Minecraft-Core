//! The inline inspection and planning panels share geometry, but only a
//! transfer has a byte percentage. Archive analysis can have an unknown total.
use super::*;
use crate::job::PackStep;
use egui::Stroke;

pub(super) struct Status {
    pub label: &'static str,
    detail: String,
    percent: Option<u8>,

    job: Job,
}

impl Desktop {
    pub(in crate::desktop) fn showing_preparation(&self) -> bool {
        matches!(
            self.page,
            Page::PackSetup | Page::PersonalPack | Page::Modpack
        ) && self.task.as_ref().is_some_and(|t| {
            matches!(
                t.label.as_str(),
                "Reading release archive"
                    | "Installing personal modpack"
                    | "Reading Modrinth pack"
                    | "Inspecting archive"
                    | "Reviewing server pack"
                    | "Reviewing server files"
                    | "Reviewing file choices"
                    | "Reviewing restore point"
                    | "Reviewing installed files"
            )
        })
    }
    pub(super) fn stop_preparation(&self) {
        if self.showing_preparation()
            && let Some(task) = &self.task
        {
            task.job.request_cancel();
        }
    }
    pub(super) fn preparation(&self) -> Option<Status> {
        self.task
            .as_ref()
            .filter(|_| self.showing_preparation())
            .map(Status::read)
    }
}

impl Status {
    fn read(task: &Task) -> Self {
        use PackStep::*;
        let job = task.job.clone();
        let progress = job.progress();
        let flow = job.traffic();
        let installing = task.label == "Installing personal modpack";
        let planning = task.label.starts_with("Reviewing");
        let checking = task.label == "Reviewing restore point";
        let step = progress.pack_step;
        let downloading = flow.transferring() && matches!(step, None | Some(Asset | Downloads));
        let label = if job.check().is_err() {
            "Cancelling…"
        } else if downloading && flow.reusing() {
            "Checking local copy"
        } else if downloading && installing {
            "Downloading pack files"
        } else if downloading && !planning {
            "Downloading archive"
        } else if checking {
            "Checking restore point"
        } else {
            match step {
                Some(Asset) => "Finding archive",
                Some(Workspace) => "Opening archive",
                Some(Verify) => "Verifying downloaded bytes",
                Some(Archive) => "Reading archive contents",
                Some(Safety) => "Checking archive safety",
                Some(Classify) => "Finding Minecraft version",
                Some(Assemble) if installing => "Extracting files",
                Some(Assemble) => "Assembling files",
                Some(Downloads) => "Downloading pack files",
                Some(Hash) if installing => "Indexing mods",
                Some(Hash) => "Hashing candidate files",
                Some(Scan) => "Scanning current server files",
                Some(Restore) => "Checking restore point",
                Some(Changes) => "Comparing files",
                Some(Capacity) => "Checking disk space",
                Some(Destination) if installing => "Saving your profile",
                Some(Destination) => "Checking folder",
                None if installing => "Preparing your profile",
                None if matches!(
                    task.label.as_str(),
                    "Reviewing installed files" | "Reviewing file choices"
                ) =>
                {
                    "Scanning current server files"
                }
                None if planning => "Checking folder",
                None => "Finding release",
            }
        };
        let counting = planning || installing && matches!(step, Some(Assemble | Hash));
        let items = (counting && progress.total > 0 && progress.completed <= progress.total)
            .then_some((progress.completed, progress.total));
        let (fraction, detail) = if downloading {
            (flow.fraction(), transfer_summary(&job))
        } else if let Some((now, total)) = items {
            (
                Some(progress.fraction()),
                format!("{} of {} items", number(now), number(total)),
            )
        } else {
            (None, String::new())
        };
        let percent = fraction.map(|f| (f * 100.).floor() as u8);
        Self {
            label,
            detail,
            percent,
            job,
        }
    }

    pub(super) fn render(&self, ui: &mut Ui) {
        let heading = 24_f32;
        let track = if self.percent.is_some() { 10.4 } else { 8. };
        let detail_h = if self.detail.is_empty() {
            0.
        } else {
            lines_height(
                ui,
                ui.available_width() - 36.,
                &self.detail,
                regular(13.76),
                20.64,
            )
        };
        let r = row(ui, 28.8 + heading + 20.8 + track + detail_h);
        surface(ui, r, 12, DARK, Stroke::NONE);
        let p = r.min + vec2(20., 14.4);
        let w = r.width() - 36.;
        let cancel = at(r.right() - 90., r.top() + 8., 79., 34.);
        if pack_button(
            ui,
            cancel,
            "Cancel",
            false,
            !self.job.committing() && self.job.check().is_ok(),
        ) {
            self.job.request_cancel();
        }
        let title = at(p.x, p.y + heading - 24., w - 150., 24.);
        truncate(ui, title, self.label, bold(16.), WHITE, Align::Min);
        let center = p.y + heading + 10.4 + track * 0.5;
        let bar = at(p.x, center - 2.5, w, 5.);
        if let Some(percent) = self.percent {
            end(
                ui,
                p + vec2(w - 90., heading * 0.5),
                format!("{percent}%"),
                regular(16.),
                MP_FADE,
            );
            surface(ui, bar, 3, BUTTON, Stroke::new(1_f32, BUTTON));
            if percent > 0 {
                surface(
                    ui,
                    at(
                        bar.left(),
                        bar.top(),
                        w * percent as f32 / 100.,
                        bar.height(),
                    ),
                    2,
                    CORAL,
                    Stroke::NONE,
                );
            }
        } else {
            let bar = at(p.x, center - 4., w, 8.);
            surface(ui, bar, 4, BUTTON, Stroke::NONE);
            let start =
                ui.input(|i| 0.33 - 0.38 * (i.time as f32 * std::f32::consts::PI / 1.15).cos());
            let part = at(p.x + w * start, bar.top(), w * 0.34, 8.).intersect(bar);
            surface(ui, part, 4, CORAL, Stroke::NONE);
        }
        paragraph(
            ui,
            at(p.x, r.bottom() - 14.4 - detail_h, w, detail_h),
            &self.detail,
            regular(13.76),
            MP_FADE,
            20.64,
            false,
        );
        ui.add_space(16.);
    }
}
