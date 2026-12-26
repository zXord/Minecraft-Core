use super::*;
mod changes;
mod launch;
mod versions;
use launch::LaunchCard;

pub(super) enum PlayView {
    Home,
    Profile,
    Launch(LaunchCard),
    Files,
    Options,
}

pub(super) const LAUNCH: &str = "Launching Minecraft";
pub(super) use versions::VersionSwitch;

const DETAIL: Color32 = DARK;
const OUTLINE: Color32 = LINE;

impl Friend {
    pub(super) fn game_version(&self) -> &str {
        self.config
            .standalone_runtime
            .as_ref()
            .map(|r| r.minecraft_version.as_str())
            .or_else(|| self.info["minecraftVersion"].as_str())
            .unwrap_or("Minecraft")
    }
    fn game_build(&self) -> Option<String> {
        let (version, loader) = if let Some(rt) = &self.config.standalone_runtime {
            (rt.minecraft_version.as_str(), rt.loader_family.as_str())
        } else {
            (
                self.info["minecraftVersion"]
                    .as_str()
                    .filter(|v| !v.is_empty())?,
                self.info["loaderType"].as_str().unwrap_or("vanilla"),
            )
        };
        Some(format!("Minecraft {version}  ·  {}", loader_title(loader)))
    }
}

impl Desktop {
    /// The compact view and the detailed controls use exactly the same launch
    /// gate. The worker checks the live session and installed files again.
    fn client_can_launch(&self) -> bool {
        self.friend.session.is_some()
            && self.friend.name().is_some()
            && self.signin_height(false).is_none()
            && self.friend.ready()
            && self.client_content_ready()
    }

    /// A local import can precede the first installation of Minecraft itself,
    /// but it must wait for the host's required files to be in place.
    pub(in crate::desktop) fn client_content_ready(&self) -> bool {
        self.friend.info["appVersion"] == management::VERSION
            && self.pack_allows_play()
            && self.friend.problem.is_none()
            && if self.friend.matching() {
                self.friend.verified && self.friend.pack_problems.is_empty()
            } else {
                self.friend.changes.ready()
                    && self.friend.required_assets_ready()
                    && !self.has_client_updates()
            }
    }
    pub(super) fn optional_files(&self) -> usize {
        if self.friend.session.is_none() || self.friend.matching() {
            return 0;
        }
        self.friend.assets.iter().map(Changes::count).sum()
    }

    pub(in crate::desktop) fn play_scene(&self) -> bool {
        matches!(
            self.play_view(),
            PlayView::Home | PlayView::Profile | PlayView::Launch(_)
        )
    }

    /// Pick one next step for the selected player. A live process always
    /// keeps its Stop control, even if its server has gone away.
    pub(super) fn play_view(&self) -> PlayView {
        use PlayView::*;
        if let Some(card) = self.launch_card(&self.id()) {
            return Launch(card);
        }
        // Local launch preferences remain editable after a crash even if
        // the host disconnected or changed packs while Minecraft was open.
        if self.play_panel == PlayPanel::Launch {
            return Options;
        }
        if self.signin_height(false).is_some() || self.friend.name().is_none() {
            return Profile;
        }
        if self.friend.session.is_none() {
            return Home;
        }
        if self.friend.info["appVersion"] != management::VERSION {
            return Options;
        }
        if !self.pack_allows_play() {
            return if self.play_panel == PlayPanel::Home
                && self.can_offer_pack()
                && self.pack_origin().is_some()
            {
                Home
            } else {
                Files
            };
        }
        if self.play_panel != PlayPanel::Home || self.friend.problem.is_some() {
            return Options;
        }
        // Optional artwork never blocks Play or the initial game download.
        // Keep unresolved mod and compatibility decisions on the review page.
        if self.client_can_launch()
            || !self.friend.ready()
                && !self.friend.matching()
                && self.friend.changes.ready()
                && self.friend.required_assets_ready()
                && !self.has_client_updates()
        {
            Home
        } else {
            Options
        }
    }

