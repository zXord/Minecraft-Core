use super::*;
mod versions;

fn panel(ui: &Ui, rect: Rect) {
    surface(ui, rect, 12, PANEL, Stroke::new(1_f32, BORDER));
}

impl Desktop {
    pub(in crate::desktop) fn review_client_location(
        &mut self,
        parent: std::path::PathBuf,
    ) -> Result<()> {
        use crate::profile::relocation::Review;
        let id = self.selected()?.id.clone();
        self.run(
            "Checking new location",
            move |hub, _| Review::inspect(&hub, &id, &parent),
            |app, plan| {
                app.confirm_client_move(
                    plan.source().to_owned(),
                    plan.destination().to_owned(),
                    plan.across_drives(),
                    move |app| app.move_client(plan),
                );
                Ok(())
            },
        );
        Ok(())
    }

    pub(in crate::desktop) fn confirm_client_move(
        &mut self,
        source: std::path::PathBuf,
        target: std::path::PathBuf,
        cross_drive: bool,
        action: impl FnOnce(&mut Self) -> Result<()> + Send + 'static,
    ) {
        let detail = if cross_drive {
            "Core will verify the copy on the new drive before removing the originals."
        } else {
            "All versions, saves, mods and settings will move together."
        };
        let message = format!(
            "From\n{}\n\nTo\n{}\n\n{detail}",
            source.display(),
            target.display()
        );
        self.confirm(
            Confirmation::Standard,
            "Move the entire profile?",
            message,
            "Move folder",
            action,
        );
    }

    fn move_client(&mut self, plan: crate::profile::relocation::Review) -> Result<()> {
        self.stop_mod_check();
        self.reset_client_checks();
        let previous = plan.source().to_owned();
        self.run(
            "Moving profile folder",
            move |hub, job| plan.prepare(&hub, &job),
            move |app, ready| {
                let Some(cleanup) = ready.publish(&app.hub, &mut app.profile)? else {
                    return app.finish_client_move(Ok(()));
                };
                app.instance = app.profile.data.selected().cloned();
                app.run(
                    "Finishing folder move",
                    move |hub, job| Ok(cleanup.finish(&hub, &job)),
                    move |app, result| {
                        app.finish_client_move(result.with_context(|| {
                            format!(
                                "The new folder is active. Some files may remain in {}.",
                                previous.display()
                            )
                        }))
                    },
                );
                Ok(())
            },
        );
        Ok(())
    }

    fn finish_client_move(&mut self, result: Result<()>) -> Result<()> {
        // Rebuild the session and all caches with the new root. Keeping the old
        // transport would leave later invite refreshes pointing at the old path.
        self.preferences.size = None;
        self.reload();
        self.page = Page::Settings;
        self.profile_tab = ProfileTab::Files;
        result?;
        self.notify("Profile folder moved.");
        Ok(())
    }

