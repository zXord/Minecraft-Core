use super::*;
use guide::{Role, Side};

impl Guide {
    pub(super) fn title(&self, ui: &mut Ui, bounds: Rect, multiple: bool) {
        let p = bounds.left_top();
        let icon = at(p.x, p.y + 3., 46., 46.);
        surface(ui, icon, 12, rgb(0x373745), Stroke::NONE);
        glyph(ui, icon.center(), Icon::Blocks, 26., CORAL);
        let (title, by) = if let Some(note) = &self.linked {
            ("Review linked updates".to_owned(), note.clone())
        } else if let Some(note) = &self.missing_copy {
            ("One more copy needed".to_owned(), note.clone())
        } else {
            let title = match self.required {
                1 => "1 required dependency".to_owned(),
                n => format!("{n} required dependencies"),
            };
            let by = if multiple {
                "Needed for these updates".to_owned()
            } else {
                format!("Needed by {}", self.rows[0].title)
            };
            (title, by)
        };
        left(ui, p + vec2(60., 12.), title, bold(22.), WHITE);
        let sub = at(p.x + 60., p.y + 28., bounds.width() - 60., 23.);
        truncate(ui, sub, &by, medium(15.), DIM, Align::Min);
        ui.interact(sub, ui.id().with("dependency-parent"), egui::Sense::hover())
            .on_hover_text(by);
    }

    pub(super) fn location(
        &self,
        ui: &mut Ui,
        target: Rect,
        active: usize,
        supported: [bool; 4],
        enabled: bool,
    ) -> Option<usize> {
        let label = if self.rows.is_empty() {
            "Location"
        } else {
            "Main mod"
        };
        left(ui, target.left_center(), label, medium(14.4), WHITE);
        let mut labels = LOCATION_NAMES;
        labels[3] = "Unassigned";
        let choices = labels
            .iter()
            .enumerate()
            .filter(|(i, _)| supported[*i])
            .map(|(_, label)| *label)
            .collect::<Vec<_>>();
        let suggested = self.suggestion.filter(|s| supported[s.index()]);
        let reserved = if suggested.is_some() { 168. } else { 0. };
        let inset = if suggested.is_some() { 104. } else { 135. };
        let selector = at(
            target.left() + inset,
            target.center().y - 18.,
            target.width() - inset - reserved,
            36.,
        );
        let selected = select_box(ui, selector, labels[active], &choices, enabled, 14.)
            .and_then(|i| labels.iter().position(|label| *label == choices[i]));
        if let Some(side) = suggested {
            let r = at(
                selector.right() + 10.,
                selector.top(),
                reserved - 10.,
                selector.height(),
            );
            if active == side.index() {
                glyph(
                    ui,
                    r.left_center() + vec2(17., 0.),
                    Icon::CircleCheck,
                    16.,
                    GOOD,
                );
                left(
                    ui,
                    r.left_center() + vec2(31., 0.),
                    "Suggested",
                    medium(14.),
                    GOOD,
                );
            } else {
                let label = format!("Use {}", side.label().to_lowercase());
                let button = hit_id(ui, ui.id().with("suggested-side"), r, &label, enabled);
                let fg = if button.hovered() { WHITE } else { LIGHT };
                glyph(
                    ui,
                    r.left_center() + vec2(16., 0.),
                    Icon::Lightbulb,
                    16.,
                    fg,
                );
                left(ui, r.left_center() + vec2(29., 0.), &label, medium(14.), fg);
                focus(ui, &button);
                if button
                    .on_hover_text("Use the suggested location for these mods")
                    .clicked()
                {
                    return Some(side.index());
                }
            }
        }
        selected.filter(|i| *i != active)
    }

