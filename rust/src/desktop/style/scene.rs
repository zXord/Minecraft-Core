//! Alpenglow's background and frosted surfaces use one crop. The glass
//! samples a small blurred copy, never a capture of the user's desktop.
use super::*;
use egui::{Pos2, Rect, TextureHandle, pos2};

pub mod motion;
pub mod sky;

const ART: &[u8] = include_bytes!("../../../assets/alpenglow.png");

#[derive(Clone)]
struct Scene {
    sky: sky::View,
    shade: TextureHandle,
    header: TextureHandle,
}
fn key() -> egui::Id {
    egui::Id::new("alpenglow")
}
pub(super) fn release(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Scene>(key()));
}

fn upload(ctx: &Context, name: &str, img: &image::RgbaImage) -> TextureHandle {
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR)
}
fn load(ctx: &Context) -> Scene {
    current(ctx, None)
}
fn current(ctx: &Context, now: Option<sky::Moment>) -> Scene {
    if let Some(mut scene) = ctx.data(|d| d.get_temp::<Scene>(key())) {
        if let Some(moment) = now
            && moment != scene.sky.moment
        {
            scene.sky = sky::View::build(ctx, moment, Some(&scene.sky));
            ctx.data_mut(|d| d.insert_temp(key(), scene.clone()));
        }
        return scene;
    }
    // A tiny feathered mask also works on the software renderer's fast
    // rectangle path, which can flatten gradients made of adjacent triangles.
    let shade = image::RgbaImage::from_fn(96, 64, |x, y| {
        let fade = |t: f32| {
            let t = t.clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        let weight = fade(x.min(95 - x) as f32 / 25.) * fade(y.min(63 - y) as f32 / 25.);
        image::Rgba([5, 14, 32, (135. * weight) as u8])
    });
    let header = image::RgbaImage::from_fn(2, 48, |_, y| {
        image::Rgba([3, 18, 40, (125. * (1. - y as f32 / 47.).powi(2)) as u8])
    });
    let scene = Scene {
        header: upload(ctx, "Title bar shade", &header),
        sky: sky::View::build(ctx, now.unwrap_or(sky::Moment::Still), None),
        shade: upload(ctx, "Shade", &shade),
    };
    ctx.data_mut(|d| d.insert_temp(key(), scene.clone()));
    scene
}
fn crop(screen: Rect, image: egui::Vec2, r: Rect) -> Rect {
    let scaled = image * (screen.size() / image).max_elem();
    // Keep the top of the arc in frame on wide monitors.
    let mut origin = screen.center() - scaled * 0.5;
    origin.y = origin.y.max(screen.top() - scaled.y * 0.055);
    let uv = |p: Pos2| ((p - origin) / scaled).to_pos2();
    Rect::from_min_max(uv(r.min), uv(r.max))
}
impl Scene {
    fn paint(&self, ui: &Ui, rect: Rect, frame: motion::Frame, background: bool) {
        self.sky.paint(ui, rect, background);
        let uv = crop(rect, sky::SIZE, rect);
        frame.paint(ui, rect, uv, self.sky.moment, background);
    }
}

pub fn background(ui: &Ui, moment: sky::Moment, frame: motion::Frame) {
    let scene = current(ui.ctx(), Some(moment));
    let screen = ui.ctx().content_rect();
    scene.paint(ui, screen, frame, true);
    let mut bar = screen;
    bar.max.y = bar.top() + 162. * scale(ui);
    ui.painter().image(
        scene.header.id(),
        bar,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        WHITE,
    );
}
// egui subtracts the predicted frame time for interactive animations.
// The sky follows wall time. Avoid an extra frame just before every second.
pub(in crate::desktop) fn tick_after(ctx: &Context, ms: u64) {
    let prediction = ctx.input(|i| i.predicted_dt.clamp(0., 0.05));
    ctx.request_repaint_after(
        std::time::Duration::from_millis(ms) + std::time::Duration::from_secs_f32(prediction),
    );
}

pub fn current_moment(ctx: &Context) -> sky::Moment {
    load(ctx).sky.moment
}
pub fn preview(ui: &Ui, rect: Rect, frame: motion::Frame) {
    load(ui.ctx()).paint(ui, rect, frame, false);
}
pub fn avatar(ui: &Ui, r: Rect, player: Option<(uuid::Uuid, Option<&str>)>) {
    if let Some((id, skin)) = player
        && media::player_face(ui, r.shrink(r.width() * 0.095), id, skin)
    {
        return;
    }
    glyph(ui, r.center(), Icon::UserRound, r.width() * 0.64, WHITE);
}
pub fn glass(ui: &Ui, r: Rect, radius: u8) {
    if ui.is_rect_visible(r) {
        ui.painter().add(glass_shape(ui, r, radius, false));
    }
}

/// Reserve the paint position before laying out a page, then fill only its
/// measured bounds. This avoids a stale panel when switching tabs or resizing.
pub fn glass_shape(ui: &Ui, r: Rect, radius: u8, panel: bool) -> egui::Shape {
    let mut layers = Vec::with_capacity(4);
    load(ui.ctx())
        .sky
        .frost(ui.ctx().content_rect(), r, radius, panel, &mut layers);
    layers.push(
        egui::epaint::RectShape::new(
            r,
            radius,
            Color32::from_rgba_unmultiplied(17, 41, 69, 162),
            Stroke::new(
                1.45_f32,
                Color32::from_rgba_unmultiplied(146, 206, 255, 150),
            ),
            egui::StrokeKind::Inside,
        )
        .into(),
    );
    if panel {
        layers.push(egui::Shape::rect_filled(
            r,
            radius,
            Color32::from_rgba_unmultiplied(5, 16, 31, 100),
        ));
    }
    egui::Shape::Vec(layers)
}

pub fn scale(ui: &Ui) -> f32 {
    screen_scale(ui.ctx())
}
pub fn screen_scale(ctx: &Context) -> f32 {
    let size = ctx.content_rect().size();
    (size.x / 1511.).min(size.y / 1041.).clamp(0.65, 1.32)
}
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}
// The cliff keeps short names readable. Extended titles can cross the bright
// sky, especially at the smallest window size. Shade just that part of the
// landscape, fading back into the art on all four sides.
pub(in crate::desktop) fn shade_text(ui: &Ui, bounds: Rect) {
    let view = ui.ctx().content_rect();
    let sky = view.center().x - (view.height() * 1511. / 1041.).max(view.width()) * 0.08;
    let strength = ((bounds.right() - sky) / (bounds.height() * 0.75).max(1.)).clamp(0., 1.);
    if strength <= 0. {
        return;
    }
    let spread = bounds.height().clamp(49., 122.);
    let area = Rect::from_min_max(
        pos2(
            bounds.left().max(sky - spread) - spread,
            (bounds.top() - spread).max(ui.clip_rect().top()),
        ),
        bounds.right_bottom() + vec2(spread * 1.4, spread),
    );
    ui.painter().image(
        load(ui.ctx()).shade.id(),
        area,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        WHITE.gamma_multiply(strength),
    );
}
// Release numbers often come last. Fit the line before falling back to
// an ellipsis, with a readable minimum even in the compact window.
fn fit_line(ui: &Ui, r: Rect, text: &str, mut font: FontId, minimum: f32) -> FontId {
    let natural = width(ui, text, font.clone()).max(1.);
    let target = (r.width() - 7.).max(1.);
    font.size = (font.size * target / natural).max(minimum).min(font.size);
    font
}

