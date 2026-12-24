//! The clock is local to the computer. Nothing in this renderer requests
//! coordinates, calls a service, or stores a time zone.
use super::*;
use crate::profile::Settings;
use chrono::Timelike;
use egui::{ColorImage, TextureOptions};
use std::sync::{Arc, OnceLock};

mod lighting;

const KEY: &str = "alpenglowSky";
const DAY: &[u8] = include_bytes!("../../../../assets/alpenglow-day.png");
const NIGHT: &[u8] = include_bytes!("../../../../assets/alpenglow-night.png");
pub(super) const SIZE: egui::Vec2 = egui::vec2(1511., 1041.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Local,
    Day,
    Sunset,
    Night,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Local, Self::Day, Self::Sunset, Self::Night];

    pub fn read(settings: &Settings) -> Self {
        match settings.extra.get(KEY).and_then(|v| v.as_str()) {
            Some("day") => Self::Day,
            Some("sunset") => Self::Sunset,
            Some("night") => Self::Night,
            _ => Self::Local,
        }
    }

    pub fn save(self, settings: &mut Settings) {
        let id = match self {
            Self::Local => "local",
            Self::Day => "day",
            Self::Sunset => "sunset",
            Self::Night => "night",
        };
        settings.extra.insert(KEY.to_owned(), id.into());
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local time",
            Self::Day => "Daylight",
            Self::Sunset => "Sunset",
            Self::Night => "Night",
        }
    }

    pub fn now(self, ctx: &Context) -> Moment {
        match self {
            Self::Local => {
                let now = chrono::Local::now().time();
                // Sample civil time after every restore, clock or time zone change.
                let remaining = 1_000 - now.nanosecond() / 1_000_000;
                super::tick_after(ctx, remaining.max(1).into());
                Moment::at_second(now.num_seconds_from_midnight())
            }
            Self::Day => Moment::at(720),
            Self::Sunset => Moment::Still,
            Self::Night => Moment::at(0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Moment {
    Still,
    Second(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Light {
    Night,
    Glow,
    Day,
}

impl Moment {
    pub fn at_second(seconds: u32) -> Self {
        Self::Second(seconds % 86_400)
    }
    pub fn at(minute: u16) -> Self {
        Self::at_second(u32::from(minute) * 60)
    }

    /// Sky coordinates are tied to the unscaled landscape. The sun and moon
    /// follow the gap between the foreground pines and the snowy eastern ridge.
    fn body(self) -> Option<Body> {
        let Self::Second(s) = self else { return None };
        let sun = (21_600..64_800).contains(&s);
        let t = ((s + 21_600) % 43_200) as f32 / 43_200.;
        let height = (t * std::f32::consts::PI).sin();
        let x = 651. + 277. * t;
        let y = 503. - 168. * t - 298. * height;
        let strength = (height * if sun { 14. } else { 4. }).clamp(0., 1.);
        (strength > 0.).then_some(Body {
            sun,
            position: pos2(x, y),
            strength,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Body {
    sun: bool,
    position: Pos2,
    strength: f32,
}

// The skyline is expressed in coordinates of the original scene. Its small
// stepped silhouette occludes the disk as it rises and sets.
fn skyline(x: f32) -> f32 {
    const RIDGE: &[(f32, f32)] = &[
        (520., 170.),
        (566., 210.),
        (590., 288.),
        (609., 332.),
        (621., 378.),
        (623., 465.),
        (638., 480.),
        (647., 506.),
        (674., 492.),
        (694., 492.),
        (730., 484.),
        (746., 465.),
        (766., 464.),
        (786., 445.),
        (797., 410.),
        (824., 405.),
        (835., 380.),
        (839., 344.),
        (853., 327.),
        (861., 306.),
        (875., 314.),
        (881., 327.),
        (895., 338.),
        (911., 321.),
        (936., 330.),
        (950., 303.),
        (957., 259.),
        (971., 222.),
        (989., 194.),
        (1016., 218.),
    ];
    for pair in RIDGE.windows(2) {
        let (a, b) = pair[0];
        let (c, d) = pair[1];
        if x <= c {
            return b + (d - b) * ((x - a) / (c - a)).clamp(0., 1.);
        }
    }
    180.
}

impl Body {
    fn anchor(self) -> Pos2 {
        pos2(self.position.x.round(), self.position.y.round())
    }

    /// A small procedurally lit voxel disk, including a warm or cool halo.
    /// Its position follows the same clock sample as the landscape.
    fn sprite(self, ctx: &Context) -> TextureHandle {
        const N: usize = 224;
        let mut pixels = ColorImage::filled([N, N], Color32::TRANSPARENT);
        let radius = if self.sun { 28. } else { 24. };
        // The software renderer snaps the sprite bounds to pixels. Shade
        // fractional edge coverage so the disk can travel <1 pixel a minute.
        let anchor = self.anchor();
        let offset = self.position - anchor;
        for x in 0..N {
            let dx = x as f32 + 0.5 - 112. - offset.x;
            let horizon = skyline(self.position.x + dx);
            for y in 0..N {
                let dy = y as f32 + 0.5 - 112. - offset.y;
                if self.position.y + dy >= horizon {
                    continue;
                }
                let d = (dx * dx + dy * dy).sqrt();
                let block = dx.abs().max(dy.abs());
                let (r, g, b, opacity) = if block < radius + 0.5 {
                    if self.sun {
                        (255, 255, if block > radius - 4. { 211 } else { 243 }, 1.)
                    } else {
                        let pixel = (((dx + 24.) / 6.) as i32, ((dy + 24.) / 6.) as i32);
                        match pixel {
                            (0, _) | (_, 7) | (1, 5..=6) | (2, 6) => (139, 192, 232, 1.),
                            (1, 0..=2) | (2, 2) | (2..=3, 5..=6) | (4, 6) | (6..=7, 2) | (6, 3) => {
                                (175, 211, 240, 1.)
                            }
                            (2, 0) | (3, 3) | (6, 1) | (6..=7, 6) => (205, 231, 252, 1.),
                            _ => (230, 249, 255, 1.),
                        }
                    }
                } else {
                    let outer = (1. - d / 112.).max(0.);
                    let rim = (1. - (block - radius) / 15.).max(0.);
                    if self.sun {
                        (255, 244, 191, 0.88 * outer * outer + 0.18 * rim * rim)
                    } else {
                        (145, 216, 255, 0.55 * outer * outer + 0.08 * rim * rim)
                    }
                };
                let opacity = if block < radius + 0.5 {
                    let coverage = (radius + 0.5 - block).clamp(0., 1.);
                    let halo = if self.sun { 0.66 } else { 0.38 };
                    halo + (1. - halo) * coverage
                } else {
                    opacity
                };
                pixels[(x, y)] = Color32::from_rgba_unmultiplied(
                    r,
                    g,
                    b,
                    (255. * opacity * self.strength) as u8,
                );
            }
        }
        ctx.load_texture("Alpenglow sky", pixels, TextureOptions::LINEAR)
    }
}

struct Plate {
    light: Light,
    landscape: image::RgbaImage,
    frost: image::RgbaImage,
}

// Restore the ridge under the painted smoke once per source image. The
// tapered mask follows the chimney, leaving the fire and pine branches alone.
fn clear_plume(image: &mut image::RgbaImage) {
    let outline = [
        (242, 1376, 1408),
        (260, 1362, 1414),
        (281, 1356, 1418),
        (291, 1344, 1410),
        (307, 1346, 1397),
        (318, 1338, 1386),
        (330, 1339, 1377),
        (336, 1345, 1372),
    ];
    for pair in outline.windows(2) {
        let (top, l0, r0) = pair[0];
        let (bottom, l1, r1) = pair[1];
        for y in top..bottom {
            let position = |a, b| (a * (bottom - y) + b * (y - top)) / (bottom - top);
            let left: u32 = position(l0, l1);
            let right = position(r0, r1);
            for x in left..right {
                let edge = (x - left).min(right - x).min(y - 242).min(336 - y);
                let coverage = (edge as f32 / 5.).min(1.);
                // Sample an adjacent strip of the cliff to retain its texture.
                let cliff = image.get_pixel(x - 77, y);
                let original = image.get_pixel(x, y);
                let restored = std::array::from_fn(|i| {
                    let a = original[i] as f32;
                    (a + (cliff[i] as f32 - a) * coverage).round() as u8
                });
                image.put_pixel(x, y, image::Rgba(restored));
            }
        }
    }
}

impl Plate {
    fn open(light: Light) -> Self {
        let bytes = match light {
            Light::Day => DAY,
            Light::Glow => ART,
            Light::Night => NIGHT,
        };
        let mut image = image::load_from_memory(bytes)
            .expect("Alpenglow artwork")
            .into_rgba8();
        clear_plume(&mut image);
        // Draw the flock on its own moving layer, in front of the disk.
        // Continue the sky vertically through each small silhouette.
        for (cx, cy) in super::motion::FLOCK {
            for x in cx - 10..=cx + 10 {
                let upper = image.get_pixel(x, cy - 6).0;
                let lower = image.get_pixel(x, cy + 6).0;
                for y in 1..12 {
                    let pixel = std::array::from_fn(|i| {
                        ((u32::from(upper[i]) * (12 - y) + u32::from(lower[i]) * y) / 12) as u8
                    });
                    image.put_pixel(x, cy + y - 6, image::Rgba(pixel));
                }
            }
        }
        let soft = image::imageops::blur(&image::imageops::thumbnail(&image, 126, 87), 1.15);
        Self {
            light,
            landscape: image,
            frost: soft,
        }
    }
}

#[derive(Clone)]
pub(super) struct View {
    pub moment: Moment,
    first: Arc<Plate>,
    second: Option<Arc<Plate>>,
    landscape: Arc<ColorImage>,
    preview: Arc<OnceLock<TextureHandle>>,
    glass: Arc<ColorImage>,
    frost: TextureHandle,
    body: Option<(Body, TextureHandle)>,
}

impl View {
    pub(super) fn build(ctx: &Context, moment: Moment, previous: Option<&Self>) -> Self {
        let load = |light| {
            previous
                .and_then(|v| {
                    if v.first.light == light {
                        Some(&v.first)
                    } else {
                        v.second.as_ref().filter(|p| p.light == light)
                    }
                })
                .cloned()
                .unwrap_or_else(|| Arc::new(Plate::open(light)))
        };
        let (first, blend) = moment.layers();
        let first = load(first);
        let second = blend.map(|(light, _)| load(light));
        // Plate decoding and blurring happen only when entering a new pair.
        // Reuse this second's finished pixels on every ambient animation frame.
        let layer = |image: fn(&Plate) -> &image::RgbaImage| {
            let base = image(&first);
            if let (Some(other), Some((_, mix))) = (&second, blend) {
                mix.apply(base, image(other))
            } else {
                ColorImage::from_rgba_unmultiplied(
                    [base.width() as usize, base.height() as usize],
                    base.as_raw(),
                )
            }
        };
        let glass = Arc::new(layer(|p| &p.frost));
        Self {
            moment,
            landscape: Arc::new(layer(|p| &p.landscape)),
            preview: Arc::default(),
            frost: ctx.load_texture("Frost", glass.clone(), TextureOptions::LINEAR),
            glass,
            first,
            second,
            body: moment.body().map(|b| (b, b.sprite(ctx))),
        }
    }

    pub(super) fn frost(
        &self,
        frame: Rect,
        r: Rect,
        radius: u8,
        panel: bool,
        layers: &mut Vec<egui::Shape>,
    ) {
        if panel {
            layers.push(super::super::backdrop::pane(
                r,
                crop(frame, SIZE, frame),
                self.glass.clone(),
                radius,
            ));
            return;
        }
        let uv = crop(frame, SIZE, r);
        let shape =
            egui::epaint::RectShape::filled(r, radius, WHITE).with_texture(self.frost.id(), uv);
        layers.push(shape.into());
    }

    pub(super) fn paint(&self, ui: &Ui, r: Rect, background: bool) {
        let uv = crop(r, SIZE, r);
        if background {
            ui.painter().add(super::super::backdrop::picture(
                r,
                uv,
                self.landscape.clone(),
            ));
        } else {
            let texture = self.preview.get_or_init(|| {
                ui.ctx().load_texture(
                    "Alpenglow preview",
                    self.landscape.clone(),
                    TextureOptions::LINEAR,
                )
            });
            ui.painter().image(texture.id(), r, uv, WHITE);
        }
        if let Some((body, sprite)) = &self.body {
            let factor = (r.size() / SIZE).max_elem();
            let center = r.min + (body.anchor().to_vec2() - uv.min.to_vec2() * SIZE) * factor;
            let bounds = Rect::from_center_size(center, sprite.size_vec2() * factor);
            ui.painter()
                .with_clip_rect(r.intersect(ui.clip_rect()))
                .image(
                    sprite.id(),
                    bounds,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    WHITE,
                );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_wraps_at_midnight_and_bodies_rise_above_the_ridge() {
        assert_eq!(Moment::at(1440), Moment::at(0));
        let midnight = Moment::at(0).body().unwrap();
        assert!(!midnight.sun);
        assert_eq!(Moment::at(0).layers(), (Light::Night, None));
        let morning = Moment::at(480).body().unwrap();
        let noon = Moment::at(720).body().unwrap();
        let evening = Moment::at(960).body().unwrap();
        assert!(morning.sun && noon.sun && evening.sun);
        assert!(morning.position.x < noon.position.x && noon.position.x < evening.position.x);
        assert!(morning.position.y > noon.position.y && evening.position.y > noon.position.y);
        assert_eq!(Moment::at(720).layers(), (Light::Day, None));
        assert_eq!(Moment::at(360).layers(), (Light::Glow, None));
        assert_eq!(Moment::at(1080).layers(), (Light::Glow, None));
        assert!(Moment::Still.body().is_none());
        assert!(Moment::at(300).layers().1.is_some());
        assert_eq!(
            Moment::at(395).daylight(),
            Moment::at(1440 - 395).daylight()
        );
        assert_ne!(Moment::at(395).layers(), Moment::at(1440 - 395).layers());
        for minute in 0..1440 {
            if let Some(body) = Moment::at(minute).body()
                && body.strength > 0.9
            {
                assert!(
                    body.position.y < skyline(body.position.x),
                    "{minute} {:?}",
                    body
                );
            }
        }
    }

    #[test]
    fn background_keeps_changing_even_at_midday_and_midnight() {
        for second in 0..86_400 {
            let now = Moment::at_second(second).layers();
            let next = Moment::at_second(second + 1).layers();
            assert_ne!(now, next, "Background stopped at second {second}");
        }
    }

    #[test]
    fn light_changes_the_pixels_without_jumping_at_any_boundary() {
        // Use the same downsampled landscape as the glass. No moving body,
        // water or smoke can account for a difference in these pixels.
        let day = Plate::open(Light::Day).frost;
        let glow = Plate::open(Light::Glow).frost;
        let night = Plate::open(Light::Night).frost;
        let image = |kind| match kind {
            Light::Day => &day,
            Light::Glow => &glow,
            Light::Night => &night,
        };
        let render = |second| {
            let (first, second) = Moment::at_second(second).layers();
            let base = image(first);
            if let Some((other, mix)) = second {
                mix.apply(base, image(other))
            } else {
                ColorImage::from_rgba_unmultiplied([126, 87], base.as_raw())
            }
        };
        for time in [21_600, 43_200, 64_800, 86_400] {
            let anchor = render(time);
            for neighbor in [time - 1, time + 1] {
                let adjacent = render(neighbor);
                assert!(anchor.pixels != adjacent.pixels, "No change at {neighbor}");
                for (a, b) in anchor.pixels.iter().zip(&adjacent.pixels) {
                    assert!(
                        (0..3).all(|c| a[c].abs_diff(b[c]) <= 1),
                        "Jump at {neighbor}"
                    );
                }
            }
        }
        for hour in 0..24 {
            let a = render(hour * 3600);
            let b = render((hour + 1) * 3600);
            for (name, x, y) in [
                ("sky", 59, 7),
                ("ridge", 86, 27),
                ("cabin", 110, 39),
                ("lake", 62, 76),
            ] {
                let changed = (y..y + 6)
                    .flat_map(|row| (x..x + 6).map(move |col| (col, row)))
                    .filter(|&p| a[p] != b[p])
                    .count();
                assert!(
                    changed >= 18,
                    "{name} held at {hour}:00 ({changed} changed pixels)"
                );
            }
        }
    }

    #[test]
    fn sunrise_and_sunset_advance_inside_the_same_minute() {
        assert_eq!(Moment::at_second(86_400), Moment::at(0));
        for (hour, rising) in [(7, true), (17, false), (19, true), (5, false)] {
            let time = hour * 3600 + 10;
            let first = Moment::at_second(time).body().unwrap();
            let next = Moment::at_second(time + 1).body().unwrap();
            let later = Moment::at_second(time + 40).body().unwrap();
            assert_eq!(first.position.y > next.position.y, rising);
            assert!(next.position.x > first.position.x);
            assert!(first.position.distance(later.position) > 0.5);
            assert!(first.position.distance(next.position) < 0.04);
        }
    }

    #[test]
    fn only_the_active_lighting_plates_are_retained() {
        let ctx = Context::default();
        let count = || ctx.tex_manager().read().num_allocated();
        let original = count();
        let initial = View::build(&ctx, Moment::at(480), None);
        assert_eq!(count(), original + 2);
        let next = View::build(&ctx, Moment::at(481), Some(&initial));
        assert!(Arc::ptr_eq(&initial.first, &next.first));
        assert!(!Arc::ptr_eq(&initial.landscape, &next.landscape));
        drop(initial);
        let day = View::build(&ctx, Moment::at(720), Some(&next));
        assert!(Arc::ptr_eq(next.second.as_ref().unwrap(), &day.first));
        assert!(day.second.is_none());
        drop(next);
        assert_eq!(count(), original + 2);
        drop(day);
        assert_eq!(count(), original);
    }

    #[test]
    fn clock_is_the_default_and_fixed_choices_round_trip() {
        let mut settings = Settings::default();
        assert_eq!(Mode::read(&settings), Mode::Local);
        settings.extra.insert(KEY.into(), "future".into());
        assert_eq!(Mode::read(&settings), Mode::Local);
        for mode in Mode::ALL {
            mode.save(&mut settings);
            assert_eq!(Mode::read(&settings), mode);
        }
    }
}
