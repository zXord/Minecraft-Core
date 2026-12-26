use super::*;
use egui::{Key, Modifiers, Rect, Stroke, pos2};

#[derive(Default)]
pub(super) struct Zoom(Option<egui::Pos2>);

impl Zoom {
    pub(super) fn reset(&mut self) -> bool {
        self.0.take().is_some()
    }

    // Inspect details without opening another program or decoding again.
    // Constrain the magnified view to the source, even at the very edges.
    fn region(&mut self, ui: &Ui, bounds: Rect) -> Rect {
        let (label, cursor) = if self.0.is_some() {
            ("Fit screenshot", egui::CursorIcon::ZoomOut)
        } else {
            ("Zoom screenshot", egui::CursorIcon::ZoomIn)
        };
        let response = hit_id(ui, egui::Id::new("screenshot-preview"), bounds, label, true)
            .on_hover_cursor(cursor);
        if response.clicked() && !self.reset() {
            self.0 = Some(pos2(0.5, 0.5));
        }
        let Some(center) = &mut self.0 else {
            return Rect::from_min_max(egui::Pos2::ZERO, pos2(1., 1.));
        };
        if let Some(point) = response.hover_pos() {
            let uv = (point - bounds.min) / bounds.size();
            *center = pos2(uv.x.clamp(0.25, 0.75), uv.y.clamp(0.25, 0.75));
        }
        Rect::from_center_size(*center, vec2(0.5, 0.5))
    }
}

fn icon_button(ui: &mut Ui, slot: Rect, icon: Icon, label: &str, enabled: bool) -> bool {
    let response = hit(ui, slot, label, enabled).on_hover_text(label);
    let active = enabled && ui.is_enabled();
    if response.hovered() && active {
        surface(ui, slot, 9, BUTTON, Stroke::NONE);
    }
    glyph(
        ui,
        slot.center(),
        icon,
        21.,
        if active { DIM } else { BORDER },
    );
    focus(ui, &response);
    response.clicked() && active
}

