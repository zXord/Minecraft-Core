use super::*;
use egui::{Rect, Stroke};

fn title(list: List) -> &'static str {
    match list {
        List::Whitelist => "Whitelist",
        List::Operators => "Operators",
        List::Banned => "Banned Players",
        List::Addresses => "IP Bans",
    }
}

impl Desktop {
    pub(super) fn players_ui(&mut self, ui: &mut Ui) -> Result<()> {
        let id = self.id();
        let busy = self.busy();
        if !busy
            && self.hub.active(&id)
            && self
                .server
                .lists_checked
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            self.server.read_players(&self.root()?)?;
        }
        let mut request = None;
        server_page(ui, |ui| {
            let live = self
                .hub
                .process(&id)
                .map(|p| p.snapshot())
                .filter(|s| s.state.active());
            let heading = row(ui, 60.);
            left(ui, heading.left_center(), "Players", bold(30.), WHITE);
            let count = live.as_ref().map_or_else(
                || "Server offline".to_owned(),
                |s| format!("{} online", s.players.len()),
            );
            end(
                ui,
                heading.right_center(),
                count,
                medium(17.),
                if live.is_some() { GOOD } else { DIM },
            );
            if let Some(snap) = &live
                && !snap.players.is_empty()
            {
                ui.horizontal_wrapped(|ui| {
                    for name in &snap.players {
                        let r = ui.add_enabled(
                            !busy,
                            egui::Button::new(name)
                                .fill(BUTTON)
                                .min_size(vec2(84., 36.)),
                        );
                        let r = r.on_hover_text("Manage player");
                        self.player_menu(&r, name);
                    }
                });
                row(ui, 19.);
            }
            let gap = 14.;
            let columns: usize = if ui.available_width() >= 924. {
                4
            } else if ui.available_width() >= 462. {
                2
            } else {
                1
            };
            let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
            for (i, group) in self.server.lists.chunks(columns).enumerate() {
                let h = group
                    .iter()
                    .map(|(list, entries)| {
                        if entries.is_empty() {
                            14.
                        } else {
                            (entries.len() as f32 * line_height(*list)).min(280.)
                        }
                    })
                    .fold(0_f32, f32::max);
                let bounds = row(ui, 109. + h + gap);
                for (offset, (list, entries)) in group.iter().enumerate() {
                    let index = i * columns + offset;
                    let r = at(
                        bounds.left() + offset as f32 * (width + gap),
                        bounds.top(),
                        width,
                        109. + h,
                    );
                    let field = &mut self.server.drafts[index];
                    let changed = child(ui, r, list.file(), |ui| {
                        player_list(ui, r, *list, entries, field, busy)
                    });
                    if let Some((name, add)) = changed {
                        request = Some((*list, name, add));
                    }
                }
            }
        });
        if let Some((list, name, add)) = request {
            self.player_change(list, name, add);
        }
        Ok(())
    }

    fn player_change(&mut self, list: List, name: String, add: bool) {
        let id = self.id();
        let name = name.trim().to_string();
        self.run(
            "Updating players",
            move |hub, job| {
                job.check()?;
                hub.change_player(&id, list, &name, add, "")?;
                Ok(name)
            },
            move |app, name| {
                if add
                    && let Some(index) = app.server.lists.iter().position(|v| v.0 == list)
                    && app.server.drafts[index].trim() == name
                {
                    app.server.drafts[index].clear();
                }
                app.server.read_players(&app.root()?)
            },
        );
    }

    pub(super) fn player_menu(&mut self, player: &egui::Response, name: &str) {
        use crate::players::{PlayerAction, actions};
        let anchor_id = player.id.with("menu-position");
        let ctx = &player.ctx;
        if player.secondary_clicked() || player.clicked() {
            if let Ok(root) = self.root() {
                let result = self.server.read_players(&root);
                self.handle(result);
            }
            let position = player
                .interact_pointer_pos()
                .unwrap_or(player.rect.center());
            ctx.data_mut(|data| data.insert_temp(anchor_id, position));
        }
        let Some(position) = ctx.data(|data| data.get_temp::<egui::Pos2>(anchor_id)) else {
            return;
        };
        let position = position
            .min(ctx.content_rect().right_bottom() - vec2(200., 300.))
            .max(ctx.content_rect().left_top());
        let contains = |kind: List| {
            self.server.lists.iter().any(|(list, entries)| {
                *list == kind
                    && entries.iter().any(|value| {
                        list.entry(value)
                            .is_some_and(|v| v.eq_ignore_ascii_case(name))
                    })
            })
        };
        let op = contains(List::Operators);
        let banned = contains(List::Banned);
        let whitelisted = contains(List::Whitelist);
        let mut request = None;
        let frame = Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1_f32, BORDER))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(0, 4))
            .shadow(egui::Shadow {
                offset: [0, 3],
                blur: 20,
                spread: 0,
                color: Color32::from_rgba_unmultiplied(2, 9, 21, 145),
            });
        let popup = if player.clicked() {
            egui::Popup::menu(player)
        } else {
            egui::Popup::context_menu(player)
        };
        let menu = popup.at_position(position).frame(frame).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.set_width(if whitelisted { 193. } else { 150. });
            for (label, action) in actions(op, whitelisted, banned) {
                let r = row(ui, 36.);
                let button = hit(ui, r, label, !self.busy());
                if button.hovered() {
                    surface(ui, r, 0, BUTTON, Stroke::NONE);
                }
                left(
                    ui,
                    r.left_center() + vec2(15., 0.),
                    label,
                    medium(15.2),
                    if button.hovered() { WHITE } else { DIM },
                );
                focus(ui, &button);
                if button.clicked() {
                    request = Some(action);
                    ui.close();
                }
            }
        });
        if menu.is_none() {
            ctx.data_mut(|data| data.remove::<egui::Pos2>(anchor_id));
        }
        match request {
            Some(PlayerAction::Change(list, add)) => {
                self.player_change(list, name.to_string(), add)
            }
            Some(PlayerAction::Kick) => {
                let result = self.hub.kick_player(&self.id(), name);
                self.handle(result);
            }
            None => {}
        }
    }
}

