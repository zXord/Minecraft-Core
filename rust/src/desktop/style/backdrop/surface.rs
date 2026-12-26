//! The full backdrop and workspace glass are opaque, axis-aligned crops.
//! Scale each once per clock sample, then copy rows as the mouse moves.
use super::*;
use egui::{Color32, ColorImage, PaintCallback, Shape};

pub(super) struct Picture {
    image: Arc<ColorImage>,
    uv: Rect,
}

pub(super) struct Pane {
    picture: Picture,
    radius: u8,
}

pub(in crate::desktop::style) fn picture(rect: Rect, uv: Rect, image: Arc<ColorImage>) -> Shape {
    Shape::Callback(PaintCallback {
        rect,
        callback: Arc::new(Picture { image, uv }),
    })
}

pub(in crate::desktop::style) fn pane(
    rect: Rect,
    uv: Rect,
    image: Arc<ColorImage>,
    radius: u8,
) -> Shape {
    Shape::Callback(PaintCallback {
        rect,
        callback: Arc::new(Pane {
            picture: Picture { image, uv },
            radius,
        }),
    })
}

#[derive(Default)]
pub(super) struct Cache {
    source: Option<(Arc<ColorImage>, Rect, [usize; 2])>,
    pixels: Vec<[u8; 4]>,
}

impl Picture {
    fn scale<'a>(&self, cache: &'a mut Cache, dst: &BufferMutRef<'_>) -> &'a [[u8; 4]] {
        let size = [dst.width, dst.height];
        if !cache.source.as_ref().is_some_and(|(image, uv, dims)| {
            Arc::ptr_eq(image, &self.image) && *dims == size && *uv == self.uv
        }) {
            cache.pixels.resize(dst.width * dst.height, [0; 4]);
            resize(&self.image, self.uv, size, &mut cache.pixels);
            cache.source = Some((self.image.clone(), self.uv, size));
        }
        &cache.pixels
    }

    pub(super) fn draw(&self, cache: &mut Cache, dst: &mut BufferMutRef<'_>) {
        let pixels = self.scale(cache, dst);
        dst.data.copy_from_slice(pixels);
    }
}

impl Pane {
    pub(super) fn draw(
        &self,
        cache: &mut Cache,
        dst: &mut BufferMutRef<'_>,
        rect: Rect,
        clip: Rect,
        scale: f32,
    ) {
        let rect = rect * scale;
        let visible = rect.intersect(clip * scale);
        if !visible.is_positive() {
            return;
        }
        let pixels = self.picture.scale(cache, dst);
        let radius = (self.radius as f32 * scale).min(rect.size().min_elem() * 0.5);
        let width = dst.width;
        for y in visible.top().round() as usize..(visible.bottom().round() as usize).min(dst.height)
        {
            let distance = (y as f32 + 0.5 - rect.center().y).abs();
            let dy = (distance + radius - rect.height() * 0.5).clamp(0., radius);
            let inset = radius - (radius * radius - dy * dy).sqrt();
            let x0 = (rect.left() + inset).max(visible.left()).round() as usize;
            let x1 = ((rect.right() - inset).min(visible.right()).round() as usize).min(width);
            if x0 < x1 {
                let start = y * width;
                dst.data[start + x0..start + x1].copy_from_slice(&pixels[start + x0..start + x1]);
            }
        }
    }
}

// Bilinear sampling at pixel centers. Three 16-bit lanes hold RGB so the
// eight fractional bits of a weight cannot overflow into a neighbor.
fn lanes(pixel: Color32) -> u64 {
    (u64::from(pixel.r()) << 32) | (u64::from(pixel.g()) << 16) | u64::from(pixel.b())
}

fn mix(a: u64, b: u64, t: u64) -> u64 {
    ((a * (256 - t) + b * t) >> 8) & 0xff00ff00ff
}

fn axis(n: usize, src: usize, start: f32, end: f32) -> impl Iterator<Item = (usize, usize, u64)> {
    let step = (end - start) * src as f32 / n as f32;
    (0..n).map(move |i| {
        let p = (start * src as f32 + (i as f32 + 0.5) * step - 0.5).clamp(0., (src - 1) as f32);
        let at = p as usize;
        (at, (at + 1).min(src - 1), (p.fract() * 256.).round() as u64)
    })
}