    pub(super) fn table(
        &self,
        ui: &mut Ui,
        editable: bool,
        enabled: bool,
        installed: &[Item],
    ) -> Option<(String, bool)> {
        let mut changed = None;
        let controls = editable && self.rows.iter().any(|r| r.choice.is_some());
        let header = row(ui, 29.);
        let support_x = header.right() - if controls { 213. } else { 180. };
        let target_x = header.right() - if controls { 82. } else { 61. };
        left(
            ui,
            header.left_center() + vec2(11., 0.),
            "Mod",
            medium(13.),
            MUTED,
        );
        mid(
            ui,
            pos2(support_x, header.center().y),
            "Supports",
            medium(13.),
            MUTED,
        );
        mid(
            ui,
            pos2(target_x, header.center().y),
            "Install on",
            medium(13.),
            MUTED,
        );
        for (i, item) in self.rows.iter().enumerate() {
            let inline = item.inline_change();
            for change in item.changes.iter().filter(|_| !inline) {
                let line = row(ui, 26.);
                truncate(
                    ui,
                    line.shrink2(vec2(10., 0.)),
                    change,
                    medium(13.),
                    WARN,
                    Align::Min,
                );
                ui.interact(
                    line,
                    ui.next_auto_id().with(("previous", i)),
                    egui::Sense::hover(),
                )
                .on_hover_text(format!(
                    "{change}\n{} → {}",
                    item.replaces.join(", "),
                    item.file
                ));
            }
            let r = row(ui, if inline { 60. } else { 54. });
            let root = item.role == Role::Requested;
            let center = if inline { r.top() + 18. } else { r.center().y };
            let color = if root { BUTTON } else { DARK };
            surface(ui, r, 7, color, Stroke::NONE);
            let mut x = r.left() + 40.;
            if let Some(old) = item
                .installed
                .and_then(|i| installed.get(i))
                .filter(|old| old.project_id == item.project)
            {
                mod_icon(ui, at(r.left() + 9., r.center().y - 16., 32., 32.), old);
                x += 10.;
            } else {
                let icon = if root { Icon::Box } else { Icon::Link };
                glyph(
                    ui,
                    r.left_center() + vec2(21., 0.),
                    icon,
                    17.,
                    if root { LIGHT } else { MUTED },
                );
            }
            let w = support_x - x - 55.;
            let top = if item.detail.is_empty() {
                center - 10.
            } else {
                r.top() + 7.
            };
            truncate(
                ui,
                at(x, top, w, 20.),
                &item.title,
                medium(15.),
                WHITE,
                Align::Min,
            );
            if inline {
                let change = &item.changes[0];
                let width = r.right() - x - 10.;
                truncate(
                    ui,
                    at(x, r.top() + 32., width, 20.),
                    change,
                    medium(13.2),
                    if change.contains('→') { GOOD } else { WARN },
                    Align::Min,
                );
            } else if !item.detail.is_empty() {
                truncate(
                    ui,
                    at(x, top + 21., w, 17.),
                    &item.detail,
                    regular(12.8),
                    MUTED,
                    Align::Min,
                );
            }
            let (tag, fg, bg) = match item.support {
                Some(Side::Both) => ("Both", GOOD, rgb(0x154143)),
                Some(Side::Client) => ("Client only", LIGHT, rgb(0x153858)),
                Some(Side::Server) => ("Server only", WARN, rgb(0x453538)),
                _ => ("Not listed", MUTED, PANEL),
            };
            let pill = Rect::from_center_size(
                pos2(support_x, center),
                vec2(width(ui, tag, medium(13.)) + 20., 24.),
            );
            surface(ui, pill, 7, bg, Stroke::NONE);
            mid(ui, pill.center(), tag, medium(13.), fg);
            let mut hover = r;
            if let Some(required) = item.choice.filter(|_| editable) {
                let bar = Rect::from_center_size(pos2(target_x, center), vec2(150., 34.));
                hover.max.x = bar.left() - 3.;
                if let Some(both) = side_choice(ui, bar, item, required, enabled) {
                    changed = Some((item.version.clone(), both));
                }
            } else {
                mid(
                    ui,
                    pos2(target_x, center),
                    item.target.label(),
                    medium(14.),
                    if item.mismatch() { WARN } else { WHITE },
                );
            }
            ui.interact(
                hover,
                ui.id().with(("review-file", i)),
                egui::Sense::hover(),
            )
            .on_hover_text(if inline {
                format!(
                    "{}\n{}\n{} → {}\n{}",
                    item.title,
                    item.changes[0],
                    item.replaces.join(", "),
                    item.file,
                    item.detail
                )
            } else {
                format!("{}\n{}\n{}", item.title, item.file, item.detail)
            });
            row(ui, 4.);
        }
        changed
    }
}

fn side_choice(
    ui: &mut Ui,
    bar: Rect,
    item: &guide::FileRow,
    required: Side,
    enabled: bool,
) -> Option<bool> {
    surface(ui, bar, 8, BASE, Stroke::new(1_f32, BORDER));
    let inset = bar.shrink(3.);
    let split = inset.left() + 90.;
    let mut changed = None;
    for both in [false, true] {
        let mut rect = inset;
        if both {
            rect.min.x = split + 1.;
        } else {
            rect.max.x = split - 1.;
        }
        let side = if both { Side::Both } else { required };
        let active = side == item.target;
        let description = format!("{} · {}", item.title, side.label());
        let response = hit_id(
            ui,
            egui::Id::new(("dependency-side", item.project.as_str(), both)),
            rect,
            &description,
            enabled,
        );
        let ink = if active {
            surface(ui, rect, 5, tint(rgb(0x2c5375), &response), Stroke::NONE);
            WHITE
        } else if enabled && response.hovered() {
            surface(ui, rect, 5, BUTTON, Stroke::NONE);
            LIGHT
        } else {
            DIM
        };
        mid(
            ui,
            rect.center(),
            side.label(),
            medium(13.4),
            if enabled { ink } else { DULL },
        );
        focus(ui, &response);
        let extra = if required == Side::Client {
            "server"
        } else {
            "client"
        };
        if response
            .on_hover_text(if both {
                format!("Also install {} on the {extra}", item.title)
            } else {
                format!("Keep {} with the main mod", item.title)
            })
            .clicked()
            && !active
            && enabled
        {
            changed = Some(both);
        }
    }
    changed
}