pub fn title(ui: &Ui, r: Rect, title: &str, size: f32) {
    let font = fit_line(ui, r, title, display(size), (size * 0.34).max(21.));
    let sz = font.size;
    let mut job =
        egui::text::LayoutJob::simple_singleline(title.to_owned(), font, Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width().max(1.));
    let text = ui.painter().layout_job(job);
    let pos = r.left_center() - vec2(0., text.size().y * 0.5);
    shade_text(ui, Rect::from_min_size(pos, text.size()));
    ui.painter().galley(
        pos + vec2(0., (sz * 0.038).max(1.)),
        text.clone(),
        Color32::from_black_alpha(120),
    );
    ui.painter().galley(pos, text, WHITE);
}
pub fn icon_control(ui: &mut Ui, r: Rect, mark: Icon, label: &str, enabled: bool) -> Response {
    let response =
        hit_id(ui, egui::Id::new(("app-action", label)), r, label, enabled).on_hover_text(label);
    if response.hovered() && enabled {
        surface(ui, r, 8, Color32::from_white_alpha(24), Stroke::NONE);
    }
    glyph(
        ui,
        r.center(),
        mark,
        (r.height() * 0.64).clamp(16., 46.),
        if enabled { WHITE } else { MUTED },
    );
    focus(ui, &response);
    response
}
/// The hot color is reserved for the next step. Keep ink dark on coral.
pub fn cta(ui: &mut Ui, r: Rect, mark: Icon, label: &str, enabled: bool, px: f32) -> bool {
    let res = hit_id(ui, egui::Id::new(("primary", label)), r, label, enabled);
    let size = px.min((r.width() - 28.) / (width(ui, label, bold(px)) / px + 1.9));
    ActionStyle::Primary.paint(ui, res, label, Some(mark), enabled, size)
}