impl Gallery {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        keyboard: bool,
    ) -> (Option<GalleryAction>, Option<Request>) {
        let shots = self
            .session
            .album
            .as_ref()
            .map_or(&[][..], |a| a.shots.as_slice());
        let count = shots.len();
        let mut selected = self
            .selected
            .as_ref()
            .and_then(|name| shots.iter().position(|s| &s.name == name));
        if self.session.album.is_some() && selected.is_none() {
            self.selected = None;
        }
        let r = row(ui, 60.);
        let cy = r.center().y;
        let x = r.left();
        if count > 1
            && let Some(index) = selected
        {
            if ActionStyle::Quiet.button(
                ui,
                at(x - 6., cy - 19., 160., 38.),
                Some(Icon::ArrowLeft),
                "All screenshots",
                true,
                16.,
            ) {
                self.selected = None;
                selected = None;
            } else {
                let center = r.center();
                mid(
                    ui,
                    center,
                    format!("{} of {count}", index + 1),
                    medium(16.),
                    WHITE,
                );
                let mut arrow = |offset, icon, name, key, enabled| {
                    let slot = Rect::from_center_size(center + vec2(offset, 0.), vec2(36., 36.));
                    icon_button(ui, slot, icon, name, enabled)
                        || (enabled
                            && keyboard
                            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)))
                };
                let next = if arrow(
                    -74.,
                    Icon::ChevronLeft,
                    "Previous screenshot",
                    Key::ArrowLeft,
                    index > 0,
                ) {
                    index - 1
                } else if arrow(
                    74.,
                    Icon::ChevronRight,
                    "Next screenshot",
                    Key::ArrowRight,
                    index + 1 < count,
                ) {
                    index + 1
                } else {
                    index
                };
                if next != index {
                    selected = Some(next);
                    self.selected = Some(shots[next].name.clone());
                    ui.ctx().request_repaint();
                }
            }
        } else {
            let title = left(ui, pos2(x, cy), "Screenshots", bold(25.), WHITE);
            if count > 1 {
                let text = count.to_string();
                let w = (width(ui, &text, bold(14.)) + 18.).max(28.);
                let badge = at(title.right() + 12., cy - 13., w, 26.);
                surface(ui, badge, 12, BUTTON, Stroke::NONE);
                mid(ui, badge.center(), text, bold(14.), LIGHT);
            }
        }
        let open = ActionStyle::Secondary.button(
            ui,
            at(r.right() - 148., cy - 19., 148., 38.),
            Some(Icon::FolderOpen),
            "Open folder",
            keyboard && !self.session.failed,
            15.,
        );
        let mut action = open.then_some(GalleryAction::Open);
        if icon_button(
            ui,
            at(r.right() - 196., cy - 19., 38., 38.),
            Icon::RefreshCw,
            "Refresh screenshots",
            true,
        ) {
            self.session.rescan = true;
            self.session.tiles.clear();
            self.session.large = None;
        }
        ui.add_space(6.);
        let height = (ui.clip_rect().bottom() - ui.cursor().top() - 6.).max(150.);
        let mut needed = None;
        if count == 0 {
            let center = row(ui, height).center() - vec2(0., 14.);
            if self.session.album.is_none() && !self.session.failed {
                spinner(ui, center);
            } else {
                let (title, hint) = if self.session.failed {
                    ("Can't read screenshots", "Check the folder and refresh.")
                } else {
                    ("No screenshots yet", "Press F2 in Minecraft to take one.")
                };
                ui.painter()
                    .circle_filled(center - vec2(0., 34.), 30., BUTTON);
                glyph(ui, center - vec2(0., 34.), Icon::Camera, 33., LIGHT);
                mid(ui, center + vec2(0., 24.), title, bold(21.), WHITE);
                mid(ui, center + vec2(0., 54.), hint, medium(16.), DIM);
            }
        } else if let Some(i) = selected.or((count == 1).then_some(0)) {
            let shot = &shots[i];
            let cached = self.session.large.as_ref().filter(|(key, _)| key == shot);
            if cached.is_none() {
                needed = Some(Request::Image(shot.clone(), true));
            }
            let preview = cached.map(|(_, p)| p.as_ref());
            let slot = row(ui, height);
            let area = at(slot.left(), slot.top(), slot.width(), height - 50.);
            surface(ui, area, 12, NIGHT, Stroke::NONE);
            paint(ui, area, preview, Some(&mut self.session.zoom));
            let mut info = at(slot.left() + 4., area.bottom() + 5., slot.width() - 8., 44.);
            if let Some(Some(image)) = preview {
                let (w, h) = image.original;
                if let Some(digest) = image.digest {
                    let remove = at(info.right() - 98., info.top() + 3., 98., 38.);
                    let copy = at(remove.left() - 138., remove.top(), 134., 38.);
                    info.max.x = copy.left() - 14.;
                    let shortcuts = keyboard && ui.is_enabled() && !ui.ctx().wants_keyboard_input();
                    if ActionStyle::Quiet.button(
                        ui,
                        copy,
                        Some(Icon::Copy),
                        "Copy image",
                        keyboard,
                        15.,
                    ) || (shortcuts && ui.input(|i| i.events.contains(&egui::Event::Copy)))
                    {
                        action = Some(GalleryAction::Copy(shot.clone(), digest));
                    }
                    if ActionStyle::Quiet.button(
                        ui,
                        remove,
                        Some(Icon::Trash2),
                        "Delete",
                        keyboard,
                        15.,
                    ) || (shortcuts
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete)))
                    {
                        action = Some(GalleryAction::Delete(shot.clone(), digest));
                    }
                }
                let size = end(
                    ui,
                    info.right_center(),
                    format!("{w} × {h}"),
                    medium(15.),
                    MUTED,
                );
                info.max.x = size.left() - 12.;
            }
            truncate(ui, info, &shot.name, medium(16.), WHITE, Align::Min);
        } else {
            self.session.large = None;
            self.session.zoom.reset();
            if let Some(name) = self.session.grid(ui, height, &mut needed) {
                self.selected = Some(name);
                ui.ctx().request_repaint();
            }
        }
        (action, needed)
    }
}