    pub(super) fn player_stage(&self, ui: &mut Ui, item: &Instance, height: f32) -> Rect {
        let s = scene::scale(ui);
        let width = (648. * s).clamp(505., 764.);
        let spare = ui.clip_rect().height() - height - 28. * s - 54.;
        let title = if spare >= 51. {
            spare.min(115. * s)
        } else {
            0.
        };
        let r = scene::stage(ui, width, height + 54. + title);
        let signed_in = self.friend.name().is_some();
        let connected = signed_in && self.friend.session.is_some();
        let (status, color) = if self.signin_height(false).is_some() {
            ("Signing in", LIGHT)
        } else if !signed_in {
            ("Signed out", DIM)
        } else if item.is_standalone() {
            ("Signed in", GOOD)
        } else if connected {
            ("Connected", GOOD)
        } else {
            ("Disconnected", WARN)
        };
        let mark = r.min + vec2(13., 23.);
        ui.painter().circle_filled(mark, 7., color);
        let label = left(
            ui,
            mark + vec2(20., 0.),
            status,
            medium((22. * s).max(17.)),
            WHITE,
        );
        let server = self.friend.info["serverInfo"]["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| connected && !name.is_empty())
            .unwrap_or(&item.name);
        let heading = if title > 0. {
            at(r.left(), r.top() + 43., r.width(), title)
        } else {
            at(
                label.right() + 25.,
                r.top(),
                r.right() - label.right() - 32.,
                46.,
            )
        };
        scene::title(
            ui,
            heading,
            server,
            if title > 0. {
                (title * 0.75).min(68.)
            } else {
                23.
            },
        );
        ui.interact(heading, ui.id().with("player-server"), egui::Sense::hover())
            .on_hover_text(server);
        let panel = at(r.left(), r.bottom() - height, r.width(), height);
        scene::glass(ui, panel, 20);
        surface(
            ui,
            panel.shrink(1.),
            19,
            Color32::from_rgba_unmultiplied(4, 15, 28, 87),
            Stroke::NONE,
        );
        panel
    }

    pub(super) fn refresh_play(&mut self) {
        if self.friend.paired() {
            self.reconnect();
        } else {
            self.connection_settings();
        }
    }

    fn standalone_home(&mut self, ui: &mut Ui, item: &Instance) -> Result<()> {
        let build = self
            .friend
            .game_build()
            .context("Reopen this profile to load the Minecraft version.")?;
        let ready = self.friend.ready();
        let repair = self.friend.files == GameFiles::Repair;
        let enabled = !self.busy();
        let origin = self.friend.config.personal_pack.as_ref().map(|pack| {
            if item.name == pack.title {
                pack.release_label()
            } else {
                pack.label()
            }
        });
        let pane = scene::world(
            ui,
            &item.name,
            origin.as_deref().unwrap_or("Java Edition"),
            None,
            0.,
            scene::WorldInfo {
                icon: Icon::Box,
                title_help: None,
                version: &build,
                state: match self.friend.files {
                    GameFiles::Ready => "Ready",
                    GameFiles::Repair => "Repair needed",
                    GameFiles::Missing => "",
                },
                good: ready,
            },
        );
        let main = if ready {
            (Icon::Play, "Play", enabled)
        } else if repair {
            (Icon::Wrench, "Repair files", enabled)
        } else {
            (Icon::Download, "Install & play", enabled)
        };
        let (play, options) = scene::world_actions(
            ui,
            pane,
            main,
            Some((Icon::SlidersHorizontal, "Launch options", enabled)),
        );
        if options {
            self.play_panel = PlayPanel::Launch;
        }
        if play && repair {
            self.download_game(self.friend.config.local_runtime(item)?, false)?;
        } else if play {
            self.play()?;
        }
        Ok(())
    }

    pub(super) fn play_home(&mut self, ui: &mut Ui, item: &Instance) -> Result<()> {
        if item.is_standalone() {
            return self.standalone_home(ui, item);
        }
        let info = &self.friend.info;
        let live = &info["minecraftServerStatus"];
        let connected = self.friend.session.is_some();
        let running = connected && live["isRunning"] == true;
        let paired = self.friend.paired();
        let ready = self.client_can_launch();
        let pack = self.can_offer_pack();
        let headline = if !connected {
            item.name.as_str()
        } else {
            info["serverInfo"]["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&item.name)
        };
        let status = if running {
            let count = live["playerCount"]
                .as_u64()
                .or_else(|| live["players"].as_array().map(|v| v.len() as u64));
            match (count, info["serverInfo"]["maxPlayers"].as_u64()) {
                (Some(n), Some(limit)) => format!("{n} / {limit} players"),
                (Some(n), None) => format!("{n} online"),
                _ => "Online".to_owned(),
            }
        } else if connected {
            "Server stopped".into()
        } else if self.busy() {
            "Connecting…".into()
        } else if paired {
            "Disconnected".into()
        } else {
            "No server connected".into()
        };
        let s = scene::scale(ui);
        let subtitle = if pack {
            self.download_source()
        } else if connected && !ready {
            Some(self.game_file_origin())
        } else if connected && !running {
            Some("You can launch now and join when the server starts.".into())
        } else {
            None
        };
        let extras = self.optional_files();
        let extra_h = if extras > 0 { (59. * s).max(43.) } else { 0. };
        let mc = info["minecraftVersion"].as_str().unwrap_or("");
        let file = if !connected {
            if paired {
                "Server connection".to_owned()
            } else {
                "Server invite".to_owned()
            }
        } else if self.friend.matching() {
            let p = &info["clientModpack"];
            packs::pack_label(
                &info["serverInfo"]["packTitle"],
                &p["source"]["githubRepo"],
                &p["serverVersion"],
            )
            .unwrap_or_else(|| "Modpack".into())
        } else {
            format!("Minecraft {mc}")
        };
        let (state, icon, action) = if !connected {
            if paired {
                ("Offline", Icon::RefreshCw, "Reconnect")
            } else {
                ("Needed", Icon::Link, "Add invite")
            }
        } else if ready {
            ("Ready", Icon::Play, "Play")
        } else if pack {
            ("Required", Icon::Download, "Download & review")
        } else if self.friend.files == GameFiles::Repair {
            ("Repair needed", Icon::Wrench, "Repair files")
        } else {
            ("Required", Icon::Download, "Get Minecraft")
        };
        let pane = scene::world(
            ui,
            headline,
            &status,
            Some(running),
            extra_h + if subtitle.is_some() { 48. * s } else { 0. },
            scene::WorldInfo {
                icon: if connected { Icon::Box } else { Icon::Server },
                title_help: (connected && self.friend.matching())
                    .then(|| format!("Server message  ·  {headline}\nPaired pack  ·  {file}"))
                    .as_deref(),
                version: &file,
                state,
                good: ready,
            },
        );
        if let Some(note) = subtitle {
            let mut line = at(
                pane.left() + 29. * s,
                pane.top() + 222. * s,
                pane.width() - 58. * s,
                44. * s,
            );
            if pack && self.friend.direct_allowed() {
                let w = (186. * s).max(160.);
                let button = at(line.right() - w, line.top(), w, line.height());
                line.max.x = button.left() - 5.;
                if ActionStyle::Quiet.button(
                    ui,
                    button,
                    None,
                    self.friend.switch_label(),
                    !self.busy(),
                    (16. * s).max(14.),
                ) {
                    self.switch_source()?;
                }
            }
            truncate(
                ui,
                line,
                &note,
                regular((19. * s).max(13.)),
                DIM,
                Align::Min,
            );
            ui.interact(line, ui.id().with("play-source"), egui::Sense::hover())
                .on_hover_text(note);
        }
        let enabled = !self.busy();
        let secondary = if !connected {
            paired.then_some((Icon::Link, "Change invite", enabled))
        } else if pack {
            Some((Icon::Info, "Pack details", enabled))
        } else {
            Some((Icon::SlidersHorizontal, "Launch options", enabled))
        };
        let (start, options) = scene::world_actions(ui, pane, (icon, action, enabled), secondary);
        if options {
            if !connected {
                self.connection_settings();
            } else if pack {
                self.go(Page::Mods);
            } else {
                self.play_panel = PlayPanel::Launch;
            }
        }
        if extras > 0 {
            let link = at(
                pane.left() + 30. * s,
                pane.bottom() - extra_h - 10. * s,
                pane.width() - 60. * s,
                extra_h - 3. * s,
            );
            if ActionStyle::Quiet.button(
                ui,
                link,
                Some(Icon::Palette),
                &format!("Optional files ({extras})"),
                enabled,
                (21. * s).max(15.),
            ) {
                self.play_panel = PlayPanel::Extras;
            }
        }
        if start {
            if !connected {
                if paired {
                    self.reconnect()
                } else {
                    self.connection_settings()
                }
            } else if ready {
                self.play()?
            } else if pack {
                self.match_pack()?
            } else {
                self.download_game(management::required_runtime(&self.friend.info)?, false)?;
            }
        }
        Ok(())
    }

    fn game_file_origin(&self) -> String {
        match self.friend.info["loaderType"].as_str() {
            Some(loader) if !loader.is_empty() && loader != "vanilla" => {
                format!("Game files from Mojang and {}", loader_title(loader))
            }
            _ => "Game files from Mojang".into(),
        }
    }

    pub(super) fn play_options(&mut self, ui: &mut Ui) -> Result<()> {
        let connected = self.friend.session.is_some();
        let running = connected && self.friend.info["minecraftServerStatus"]["isRunning"] == true;
        // Share the server name with the status row when there is no Play
        // action. This leaves the whole review above the compact dock.
        let review = self.play_panel == PlayPanel::Home
            && connected
            && self.friend.info["appVersion"] == management::VERSION
            && !self.friend.matching()
            && !self.client_can_launch();
        let top = row(ui, if review { 64. } else { 53. });
        if self.play_panel == PlayPanel::Home {
            if !review {
                left(ui, top.left_center(), "Before you play", bold(22.), WHITE);
            }
        } else {
            if scene::back(ui, top, "Back to Play", !self.busy()) {
                self.play_panel = PlayPanel::Home;
                return Ok(());
            }
            if self.play_panel == PlayPanel::Launch {
                let s = scene::scale(ui);
                let offset = width(ui, "Back to Play", medium((22. * s).max(15.))) + 50. * s + 32.;
                left(
                    ui,
                    top.left_center() + vec2(offset, 0.),
                    "Launch options",
                    bold(21.),
                    WHITE,
                );
            }
        }
        // A new folder without an invite has nothing to refresh.
        if connected || self.friend.paired() {
            let button = at(top.right() - 123., top.center().y - 20., 123., 40.);
            let status = if running {
                "Server online"
            } else if connected {
                "Server stopped"
            } else {
                "Disconnected"
            };
            let color = if running { GOOD } else { WARN };
            let stamp = end(
                ui,
                button.left_center() - vec2(16., 0.),
                status,
                medium(15.),
                color,
            );
            ui.painter()
                .circle_filled(stamp.left_center() - vec2(12., 0.), 4., color);
            if let Some(last) = &self.friend.checked {
                ui.interact(stamp, ui.id().with("checked"), egui::Sense::hover())
                    .on_hover_text(format!("Checked {last}"));
            }
            if ActionStyle::Secondary.button(
                ui,
                button,
                Some(Icon::RefreshCw),
                "Refresh",
                !self.busy(),
                15.,
            ) {
                self.refresh_play();
                return Ok(());
            }
        }
        row(ui, if review { 10. } else { 8. });
        if self.play_panel == PlayPanel::Launch
            && (!connected
                || self.friend.info["appVersion"] != management::VERSION
                || !self.pack_allows_play()
                || self.friend.name().is_none())
        {
            return self.launch_controls(ui);
        }
        if self.friend.session.is_none() {
            let paired = self.friend.paired();
            let r = row(ui, 88.);
            surface(ui, r, 11, PANEL, Stroke::new(1_f32, BORDER));
            left(
                ui,
                r.left_center() + vec2(18., 0.),
                if paired {
                    "Check the host or replace your invite."
                } else {
                    "Connect using an invite from the host."
                },
                medium(16.),
                WHITE,
            );
            if pack_button(
                ui,
                at(r.right() - 186., r.center().y - 21., 168., 42.),
                if paired {
                    "Change invite"
                } else {
                    "Add invite"
                },
                true,
                !self.busy(),
            ) {
                self.connection_settings();
            }
        } else if self.friend.info["appVersion"] != management::VERSION {
            let host = self.friend.info["appVersion"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            self.version_conflict(ui, &host);
        } else if self.play_panel == PlayPanel::Extras
            && self.optional_files() > 0
            && self.friend.problem.is_none()
        {
            self.missing_assets(ui, false)?;
        } else {
            self.game_summary(ui, review.then_some(top))?;
        }
        Ok(())
    }

    fn game_summary(&mut self, ui: &mut Ui, review: Option<Rect>) -> Result<()> {
        let info = &self.friend.info;
        let count = info["requiredMods"].as_array().map_or(0, Vec::len);
        let managed = self.friend.matching();
        let enabled = !self.busy();
        let mods_ready = self.friend.changes.ready() && !self.has_client_updates();
        let server = info["serverInfo"]["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Minecraft");
        let mc = info["minecraftVersion"].as_str().unwrap_or("—");
        let loader = loader_title(info["loaderType"].as_str().unwrap_or("vanilla"));
        let build = info["loaderVersion"].as_str().unwrap_or("");
        let a = if let Some(top) = review {
            at(top.left(), top.top(), top.width() - 292., top.height())
        } else {
            let r = row(ui, 91.);
            surface(ui, r, 11, PANEL, Stroke::new(1_f32, BORDER));
            r.shrink2(vec2(18., 12.))
        };
        let can_play = self.client_can_launch();
        let optional = self.friend.changes.optional;
        let show_count = review.is_none() && !managed && mods_ready && count + optional != 0;
        let summary_w = a.width()
            - if managed || show_count { 240. } else { 0. }
            - if can_play { 174. } else { 0. };
        let title = at(a.left(), a.top(), summary_w, 31.);
        truncate(ui, title, server, bold(21.), WHITE, Align::Min);
        if let Some(session) = &self.friend.session
            && let Ok(target) = management::endpoint(info, &session.invite.host)
        {
            let players = &info["minecraftServerStatus"];
            let names = players["players"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            let address = target.address().unwrap_or_default();
            ui.interact(title, ui.id().with("play-server"), egui::Sense::hover())
                .on_hover_text(format!(
                    "{server}\n{address}\n{} / {} players  {names}",
                    players["playerCount"].as_u64().unwrap_or(0),
                    info["serverInfo"]["maxPlayers"].as_u64().unwrap_or(20)
                ));
        }
        let details = at(a.left(), a.top() + 37., summary_w, 27.);
        let version = format!("Minecraft {mc}  ·  {loader} {build}");
        truncate(ui, details, &version, regular(16.), DIM, Align::Min);
        ui.interact(details, ui.id().with("play-version"), egui::Sense::hover())
            .on_hover_text(version);
        if can_play {
            let button = at(a.right() - 154., a.center().y - 23., 154., 46.);
            if ActionStyle::Primary.button(ui, button, Some(Icon::Play), "Play", enabled, 18.) {
                self.play()?;
                return Ok(());
            }
        }
        if show_count {
            let label = if optional > 0 {
                format!("{count} required  ·  {optional} optional")
            } else if count == 1 {
                "1 required mod".into()
            } else {
                format!("{count} required mods")
            };
            let right = a.right() - if can_play { 174. } else { 0. };
            let area = at(right - 232., a.center().y - 17., 232., 34.);
            let text = end(ui, area.right_center(), label, medium(15.), LIGHT);
            let names = info["requiredMods"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["fileName"].as_str())
                .take(30)
                .collect::<Vec<_>>()
                .join("\n");
            let btn =
                hit(ui, text.expand(4.), "View mods", enabled).on_hover_text(if names.is_empty() {
                    "View mods".into()
                } else {
                    names
                });
            focus(ui, &btn);
            if btn.clicked() && enabled {
                self.open_installed(crate::mods::Location::Mods);
                return Ok(());
            }
        } else if managed && let Some(source) = self.pack_origin() {
            let right = a.right() - if can_play { 174. } else { 0. };
            let area = at(right - 224., a.center().y - 15., 224., 30.);
            truncate(ui, area, &source, medium(15.), LIGHT, Align::Max);
            ui.interact(area, ui.id().with("pack-source"), egui::Sense::hover())
                .on_hover_text(source);
        }
        if review.is_none() {
            row(ui, 12.);
        }
        if self.play_panel == PlayPanel::Launch {
            self.launch_controls(ui)?;
        }
        if let Some(problem) = &self.friend.problem {
            let height =
                lines_height(ui, ui.available_width() - 36., problem, regular(16.), 23.) + 36.;
            let warning = row(ui, height);
            surface(ui, warning, 10, PANEL, Stroke::new(1_f32, BORDER));
            paragraph(
                ui,
                warning.shrink(18.),
                problem,
                regular(16.),
                ERROR,
                23.,
                false,
            );
            return Ok(());
        }
        if !managed {
            if !self.friend.ready() {
                let need = row(ui, 72.);
                surface(ui, need, 11, PANEL, Stroke::new(1_f32, BORDER));
                let source = self.game_file_origin();
                let note = at(
                    need.left() + 18.,
                    need.top(),
                    need.width() - 308.,
                    need.height(),
                );
                truncate(ui, note, &source, regular(16.), DIM, Align::Min);
                ui.interact(note, ui.id().with("client-origin"), egui::Sense::hover())
                    .on_hover_text(source);
                if pack_button(
                    ui,
                    at(need.right() - 257., need.top() + 15., 239., 42.),
                    if self.friend.files == GameFiles::Repair {
                        "Repair files"
                    } else {
                        "Get Minecraft"
                    },
                    true,
                    enabled,
                ) {
                    self.download_game(management::required_runtime(&self.friend.info)?, false)?;
                }
                row(ui, 12.);
            }
            if !mods_ready {
                self.missing_mods(ui)?;
                row(ui, 12.);
            }
            if !self.friend.required_assets_ready() {
                self.missing_assets(ui, true)?;
                row(ui, 12.);
            }
        }
        let extras = self.optional_files();
        if self.play_panel == PlayPanel::Home || extras > 0 {
            let more = row(ui, 46.);
            let mut x = more.left();
            if extras > 0 {
                let label = format!("Optional files ({extras})");
                let w = width(ui, &label, medium(16.)) + 62.;
                if ActionStyle::Quiet.button(
                    ui,
                    at(x, more.top(), w, 42.),
                    Some(Icon::Palette),
                    &label,
                    enabled,
                    16.,
                ) {
                    self.play_panel = PlayPanel::Extras;
                }
                x += w + 12.;
            }
            if self.play_panel == PlayPanel::Home
                && ActionStyle::Quiet.button(
                    ui,
                    at(x, more.top(), 192., 42.),
                    Some(Icon::SlidersHorizontal),
                    "Launch options",
                    enabled,
                    16.,
                )
            {
                self.play_panel = PlayPanel::Launch;
            }
        }
        Ok(())
    }

    fn debug_control(&mut self, ui: &mut Ui, r: Rect, enabled: bool) -> Result<()> {
        let debug = check(
            ui,
            at(r.left() + 12., r.top() + 8., 224., 30.),
            &mut self.friend.config.show_console,
            "Open game log on launch",
            enabled,
            15.,
        );
        if debug.changed() {
            self.save_play_settings()?;
        }
        Ok(())
    }
    fn launch_controls(&mut self, ui: &mut Ui) -> Result<()> {
        self.memory_control(ui)?;
        row(ui, 6.);
        let r = row(ui, 49.);
        self.debug_control(ui, r, !self.busy())?;
        row(ui, 12.);
        Ok(())
    }
    fn memory_control(&mut self, ui: &mut Ui) -> Result<()> {
        let n = self.friend.config.max_memory;
        let mods = self.friend.info["requiredMods"]
            .as_array()
            .map_or(0, Vec::len);
        let hint = if self.hub.process(&self.id()).is_some_and(|p| {
            p.state() == crate::process::State::Failed && p.snapshot().heap_exhausted
        }) {
            "Try 1–2 GB more"
        } else if self.friend.session.is_none() {
            "Applies on next launch"
        } else if self.friend.matching() {
            "Client pack memory"
        } else if mods > 50 {
            "Suggested 6–8 GB"
        } else if mods > 20 {
            "Suggested 4–6 GB"
        } else if mods > 5 {
            "Suggested 3–4 GB"
        } else if mods > 0 {
            "Suggested 2–3 GB"
        } else {
            "Suggested 2 GB"
        };
        let r = row(ui, 66.);
        surface(ui, r, 10, PANEL, Stroke::new(1_f32, BORDER));
        let p = r.left_center() + vec2(18., 0.);
        glyph(ui, p + vec2(10., 0.), Icon::MemoryStick, 21., DIM);
        left(ui, p + vec2(34., 0.), "Max RAM (GB)", medium(16.), WHITE);
        let editor = Entry {
            fill: STRIP,
            border: BORDER,
            px: 16.,
            centered: true,
            enabled: !self.busy() && !self.hub.active(&self.id()),
            ..Default::default()
        };
        let edit = editor.client_memory(
            ui,
            at(p.x + 161., p.y - 20., 92., 40.),
            &mut self.friend.config.max_memory,
        );
        end(
            ui,
            r.right_center() - vec2(18., 0.),
            hint,
            regular(15.),
            MUTED,
        );
        if edit.changed() && (edit.lost_focus() || self.friend.config.max_memory != n) {
            self.save_play_settings()?;
        }
        row(ui, 0.);
        Ok(())
    }
    fn save_play_settings(&mut self) -> Result<()> {
        let root = self.root()?;
        if let Err(error) = self.friend.config.save(&root) {
            self.friend.set_config(Client::load(&root)?);
            return Err(error);
        }
        Ok(())
    }
}
