use super::*;
use crate::desktop::installer::{Action, Mode, SIZE, Step, Wizard};
use crate::profile::removal::Choices;
use egui::{Event, Key, Modifiers, PointerButton};

fn sample(mode: Mode) -> Wizard {
    let mut model = Wizard::new(
        mode,
        r"C:\Users\Player\AppData\Local\Programs\Core Launcher".into(),
    );
    if mode == Mode::Remove {
        model.data = Some(r"C:\Users\Player\AppData\Roaming\Minecraft Core Rust".into());
        model.games = vec![
            (
                "Alpine Adventure".into(),
                r"C:\Users\Player\AppData\Local\Core Launcher\Clients\Alpine Adventure".into(),
            ),
            (
                "Weekend server".into(),
                r"D:\Games\Servers\Weekend server".into(),
            ),
        ];
        model.kept = 1;
        model.host_keys = true;
    }
    model
}

struct Scene {
    model: Wizard,
    ctx: Context,
    renderer: style::backdrop::Renderer,
    scale: f32,
}
impl Scene {
    fn new(mode: Mode, scale: f32) -> Self {
        let ctx = Context::default();
        style::configure(&ctx);
        Self {
            model: sample(mode),
            ctx,
            renderer: Default::default(),
            scale,
        }
    }
    fn frame(&mut self, events: Vec<Event>, image: bool) -> (Action, Capture) {
        let size = vec2(SIZE[0], SIZE[1]);
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(self.scale);
        let mut result = Action::Wait;
        let out = self.ctx.run(raw, |ctx| result = self.model.draw(ctx));
        let (mut labels, mut elided, mut clips) = (vec![], vec![], vec![]);
        for shape in &out.shapes {
            collect(&shape.shape, &mut labels, &mut elided);
            clips.resize(labels.len(), shape.clip_rect);
        }
        let width = (SIZE[0] * self.scale).round() as usize;
        let height = (SIZE[1] * self.scale).round() as usize;
        let mut pixels = vec![];
        if image {
            pixels.resize(width * height, [0; 4]);
            let jobs = self.ctx.tessellate(out.shapes, out.pixels_per_point);
            style::backdrop::paint(
                &mut self.renderer,
                &mut BufferMutRef::new(&mut pixels, width, height),
                &jobs,
                out.textures_delta,
                out.pixels_per_point,
            );
            for px in &mut pixels {
                px.swap(0, 2);
                px[3] = 255;
            }
        }
        (
            result,
            Capture {
                labels,
                elided,
                clips,
                pixels,
                width,
                height,
            },
        )
    }
    fn click(&mut self, label: &str) -> Action {
        let (_, frame) = self.frame(Vec::new(), false);
        let pos = frame.label(label).center();
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(
            vec![Event::PointerMoved(pos), button(true), button(false)],
            false,
        )
        .0
    }
}

#[test]
fn deleting_either_scope_requires_a_second_click_and_back_is_safe() {
    for (label, choice) in [
        (
            "Delete launcher data",
            Choices {
                data: true,
                games: false,
            },
        ),
        (
            "Delete game folders",
            Choices {
                data: false,
                games: true,
            },
        ),
    ] {
        let mut s = Scene::new(Mode::Remove, 1.);
        assert_eq!(s.model.choices, Choices::default());
        assert_eq!(s.click(label), Action::Wait);
        assert_eq!(s.model.choices, choice);
        assert_eq!(s.click("Review deletion"), Action::Wait);
        assert_eq!(s.model.step, Step::Review);
        let (_, frame) = s.frame(vec![], false);
        assert_eq!(
            frame
                .labels
                .iter()
                .any(|(t, _)| t.contains("Weekend server")),
            choice.games
        );
        assert_eq!(
            frame.labels.iter().any(|(t, _)| t.contains("Roaming")),
            choice.data
        );
        assert_eq!(s.click("Back"), Action::Wait);
        assert_eq!(s.model.step, Step::Start);
        assert_eq!(s.click("Review deletion"), Action::Wait);
        assert_eq!(s.click("Delete permanently"), Action::Apply(choice));
        assert_eq!(s.model.step, Step::Working);
    }
}

