use super::*;
use std::f32::consts::TAU;

// The stepped banks of the lake in artwork coordinates.
fn banks(y: f32) -> (f32, f32) {
    let shore = [
        (798., 919., 1007.),
        (806., 752., 1098.),
        (820., 632., 1180.),
        (842., 381., 1344.),
        (856., 265., 1461.),
        (870., 244., 1509.),
        (905., 244., 1511.),
        (909., 279., 1511.),
        (951., 286., 1511.),
        (971., 407., 1511.),
        (988., 458., 1511.),
        (1021., 483., 1511.),
        (1035., 602., 1511.),
        (1041., 625., 1511.),
    ];
    for pair in shore.windows(2) {
        let (y0, l, r) = pair[0];
        let (y1, u, v) = pair[1];
        if y <= y1 {
            let t = ((y - y0) / (y1 - y0)).clamp(0., 1.);
            return (l + (u - l) * t, r + (v - r) * t);
        }
    }
    (0., 0.)
}

impl Landscape {
    pub(super) fn water(&mut self) {
        if !self
            .painter
            .clip_rect()
            .intersects(self.area(vec2(870., 920.), vec2(1280., 245.)))
        {
            return;
        }

        // Crest spacing and apparent wave speed increase towards the viewer.
        // Each band has an opposing, slower surface current.
        for i in 0..230 {
            let d = scatter(7 * i + 31);
            let depth = d * d;
            let y = 799. + 239. * depth;
            let (l, r) = banks(y);
            let mut x = l + (r - l) * scatter(23 * i + 71);
            let phase = 0.039 * x + self.t * (1.1 + 0.6 * d) + y * 0.22;
            let swell = (0.011 * x + y * 0.12 - self.t * 0.96).sin();
            x += (4. + 13. * d) * (0.53 * phase.sin() + 0.72 * swell);
            let w = (4. + 11. * scatter(i * 83)) * (0.50 + 1.2 * d) * (1.1 + 0.55 * phase.cos());
            if x - w < l || x + w > r {
                continue;
            }
            let h = 0.9 + d * 1.3;
            let center = vec2(x, y + (0.35 + 1.4 * depth) * phase.sin());
            let wave = 0.5 + 0.5 * (phase + swell).sin();
            let color = if x < 780. { 0x81e1fa } else { 0xe0faff };
            let alpha = (0.10 + 0.21 * wave) * (0.55 + scatter(i + 100));
            self.block(center, vec2(w, h), tint(color, alpha));
            self.block(
                center + vec2(w * 0.19, 1.1 * h),
                vec2(w * 1.1, h),
                tint(0x041b3a, alpha * 0.77),
            );
        }
        // Each column of broken light follows the position of a lamp or window.
        for (i, x) in [
            777., 827., 841., 881., 911., 929., 985., 1084., 1123., 1202., 1311., 1383., 1421.,
        ]
        .into_iter()
        .enumerate()
        {
            for j in 0..14 {
                let n = i as u32 * 31 + j;
                let d = ((j as f32 + scatter(23 * n)) * 0.071).min(1.);
                let y = 810. + 218. * d;
                let (l, r) = banks(y);
                let a = self.t * 2.1 + x * 0.034 + y * 0.21;
                let p = x + (0.5 * a).sin() * 8. * d + (3. + 6. * d) * a.cos();
                if p < l + 12. || p > r - 12. {
                    continue;
                }
                let strong = (0.5 + 0.5 * (a + scatter(n) * TAU).sin()).powi(2);
                let glow = (0.23 + 0.42 * strong) * (1. - d * 0.42);
                let width = (3. + d * 13.) * (0.7 + strong);
                self.block(
                    vec2(p, y + a.sin()),
                    vec2(width, 1.6 + d),
                    tint(0xffe195, glow),
                );
                self.block(
                    vec2(p - 2., y + 3. + a.sin()),
                    vec2(width * 1.1, 1.4 + d),
                    tint(0x082544, glow * 0.68),
                );
            }
        }
    }

