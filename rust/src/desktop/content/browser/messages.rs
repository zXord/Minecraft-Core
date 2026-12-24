use super::*;

fn area(ui: &mut Ui, server: bool, h: f32) -> Rect {
    let r = row(ui, h);
    surface(ui, r, 8, if server { NIGHT } else { DARK }, Stroke::NONE);
    r
}
pub(super) fn message(ui: &mut Ui, server: bool, text: &str, color: Color32) {
    let h = lines_height(ui, ui.available_width() - 64., text, regular(16.), 24.);
    let r = area(ui, server, h + 64.);
    paragraph(ui, r.shrink(32.), text, regular(16.), color, 24., true);
}
pub(super) fn rate_limit(ui: &mut Ui, server: bool, enabled: bool, wait: Duration) -> bool {
    let r = area(ui, server, 77.);
    let label = if wait > Duration::from_secs(3600) {
        "Retry in over an hour".into()
    } else if wait > Duration::from_secs(2) {
        let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() != 0);
        if seconds >= 120 {
            format!("Retry in {} min", seconds.div_ceil(60))
        } else {
            format!("Retry in {seconds}s")
        }
    } else {
        "Try again".into()
    };
    let width = (width(ui, &label, medium(16.)) + 42.).max(118.);
    glyph(
        ui,
        r.left_center() + vec2(30., 0.),
        Icon::History,
        22.,
        WARN,
    );
    let retry = at(r.right() - width - 16., r.center().y - 21., width, 42.);
    truncate(
        ui,
        at(
            r.left() + 54.,
            r.top(),
            retry.left() - r.left() - 64.,
            r.height(),
        ),
        if wait.is_zero() {
            "Modrinth paused this search"
        } else {
            "Modrinth needs a pause"
        },
        medium(17.),
        WHITE,
        Align::Min,
    );
    pack_button(ui, retry, &label, true, enabled)
}

pub(super) fn empty(
    ui: &mut Ui,
    server: bool,
    enabled: bool,
    kind: &str,
    hidden: bool,
    filter: &Filter,
) -> Option<Command> {
    let (msg, buttons) = if hidden {
        (
            "All results on this page are already installed.".to_owned(),
            vec![("Show installed results", Command::ShowInstalled)],
        )
    } else {
        let mut links = vec![];
        if filter.page > 1 {
            links.push(("Go to page 1", Command::Search(1)));
        }
        if filter.side != "all" && filter.kind == "mod" {
            links.push(("Show all mods", Command::ShowAll));
        }
        (
            format!("No {kind} found matching your current search and filters."),
            links,
        )
    };
    let w = ui.available_width() - 64.;
    let h = lines_height(ui, w, &msg, regular(16.), 24.);
    let r = area(
        ui,
        server,
        h + 64. + if buttons.is_empty() { 0. } else { 53. },
    );
    paragraph(ui, r.shrink(32.), &msg, regular(16.), MUTED, 24., true);
    let mut x = r.center().x + 4.
        - buttons
            .iter()
            .map(|(label, _)| width(ui, label, medium(16.)) + 40.)
            .sum::<f32>()
            * 0.5;
    for (label, command) in buttons {
        let w = width(ui, label, medium(16.)) + 32.;
        if ActionStyle::Primary.button(
            ui,
            at(x, r.bottom() - 69., w, 37.),
            None,
            label,
            enabled,
            16.,
        ) {
            return Some(command);
        }
        x += w + 8.;
    }
    None
}