#[test]
fn uninstall_defaults_keep_data_and_escape_can_never_confirm() {
    let mut s = Scene::new(Mode::Remove, 1.);
    assert_eq!(s.click("Uninstall"), Action::Apply(Choices::default()));
    let escape = || Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    assert_eq!(s.frame(vec![escape()], false).0, Action::Wait);
    let mut s = Scene::new(Mode::Remove, 1.);
    s.click("Delete launcher data");
    s.click("Delete game folders");
    s.click("Review deletion");
    assert_eq!(s.frame(vec![escape()], false).0, Action::Wait);
    assert_eq!(s.model.step, Step::Start);
    assert_eq!(s.frame(vec![escape()], false).0, Action::Cancel);
}

#[test]
fn approved_update_shows_progress_once_and_only_reopens_on_success() {
    let mut s = Scene::new(Mode::AutoUpdate, 1.);
    assert_eq!(s.model.advance(None), Action::Apply(Choices::default()));
    assert_eq!(s.model.step, Step::Working);
    assert_eq!(s.model.exit(), Action::Wait);
    for _ in 0..2 {
        assert_eq!(s.model.advance(None), Action::Wait);
        let (action, frame) = s.frame(vec![], false);
        assert_eq!(action, Action::Wait);
        frame.shown("Updating…");
        frame.shown("Core Launcher will reopen automatically.");
        frame.absent("Ready to update");
        frame.absent("Open Core Launcher");
    }
    assert_eq!(s.model.advance(Some(Ok(()))), Action::Launch);
    assert_eq!(s.model.advance(Some(Ok(()))), Action::Wait);
    assert_eq!(s.model.advance(None), Action::Wait);

    let mut s = Scene::new(Mode::AutoUpdate, 1.);
    assert_eq!(s.model.advance(None), Action::Apply(Choices::default()));
    let failed = Err(anyhow::anyhow!("Could not update the program."));
    assert_eq!(s.model.advance(Some(failed)), Action::Wait);
    assert_eq!(s.model.step, Step::Failed);
    assert_eq!(s.model.advance(Some(Ok(()))), Action::Wait);
    assert_eq!(s.model.advance(None), Action::Wait);
    let (_, frame) = s.frame(vec![], false);
    frame.shown("Could not update the program.");
    frame.absent("Open Core Launcher");
    assert_eq!(s.model.exit(), Action::Close);
}

#[test]
fn setup_install_and_update_never_offer_data_removal() {
    for (mode, label) in [
        (Mode::Install, "Install"),
        (Mode::Update, "Update"),
        (Mode::Replace, "Replace"),
    ] {
        let mut s = Scene::new(mode, 1.);
        assert_eq!(s.model.advance(None), Action::Wait);
        if mode == Mode::Replace {
            let (_, start) = s.frame(vec![], false);
            assert!(
                start
                    .labels
                    .iter()
                    .any(|(t, _)| t.contains("Minecraft Core"))
            );
            assert!(start.labels.iter().any(|(t, _)| t.contains("worlds")));
            assert_eq!(s.click("Cancel"), Action::Cancel);
        }
        assert_eq!(s.click(label), Action::Apply(Choices::default()));
        assert_eq!(s.model.advance(Some(Ok(()))), Action::Wait);
        assert_eq!(s.click("Open Core Launcher"), Action::Launch);
    }
}

#[test]
fn destination_stays_readable_and_cannot_overrun_the_action_buttons() {
    let mut s = Scene::new(Mode::Install, 1.);
    let (_, frame) = s.frame(vec![], false);
    let path = frame.label(s.model.location.to_str().unwrap());
    assert!(path.height() < 25. && path.right() <= 476., "{path:?}");
    s.model.location = format!(
        r"D:\{}\Programs\Core Launcher",
        "A long folder name".repeat(14)
    )
    .into();
    let (_, frame) = s.frame(vec![], false);
    let (_, path) = frame
        .labels
        .iter()
        .find(|(t, _)| t.ends_with(r"Programs\Core Launcher"))
        .unwrap();
    assert!(path.height() < 25. && path.bottom() < 350.);
}

#[test]
fn review_includes_the_total_even_when_folders_need_scrolling() {
    let mut s = Scene::new(Mode::Remove, 1.);
    for n in 3..=10 {
        s.model.games.push((
            format!("Test game {n}"),
            format!(
                r"D:\Games\Clients\{}\Test game {n}",
                "long path ".repeat(12)
            )
            .into(),
        ));
    }
    s.click("Delete game folders");
    s.click("Review deletion");
    let (_, frame) = s.frame(vec![], false);
    assert!(
        frame
            .labels
            .iter()
            .any(|(t, r)| t.contains("10 game folders") && r.bottom() < 180.)
    );
    assert_eq!(s.click("Back"), Action::Wait);
    assert!(s.model.choices.games);
    assert_eq!(s.click("Delete game folders"), Action::Wait);
    assert_eq!(s.click("Uninstall"), Action::Apply(Choices::default()));
}