    pub(super) fn firelight(&mut self) {
        for (i, (x, y)) in [
            (778., 604.),
            (831., 584.),
            (879., 589.),
            (989., 553.),
            (1097., 540.),
            (1151., 558.),
            (1208., 498.),
            (1313., 477.),
            (1360., 338.),
            (1391., 480.),
            (1285., 484.),
            (1270., 420.),
        ]
        .into_iter()
        .enumerate()
        {
            let flicker = self.t * 2.3 + i as f32 * 4.1;
            let strength = 0.53 + 0.27 * flicker.sin() + 0.14 * (1.84 * flicker).cos();
            let size = 36. + strength * 31.;
            self.soft(
                vec2(x, y),
                Vec2::splat(size),
                tint(0xffac3c, (0.22 + strength * 0.22) * (1. - self.day * 0.71)),
            );
        }
    }

    pub(super) fn smoke(&mut self) {
        if !self
            .painter
            .clip_rect()
            .intersects(self.area(vec2(1380., 278.), vec2(150., 180.)))
        {
            return;
        }
        // A thin wisp at the outlet feeds separate rolling puffs. At rest
        // the same field is evaluated at t=0, without scheduling repaints.
        self.soft(vec2(1357., 332.), vec2(23., 20.), tint(0xffdec9, 0.68));
        let color = rgb(0xd1d4ff).lerp_to_gamma(rgb(0xf3faff), self.day);
        for i in 0..8 {
            let seed = scatter(i * 73 + 2);
            let age = (self.t / 5.6 + (i as f32 + 0.4 * seed) / 8.).fract();
            let gust = self.t * 1.12 - age * 5.;
            let curl = age * TAU * 1.7 + seed * TAU;
            let lift = 116. * age * (0.83 + 0.17 * age);
            let drift = age * (43. + 18. * gust.sin()) + age.sqrt() * 7. * curl.cos();
            let center = vec2(1357. + drift, 335. - lift);
            let width = (24. + age * 40.) * (0.86 + 0.26 * seed);
            let density = (age * 14.).min(1.) * (1. - age * age) * (1. - age);
            self.soft(
                center,
                vec2(width * 1.25, width),
                color.gamma_multiply(0.83 * density),
            );
            for side in [-1., 1.] {
                let offset = vec2(
                    side * (0.22 + 0.05 * curl.cos()),
                    0.14 * curl.sin() * side - 0.05,
                );
                let size = width * (0.73 + 0.12 * side * curl.cos());
                self.soft(
                    center + offset * width,
                    Vec2::splat(size),
                    color.gamma_multiply(0.68 * density),
                );
            }
        }
    }

    pub(super) fn pines(&mut self) {
        let needles = rgb(0x052329).lerp_to_gamma(rgb(0x124524), self.day);
        // Needle clusters turn about fixed branch joints. The tips catch
        // more wind and carry the small caps of snow with them.
        for (x, y, height) in [
            (495., 137., 130.),
            (561., 206., 130.),
            (612., 477., 89.),
            (687., 515., 90.),
            (1187., 405., 100.),
            (1372., 552., 176.),
            (1441., 247., 132.),
            (1491., 216., 170.),
            (1462., 415., 203.),
        ] {
            for i in 0..5 {
                let level = i as f32 / 5.;
                for side in [-1., 1.] {
                    let breeze = ((self.t * 1.3 + x * 0.013) - level * 0.67).sin();
                    let gust = (self.t * 0.73 - y * 0.011).cos();
                    let bend = (1.8 * breeze + 1.28 * gust) * (1. - level * 0.5) * height / 130.;
                    let width = (0.048 + 0.21 * level) * height;
                    let joint = vec2(x, y + height * level);
                    for j in 1..=4 {
                        let u = j as f32 * 0.25;
                        let end = joint
                            + vec2(
                                side * width * u + bend * (0.5 + u),
                                u * u * 3. + side * bend * u,
                            );
                        let lit = (x + self.t + u).sin() * 0.12;
                        self.block(
                            end,
                            vec2(width * 0.32 + 2., 4.5),
                            needles.gamma_multiply(0.66 + lit),
                        );
                        if j > 1 {
                            self.block(
                                end - vec2(0., 2.6),
                                vec2(width * 0.26 + 0.6, 1.8),
                                tint(0x9ccfff, 0.38 + 0.37 * self.day + lit),
                            );
                        }
                    }
                }
            }
        }
    }
}
