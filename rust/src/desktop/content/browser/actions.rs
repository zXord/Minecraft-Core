//! A single click selects the target and installs the current compatible release.
//! Keep the header and the install strip separate so a title click never writes files.
use super::*;

const TARGETS: [(&str, &str); 4] = [
    ("Server only", "Install on this server"),
    (
        "Client only",
        "Share with players without loading it on the server",
    ),
    ("Both", "Install on the server and share with players"),
    ("Unassigned", "Save for later without loading or sharing it"),
];

pub(super) fn supported(hit: &Hit, target: usize) -> bool {
    let server = hit.server_side != "unsupported";
    let client = hit.client_side != "unsupported";
    match target {
        0 => server,
        1 => client,
        2 => server && client,
        _ => true,
    }
}

pub(super) fn strip(ui: &mut Ui, area: Rect, hit: &Hit, enabled: bool) -> Option<Command> {
    let w = (area.width() - 71.).min(390.);
    let label = pos2(area.right() - w - 10., area.center().y);
    end(ui, label, "Install", medium(13.), MUTED);
    let bar = at(area.right() - w, area.top(), w, area.height());
    surface(ui, bar, 8, DARK, Stroke::new(1_f32, LINE));
    let mut left = bar.left() + 2.;
    let mut command = None;
    for (i, (title, detail)) in TARGETS.into_iter().enumerate() {
        let fraction = [0.28, 0.26, 0.16, 0.30][i];
        let rect = at(left, bar.top() + 2., fraction * (w - 4.), bar.height() - 4.);
        left = rect.right();
        let allowed = supported(hit, i);
        let active = enabled && allowed;
        let button = hit_id(
            ui,
            egui::Id::new(("browse-install", &hit.project_id, i)),
            rect,
            &format!("Install {} · {title}", hit.title),
            active,
        );
        if i > 0 {
            ui.painter().line_segment(
                [
                    rect.left_center() - vec2(0., 7.),
                    rect.left_center() + vec2(0., 7.),
                ],
                Stroke::new(1_f32, LINE),
            );
        }
        let color = if !active {
            rgb(0x7c91a8)
        } else if button.hovered() || button.has_focus() {
            surface(ui, rect, 6, tint(PRIMARY, &button), Stroke::NONE);
            DARK
        } else {
            LIGHT
        };
        mid(
            ui,
            rect.center(),
            title,
            medium(if w < 340. { 12. } else { 13. }),
            color,
        );
        focus(ui, &button);
        if active && button.clicked() {
            command = Some(Command::Latest(hit.clone(), i));
        }
        if !allowed {
            button.on_hover_text("The author marks this side as unsupported.");
        } else if active {
            button.on_hover_text(detail);
        }
    }
    command
}

pub(super) fn installed_label(ui: &Ui, area: Rect, project: &str, items: &[Item], host: bool) {
    let mut p = area.right_center();
    if host {
        let has = |location| {
            items
                .iter()
                .any(|item| item.project_id == project && item.location == location)
        };
        let destination = match (
            has(Location::Mods),
            has(Location::Shared),
            has(Location::Unassigned),
        ) {
            (true, true, _) => "Both",
            (true, false, _) => "Server only",
            (false, true, _) => "Client only",
            (false, false, true) => "Unassigned",
            _ => "",
        };
        if !destination.is_empty() {
            p.x = end(ui, p, destination, medium(13.), MUTED).left() - 12.;
        }
    }
    let status = end(ui, p, "Installed", medium(14.), GOOD);
    glyph(
        ui,
        status.left_center() - vec2(14., 0.),
        Icon::Check,
        16.,
        GOOD,
    );
}
