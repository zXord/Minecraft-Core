use super::*;
use egui::{Stroke, pos2};

const FLOOR: Color32 = DARK;
const EDGE: Color32 = BORDER;
fn heading(ui: &mut Ui, title: &str, icon: Icon) {
    let r = row(ui, 38.);
    glyph(ui, r.left_center() + vec2(11., 0.), icon, 21., DIM);
    left(ui, r.left_center() + vec2(33., 0.), title, bold(19.), WHITE);
    row(ui, 6.);
}

fn option(ui: &mut Ui, title: &str, value: &mut bool) {
    let r = row(ui, 38.);
    check(ui, r, value, title, true, 16.);
}

fn about(ui: &mut Ui) {
    let logo = row(ui, 84.);
    style::icons::brand(ui, logo.center(), 72.);
    let title = row(ui, 34.);
    mid(ui, title.center(), "Core Launcher", bold(24.), WHITE);
    let version = row(ui, 26.);
    let mut label = format!("Version {}", env!("CARGO_PKG_VERSION"));
    if let Some(n) = ALPHA {
        label.push_str(&format!("  ·  Alpha {n}"));
    }
    mid(ui, version.center(), label, regular(16.), DIM);
    row(ui, 14.);
    let notice = row(ui, 24.);
    mid(ui, notice.center(), MINECRAFT_NOTICE, regular(14.), MUTED);
    row(ui, 12.);
    let link = egui::Rect::from_center_size(row(ui, 42.).center(), vec2(236., 40.));
    if ActionStyle::Quiet.button(
        ui,
        link,
        Some(Icon::Github),
        "zXord/Minecraft-Core",
        true,
        15.,
    ) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(
            "https://github.com/zXord/Minecraft-Core",
        ));
    }
}

fn field_style(enabled: bool) -> Entry {
    Entry {
        fill: MODAL,
        border: BORDER,
        px: 15.,
        padding: 10.,
        enabled,
        ..Default::default()
    }
}

