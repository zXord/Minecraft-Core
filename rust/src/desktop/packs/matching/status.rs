use super::*;

impl Desktop {
    pub(in crate::desktop) fn discard_client_review(&mut self) {
        self.pack.review = None;
        self.pack.target = None;
        self.pack.selected = None;
        self.pack.choices.clear();
        self.pack.decisions.clear();
        self.pack.client_issue = None;
        self.pack.expanded_sections.clear();
    }
    pub(in crate::desktop) fn matching_task(&self) -> Option<&Task> {
        let task = self.task.as_ref()?;
        (self.kind() == Some(Kind::Client)
            && matches!(
                task.label.as_str(),
                "Loading matching client pack"
                    | "Reviewing client pack"
                    | "Reviewing installed files"
                    | "Applying pack changes"
                    | "Verifying installed client pack"
                    | "Checking matching pack requirement"
            ))
        .then_some(task)
    }
    pub(in crate::desktop) fn matching_failed(&mut self, error: &anyhow::Error) {
        if error.is::<management::DownloadsDisabled>() {
            self.update_download_access(false);
        }
        self.discard_client_review();
        self.friend.verified = false;
        let message = crate::diagnostics::scrub(&format!("{error:#}"));
        self.log(message.clone(), true);
        self.pack.client_issue = Some(message);
    }
}

pub(in crate::desktop::packs) fn error(ui: &mut Ui, message: &str) {
    let color = rgb(0xf3d6dc);
    let h = lines_height(ui, ui.available_width() - 14., message, regular(16.), 24.);
    let r = row(ui, h);
    surface(
        ui,
        at(r.left(), r.top(), 3., h),
        0,
        rgb(0xbc8792),
        Stroke::NONE,
    );
    paragraph(
        ui,
        at(r.left() + 14., r.top(), r.width() - 14., h),
        message,
        regular(16.),
        color,
        24.,
        false,
    );
    row(ui, 8.);
}

pub(in crate::desktop::packs) fn meter(ui: &mut Ui, r: Rect, task: &Task, fraction: Option<f32>) {
    let w = r.width();
    let bar = at(r.left(), r.top() + 5., w, 8.);
    surface(ui, bar, 4, BUTTON, Stroke::NONE);
    let (start, len) = fraction.map_or_else(
        || {
            (
                0.35 * (1. + (task.started.elapsed().as_secs_f32() * 3.).sin()),
                0.3,
            )
        },
        |f| (0., f),
    );
    if len > 0. {
        surface(
            ui,
            at(bar.left() + start * w, bar.top(), w * len, 8.),
            4,
            CORAL,
            Stroke::NONE,
        );
    }
}

pub(super) fn progress(ui: &mut Ui, task: &Task) {
    let flow = task.job.traffic();
    let p = task.job.progress();
    let cancelling = task.job.check().is_err();
    let saving = task.job.committing();
    let waiting = flow.files.is_some() && flow.quiet_seconds >= 3 && !cancelling && !saving;
    let phase = if cancelling {
        "Cancelling…"
    } else if saving {
        "Saving changes"
    } else if waiting && flow.local_writes > 0 {
        "Saving files locally"
    } else if waiting {
        "Waiting for files"
    } else if flow.reusing() {
        "Checking local copy"
    } else if flow.transferring() {
        if task.label == "Loading matching client pack" {
            "Downloading client pack"
        } else if p.label.starts_with("Downloading Java") {
            "Downloading Java"
        } else if p.label.starts_with("Downloading Minecraft") {
            "Downloading Minecraft"
        } else if flow.active == 0 {
            "Preparing files"
        } else {
            "Downloading files"
        }
    } else if p.label.starts_with("Verifying") || p.label.starts_with("Checking") {
        "Checking files"
    } else {
        match task.label.as_str() {
            "Loading matching client pack" => "Checking client pack",
            "Reviewing client pack" => "Checking existing files",
            "Applying pack changes" => "Installing client pack",
            "Checking matching pack requirement" => "Checking the required pack",
            s => s,
        }
    };
    row(ui, 10.);
    let title = row(ui, 48.);
    truncate(
        ui,
        at(
            title.left(),
            title.top(),
            title.width() - 116.,
            title.height(),
        ),
        phase,
        bold(25.),
        WHITE,
        Align::Min,
    );
    if !saving
        && option_button(
            ui,
            at(title.right() - 104., title.top() + 3., 104., 42.),
            "Cancel",
            false,
            !cancelling,
        )
    {
        task.job.request_cancel();
    }
    let source = if waiting {
        format!("No progress for {} s", flow.quiet_seconds)
    } else {
        transfer_origin(&task.job)
    };
    let (fraction, count) = if flow.transferring() {
        (flow.fraction(), transfer_amount(flow))
    } else if p.total > 1 {
        (
            Some(p.fraction()),
            format!("{} / {}", number(p.completed), number(p.total)),
        )
    } else {
        (None, String::new())
    };
    if !count.is_empty() || !source.is_empty() {
        let line = row(ui, 38.);
        let reserve = if count.is_empty() { 0. } else { 208. };
        truncate(
            ui,
            at(
                line.left(),
                line.top(),
                line.width() - reserve,
                line.height(),
            ),
            &source,
            medium(16.),
            LIGHT,
            Align::Min,
        );
        end(ui, line.right_center(), count, medium(16.), TEXT);
    }
    let r = row(ui, 26.);
    meter(ui, r, task, fraction);
    if flow.batch_received > 0 {
        let info = row(ui, 23.);
        let provider = task.job.active_sources();
        if waiting && flow.local_writes == 0 && !provider.is_empty() {
            truncate(
                ui,
                at(info.left(), info.top(), info.width() - 175., info.height()),
                &provider,
                regular(14.),
                DIM,
                Align::Min,
            );
        }
        end(
            ui,
            info.right_center(),
            format!("{} received", human_bytes(flow.batch_received)),
            regular(14.),
            DIM,
        );
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(75));
}
