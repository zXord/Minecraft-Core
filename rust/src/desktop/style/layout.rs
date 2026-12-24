//! Measurements are in logical pixels. Winit and egui apply monitor DPI.
use super::*;
use egui::{Align2, Pos2, Rect, Sense, StrokeKind, WidgetInfo, WidgetType, pos2};

pub const WHITE: Color32 = Color32::WHITE;
pub const BASE: Color32 = rgb(0x0c2036);
pub const LINE: Color32 = rgb(0x365672);
pub const INK: Color32 = rgb(0xeaf4ff);
pub const DULL: Color32 = MUTED;
pub const MODAL: Color32 = rgb(0x142c45);

pub const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
pub fn bold(px: f32) -> FontId {
    FontId::new(px, FontFamily::Name("heading".into()))
}
pub fn medium(px: f32) -> FontId {
    FontId::new(px, FontFamily::Name("medium".into()))
}
pub fn regular(px: f32) -> FontId {
    FontId::proportional(px)
}
pub fn at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(0.), h.max(0.)))
}
pub fn row(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_space(vec2(ui.available_width(), height.max(0.)))
        .1
}
pub fn section<T>(ui: &mut Ui, limit: f32, margin: f32, body: impl FnOnce(&mut Ui) -> T) -> T {
    let w = ui.available_width();
    let pad = margin.max((w - limit) * 0.5).min(w * 0.5);
    let mut r = ui.available_rect_before_wrap();
    r.min.x += pad;
    r.max.x -= pad;
    ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
        ui.set_width(r.width());
        body(ui)
    })
    .inner
}
pub fn surface(ui: &Ui, r: Rect, round: u8, fill: Color32, stroke: impl Into<Stroke>) {
    ui.painter()
        .rect(r, round, fill, stroke, StrokeKind::Inside);
}
pub fn rule(ui: &Ui, x: f32, y: f32, w: f32, color: Color32) {
    ui.painter().rect_filled(at(x, y, w, 1.), 0, color);
}
pub fn point(ui: &Ui, p: Pos2, anchor: Align2, s: impl ToString, font: FontId, c: Color32) -> Rect {
    ui.painter().text(p, anchor, s, font, c)
}
pub fn mid(ui: &Ui, p: Pos2, s: impl ToString, font: FontId, c: Color32) -> Rect {
    point(ui, p, Align2::CENTER_CENTER, s, font, c)
}
pub fn left(ui: &Ui, p: Pos2, s: impl ToString, font: FontId, c: Color32) -> Rect {
    point(ui, p, Align2::LEFT_CENTER, s, font, c)
}
pub fn end(ui: &Ui, p: Pos2, s: impl ToString, font: FontId, c: Color32) -> Rect {
    point(ui, p, Align2::RIGHT_CENTER, s, font, c)
}
pub fn width(ui: &Ui, s: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(s.to_owned(), font, WHITE)
        .size()
        .x
}
/// Wrap with the original CSS line spacing while keeping per-line alignment.
pub fn paragraph(
    ui: &Ui,
    bounds: Rect,
    s: &str,
    font: FontId,
    c: Color32,
    line: f32,
    centered: bool,
) -> f32 {
    let mut job = egui::text::LayoutJob::simple(s.to_string(), font, c, bounds.width().max(1.));
    job.halign = if centered { Align::Center } else { Align::Min };
    job.sections[0].format.line_height = Some(line);
    let galley = ui.painter().layout_job(job);
    let h = galley.size().y;
    let p = if centered {
        bounds.center_top()
    } else {
        bounds.left_top()
    };
    ui.painter().galley(p, galley, c);
    h
}
pub fn hit(ui: &mut Ui, rect: Rect, label: &str, enabled: bool) -> Response {
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    hit_id(ui, id, rect, label, enabled)
}
pub fn hit_id(ui: &Ui, id: egui::Id, rect: Rect, label: &str, enabled: bool) -> Response {
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled && ui.is_enabled(), label));
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}
pub fn focus(ui: &Ui, r: &Response) {
    if r.has_focus()
        && ui.input(|i| i.pointer.interact_pos().is_none() || i.key_pressed(egui::Key::Tab))
    {
        ui.painter().rect_stroke(
            r.rect.expand(2.),
            6,
            Stroke::new(2_f32, LIGHT),
            StrokeKind::Outside,
        );
    }
}
pub fn tint(fill: Color32, response: &Response) -> Color32 {
    if response.is_pointer_button_down_on() {
        fill.gamma_multiply(0.85)
    } else if response.hovered() {
        fill.lerp_to_gamma(WHITE, 0.10)
    } else {
        fill
    }
}
#[derive(Clone, Copy)]
pub enum ActionStyle {
    Primary,
    Secondary,
    Quiet,
    Stop,
}

