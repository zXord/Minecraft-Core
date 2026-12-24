//! One switcher for both roles. The grip only reorders, the pencil only
//! renames and the bin reviews removal without selecting the instance.
use super::*;

impl Desktop {
    pub(super) fn missing_folder_ui(&mut self, ui: &mut Ui) {
        let Some(item) = self.instance.clone() else {
            return;
        };
        let title = row(ui, 52.);
        left(
            ui,
            title.left_center(),
            "Folder unavailable",
            bold(24.),
            WHITE,
        );
        let name = row(ui, 34.);
        truncate(ui, name, &item.name, bold(17.), LIGHT, Align::Min);
        let path = row(ui, 32.);
        let label = item
            .game_path()
            .unwrap_or_else(|_| item.path.clone())
            .display()
            .to_string();
        path_label(ui, path, &label, 15., DIM);
        ui.interact(path, ui.id().with("missing-folder"), egui::Sense::hover())
            .on_hover_text(label);
        let note = row(ui, 46.);
        left(
            ui,
            note.left_center(),
            if item.kind == Kind::Server {
                "Restore the folder or reconnect the drive. Automatic backups are paused."
            } else {
                "Restore the folder or reconnect the drive to continue."
            },
            regular(15.),
            LIGHT,
        );
        let actions = row(ui, 48.);
        if pack_button(
            ui,
            at(actions.left(), actions.top(), 157., 44.),
            "Check again",
            true,
            true,
        ) {
            self.reload();
            if self.folder_unavailable() {
                self.notify("The folder is still unavailable.");
            }
        }
        if pack_button(
            ui,
            at(actions.left() + 169., actions.top(), 185., 44.),
            "Remove from list",
            false,
            true,
        ) {
            self.preferences.delete_files = false;
            self.remove_instance(&item);
        }
        if let Some(original) = item.original_version() {
            let extra = row(ui, 52.);
            if pack_button(
                ui,
                at(extra.left(), extra.top() + 4., 211., 44.),
                "Use original version",
                false,
                true,
            ) {
                let result = self
                    .hub
                    .change_version(&mut self.profile, &item.id, |profile| {
                        profile.use_version(&item, &self.friend.config, &original)
                    });
                match result {
                    Ok(()) => self.version_changed(),
                    Err(error) => self.error(error),
                }
            }
        }
    }

