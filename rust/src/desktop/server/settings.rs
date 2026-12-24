use super::*;
use egui::{Align, Rect, Stroke, pos2};
mod editor;
mod versions;
pub(super) use editor::Editor;
pub(in crate::desktop) use versions::VersionChoices;
pub(super) use versions::Versions;

const BG: Color32 = PANEL;
const OUTLINE: Color32 = BORDER;
const HEAD: Color32 = DARK;
const LIGHT: Color32 = MUTED;
const CARD_H: f32 = 41.97;

fn setting(ui: &mut Ui, banner: &'static str, title: &str, height: f32) -> Rect {
    let r = row(ui, height);
    let danger = title == "Instance Management";
    let border = if danger { rgb(0x663438) } else { OUTLINE };
    surface(ui, r, 10, BG, Stroke::new(1_f32, border));
    let head = at(r.left() + 1., r.top() + 1., r.width() - 2., CARD_H - 1.);
    let color = if danger { rgb(0x32272d) } else { HEAD };
    surface(ui, head, 5, color, Stroke::NONE);
    surface(
        ui,
        at(head.left(), head.bottom() - 6., head.width(), 5.),
        0,
        color,
        Stroke::NONE,
    );
    rule(
        ui,
        head.left(),
        head.bottom() - 1.,
        head.width(),
        if danger { border } else { LINE },
    );
    emoji(ui, head.left_center() + vec2(22., 0.), banner, 17.);
    left(
        ui,
        head.left_center() + vec2(41., 0.),
        title,
        medium(16.),
        TEXT,
    );
    row(ui, 8.);
    at(
        r.left() + 13.,
        head.bottom() + 8.,
        r.width() - 26.,
        r.height() - CARD_H - 17.,
    )
}

fn small_input(enabled: bool) -> Entry {
    Entry {
        fill: DARK,
        border: LINE,
        px: 15.,
        radius: 7,
        padding: 7.,
        enabled,
        ..Default::default()
    }
}

impl Desktop {
    pub(in crate::desktop::server) fn server_settings(&mut self, ui: &mut Ui) -> Result<()> {
        let item = self.selected()?.clone();
        let active = self.hub.active(&item.id);
        let enabled = !self.busy();
        section(ui, content_width(ui), 16., |ui| -> Result<()> {
            self.profile_tabs(
                ui,
                [
                    (ProfileTab::Overview, "Overview"),
                    (ProfileTab::Versions, "Versions"),
                    (ProfileTab::Properties, "Properties"),
                    (ProfileTab::Remove, "Reset & remove"),
                ],
            );
            match self.profile_tab {
                ProfileTab::Overview => {
                    self.instance_folder(ui, &item);
                    row(ui, 14.);
                    self.server_overview(ui, &item, enabled && !active);
                    self.player_downloads(ui, enabled)?;
                    self.restart_settings(ui, enabled)?;
                    return Ok(());
                }
                ProfileTab::Versions => return self.version_settings(ui, active),
                ProfileTab::Properties => return self.property_editor(ui, &item, enabled, active),
                ProfileTab::Remove => {}
                _ => unreachable!(),
            }
            let r = row(ui, 101.);
            surface(ui, r, 11, PANEL, Stroke::new(1_f32, BORDER));
            let area = r.shrink(18.);
            left(
                ui,
                area.left_top() + vec2(0., 12.),
                "World",
                bold(18.),
                WHITE,
            );
            left(
                ui,
                area.left_top() + vec2(0., 46.),
                if active {
                    "Stop the server first."
                } else {
                    "Back up this world and generate a new one."
                },
                regular(15.),
                DIM,
            );
            if ActionStyle::Stop.button(
                ui,
                at(area.right() - 165., area.center().y - 20., 165., 40.),
                None,
                "Reset world",
                enabled && !active,
                16.,
            ) {
                let id = item.id.clone();
                self.confirm(crate::desktop::Confirmation::Protected,
                    "Reset this world?",
                    "The current world will be backed up and deleted. A new world will generate when the server starts.",
                    "Back up and reset",
                    move |app| {
                        ensure!(
                            app.id() == id && !app.hub.active(&id),
                            "Stop the server before deleting its world"
                        );
                        app.run(
                            "Backing up and deleting the world",
                            move |hub, job| {
                                ensure!(
                                    !hub.active(&id),
                                    "Stop the server before deleting its world"
                                );
                                crate::backup::delete_world(&hub.server(&id)?, &job)
                            },
                            |app, b| {
                                app.notify(format!("World deleted. Saved {}", b.name));
                                Ok(())
                            },
                        );
                        Ok(())
                    },
                );
            }
            let hosted = active || self.hub.hosting(&item.id);
            row(ui, 15.);
            self.remove_options(ui, &item, enabled && !hosted);
            row(ui, 32.);
            Ok(())
        })
    }