impl ActionStyle {
    pub fn button(
        self,
        ui: &mut Ui,
        r: Rect,
        icon: Option<Icon>,
        label: &str,
        enabled: bool,
        px: f32,
    ) -> bool {
        let response = hit(ui, r, label, enabled);
        self.paint(ui, response, label, icon, enabled, px)
    }

    /// Keep pointer, keyboard and disabled states identical across the different workspaces.
    pub fn paint(
        self,
        ui: &Ui,
        response: Response,
        label: &str,
        icon: Option<Icon>,
        enabled: bool,
        px: f32,
    ) -> bool {
        let r = response.rect;
        let enabled = enabled && ui.is_enabled();
        let hovered = enabled && response.hovered();
        let (bg, edge, ink, mark) = match self {
            Self::Primary => (CORAL, Color32::from_white_alpha(74), NIGHT, NIGHT),
            Self::Secondary => (rgb(0x243f5c), rgb(0x486886), WHITE, DIM),
            Self::Quiet => (Color32::TRANSPARENT, Color32::TRANSPARENT, DIM, LIGHT),
            Self::Stop => (rgb(0x392732), rgb(0x90515a), rgb(0xffe3de), rgb(0xff9280)),
        };
        let (bg, edge, ink, mark) = if enabled {
            let fill = if hovered && matches!(self, Self::Stop) {
                rgb(0x64323b)
            } else {
                tint(bg, &response)
            };
            (
                fill,
                if hovered {
                    edge.lerp_to_gamma(WHITE, 0.18)
                } else {
                    edge
                },
                ink,
                mark,
            )
        } else {
            (rgb(0x1c3047), rgb(0x354f68), rgb(0x9db3c9), rgb(0x91acc5))
        };
        let radius = (r.height() * 0.245).clamp(6., 17.) as u8;
        surface(ui, r, radius, bg, Stroke::new(1_f32, edge));
        let prominent = matches!(self, Self::Primary) || px >= 20.;
        let font = if prominent { bold(px) } else { medium(px) };
        let size = width(ui, label, font.clone());
        let free = (r.width() - 12.).max(1.);
        let icon = icon.filter(|_| size + px * 1.65 <= free);
        let offset = if icon.is_some() { px * 1.65 } else { 0. };
        let center = r.center()
            + vec2(
                0.,
                if response.is_pointer_button_down_on() {
                    1.
                } else {
                    0.
                },
            );
        if let Some(icon) = icon {
            glyph(
                ui,
                center - vec2((size + px * 0.47) * 0.5, 0.),
                icon,
                px * 1.18,
                mark,
            );
        }
        if size <= free {
            mid(ui, center + vec2(offset * 0.5, 0.), label, font, ink);
        } else {
            truncate(ui, r.shrink2(vec2(4., 0.)), label, font, ink, Align::Center);
            response.clone().on_hover_text(label);
        }
        focus(ui, &response);
        enabled && response.clicked()
    }
}

pub fn child<T>(
    ui: &mut Ui,
    r: Rect,
    tag: impl std::hash::Hash,
    body: impl FnOnce(&mut Ui) -> T,
) -> T {
    let mut nested = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(tag)
            .max_rect(r)
            .layout(egui::Layout::top_down(Align::Min)),
    );
    nested.set_width(r.width());
    body(&mut nested)
}

