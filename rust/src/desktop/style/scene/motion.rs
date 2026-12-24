//! Local landscape preferences. The foreground is composited behind the
//! controls and uses the same crop as the landscape and the sky.
use super::{rgb, sky};
use crate::profile::Settings;
use chrono::Datelike;
use egui::{Color32, Context, Mesh, Painter, Pos2, Rect, Ui, Vec2, vec2};
use std::time::Duration;

const MOVEMENT: &str = "alpenglowMotion";
const EVENTS: &str = "alpenglowSeasonalEffects";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects {
    pub motion: bool,
    pub seasonal: bool,
}

impl Effects {
    pub fn read(settings: &Settings) -> Self {
        let enabled = |key: &str| {
            settings
                .extra
                .get(key)
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
        };
        Self {
            motion: enabled(MOVEMENT),
            seasonal: enabled(EVENTS),
        }
    }
    pub fn save(self, settings: &mut Settings) {
        settings.extra.insert(MOVEMENT.into(), self.motion.into());
        settings.extra.insert(EVENTS.into(), self.seasonal.into());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Season {
    #[default]
    Ordinary,
    October,
    December,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Frame {
    pub season: Season,
    pub seconds: Option<f32>,
}

impl Frame {
    fn at(effects: Effects, month: u32, seconds: f32) -> Self {
        let season = match (effects.seasonal, month) {
            (true, 10) => Season::October,
            (true, 12) => Season::December,
            _ => Season::Ordinary,
        };
        Self {
            season,
            seconds: effects.motion.then_some(seconds),
        }
    }
    pub fn current(ctx: &Context, effects: Effects, scenic: bool) -> Self {
        let (time, visible) = ctx.input(|i| (i.time, i.viewport().minimized != Some(true)));
        let month = chrono::Local::now().month();
        let mut result = Self::at(effects, month, time as f32);
        #[cfg(test)]
        if let Some((m, t)) = ctx.data(|d| d.get_temp::<(u32, f32)>(egui::Id::new("QA landscape")))
        {
            return Self::at(effects, m, t);
        }
        if visible {
            if effects.motion {
                super::tick_after(ctx, if scenic { 84 } else { 168 });
            } else if effects.seasonal {
                ctx.request_repaint_after(Duration::from_secs(60));
            }
        } else {
            result.seconds = None;
        }
        result
    }
    #[cfg(test)]
    pub fn sample(ctx: &Context, month: u32, seconds: f32) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("QA landscape"), (month, seconds)));
    }
}

mod alpine;
mod atmosphere;
mod holidays;

pub(super) const FLOCK: [(u32, u32); 5] =
    [(678, 351), (698, 333), (732, 305), (764, 292), (802, 272)];

mod particles;
pub(in crate::desktop::style) use particles::Particles;

struct Landscape {
    painter: Painter,
    origin: Pos2,
    scale: f32,
    particles: Particles,
    day: f32,
    t: f32,
    season: Season,
    moving: bool,
}

impl Frame {
    pub(super) fn paint(self, ui: &Ui, rect: Rect, uv: Rect, light: sky::Moment, background: bool) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let scale = (rect.size() / sky::SIZE).max_elem();
        let mut land = Landscape {
            painter: ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())),
            particles: Particles::default(),
            origin: rect.min - uv.min.to_vec2() * sky::SIZE * scale,
            scale,
            day: light.daylight(),
            t: self.seconds.unwrap_or(0.),
            moving: self.seconds.is_some(),
            season: self.season,
        };
        if land.moving {
            land.sky();
            land.water();
            land.firelight();
        }
        land.smoke();
        if land.moving {
            land.pines();
        }
        land.flock();
        match land.season {
            Season::December => land.winter(),
            Season::October => land.halloween(),
            Season::Ordinary => (),
        }
        if background {
            super::super::backdrop::controls(ui, rect);
        }
        land.painter.add(egui::PaintCallback {
            rect,
            callback: std::sync::Arc::new(land.particles),
        });
    }
}

// Deterministic offsets keep the scene continuous across resizing, tab
// switches and variable frame rates. No simulation state or worker thread.
fn scatter(mut n: u32) -> f32 {
    n = n.wrapping_add(0x7366aa27);
    n ^= n >> 16;
    n = n.wrapping_mul(0x7feb352d);
    n ^= n >> 15;
    n = n.wrapping_mul(0x846ca68b);
    (n >> 8) as f32 / 16_777_216.
}

fn tint(hex: u32, opacity: f32) -> Color32 {
    rgb(hex).gamma_multiply(opacity.clamp(0., 1.))
}

impl Landscape {
    fn pt(&self, point: Vec2) -> Pos2 {
        self.origin + point * self.scale
    }
    fn area(&self, point: Vec2, size: Vec2) -> Rect {
        Rect::from_center_size(self.pt(point), size * self.scale)
    }
    fn block(&mut self, point: Vec2, size: Vec2, color: Color32) {
        self.particles.push(self.area(point, size), color, false);
    }
    fn soft(&mut self, point: Vec2, size: Vec2, color: Color32) {
        self.particles.push(self.area(point, size), color, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_and_motion_are_independent_and_opt_out_survives_restart() {
        let mut settings = Settings::default();
        let effects = Effects::read(&settings);
        assert!(effects.motion && effects.seasonal);
        for month in 1..=12 {
            let scene = Frame::at(effects, month, 1.5);
            assert_eq!(scene.season == Season::October, month == 10);
            assert_eq!(scene.season == Season::December, month == 12);
            assert_eq!(scene.seconds, Some(1.5));
        }
        let still = Effects {
            motion: false,
            seasonal: true,
        };
        assert_eq!(
            Frame::at(still, 12, 3.),
            Frame {
                season: Season::December,
                seconds: None
            }
        );
        let plain = Effects {
            motion: true,
            seasonal: false,
        };
        plain.save(&mut settings);
        let restored: Settings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(Effects::read(&restored), plain);
        assert_eq!(Frame::at(plain, 10, 3.).season, Season::Ordinary);
    }
}
