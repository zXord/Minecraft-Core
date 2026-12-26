use super::*;
use crate::process::{ServerIssue, Snapshot};
use egui::{Rect, Stroke, pos2};

// Keep the server controls in reach at small window sizes. The full
// explanation also stays in the console and the launcher's activity log.
fn failure_line(ui: &Ui, r: Rect, text: &str, font: egui::FontId, color: egui::Color32) {
    let mut job = egui::text::LayoutJob::simple(text.into(), font, color, r.width().max(1.));
    job.sections[0].format.line_height = Some(r.height() / 2.);
    job.wrap.max_rows = 2;
    let galley = ui.painter().layout_job(job);
    if galley.elided {
        ui.interact(r, ui.id().with(text), egui::Sense::hover())
            .on_hover_text(text);
    }
    ui.painter().galley(r.min, galley, color);
}

impl Desktop {
    fn server_notice_card(
        &mut self,
        ui: &mut Ui,
        panel: Rect,
        notice: &available::Notice,
        s: f32,
        enabled: bool,
        compact: bool,
    ) -> Result<()> {
        let x = panel.left() + 22. * s;
        let right = panel.right() - 22. * s;
        let y = panel.top() + 30. * s;
        let heading = left(
            ui,
            pos2(x, y),
            "Updates available",
            bold(if compact { 19. * s } else { 22. * s }),
            WHITE,
        );
        let close = at(
            panel.right() - 52. * s,
            panel.top() + 8. * s,
            45. * s,
            45. * s,
        );
        if scene::icon_control(ui, close, Icon::X, "Hide these updates", enabled).clicked()
            && enabled
        {
            self.hide_versions(Some(notice.stamp.clone()))?;
        }
        for (index, (what, change)) in notice.rows.iter().enumerate() {
            let y = panel.top()
                + if compact {
                    64. + 32. * index as f32
                } else {
                    80. + 40. * index as f32
                } * s;
            let label = medium(18. * s);
            left(ui, pos2(x, y), what, label.clone(), DIM);
            let start = x + width(ui, what, label) + 10. * s;
            let bounds = at(start, y - 19. * s, (right - start).max(1.), 38. * s);
            let font = medium(19. * s);
            truncate(ui, bounds, change, font, WHITE, Align::Max);
            ui.interact(
                bounds,
                ui.id().with(("version-pair", index)),
                egui::Sense::hover(),
            )
            .on_hover_text(change);
        }
        let review = if compact {
            let w = (227. * s).min(close.left() - heading.right() - 22. * s);
            at(close.left() - 8. * s - w, y - 21.5 * s, w, 43. * s)
        } else {
            at(x, panel.bottom() - 55. * s, right - x, 43. * s)
        };
        if ActionStyle::Secondary.button(
            ui,
            review,
            (!compact).then_some(Icon::ArrowRight),
            if self.server.managed {
                "View modpack update"
            } else {
                "Review versions"
            },
            enabled,
            if compact { 16. * s } else { 17. * s },
        ) {
            if self.server.managed {
                self.go(Page::Modpack);
                self.pack.open_notifications = true;
            } else {
                self.go(Page::Settings);
                self.profile_tab = ProfileTab::Versions;
            }
        }
        Ok(())
    }

    fn show_host_tools(&mut self, tab: usize) {
        self.host_tools = true;
        self.server.tools_tab = tab;
        self.epoch = self.epoch.wrapping_add(1);
        if tab == 1 {
            self.load_invite_pack();
        }
    }

