use super::*;
use egui::{Stroke, pos2};

const SAVING: &str = "Setting Up Client...";

impl Wizard {
    fn player(&self) -> Result<&crate::auth::Account> {
        self.player
            .as_ref()
            .filter(|a| !a.due(chrono::Utc::now().timestamp()))
            .context("Sign in with Microsoft before connecting.")
    }
    pub(super) fn start_registration_log(&mut self) {
        self.connection_error = None;
        self.connection_log = vec![
            "Starting client setup...".into(),
            "Registering with management server...".into(),
        ];
    }
}

impl Desktop {
    pub(super) fn test_invite(&mut self, join: bool) -> Result<()> {
        self.setup.player()?;
        let invite = Invite::parse(&self.setup.invite)?;
        let name = crate::profile::valid_name(&self.setup.name)?;
        ensure!(
            name.len() <= 128,
            "Shorten the profile name to register with this server."
        );
        let folder = self.validate_destination(Kind::Client)?;
        self.setup.paired = None;
        self.setup.connection_error = None;
        self.setup.connection_log.clear();
        self.setup.connection_log.push(format!(
            "Testing connection to {}:{}...",
            invite.host, invite.port
        ));
        let pairing = Pairing {
            invite,
            name,
            folder,
        };
        self.run(
            "Testing connection",
            move |_, job| {
                let status = pairing.invite.test_connection(&job);
                job.check()?;
                Ok((pairing, status, job))
            },
            move |app, (pairing, result, job)| {
                // Only the explicit Join action may go on to registration.
                // A cancelled, edited or abandoned test cannot join a server.
                job.check()?;
                if app.page != Page::ClientSetup || !pairing.matches(&app.setup) {
                    return Ok(());
                }
                match result {
                    Ok(status) => {
                        app.setup
                            .connection_log
                            .push("Connection successful!".into());
                        if let Some(message) = status["message"].as_str() {
                            let message: String = message
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(300)
                                .collect();
                            app.setup.connection_log.push(format!(
                                "Server message: {}",
                                crate::diagnostics::scrub(&message)
                            ));
                        }
                        if let Some(clients) = status["clients"].as_u64() {
                            app.setup
                                .connection_log
                                .push(format!("Connected clients: {clients}"));
                        }
                        app.setup.paired = Some(pairing);
                        if join {
                            app.save_connection()?;
                        }
                    }
                    Err(error) => {
                        app.setup.connection_error =
                            Some("Can’t connect. Check the invite and try again.".into());
                        app.setup.connection_log.push(format!(
                            "Connection failed: {}",
                            crate::diagnostics::scrub(&error.to_string())
                        ));
                        app.setup
                            .connection_log
                            .push("Please check the server address and try again.".into());
                    }
                }
                if app.setup.connection_log.len() > 100 {
                    app.setup
                        .connection_log
                        .drain(..app.setup.connection_log.len() - 100);
                }
                Ok(())
            },
        );
        Ok(())
    }
    pub(super) fn save_connection(&mut self) -> Result<()> {
        let player = self.setup.player()?.clone();
        let pairing = self
            .setup
            .paired
            .as_ref()
            .context("Test the connection first")?;
        ensure!(
            pairing.matches(&self.setup),
            "Test the current connection first"
        );
        let invite = pairing.invite.clone();
        self.ensure_destination(Kind::Client)?;
        let mut instance = self.setup.folder_instance(Kind::Client)?;
        let root = instance.root()?;
        let expected = self.setup.client_stamp.clone();
        ensure!(
            crate::storage::fingerprint(&root.child(crate::profile::CLIENT_CONFIG)?)? == expected,
            "The client configuration changed. Reopen the folder first."
        );
        let mut data = self.profile.data.clone();
        data.register(instance.clone())?;
        data.validate()?;
        self.setup.start_registration_log();
        self.run(
            SAVING,
            move |hub, job| {
                ensure!(
                    !player.due(chrono::Utc::now().timestamp()),
                    "Sign in again to connect."
                );
                let mut session =
                    Session::register_with(&invite, &instance.id, &instance.name, &job)
                        .inspect_err(|error| {
                            job.report(format!("Registration failed: {error}"), 0, 2)
                        })?;
                job.report(
                    format!("Successfully registered as: {}", instance.name),
                    1,
                    2,
                );
                job.report("Saving client configuration...", 1, 2);
                if let Err(e) = job
                    .begin_commit()
                    .and_then(|_| player.save(&hub.profile, &instance.id))
                    .and_then(|_| session.remember_pairing(&root, &mut instance))
                    .and_then(|_| session.save_setup(&root, &expected))
                {
                    job.report(format!("Error: {e}"), 1, 2);
                    let _ = session.disconnect();
                    let _ = crate::auth::Account::clear(&hub.profile, &instance.id);
                    return Err(e);
                }
                Ok((session, instance))
            },
            |app, (session, mut instance)| {
                app.setup.remember_import(&mut instance);
                app.setup.record_created_folder(&mut instance);
                app.profile.edit(move |d| d.register(instance))?;
                app.reload_with(Some(session));
                Ok(())
            },
        );
        Ok(())
    }

