use super::*;
use egui::Stroke;

pub(super) fn disclosure<'a>(
    ui: &mut Ui,
    open: &mut std::collections::BTreeSet<String>,
    title: &str,
    count: usize,
    path: impl Fn(usize) -> &'a str,
) {
    let name = format!("{title} ({})", number(count as u64));
    if count == 0 {
        return;
    }
    let r = row(ui, 39.);
    let b = hit(ui, r, &name, true);
    if b.clicked() && !open.insert(title.to_string()) {
        open.remove(title);
    }
    let expanded = open.contains(title);
    surface(ui, r, 8, tint(PANEL, &b), Stroke::new(1_f32, BORDER));
    glyph(
        ui,
        r.left_center() + vec2(20., 0.),
        if expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        18.,
        DIM,
    );
    left(
        ui,
        r.left_center() + vec2(38., 0.),
        name,
        medium(16.),
        if title == "Removals" { WARN } else { TEXT },
    );
    focus(ui, &b);
    if expanded {
        paths(ui, title, count, path);
    }
    row(ui, 7.);
}

pub(super) fn paths<'a>(ui: &mut Ui, title: &str, count: usize, path: impl Fn(usize) -> &'a str) {
    row(ui, 3.2);
    let height = (count.min(10) as f32 * 24.).min(240.);
    let area = row(ui, height);
    child(ui, area, ("pack-files", title), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(area));
        ui.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical()
            .max_height(height)
            .id_salt(title)
            .show_rows(ui, 24., count, |ui, range| {
                for i in range {
                    let r = row(ui, 24.);
                    left(ui, r.left_center() + vec2(4., 0.), "•", regular(16.), TEXT);
                    let text = at(r.left() + 20., r.top(), r.width() - 20., r.height());
                    truncate(ui, text, path(i), regular(16.), TEXT, Align::Min);
                    ui.interact(text, ui.id().with(i), egui::Sense::hover())
                        .on_hover_text(path(i));
                }
            });
    });
}
