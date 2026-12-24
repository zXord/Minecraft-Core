use super::*;

pub(super) enum Action {
    Details,
    Watch(mods::Watch, bool),
}
pub(super) struct Row<'a> {
    pub item: &'a Change,
    pub i: usize,
    pub open: bool,
    pub enabled: bool,
}

fn link(ui: &Ui, p: egui::Pos2) {
    let stroke = Stroke::new(1.1_f32, DIM);
    for points in [
        vec![(-1., -3.), (-5., -3.), (-5., 5.), (3., 5.), (3., 1.)],
        vec![(1., -5.), (5., -5.), (5., -1.)],
        vec![(5., -5.), (-1., 1.)],
    ] {
        ui.painter().line(
            points.into_iter().map(|(x, y)| p + vec2(x, y)).collect(),
            stroke,
        );
    }
}
fn arrow(ui: &Ui, p: egui::Pos2, down: bool) {
    let points = if down {
        [(-3.6, -2.), (0., 1.8), (3.6, -2.)]
    } else {
        [(-2., -3.6), (1.8, 0.), (-2., 3.6)]
    };
    ui.painter().line(
        points.map(|(x, y)| p + vec2(x, y)).to_vec(),
        Stroke::new(1.3_f32, DIM),
    );
}

impl Row<'_> {
    fn button(&self, ui: &Ui, r: Rect, kind: &str, label: &str) -> bool {
        let id = egui::Id::new(("version-result", self.i, kind));
        let response = hit_id(ui, id, r, label, self.enabled).on_hover_text(label);
        surface(
            ui,
            r,
            4,
            tint(Color32::from_white_alpha(16), &response),
            Stroke::new(1_f32, Color32::from_white_alpha(40)),
        );
        focus(ui, &response);
        self.enabled && response.clicked()
    }
    pub(super) fn show(
        &self,
        ui: &Ui,
        r: Rect,
        runtime: &Runtime,
        watched: &[mods::Watch],
    ) -> Result<Option<Action>> {
        let item = self.item;
        let y = r.top() + 22.;
        let x = r.left() + 8.;
        let mut edge = r.right() - 8.;
        let mut result = None;
        if let Some(project) = &item.project {
            if item.effect == Effect::Disable {
                let target = mods::Watch::new(
                    project,
                    &item.name,
                    &runtime.minecraft_version,
                    &runtime.loader_family,
                    &runtime.loader_version,
                )?;
                let watching = watched.iter().any(|w| w.key() == target.key());
                let action = if watching {
                    "Remove watch"
                } else {
                    "Watch for availability"
                };
                let b = at(edge - 32., y - 13., 32., 26.);
                if self.button(ui, b, "watch", action) {
                    result = Some(Action::Watch(target, !watching));
                }
                emoji(ui, b.center(), if watching { "🔔" } else { "🔕" }, 12.8);
                edge = b.left() - 4.;
            }
            let b = at(edge - 26., y - 13., 26., 26.);
            if self.button(ui, b, "link", "Open Modrinth page") {
                let id = crate::net::segment(project)?;
                ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                    "https://modrinth.com/mod/{id}"
                )));
            }
            link(ui, b.center());
            edge = b.left() - 4.;
        }
        let b = at(edge - 26., y - 13., 26., 26.);
        let label = if self.open {
            "Hide mod details"
        } else {
            "Show mod details"
        };
        if self.button(ui, b, "details", label) {
            result = Some(Action::Details);
        }
        arrow(ui, b.center(), self.open);
        edge = b.left() - 8.;
        if let Some((to, _)) = &item.target {
            let old = (!item.version.is_empty()).then_some(item.version.as_str());
            let change = choice_label(old, to);
            let badge = super::super::version_badge(ui, at(x, y - 14., edge - x, 28.), &change);
            edge = badge.left() - 8.;
        } else {
            if item.effect == Effect::Keep {
                let size = width(ui, "Compatible", medium(13.6));
                end(ui, pos2(edge, y), "Compatible", medium(13.6), GOOD);
                emoji(ui, pos2(edge - size - 13., y), "✅", 13.);
                edge -= size + 37.;
            } else {
                let text = if item.effect == Effect::Disable {
                    "No compatible version found"
                } else {
                    "Check manually"
                };
                let font = italic(13.6);
                let size = width(ui, text, font.clone()).min((edge - x) * 0.55);
                truncate(
                    ui,
                    at(edge - size - 1., y - 15., size + 1., 30.),
                    text,
                    font,
                    rgb(0xff8a65),
                    Align::Max,
                );
                edge -= size + 16.;
            }
            if !item.version.is_empty() {
                let font = regular(13.6);
                let w = (width(ui, &item.version, font.clone()) + 1.).min((edge - x) * 0.4);
                truncate(
                    ui,
                    at(edge - w, y - 14., w, 28.),
                    &item.version,
                    font,
                    MUTED,
                    Align::Max,
                );
                edge -= w + 8.;
            }
        }
        let name = at(x, y - 14., edge - x, 28.);
        truncate(ui, name, &item.name, medium(16.), WHITE, Align::Min);
        if self.enabled {
            let id = egui::Id::new(("version-item", self.i));
            let full = format!("{}\n{} · {}", item.name, item.location.title(), item.file);
            ui.interact(name, id, egui::Sense::hover())
                .on_hover_text(full);
        }
        Ok(result)
    }
}