    fn host_home(
        &mut self,
        ui: &mut Ui,
        process: Option<&Process>,
        snap: &Snapshot,
        hosting: bool,
    ) -> Result<()> {
        let s = scene::scale(ui);
        let running = snap.state == State::Running;
        let active = snap.state.active();
        let needs_eula = !self.server.accepted && !active;
        let max = self
            .server
            .props
            .get("max-players")
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or(20);
        let failure = snap
            .server_failure
            .as_deref()
            .filter(|_| snap.state == State::Failed && !snap.shutdown_failed);
        let status = match snap.state {
            _ if snap.shutdown_failed => "Recent changes may not have saved".into(),
            State::Running => format!("{} / {max} players", snap.players.len()),
            State::Stopped => format!("Minecraft  ·  Port {}", self.server.config.port),
            State::Failed => failure
                .map_or("Server stopped unexpectedly", |f| f.title())
                .into(),
            _ => snap.state.label().into(),
        };
        let notice = self.version_notice();
        let world = &self.selected()?.name;
        let extra = if needs_eula { 43. } else { 0. };
        let details_height = if failure.is_some() { 118. * s } else { 0. };
        let config = &self.server.config;
        let version = self.server.pack_label.clone().unwrap_or_else(|| {
            let loader = loader_title(config.loader_name());
            let version = config.version.as_deref().unwrap_or("");
            format!("{loader} {version}").trim().to_owned()
        });
        let (readout, ok) = match snap.state {
            State::Running => ("Online", true),
            State::Failed if failure.is_some() => ("Failed", false),
            State::Failed => ("Check log", false),
            _ if active => (snap.state.label(), false),
            _ if needs_eula => ("EULA", false),
            _ => ("Offline", false),
        };
        let u = s.max(0.78);
        let side = ui.available_width() - scene::world_width(ui, &version) - 120. * s;
        let inline = side < 360. * u + 18. * s;
        let compact_notice = inline && ui.ctx().content_rect().height() < 660.;
        let notice_height = notice.as_ref().map_or(0., |n| {
            let (base, line) = if compact_notice {
                (55., 32.)
            } else {
                (127., 40.)
            };
            (base + line * n.rows.len() as f32) * u
        });
        let inset = if inline { notice_height } else { 0. };
        let mut pane = scene::world(
            ui,
            world,
            &status,
            Some(running),
            extra + details_height + 64. * s + inset,
            scene::WorldInfo {
                icon: Icon::Server,
                title_help: None,
                version: &version,
                state: readout,
                good: ok,
            },
        );
        let enabled = !self.busy();
        if let Some(notice) = notice {
            let panel = if inline {
                pane.max.y -= inset;
                let r = at(pane.left(), pane.bottom(), pane.width(), inset);
                rule(
                    ui,
                    r.left() + 32. * s,
                    r.top(),
                    r.width() - 64. * s,
                    Color32::from_white_alpha(56),
                );
                r
            } else {
                let width = (398. * u).min(side - 18. * s);
                let r = at(
                    ui.clip_rect().right() - 60. * s - width,
                    pane.top(),
                    width,
                    notice_height,
                );
                scene::glass(ui, r, (25. * u) as u8);
                r
            };
            self.server_notice_card(ui, panel, &notice, u, enabled, compact_notice)?;
        }
        let mut zone = pane;
        if needs_eula {
            child(
                ui,
                at(
                    pane.left() + 32. * s,
                    pane.top() + 105. * s,
                    pane.width() - 64. * s,
                    36.,
                ),
                "accept-eula",
                |ui| setup::eula(ui, &mut self.server.accept),
            );
            zone.min.y += extra;
        }
        if let Some(failure) = failure {
            let rect = at(
                zone.left() + 32. * s,
                zone.top() + 108. * s,
                zone.width() - 64. * s,
                56. * s,
            );
            failure_line(ui, rect, &failure.reason, bold((22. * s).max(14.)), WHITE);
            failure_line(
                ui,
                rect.translate(vec2(0., 60. * s)),
                failure.hint,
                medium((21. * s).max(13.)),
                DIM,
            );
            zone.min.y += details_height;
        }
        let power = if active {
            (
                Icon::CircleStop,
                if snap.state == State::Stopping {
                    "Stopping…"
                } else {
                    "Stop server"
                },
                enabled && snap.state != State::Stopping,
            )
        } else {
            (
                Icon::Power,
                if failure.is_some() {
                    "Try again"
                } else {
                    "Start server"
                },
                enabled && (!needs_eula || self.server.accept),
            )
        };
        let (toggle, details) = scene::world_actions(
            ui,
            zone,
            power,
            Some((Icon::SlidersHorizontal, "Server controls", enabled)),
        );
        let bar = at(
            pane.left() + 26. * s,
            pane.bottom() - 78. * s,
            pane.width() - 52. * s,
            62. * s,
        );
        let issue = failure.map(|f| f.issue);
        let update = if issue == Some(ServerIssue::Mixin) {
            self.newer_loader()
        } else {
            None
        };
        let shortcut = match issue {
            Some(ServerIssue::Mixin) if update.is_some() => (Icon::History, "Review loader"),
            Some(ServerIssue::Mixin | ServerIssue::Java) => (Icon::History, "Check versions"),
            Some(ServerIssue::Mods) => (Icon::Blocks, "Review mods"),
            _ if hosting => (Icon::Link, "Manage invites"),
            _ => (Icon::Link, "Invite players"),
        };
        for (i, (mark, caption)) in [
            (
                Icon::Terminal,
                if snap.shutdown_failed || snap.state == State::Failed {
                    "View log"
                } else {
                    "Console"
                },
            ),
            shortcut,
        ]
        .into_iter()
        .enumerate()
        {
            let b = at(
                bar.left() + i as f32 * bar.width() * 0.5,
                bar.top(),
                bar.width() * 0.5,
                bar.height(),
            );
            let r = hit(ui, b, caption, enabled);
            let color = if r.hovered() && enabled { CORAL } else { DIM };
            let font = medium((21. * s).max(14.));
            let p = b.center() - vec2(width(ui, caption, font.clone()) * 0.5 + 17. * s, 0.);
            glyph(ui, p, mark, 25. * s, color);
            left(ui, p + vec2(25. * s, 0.), caption, font, color);
            focus(ui, &r);
            if enabled && r.clicked() {
                match (i, issue) {
                    (0, _) => self.show_host_tools(2),
                    (_, Some(ServerIssue::Mixin | ServerIssue::Java)) => {
                        self.go(Page::Settings);
                        self.profile_tab = ProfileTab::Versions;
                        if let Some(ref build) = update
                            && self.newer_loader().as_ref() == Some(build)
                            && self.server.config.version.as_deref() == Some(&self.setup.mc)
                            && self.setup.loader == self.server.config.loader_name()
                        {
                            self.setup.version = build.clone();
                        }
                    }
                    (_, Some(ServerIssue::Mods)) => {
                        self.open_installed(crate::mods::Location::Mods)
                    }
                    _ => self.show_host_tools(1),
                }
            }
        }
        if details {
            self.show_host_tools(0);
        }
        if toggle {
            if active {
                if let Some(p) = process {
                    p.stop()?;
                }
            } else {
                self.start_game_host()?;
            }
        }
        Ok(())
    }

