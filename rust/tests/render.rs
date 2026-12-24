#![cfg(feature = "desktop")]
use anyhow::Result;
use egui::{Context, Event, Pos2, Rect};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use minecraft_core::{
    desktop::Desktop,
    profile::{Instance, Kind, Profile, Server},
    storage::Root,
};
use std::time::Instant;

fn exercise(kind: Kind, width: usize, height: usize, scale: f32) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let instance = root.dir("instance")?;
    if kind == Kind::Server {
        Server {
            version: Some("1.21.1".into()),
            network_access: "loopback".into(),
            ..Default::default()
        }
        .save(&instance)?;
    }
    let item = Instance::new(kind, "Test instance", instance.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(item))?;
    let ctx = Context::default();
    let mut app = Desktop::open(profile.path(), &ctx)?;
    let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
    let mut pixels = vec![[0; 4]; width * height];
    let mut times = Vec::new();
    for i in 0..if cfg!(debug_assertions) { 4 } else { 64 } {
        let now = Instant::now();
        let mut input = egui::RawInput {
            time: Some(i as f64 / 60.),
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(width as f32, height as f32) / scale,
            )),
            events: vec![Event::PointerMoved(egui::pos2(140. + i as f32 * 12., 80.))],
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(scale);
        let out = ctx.run(input, |ctx| app.draw(ctx));
        let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
        renderer.render(
            &mut BufferMutRef::new(&mut pixels, width, height),
            &primitives,
            &out.textures_delta,
            out.pixels_per_point,
        );
        times.push(now.elapsed().as_micros());
    }
    let name = format!("{kind:?}-{width}x{height}");
    let first = times.remove(0);
    times.sort_unstable();
    println!(
        "{name} frame time (µs) first={first} median={} p95={}",
        times[times.len() / 2],
        times[times.len() * 95 / 100]
    );
    // The brand sits at the left of the landscape on both home screens.
    // Check a tight region so a heading or unrelated white control cannot pass.
    let s = (width as f32 / 1511.)
        .min(height as f32 / 1041.)
        .clamp(0.65 * scale, 1.32 * scale);
    let white = pixels
        .chunks_exact(width)
        .take((66. * s) as usize)
        .skip((24. * s) as usize)
        .flat_map(|line| &line[(111. * s) as usize..(356. * s) as usize])
        .filter(|p| p[..3].iter().all(|c| *c > 230))
        .count();
    assert!(
        white > 250,
        "{name}: unreadable brand at scale {scale} ({white})"
    );
    // A fresh server cannot start before the license is accepted. An empty
    // client can add an invite immediately. Verify both button states in BGRA.
    let color = if kind == Kind::Server {
        [0x47, 0x30, 0x1c] // ActionStyle disabled surface, BGRA
    } else {
        [90, 128, 255]
    };
    // Limit the sample to the left action card. The landscape and dock
    // can also contain coral, especially near local sunset.
    let action_pixels = || {
        pixels
            .chunks_exact(width)
            .skip(height / 3)
            .take(height / 2)
            .flat_map(|line| &line[(70. * s) as usize..(570. * s) as usize])
    };
    let action = action_pixels().filter(|p| p[..3] == color).count();
    assert!(
        action > 9000,
        "{name}: missing action with fill {color:?} ({action})"
    );
    if kind == Kind::Server {
        let coral = action_pixels().filter(|p| p[..3] == [90, 128, 255]).count();
        assert!(
            coral < 2000,
            "{name}: enabled Start before license acceptance"
        );
    }
    if let Some(folder) = std::env::var_os("MC_QA_RENDER_DIR") {
        let path = std::path::PathBuf::from(folder).join(format!("{name}.png"));
        let mut file = std::fs::File::create_new(path)?;
        for pixel in &mut pixels {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        image::write_buffer_with_format(
            &mut file,
            bytemuck::cast_slice(&pixels),
            width as u32,
            height as u32,
            image::ExtendedColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
    }
    Ok(())
}

#[test]
fn both_desktop_modes_paint_backgrounds_and_text_at_three_dpi_scales() -> Result<()> {
    for kind in [Kind::Server, Kind::Client] {
        exercise(kind, 1200, 800, 1.)?;
        exercise(kind, 1472, 930, 1.25)?;
        exercise(kind, 1200, 900, 1.5)?;
    }
    Ok(())
}
