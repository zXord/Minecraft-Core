use super::*;

impl Landscape {
    pub(super) fn winter(&mut self) {
        // Follow the cabin eaves and the snow-covered branches.
        let mut lamp = |p: Vec2, id: u32, radius: f32| {
            let color = [0xff6450, 0xffda78, 0x3ee6bb, 0x90ccff, 0xffda78][id as usize % 5];
            let light = 0.75 + 0.19 * (1.6 * self.t + scatter(id) * 5.3).sin();
            self.soft(p, Vec2::splat(8. * radius), tint(color, light * 0.53));
            self.block(p, Vec2::splat(radius * 1.55), tint(color, light));
            self.block(p, Vec2::splat(radius * 0.71), tint(0xffffe7, light));
        };
        for i in 0..19 {
            let u = i as f32 / 18.;
            let p = vec2(
                1311. + 134. * u,
                435. + 20. * u + 6. * (u * std::f32::consts::TAU).sin().abs(),
            );
            lamp(p, i, 2.8);
        }
        for (x, y, w) in [
            (562., 222., 27.),
            (1442., 265., 27.),
            (1372., 576., 40.),
            (1491., 244., 34.),
        ] {
            for i in 0..3 {
                let n = 2 * i + 3;
                for j in 0..n {
                    let u = j as f32 / (n - 1) as f32;
                    let point = vec2(
                        x + (2. * u - 1.) * w * (0.31 + 0.27 * i as f32),
                        y + (0.36 + 0.95 * i as f32) * w + 4. * (u * std::f32::consts::PI).sin()
                            - 6. * u,
                    );
                    lamp(point, i * 7 + j, 2.3);
                }
            }
        }
        if !self.moving {
            return;
        }
        // Nearby flakes are larger and cross the same view faster. Wrapping
        // occurs outside the crop, so even the foreground flakes never pop.
        for i in 0..158 {
            let d = scatter(i * 23).powi(2);
            let speed = 12. + 36. * d;
            let y = (scatter(i * 11 + 37) * 1090. + speed * self.t).rem_euclid(1090.) - 20.;
            let drift = 0.75 * self.t + scatter(i + 17) * 6. + 0.01 * y;
            let x =
                (scatter(i + 10) * 1570. + (6. + 7. * d) * self.t + (6. + 9. * d) * drift.sin())
                    .rem_euclid(1570.)
                    - 25.;
            let opacity = (0.24 + 0.48 * d) * (0.86 + 0.14 * drift.cos());
            let radius = 1.3 + 2.6 * d;
            let p = vec2(x, y);
            self.block(p, Vec2::splat(radius), tint(0xf6fdff, opacity));
            if d > 0.77 {
                self.block(
                    p,
                    vec2(radius * 2., radius * 0.43),
                    tint(0xeaffff, opacity * 0.62),
                );
                self.block(
                    p,
                    vec2(radius * 0.43, radius * 2.),
                    tint(0xeaffff, opacity * 0.62),
                );
            }
        }
    }

    pub(super) fn halloween(&mut self) {
        // A pair of carved lanterns on the snowy ledge, with a matching
        // lantern across the lake. All three sit on the ground when still.
        for (x, y, s) in [(1328., 763., 3.3), (1289., 768., 2.2), (371., 799., 2.9)] {
            let point = vec2(x, y);

            let f = 0.83 + 0.14 * (self.t * 3.1 + x).sin();
            self.soft(point, vec2(28., 8.) * s, tint(0xff9e19, f * 0.63));
            self.soft(
                point - vec2(0., 5. * s),
                Vec2::splat(s * 26.),
                tint(0xff5614, f * 0.29),
            );
            let mut tile = |dx: f32, dy: f32, w: f32, h: f32, color: u32, a: f32| {
                self.block(point + vec2(dx, dy) * s, vec2(w, h) * s, tint(color, a));
            };
            tile(0., -5., 12., 9., 0x84301a, 1.);
            tile(-0.3, -5.1, 10.6, 10.2, 0xc65011, 1.);
            tile(-1., -5.6, 9., 8.9, 0xf07a15, 1.);
            tile(0., -10.8, 1.9, 2.4, 0x597033, 1.);
            tile(0., -10.1, 4., 0.9, 0x9f4717, 1.);
            for dx in [-2.4, 2.4] {
                tile(dx, -6.3, 2.6, 2.4, 0x6f2918, 1.);
                tile(dx, -6.2, 1.8, 1.6, 0xffeb81, f);
                tile(1.25 * dx, -3.4, 1.4, 1.4, 0xffe566, f);
            }
            tile(0., -2.6, 5.1, 1.2, 0xffe566, f);
            tile(-0.7, -3., 1.1, 1.1, 0x953009, 1.);
        }
        if !self.moving {
            return;
        }
        for i in 0..34 {
            let depth = scatter(12 * i);
            let offset = 22. * scatter(i + 4);
            let theta = self.t * (0.92 + depth) + offset;
            let y = (scatter(i + 91) * 1090. + (9. + 22. * depth) * self.t + 6. * theta.cos())
                .rem_euclid(1090.)
                - 20.;
            let x = (scatter(35 * i) * 1560. + 12. * self.t + 31. * theta.sin()).rem_euclid(1560.)
                - 20.;
            let size = 2.2 + 3.4 * depth;
            let color = [0xffbb34, 0xe45a18, 0xf78039, 0xce3c17][i as usize % 4];
            let p = vec2(x, y);
            let turn = (theta * 1.9).cos();
            self.block(
                p,
                vec2(size, size * (0.3 + turn.abs())),
                tint(color, 0.44 + depth * 0.43),
            );
            self.block(
                p + vec2(size * 0.6, turn * 2.1),
                Vec2::splat(size * 0.58),
                tint(0xffac36, 0.74),
            );
        }
    }
}