    fn start_game_host(&mut self) -> Result<()> {
        ensure!(
            self.server.accepted || self.server.accept,
            "Review the Minecraft EULA first."
        );
        if self.server.dashboard_dirty {
            self.persist_dashboard()?;
            self.server.invite = None;
        }
        let id = self.id();
        let accept = self.server.accept && !self.server.accepted;
        let stamp = self.server.eula_stamp.clone();
        self.run(
            "Starting Minecraft",
            move |hub, job| {
                if accept {
                    install::accept_eula(&hub.server(&id)?, stamp.as_deref(), &job)?;
                }
                hub.start_server(&id, &job)
            },
            |app, _| {
                app.refresh();
                app.log("Starting Minecraft server".into(), false);
                Ok(())
            },
        );
        Ok(())
    }

    pub(super) fn dashboard(&mut self, ui: &mut Ui) -> Result<()> {
        let id = self.id();
        let process = self.hub.process(&id);
        let snap = process.as_ref().map(Process::snapshot).unwrap_or_default();
        let hosting = self.hub.hosting(&id);
        let active = snap.state.active();
        let enabled = !self.busy();
        if !self.host_tools {
            return self.host_home(ui, process.as_ref(), &snap, hosting);
        }
        server_page(ui, |ui| -> Result<()> {
            let head = row(ui, 49.);
            if scene::back(
                ui,
                at(head.left(), head.top(), head.width() - 230., head.height()),
                "Back",
                enabled,
            ) {
                if self.server.dashboard_dirty {
                    self.persist_dashboard()?;
                    self.server.invite = None;
                }
                self.host_tools = false;
                return Ok(());
            }
            end(
                ui,
                head.right_center(),
                format!("Minecraft  ·  {}", snap.state.label()),
                medium(16.),
                match snap.state {
                    State::Running => GOOD,
                    State::Stopped => DIM,
                    _ => WARN,
                },
            );
            let next = tabs(
                ui,
                &["Server controls", "Invites", "Console"],
                self.server.tools_tab,
                enabled,
            );
            if next != self.server.tools_tab {
                if self.server.dashboard_dirty {
                    self.persist_dashboard()?;
                    self.server.invite = None;
                }
                self.show_host_tools(next);
            }
            let compact_console = self.server.tools_tab == 2 && ui.clip_rect().height() < 460.;
            row(ui, if compact_console { 8. } else { 20. });
            if snap.shutdown_failed {
                ui.colored_label(WARN, crate::process::STOP_ERROR);
                row(ui, 8.);
            } else if let Some(failure) = &snap.server_failure {
                ui.colored_label(WARN, failure.summary());
                row(ui, 8.);
            }
            match self.server.tools_tab {
                1 => self.host_invites(ui, hosting, active),
                2 => self.host_console(ui, process.as_ref(), &snap),
                _ => self.game_controls(ui, process.as_ref(), &snap),
            }
        })
    }