fn line_height(list: List) -> f32 {
    if list == List::Addresses { 52. } else { 37.8 }
}

fn player_list(
    ui: &mut Ui,
    r: Rect,
    list: List,
    entries: &[Value],
    draft: &mut String,
    busy: bool,
) -> Option<(String, bool)> {
    let line = BORDER;
    surface(ui, r, 14, BASE, Stroke::new(1_f32, line));
    let inside = r.shrink(1.);
    let x = inside.left();
    let y = inside.top();
    let w = inside.width();
    let head = at(x + 14., y + 6., w - 28., 46.);
    left(ui, head.left_center(), title(list), bold(17.), WHITE);
    end(ui, head.right_center(), entries.len(), medium(16.), LIGHT);
    let edit = at(x + 11., y + 54., w - 66., 39.);
    let field = Entry {
        px: 14.,
        padding: 9.,
        fill: DARK,
        border: line,
        radius: 9,
        enabled: !busy,
        ..Default::default()
    }
    .text(
        ui,
        edit,
        draft,
        if list == List::Addresses {
            "IP address"
        } else {
            "Username"
        },
    );
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let ready = !busy && !draft.trim().is_empty();
    let button = at(x + w - 49., y + 54., 38., 39.);
    let add = hit_id(
        ui,
        egui::Id::new(("add-player", title(list))),
        button,
        &format!("Add to {}", title(list)),
        ready,
    )
    .on_hover_text(format!("Add to {}", title(list)));
    surface(
        ui,
        button,
        9,
        if ready { tint(CORAL, &add) } else { BUTTON },
        Stroke::NONE,
    );
    glyph(
        ui,
        button.center(),
        Icon::Plus,
        19.,
        if ready { NIGHT } else { MUTED },
    );
    focus(ui, &add);
    let mut request = None;
    if (add.clicked() || enter) && ready {
        request = Some((draft.trim().to_owned(), true));
        field.request_focus();
    }
    let content = at(x, y + 107., w, inside.height() - 107.);
    if !entries.is_empty() {
        rule(ui, x + 10., y + 100., w - 20., LINE);
        child(ui, content, "entries", |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(content));
            let h = line_height(list);
            ScrollArea::vertical()
                .id_salt(list.file())
                .max_height(content.height())
                .auto_shrink([false, false])
                .show_rows(ui, h, entries.len(), |ui, indices| {
                    for index in indices {
                        let value = &entries[index];
                        let row = row(ui, h);
                        let Some(name) = list.entry(value) else {
                            continue;
                        };
                        if ui.rect_contains_pointer(row) {
                            surface(ui, row, 0, Color32::from_white_alpha(12), Stroke::NONE);
                        }
                        rule(ui, row.left(), row.bottom() - 1., row.width(), LINE);
                        let head = Rect::from_center_size(
                            row.left_center() + vec2(24., 0.),
                            vec2(24., 24.),
                        );
                        let remove = Rect::from_center_size(
                            row.right_center() - vec2(24., 0.),
                            vec2(24., 24.),
                        );
                        let label = at(
                            head.right() + 8.,
                            row.top(),
                            remove.left() - head.right() - 12.,
                            row.height(),
                        );
                        let paint = ui.painter().with_clip_rect(label.intersect(ui.clip_rect()));
                        if list == List::Addresses {
                            surface(ui, head, 3, BUTTON, Stroke::NONE);
                            mid(ui, head.center(), "IP", bold(11.), WHITE);
                            paint.text(
                                label.left_center() - vec2(0., 9.),
                                egui::Align2::LEFT_CENTER,
                                name,
                                bold(14.),
                                INK,
                            );
                            let player = crate::players::address_player(value).unwrap_or("Unknown");
                            paint.text(
                                label.left_center() + vec2(0., 10.),
                                egui::Align2::LEFT_CENTER,
                                format!("Player: {player}"),
                                italic(12.),
                                LIGHT,
                            );
                        } else {
                            if !thumbnail(
                                ui,
                                head,
                                &format!("https://minotar.net/avatar/{name}/24"),
                            ) {
                                surface(ui, head, 3, BUTTON, Stroke::NONE);
                                mid(
                                    ui,
                                    head.center(),
                                    name.chars().next().unwrap_or('?'),
                                    medium(13.),
                                    INK,
                                );
                            }
                            paint.text(
                                label.left_center(),
                                egui::Align2::LEFT_CENTER,
                                name,
                                regular(14.4),
                                INK,
                            );
                        }
                        let full = if let Some(reason) = value["reason"].as_str() {
                            format!("{name} — {reason}")
                        } else {
                            name.to_string()
                        };
                        ui.interact(label, ui.id().with(("row", index)), egui::Sense::hover())
                            .on_hover_text(full);
                        if ActionStyle::Stop.button(ui, remove, None, "✕", !busy, 11.2) {
                            request = Some((name.to_string(), false));
                        }
                    }
                });
        });
    }
    request
}
