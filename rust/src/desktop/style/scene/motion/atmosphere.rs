use super::*;
use std::f32::consts::TAU;

impl Landscape {
    pub(super) fn sky(&mut self) {
        if self.day > 0. {
            for i in 0..5 {
                let speed = 1.7 + 2. * scatter(i);
                let phase = (scatter(i + 12) + self.t * speed / 860.).fract();
                let alpha = (phase.min(1. - phase) * 8.).min(1.) * self.day;
                let x = 545. + phase * 860.;
                let y = 43. + 106. * scatter(i + 10) + (960. - x) * 0.088;
                for n in 0..17 {
                    let id = 110 * i + n;
                    let dx = 142. * (scatter(id + 49) - 0.5);
                    let dy = 11. * (scatter(id + 81) - 0.5) - 0.21 * dx;
                    self.block(
                        vec2(x + dx, y + dy),
                        vec2(7. + 17. * scatter(id + 203), 2.6),
                        tint(0xe2faff, alpha * (0.023 + scatter(id + 25) * 0.086)),
                    );
                }
            }
        }
        let dark = 1. - self.day;
        if dark <= 0. {
            return;
        }
        // Soft bands travel along the two painted auroral curtains.

        for i in 0..72 {
            let u = i as f32 / 71.;
            let offset = self.t * 0.65;
            let wave = |phase: f32| (u * 13. + phase - offset).sin();
            let a = dark * (u * TAU * 0.5).sin() * (0.100 + 0.055 * wave(0.));
            let up = 5. * wave(1.5);
            let top = vec2(
                620. + 293. * u,
                147. - 153. * u - 10. * (u * TAU).sin() + up,
            );
            self.soft(top, vec2(15., 66. + 21. * wave(0.4)), tint(0x5bfada, a));
            let lower = vec2(
                785. + 516. * u,
                218. - 168. * u - 8. * (u * TAU * 1.26).sin() + up,
            );
            if u < 0.48 || u > 0.74 {
                self.soft(
                    lower,
                    vec2(21., 55. + 13. * wave(1.8)),
                    tint(0x20ebd5, a * 0.91),
                );
            }
        }

        for i in 0..72 {
            let x = 520. + 970. * scatter(i * 59);
            let y = 3. + scatter(i * 25 + 3) * if x < 945. { 234. } else { 119. };
            let p = vec2(x, y);
            let sparkle = (self.t * (0.48 + 0.7 * scatter(i + 27)) + 6. * scatter(i + 77))
                .sin()
                .max(0.)
                .powi(7);
            let intensity = dark * (0.14 + sparkle * 0.79);
            let size = 1. + sparkle * 1.8;
            self.block(p, Vec2::splat(size), tint(0xdefaff, intensity));
            if sparkle > 0.21 {
                self.soft(p, Vec2::splat(15.), tint(0x74d9ff, intensity * 0.44));
            }
        }
    }

    pub(super) fn flock(&mut self) {
        let phase = ((self.t + 12.) / 32.).fract();
        let flight = phase * 32. - 12.;
        let bats = self.season == Season::October;
        let mut birds = Mesh::default();
        for (i, (x, y)) in FLOCK.into_iter().enumerate() {
            let offset = i as f32 * 1.9;
            let flutter = (self.t * 1.07 + offset).sin();
            let flap = (self.t * if bats { 13.4 } else { 7.3 } + offset).sin();
            let mut point = vec2(x as f32 + 12. * flight, y as f32 - 6.9 * flight);
            let mut rise = 2.5;
            if self.moving {
                rise += flap * (1.8 + 2. * flutter);
                point.y += (self.t * 0.74 + offset).sin() * 4. + 0.64 * flap;
            }
            let alpha = (phase.min(1. - phase) * 10.).min(1.);
            let ink = tint(if bats { 0x200d2b } else { 0x071427 }, alpha);
            let span = if bats {
                1.57
            } else {
                0.92 + scatter(i as u32) * 0.19
            };
            self.block(point, vec2(3.7, 2.6) * span, ink);
            // The two spars fold together during upstroke. The body bobs
            // slightly in the opposite direction, then settles into a glide.
            for side in [-1., 1.] {
                let spread = side * (8.6 - 0.25 * rise.abs());
                let tip = vec2(spread, 0.3 - rise);
                let wrist = vec2(0.63 * spread, -2. - rise * 0.67);
                let trailing = if bats { 4. } else { 1.7 };
                let verts = [
                    vec2(0., -0.65),
                    wrist,
                    tip,
                    wrist + vec2(0., trailing),
                    vec2(0., 1.4),
                ];
                let start = birds.vertices.len() as u32;
                for vertex in verts {
                    birds.colored_vertex(self.pt(point + vertex * span), ink);
                }
                for (a, b, c) in [(0, 1, 3), (1, 2, 3), (0, 3, 4)] {
                    birds.add_triangle(start + a, start + b, start + c);
                }
            }
        }
        self.painter.add(birds);
    }
}