    fn game_controls(
        &mut self,
        ui: &mut Ui,
        process: Option<&Process>,
        snap: &Snapshot,
    ) -> Result<()> {
        let active = snap.state.active();
        let enabled = !self.busy();
        let needs_eula = !self.server.accepted && !active;
        let h = row(ui, 46.);
        left(ui, h.left_center(), "Minecraft", bold(25.), WHITE);
        let managed = self.server.managed;
        if pack_button(
            ui,
            at(h.right() - 176., h.top(), 176., h.height()),
            if managed {
                "Review modpack"
            } else {
                "Check updates"
            },
            false,
            enabled,
        ) {
            if managed {
                self.go(Page::Modpack);
                return Ok(());
            }
            self.check_versions();
        }
        let config = &self.server.config;
        let version = format!(
            "{} · {} {}",
            config.version.as_deref().unwrap_or("Unknown"),
            loader_title(config.loader_name()),
            config.loader_version.as_deref().unwrap_or_default()
        );
        ui.colored_label(DIM, version);
        if let Some(note) = self.server.version_notice.as_ref().filter(|_| !managed) {
            ui.colored_label(LIGHT, note);
        }
        let fields = row(ui, 84.);
        let entry = Entry {
            px: 16.,
            centered: true,
            padding: 8.,
            enabled: enabled && !active,
            ..Default::default()
        };
        let x = fields.left();
        let y = fields.top() + 25.;
        left(ui, pos2(x, y + 18.), "Port", medium(16.), DIM);
        let port = entry.number(
            ui,
            at(x + 52., y, 100., 37.),
            &mut self.server.config.port,
            1..=65535,
        );
        left(ui, pos2(x + 185., y + 18.), "RAM (GB)", medium(16.), DIM);
        let ram = entry.number(
            ui,
            at(x + 269., y, 80., 37.),
            &mut self.server.config.max_ram,
            1..=128,
        );
        let auto = check(
            ui,
            at(x + 382., y, fields.width() - 382., 37.),
            &mut self.server.config.auto_start_minecraft,
            "Auto-start server",
            enabled,
            16.,
        );
        self.save_control_edits([port, ram, auto])?;
        if needs_eula {
            setup::eula(ui, &mut self.server.accept);
            row(ui, 8.);
        }
        let buttons = row(ui, 47.);
        let start = at(buttons.left(), buttons.top(), 200., 47.);
        if active {
            if ActionStyle::Stop.button(
                ui,
                start,
                Some(Icon::CircleStop),
                "Stop server",
                enabled && snap.state != State::Stopping,
                16.,
            ) && let Some(p) = process
            {
                p.stop()?;
            }
            if ActionStyle::Stop.button(
                ui,
                start.translate(vec2(212., 0.)),
                None,
                "Force stop",
                enabled,
                16.,
            ) && let Some(p) = process.cloned()
            {
                self.confirm(
                    crate::desktop::Confirmation::Destructive,
                    "Force stop server",
                    "Unsaved world changes may be lost.",
                    "Force stop",
                    move |_| p.kill(),
                );
            }
        } else if pack_button(
            ui,
            start,
            "Start server",
            true,
            enabled && (!needs_eula || self.server.accept),
        ) {
            self.start_game_host()?;
        }
        row(ui, 25.);
        let service_h = if self.server.maintenance {
            164. + 29. * self.server.issues.len() as f32
        } else {
            56.
        };
        let service = row(ui, service_h);
        self.maintenance_ui(ui, service, enabled, !active);
        Ok(())
    }

