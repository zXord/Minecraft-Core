//! Keep the opaque landscape, animated sprites and ordinary widgets in paint
//! order. A moving flake must never invalidate a full-window raster of the UI.
use super::*;
use egui_software_backend::{ColorFieldOrder, EguiSoftwareRender};

struct Controls;
pub(in crate::desktop::style) fn controls(ui: &Ui, rect: Rect) {
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: Arc::new(Controls),
    });
}

pub(in crate::desktop) struct Renderer {
    pub(super) ui: EguiSoftwareRender,
    sky: EguiSoftwareRender,
    opaque: surface::Cache,
    pub(super) glass: surface::Cache,
    live: std::collections::HashSet<egui::TextureId>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self {
            ui: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            sky: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            opaque: Default::default(),
            glass: Default::default(),
            live: Default::default(),
        }
    }
}

impl Renderer {
    pub(super) fn background<'a>(
        &mut self,
        dst: &mut BufferMutRef<'_>,
        jobs: &'a [ClippedPrimitive],
        textures: &TexturesDelta,
        scale: f32,
    ) -> &'a [ClippedPrimitive] {
        // Raster keys contain texture IDs, not the pixels behind each ID.
        // Reusing an existing texture for a different picture must also drop
        // its old raster. Appending glyphs to the atlas preserves old glyphs.
        let mut changed = false;
        for (id, delta) in &textures.set {
            if !self.live.insert(*id) && (*id != egui::TextureId::default() || delta.pos.is_none())
            {
                changed = true;
            }
        }
        for id in &textures.free {
            self.live.remove(id);
        }
        if changed {
            for renderer in [&mut self.sky, &mut self.ui] {
                renderer.render_to_canvas(1, 1, &[], &TexturesDelta::default(), scale);
            }
        }
        let i = jobs.iter().position(
            |j| matches!(&j.primitive, Primitive::Callback(c) if c.callback.is::<Controls>()),
        );
        let Some(i) = i else {
            // Keep the texture store current for a possible first scene
            // without reserving another full canvas for tool windows.
            if !textures.is_empty() {
                self.sky.render_to_canvas(1, 1, &[], textures, scale);
            }
            return jobs;
        };
        // The full-window image covers the panel's initial solid fill.
        // Only the small sun/moon and flock need the mesh rasterizer.
        let mut sky = &jobs[..i];
        for (index, job) in sky.iter().enumerate() {
            if let Primitive::Callback(cb) = &job.primitive
                && let Some(image) = cb.callback.downcast_ref::<surface::Picture>()
            {
                image.draw(&mut self.opaque, dst);
                sky = &sky[index + 1..];
                break;
            }
        }
        self.sky.render(dst, sky, textures, scale);
        &jobs[i + 1..]
    }
}
