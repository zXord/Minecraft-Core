use super::*;

const BLUE: Color32 = rgb(0x4dc2f3);

fn meter(ui: &Ui, r: Rect, fraction: Option<f32>) {
    surface(ui, r, 4, BUTTON, Stroke::NONE);
    let (left, length) = fraction.map_or_else(
        || {
            let tick = ui.input(|i| i.time as f32);
            (0.325 * (1. + (tick * 3.).sin()), 0.35)
        },
        |fraction| (0., fraction.clamp(0., 1.)),
    );
    if length > 0. {
        surface(
            ui,
            at(
                r.left() + r.width() * left,
                r.top(),
                r.width() * length,
                r.height(),
            ),
            4,
            BLUE,
            Stroke::NONE,
        );
    }
}

pub(super) fn checking(ui: &Ui, r: Rect, task: &Task) {
    let p = task.job.progress();
    let card = at(r.left(), r.top() - 4., r.width(), 69.69);
    surface(ui, card, 5, PANEL, Stroke::new(1_f32, rgb(0x305473)));
    let x = card.left() + 13.;
    let y = card.top() + 13.;
    let label = if p.label.is_empty() {
        "Loading installed mods..."
    } else {
        &p.label
    };
    truncate(
        ui,
        at(x, y, r.width() - 166., 19.69),
        label,
        medium(13.12),
        TEXT,
        Align::Min,
    );
    if p.total > 0 {
        end(
            ui,
            pos2(card.right() - 13., y + 10.),
            format!("{} / {}", p.completed, p.total),
            bold(13.12),
            BLUE,
        );
    }
    meter(
        ui,
        at(x, y + 27.69, card.width() - 26., 8.),
        (p.total > 0).then(|| p.fraction()),
    );
}

pub(super) fn updating(ui: &mut Ui, r: Rect, task: &Task) {
    let p = task.job.progress();
    let traffic = task.job.traffic();
    let backup = backup_summary(&p);
    let progress = if backup.is_none() && traffic.transferring() {
        traffic.fraction()
    } else {
        (p.total > 0).then(|| p.fraction())
    };
    surface(ui, r, 6, PANEL, Stroke::new(1_f32, BUTTON));
    let x = r.left() + 17.;
    let cancelling = task.job.check().is_err();
    let can_cancel = !cancelling && !task.job.committing();
    let heading = if cancelling {
        "Cancelling update…"
    } else {
        backup
            .as_ref()
            .map_or("Updating server", |(title, _)| *title)
    };
    left(ui, pos2(x, r.top() + 30.6), heading, bold(16.), TEXT);
    if can_cancel
        && ActionStyle::Quiet.button(
            ui,
            at(r.right() - 102., r.top() + 12., 88., 36.),
            None,
            "Cancel",
            true,
            14.,
        )
    {
        task.job.request_cancel();
    }
    if let Some(n) = progress
        && !cancelling
    {
        let percent = if backup.is_some() {
            p.percent().unwrap_or(0)
        } else {
            (n * 100.).floor() as u64
        };
        end(
            ui,
            pos2(r.right() - 17., r.top() + 63.),
            format!("{}%", percent.min(100)),
            medium(14.4),
            BLUE,
        );
    }
    let summary = transfer_summary(&task.job);
    let message = if let Some((_, detail)) = &backup {
        detail
    } else if !summary.is_empty() {
        &summary
    } else if p.label.is_empty() {
        "Preparing server runtime"
    } else {
        &p.label
    };
    truncate(
        ui,
        at(x, r.top() + 52.2, r.width() - 95., 21.6),
        message,
        regular(14.4),
        LIGHT,
        Align::Min,
    );
    meter(ui, at(x, r.top() + 91., r.width() - 34., 8.), progress);
}
pub(super) fn failure_height(ui: &Ui, width: f32, text: Option<&str>) -> f32 {
    text.map_or(0., |message| {
        80. + lines_height(ui, width - 36., message, regular(14.), 21.)
    })
}
pub(super) fn failure(ui: &Ui, r: Rect, label: &str, message: &str) {
    let card = at(r.left(), r.top(), r.width(), r.height() - 24.);
    surface(
        ui,
        card,
        5,
        rgb(0x39262c),
        Stroke::new(1_f32, rgb(0x733d48)),
    );
    left(ui, card.min + vec2(18., 23.), label, bold(14.), ERROR);
    paragraph(
        ui,
        at(
            card.left() + 18.,
            card.top() + 39.,
            card.width() - 36.,
            card.height() - 50.,
        ),
        message,
        regular(14.),
        TEXT,
        21.,
        false,
    );
}