pub const MP_CARD: Color32 = PANEL;
pub const MP_BORDER: Color32 = BORDER;
pub const MP_FADE: Color32 = MUTED;
pub const MP_GREEN: Color32 = GOOD;
pub const MP_ACCENT: Color32 = LIGHT;

pub fn pack_button(ui: &mut Ui, r: Rect, label: &str, primary: bool, enabled: bool) -> bool {
    let style = if primary {
        ActionStyle::Primary
    } else {
        ActionStyle::Secondary
    };
    style.button(ui, r, None, label, enabled, 16.)
}

pub fn pack_panel(ui: &Ui, r: Rect, hover: bool) {
    let shadow = egui::Shadow {
        offset: [0, 8],
        blur: 26,
        spread: 0,
        color: Color32::from_black_alpha(41),
    };
    ui.painter().add(shadow.as_shape(r, 12));
    surface(
        ui,
        r,
        12,
        MP_CARD,
        Stroke::new(1_f32, if hover { MP_ACCENT } else { MP_BORDER }),
    );
}

pub fn kicker(ui: &Ui, p: Pos2, s: &str) {
    let mut job =
        egui::text::LayoutJob::simple_singleline(s.to_uppercase(), bold(12.16), MP_ACCENT);
    job.sections[0].format.extra_letter_spacing = 1.;
    let text = ui.painter().layout_job(job);
    ui.painter()
        .galley(p - vec2(0., text.size().y / 2.), text, MP_ACCENT);
}

pub fn tabs(ui: &mut Ui, labels: &[&str], selected: usize, enabled: bool) -> usize {
    let w = ui.available_width() / labels.len().max(1) as f32;
    tab_strip(ui, labels, selected, enabled, |_| w)
}

/// Use equal spacing instead of equal columns when captions vary in length.
pub fn fitted_tabs<const N: usize>(ui: &mut Ui, labels: &[&str; N], selected: usize) -> usize {
    // Measure the active weight so switching tabs never moves the targets.
    let widths = labels.map(|label| width(ui, label, bold(17.)).ceil());
    let padding = (ui.available_width() - widths.iter().sum::<f32>()) / N.max(1) as f32;
    if padding < 14. {
        return tabs(ui, labels, selected, true);
    }
    tab_strip(ui, labels, selected, true, |i| widths[i] + padding)
}

fn tab_strip(
    ui: &mut Ui,
    labels: &[&str],
    selected: usize,
    enabled: bool,
    column: impl Fn(usize) -> f32,
) -> usize {
    let r = row(ui, 52.);
    let mut x = r.left();
    let mut next = selected;
    rule(ui, r.left(), r.bottom() - 1., r.width(), BORDER);
    for (i, &label) in labels.iter().enumerate() {
        let w = column(i);
        let b = at(x, r.top(), w, r.height());
        x = b.right();
        let response = hit(ui, b, label, enabled);
        let active = i == selected;
        if enabled && response.hovered() {
            surface(
                ui,
                b.shrink2(vec2(2., 4.)),
                9,
                Color32::from_white_alpha(15),
                Stroke::NONE,
            );
        }
        if active {
            surface(
                ui,
                at(b.left(), b.bottom() - 3., w, 3.),
                2,
                CORAL,
                Stroke::NONE,
            );
        }
        truncate(
            ui,
            b.shrink2(vec2(7., 0.)),
            label,
            if active { bold(17.) } else { medium(17.) },
            if active { WHITE } else { DIM },
            Align::Center,
        );
        focus(ui, &response);
        if enabled && response.clicked() {
            next = i;
        }
    }
    next
}