    fn server_overview(&mut self, ui: &mut Ui, item: &Instance, ready: bool) {
        let inner = setting(ui, "🗄️", "Server overview", 119.);
        let config = &self.server.config;
        let loader = match (&config.loader, &config.loader_version) {
            (Some(loader), Some(build)) if !build.is_empty() => {
                format!("{} {build}", loader_title(loader))
            }
            (Some(loader), _) => loader_title(loader).into(),
            _ if config.version.is_some() => "Vanilla".into(),
            _ => "—".into(),
        };
        let java = self
            .server
            .java
            .as_ref()
            .map(|(major, path)| (*major, path.is_none()));
        let w = inner.width();
        let step = (w - 218.) * 0.5;
        for (index, (title, value)) in [
            ("Minecraft", config.version.as_deref().unwrap_or("—").into()),
            ("Loader", loader),
            (
                "Runtime",
                java.map_or_else(|| "—".into(), |(v, _)| format!("Java {v}")),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let x = inner.left() + step * index as f32;
            left(
                ui,
                egui::pos2(x, inner.top() + 11.),
                title,
                regular(14.),
                MUTED,
            );
            let r = at(
                x,
                inner.top() + 24.,
                if index == 2 { 85. } else { step - 10. },
                30.,
            );
            truncate(ui, r, &value, medium(16.), WHITE, Align::Min);
            ui.interact(
                r,
                ui.id().with(("runtime-info", title)),
                egui::Sense::hover(),
            )
            .on_hover_text(value);
        }
        if let Some((major, true)) = java
            && pack_button(
                ui,
                at(inner.right() - 136., inner.top() + 11., 136., 38.),
                "Download Java",
                false,
                ready,
            )
        {
            let id = item.id.clone();
            self.run(
                "Downloading Java",
                move |hub, job| {
                    let root = hub.server(&id)?;
                    let path = install::ensure_java(&root, major, &hub.web, &job)?;
                    install::finish_java(&root, &path, &job);
                    Ok(path)
                },
                |app, path| {
                    if let Some((_, slot)) = &mut app.server.java {
                        *slot = Some(path);
                    }
                    app.notify("Java installed.");
                    Ok(())
                },
            );
        }
    }

    fn player_downloads(&mut self, ui: &mut Ui, enabled: bool) -> Result<()> {
        let mut direct = self.server.config.allow_server_downloads;
        let r = row(ui, 75.);
        surface(ui, r, 10, BG, Stroke::new(1_f32, OUTLINE));
        let changed = check(
            ui,
            at(r.left() + 16., r.top() + 6., r.width() - 32., 32.),
            &mut direct,
            "Allow downloads from this server",
            enabled,
            16.,
        )
        .changed();
        let detail = if direct {
            "Invited players can download shared mods, shaders and resource packs here."
        } else {
            "Players need a Modrinth match or a local copy. Modpack downloads stay separate."
        };
        left(
            ui,
            r.left_top() + vec2(39., 51.),
            detail,
            regular(14.),
            MUTED,
        );
        row(ui, 8.);
        if changed {
            self.set_server_downloads(direct)?;
        }
        Ok(())
    }

    pub(in crate::desktop) fn set_server_downloads(&mut self, direct: bool) -> Result<()> {
        let id = self.id();
        let mut saved = Server::load(&self.hub.server(&id)?)?;
        // Publish just this setting. Never save the drafts in the other editors.
        ensure!(
            saved.stamp == self.server.config.stamp,
            "Server settings changed. Reopen Server settings."
        );
        saved.allow_server_downloads = direct;
        let next = self.hub.save(&id, &saved, None)?;
        self.server.config.stamp = next.stamp;
        self.server.config.content_revision = next.content_revision;
        self.server.config.damaged = false;
        self.server.config.allow_server_downloads = next.allow_server_downloads;
        Ok(())
    }

    fn restart_settings(&mut self, ui: &mut Ui, enabled: bool) -> Result<()> {
        let old = self.server.config.auto_restart.clone();
        let mut restart = old.clone();
        let r = row(ui, if old.enabled { 119. } else { 61. });
        surface(ui, r, 10, BG, Stroke::new(1_f32, OUTLINE));
        let area = r.shrink(16.);
        check(
            ui,
            at(area.left(), area.top(), 308., 29.),
            &mut restart.enabled,
            "Auto-restart server on crash",
            enabled,
            16.,
        );
        if old.enabled {
            let step = area.width() * 0.5;
            for (i, (label, v, max)) in [
                ("Delay in seconds", &mut restart.delay, 3600),
                ("Crash limit", &mut restart.max_crashes, 100),
            ]
            .into_iter()
            .enumerate()
            {
                let cy = area.top() + 63.;
                let x = area.left() + i as f32 * step;
                left(ui, pos2(x, cy), label, regular(15.), DIM);
                small_input(enabled && restart.enabled).number(
                    ui,
                    at(x + step - 103., cy - 17., 83., 34.),
                    v,
                    1..=max,
                );
            }
        }
        if (old.enabled, old.delay, old.max_crashes)
            != (restart.enabled, restart.delay, restart.max_crashes)
        {
            let mut cfg = self.server.config.clone();
            cfg.auto_restart = restart;
            self.server.config = self.hub.save(&self.id(), &cfg, None)?;
        }
        Ok(())
    }
}
