//! Shared Windows setup and removal views. File operations stay outside the renderer.
use super::*;
use crate::profile::removal::Choices;
#[cfg(any(all(windows, feature = "distribution"), test))]
pub(in crate::desktop) mod handoff;
#[cfg(all(windows, feature = "distribution"))]
pub(in crate::desktop) mod original;
use egui::{Pos2, Rect, pos2};
use std::path::PathBuf;

pub(super) const SIZE: [f32; 2] = [820., 510.];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Install,
    Replace,
    Update,
    AutoUpdate,
    Remove,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Step {
    #[default]
    Start,
    Review,
    Working,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Action {
    #[default]
    Wait,
    Cancel,
    Apply(Choices),
    Launch,
    Close,
}

pub(super) struct Wizard {
    pub mode: Mode,
    pub location: PathBuf,
    pub data: Option<PathBuf>,
    pub games: Vec<(String, PathBuf)>,
    pub kept: usize,
    pub host_keys: bool,
    pub choices: Choices,
    pub step: Step,
    pub problem: String,
}

impl Wizard {
    pub fn new(mode: Mode, location: PathBuf) -> Self {
        Self {
            mode,
            location,
            data: None,
            games: Vec::new(),
            kept: 0,
            host_keys: false,
            choices: Choices::default(),
            step: Step::Start,
            problem: String::new(),
        }
    }

    // The native driver advances once on startup and once on completion,
    // independent of redraws. Only an approved update skips both prompts.
    pub fn advance(&mut self, completed: Option<Result<()>>) -> Action {
        match (self.step, completed) {
            (Step::Start, None) if self.mode == Mode::AutoUpdate => self.begin(),
            (Step::Working, Some(Ok(()))) => {
                self.step = Step::Done;
                if self.mode == Mode::AutoUpdate {
                    Action::Launch
                } else {
                    Action::Wait
                }
            }
            (Step::Working, Some(Err(error))) => {
                self.problem = format!("{error:#}");
                self.step = Step::Failed;
                Action::Wait
            }
            _ => Action::Wait,
        }
    }

    pub fn exit(&mut self) -> Action {
        match self.step {
            Step::Working => Action::Wait,
            Step::Done | Step::Failed => Action::Close,
            _ => Action::Cancel,
        }
    }

    pub fn draw(&mut self, ctx: &Context) -> Action {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if self.step == Step::Review {
                self.step = Step::Start;
            } else {
                return self.exit();
            }
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                scene::background(
                    ui,
                    scene::sky::Moment::Still,
                    scene::motion::Frame::default(),
                );
                shade(ui);
                if self.header(ui) {
                    return self.exit();
                }
                ui.push_id(format!("{:?}", self.step), |ui| match self.step {
                    Step::Start if self.mode == Mode::Remove => self.uninstall(ui),
                    Step::Start => self.install(ui),
                    Step::Review => self.review(ui),
                    Step::Working => self.working(ui),
                    Step::Done => self.done(ui),
                    Step::Failed => self.failed(ui),
                })
                .inner
            })
            .inner
    }

    fn header(&self, ui: &mut Ui) -> bool {
        let right = ui.ctx().content_rect().right();
        let drag = ui.interact(
            at(0., 0., right - 108., 70.),
            egui::Id::new("move-setup"),
            egui::Sense::drag(),
        );
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        style::icons::brand(ui, pos2(X + 13., 39.), 32.);
        let name = left(ui, pos2(X + 36., 38.), "Core Launcher", bold(21.), WHITE);
        left(
            ui,
            name.right_center() + vec2(13., 2.),
            format!("v{}", env!("CARGO_PKG_VERSION")),
            regular(14.),
            DIM,
        );
        if scene::icon_control(
            ui,
            at(right - 95., 18., 34., 34.),
            Icon::Minus,
            "Minimize",
            true,
        )
        .clicked()
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        scene::icon_control(
            ui,
            at(right - 55., 18., 34., 34.),
            Icon::X,
            "Close",
            self.step != Step::Working,
        )
        .clicked()
    }

    fn install(&mut self, ui: &mut Ui) -> Action {
        let (title, detail, label, icon) = match self.mode {
            Mode::Install => (
                "Ready to install",
                "Install for your Windows account.",
                "Install",
                Icon::Download,
            ),
            Mode::Update | Mode::AutoUpdate => (
                "Ready to update",
                "Your settings and game folders will stay in place.",
                "Update",
                Icon::RefreshCw,
            ),
            Mode::Replace => (
                "Replace Minecraft Core",
                "Your worlds and game folders will stay in place.",
                "Replace",
                Icon::RefreshCw,
            ),
            Mode::Remove => unreachable!(),
        };
        heading(
            ui,
            164.,
            title,
            if self.mode == Mode::Replace { 36. } else { 43. },
        );
        left(ui, pos2(X, 212.), detail, regular(17.), DIM);
        let card = at(X, 262., 443., 78.);
        scene::glass(ui, card, 15);
        glyph(
            ui,
            pos2(X + 31., card.top() + 26.),
            Icon::FolderOpen,
            20.,
            CORAL,
        );
        left(
            ui,
            pos2(X + 50., card.top() + 25.),
            "App location",
            medium(16.),
            WHITE,
        );
        let path = self.location.to_string_lossy();
        let line = at(X + 21., card.top() + 41., card.width() - 42., 21.);
        path_label(ui, line, &path, 14.5, DIM);
        if width(ui, &path, regular(14.5)) > line.width() {
            ui.interact(card, ui.id().with("full-path"), egui::Sense::hover())
                .on_hover_text(path.as_ref());
        }
        let notice = at(X, 479., width(ui, MINECRAFT_NOTICE, regular(12.)), 20.);
        scene::shade_text(ui, notice);
        left(
            ui,
            notice.left_center(),
            MINECRAFT_NOTICE,
            regular(12.),
            MUTED,
        );
        if ActionStyle::Primary.button(ui, at(X, FOOT, 171., 48.), Some(icon), label, true, 18.) {
            return self.begin();
        }
        cancel(ui, X + 185.)
    }

    fn begin(&mut self) -> Action {
        self.step = Step::Working;
        Action::Apply(self.choices)
    }

    fn uninstall(&mut self, ui: &mut Ui) -> Action {
        let count = self.games.len();
        let data = self.data.is_some();
        let any = data || count > 0;
        heading(
            ui,
            if any { 114. } else { 179. },
            "Uninstall Core Launcher?",
            34.,
        );
        if any {
            left(
                ui,
                pos2(X, 156.),
                "Choose anything else you want to remove.",
                regular(16.),
                DIM,
            );
            let top = 187.;
            let h = if count > 0 && data { 151. } else { 78. };
            let card = at(X, top, 444., h);
            scene::glass(ui, card, 16);
            if data {
                choice(
                    ui,
                    at(X + 4., top + 3., 436., 71.),
                    &mut self.choices.data,
                    "Delete launcher data",
                    "Settings, saved sign-ins, profile list and cache",
                    false,
                );
            }
            if data && count > 0 {
                rule(ui, X + 22., top + 75., 400., Color32::from_white_alpha(55));
            }
            if count > 0 {
                let y = card.bottom() - 74.;
                choice(
                    ui,
                    at(X + 4., y, 436., 71.),
                    &mut self.choices.games,
                    "Delete game folders",
                    "Includes worlds, saves, mods and backups",
                    true,
                );
                end(
                    ui,
                    pos2(card.right() - 19., y + 23.),
                    format!("{count} folder{}", if count == 1 { "" } else { "s" }),
                    regular(14.),
                    MUTED,
                );
            }
            let note = if self.kept > 0 {
                "Imported and unverified folders will stay on this PC."
            } else if self.choices.data && !self.choices.games {
                "Your games stay on disk. Reopen their folders after reinstalling."
            } else if self.choices.games {
                "You can check every folder before deleting it."
            } else if count == 0 {
                "Leave this option off to keep your data."
            } else {
                "Leave both options off to keep your files."
            };
            paragraph(
                ui,
                at(X, card.bottom() + 15., 440., 45.),
                note,
                regular(14.5),
                DIM,
                19.,
                false,
            );
        } else {
            let note = if !self.problem.is_empty() {
                "Your data could not be verified and will be kept."
            } else if self.kept > 0 {
                "Your game folders will stay on this PC."
            } else {
                "Only the app and its shortcut will be removed."
            };
            left(ui, pos2(X, 224.), note, regular(16.), DIM);
        }
        let deleting = self.choices != Choices::default();
        let label = if deleting {
            "Review deletion"
        } else {
            "Uninstall"
        };
        if ActionStyle::Secondary.button(
            ui,
            at(X, FOOT, 189., 48.),
            Some(Icon::Trash2),
            label,
            true,
            17.,
        ) {
            if !deleting {
                return self.begin();
            }
            self.step = Step::Review;
        }
        cancel(ui, X + 202.)
    }

    fn review(&mut self, ui: &mut Ui) -> Action {
        heading(
            ui,
            111.,
            if self.choices.games {
                "Delete these files?"
            } else {
                "Delete launcher data?"
            },
            35.,
        );
        glyph(ui, pos2(X + 11., 158.), Icon::TriangleAlert, 22., WARN);
        let warning = match (self.choices.games, self.games.len()) {
            (true, 1) => "All worlds and saves in this folder will be lost.".to_owned(),
            (true, n) => format!("You’ll lose all worlds and saves in {n} game folders."),
            (false, _) => "You’ll lose your local settings and saved sign-ins.".to_owned(),
        };
        left(ui, pos2(X + 32., 157.), warning, medium(16.), WARN);
        let card = at(X, 186., 492., 173.);
        scene::glass(ui, card, 16);
        scroll_box(ui, card.shrink2(vec2(15., 10.)), "deletion-review", |ui| {
            let mut section = |name: &str, path: &Path| {
                let w = ui.available_width() - 10.;
                let x = ui.cursor().min.x + 4.;
                let y = ui.cursor().min.y + 2.;
                let title = paragraph(ui, at(x, y, w, 22.), name, medium(15.), WHITE, 20., false);
                let detail = paragraph(
                    ui,
                    at(x, y + title, w, 22.),
                    &path.to_string_lossy(),
                    regular(13.5),
                    DIM,
                    17.,
                    false,
                );
                row(ui, title + detail + 11.);
            };
            if self.choices.data
                && let Some(folder) = &self.data
            {
                let label = if self.host_keys {
                    "Launcher data · Old server invites will stop working"
                } else {
                    "Launcher data"
                };
                section(label, folder);
            }
            if self.choices.games {
                for (name, path) in &self.games {
                    section(name, path);
                }
            }
        });
        left(
            ui,
            pos2(X, 384.),
            if self.choices.games {
                "Back up important worlds first. This can’t be undone."
            } else {
                "Game folders stay on disk. You can reopen them later."
            },
            regular(15.),
            DIM,
        );
        // Keep the destructive action away from the previous button's click
        // target. A double click on Review must never approve deletion.
        if ActionStyle::Secondary.button(
            ui,
            at(X, FOOT, 130., 48.),
            Some(Icon::ArrowLeft),
            "Back",
            true,
            17.,
        ) {
            self.step = Step::Start;
        } else if ActionStyle::Stop.button(
            ui,
            at(X + 258., FOOT, 234., 48.),
            Some(Icon::Trash2),
            "Delete permanently",
            true,
            17.,
        ) {
            return self.begin();
        }
        Action::Wait
    }

    fn working(&self, ui: &mut Ui) -> Action {
        let label = match self.mode {
            Mode::Install => "Installing…",
            Mode::Replace => "Replacing Minecraft Core…",
            Mode::Update | Mode::AutoUpdate => "Updating…",
            Mode::Remove => "Uninstalling…",
        };
        heading(
            ui,
            212.,
            label,
            if self.mode == Mode::Replace { 32. } else { 40. },
        );
        let track = at(X, 270., 340., 6.);
        let t = ui.input(|i| i.time) as f32;
        ui.painter().rect_filled(track, 3, BORDER);
        let bar = at(X + (1. + (t * 3.5).sin()) * 124., 270., 92., 6.);
        ui.painter().rect_filled(bar, 3, CORAL);
        if self.mode == Mode::AutoUpdate {
            left(
                ui,
                pos2(X, 306.),
                "Core Launcher will reopen automatically.",
                regular(17.),
                DIM,
            );
        }
        ui.ctx().request_repaint_after(Duration::from_millis(30));
        Action::Wait
    }

    fn done(&self, ui: &mut Ui) -> Action {
        let remove = self.mode == Mode::Remove;
        glyph(ui, pos2(X + 18., 141.), Icon::CircleCheck, 38., GOOD);
        heading(
            ui,
            201.,
            if remove {
                "Uninstalled"
            } else {
                "You’re all set"
            },
            43.,
        );
        let detail = match (self.mode, self.choices.data, self.choices.games) {
            (Mode::Install, _, _) => "Open Core Launcher now or find it in the Start menu.",
            (Mode::Replace, _, _) => {
                "Minecraft Core was replaced. Sign in again and reopen your game folders."
            }
            (Mode::Update | Mode::AutoUpdate, _, _) => "Core Launcher is up to date.",
            (Mode::Remove, true, true) => {
                "Core Launcher, its data and the selected folders were removed."
            }
            (Mode::Remove, true, false) => {
                "Launcher data was deleted. Your game folders are still on this PC."
            }
            (Mode::Remove, false, true) => {
                "The selected game folders were deleted. Your settings were kept."
            }
            (Mode::Remove, false, false) => "Your settings and game folders were kept.",
        };
        paragraph(
            ui,
            at(X, 239., 370., 89.),
            detail,
            regular(18.),
            DIM,
            25.,
            false,
        );
        if !remove {
            if ActionStyle::Primary.button(
                ui,
                at(X, FOOT, 237., 48.),
                Some(Icon::Play),
                "Open Core Launcher",
                true,
                17.,
            ) {
                return Action::Launch;
            }
            if ActionStyle::Quiet.button(
                ui,
                at(X + 250., FOOT, 100., 48.),
                None,
                "Close",
                true,
                16.,
            ) {
                return Action::Close;
            }
        } else if ActionStyle::Primary.button(ui, at(X, FOOT, 140., 48.), None, "Close", true, 17.)
        {
            return Action::Close;
        }
        Action::Wait
    }

    fn failed(&self, ui: &mut Ui) -> Action {
        glyph(ui, pos2(X + 18., 111.), Icon::TriangleAlert, 35., WARN);
        heading(ui, 163., "Setup couldn’t finish", 35.);
        scroll_box(ui, at(X, 207., 416., 180.), "setup-problem", |ui| {
            ui.label(
                egui::RichText::new(&self.problem)
                    .font(regular(16.))
                    .color(DIM),
            );
        });
        if ActionStyle::Secondary.button(ui, at(X, FOOT, 135., 48.), None, "Close", true, 17.) {
            return Action::Close;
        }
        Action::Wait
    }
}