pub fn check(
    ui: &mut Ui,
    rect: Rect,
    value: &mut bool,
    label: &str,
    enabled: bool,
    px: f32,
) -> Response {
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    check_id(ui, id, rect, value, label, enabled, px)
}
pub fn check_id(
    ui: &mut Ui,
    id: egui::Id,
    rect: Rect,
    value: &mut bool,
    label: &str,
    enabled: bool,
    px: f32,
) -> Response {
    let mut r = hit_id(ui, id, rect, label, enabled);
    let edge = (if px <= 14. { 14_f32 } else { 17_f32 })
        .min(rect.width())
        .min(rect.height());
    let square =
        Rect::from_center_size(rect.left_center() + vec2(edge * 0.5, 0.), vec2(edge, edge));
    if r.clicked() && enabled {
        *value = !*value;
        r.mark_changed();
    }
    r.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            enabled && ui.is_enabled(),
            *value,
            label,
        )
    });
    check_mark(ui, square, *value, enabled, r.hovered());
    if !label.is_empty() {
        left(
            ui,
            rect.left_center() + vec2(edge + 6., 0.),
            label,
            regular(px),
            if enabled { WHITE } else { DULL },
        );
    }
    focus(ui, &r);
    r
}

pub fn check_mark(ui: &Ui, square: Rect, value: bool, enabled: bool, hovered: bool) {
    let border = if hovered {
        INK
    } else if enabled {
        MUTED
    } else {
        BORDER
    };
    surface(
        ui,
        square,
        3,
        if value { CORAL } else { DARK },
        Stroke::new(1_f32, if value { CORAL } else { border }),
    );
    if value {
        glyph(ui, square.center(), Icon::Check, square.width(), NIGHT);
    }
}
pub fn italic(px: f32) -> FontId {
    FontId::new(px, FontFamily::Name("italic".into()))
}

/// Shared styling for native single-line controls. The text remains editable
/// and selectable with the system keyboard shortcuts even at fractional DPI.
#[derive(Clone, Copy)]
pub struct Entry {
    pub fill: Color32,
    pub border: Color32,
    pub radius: u8,
    pub px: f32,
    pub padding: f32,
    pub centered: bool,
    pub password: bool,
    pub enabled: bool,
}
impl Default for Entry {
    fn default() -> Self {
        Self {
            fill: DARK,
            border: BORDER,
            radius: 4,
            px: 13.33,
            padding: 10.,
            centered: false,
            password: false,
            enabled: true,
        }
    }
}
impl Entry {
    pub fn text(
        self,
        ui: &mut Ui,
        r: Rect,
        value: &mut dyn egui::TextBuffer,
        hint: &str,
    ) -> Response {
        let id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        self.edit(ui, r, id, value, hint)
    }
    pub fn edit(
        self,
        ui: &mut Ui,
        r: Rect,
        id: egui::Id,
        value: &mut dyn egui::TextBuffer,
        hint: &str,
    ) -> Response {
        self.edit_with_gap(ui, r, id, value, hint, 0.)
    }

    pub fn search(self, ui: &mut Ui, r: Rect, value: &mut String, hint: &str) -> Response {
        let id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        let clearable = self.enabled && !value.is_empty();
        let gap = if clearable { 31. } else { 0. };
        let mut response = self.edit_with_gap(ui, r, id, value, hint, gap);
        if clearable {
            let clear = at(r.right() - 35., r.center().y - 15., 30., 30.);
            if scene::icon_control(ui, clear, Icon::X, "Clear search", true).clicked() {
                value.clear();
                response.request_focus();
                response.mark_changed();
            }
        }
        response
    }