fn resize(src: &ColorImage, uv: Rect, [w, h]: [usize; 2], dst: &mut [[u8; 4]]) {
    let [sw, sh] = src.size;
    let columns: Vec<_> = axis(w, sw, uv.left(), uv.right()).collect();
    let rows: Vec<_> = axis(h, sh, uv.top(), uv.bottom()).collect();
    super::stripes(dst, w, |start, band| {
        let mut line = vec![0; sw];
        for (row, &(top, bottom, fy)) in band.chunks_exact_mut(w).zip(&rows[start..]) {
            let a = &src.pixels[top * sw..][..sw];
            let b = &src.pixels[bottom * sw..][..sw];
            for ((value, &p), &q) in line.iter_mut().zip(a).zip(b) {
                *value = mix(lanes(p), lanes(q), fy);
            }
            for (pixel, &(left, right, fx)) in row.iter_mut().zip(&columns) {
                let rgb = mix(line[left], line[right], fx);
                *pixel = [rgb as u8, (rgb >> 16) as u8, (rgb >> 32) as u8, 255];
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn uneven_stripes_use_global_row_coordinates_and_visit_each_pixel_once() {
        for (width, height) in [(11, 9), (126, 87), (1511, 1041), (1921, 1081), (320, 4087)] {
            let mut pixels = vec![0_u32; width * height];
            super::super::stripes(&mut pixels, width, |row, data| {
                assert_eq!(data.len() % width, 0);
                for (offset, pixel) in data.iter_mut().enumerate() {
                    assert_eq!(*pixel, 0);
                    *pixel = (row * width + offset + 1) as u32;
                }
            });
            assert!(pixels.iter().enumerate().all(|(i, &n)| n == i as u32 + 1));
        }
    }

    #[test]
    fn opaque_crop_tracks_clock_changes_and_window_resizes() {
        let mut cache = Cache::default();
        let mut picture = Picture {
            image: Arc::new(ColorImage::new([2, 1], vec![Color32::RED, Color32::BLUE])),
            uv: Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        };
        let mut pixels = [[0; 4]; 3];
        picture.draw(&mut cache, &mut BufferMutRef::new(&mut pixels, 3, 1));
        assert_eq!(
            pixels,
            [[0, 0, 255, 255], [127, 0, 127, 255], [255, 0, 0, 255]]
        );
        picture.uv.min.x = 0.5;
        picture.draw(&mut cache, &mut BufferMutRef::new(&mut pixels, 3, 1));
        assert_eq!(pixels[1], [255, 0, 0, 255]);
        picture.image = Arc::new(ColorImage::filled([2, 1], Color32::GREEN));
        picture.draw(&mut cache, &mut BufferMutRef::new(&mut pixels, 3, 1));
        assert_eq!(pixels, [[0, 255, 0, 255]; 3]);
        picture.draw(&mut cache, &mut BufferMutRef::new(&mut pixels[..1], 1, 1));
        assert_eq!(cache.pixels.len(), 1);
    }

    #[test]
    fn glass_respects_rounded_corners_and_clips_at_high_dpi() {
        let pane = Pane {
            picture: Picture {
                image: Arc::new(ColorImage::filled([1, 1], Color32::WHITE)),
                uv: Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            },
            radius: 3,
        };
        let mut pixels = [[0; 4]; 20 * 20];
        pane.draw(
            &mut Cache::default(),
            &mut BufferMutRef::new(&mut pixels, 20, 20),
            Rect::from_min_size(pos2(1., 1.), vec2(8., 8.)),
            Rect::from_min_size(pos2(0., 0.), vec2(6., 10.)),
            2.,
        );
        assert_eq!(pixels[2 * 20 + 2], [0; 4]);
        assert_eq!(pixels[10 * 20 + 11], [255; 4]);
        assert_eq!(pixels[10 * 20 + 12], [0; 4]);
    }
}