impl Session {
    fn grid(&mut self, ui: &mut Ui, height: f32, needed: &mut Option<Request>) -> Option<String> {
        let shots = &self.album.as_ref()?.shots;
        let gap = 14.;
        let available = ui.available_width() - 10.;
        let columns = ((available + gap) / 300.).floor().clamp(2., 4.) as usize;
        let tile = (available + gap) / columns as f32 - gap;
        let photo = tile * 9. / 16.;
        let line = photo + 40. + gap;
        let mut selected = None;
        ScrollArea::vertical()
            .id_salt("shots")
            .auto_shrink([false, true])
            .max_height(height)
            .show_rows(ui, line, shots.len().div_ceil(columns), |ui, range| {
                for y in range {
                    let strip = row(ui, line);
                    for (x, shot) in shots.iter().skip(y * columns).take(columns).enumerate() {
                        let bounds = at(
                            strip.left() + x as f32 * (tile + gap),
                            strip.top(),
                            tile,
                            line - gap,
                        );
                        if !ui.is_rect_visible(bounds) {
                            continue;
                        }
                        let response = hit_id(ui, ui.id().with(shot), bounds, &shot.name, true);
                        let hover = response.hovered();
                        surface(
                            ui,
                            bounds,
                            12,
                            if hover { BUTTON } else { DARK },
                            if hover {
                                Stroke::new(1.5_f32, CORAL)
                            } else {
                                Stroke::NONE
                            },
                        );
                        let preview = self.tiles.get_mut(shot).map(|(frame, preview)| {
                            *frame = ui.ctx().cumulative_frame_nr();
                            preview.as_ref()
                        });
                        if preview.is_none() && needed.is_none() {
                            *needed = Some(Request::Image(shot.clone(), false));
                        }
                        paint(
                            ui,
                            at(bounds.left() + 3., bounds.top() + 3., tile - 6., photo - 3.),
                            preview,
                            None,
                        );
                        let caption =
                            at(bounds.left() + 13., bounds.top() + photo, tile - 47., 40.);
                        truncate(
                            ui,
                            caption,
                            &shot.name,
                            medium(15.),
                            if hover { WHITE } else { DIM },
                            Align::Min,
                        );
                        glyph(
                            ui,
                            pos2(bounds.right() - 20., caption.center().y),
                            Icon::ChevronRight,
                            17.,
                            if hover { CORAL } else { MUTED },
                        );
                        focus(ui, &response);
                        if response.clicked() {
                            selected = Some(shot.name.clone());
                        }
                    }
                }
            });
        selected
    }
}

fn spinner(ui: &Ui, at: egui::Pos2) {
    egui::Spinner::new()
        .color(LIGHT)
        .paint_at(ui, Rect::from_center_size(at, vec2(24., 24.)));
}

fn paint(ui: &Ui, area: Rect, preview: Option<Option<&Preview>>, zoom: Option<&mut Zoom>) {
    let Some(preview) = preview else {
        spinner(ui, area.center());
        return;
    };
    let Some(preview) = preview else {
        mid(ui, area.center(), "Preview unavailable", medium(15.), DIM);
        return;
    };
    let source = preview.texture.size_vec2();
    let scale = area.size() / source;
    let (bounds, uv) = if let Some(zoom) = zoom {
        let bounds = Rect::from_center_size(area.center(), source * scale.min_elem());
        (bounds, zoom.region(ui, bounds))
    } else {
        let fraction = area.size() / (source * scale.max_elem());
        (area, Rect::from_center_size(pos2(0.5, 0.5), fraction))
    };
    egui::Image::new((preview.texture.id(), bounds.size()))
        .uv(uv)
        .corner_radius(9)
        .paint_at(ui, bounds);
}