    fn edit_with_gap(
        self,
        ui: &mut Ui,
        mut r: Rect,
        id: egui::Id,
        value: &mut dyn egui::TextBuffer,
        hint: &str,
        gap: f32,
    ) -> Response {
        let active = self.enabled && ui.memory(|m| m.has_focus(id));
        surface(
            ui,
            r,
            self.radius,
            self.fill,
            Stroke::new(1_f32, if active { LIGHT } else { self.border }),
        );
        r.max.x -= gap;
        let mut response = child(ui, r, id, |ui| {
            ui.spacing_mut().interact_size = vec2(0., 0.);
            let edit = egui::TextEdit::singleline(value)
                .id(id)
                .password(self.password)
                .font(regular(self.px))
                .text_color(if self.enabled { WHITE } else { DULL })
                .hint_text(RichText::new(hint).color(MUTED))
                .margin(egui::Margin::symmetric(self.padding as i8, 0))
                .frame(false)
                .desired_width((r.width() - 2. * self.padding).max(1.))
                .min_size(vec2(1., r.height()))
                .horizontal_align(if self.centered {
                    Align::Center
                } else {
                    Align::Min
                })
                .vertical_align(Align::Center);
            ui.add_enabled(self.enabled, edit)
        });
        response.rect = r;
        response
    }

    /// Keep incomplete keyboard input local until the user finishes editing.
    /// An empty, overflowing or out-of-range draft cannot change a live port.
    pub fn number<T>(
        self,
        ui: &mut Ui,
        r: Rect,
        value: &mut T,
        range: std::ops::RangeInclusive<T>,
    ) -> Response
    where
        T: Copy + std::fmt::Display + Ord + std::str::FromStr + Into<i64> + TryFrom<i64>,
    {
        self.stepped(ui, r, value, |current, delta| {
            if delta == 0 {
                return range.contains(&current).then_some(current);
            }
            let n = Into::<i64>::into(current)
                .saturating_add(delta)
                .clamp((*range.start()).into(), (*range.end()).into());
            T::try_from(n).ok()
        })
    }
    pub fn client_memory(self, ui: &mut Ui, r: Rect, value: &mut f64) -> Response {
        self.stepped(ui, r, value, |current, delta| {
            let gb = if delta == 0 {
                current
            } else {
                ((current * 2.).round() + delta as f64).clamp(1., 128.) / 2.
            };
            crate::client::memory_mb(gb).ok().map(|_| gb)
        })
    }
    fn stepped<T>(
        self,
        ui: &mut Ui,
        r: Rect,
        value: &mut T,
        adjust: impl Fn(T, i64) -> Option<T>,
    ) -> Response
    where
        T: Copy + std::fmt::Display + PartialEq + std::str::FromStr,
    {
        let id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        let key = id.with("editing");
        let mut text = ui
            .data_mut(|d| d.remove_temp::<String>(key))
            .unwrap_or_else(|| value.to_string());
        let mut response = self.edit(ui, r, id, &mut text, "");
        let mut commit = response.lost_focus();
        if self.enabled && response.has_focus() {
            let delta = ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    1
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    -1
                } else {
                    0
                }
            });
            if delta != 0
                && let Some(n) = adjust(text.parse::<T>().unwrap_or(*value), delta)
            {
                text = n.to_string();
                commit = true;
            }
            ui.data_mut(|d| d.insert_temp(key, text.clone()));
        }
        if self.enabled
            && commit
            && let Some(n) = text.parse::<T>().ok().and_then(|n| adjust(n, 0))
            && *value != n
        {
            *value = n;
            response.mark_changed();
        }
        response
    }
}

pub fn content_width(ui: &Ui) -> f32 {
    let window = ui.ctx().content_rect().width();
    let min = if window <= 1000. {
        800_f32
    } else if window <= 1200. {
        900.
    } else {
        1000.
    };
    min.max(window - 200.)
}
pub fn server_page<T>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> T) -> T {
    let target = content_width(ui) - 32.;
    section(
        ui,
        target,
        if ui.available_width() < 940. {
            16.
        } else {
            32.
        },
        |ui| {
            row(ui, 16.);
            let output = body(ui);
            row(ui, 48.);
            output
        },
    )
}
pub fn loader_title(loader: &str) -> &str {
    match loader {
        "vanilla" => "Vanilla",
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        other => other,
    }
}