    pub(super) fn save_control_edits<const N: usize>(
        &mut self,
        responses: [egui::Response; N],
    ) -> Result<()> {
        self.server.dashboard_dirty |= responses.iter().any(egui::Response::changed);
        if self.server.dashboard_dirty && responses.iter().any(finished_edit) {
            self.persist_dashboard()?;
            self.server.invite = None;
        }
        Ok(())
    }

    fn host_console(
        &mut self,
        ui: &mut Ui,
        process: Option<&Process>,
        snap: &Snapshot,
    ) -> Result<()> {
        let available = !self.busy();
        if !snap.state.active() && snap.lines.is_empty() {
            let r = row(ui, 109.);
            surface(ui, r, 13, PANEL, Stroke::new(1_f32, LINE));
            let p = r.left_top() + vec2(21., 34.);
            left(ui, p, "Server offline", bold(20.), WHITE);
            left(
                ui,
                p + vec2(0., 36.),
                "Start the server to see its output and send commands.",
                regular(15.),
                DIM,
            );
            let accepted = self.server.accepted;
            if ActionStyle::Primary.button(
                ui,
                at(r.right() - 208., r.center().y - 23., 186., 46.),
                Some(if accepted {
                    Icon::Power
                } else {
                    Icon::SlidersHorizontal
                }),
                if accepted {
                    "Start server"
                } else {
                    "Server controls"
                },
                available,
                16.,
            ) {
                if accepted {
                    self.start_game_host()?;
                } else {
                    self.show_host_tools(0);
                }
            }
            return Ok(());
        }
        let tools = row(ui, 48.);
        if snap.state.active() {
            metrics(ui, tools, snap, self.server.config.max_ram);
        } else {
            left(
                ui,
                tools.left_center(),
                "Last server output",
                bold(18.),
                WHITE,
            );
        }
        if !snap.lines.is_empty()
            && ActionStyle::Secondary.button(
                ui,
                at(tools.right() - 125., tools.top(), 125., 40.),
                Some(Icon::Download),
                "Save log",
                true,
                15.,
            )
            && let Some(path) = rfd::FileDialog::new()
                .set_file_name(format!(
                    "server-{}.log",
                    chrono::Local::now().format("%Y%m%d-%H%M%S")
                ))
                .add_filter("Server log", &["log", "txt"])
                .save_file()
        {
            crate::storage::write_bytes(&path, super::console::export(snap).as_bytes())?;
            self.notify("Server log saved.");
        }
        if !snap.players.is_empty() && snap.state.active() {
            self.console_players(ui, snap, available);
        }
        row(ui, 11.);
        self.server_console(ui, process, snap)
    }

