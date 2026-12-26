use super::*;
use crate::desktop::test_surface::{Surface, click, label};
use egui::Event as Input;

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
#[ignore = "Time full clock updates separately from ordinary hover frames"]
fn clock_frame_paint_times() -> Result<()> {
    for (width, height) in [(800, 600), (1200, 800), (1920, 1080), (2560, 1440)] {
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(&Root::open(tmp.path())?)?;
        let mut screen = Surface::new(width, height);
        for _ in 0..4 {
            screen.frame(&mut app, vec![]);
        }
        open_review(&mut app);
        screen.sample_clock(&mut app);
    }
    Ok(())
}

/// Exercise a changing backdrop and an interactive menu in one process.
/// A quarter second between clock samples covers 24 in-app hours in six
/// hours without continuously occupying a core. No real window or account.
#[test]
#[ignore = "A full day of 1200 × 800 clock frames and 1,440 location menu cycles"]
fn clock_and_location_menu_endurance() -> Result<()> {
    use std::time::{Duration, Instant};
    let minutes = std::env::var("MC_QA_CLOCK_MINUTES")
        .unwrap_or_else(|_| "1440".into())
        .parse::<u32>()?;
    anyhow::ensure!((1..=1440).contains(&minutes));
    let tmp = tempfile::tempdir()?;
    let mut app = fixture(&Root::open(tmp.path())?)?;
    let mut screen = Surface::new(1200, 800);
    for _ in 0..4 {
        screen.frame(&mut app, vec![]);
    }
    open_review(&mut app);
    for _ in 0..4 {
        screen.frame(&mut app, vec![]);
    }
    let location = label(&screen.frame(&mut app, vec![]).0, "Server Only");
    let mut target = location;
    let mut times = Vec::with_capacity(3600);
    let start = Instant::now();
    for second in 0..minutes * 60 {
        if second % 30 == 0 {
            for down in [true, false] {
                screen.frame(
                    &mut app,
                    vec![Input::PointerMoved(location), click(location, down)],
                );
            }
            for _ in 0..4 {
                screen.frame(&mut app, vec![]);
            }
            let (out, _) = screen.frame(&mut app, vec![]);
            if second % 60 == 0 {
                target = label(&out, "Client & Server");
            } else {
                assert!(!egui::Popup::is_any_open(&app.ctx));
                target = label(&out, "Server Only");
            }
        }
        screen.next_clock_second();
        let hover = if second % 2 == 0 { location } else { target };
        let (out, timing) = screen.frame(&mut app, vec![Input::PointerMoved(hover)]);
        let _ = label(&out, "Server Only");
        times.push(timing[2]);
        if times.len() == 3600 {
            times.sort_unstable();
            println!(
                "DAY hours={} cycles={} elapsed_s={} p50_us={} p95_us={} max_us={}",
                (second + 1) / 3600,
                (second + 1) / 60,
                start.elapsed().as_secs(),
                times[1799],
                times[3419],
                times[3599],
            );
            times.clear();
        }
        let due = Duration::from_millis(250 * u64::from(second + 1));
        std::thread::sleep(due.saturating_sub(start.elapsed()));
    }
    Ok(())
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