pub fn lines_height(ui: &Ui, width: f32, s: &str, font: FontId, line_height: f32) -> f32 {
    let mut job = egui::text::LayoutJob::simple(s.to_string(), font, WHITE, width.max(1.));
    job.sections[0].format.line_height = Some(line_height);
    ui.painter().layout_job(job).size().y
}

/// Keep the drive and the end of a path visible, especially the selected
/// folder. The unabridged path stays available on hover or when copied.
pub fn path_label(ui: &Ui, r: Rect, text: &str, px: f32, color: Color32) {
    let font = regular(px);
    let display = if width(ui, text, font.clone()) <= r.width() {
        text.to_owned()
    } else {
        let prefix = text
            .find(['/', '\\'])
            .filter(|&i| i <= 3)
            .map_or("", |i| &text[..=i]);
        let tail = text
            .char_indices()
            .rev()
            .take(256)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let n = tail.partition_point(|&start| {
            width(ui, &format!("{prefix}…{}", &text[start..]), font.clone()) <= r.width() - 1.
        });
        let cut = tail.get(n.saturating_sub(1)).copied().unwrap_or(0);
        let rest = &text[cut..];
        let suffix = rest
            .find(['/', '\\'])
            .filter(|&i| i < rest.len() / 3)
            .map_or(rest, |i| &rest[i..]);
        format!("{prefix}…{suffix}")
    };
    truncate(ui, r, &display, font, color, Align::Min);
}

pub fn truncate(ui: &Ui, r: Rect, text: &str, font: FontId, c: Color32, align: Align) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, c);
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width().max(1.));
    let galley = ui.painter().layout_job(job);
    let pos = align
        .align_size_within_range(galley.size().x, r.x_range())
        .min;
    ui.painter()
        .galley(pos2(pos, r.center().y - galley.size().y / 2.), galley, c);
}

pub fn shaded(ui: &Ui, r: Rect, radius: u8, from: Color32, to: Color32) {
    let shape = egui::epaint::RectShape::filled(r, radius, WHITE);
    // A white rounded rectangle keeps the native antialiased outline. Color
    // each tessellated vertex with the interpolated gradient at that point.
    let shapes = vec![egui::epaint::ClippedShape {
        clip_rect: ui.clip_rect(),
        shape: shape.into(),
    }];
    for primitive in ui.ctx().tessellate(shapes, ui.ctx().pixels_per_point()) {
        if let egui::epaint::Primitive::Mesh(mut mesh) = primitive.primitive {
            for v in &mut mesh.vertices {
                let mix = ((v.pos.x - r.left()) / r.width().max(1.)).clamp(0., 1.);
                v.color = from
                    .lerp_to_gamma(to, mix)
                    .gamma_multiply(v.color.a() as f32 / 255.);
            }
            ui.painter().add(egui::Shape::mesh(mesh));
        }
    }
}