    fn console_players(&mut self, ui: &mut Ui, snap: &Snapshot, available: bool) {
        // A busy server must leave room for both live output and input.
        let id = self.id();
        let rows = player_rows(ui, snap, ui.available_width() - 44.);
        let height = 45. + 34. * (rows.len() - 1) as f32;
        let extra_rows = ((ui.clip_rect().height() - 400.) / 80.)
            .floor()
            .clamp(0., 2.);
        let online = row(ui, height.min(45. + 34. * extra_rows));
        surface(ui, online, 6, DARK, Stroke::new(1_f32, LINE));
        let start_line = online.left_top() + vec2(13., 20.);
        let label = left(ui, start_line, "Online", medium(13.6), DIM);
        let viewport = online.shrink2(vec2(1., 6.));
        child(ui, viewport, "online-players", |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(viewport));
            ScrollArea::vertical()
                .id_salt(("player-list", &id))
                .min_scrolled_height(0.)
                .max_height(viewport.height())
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let list = row(ui, height - 12.);
                    for (index, names) in rows.iter().enumerate() {
                        let mut x = label.right() + 12.;
                        for name in names {
                            let size = width(ui, name, regular(14.)) + 12.;
                            let target = at(x, list.top() + index as f32 * 34., size, 32.);
                            x += size + 8.;
                            if !ui.is_rect_visible(target) {
                                continue;
                            }
                            let player = hit_id(
                                ui,
                                ui.id().with(("online-player", &id, name)),
                                target,
                                name,
                                available,
                            );
                            surface(
                                ui,
                                target,
                                7,
                                if player.hovered() {
                                    rgb(0x244359)
                                } else {
                                    BUTTON
                                },
                                Stroke::NONE,
                            );
                            mid(ui, target.center(), name, regular(14.), LIGHT);
                            focus(ui, &player);
                            self.player_menu(&player, name);
                        }
                    }
                });
        });
    }

    fn check_components(&mut self) {
        self.check_interrupted();
        if self.recovery.is_some() {
            return;
        }
        let id = self.id();
        self.server.health = None;
        self.server.issues.clear();
        self.run(
            "Checking server",
            move |hub, job| {
                let root = hub.server(&id)?;
                let config = Server::load(&root)?;
                let rt = control::runtime(&root, &config)?;
                let mut issues = vec![];
                if install::available_java(&root, rt.java_major)?.is_none() {
                    issues.push(format!("Java {} is missing", rt.java_major));
                }
                if let Err(e) = crate::runtime::server_args(&root, &config) {
                    issues.push(e.to_string());
                }
                if let Err(e) = install::verify_runtime(&root, &job) {
                    issues.push(e.to_string());
                }
                job.check()?;
                Ok(issues)
            },
            |app, issues| {
                app.server.health = Some(if issues.is_empty() {
                    "All components ready".into()
                } else {
                    format!("{} issues", issues.len())
                });
                app.server.issues = issues;
                Ok(())
            },
        );
    }

    fn maintenance_ui(&mut self, ui: &mut Ui, r: Rect, available: bool, stopped: bool) {
        let opened = self.server.maintenance;
        let checking = self
            .task
            .as_ref()
            .is_some_and(|t| t.label == "Checking server");
        let issues = self.server.issues.len();
        let ok = issues == 0;
        let header = at(r.left(), r.top(), r.width(), 56.);
        let toggle = hit(ui, header, "Server maintenance", true);
        surface(ui, r, 10, PANEL, Stroke::new(1_f32, BORDER));
        let p = header.left_center() + vec2(26., 0.);
        glyph(ui, p, Icon::Wrench, 21., LIGHT);
        left(
            ui,
            p + vec2(23., 0.),
            "Server maintenance",
            bold(17.),
            WHITE,
        );
        glyph(
            ui,
            header.right_center() - vec2(25., 0.),
            if opened {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            },
            20.,
            DIM,
        );
        if checking || self.server.health.is_some() {
            let text = if checking {
                "Checking…".into()
            } else if ok {
                "All components ready".into()
            } else if issues == 1 {
                "1 issue".into()
            } else {
                format!("{issues} issues")
            };
            end(
                ui,
                header.right_center() - vec2(50., 0.),
                text,
                medium(15.),
                if checking {
                    DIM
                } else if ok {
                    GOOD
                } else {
                    WARN
                },
            );
        }
        focus(ui, &toggle);
        if toggle.clicked() {
            self.server.maintenance = !opened;
        }
        if !opened {
            return;
        }
        let p = r.left_top() + vec2(17., 73.);
        let loader = loader_title(self.server.config.loader_name());
        let check = if self.server.config.loader_name() == "vanilla" {
            "Check Java and the server files.".into()
        } else {
            format!("Check Java, {loader} and the server files.")
        };
        left(ui, p, check, regular(16.), DIM);
        for (i, issue) in self.server.issues.iter().enumerate() {
            let row = at(p.x, p.y + 20. + i as f32 * 29., r.width() - 34., 27.);
            glyph(
                ui,
                row.left_center() + vec2(10., 0.),
                Icon::TriangleAlert,
                18.,
                WARN,
            );
            let text = at(row.left() + 29., row.top(), row.width() - 31., row.height());
            truncate(ui, text, issue, regular(15.), ERROR, Align::Min);
            ui.interact(row, ui.id().with(("component", i)), egui::Sense::hover())
                .on_hover_text(issue);
        }
        let button = at(p.x, r.bottom() - 59., 192., 42.);
        if pack_button(
            ui,
            button,
            if checking {
                "Checking…"
            } else {
                "Check server"
            },
            ok,
            available,
        ) {
            self.check_components();
        }
        if !ok {
            let repair = button.translate(vec2(204., 0.));
            let managed = self.server.managed;
            if pack_button(
                ui,
                repair,
                if managed {
                    "Review modpack"
                } else {
                    "Install missing files"
                },
                true,
                available && (stopped || managed),
            ) {
                if managed {
                    self.go(Page::Modpack);
                } else {
                    match self
                        .root()
                        .and_then(|r| control::runtime(&r, &self.server.config))
                    {
                        Ok(rt) => self.repair_server(rt),
                        Err(e) => self.error(e),
                    }
                }
            }
            if !stopped && !managed {
                left(
                    ui,
                    repair.right_center() + vec2(13., 0.),
                    "Stop the server to repair.",
                    regular(14.),
                    WARN,
                );
            }
        }
    }

    fn server_console(
        &mut self,
        ui: &mut Ui,
        process: Option<&Process>,
        snap: &Snapshot,
    ) -> Result<()> {
        let writable = snap.state.active() && snap.state != State::Stopping;
        // Base this on content height, not the scrolling offset.
        let remaining = ui.clip_rect().height()
            - (ui.cursor().top() - ui.min_rect().top()).max(0.)
            - if writable { 74. } else { 15. };
        let outer = row(ui, remaining.clamp(90., 920.));
        surface(ui, outer, 12, NIGHT, Stroke::NONE);
        if ui.is_rect_visible(outer) {
            let frame = outer.shrink(10.);
            if snap.lines.is_empty() {
                left(
                    ui,
                    frame.left_center() + vec2(10., 0.),
                    "Waiting for server output…",
                    regular(16.),
                    MUTED,
                );
            } else {
                self.server.console.render(ui, frame, self.id(), snap);
            }
        }
        if !writable {
            return Ok(());
        }
        row(ui, 12.);
        let bar = row(ui, 45.);
        let box_rect = at(bar.left(), bar.top(), bar.width() - 122., bar.height());
        let entry = Entry {
            padding: 12.,
            px: 16.,
            ..Default::default()
        }
        .text(ui, box_rect, &mut self.server.command, "Server command");
        let enter = entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ready = !self.server.command.trim().is_empty();
        let send = ActionStyle::Primary.button(
            ui,
            at(bar.right() - 110., bar.top(), 110., bar.height()),
            Some(Icon::ArrowRight),
            "Send",
            ready,
            16.,
        );
        if ready
            && (enter || send)
            && let Some(p) = process
        {
            p.command(&self.server.command)?;
            self.server.command.clear();
            entry.request_focus();
        }
        row(ui, 14.);
        Ok(())
    }
}