    pub(super) fn friend_settings(&mut self, ui: &mut Ui, item: &Instance) -> Result<()> {
        let enabled = !self.busy() && !self.hub.active(&item.id);
        if self.profile_tab == ProfileTab::Versions && item.is_standalone() {
            return self.game_versions(ui, item, enabled);
        }
        if self.profile_tab == ProfileTab::Remove {
            let back = row(ui, 50.);
            if scene::back(ui, back, "Back to files", !self.busy()) {
                self.profile_tab = ProfileTab::Files;
                self.preferences.delete_files = false;
                return Ok(());
            }
            row(ui, 12.);
            self.remove_options(ui, item, enabled);
            return Ok(());
        }
        self.profile_tabs(
            ui,
            [
                (
                    ProfileTab::Connection,
                    if item.is_standalone() {
                        "Account"
                    } else {
                        "Host & player"
                    },
                ),
                (
                    ProfileTab::Files,
                    if item.is_standalone() {
                        "Game files"
                    } else {
                        "Files & downloads"
                    },
                ),
            ],
        );
        match self.profile_tab {
            ProfileTab::Connection => {
                if !item.is_standalone() && self.friend.name().is_some() {
                    self.invite_settings(ui, enabled)?;
                    row(ui, 14.);
                }
                self.account_settings(ui, item, enabled && !self.busy())?;
            }
            ProfileTab::Files => {
                let gap = if ui.ctx().content_rect().height() < 640. {
                    8.
                } else {
                    12.
                };
                self.instance_folder(ui, item);
                row(ui, gap);
                if item.is_standalone()
                    && self.friend.config.personal_pack.is_none()
                    && self.game_version_entry(ui, item, enabled)?
                {
                    return Ok(());
                }
                if item.is_standalone()
                    && let Some(pack) = &self.friend.config.personal_pack
                {
                    let r = row(ui, 64.);
                    panel(ui, r);
                    let label = pack.label();
                    let name = at(r.left() + 17., r.top(), r.width() - 337., r.height());
                    truncate(ui, name, &label, medium(16.), WHITE, Align::Min);
                    ui.interact(name, ui.id().with("pack-origin"), egui::Sense::hover())
                        .on_hover_text(label);
                    if pack_button(
                        ui,
                        at(r.right() - 307., r.top() + 12., 139., 40.),
                        "Pack versions",
                        false,
                        enabled,
                    ) {
                        self.profile_tab = ProfileTab::Versions;
                        return Ok(());
                    }
                    if ActionStyle::Secondary.button(
                        ui,
                        at(r.right() - 158., r.top() + 12., 142., 40.),
                        Some(Icon::Box),
                        "Edit content",
                        !self.busy(),
                        15.,
                    ) {
                        self.go(Page::Mods);
                        return Ok(());
                    }
                    row(ui, 12.);
                }
                if self.friend.name().is_none() {
                    self.account_settings(ui, item, enabled)?;
                } else {
                    self.management_actions(ui, enabled)?;
                    if !item.is_standalone() {
                        row(ui, gap);
                        self.download_preferences(ui, enabled && !self.busy())?;
                    }
                }
                let area = row(ui, 56.);
                if ActionStyle::Quiet.button(
                    ui,
                    at(area.left(), area.top() + 8., 183., 42.),
                    Some(Icon::Trash2),
                    if item.is_standalone() {
                        "Remove profile…"
                    } else {
                        "Remove client…"
                    },
                    !self.busy(),
                    15.,
                ) {
                    self.preferences.delete_files = false;
                    self.profile_tab = ProfileTab::Remove;
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
    fn account_settings(&mut self, ui: &mut Ui, item: &Instance, enabled: bool) -> Result<()> {
        let signed = self.friend.name().is_some();
        let prompt = self.signin_height(true);
        let r = row(ui, prompt.map_or(117., |h| h + 30.));
        panel(ui, r);
        let a = r.shrink(15.);
        if self.browser_prompt(ui, a, true) {
            return Ok(());
        }
        let (title, ink) = match self.friend.name() {
            Some(name) => (format!("{name}  ·  Microsoft"), GOOD),
            None => ("Sign in to play Java Edition".to_owned(), WHITE),
        };
        truncate(
            ui,
            at(a.left(), a.top(), a.width(), 28.),
            &title,
            bold(19.),
            ink,
            Align::Min,
        );
        let login = at(
            a.left(),
            a.bottom() - 42.,
            if signed { 157. } else { 222. },
            42.,
        );
        if pack_button(
            ui,
            login,
            if signed {
                "Sign in again"
            } else {
                "Sign in with Microsoft"
            },
            !signed,
            enabled,
        ) {
            self.sign_in();
        }
        if !signed
            && self.friend.retry_saved
            && pack_button(
                ui,
                at(login.right() + 12., login.top(), 167., 42.),
                "Retry saved login",
                false,
                enabled,
            )
        {
            self.refresh_saved_login();
        }
        if signed
            && pack_button(
                ui,
                at(login.right() + 12., login.top(), 118., 42.),
                "Sign out",
                false,
                enabled,
            )
        {
            let id = item.id.clone();
            self.confirm(
                crate::desktop::Confirmation::Destructive,
                "Sign out of this client?",
                "Remove the saved login from this instance?",
                "Sign out here",
                move |app| {
                    Account::clear(&app.hub.profile, &id)?;
                    app.reload();
                    Ok(())
                },
            );
        }
        if self.friend.accounts.is_empty() {
            return Ok(());
        }
        row(ui, 14.);
        let head = row(ui, 48.);
        left(ui, head.left_center(), "Saved accounts", medium(18.), WHITE);
        if pack_button(
            ui,
            at(head.right() - 105., head.top() + 4., 105., 40.),
            "Refresh",
            false,
            enabled,
        ) {
            self.friend.load(item, &self.hub, &self.profile.data)?;
        }
        // One click starts the existing confirmation. The saved credential
        // is read from storage only after confirming the intended account.
        let mut picked = None;
        for (id, instance, name) in &self.friend.accounts {
            row(ui, 8.);
            let r = row(ui, 60.);
            let click = hit_id(ui, ui.id().with(("saved-account", id)), r, name, enabled);
            surface(ui, r, 10, tint(PANEL, &click), Stroke::new(1_f32, BORDER));
            glyph(
                ui,
                r.left_center() + vec2(27., 0.),
                Icon::UserRound,
                22.,
                LIGHT,
            );
            truncate(
                ui,
                at(r.left() + 52., r.top(), r.width() - 163., r.height()),
                &format!("{name}  ·  {instance}"),
                medium(16.),
                WHITE,
                Align::Min,
            );
            end(
                ui,
                r.right_center() - vec2(15., 0.),
                "Use account",
                medium(15.),
                LIGHT,
            );
            focus(ui, &click);
            if enabled && click.clicked() {
                picked = Some((id.clone(), name.clone()));
            }
        }
        if let Some((id, name)) = picked {
            self.reusable(id, name);
        }
        Ok(())
    }
    fn management_actions(&mut self, ui: &mut Ui, enabled: bool) -> Result<()> {
        if !self.standalone() && (self.friend.matching() || self.friend.session.is_none()) {
            let connected = self.friend.session.is_some();
            let compact = ui.ctx().content_rect().height() < 640.;
            let r = row(ui, if compact { 76. } else { 94. });
            panel(ui, r);
            let x = r.left() + 17.;
            left(
                ui,
                pos2(x, r.center().y - if compact { 15. } else { 20. }),
                if connected {
                    "Managed by your server"
                } else {
                    "No connection"
                },
                bold(18.),
                WHITE,
            );
            let hint = if !connected {
                "Connect before checking or repairing files.".into()
            } else if let Some(version) = self.friend.info["clientModpack"]["serverVersion"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
            {
                format!("Paired pack {version}  ·  Check or repair in Modpack.")
            } else {
                "Check or repair files in the Modpack tab.".into()
            };
            let area = at(x, r.center().y + 1., r.width() - 208., 26.);
            truncate(ui, area, &hint, regular(15.), DIM, Align::Min);
            ui.interact(area, ui.id().with("paired-version"), egui::Sense::hover())
                .on_hover_text(hint);
            let paired = self.friend.paired();
            if pack_button(
                ui,
                at(r.right() - 179., r.center().y - 21., 162., 42.),
                if connected {
                    "Open Modpack"
                } else if paired {
                    "Reconnect"
                } else {
                    "Add invite"
                },
                true,
                enabled,
            ) {
                if connected {
                    self.content.pack_tab = self.friend.managed;
                    self.go(Page::Mods)
                } else if paired {
                    self.reconnect()
                } else {
                    self.profile_tab = ProfileTab::Connection;
                }
            }
            return Ok(());
        }
        let compact = ui.ctx().content_rect().height() < 640.;
        let r = row(ui, if compact { 108. } else { 130. });
        panel(ui, r);
        let a = r.shrink2(vec2(18., if compact { 11. } else { 18. }));
        left(
            ui,
            a.left_top() + vec2(0., 14.),
            if self.standalone() {
                "Installation"
            } else {
                "Game files"
            },
            bold(18.),
            WHITE,
        );
        let target = if self.standalone() {
            self.friend
                .config
                .standalone_runtime
                .clone()
                .context("Missing Minecraft version")
        } else {
            management::required_runtime(&self.friend.info)
        };
        let rt = match target {
            Ok(rt) => rt,
            Err(e) => {
                paragraph(
                    ui,
                    at(a.left(), a.top() + 38., a.width(), 58.),
                    &e.to_string(),
                    regular(15.),
                    ERROR,
                    21.,
                    false,
                );
                return Ok(());
            }
        };
        let (state, ink) = match self.friend.files {
            GameFiles::Ready => ("Ready", GOOD),
            GameFiles::Repair => ("Repair needed", WARN),
            GameFiles::Missing => ("Download needed", WARN),
        };
        end(
            ui,
            a.right_top() + vec2(0., 14.),
            format!("Minecraft {}  ·  {state}", rt.minecraft_version),
            medium(16.),
            ink,
        );
        let y = a.bottom() - 41.;
        let x = a.left();
        if pack_button(ui, at(x, y, 118., 41.), "Check files", false, enabled) {
            self.inspect_client(rt.clone())?;
        }
        if pack_button(
            ui,
            at(x + 130., y, 143., 41.),
            if self.friend.files != GameFiles::Missing {
                "Repair files"
            } else {
                "Get Minecraft"
            },
            true,
            enabled,
        ) {
            self.download_game(rt.clone(), false)?;
        }
        if ActionStyle::Stop.button(
            ui,
            at(a.right() - 220., y, 220., 41.),
            None,
            "Re-download all files",
            enabled,
            15.,
        ) {
            self.confirm(
                crate::desktop::Confirmation::Destructive,
                "Re-download client files",
                "Replace this version, libraries and assets? Your worlds, mods and settings stay.",
                "Re-download",
                move |app| app.download_game(rt, true),
            );
        }
        Ok(())
    }
    fn download_preferences(&mut self, ui: &mut Ui, enabled: bool) -> Result<()> {
        if self.friend.session.is_none()
            || self.friend.matching() && self.friend.info["clientModpack"]["status"] != "ready"
        {
            return Ok(());
        }
        let compact = ui.ctx().content_rect().height() < 640.;
        let r = row(ui, if compact { 76. } else { 88. });
        panel(ui, r);
        let a = r.shrink2(vec2(18., if compact { 12. } else { 18. }));
        left(
            ui,
            a.left_top() + vec2(0., 13.),
            "Shared file downloads",
            bold(19.),
            WHITE,
        );
        let source = self.friend.source();
        let publisher = self.friend.publisher();
        let hint = if !self.friend.direct_allowed() {
            end(
                ui,
                a.right_center(),
                format!("{publisher} only"),
                medium(16.),
                MUTED,
            );
            if !management::server_downloads_allowed(&self.friend.info) || !self.friend.matching() {
                "Direct downloads are off for this server."
            } else if self.friend.info.get("clientPackDownload").is_none() {
                "Update the host launcher to share the client pack."
            } else {
                "The host has no saved client pack."
            }
        } else {
            let labels = [publisher, "Server"];
            let current = usize::from(source == Source::Server);
            let field = at(a.right() - 206., a.top() + 5., 206., 42.);
            if let Some(chosen) = select_box(ui, field, labels[current], &labels, enabled, 16.)
                && chosen != current
            {
                self.switch_source()?;
            }
            if self.friend.matching() && self.friend.source() == Source::Server {
                "Missing files come from the publisher."
            } else if self.friend.source() == Source::Modrinth {
                "Your host also allows direct downloads."
            } else {
                "Shared files come directly from your server."
            }
        };
        let note = at(a.left(), a.bottom() - 19., a.width() - 222., 24.);
        truncate(ui, note, hint, regular(15.), MUTED, Align::Min);
        ui.interact(note, ui.id().with("source-note"), egui::Sense::hover())
            .on_hover_text(hint);
        Ok(())
    }
    fn invite_settings(&mut self, ui: &mut Ui, enabled: bool) -> Result<()> {
        let address = match (
            self.friend
                .config
                .extra
                .get("serverIp")
                .and_then(Value::as_str),
            self.friend.config.extra.get("serverPort"),
        ) {
            (Some(host), Some(port)) => {
                let p = port
                    .as_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| port.to_string());
                if host.contains(':') {
                    format!("[{host}]:{p}")
                } else {
                    format!("{host}:{p}")
                }
            }
            _ => "—".into(),
        };

        let connected = self.friend.session.is_some();
        let paired = self.friend.paired() || connected;
        let editing = self.friend.editing_invite || !connected;
        let r = row(ui, if editing { 183. } else { 105. });
        panel(ui, r);
        let a = r.shrink(18.);
        let status = if connected {
            "Connected"
        } else if paired {
            "Disconnected"
        } else {
            "No invite"
        };
        let ink = if connected { GOOD } else { WARN };
        let title = self.friend.info["serverInfo"]["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(if paired {
                "Saved server"
            } else {
                "Server invite"
            });
        let header = at(
            a.left(),
            a.top(),
            a.width() - if connected { 308. } else { 150. },
            30.,
        );
        truncate(ui, header, title, bold(20.), WHITE, Align::Min);
        ui.interact(header, ui.id().with("invite-title"), egui::Sense::hover())
            .on_hover_text(title);
        let issue = if editing {
            self.edit_invite(ui, a, enabled, paired)?
        } else {
            None
        };
        let status_line = if let Some(message) = issue {
            message.to_owned()
        } else if paired {
            format!("{status}  ·  {address}")
        } else {
            "Paste the invite from your host".to_string()
        };
        let line = at(header.left(), header.bottom() + 5., header.width(), 30.);
        truncate(
            ui,
            line,
            &status_line,
            regular(15.),
            if issue.is_some() {
                ERROR
            } else if paired {
                ink
            } else {
                DIM
            },
            Align::Min,
        );
        ui.interact(line, ui.id().with("invite-status"), egui::Sense::hover())
            .on_hover_text(status_line);
        if paired
            && ActionStyle::Secondary.button(
                ui,
                at(a.right() - 136., a.top() + 9., 136., 42.),
                Some(Icon::RefreshCw),
                if connected { "Refresh" } else { "Reconnect" },
                enabled,
                15.,
            )
        {
            self.reconnect();
            return Ok(());
        }
        if connected
            && ActionStyle::Quiet.button(
                ui,
                at(a.right() - 290., a.top() + 9., 146., 42.),
                Some(Icon::Link),
                if editing { "Cancel" } else { "Change invite" },
                enabled,
                15.,
            )
        {
            self.friend.editing_invite = !editing;
            self.friend.invite.clear();
            return Ok(());
        }
        Ok(())
    }

    fn edit_invite(
        &mut self,
        ui: &mut Ui,
        a: Rect,
        enabled: bool,
        paired: bool,
    ) -> Result<Option<&'static str>> {
        rule(ui, a.left(), a.top() + 83., a.width(), BORDER);
        let rect = at(a.left(), a.bottom() - 43., a.width() - 165., 43.);
        let edit = Entry {
            fill: DARK,
            border: BORDER,
            password: true,
            enabled,
            px: 16.,
            ..Default::default()
        };
        let response = edit.text(
            ui,
            rect,
            &mut self.friend.invite,
            if paired {
                "Paste the new invite link"
            } else {
                "Invite link"
            },
        );
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let invite = parse_player_invite(&self.friend.invite);
        let ready = enabled && invite.is_ok();
        let clicked = pack_button(
            ui,
            at(rect.right() + 12., rect.top(), 153., 43.),
            if paired { "Test & update" } else { "Connect" },
            true,
            ready,
        );
        match invite {
            Ok(link) if ready && (clicked || enter) => self.change_invite(link)?,
            Err(message) if !self.friend.invite.trim().is_empty() => return Ok(Some(message)),
            _ => {}
        }
        Ok(None)
    }
}