pub fn select_box<S: AsRef<str>>(
    ui: &mut Ui,
    r: Rect,
    current: &str,
    choices: &[S],
    enabled: bool,
    px: f32,
) -> Option<usize> {
    let select = hit(ui, r, current, enabled);
    let p = egui::Popup::menu(&select);
    let edge = if select.hovered() || p.is_open() {
        LIGHT
    } else {
        BORDER
    };
    surface(
        ui,
        r,
        4,
        if enabled { BASE } else { DARK },
        Stroke::new(1_f32, edge),
    );
    let c = if enabled { WHITE } else { DULL };
    truncate(
        ui,
        at(r.left() + 10., r.top(), r.width() - 32., r.height()),
        current,
        regular(px),
        c,
        Align::Min,
    );
    let center = r.right_center() - vec2(10., 0.);
    ui.painter().add(egui::Shape::line(
        vec![
            center + vec2(-4., -2.),
            center + vec2(0., 2.),
            center + vec2(4., -2.),
        ],
        Stroke::new(1.6_f32, c),
    ));
    focus(ui, &select);
    if !enabled {
        return None;
    }
    option_menu(ui, r, current, choices, px, &select)
}
pub fn option_menu<S: AsRef<str>>(
    ui: &mut Ui,
    r: Rect,
    current: &str,
    choices: &[S],
    px: f32,
    select: &Response,
) -> Option<usize> {
    let p = egui::Popup::menu(select).width(r.width()).frame(
        Frame::new()
            .fill(PANEL)
            .inner_margin(1)
            .stroke(Stroke::new(1_f32, BORDER))
            .corner_radius(4),
    );
    let mut selected = None;
    if select.has_focus()
        && let Some(index) = choices.iter().position(|s| s.as_ref() == current)
    {
        let step = ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                1
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                -1
            } else {
                0
            }
        });
        if step != 0 {
            selected = Some(index.saturating_add_signed(step).min(choices.len() - 1));
        }
    }
    p.show(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        ui.set_width((r.width() - 2.).max(1.));
        egui::ScrollArea::vertical()
            .max_height(272.)
            .auto_shrink([false, true])
            .show_rows(ui, 28., choices.len(), |ui, indices| {
                for index in indices {
                    let label = choices[index].as_ref();
                    let rect = row(ui, 28.);
                    let choice = hit_id(ui, ui.id().with(index), rect, label, true);
                    let fill = if choice.hovered() {
                        PRIMARY
                    } else if current == label {
                        BUTTON
                    } else {
                        Color32::TRANSPARENT
                    };
                    surface(ui, rect, 2, fill, Stroke::NONE);
                    truncate(
                        ui,
                        rect.shrink2(vec2(8., 0.)),
                        label,
                        regular(px),
                        WHITE,
                        Align::Min,
                    );
                    if choice.clicked() {
                        selected = Some(index);
                        ui.close();
                    }
                }
            });
    });
    selected
}

/// A fixed-size native layer. The content can scroll independently while
/// header and action buttons maintain their original positions.
pub fn overlay<T>(
    ctx: &egui::Context,
    name: &str,
    size: egui::Vec2,
    dim: u8,
    body: impl FnOnce(&mut Ui, Rect) -> T,
) -> (bool, T) {
    let id = egui::Id::new(name);
    let draw = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .backdrop_color(Color32::from_black_alpha(dim))
        .frame(Frame::NONE)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let size = size
                .min(ctx.content_rect().size() - vec2(16., 16.))
                .max(vec2(1., 1.));
            ui.set_min_size(size);
            ui.set_max_size(size);
            let r = Rect::from_min_size(ui.min_rect().min, size);
            body(ui, r)
        });
    (draw.should_close(), draw.inner)
}

pub fn scroll_box<T>(
    ui: &mut Ui,
    r: Rect,
    tag: impl std::hash::Hash,
    body: impl FnOnce(&mut Ui) -> T,
) -> T {
    child(ui, r, tag, |ui| {
        ui.set_max_height(r.height());
        let mut scroll = egui::style::ScrollStyle::solid();
        scroll.bar_width = 9.;
        scroll.bar_inner_margin = 3.;
        scroll.bar_outer_margin = 3.;
        ui.spacing_mut().scroll = scroll;
        let visuals = ui.visuals().clone();
        ui.visuals_mut().widgets.inactive.bg_fill = BORDER;
        ui.visuals_mut().widgets.hovered.bg_fill = MUTED;
        ui.visuals_mut().extreme_bg_color = DARK;
        egui::ScrollArea::vertical()
            .max_height(r.height())
            .auto_shrink([false, false])
            .show(ui, |ui| {
                *ui.visuals_mut() = visuals;
                ui.spacing_mut().item_spacing.y = 0.;
                body(ui)
            })
            .inner
    })
}

pub fn close_button(ui: &mut Ui, r: Rect, enabled: bool) -> bool {
    let btn = hit(ui, r, "Close", enabled);
    mid(
        ui,
        r.center(),
        "×",
        regular(28.),
        if btn.hovered() { WHITE } else { DULL },
    );
    focus(ui, &btn);
    btn.clicked() && enabled
}

pub fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, c) in digits.char_indices() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(c);
    }
    text
}