#[test]
fn only_hosts_removing_data_need_a_warning_about_new_invites() {
    for (keys, data) in [(false, true), (true, false), (true, true)] {
        let mut s = Scene::new(Mode::Remove, 1.);
        s.model.host_keys = keys;
        s.model.choices = Choices { data, games: true };
        s.model.step = Step::Review;
        let (_, frame) = s.frame(vec![], false);
        assert_eq!(
            frame
                .labels
                .iter()
                .any(|(t, _)| t.contains("server invites")),
            keys && data
        );
    }
}

#[test]
fn setup_screens_use_the_native_renderer() {
    let capture = std::env::var_os("MC_QA_UI_OUTPUT").is_some();
    let scale = std::env::var("MC_QA_SETUP_DPI")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1.);
    for (name, mode, step, data, games) in [
        ("install", Mode::Install, Step::Start, false, false),
        ("installing", Mode::Install, Step::Working, false, false),
        ("installed", Mode::Install, Step::Done, false, false),
        ("update", Mode::Update, Step::Start, false, false),
        ("updating", Mode::Update, Step::Working, false, false),
        ("auto-update", Mode::AutoUpdate, Step::Working, false, false),
        ("updated", Mode::Update, Step::Done, false, false),
        ("replace", Mode::Replace, Step::Start, false, false),
        ("replacing", Mode::Replace, Step::Working, false, false),
        ("replaced", Mode::Replace, Step::Done, false, false),
        ("uninstall", Mode::Remove, Step::Start, false, false),
        ("settings", Mode::Remove, Step::Start, true, false),
        ("games", Mode::Remove, Step::Start, false, true),
        ("both", Mode::Remove, Step::Start, true, true),
        ("review-settings", Mode::Remove, Step::Review, true, false),
        ("review-games", Mode::Remove, Step::Review, false, true),
        ("review-both", Mode::Remove, Step::Review, true, true),
        ("uninstalling", Mode::Remove, Step::Working, false, false),
        ("uninstalled", Mode::Remove, Step::Done, false, false),
        ("removed-settings", Mode::Remove, Step::Done, true, false),
        ("removed-games", Mode::Remove, Step::Done, false, true),
        ("removed-both", Mode::Remove, Step::Done, true, true),
        ("unverified", Mode::Remove, Step::Start, false, false),
        ("empty", Mode::Remove, Step::Start, false, false),
        ("busy", Mode::Remove, Step::Failed, false, false),
    ] {
        let mut s = Scene::new(mode, scale);
        s.model.step = step;
        s.model.choices = Choices { data, games };
        if name == "unverified" {
            s.model.games.clear();
        }
        if name == "empty" {
            s.model.games.clear();
            s.model.data = None;
            s.model.kept = 0;
        }
        if name == "busy" {
            s.model.problem = "Close Core Launcher from the system tray, then try again.".into();
        }
        s.frame(vec![], capture);
        let (_, frame) = s.frame(vec![], capture);
        assert!(frame.labels.iter().any(|(t, _)| t == "Core Launcher"));
        let show_notice = mode != Mode::Remove && step == Step::Start;
        assert_eq!(
            frame
                .labels
                .iter()
                .filter(|(t, _)| t == MINECRAFT_NOTICE)
                .count(),
            usize::from(show_notice),
            "{name}"
        );
        if show_notice {
            let notice = frame.label(MINECRAFT_NOTICE);
            assert!(
                notice.top() > frame.label("Cancel").bottom() && notice.bottom() < SIZE[1] - 6.
            );
            assert!(!frame.elided.iter().any(|s| s == MINECRAFT_NOTICE));
        }
        for (text, r) in &frame.labels {
            assert!(
                r.left() >= -1.
                    && r.right() <= SIZE[0] + 1.
                    && r.top() >= -1.
                    && r.bottom() <= SIZE[1] + 1.,
                "{name} {text:?} {r:?}"
            );
            assert!(!text.contains("zXord"));
            if text != MINECRAFT_NOTICE {
                for hidden in ["Microsoft", "Mojang", "Unofficial", "unofficial"] {
                    assert!(!text.contains(hidden));
                }
            }
        }
        if capture {
            frame.report(name).unwrap();
        }
    }
}
