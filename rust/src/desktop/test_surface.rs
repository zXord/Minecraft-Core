//! Exercise the real CPU painter as well as the egui layout pass.
//! These timings exclude the desktop compositor and physical mouse latency.
use super::*;
use egui::{Event as Input, Pos2, Rect, epaint::Shape};
use egui_software_backend::BufferMutRef;

pub(super) fn label(shapes: &[egui::epaint::ClippedShape], name: &str) -> Pos2 {
    shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing control {name}"))
}

pub(super) fn click(pos: Pos2, pressed: bool) -> Input {
    Input::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

pub(super) struct Surface {
    renderer: style::backdrop::Renderer,
    pub(super) pixels: Vec<[u8; 4]>,
    pub(super) width: usize,
    height: usize,
    tick: u64,
}
impl Surface {
    pub(super) fn new(width: usize, height: usize) -> Self {
        Self {
            renderer: Default::default(),
            pixels: vec![[0; 4]; width * height],
            width,
            height,
            tick: 0,
        }
    }

    pub(super) fn next_clock_second(&mut self) {
        self.tick = (self.tick / 60 + 1) * 60 - 1;
    }

    pub(super) fn frame(
        &mut self,
        app: &mut Desktop,
        events: Vec<Input>,
    ) -> (Vec<egui::epaint::ClippedShape>, [u128; 3]) {
        self.tick += 1;
        // Include the once-per-second lighting update in the hover samples.
        app.fixture_time = Some(scene::sky::Moment::at_second(
            330 * 60 + (self.tick / 60) as u32,
        ));
        let ctx = app.ctx.clone();
        let time = self.tick as f64 / 60.;
        scene::motion::Frame::sample(&ctx, 12, time as f32);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(self.width as f32, self.height as f32),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let start = Instant::now();
        let out = ctx.run(input, |ctx| app.draw(ctx));
        let layout = start.elapsed();
        let shapes = out.shapes.clone();
        let meshes = ctx.tessellate(out.shapes, out.pixels_per_point);
        let paint = Instant::now();
        style::backdrop::paint(
            &mut self.renderer,
            &mut BufferMutRef::new(&mut self.pixels, self.width, self.height),
            &meshes,
            out.textures_delta,
            out.pixels_per_point,
        );
        let total = start.elapsed();
        (
            shapes,
            [
                layout.as_micros(),
                paint.elapsed().as_micros(),
                total.as_micros(),
            ],
        )
    }

    pub(super) fn sample(&mut self, app: &mut Desktop, phase: &str, targets: &[Pos2]) {
        let mut times = vec![];
        for i in 0..68 {
            let target = targets[i % targets.len()];
            let (_, time) = self.frame(app, vec![Input::PointerMoved(target)]);
            if i >= 8 {
                times.push(time);
            }
        }
        let percentile = |field: usize, p: usize| {
            let mut values: Vec<_> = times.iter().map(|t| t[field]).collect();
            values.sort_unstable();
            values[(values.len() * p).div_ceil(100) - 1]
        };
        println!(
            "HOVER width={} mode={phase} frames={} layout50_us={} raster50_us={} total50_us={} total95_us={} max_us={}",
            self.width,
            times.len(),
            percentile(0, 50),
            percentile(1, 50),
            percentile(2, 50),
            percentile(2, 95),
            percentile(2, 100)
        );
    }

    // Regular hover timings mostly sample the cached backdrop. Isolate
    // the frames when the moving sun, landscape and glass all change.
    pub(super) fn sample_clock(&mut self, app: &mut Desktop) {
        use sha2::{Digest, Sha256};
        let mut times = vec![];
        let mut hashes = Sha256::new();
        for second in 1..=32 {
            self.tick = second * 60 - 1;
            let (_, time) = self.frame(app, vec![]);
            if second > 2 {
                times.push(time);
            }
            if [3, 16, 32].contains(&second) {
                hashes.update(self.pixels.as_flattened());
            }
        }
        let quantile = |index: usize, rank: usize| {
            let mut samples = times.iter().map(|x| x[index]).collect::<Vec<_>>();
            samples.sort_unstable();
            samples[rank]
        };
        println!(
            "CLOCK width={} height={} frames={} layout50_us={} raster50_us={} total50_us={} total95_us={} max_us={} digest={:x}",
            self.width,
            self.height,
            times.len(),
            quantile(0, 14),
            quantile(1, 14),
            quantile(2, 14),
            quantile(2, 28),
            quantile(2, 29),
            hashes.finalize()
        );
    }
}