const X: f32 = 39.;
const FOOT: f32 = 420.;

fn heading(ui: &Ui, y: f32, label: &str, size: f32) {
    left(ui, pos2(X, y), label, scene::display(size), WHITE);
}

fn cancel(ui: &mut Ui, x: f32) -> Action {
    if ActionStyle::Quiet.button(ui, at(x, FOOT, 103., 48.), None, "Cancel", true, 16.) {
        Action::Cancel
    } else {
        Action::Wait
    }
}

fn choice(ui: &mut Ui, r: Rect, value: &mut bool, title: &str, help: &str, risk: bool) {
    let mut response = hit(ui, r, title, true);
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            true,
            *value,
            format!("{title}. {help}"),
        )
    });
    if response.hovered() {
        ui.painter()
            .rect_filled(r, 12, Color32::from_white_alpha(12));
    }
    let square = at(r.left() + 16., r.top() + 14., 20., 20.);
    check_mark(ui, square, *value, true, response.hovered());
    left(ui, r.min + vec2(50., 23.), title, medium(17.), WHITE);
    let mut p = r.min + vec2(50., 48.);
    if risk {
        glyph(ui, p + vec2(8., 1.), Icon::TriangleAlert, 16., WARN);
        p.x += 22.;
    }
    left(ui, p, help, regular(14.), if risk { WARN } else { DIM });
    focus(ui, &response);
}

// A small alpha texture keeps the artwork visible behind the copy at any DPI.
fn shade(ui: &Ui) {
    let key = egui::Id::new("setup-dusk");
    let texture = ui
        .ctx()
        .data_mut(|d| d.get_temp::<egui::TextureHandle>(key));
    let texture = texture.unwrap_or_else(|| {
        let mut pixels = Vec::with_capacity(512);
        for _ in 0..2 {
            for x in 0..256 {
                let f = ((x as f32 / 255. - 0.26) / 0.52).clamp(0., 1.);
                let opacity = 0.93 - 0.93 * f * f * (3. - 2. * f);
                pixels.push(Color32::from_rgba_unmultiplied(
                    4,
                    17,
                    33,
                    (opacity * 255.) as u8,
                ));
            }
        }
        let image = egui::ColorImage::new([256, 2], pixels);
        let handle = ui
            .ctx()
            .load_texture("Setup dusk", image, egui::TextureOptions::LINEAR);
        ui.ctx().data_mut(|d| d.insert_temp(key, handle.clone()));
        handle
    });
    ui.painter().image(
        texture.id(),
        ui.ctx().content_rect(),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        WHITE,
    );
}
