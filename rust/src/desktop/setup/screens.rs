use super::*;

impl Desktop {
    pub(super) fn welcome(&mut self, ui: &mut Ui) {
        self.welcome_choices(ui, false);
    }

    pub(super) fn method(&mut self, ui: &mut Ui) {
        self.welcome_choices(ui, true);
    }

    fn welcome_choices(&mut self, ui: &mut Ui, server_only: bool) {
        let s = scene::scale(ui);
        let enabled = !self.busy();
        let choices: &[(Icon, &str, &str, Page)] = if server_only {
            &[
                (
                    Icon::Server,
                    "Create a server",
                    "Start a vanilla or modded world",
                    Page::Custom,
                ),
                (
                    Icon::Box,
                    "Install a modpack",
                    "Modrinth, GitHub or a local file",
                    Page::PackSetup,
                ),
                (
                    Icon::FolderOpen,
                    "Open existing server",
                    "Choose a server folder on this PC",
                    Page::Method,
                ),
            ]
        } else {
            &[
                (
                    Icon::Gamepad2,
                    "Play Minecraft",
                    "Choose a world or server in Minecraft",
                    Page::Standalone,
                ),
                (
                    Icon::Network,
                    "Join a server",
                    "Use a Core Launcher invite",
                    Page::ClientSetup,
                ),
                (
                    Icon::Server,
                    "Set up a server",
                    "Host a world with or without a modpack",
                    Page::Method,
                ),
            ]
        };
        let import = !server_only && self.instance.is_none() && self.legacy_source.is_some();
        let previous = if server_only {
            self.previous_height()
        } else if import {
            55.
        } else {
            0.
        };
        let alert = self.launch_notice_height();
        let back = self.instance.is_some() || server_only;
        let offset = if back { 54. * s } else { 0. };
        let row_height = (105. * s).clamp(69., 112.);
        let height = 126. * s + offset + row_height * choices.len() as f32 + previous + alert + 18.;
        let extended = alert > 0.;
        let r = scene::stage(
            ui,
            if extended {
                1040.
            } else {
                (690. * s).max(466.)
            },
            height,
        );
        let x = r.left();
        if back && scene::back(ui, at(x, r.top(), r.width(), offset), "Back", enabled) {
            self.back_from_setup();
            return;
        }
        let top = r.top() + offset;
        scene::title(
            ui,
            at(x, top, r.width(), 106. * s),
            if server_only {
                "Set up a server"
            } else {
                "Play or host"
            },
            80. * s,
        );
        self.launch_notice(ui, r.translate(vec2(0., top - r.top() + 126. * s - 81.6)));
        let group = at(
            x,
            top + 126. * s + alert,
            r.width().min((690. * s).max(466.)),
            row_height * choices.len() as f32,
        );
        scene::glass(ui, group, 23);
        for (i, &(icon, label, description, page)) in choices.iter().enumerate() {
            let line = at(
                x,
                group.top() + i as f32 * row_height,
                group.width(),
                row_height,
            );
            if i > 0 {
                rule(
                    ui,
                    line.left() + 20.,
                    line.top(),
                    line.width() - 40.,
                    Color32::from_white_alpha(48),
                );
            }
            if scene::option(ui, line, icon, label, description, enabled) {
                if page == Page::Method && server_only {
                    self.choose_folder(Kind::Server);
                } else {
                    self.start_setup(page);
                }
                return;
            }
        }
        if import {
            let action = egui::Rect::from_center_size(
                group.center_bottom() + vec2(0., 36.),
                vec2(287., 44.),
            );
            if ActionStyle::Secondary.button(
                ui,
                action,
                Some(Icon::FolderOpen),
                "Import from Minecraft Core",
                enabled,
                15.,
            ) {
                self.find_legacy();
            }
        } else if previous > 0. {
            self.previous_setups(ui, at(x, r.bottom() - previous, r.width(), previous));
        }
    }