    pub(super) fn sidebar(&mut self, ctx: &Context) {
        let id = Id::new("instances");
        let drawer = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .anchor(Align2::LEFT_TOP, vec2(0., 0.))
                    .fade_in(false),
            )
            .backdrop_color(Color32::from_black_alpha(98))
            .frame(Frame::NONE.fill(BASE))
            .show(ctx, |ui| {
                let h = ctx.content_rect().height();
                let w = (ctx.content_rect().width() * 0.33)
                    .clamp(355., 432.)
                    .min(ctx.content_rect().width());
                ui.set_min_size(vec2(w, h));
                ui.set_max_size(vec2(w, h));
                let top = ui.min_rect().min;
                let x = top.x + 20.;
                let width = w - 40.;
                let importing = self.legacy_rows.is_some();
                left(
                    ui,
                    top + vec2(23., 43.),
                    if importing {
                        "From Minecraft Core"
                    } else {
                        "Profiles & servers"
                    },
                    bold(23.),
                    WHITE,
                );
                if close_button(ui, at(top.x + w - 58., top.y + 24., 38., 38.), true) {
                    self.sidebar = false;
                    self.rename = None;
                    self.legacy_rows = None;
                }
                let footer = at(x, top.y + h - 70., width, 48.);
                let mut list = at(x, top.y + 85., width, (h - 175.).max(100.));
                if !importing && self.legacy_source.is_some() {
                    list.max.y -= 53.;
                    if ActionStyle::Secondary.button(
                        ui,
                        footer.translate(vec2(0., -55.)),
                        Some(Icon::FolderOpen),
                        "Import from Minecraft Core",
                        !self.busy(),
                        15.,
                    ) {
                        self.find_legacy();
                        return;
                    }
                }
                let failure = self.notice.as_ref().filter(|(_, err, when)| {
                    err.is_some() && when.elapsed() < Duration::from_secs(10)
                });
                if let Some((msg, _, _)) = failure {
                    list.max.y -= 53.;
                    let error = at(x, list.bottom() + 5., width, 43.);
                    truncate(ui, error, msg, regular(14.), ERROR, Align::Min);
                    ui.interact(error, id.with("error"), egui::Sense::hover())
                        .on_hover_text(msg);
                }
                if importing {
                    self.legacy_list(ui, list, footer);
                    return;
                }
                child(ui, list, "instance-list", |ui| {
                    ui.spacing_mut().item_spacing.y = 8.;
                    ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(list.height())
                        .show(ui, |ui| {
                            let mut reorder = None;
                            for (index, item) in
                                self.profile.data.instances.clone().into_iter().enumerate()
                            {
                                ui.push_id(&item.id, |ui| {
                                    if self.rename.as_ref().is_some_and(|(id, _)| id == &item.id) {
                                        self.rename_row(ui, &item);
                                    } else if self.library_item(ui, &item)
                                        && let Some(id) = self.drag.take()
                                    {
                                        reorder = Some((id, index));
                                    }
                                });
                            }
                            if let Some((id, index)) = reorder {
                                let result = self.profile.edit(|data| data.reorder(&id, index));
                                self.handle(result);
                                self.hub.update(&self.profile.data.instances);
                            }
                            if !ctx.input(|i| i.pointer.any_down()) {
                                self.drag = None;
                            }
                        });
                });
                if ActionStyle::Primary.button(
                    ui,
                    footer,
                    Some(Icon::Plus),
                    "Add profile or server",
                    !self.busy(),
                    16.,
                ) {
                    self.rename = None;
                    self.open_setup();
                }
            });
        if !self.preferences.open
            && self.confirm.is_none()
            && !self.notifications_open
            && !egui::Popup::is_any_open(ctx)
            && drawer.should_close()
            && (self.rename.take().is_none() || drawer.backdrop_response.clicked())
        {
            self.sidebar = self.legacy_rows.take().is_some()
                && !drawer.backdrop_response.clicked()
                && !self.profile.data.instances.is_empty();
        }
    }

    fn library_item(&mut self, ui: &mut Ui, item: &Instance) -> bool {
        let enabled = !self.busy();
        let active = self
            .instance
            .as_ref()
            .is_some_and(|current| current.id == item.id);
        let r = row(ui, 75.);
        let grip = at(r.left(), r.top(), 30., r.height());
        let trash = Rect::from_center_size(r.right_center() - vec2(24., 0.), vec2(34., 36.));
        let edit = trash.translate(vec2(-36., 0.));
        let select = hit_id(
            ui,
            Id::new(("select-instance", &item.id)),
            at(
                grip.right(),
                r.top(),
                edit.left() - grip.right() - 2.,
                r.height(),
            ),
            &item.name,
            enabled,
        )
        .on_hover_text(format!("{}\n{}", item.name, item.path.display()));
        let bg = if active { rgb(0x223f5c) } else { PANEL };
        let over = ui.rect_contains_pointer(r) && self.drag.is_some();
        let border = if over {
            LIGHT
        } else if active {
            CORAL
        } else {
            LINE
        };
        surface(ui, r, 13, tint(bg, &select), Stroke::new(1_f32, border));
        focus(ui, &select);
        let grip_id = Id::new(("drag-instance", &item.id));
        let grab = ui
            .interact(
                grip,
                grip_id,
                if enabled {
                    egui::Sense::drag()
                } else {
                    egui::Sense::hover()
                },
            )
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text("Drag to reorder");
        for x in [-2.5, 2.5] {
            for y in [-5., 0., 5.] {
                ui.painter().circle_filled(
                    grip.center() + vec2(x + 2., y),
                    1.25,
                    if grab.hovered() { WHITE } else { MUTED },
                );
            }
        }
        if grab.drag_started() {
            self.drag = Some(item.id.clone());
        }
        let server = item.kind == Kind::Server;
        let (icon, role) = if server {
            (Icon::Server, "Server")
        } else if item.is_standalone() {
            (Icon::Gamepad2, "Minecraft profile")
        } else {
            (Icon::Network, "Client")
        };
        glyph(
            ui,
            r.left_center() + vec2(49., 0.),
            icon,
            24.,
            if active { CORAL } else { DIM },
        );
        let name = at(r.left() + 69., r.top() + 12., r.width() - 150., 27.);
        truncate(ui, name, &item.name, bold(17.), WHITE, Align::Min);
        let state = self
            .hub
            .process(&item.id)
            .map(|p| p.snapshot().state)
            .unwrap_or_default();
        let missing = self.missing_folders.contains(&item.id);
        let text = if item.blocked {
            format!("{role}  ·  Needs attention")
        } else if missing && !state.active() {
            format!("{role}  ·  Folder unavailable")
        } else if state.active() || server || state == crate::process::State::Failed {
            format!("{role}  ·  {}", state.label())
        } else {
            role.to_owned()
        };
        let fg = if item.blocked || missing || state == crate::process::State::Failed {
            WARN
        } else if state.active() {
            GOOD
        } else {
            DIM
        };
        truncate(
            ui,
            name.translate(vec2(0., 24.)),
            &text,
            regular(14.),
            fg,
            Align::Min,
        );
        if select.clicked() {
            let result = self.select(&item.id);
            self.handle(result);
        }
        let pencil = hit_id(ui, Id::new(("rename", &item.id)), edit, "Rename", enabled)
            .on_hover_text("Rename");
        if pencil.hovered() {
            surface(ui, edit, 9, Color32::from_white_alpha(22), Stroke::NONE);
        }
        glyph(
            ui,
            edit.center(),
            Icon::Pencil,
            17.,
            if pencil.hovered() { WHITE } else { MUTED },
        );
        focus(ui, &pencil);
        if pencil.clicked() {
            self.rename = Some((item.id.clone(), item.name.clone()));
            ui.data_mut(|d| d.insert_temp(Id::new("start-rename"), true));
        }
        let running = state.active() || self.hub.hosting(&item.id);
        let remove = hit_id(
            ui,
            Id::new(("remove-instance", &item.id)),
            trash,
            &format!("Remove {}", item.name),
            enabled && !running,
        )
        .on_hover_text(if running {
            "Stop Minecraft and management first"
        } else if server {
            "Remove server…"
        } else if item.is_standalone() {
            "Remove profile…"
        } else {
            "Remove client…"
        });
        if remove.hovered() && enabled && !running {
            surface(ui, trash, 9, ERROR.gamma_multiply(0.14), Stroke::NONE);
        }
        glyph(
            ui,
            trash.center(),
            Icon::Trash2,
            17.,
            if running || !enabled {
                DULL
            } else if remove.hovered() {
                ERROR
            } else {
                MUTED
            },
        );
        focus(ui, &remove);
        if remove.clicked() && enabled && !running {
            self.rename = None;
            self.drag = None;
            self.remove_prompt(item, true);
        }
        over && ui.input(|i| i.pointer.any_released())
    }

    fn rename_row(&mut self, ui: &mut Ui, item: &Instance) {
        let Some((id, value)) = &mut self.rename else {
            return;
        };
        let r = row(ui, 137.);
        surface(ui, r, 13, PANEL, Stroke::new(1_f32, LINE));
        let x = r.left() + 13.;
        left(
            ui,
            pos2(x, r.top() + 20.),
            if item.kind == Kind::Server {
                "Server name"
            } else if item.is_standalone() {
                "Profile name"
            } else {
                "Client name"
            },
            medium(14.),
            DIM,
        );
        let cancel = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let field = Entry::default().edit(
            ui,
            at(x, r.top() + 36., r.width() - 26., 39.),
            Id::new("rename-input"),
            value,
            "Name",
        );
        if !ui.is_sizing_pass()
            && ui
                .data_mut(|d| d.remove_temp::<bool>(Id::new("start-rename")))
                .unwrap_or_default()
        {
            use egui::text::{CCursor, CCursorRange};
            field.request_focus();
            let mut state = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(value.chars().count()),
            )));
            egui::TextEdit::store_state(ui.ctx(), field.id, state);
        }
        let confirm = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let valid = crate::profile::valid_name(value).is_ok()
            && (item.kind == Kind::Server || item.is_standalone() || value.trim().len() <= 128);
        if !valid {
            let hint = if value.trim().is_empty() {
                "Enter a name"
            } else {
                "Shorten name"
            };
            left(ui, pos2(x, r.top() + 106.), hint, regular(13.), WARN);
        }
        let button = |ui: &mut Ui, x: f32, name: &str, style: ActionStyle, enabled: bool| {
            let action = hit_id(
                ui,
                Id::new(("edit-instance", name)),
                at(x, r.top() + 87., 82., 37.),
                name,
                enabled,
            );
            style.paint(ui, action, name, None, enabled, 14.)
        };
        let discard = button(ui, r.right() - 185., "Cancel", ActionStyle::Quiet, true);
        let save = button(ui, r.right() - 96., "Save", ActionStyle::Primary, valid);
        if cancel || discard {
            self.rename = None;
        } else if valid && (save || confirm) {
            let result = self.profile.rename_instance(id, value);
            if result.is_ok() {
                let renamed = id.clone();
                self.rename = None;
                self.hub.update(&self.profile.data.instances);
                self.instance = self.profile.data.selected().cloned();
                if let Some(item) = self
                    .instance
                    .as_ref()
                    .filter(|entry| entry.kind == Kind::Client && entry.id == renamed)
                {
                    self.friend.stop_poll();
                    if let Some(session) = &mut self.friend.session {
                        session.name.clone_from(&item.name);
                    }
                    let update = self.friend.load(item, &self.hub, &self.profile.data);
                    self.handle(update);
                }
            }
            self.handle(result);
        }
    }
}