/// Shared left edge and optical centering for play, host and setup.
pub fn stage_width(ui: &Ui, width: f32) -> f32 {
    width.min((ui.available_width() - 60. * scale(ui) - 32.).max(100.))
}
pub fn stage(ui: &mut Ui, width: f32, height: f32) -> Rect {
    let width = stage_width(ui, width);
    let s = scale(ui);
    let h = height + 28. * s;
    let before = (ui.cursor().top() - ui.min_rect().top()).max(0.);
    let area = row(ui, (ui.clip_rect().height() - before).max(h));
    let x = area.left() + 60. * s;
    let y = area.top() + ((area.height() - height) * 0.5).max(0.);
    at(x, y, width, height)
}

pub struct WorldInfo<'a> {
    pub icon: Icon,
    pub title_help: Option<&'a str>,
    pub version: &'a str,
    pub state: &'a str,
    pub good: bool,
}

pub(in crate::desktop) fn world_width(ui: &Ui, caption: &str) -> f32 {
    let s = scale(ui);
    let version = width(ui, caption, medium(25. * s));
    (version + 330. * s).clamp(598. * s, 746. * s).max(419.)
}

/// Use the same layout on the player and host home screens. Reserve a
/// stable status column so the Play and Stop controls stay in place when
/// the server changes from offline to online.
pub fn world(
    ui: &mut Ui,
    title_text: &str,
    status: &str,
    online: Option<bool>,
    extra: f32,
    info: WorldInfo<'_>,
) -> Rect {
    let s = scale(ui);
    let sheet = world_width(ui, info.version);
    let mut r = stage(ui, (920. * s).max(sheet), 415. * s + extra);
    r = r.translate(vec2(
        0.,
        ((ui.clip_rect().height() - r.height()) * 0.125).clamp(0., 46. * s),
    ));
    let dot = r.min + vec2(27. * s, 24. * s);
    let caption = at(dot.x + 33. * s, r.top(), r.width() - 60. * s, 48. * s);
    let font = medium((29. * s).max(17.));
    let mut ink = caption;
    ink.max.x = ink.left() + width(ui, status, font.clone()).min(ink.width());
    // Both shadows belong behind the small status line, including long errors.
    shade_text(ui, ink);
    let title_r = at(
        r.left() + 6. * s,
        r.top() + 47. * s,
        r.width() - 6. * s,
        111. * s,
    );
    title(ui, title_r, title_text, 105. * s);
    if let Some(online) = online {
        ui.painter()
            .circle_filled(dot, 11.5 * s, if online { GOOD } else { WARN });
    } else {
        glyph(ui, dot, Icon::Gamepad2, 38. * s, WHITE);
    }
    truncate(ui, caption, status, font, WHITE, Align::Min);
    if info.title_help.is_some() || width(ui, title_text, display(105. * s)) > r.width() {
        ui.interact(title_r, ui.id().with("world-name"), egui::Sense::hover())
            .on_hover_text(info.title_help.unwrap_or(title_text));
    }
    let pane = at(
        r.left(),
        r.top() + 176. * s,
        sheet.min(r.width()),
        239. * s + extra,
    );
    glass(ui, pane, (31. * s) as u8);
    world_info(ui, pane, info.icon, info.version, info.state, info.good);
    pane
}
fn world_info(ui: &Ui, r: Rect, mark: Icon, caption: &str, state: &str, good: bool) {
    let s = scale(ui);
    let inset = 32. * s;
    let y = r.top() + 52. * s;
    let accent = if good { GOOD } else { WARN };
    let w = width(ui, state, medium(28. * s));
    let x = r.right() - inset - w - 7. * s;
    let reserve = if state.is_empty() { 52. * s } else { 105. * s };
    let icon_x = r.left() + 62. * s;
    glyph(ui, pos2(icon_x, y), mark, 45. * s, WHITE);
    let label = at(icon_x + 45. * s, y - 24. * s, x - icon_x - reserve, 48. * s);
    let minimum = (22. * s).max(15.);
    let font = fit_line(ui, label, caption, medium(31. * s), minimum);
    if font.size <= minimum {
        ui.interact(label, ui.id().with("world-info"), egui::Sense::hover())
            .on_hover_text(caption);
    }
    truncate(ui, label, caption, font, WHITE, Align::Min);
    if !state.is_empty() {
        glyph(
            ui,
            pos2(x - 34. * s, y),
            if good {
                Icon::CircleCheck
            } else {
                Icon::CircleAlert
            },
            40. * s,
            accent,
        );
        left(
            ui,
            pos2(x, y),
            state,
            medium(28. * s),
            if good { WHITE } else { accent },
        );
    }
    rule(
        ui,
        r.left() + inset,
        r.top() + 96. * s,
        r.width() - 2. * inset,
        Color32::from_white_alpha(56),
    );
}
pub fn world_actions(
    ui: &mut Ui,
    r: Rect,
    main: (Icon, &str, bool),
    other: Option<(Icon, &str, bool)>,
) -> (bool, bool) {
    let s = scale(ui);
    let w = 94. * s;
    let zone = r.shrink2(vec2(32. * s, 0.));
    let y = r.top() + 121. * s;
    let more = at(zone.right() - w, y, w, 88. * s);
    let reserved = if other.is_some() { w + 20. * s } else { 0. };
    let primary = at(zone.left(), y, zone.width() - reserved, 88. * s);
    let clicked = if matches!(main.0, Icon::CircleStop) {
        let hit = hit_id(
            ui,
            egui::Id::new(("primary", main.1)),
            primary,
            main.1,
            main.2,
        );
        ActionStyle::Stop.paint(ui, hit, main.1, Some(main.0), main.2, 31. * s)
    } else {
        cta(
            ui,
            primary,
            main.0,
            main.1,
            main.2,
            if main.1 == "Play" { 46. * s } else { 33. * s },
        )
    };
    let Some(other) = other else {
        return (clicked, false);
    };
    surface(
        ui,
        more,
        (16. * s) as u8,
        Color32::from_white_alpha(16),
        Stroke::new(1.5_f32, Color32::from_white_alpha(93)),
    );
    let options = icon_control(ui, more, other.0, other.1, other.2);
    (clicked, other.2 && options.clicked())
}