    pub(super) fn setup_form(
        &mut self,
        ui: &mut Ui,
        title: &str,
        height: f32,
    ) -> Option<egui::Rect> {
        let area = self.setup_panel(ui, title, height + 109.)?;
        let kind = if self.page == Page::Custom {
            Kind::Server
        } else {
            Kind::Client
        };
        if self.destination_fields(ui, area, kind) {
            return None;
        }
        rule(ui, area.left(), area.top() + 105., area.width(), BORDER);
        Some(at(
            area.left(),
            area.top() + 119.,
            area.width(),
            height - 50.,
        ))
    }
    pub(super) fn form_width(ui: &Ui) -> f32 {
        scene::stage_width(ui, (764. * scene::scale(ui)).clamp(606., 862.)) - 50.
    }
    pub(in crate::desktop) fn setup_panel(
        &mut self,
        ui: &mut Ui,
        title: &str,
        height: f32,
    ) -> Option<egui::Rect> {
        let s = scene::scale(ui);
        let tight = ui.ctx().content_rect().height() < 600.
            || height + 125. + 28. * s > ui.clip_rect().height();
        let heading = if tight { 69. } else { 125. };
        let r = scene::stage(ui, Self::form_width(ui) + 50., height + heading);
        if scene::back(
            ui,
            at(
                r.left(),
                r.top(),
                if tight { 106. } else { 210. },
                if tight { 59. } else { 41. },
            ),
            "Back",
            !self.busy() || self.loading_versions(),
        ) {
            self.back_from_setup();
            return None;
        }
        let packs = self.page == Page::Standalone;
        let action_w = if packs { 194. } else { 0. };
        if packs
            && ActionStyle::Secondary.button(
                ui,
                at(
                    r.right() - action_w,
                    r.top() + if tight { 8. } else { 60. },
                    action_w,
                    44.,
                ),
                Some(Icon::FileArchive),
                "Install a modpack",
                !self.busy() || self.loading_versions(),
                16.,
            )
        {
            self.start_personal_pack();
            return None;
        }
        let title_width = r.width() - if packs { action_w + 16. } else { 0. };
        if tight {
            scene::title(
                ui,
                at(r.left() + 120., r.top(), title_width - 120., 59.),
                title,
                34.,
            );
        } else {
            scene::title(
                ui,
                at(r.left(), r.top() + 43., title_width, 73.),
                title,
                (60. * s).max(40.),
            );
        }
        let panel = at(r.left(), r.top() + heading, r.width(), height);
        scene::glass(ui, panel, 20);
        Some(panel.shrink2(vec2(25., 20.)))
    }
    pub(in crate::desktop) fn loading_versions(&self) -> bool {
        (matches!(self.page, Page::Standalone | Page::Custom)
            || (self.page == Page::Settings
                && self.standalone()
                && self.profile_tab == ProfileTab::Versions))
            && self.task.as_ref().is_some_and(|t| {
                matches!(
                    t.label.as_str(),
                    "Loading Minecraft versions" | "Loading mod loaders"
                )
            })
    }

    pub(in crate::desktop) fn destination_fields(
        &mut self,
        ui: &mut Ui,
        area: egui::Rect,
        kind: Kind,
    ) -> bool {
        let x = area.left();
        let y = area.top();
        let enabled = !self.busy() || self.loading_versions();
        let can_open = kind == Kind::Client && self.page != Page::PersonalPack;
        let label = if kind == Kind::Client {
            "Profile name"
        } else {
            "Server name"
        };
        let inline = kind == Kind::Server && area.height() <= 44.;
        let input_width = if inline {
            (area.width() * 0.27).min(330.)
        } else {
            area.width() - 129. - if can_open { 156. } else { 0. }
        };
        let field = at(x + 129., y, input_width, 44.);
        left(ui, egui::pos2(x, y + 22.), label, medium(17.), WHITE);
        let editing = Entry {
            fill: DARK,
            border: BORDER,
            radius: 9,
            padding: 12.,
            px: 16.,
            enabled,
            ..Default::default()
        }
        .edit(
            ui,
            field,
            egui::Id::new("setup-name"),
            &mut self.setup.name,
            label,
        );
        if self.setup.focus_name && enabled {
            self.setup.focus_name = false;
            editing.request_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), editing.id) {
                use egui::text::{CCursor, CCursorRange};
                state.cursor.set_char_range(Some(CCursorRange::two(
                    CCursor::new(0),
                    CCursor::new(self.setup.name.chars().count()),
                )));
                state.store(ui.ctx(), editing.id);
            }
        }
        if editing.changed() {
            self.setup.paired = None;
            self.setup.connection_log.clear();
            self.setup.connection_error = None;
            if self.setup.prepared.is_some() {
                self.setup.reset_destination();
            }
        }
        if can_open
            && ActionStyle::Quiet.button(
                ui,
                at(field.right() + 8., y, 148., 44.),
                Some(Icon::FolderOpen),
                "Open existing",
                enabled,
                15.,
            )
        {
            self.choose_folder(kind);
            return true;
        }

        let custom = self.setup.custom_parent.is_some()
            || self.setup.folder.is_some() && self.setup.prepared.is_none();
        let actions = if custom && self.setup.parent.is_some() {
            202.
        } else {
            96.
        };
        let start = if inline { field.right() + 21. } else { x };
        let line_y = if inline { y + 3. } else { y + 53. };
        let path = at(
            start + 30.,
            line_y,
            area.right() - start - actions - 39.,
            38.,
        );
        let (text, color) = match self.setup.destination() {
            Ok(p) => (p.display().to_string(), DIM),
            Err(e) => (e.to_string(), WARN),
        };
        glyph(
            ui,
            egui::pos2(start + 10., path.center().y),
            Icon::Folder,
            19.,
            DIM,
        );
        path_label(ui, path, &text, 15., color);
        ui.interact(path, ui.id().with("setup-path"), egui::Sense::hover())
            .on_hover_text(text);
        if actions > 96.
            && ActionStyle::Quiet.button(
                ui,
                at(area.right() - actions, line_y, 102., 38.),
                None,
                "Default",
                enabled,
                15.,
            )
        {
            let result = self.setup.set_parent(None);
            self.handle(result);
            return true;
        }
        if ActionStyle::Secondary.button(
            ui,
            at(area.right() - 96., line_y, 96., 38.),
            None,
            "Change",
            enabled,
            15.,
        ) {
            let mut dialog =
                rfd::FileDialog::new().set_title("Choose where to create the named folder");
            if let Ok(path) = self.setup.destination()
                && let Some(parent) = path.parent()
                && parent.is_dir()
            {
                dialog = dialog.set_directory(parent);
            }
            if let Some(path) = dialog.pick_folder() {
                let result = self.setup.set_parent(Some(path));
                self.handle(result);
            }
            return true;
        }
        false
    }
}