impl Desktop {
    fn panel_settings(&mut self, ui: &mut Ui) -> Result<()> {
        let active = self.panel.is_some();
        if self.preferences.invalid_panel {
            let line = row(ui, 44.);
            left(
                ui,
                line.left_center(),
                "Could not read saved browser panel settings.",
                regular(13.6),
                WARN,
            );
            return Ok(());
        }
        let editable = !active && !self.busy();
        let has_servers = self
            .profile
            .data
            .instances
            .iter()
            .any(|i| i.kind == Kind::Server);
        if !has_servers && !active && !self.preferences.show_panel_setup {
            let info = row(ui, 66.);
            left(
                ui,
                info.left_center(),
                "Add a server to manage it in a browser.",
                regular(16.),
                DIM,
            );
            if ActionStyle::Secondary.button(
                ui,
                at(info.right() - 165., info.center().y - 21., 165., 42.),
                Some(Icon::Settings),
                "Configure",
                editable,
                16.,
            ) {
                self.preferences.show_panel_setup = true;
            }
            return Ok(());
        }
        let line = row(ui, 40.);
        let y = line.top() + 2.;
        let cfg = &mut self.preferences.panel;
        let visible = self.profile.data.instances.iter().any(|i| cfg.visible(i));
        let credentials = !cfg.username.trim().is_empty()
            && (!self.preferences.password.trim().is_empty()
                || cfg.password.starts_with("dpapi:1:"));
        left(
            ui,
            line.left_center() + vec2(4., 0.),
            if active {
                "Running"
            } else if !visible {
                "Select a server to share."
            } else if !credentials {
                "Enter a username and password."
            } else {
                "Stopped"
            },
            regular(14.),
            if active { GOOD } else { DULL },
        );
        if let Some(panel) = &self.panel {
            let url = format!("https://127.0.0.1:{}/", panel.address().port());
            let rect = at(line.left() + 78., y, 186., 26.);
            let response = hit(ui, rect, "Open in browser", true)
                .on_hover_text(format!("Certificate SHA-256: {}", panel.pin));
            left(
                ui,
                rect.left_center(),
                "Open in browser",
                medium(13.6),
                LIGHT,
            );
            if response.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            focus(ui, &response);
        }
        let toggle_panel = (if active {
            ActionStyle::Stop
        } else {
            ActionStyle::Primary
        })
        .button(
            ui,
            at(line.right() - 105., line.top(), 105., 40.),
            Some(if active {
                Icon::CircleStop
            } else {
                Icon::Power
            }),
            if active { "Stop" } else { "Start" },
            active || editable && visible && credentials,
            16.,
        );
        row(ui, 12.);
        let grid = row(ui, 66.);
        let x = grid.left();
        let y = grid.top();
        let user = (grid.width() - 119.) * 0.41;
        let sx = x + 119. + user;
        for (label, left_x) in [("Port", x), ("Username", x + 107.), ("Password", sx)] {
            left(ui, pos2(left_x, y + 9.), label, medium(15.), DIM);
        }
        let entry = field_style(editable);
        entry.number(ui, at(x, y + 26., 95., 40.), &mut cfg.port, 1..=65535);
        entry.text(
            ui,
            at(x + 107., y + 26., user, 40.),
            &mut cfg.username,
            "User",
        );
        let password = Entry {
            password: !self.preferences.show_password,
            ..entry
        };
        let hint = if cfg.password.starts_with("dpapi:1:") {
            "••••••••"
        } else {
            "Password"
        };
        let can_reveal = editable && !self.preferences.password.is_empty();
        let width = grid.right() - sx - if can_reveal { 72. } else { 0. };
        password.text(
            ui,
            at(sx, y + 26., width, 40.),
            &mut self.preferences.password,
            hint,
        );
        if can_reveal
            && ActionStyle::Secondary.button(
                ui,
                at(grid.right() - 65., y + 26., 65., 40.),
                None,
                if self.preferences.show_password {
                    "Hide"
                } else {
                    "Show"
                },
                true,
                15.,
            )
        {
            self.preferences.show_password = !self.preferences.show_password;
        }
        if self.preferences.password.is_empty() {
            self.preferences.show_password = false;
        }
        row(ui, 12.);
        let opts = row(ui, 32.);
        check(
            ui,
            at(opts.left(), opts.top(), 253., 28.),
            &mut cfg.auto_start,
            "Start with Core Launcher",
            editable && visible,
            15.,
        );
        let local = at(opts.right() - 182., opts.top(), 182., 28.);
        check(
            ui,
            local,
            &mut cfg.local_only,
            "This computer only",
            editable,
            15.,
        );
        row(ui, 8.);
        let heading = row(ui, 28.);
        left(
            ui,
            heading.left_center(),
            "Visible servers",
            bold(16.),
            WHITE,
        );
        row(ui, 5.);
        let servers = self
            .profile
            .data
            .instances
            .iter()
            .filter(|v| v.kind == Kind::Server)
            .collect::<Vec<_>>();
        if servers.is_empty() {
            let empty = row(ui, 38.);
            left(
                ui,
                empty.left_center(),
                "Add a server to start the web panel.",
                regular(13.6),
                DULL,
            );
        }
        let draw_servers = |ui: &mut Ui| {
            for (i, item) in servers.iter().enumerate() {
                if i > 0 {
                    row(ui, 8.);
                }
                let r = row(ui, 40.8);
                let mut included = cfg.visible(item);
                let toggle = hit_id(
                    ui,
                    ui.id().with(&item.id),
                    at(r.left() + 26., r.top(), r.width() - 26., 40.8),
                    &item.name,
                    editable,
                );
                let check = check(
                    ui,
                    at(r.left(), r.top(), 26., 40.8),
                    &mut included,
                    "",
                    editable,
                    15.,
                );
                if toggle.clicked() {
                    included = !included;
                }
                if toggle.clicked() || check.changed() {
                    cfg.instance_visibility.insert(item.id.clone(), included);
                }
                let rect = at(r.left() + 28., r.top(), r.width() - 28., 24.);
                truncate(ui, rect, &item.name, bold(16.), WHITE, Align::Min);
                let path = item.path.display().to_string();
                path_label(
                    ui,
                    at(rect.left(), rect.bottom(), rect.width(), 17.),
                    &path,
                    13.,
                    MUTED,
                );
                toggle.on_hover_text(path);
            }
        };
        if servers.len() <= 3 {
            let mut draw = draw_servers;
            draw(ui);
        } else {
            let r = row(ui, 154.);
            scroll_box(ui, r, "server-visibility", draw_servers);
        }
        if !cfg.local_only {
            row(ui, 16.);
            let r = row(ui, 31.);
            left(
                ui,
                r.left_center(),
                "Use network access only on a trusted network.",
                regular(15.),
                WARN,
            );
        }
        if toggle_panel {
            if active {
                self.stop_browser_panel()?;
            } else {
                self.start_browser_panel()?;
            }
        }
        Ok(())
    }
    fn display_settings(&mut self, ui: &mut Ui) {
        let line = row(ui, 48.);
        left(ui, line.left_center(), "Window size", medium(16.), WHITE);
        let options = [
            "Small  ·  1000 × 700",
            "Medium  ·  1200 × 800",
            "Large  ·  1400 × 900",
            "Custom size",
        ];
        let keys = ["small", "medium", "large", "custom"];
        let current = keys
            .iter()
            .position(|v| *v == self.settings.window_size)
            .unwrap_or(1);
        let picker = at(
            line.left() + 160.,
            line.top() + 2.,
            line.width() - 160.,
            44.,
        );
        if let Some(i) = select_box(ui, picker, options[current], &options, true, 16.) {
            self.settings.window_size = keys[i].into();
        }
        if self.settings.window_size == "custom" {
            row(ui, 10.);
            let section = row(ui, 79.);
            let w = (section.width() - 14.) * 0.5;
            for (i, (label, data, bounds)) in [
                (
                    "Width  ·  800–2560 px",
                    &mut self.settings.custom_width,
                    800..=2560,
                ),
                (
                    "Height  ·  600–1440 px",
                    &mut self.settings.custom_height,
                    600..=1440,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let x = section.left() + i as f32 * (w + 14.);
                left(ui, pos2(x, section.top() + 14.), label, medium(15.), DIM);
                field_style(true).number(ui, at(x, section.top() + 33., w, 42.), data, bounds);
            }
        }
        row(ui, 18.);
        let line = row(ui, 10.);
        rule(ui, line.left(), line.center().y, line.width(), BORDER);
        row(ui, 12.);
        heading(ui, "Startup and tray", Icon::Power);
        if self.updates.enabled {
            option(
                ui,
                "Start with Windows",
                &mut self.settings.start_on_startup,
            );
        }
        option(
            ui,
            "Minimize to system tray",
            &mut self.settings.minimize_to_tray,
        );
        if self.settings.minimize_to_tray {
            option(
                ui,
                "Start minimized to tray",
                &mut self.settings.start_minimized,
            );
        }
        if self.legacy_source.is_some() {
            let space = row(ui, 22.);
            rule(ui, space.left(), space.center().y, space.width(), BORDER);
            let line = row(ui, 40.);
            let dirty = self.settings_changed();
            if ActionStyle::Quiet.button(
                ui,
                at(line.left(), line.top(), 232., 40.),
                Some(Icon::FolderOpen),
                "Import from Minecraft Core",
                !self.busy() && !dirty,
                15.,
            ) {
                let result = self.choose_legacy_import(true);
                self.handle(result);
            }
            if dirty {
                left(
                    ui,
                    line.left_center() + vec2(248., 0.),
                    "Save or cancel changes first.",
                    regular(14.),
                    DIM,
                );
            }
        }
    }
    fn logging_settings(&mut self, ui: &mut Ui) {
        self.startup_banner(ui);
        heading(ui, "App log", Icon::Clipboard);
        let r = row(ui, 46.);
        left(
            ui,
            r.left_center(),
            "Search and export events  ·  Ctrl+L",
            regular(16.),
            DIM,
        );
        if pack_button(
            ui,
            at(r.right() - 154., r.top(), 154., 44.),
            "Open app log",
            false,
            true,
        ) {
            self.open_logger();
        }
        row(ui, 28.);
        heading(ui, "Download cache", Icon::HardDrive);
        let r = row(ui, 48.);
        let label = self
            .preferences
            .cache
            .map(human_bytes)
            .unwrap_or_else(|| "Saved downloads".to_string());
        left(ui, r.left_center(), label, regular(16.), DIM);
        let measured = self.preferences.cache.is_some_and(|n| n > 0);
        let x = r.right() - if measured { 324. } else { 172. };
        if ActionStyle::Secondary.button(
            ui,
            at(x, r.top(), 172., 42.),
            Some(Icon::RefreshCw),
            if self.preferences.cache.is_some() {
                "Check again"
            } else {
                "Check size"
            },
            !self.busy(),
            16.,
        ) {
            self.run(
                "Checking download cache",
                |hub, _| hub.web.cache_usage(),
                |app, size| {
                    app.preferences.cache = Some(size);
                    Ok(())
                },
            );
        }
        if let Some(size) = self.preferences.cache.filter(|n| *n > 0)
            && ActionStyle::Stop.button(
                ui,
                at(r.right() - 138., r.top(), 138., 42.),
                None,
                "Clear cache",
                !self.busy(),
                16.,
            )
        {
            self.confirm(
                crate::desktop::Confirmation::Destructive,
                "Clear download cache",
                format!("Remove {} of cached downloads?", human_bytes(size)),
                "Clear",
                |app| {
                    app.run(
                        "Clearing cache",
                        |hub, _| hub.web.clear_cache(),
                        |app, _| {
                            app.preferences.cache = Some(0);
                            app.notify("Cache cleared.");
                            Ok(())
                        },
                    );
                    Ok(())
                },
            );
        }
    }
    pub(in crate::desktop) fn sky_moment(&mut self, ctx: &Context) -> scene::sky::Moment {
        use scene::sky::{Mode, Moment};
        let preview = self.preferences.open && self.preferences.tab == SettingsTab::Appearance;
        if preview && let Some(start) = self.preferences.sky_preview {
            let ms = start.elapsed().as_millis();
            if ms < 24_000 {
                // A preview frame covers three simulated minutes. Hover
                // repaints in between can reuse the same landscape.
                scene::tick_after(ctx, 50 - (ms % 50) as u64);
                return Moment::at_second((ms / 50) as u32 * 180);
            }
        }
        self.preferences.sky_preview = None;
        #[cfg(test)]
        if let Some(moment) = self.fixture_time {
            return moment;
        }
        Mode::read(if self.preferences.open {
            &self.settings
        } else {
            self.settings()
        })
        .now(ctx)
    }

    pub(in crate::desktop) fn landscape(
        &self,
        ctx: &Context,
        scenic: bool,
    ) -> scene::motion::Frame {
        let settings = if self.preferences.open {
            &self.settings
        } else {
            self.settings()
        };
        let mut effects = scene::motion::Effects::read(settings);
        // Don't keep animating the entire blurred scene behind an opaque dialog.
        if self.preferences.open && self.preferences.tab != SettingsTab::Appearance {
            effects.motion = false;
        }
        scene::motion::Frame::current(ctx, effects, scenic)
    }

    fn appearance(&mut self, ui: &mut Ui) {
        use scene::sky::Mode;
        let selected = Mode::read(&self.settings);
        let top = row(ui, 43.);
        left(ui, top.left_center(), "Alpenglow", bold(23.), WHITE);
        let playing = self.preferences.sky_preview.is_some();
        if ActionStyle::Secondary.button(
            ui,
            at(top.right() - 166., top.top(), 166., top.height()),
            Some(if playing { Icon::Square } else { Icon::Play }),
            if playing {
                "End preview"
            } else {
                "Preview a day"
            },
            true,
            16.,
        ) {
            self.preferences.sky_preview = (!playing).then(Instant::now);
            ui.ctx().request_repaint();
        }
        let height = (ui.ctx().content_rect().height().min(670.) - 476.).clamp(80., 194.);
        row(ui, 12.);
        let picture = row(ui, height);
        scene::preview(ui, picture, self.landscape(ui.ctx(), true));
        let time = scene::current_moment(ui.ctx());
        if (playing || selected == Mode::Local)
            && let scene::sky::Moment::Second(seconds) = time
        {
            let m = seconds / 60;
            let clock = at(picture.left() + 13., picture.top() + 11., 82., 37.);
            surface(ui, clock, 10, Color32::from_black_alpha(160), Stroke::NONE);
            mid(
                ui,
                clock.center(),
                format!("{:02}:{:02}", m / 60, m % 60),
                bold(19.),
                WHITE,
            );
        }
        row(ui, 14.);
        let choices = row(ui, 46.);
        let w = (choices.width() - 24.) / 4.;
        for (i, mode) in Mode::ALL.into_iter().enumerate() {
            let r = at(
                choices.left() + i as f32 * (w + 8.),
                choices.top(),
                w,
                choices.height(),
            );
            let response = hit(ui, r, mode.label(), true);
            let active = mode == selected;
            surface(
                ui,
                r,
                11,
                tint(if active { BUTTON } else { PANEL }, &response),
                Stroke::new(1.5_f32, if active { CORAL } else { BORDER }),
            );
            mid(
                ui,
                r.center(),
                mode.label(),
                medium(16.),
                if active { WHITE } else { DIM },
            );
            focus(ui, &response);
            if response.clicked() {
                self.preferences.sky_preview = None;
                mode.save(&mut self.settings);
                ui.ctx().request_repaint();
            }
        }
        let mut effects = scene::motion::Effects::read(&self.settings);
        row(ui, 6.);
        let switches = row(ui, 36.);
        let part = switches.width() * 0.5;
        let animated = check(
            ui,
            at(switches.left(), switches.top(), part - 6., 36.),
            &mut effects.motion,
            "Landscape motion",
            true,
            16.,
        )
        .on_hover_text("Animate the water, smoke, trees and sky while the window is open.");
        let seasons = check(
            ui,
            at(switches.left() + part + 4., switches.top(), part - 4., 36.),
            &mut effects.seasonal,
            "Seasonal effects",
            true,
            16.,
        )
        .on_hover_text("Halloween in October and snow in December, following your calendar.");
        if animated.changed() || seasons.changed() {
            effects.save(&mut self.settings);
            ui.ctx().request_repaint();
        }
        if selected == Mode::Local {
            let hint = row(ui, 32.);
            left(
                ui,
                hint.left_center(),
                "Local time  ·  Sunrise 06:00  ·  Sunset 18:00",
                regular(15.),
                DIM,
            );
        }
    }

    fn application_settings(&mut self, ui: &mut Ui) {
        row(ui, 20.);
        match self.preferences.tab {
            SettingsTab::General => self.display_settings(ui),
            SettingsTab::Appearance => self.appearance(ui),
            SettingsTab::Updates => self.app_updates(ui),
            SettingsTab::Panel => {
                heading(ui, "Web control panel · Beta", Icon::Globe);
                let result = self.panel_settings(ui);
                self.handle(result);
            }
            SettingsTab::Diagnostics => self.logging_settings(ui),
            SettingsTab::About => about(ui),
        }
        row(ui, 16.);
    }
    pub(in crate::desktop) fn preferences_ui(&mut self, ctx: &Context) {
        if self.preferences.open {
            let height = (ctx.content_rect().height() - 40.).min(630.);
            let (dismiss, (cancel, save)) = overlay(
                ctx,
                "application-settings",
                vec2(672., height),
                179,
                |ui, r| {
                    surface(ui, r, 17, FLOOR, Stroke::new(1_f32, EDGE));
                    let x = r.left() + 25.;
                    let y = r.top();
                    glyph(ui, pos2(x + 12., y + 36.), Icon::Settings, 24., DIM);
                    left(ui, pos2(x + 40., y + 36.), "App settings", bold(24.), WHITE);
                    let area = at(r.right() - 211., y + 17., 140., 38.);
                    let report = hit(ui, area, "Report a bug", true)
                        .on_hover_text("GitHub reports are public. Leave out private logs, invites and sign-in details.");
                    if report.hovered() {
                        surface(ui, area, 8, BUTTON, Stroke::NONE);
                    }
                    let tint = if report.hovered() { WHITE } else { LIGHT };
                    glyph(
                        ui,
                        area.left_center() + vec2(18., 0.),
                        Icon::Github,
                        18.,
                        tint,
                    );
                    left(
                        ui,
                        area.left_center() + vec2(36., 0.),
                        "Report a bug",
                        medium(15.),
                        tint,
                    );
                    focus(ui, &report);
                    if report.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(BUG_REPORT_URL));
                    }
                    let close = hit_id(
                        ui,
                        egui::Id::new("close-settings"),
                        at(r.right() - 61., y + 17., 38., 38.),
                        "Close",
                        true,
                    );
                    if close.hovered() {
                        surface(ui, close.rect, 8, BUTTON, Stroke::NONE);
                    }
                    glyph(ui, close.rect.center(), Icon::X, 23., DIM);
                    focus(ui, &close);
                    let close = close.clicked();
                    self.preferences.tab = child(
                        ui,
                        at(x, y + 65., r.width() - 50., 52.),
                        "settings-tabs",
                        |ui| {
                            SettingsTab::ALL[fitted_tabs(
                                ui,
                                &SettingsTab::ALL.map(SettingsTab::label),
                                self.preferences.tab as usize,
                            )]
                        },
                    );
                    let body = at(r.left() + 1., y + 118., r.width() - 2., r.height() - 196.);
                    scroll_box(ui, body, ("preference-body", self.preferences.tab), |ui| {
                        section(ui, 620., 24., |ui| self.application_settings(ui));
                    });
                    rule(ui, r.left() + 1., r.bottom() - 78., r.width() - 2., EDGE);
                    let y = r.bottom() - 61.;
                    if let Some((msg, failed, when)) = &self.notice
                        && when.elapsed() < std::time::Duration::from_secs(7)
                    {
                        let rect = at(x, y, r.width() - 307., 42.);
                        truncate(
                            ui,
                            rect,
                            msg,
                            regular(15.),
                            if failed.is_some() { ERROR } else { GOOD },
                            Align::Min,
                        );
                        ui.interact(
                            rect,
                            ui.id().with("settings-feedback"),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(msg);
                    }
                    let dirty = self.settings_changed();
                    let cancel = dirty
                        && ActionStyle::Secondary.button(
                            ui,
                            at(r.right() - 269., y, 108., 42.),
                            None,
                            "Cancel",
                            true,
                            16.,
                        );
                    let finish = ActionStyle::Primary.button(
                        ui,
                        at(r.right() - 149., y, 124., 42.),
                        dirty.then_some(Icon::Check),
                        if dirty { "Save" } else { "Done" },
                        !dirty || !self.busy(),
                        16.,
                    );
                    let save = finish && dirty;
                    let cancel = cancel || (finish && !dirty);
                    (cancel || close, save)
                },
            );
            // The app log has its own window. Only a confirmation in this
            // viewport can take dismissal away from Settings.
            if self.confirm.is_none() && (dismiss || cancel) {
                self.preferences.open = false;
            }
            if save {
                let outcome = self.save_settings();
                self.handle(outcome);
            }
            if !self.preferences.open {
                self.preferences.password.clear();
            }
        }
    }

    pub(in crate::desktop) fn open_logger(&mut self) {
        self.preferences
            .logger
            .get_or_insert_with(|| logger::Window::new(self.logs.settings()));
        self.logger_focus = true;
    }
    pub(in crate::desktop) fn open_log_entry(&mut self, id: u64) {
        self.open_logger();
        if let Some(logger) = &mut self.preferences.logger {
            logger.reveal(&self.logs, id);
        }
    }
    pub(in crate::desktop) fn refresh_logger(&self) {
        if let Some(logger) = &self.preferences.logger {
            logger.refresh();
        }
    }
    pub(in crate::desktop) fn show_logger(&mut self, ctx: &Context) {
        if let Some(mut logger) = self.preferences.logger.take()
            && logger.show(ctx, self)
        {
            self.preferences.logger = Some(logger);
        }
    }
    pub(in crate::desktop) fn logger_open(&self) -> bool {
        self.preferences.logger.is_some()
    }
    pub(in crate::desktop) fn close_logger(&mut self) {
        self.preferences.logger = None;
    }
}