fn player_rows<'a>(ui: &Ui, snap: &'a Snapshot, limit: f32) -> Vec<Vec<&'a str>> {
    let mut lines = vec![vec![]];
    let label = width(ui, "Online", medium(13.6)) + 12.;
    let mut used = label;
    for name in &snap.players {
        let size = width(ui, name, regular(14.)) + 20.;
        if used + size > limit + 8. && used > label {
            lines.push(vec![]);
            used = label;
        }
        lines.last_mut().unwrap().push(name.as_str());
        used += size;
    }
    lines
}

fn metrics(ui: &mut Ui, area: Rect, snap: &Snapshot, ram: u32) {
    let p = area.left_center() - vec2(0., 4.);
    glyph(ui, p + vec2(12., 0.), Icon::MemoryStick, 20., DIM);
    // Reserve the last 145 px for Save log and its margin.
    let step = ((area.width() - 33. - 145.) * 0.25).min(192.);
    let labels = [
        format!("Java {}", snap.java_memory_label()),
        format!("Heap limit {ram} GB"),
        format!("Up {}", snap.elapsed_label()),
        match snap.players.len() {
            1 => "1 player".into(),
            n => format!("{n} players"),
        },
    ];
    for (i, text) in labels.iter().enumerate() {
        let r = at(p.x + 33. + i as f32 * step, p.y - 15., step - 8., 30.);
        let (font, color) = if i == 0 {
            (medium(15.), WHITE)
        } else {
            (regular(15.), DIM)
        };
        truncate(ui, r, text, font, color, Align::Min);
    }
    ui.interact(
        at(p.x, p.y - 15., 33. + step * 2., 30.),
        ui.id().with("java-memory"),
        egui::Sense::hover(),
    )
    .on_hover_text("The limit applies to the Java heap. The whole process can use more memory.");
}