    // Drain both while rendering and at completion. A registration can finish
    // between two frames, particularly when the server runs on the same PC.
    pub(in crate::desktop) fn update_registration_log(&mut self) -> bool {
        let Some(task) = self
            .task
            .as_ref()
            .filter(|task| self.page == Page::ClientSetup && task.label == SAVING)
        else {
            return false;
        };
        for step in task.job.take_steps() {
            self.setup
                .connection_log
                .push(crate::diagnostics::scrub(&step));
        }
        true
    }

    pub(in crate::desktop) fn showing_connection(&self) -> bool {
        self.page == Page::ClientSetup
            && self
                .task
                .as_ref()
                .is_some_and(|t| matches!(t.label.as_str(), SAVING | "Testing connection"))
    }
    pub(super) fn client_connection(&mut self, ui: &mut Ui) -> Result<()> {
        if let Some(height) = self.signin_height(true) {
            if let Some(r) = self.setup_panel(ui, "Join a server", height + 20.) {
                self.browser_prompt(ui, r, true);
            }
            return Ok(());
        }
        let busy = self.busy();
        let testing = self
            .task
            .as_ref()
            .is_some_and(|t| t.label == "Testing connection");
        let saving = self.update_registration_log();
        let details = !self.setup.connection_log.is_empty();
        let show = details && self.setup.connection_details;
        let import_h = if self.setup.player().is_ok() && !self.setup.existing {
            34.
        } else {
            0.
        };
        let Some(area) = self.setup_panel(
            ui,
            "Join a server",
            346. + import_h + if show { 179. } else { 0. },
        ) else {
            return Ok(());
        };
        let x = area.left();
        let y = area.top();
        let w = area.width();
        left(ui, pos2(x, y + 12.), "Invite link", medium(17.), WHITE);
        let field = at(x, y + 36., w, 48.);
        let input = Entry {
            fill: DARK,
            border: BORDER,
            radius: 9,
            padding: 12.,
            px: 16.,
            password: true,
            enabled: !busy,
            ..Default::default()
        };
        let response = input.edit(
            ui,
            field,
            egui::Id::new("setup-invite"),
            &mut self.setup.invite,
            "Paste the invite from your host",
        );
        if self.setup.focus_invite && !busy {
            response.request_focus();
            self.setup.focus_invite = false;
        }
        if response.changed() {
            self.setup.paired = None;
            self.setup.connection_log.clear();
            self.setup.connection_error = None;
            self.setup.connection_details = false;
            self.setup.invitation_edited = true;
        }
        let invite = friend::parse_player_invite(&self.setup.invite);
        let paired = self
            .setup
            .paired
            .as_ref()
            .is_some_and(|p| p.matches(&self.setup));
        let (message, ink) = if saving {
            ("Saving the client connection…".to_string(), LIGHT)
        } else if testing {
            ("Checking the host…".to_string(), LIGHT)
        } else if let Some(problem) = &self.setup.connection_error {
            (problem.clone(), ERROR)
        } else if let Ok(host) = &invite {
            let prefix = if paired { "Connected" } else { "Host" };
            (
                format!("{prefix}  ·  {}:{}", host.host, host.port),
                if paired { GOOD } else { DIM },
            )
        } else if self.setup.invitation_edited
            && let Err(issue) = &invite
        {
            (issue.to_string(), ERROR)
        } else {
            (String::new(), DIM)
        };
        let info = at(x, y + 88., w - if details { 150. } else { 0. }, 36.);
        truncate(ui, info, &message, regular(15.), ink, Align::Min);
        ui.interact(info, ui.id().with("setup-host"), egui::Sense::hover())
            .on_hover_text(message);
        if details
            && ActionStyle::Quiet.button(
                ui,
                at(area.right() - 145., info.top(), 145., 36.),
                Some(if show {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                }),
                if show { "Hide details" } else { "Show details" },
                true,
                14.,
            )
        {
            self.setup.connection_details = !show;
        }
        rule(ui, x, y + 129., w, BORDER);
        if self.destination_fields(ui, at(x, y + 144., w, 96.), Kind::Client) {
            return Ok(());
        }
        let valid = invite.is_ok() && !busy && self.setup.destination().is_ok();
        if import_h > 0. {
            self.setup.import_check(ui, at(x, y + 241., w, 33.), !busy);
        }
        let test = at(x, y + 256. + import_h, 166., 50.);
        let join = at(x + 178., test.top(), w - 178., test.height());
        if self.setup.player().is_err() {
            let saved = self.setup.suggested_player.clone();
            let ms = if saved.is_some() {
                join
            } else {
                at(x, test.top(), w, test.height())
            };
            if scene::cta(ui, ms, Icon::KeyRound, "Sign in with Microsoft", !busy, 17.) {
                self.sign_in();
            }
            if let Some((id, name)) = saved
                && pack_button(ui, test, "Use saved account", false, !busy)
            {
                self.reusable(id, name);
            }
            return Ok(());
        }
        let (test_only, save) = if (testing || saving)
            && let Some(task) = &self.task
        {
            if !task.job.committing() {
                let cancellable = task.job.check().is_ok();
                if pack_button(
                    ui,
                    test,
                    if cancellable {
                        "Cancel"
                    } else {
                        "Cancelling…"
                    },
                    false,
                    cancellable,
                ) {
                    task.job.request_cancel();
                }
            }
            (false, false)
        } else {
            (
                ActionStyle::Secondary.button(
                    ui,
                    test,
                    None,
                    if paired {
                        "Test again"
                    } else {
                        "Test connection"
                    },
                    valid,
                    16.,
                ),
                ActionStyle::Primary.button(
                    ui,
                    join,
                    Some(Icon::ArrowRight),
                    "Join server",
                    valid,
                    17.,
                ),
            )
        };
        if show {
            let box_rect = at(x, join.bottom() + 14., w, 165.);
            surface(ui, box_rect, 10, DARK, Stroke::new(1_f32, BORDER));
            let rect = box_rect.shrink(12.);
            child(ui, rect, "connection-log", |ui| {
                ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .max_height(rect.height())
                    .show(ui, |ui| {
                        for line in &self.setup.connection_log {
                            let font = egui::FontId::monospace(14.);
                            let h = lines_height(ui, ui.available_width(), line, font.clone(), 21.);
                            let r = row(ui, h + 4.);
                            paragraph(ui, r, line, font, DIM, 21., false);
                        }
                    });
            });
        }
        if test_only {
            self.test_invite(false)?;
        }
        if save || (valid && response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
        {
            if paired {
                self.save_connection()?;
            } else {
                self.test_invite(true)?;
            }
        }
        Ok(())
    }
}
