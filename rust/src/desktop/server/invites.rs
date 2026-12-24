//! An invite becomes usable as soon as the sharing service starts. Creating
//! or rotating a link without starting the service is an advanced action.
use super::*;
use egui::{Stroke, pos2};

impl Desktop {
    pub(super) fn host_invites(&mut self, ui: &mut Ui, hosting: bool, active: bool) -> Result<()> {
        let pairing_first = self.needs_invite_pairing();
        if pairing_first {
            self.pairing_ui(ui)?;
            row(ui, 14.);
        }
        let id = self.id();
        let enabled = !self.busy();
        let blocked = self.server.managed && active;
        let local = self.server.config.network_access == "loopback";
        let port = self.server.config.management_port;
        let head = row(ui, 100.);
        surface(ui, head, 13, PANEL, Stroke::new(1_f32, LINE));
        let a = head.shrink2(vec2(20., 16.));
        let summary = if hosting {
            let n = self.hub.peers(&id);
            format!("Sharing on  ·  {n} connected")
        } else {
            "Invite players".to_string()
        };
        let p = a.left_top() + vec2(0., 14.);
        left(
            ui,
            p,
            summary,
            bold(20.),
            if hosting { GOOD } else { WHITE },
        );
        let scope = if local {
            "This PC only"
        } else {
            "Network access"
        };
        let line = if local {
            "Only players on this computer can connect.".to_owned()
        } else if pairing_first {
            "Pair a client pack so players can install it.".to_owned()
        } else if hosting {
            "Only send the link to people you trust.".to_owned()
        } else {
            "Invited players can connect and download shared files.".to_owned()
        };
        let note = at(a.left(), a.top() + 35., a.width() - 200., 34.);
        truncate(ui, note, &line, regular(15.), DIM, Align::Min);
        ui.interact(note, ui.id().with("invite-scope"), egui::Sense::hover())
            .on_hover_text(line);
        let style = if hosting {
            ActionStyle::Stop
        } else if pairing_first {
            ActionStyle::Secondary
        } else {
            ActionStyle::Primary
        };
        if style.button(
            ui,
            at(a.right() - 175., a.center().y - 23., 175., 46.),
            Some(if hosting {
                Icon::CircleStop
            } else {
                Icon::Link
            }),
            if hosting {
                "Stop sharing"
            } else {
                "Start sharing"
            },
            enabled,
            16.,
        ) {
            if self.server.dashboard_dirty {
                self.persist_dashboard()?;
            }
            self.run(
                if hosting {
                    "Stopping sharing"
                } else {
                    "Starting sharing"
                },
                move |hub, _| {
                    if hosting {
                        hub.stop_host(&id)
                    } else {
                        hub.start_host(&id)
                    }
                },
                move |app, _| {
                    app.server.invite = None;
                    app.server.copied = None;
                    app.log(
                        if hosting {
                            "Stopped sharing files"
                        } else {
                            "Started sharing files"
                        }
                        .into(),
                        false,
                    );
                    Ok(())
                },
            );
            return Ok(());
        }
        self.read_invite()?;
        let state = self.server.invite.as_ref().context("Invite unavailable")?;
        let exists = state.exists;
        if let Some(link) = &state.link {
            row(ui, 12.);
            let strip = row(ui, 74.);
            surface(ui, strip, 12, DARK, Stroke::new(1_f32, BORDER));
            let a = strip.shrink2(vec2(18., 14.));
            let redacted = link
                .split_once(['#', '?'])
                .map_or("Invite link", |(url, _)| url);
            glyph(ui, a.left_center() + vec2(12., 0.), Icon::Link, 21., LIGHT);
            let label = at(a.left() + 34., a.top(), a.width() - 228., a.height());
            let address = at(label.left(), label.top(), label.width(), 22.);
            truncate(ui, address, redacted, regular(16.), WHITE, Align::Min);
            left(
                ui,
                label.left_bottom() - vec2(0., 10.),
                "Copied links include the invite key",
                regular(14.),
                DIM,
            );
            ui.interact(label, ui.id().with("invite-link"), egui::Sense::hover())
                .on_hover_text(redacted);
            let copied = self
                .server
                .copied
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
            let style = if hosting && !pairing_first {
                ActionStyle::Primary
            } else {
                ActionStyle::Secondary
            };
            if style.button(
                ui,
                at(a.right() - 179., a.center().y - 22., 179., 44.),
                Some(if copied { Icon::Check } else { Icon::Copy }),
                if copied {
                    "Copied"
                } else if hosting {
                    "Copy invite"
                } else {
                    "Copy saved link"
                },
                enabled,
                16.,
            ) {
                ui.ctx().copy_text(link.to_owned());
                self.server.copied = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_secs(2));
            }
        } else if exists {
            let warning = row(ui, 51.);
            left(
                ui,
                warning.left_center(),
                "Link unavailable. Check the invite settings.",
                medium(16.),
                WARN,
            );
        }
        if !pairing_first && self.has_invite_pack() {
            row(ui, 14.);
            self.pairing_ui(ui)?;
        }
        row(ui, 14.);
        let r = row(ui, 52.);
        let open = self.server.invite_settings;
        let toggle = hit(ui, r, "Invite settings", true);
        surface(ui, r, 11, tint(PANEL, &toggle), Stroke::new(1_f32, BORDER));
        glyph(
            ui,
            r.left_center() + vec2(28., 0.),
            Icon::SlidersHorizontal,
            20.,
            DIM,
        );
        left(
            ui,
            r.left_center() + vec2(51., 0.),
            "Invite settings",
            medium(16.),
            WHITE,
        );
        let text = format!("{scope}  ·  Port {port}");
        end(
            ui,
            r.right_center() - vec2(53., 0.),
            text,
            regular(14.),
            MUTED,
        );
        glyph(
            ui,
            r.right_center() - vec2(25., 0.),
            if open {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            },
            20.,
            DIM,
        );
        focus(ui, &toggle);
        if toggle.clicked() {
            self.server.invite_settings = !open;
        }
        if self.server.invite_settings {
            self.invite_options(ui, hosting, blocked, exists)?;
        }
        Ok(())
    }

    fn read_invite(&mut self) -> Result<()> {
        let id = self.id();
        let port = self.server.config.management_port;
        if self.server.invite.as_ref().is_none_or(|cache| {
            cache.port != port || cache.checked.elapsed() >= Duration::from_secs(30)
        }) {
            let exists = self.hub.has_invite(&id)?;
            let link = if exists {
                let host = control::invite_host(&self.server.config);
                match self.hub.invite(&id, &host) {
                    Ok(link) => Some(link),
                    Err(error) => {
                        self.error(error);
                        None
                    }
                }
            } else {
                None
            };
            self.server.invite = Some(InviteState {
                checked: Instant::now(),
                port,
                exists,
                link,
            });
        }

        Ok(())
    }

    fn invite_options(
        &mut self,
        ui: &mut Ui,
        hosting: bool,
        blocked: bool,
        exists: bool,
    ) -> Result<()> {
        let id = self.id();
        let enabled = !self.busy();
        if blocked {
            ui.colored_label(DIM, "Stop the server to change the port, address or key.");
        }
        let settings = row(ui, 77.);
        let y = settings.top() + 18.;
        let x = settings.left() + 6.;
        left(ui, pos2(x, y + 20.), "Port", medium(16.), DIM);
        let port = Entry {
            px: 16.,
            padding: 8.,
            centered: true,
            enabled: !hosting && enabled && !blocked,
            ..Default::default()
        }
        .number(
            ui,
            at(x + 48., y, 95., 40.),
            &mut self.server.config.management_port,
            1..=65535,
        );
        let auto = check(
            ui,
            at(x + 164., y, settings.width() - 353., 40.),
            &mut self.server.config.auto_start_management,
            "Start sharing with the app",
            enabled,
            15.,
        );
        self.save_control_edits([port, auto])?;
        let button = at(settings.right() - 176., y, 176., 41.);
        if ActionStyle::Secondary.button(
            ui,
            button,
            Some(if exists { Icon::RotateCcw } else { Icon::Link }),
            if exists {
                "Regenerate link"
            } else {
                "Create link only"
            },
            enabled && !blocked,
            15.,
        ) {
            // A saved invite may outlive the cached URL, even when URL generation failed.
            let replacing = exists || self.hub.has_invite(&id)?;
            let rotate = move |app: &mut Self| {
                app.run(
                    "Creating invite",
                    move |hub, _| hub.rotate(&id),
                    |app, _| {
                        app.server.invite = None;
                        app.server.copied = None;
                        app.notify("New invite created.");
                        Ok(())
                    },
                );
                Ok(())
            };
            if replacing {
                self.confirm(
                    crate::desktop::Confirmation::Destructive,
                    "Regenerate invite",
                    "The old link will stop working. Send the new one to everyone who uses this server.",
                    "Regenerate",
                    rotate,
                );
            } else {
                rotate(self)?;
            }
        }

        let host = row(ui, 92.);
        let p = host.min;
        left(
            ui,
            p + vec2(0., 13.),
            "Custom address (optional)",
            medium(16.),
            DIM,
        );
        let field = at(p.x, p.y + 37., host.width() - 137., 42.);
        let edit = Entry {
            fill: DARK,
            border: BORDER,
            px: 16.,
            padding: 10.,
            enabled: enabled && !blocked,
            ..Default::default()
        }
        .text(ui, field, &mut self.server.host, "mc.example.com");
        let dirty = self.server.config.management_invite_host != self.server.host.trim();
        if ActionStyle::Secondary.button(
            ui,
            at(host.right() - 125., field.top(), 125., 42.),
            None,
            "Save",
            enabled && dirty && !blocked,
            15.,
        ) || (enabled
            && !blocked
            && dirty
            && edit.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter)))
        {
            self.save_server(false)?;
        }
        Ok(())
    }
}
