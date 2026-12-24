//! Exercise the real CPU painter as well as the egui layout pass.
//! These timings exclude the desktop compositor and physical mouse latency.
use super::*;
use egui::{Event as Input, Pos2, epaint::Shape};
use egui_software_backend::BufferMutRef;

fn label(shapes: &[egui::epaint::ClippedShape], name: &str) -> Pos2 {
    shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing control {name}"))
}

fn click(pos: Pos2, pressed: bool) -> Input {
    Input::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

struct Surface {
    renderer: style::backdrop::Renderer,
    pixels: Vec<[u8; 4]>,
    width: usize,
    height: usize,
    tick: u64,
}
impl Surface {
    fn new(width: usize, height: usize) -> Self {
        Self {
            renderer: Default::default(),
            pixels: vec![[0; 4]; width * height],
            width,
            height,
            tick: 0,
        }
    }

    fn frame(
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

    fn sample(&mut self, app: &mut Desktop, phase: &str, targets: &[Pos2]) {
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
}

fn fixture(root: &Root) -> Result<Desktop> {
    let host = root.dir("server")?;
    let profile = root.dir("profile")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.14".into()),
        ..Default::default()
    }
    .save(&host)?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    app.register(Instance::new(Kind::Server, "Test server", host.path())?)?;
    app.fixture_mods("mods-results")?;
    let list = &mut app.content.picker.result.as_mut().unwrap().hits;
    let sample = list[0].clone();
    list.extend((3..catalog::PAGE_SIZE).map(|i| catalog::Hit {
        project_id: format!("extra{i:03}"),
        title: format!("Extra project {i}"),
        ..sample.clone()
    }));
    Ok(app)
}

fn open_review(app: &mut Desktop) {
    let release = Release {
        project: "abcdefg0".into(),
        id: "Version2".into(),
        name: "Blue Skies 1.2".into(),
        kind: "mod".into(),
        mc: vec!["1.21.1".into()],
        loaders: vec!["fabric".into()],
        file: "Blue-Skies.jar".into(),
        ..Default::default()
    };
    let mut plan = Proposal::default();
    plan.groups.push(mods::Group {
        location: Location::Mods,
        files: vec![release.clone()],
        replace: None,
    });
    app.content.proposal = Some(InstallReview {
        copies: Default::default(),
        guide: Default::default(),
        request: Request {
            release,
            mc: "1.21.1".into(),
            loader: "fabric".into(),
            target: vec![Location::Mods],
            optional: vec![],
        },
        plan,
        selected: None,
    });
}

#[test]
#[ignore = "Measures the software renderer at two window sizes in an optimized build"]
fn browse_hover_paint_times() -> Result<()> {
    for (width, height) in [(1200, 800), (1920, 1080)] {
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(&Root::open(tmp.path())?)?;
        let mut screen = Surface::new(width, height);
        for _ in 0..4 {
            screen.frame(&mut app, vec![]);
        }
        let (out, _) = screen.frame(&mut app, vec![]);
        let idle = pos2(3., 3.);
        let hit = label(&out, "Blue Skies");
        let install = app
            .ctx
            .read_response(egui::Id::new(("browse-install", "abcdefg0", 2usize)))
            .unwrap()
            .rect
            .center();
        screen.sample(&mut app, "result", &[idle, hit, install]);
        open_review(&mut app);
        for _ in 0..4 {
            screen.frame(&mut app, vec![]);
        }
        let (out, _) = screen.frame(&mut app, vec![]);
        let location = label(&out, "Server Only");
        screen.sample(&mut app, "location", &[idle, location]);
        for pressed in [true, false] {
            screen.frame(
                &mut app,
                vec![Input::PointerMoved(location), click(location, pressed)],
            );
        }
        for _ in 0..4 {
            screen.frame(&mut app, vec![]);
        }
        let (out, _) = screen.frame(&mut app, vec![]);
        let targets = ["Client Only", "Client & Server", "Unassigned"].map(|n| label(&out, n));
        screen.sample(&mut app, "menu", &targets);
        scene::motion::Effects {
            motion: false,
            seasonal: false,
        }
        .save(&mut app.profile.data.settings);
        screen.sample(&mut app, "menu-static", &targets);
    }
    Ok(())
}

fn warning_fixture(
    root: &Root,
    screen: &mut Surface,
) -> Result<(Desktop, Vec<egui::epaint::ClippedShape>)> {
    let mut app = fixture(root)?;
    app.fixture_mods("mods-dependencies")?;
    app.content
        .fixture_dependency_target("mods-dependencies-mismatch");
    for _ in 0..4 {
        screen.frame(&mut app, vec![]);
    }
    let (out, _) = screen.frame(&mut app, vec![]);
    Ok((app, out))
}

#[test]
fn dependency_review_waits_for_a_location_change_or_explicit_override() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut screen = Surface::new(800, 600);
    let (mut app, out) = warning_fixture(&Root::open(tmp.path())?, &mut screen)?;
    let install = label(&out, "Install 2 mods");
    let toggle = label(&out, "Install anyway");
    // Sample the button fill above its text, away from the rounded edge.
    let pixel = (install.y as usize - 15) * screen.width + install.x as usize;
    let disabled = screen.pixels[pixel];
    let mut press = |app: &mut Desktop, at| {
        for down in [true, false] {
            screen.frame(app, vec![Input::PointerMoved(at), click(at, down)]);
        }
        screen.frame(app, vec![]);
        screen.pixels[pixel]
    };
    assert_eq!(press(&mut app, install), disabled);
    assert!(app.content.proposal.is_some() && !app.busy());
    assert_ne!(press(&mut app, toggle), disabled);
    assert!(app.content.allow_incompatible);
    assert_eq!(press(&mut app, toggle), disabled);
    assert!(!app.content.allow_incompatible);
    press(&mut app, label(&out, "Cancel"));
    assert!(app.content.proposal.is_none() && !app.busy());
    Ok(())
}

#[test]
fn failed_location_changes_stay_visible_in_the_review_without_changing_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut screen = Surface::new(778, 544);
    let mut app = fixture(&Root::open(tmp.path())?)?;
    app.fixture_mods("mods-dependencies")?;
    let review = app.content.proposal.as_mut().unwrap();
    let files = &mut review.plan.groups[0].files;
    // A cycle cannot silently move the main mod to the opposite side.
    files[1].dependencies.push(catalog::Dependency {
        project_id: Some("blue1234".into()),
        dependency_type: "required".into(),
        ..Default::default()
    });
    for _ in 0..4 {
        screen.frame(&mut app, vec![]);
    }
    let button = app
        .ctx
        .read_response(egui::Id::new(("dependency-side", "library1", true)))
        .unwrap()
        .rect
        .center();
    for down in [true, false] {
        screen.frame(
            &mut app,
            vec![Input::PointerMoved(button), click(button, down)],
        );
    }
    let start = Instant::now();
    while app.busy() && start.elapsed() < Duration::from_secs(5) {
        app.dispatch();
        std::thread::sleep(Duration::from_millis(5));
    }
    let (out, _) = screen.frame(&mut app, vec![]);
    label(
        &out,
        "No change. This library would also install the main mod on the server.",
    );
    let review = app.content.proposal.as_ref().unwrap();
    assert!(review.copies.group.is_none());
    assert_eq!(review.request.target, [Location::Shared]);
    assert!(!app.root()?.child("mods/Cloud-Library-2.0.jar")?.exists());
    Ok(())
}

#[test]
#[ignore = "Measures the dependency window in an optimized build"]
fn dependency_review_hover_paint_times() -> Result<()> {
    for (width, height) in [(800, 600), (1200, 800), (1920, 1080)] {
        let tmp = tempfile::tempdir()?;
        let mut screen = Surface::new(width, height);
        let mut app = fixture(&Root::open(tmp.path())?)?;
        app.fixture_mods("mods-dependencies")?;
        for _ in 0..4 {
            screen.frame(&mut app, vec![]);
        }
        let (out, _) = screen.frame(&mut app, vec![]);
        let mut targets = ["Main mod", "Client Only", "Cloud Library"]
            .map(|name| label(&out, name))
            .to_vec();
        for both in [false, true] {
            let choice = app
                .ctx
                .read_response(egui::Id::new(("dependency-side", "library1", both)))
                .context("Missing dependency location")?;
            targets.push(choice.rect.center());
        }
        screen.sample(&mut app, "dependency", &targets);
    }
    Ok(())
}
