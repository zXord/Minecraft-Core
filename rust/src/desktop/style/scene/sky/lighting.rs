//! Blend the same landscape in three lighting conditions. The light reaches
//! the eastern side first in the morning and leaves it first in the evening.
use super::{Color32, ColorImage, Light, Moment};
use image::RgbaImage;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Blend {
    center: f32,
    slope: f32,
    toward_day: bool,
}

impl Moment {
    pub(super) fn layers(self) -> (Light, Option<(Light, Blend)>) {
        use Light::*;
        let Self::Second(s) = self else {
            return (Glow, None);
        };
        let distance = s.min(86_400 - s);
        match distance {
            0 => return (Night, None),
            21_600 => return (Glow, None),
            43_200 => return (Day, None),
            _ => {}
        }

        // Every quarter of the day spans a complete six-hour transition.
        // Retain a linear component so even the hours nearest noon and
        // midnight change. Use a shorter, brighter shoulder at twilight.
        let t = distance.min(43_200 - distance) as f32 / 21_600.;
        let (base, next, center) = if distance < 21_600 {
            (Night, Glow, t * (0.22 + 0.78 * t * t))
        } else {
            (Glow, Day, 1. - t * (0.28 + 0.72 * t))
        };
        // The ramp vanishes at all four boundaries, including midnight.
        let direction = if s < 43_200 { -1. } else { 1. };
        let slope = direction * 0.45 * center * (1. - center);
        (
            base,
            Some((
                next,
                Blend {
                    center,
                    slope,
                    toward_day: next == Day,
                },
            )),
        )
    }

    pub(in crate::desktop::style::scene) fn daylight(self) -> f32 {
        match self.layers() {
            (Light::Day, _) => 1.,
            (_, Some((Light::Day, blend))) => blend.center,
            _ => 0.,
        }
    }
}

impl Blend {
    // A single 8-bit opacity would freeze the entire scene for minutes at
    // a time. Use 16-bit weights and stagger rounding across the pixels.
    // The pattern is fixed in the artwork so it can't flicker between frames.
    pub(super) fn apply(self, a: &RgbaImage, b: &RgbaImage) -> ColorImage {
        let (width, height) = a.dimensions();
        assert_eq!(a.dimensions(), b.dimensions());
        // Direct light reaches the open sky before the valley floor. Fade
        // the aurora early while retaining warmth in the lower landscape.
        let weights: Vec<_> = (0..width)
            .map(|x| {
                let u = (2 * x + 1) as f32 / width as f32 - 1.;
                let w = self.center + self.slope * u;
                let extra = if self.toward_day {
                    (1. - w) * (1. - (1. - w).powi(2)) * 0.87
                } else {
                    0.
                };
                ((w * 65536.).round() as u32, (extra * 65536.) as u32)
            })
            .collect();
        let size = [width as usize, height as usize];
        let mut pixels = vec![Color32::TRANSPARENT; size[0] * size[1]];
        let left = a.as_raw().as_chunks::<4>().0;
        let right = b.as_raw().as_chunks::<4>().0;
        crate::desktop::style::backdrop::stripes(&mut pixels, size[0], |start, band| {
            for (i, out) in band.chunks_exact_mut(size[0]).enumerate() {
                let y = start + i;
                let range = y * size[0]..(y + 1) * size[0];
                let left = &left[range.clone()];
                let right = &right[range];
                let sky = ((0.40 - y as f32 / height as f32) / 0.25).clamp(0., 1.);
                let sky = (sky * sky * (3. - 2. * sky) * 65536.) as u32;
                for (x, (((&p, &q), &(base, extra)), dst)) in
                    left.iter().zip(right).zip(&weights).zip(out).enumerate()
                {
                    let w = (base + ((extra * sky) >> 16)) as i32;
                    let threshold = ((x * 40503 + y * 25173) & 65535) as i32;
                    *dst = mix_pixel(p, q, w, threshold);
                }
            }
        });
        ColorImage::new(size, pixels)
    }
}

// Load each RGBA pixel once. Interpolating the signed difference keeps
// the original 16-bit rounding, including where a channel gets darker.
#[inline]
fn mix_pixel(a: [u8; 4], b: [u8; 4], weight: i32, threshold: i32) -> Color32 {
    let a = u32::from_le_bytes(a);
    let b = u32::from_le_bytes(b);
    let channel = |shift: u32| {
        let from = ((a >> shift) & 255) as i32;
        let to = ((b >> shift) & 255) as i32;
        (from + (((to - from) * weight + threshold) >> 16)) as u32
    };
    let [r, g, b, _] = (channel(0) | (channel(8) << 8) | (channel(16) << 16)).to_le_bytes();
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
#[test]
fn signed_interpolation_preserves_every_light_weight() {
    let a = [0_u8, 255, 127, 255];
    let b = [255_u8, 0, 19, 255];
    for weight in 0..=65536_u32 {
        for threshold in [0, (weight * 40503) & 65535, 65535] {
            let channel = |i: usize| {
                ((u32::from(a[i]) * (65536 - weight) + u32::from(b[i]) * weight + threshold) >> 16)
                    as u8
            };
            let original = Color32::from_rgb(channel(0), channel(1), channel(2));
            assert_eq!(mix_pixel(a, b, weight as i32, threshold as i32), original);
        }
    }
}