pub fn option(ui: &mut Ui, r: Rect, mark: Icon, label: &str, detail: &str, enabled: bool) -> bool {
    let res = hit(ui, r, label, enabled);
    let s = (r.height() / 94.).clamp(0.67, 1.);
    let edge = 24. * s;
    if res.hovered() && enabled {
        surface(
            ui,
            r.shrink(4.),
            12,
            Color32::from_white_alpha(24),
            Stroke::NONE,
        );
    }
    glyph(
        ui,
        r.left_center() + vec2(42. * s, 0.),
        mark,
        32. * s,
        if enabled { CORAL } else { MUTED },
    );
    let text = r.left_center() + vec2(82. * s, 0.);
    left(
        ui,
        text - vec2(0., 14. * s),
        label,
        bold(25. * s),
        if enabled { WHITE } else { MUTED },
    );
    truncate(
        ui,
        at(text.x, text.y + 2., r.width() - 136. * s, 29. * s),
        detail,
        regular((18. * s).max(13.)),
        DIM,
        Align::Min,
    );
    glyph(
        ui,
        r.right_center() - vec2(33. * s, 0.),
        Icon::ChevronRight,
        edge,
        DIM,
    );
    focus(ui, &res);
    enabled && res.clicked()
}

pub fn back(ui: &mut Ui, r: Rect, label: &str, enabled: bool) -> bool {
    let s = scale(ui);
    let font = medium((22. * s).max(15.));
    let b = at(
        r.left(),
        r.top(),
        (width(ui, label, font.clone()) + 55. * s).min(r.width()),
        r.height(),
    );
    let res = hit(ui, b, label, enabled);
    let c = if !enabled {
        MUTED
    } else if res.hovered() {
        CORAL
    } else {
        WHITE
    };
    glyph(
        ui,
        b.left_center() + vec2(16. * s, 0.),
        Icon::ArrowLeft,
        30. * s,
        c,
    );
    truncate(
        ui,
        at(b.left() + 46. * s, b.top(), b.width() - 46. * s, b.height()),
        label,
        font,
        c,
        Align::Min,
    );
    focus(ui, &res);
    enabled && res.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_face_leaves_the_landscape_visible_around_it() {
        let ctx = Context::default();
        let player = uuid::Uuid::new_v4();
        media::sample_face(&ctx, player);
        let slot = Rect::from_min_size(pos2(12., 12.), vec2(43., 43.));
        let frame = ctx.run(Default::default(), |ctx| {
            let ui = Ui::new(ctx.clone(), egui::Id::new("avatar"), Default::default());
            avatar(&ui, slot, Some((player, None)));
        });
        let mut painted = Rect::NOTHING;
        for shape in frame.shapes {
            painted = painted.union(shape.shape.visual_bounding_rect());
        }
        assert!(painted.contains(slot.center()) && painted.width() >= 32.);
        assert!(slot.shrink(2.).contains_rect(painted), "{painted:?}");
    }

    #[test]
    fn the_panel_samples_the_same_region_of_the_landscape_as_the_canvas() {
        for dims in [vec2(1200., 800.), vec2(800., 1200.), vec2(2560., 1080.)] {
            let bounds = Rect::from_min_size(pos2(10., 6.), dims);
            let image = vec2(1511., 1041.);
            let full = crop(bounds, image, bounds);
            let uv = crop(bounds, image, bounds.shrink2(dims * 0.25));
            assert!(full.min.x >= -0.0001 && full.max.y <= 1.0001);
            assert!((uv.width() - full.width() * 0.5).abs() < 0.0001);
            assert!((uv.center() - full.center()).length() < 0.0001);
            assert!((uv.height() - full.height() * 0.5).abs() < 0.0001);
            assert!((full.center().x - 0.5).abs() < 0.0001);
            assert!(full.top() <= 0.0551);
            assert!(full.min.y >= -0.0001 && full.max.x <= 1.0001);
        }
    }
}
