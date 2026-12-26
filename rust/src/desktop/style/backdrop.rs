//! Draw the landscape, seasonal effects and controls in order. Modal dimming
//! stays in the controls pass so hovering a button can reuse the UI raster.
use egui::{
    Rect, TexturesDelta, Ui,
    epaint::{ClippedPrimitive, Primitive},
};
use egui_software_backend::BufferMutRef;
use std::sync::Arc;

mod landscape;
mod surface;
pub(in crate::desktop) use landscape::Renderer;
pub(super) use landscape::controls;
pub(super) use surface::{pane, picture};

// The landscape and the glass are resampled only at a clock change or
// resize. Divide large images into independent bands. Always work on the
// calling thread too, including if a helper thread can't be started.
pub(in crate::desktop::style) fn stripes<T: Send>(
    pixels: &mut [T],
    width: usize,
    paint: impl Fn(usize, &mut [T]) + Sync,
) {
    use std::{sync::Mutex, thread};
    if pixels.len() < 512 * 1024 {
        return paint(0, pixels);
    }
    let workers = thread::available_parallelism().map_or(1, |n| n.get().min(4));
    if workers == 1 {
        return paint(0, pixels);
    }
    let rows = (pixels.len() / width).div_ceil(workers * 3);
    let pending = Mutex::new(pixels.chunks_mut(rows * width).enumerate());
    let draw = || loop {
        let next = pending.lock().unwrap().next();
        let Some((i, strip)) = next else { break };
        paint(i * rows, strip);
    };
    thread::scope(|scope| {
        for _ in 1..workers {
            if thread::Builder::new().spawn_scoped(scope, draw).is_err() {
                break;
            }
        }
        draw();
    });
}

pub(in crate::desktop) fn paint(
    renderer: &mut Renderer,
    target: &mut BufferMutRef<'_>,
    jobs: &[ClippedPrimitive],
    mut textures: TexturesDelta,
    scale: f32,
) {
    let jobs = renderer.background(target, jobs, &textures, scale);
    let mut start = 0;
    for (index, job) in jobs.iter().enumerate() {
        let Primitive::Callback(paint) = &job.primitive else {
            continue;
        };
        if let Some(pane) = paint.callback.downcast_ref::<surface::Pane>() {
            // The workspace glass sits behind every control. Keep labels
            // and the tint together in the cached UI pass below.
            pane.draw(
                &mut renderer.glass,
                target,
                paint.rect,
                job.clip_rect,
                scale,
            );
            continue;
        }
        let Some(field) = paint
            .callback
            .downcast_ref::<super::scene::motion::Particles>()
        else {
            continue;
        };
        // Upload each texture only once and keep it alive until the last layer.
        if start < index {
            let first = TexturesDelta {
                set: std::mem::take(&mut textures.set),
                free: Vec::new(),
            };
            renderer
                .ui
                .render(target, &jobs[start..index], &first, scale);
        }
        field.draw(target, job.clip_rect.intersect(paint.rect), scale);
        start = index + 1;
    }
    renderer.ui.render(target, &jobs[start..], &textures, scale);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, Context, Pos2, RawInput, pos2, vec2};

    #[test]
    fn animation_never_leaves_trails_or_covers_widgets_after_resize_or_texture_change() {
        let ctx = Context::default();
        let mut painter = Renderer::default();
        let solid = |c| egui::ColorImage::filled([8, 8], c);
        let mut image = ctx.load_texture(
            "background",
            solid(Color32::BLUE),
            egui::TextureOptions::NEAREST,
        );
        for (frame, width) in [144, 144, 144, 160, 144, 144].into_iter().enumerate() {
            if frame == 2 {
                image.set(solid(Color32::GREEN), egui::TextureOptions::NEAREST);
            }
            let r = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, 86.));
            let input = RawInput {
                screen_rect: Some(r),
                ..Default::default()
            };
            let x = 8. + 10. * frame as f32;
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.painter().image(
                            image.id(),
                            r,
                            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                            Color32::WHITE,
                        );
                        ui.painter().rect_filled(
                            Rect::from_min_size(pos2(x, 8.), vec2(6., 16.)),
                            0,
                            Color32::WHITE,
                        );
                        controls(ui, r);
                        ui.painter().rect_filled(
                            Rect::from_min_size(pos2(1., 16.), vec2(136., 6.)),
                            0,
                            Color32::RED,
                        );
                    });
            });
            let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
            let mut buf = vec![[29; 4]; width * 86];
            paint(
                &mut painter,
                &mut BufferMutRef::new(&mut buf, width, 86),
                &primitives,
                output.textures_delta,
                output.pixels_per_point,
            );
            let base = if frame < 2 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            assert_eq!(buf[10 * width + 2], base, "stale background on {frame}");
            assert_eq!(
                buf[10 * width + x as usize + 2],
                [255; 4],
                "lost sprite on {frame}"
            );
            assert_eq!(
                buf[18 * width + x as usize + 2],
                [0, 0, 255, 255],
                "sprite covered UI on {frame}"
            );
            if frame > 0 {
                assert_eq!(buf[10 * width + x as usize - 8], base, "trail on {frame}");
            }
        }
    }
    #[test]
    fn closing_a_dimmed_dialog_restores_every_pixel_even_after_resizing() {
        let ctx = Context::default();
        let mut renderer = Renderer::default();
        let sizes = if cfg!(debug_assertions) {
            [(125, 93, 1.), (177, 120, 1.5)]
        } else {
            [(1200, 800, 1.), (1800, 1200, 1.5)]
        };
        for (width, height, scale) in sizes {
            let mut frame = |modal: bool| {
                let size = vec2(width as f32, height as f32) / scale;
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let output = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            let r = ui.max_rect();
                            ui.painter().rect_filled(r, 0, Color32::BLACK);
                            ui.painter().rect_filled(
                                Rect::from_min_max(Pos2::ZERO, pos2(size.x * 0.5, size.y)),
                                0,
                                Color32::WHITE,
                            );
                            if modal {
                                ui.painter()
                                    .rect_filled(r, 0, Color32::from_black_alpha(128));
                                ui.painter().rect_filled(
                                    Rect::from_min_size(pos2(1., 1.), vec2(12., 12.)),
                                    0,
                                    Color32::RED,
                                );
                            }
                        });
                });
                let mut buf = vec![[0; 4]; width * height];
                let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
                paint(
                    &mut renderer,
                    &mut BufferMutRef::new(&mut buf, width, height),
                    &primitives,
                    output.textures_delta,
                    output.pixels_per_point,
                );
                buf
            };
            let before = frame(false);
            for _ in 0..2 {
                let result = frame(true);
                assert_eq!(&result[5 * width + 5][..3], &[0, 0, 255]);
                let dimmed = (height / 2) * width + width / 4;
                assert!((120..135).contains(&result[dimmed][0]));
            }
            assert_eq!(before, frame(false), "Stale layer after closing");
        }
    }
}
