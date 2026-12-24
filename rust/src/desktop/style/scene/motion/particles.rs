//! The moving layer only needs tiny rectangles and soft lights. Composite
//! straight into the opaque landscape, touching each particle's bounds once.
//! All coordinates are logical until draw time, including the preview crop.
use egui::{Color32, Rect};
use egui_software_backend::BufferMutRef;

struct Mark {
    rect: Rect,
    color: [u8; 4],
    soft: bool,
}

#[derive(Default)]
pub(in crate::desktop::style) struct Particles(Vec<Mark>);

impl Particles {
    pub(super) fn push(&mut self, rect: Rect, color: Color32, soft: bool) {
        if color.a() > 0 && rect.is_positive() {
            let [r, g, b, a] = color.to_array();
            self.0.push(Mark {
                rect,
                color: [b, g, r, a],
                soft,
            });
        }
    }

    pub(in crate::desktop::style) fn draw(
        &self,
        dst: &mut BufferMutRef<'_>,
        clip: Rect,
        scale: f32,
    ) {
        let clip = clip * scale;
        for mark in &self.0 {
            let rect = mark.rect * scale;
            let bounds = rect.intersect(clip);
            if !bounds.is_positive() {
                continue;
            }
            let x0 = (bounds.left().floor() as usize).min(dst.width);
            let y0 = (bounds.top().floor() as usize).min(dst.height);
            let x1 = (bounds.right().ceil() as usize).min(dst.width);
            let y1 = (bounds.bottom().ceil() as usize).min(dst.height);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let ink = Ink::new(mark.color);
            if mark.soft {
                let center = rect.center();
                let dx = 2. / rect.width();
                let dy = 2. / rect.height();
                // Below this coverage both the color and the effective alpha
                // round to zero. Avoid touching those pixels in the halo.
                let minimum = 128_u32.div_ceil(ink.alpha) as f32;
                for y in y0..y1 {
                    let v = (y as f32 + 0.5 - center.y) * dy;
                    let radial = 1. - v * v;
                    let row = dst.get_mut_span(x0, x1, y);
                    for (x, px) in row.iter_mut().enumerate() {
                        let u = ((x + x0) as f32 + 0.5 - center.x) * dx;
                        let d = radial - u * u;
                        let weight = d * d * d * 255. + 0.5;
                        if weight >= minimum {
                            ink.at(weight as u32).over(px);
                        }
                    }
                }
            } else {
                // Only the two edges have fractional horizontal coverage.
                // Interior pixels of a glint share one blend per row.
                let left = coverage(x0, bounds.left(), bounds.right());
                let right = coverage(x1 - 1, bounds.left(), bounds.right());
                for y in y0..y1 {
                    let v = coverage(y, bounds.top(), bounds.bottom());
                    let at = |u: f32| ink.at((v * u * 255. + 0.5) as u32);
                    match dst.get_mut_span(x0, x1, y) {
                        [only] => at(left).over(only),
                        [first, inside @ .., last] => {
                            at(left).over(first);
                            let fill = at(1.);
                            for pixel in inside {
                                fill.over(pixel);
                            }
                            at(right).over(last);
                        }
                        [] => {}
                    }
                }
            }
        }
    }
}

#[inline]
fn coverage(i: usize, lo: f32, hi: f32) -> f32 {
    hi.min(i as f32 + 1.) - lo.max(i as f32)
}

// B, G and R occupy independent 16-bit lanes. All of the scene's inks
// are premultiplied, so each channel is bounded by its alpha.
#[inline]
fn lanes([b, g, r, _]: [u8; 4]) -> u64 {
    u64::from(b) | (u64::from(g) << 16) | (u64::from(r) << 32)
}

#[derive(Clone, Copy)]
struct Ink {
    color: u64,
    alpha: u32,
}

impl Ink {
    fn new(pixel: [u8; 4]) -> Self {
        debug_assert!(pixel[3] > 0 && pixel[..3].iter().all(|&v| v <= pixel[3]));
        Self {
            color: lanes(pixel),
            alpha: u32::from(pixel[3]),
        }
    }

    fn at(self, weight: u32) -> Blend {
        let alpha = (weight * self.alpha + 127) / 255;
        Blend {
            source: self.color * u64::from(weight) + 0x0080_0080_0080,
            keep: u64::from(255 - alpha),
        }
    }
}

#[derive(Clone, Copy)]
struct Blend {
    source: u64,
    keep: u64,
}

impl Blend {
    #[inline]
    fn over(self, dst: &mut [u8; 4]) {
        // Rounded division by 255 in each lane. After adding the bias
        // a lane is at most 0xff00, so the correction cannot carry.
        let biased = self.source + lanes(*dst) * self.keep;
        let rgb = biased + ((biased >> 8) & 0x00ff_00ff_00ff);
        *dst = [
            (rgb >> 8) as u8,
            (rgb >> 24) as u8,
            (rgb >> 40) as u8,
            dst[3],
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;
    #[test]
    fn packed_blend_matches_channel_math_at_every_alpha_and_coverage() {
        for alpha in 1..=255_u8 {
            let source = [alpha, 0, alpha / 2, alpha];
            let ink = Ink::new(source);
            for opacity in 0..=255 {
                let remaining = 255 - (opacity * u32::from(alpha) + 127) / 255;
                for mut expected in [[255; 4], [0, 255, 0, 255], [31, 73, 137, 255]] {
                    let mut actual = expected;
                    if opacity >= 128_u32.div_ceil(ink.alpha) {
                        ink.at(opacity).over(&mut actual);
                    }
                    for i in 0..3 {
                        expected[i] = ((u32::from(source[i]) * opacity
                            + u32::from(expected[i]) * remaining
                            + 127)
                            / 255) as u8;
                    }
                    assert_eq!(actual, expected, "alpha {alpha}, weight {opacity}");
                }
            }
        }
    }
    #[test]
    fn subpixel_edges_blend_into_bgra_and_stay_inside_the_crop() {
        let mut field = Particles::default();
        let area = Rect::from_min_max(pos2(-2., 0.), pos2(2.25, 4.));
        field.push(area, Color32::RED, false);
        let before = [255, 0, 0, 255];
        let mut pixels = vec![before; 8 * 6];
        field.draw(
            &mut BufferMutRef::new(&mut pixels, 8, 6),
            Rect::from_min_max(pos2(1., 1.), pos2(5., 4.)),
            2.,
        );
        assert_eq!(pixels[2 * 8 + 1], before);
        assert_eq!(pixels[8 + 2], before);
        assert_eq!(pixels[2 * 8 + 2], [0, 0, 255, 255]);
        assert_eq!(pixels[2 * 8 + 4], [127, 0, 128, 255]);
        assert_eq!(pixels[2 * 8 + 5], before);
    }
}
