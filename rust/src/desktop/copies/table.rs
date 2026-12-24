use super::*;

fn command(ui: &mut Ui, r: Rect, kind: (&str, Icon, &str), index: usize, enabled: bool) -> bool {
    let (label, icon, hint) = kind;
    let action = hit_id(
        ui,
        egui::Id::new(("backup", index, label)),
        r,
        label,
        enabled,
    )
    .on_hover_text(hint);
    let ink = if !enabled {
        BORDER
    } else if label == "Delete" {
        ERROR
    } else {
        DIM
    };
    if action.hovered() && enabled {
        surface(ui, r, 7, BUTTON, Stroke::NONE);
    }
    glyph(ui, r.center(), icon, 18., ink);
    focus(ui, &action);
    focus(ui, &action);
    action.clicked() && enabled
}
impl Desktop {
    pub(super) fn backup_list(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = !self.busy();
        let list = &mut self.copies;
        let mut request = None;
        let n = list.items.len();
        if n == 0 {
            let r = row(ui, 180.);
            glyph(ui, r.center() - vec2(0., 43.), Icon::Database, 37., LIGHT);
            mid(ui, r.center(), "No backups yet", bold(21.), WHITE);
            mid(
                ui,
                r.center() + vec2(0., 32.),
                "Save the world or the full server with Back up now.",
                regular(16.),
                MUTED,
            );
            return Ok(());
        }
        if !list.selected.is_empty() {
            let r = row(ui, 54.);
            left(
                ui,
                r.left_center(),
                format!("{} selected", list.selected.len()),
                medium(16.),
                LIGHT,
            );
            let button = at(r.right() - 180., r.top() + 2., 180., 38.);
            if ActionStyle::Stop.button(
                ui,
                button,
                Some(Icon::Trash2),
                "Delete selected",
                enabled,
                16.,
            ) {
                request = Some(Action::DeleteSelected);
            }
        }
        let r = row(ui, 48. + n as f32 * 57.);
        let x = r.left() + 1.;
        let w = r.width() - 2.;
        let mut y = r.top() + 1.;
        surface(ui, r, 12, TILE, Stroke::new(1_f32, EDGE));
        let compact = w < 832.;
        let first = x + 50.;
        let actions = x + w - 155.;
        let date = actions - if compact { 120. } else { 185. };
        let size = date - if compact { 90. } else { 115. };
        let kind = size - if compact { 65. } else { 95. };
        let all = at(x + 15., y + 13., 20., 20.);
        let mut checked = n == list.selected.len();
        let btn = hit(ui, all, "Select all backups", enabled).on_hover_text("Select all backups");
        if btn.clicked() {
            checked = !checked;
            list.selected = if checked {
                list.items.iter().map(|b| b.name.clone()).collect()
            } else {
                BTreeSet::new()
            };
        }
        square(ui, all.center(), checked);
        focus(ui, &btn);
        for (sx, title) in [
            (first, "Name"),
            (kind, "Type"),
            (size, "Size"),
            (date, "Created"),
            (actions + 6., "Actions"),
        ] {
            left(ui, pos2(sx, y + 22.), title, medium(15.), MUTED);
        }
        y += 46.;
        rule(ui, x, y, w, EDGE);
        for (i, b) in list.items.iter().enumerate() {
            let line = at(x, y, w, 57.);
            y += 57.;
            if !ui.is_rect_visible(line) {
                continue;
            }
            let cy = line.center().y;
            let name = at(first, line.top(), kind - first, 57.);
            let response = hit_id(
                ui,
                ui.id().with(("archive", &b.name)),
                at(x, line.top(), actions - x, line.height()),
                &b.name,
                enabled,
            )
            .on_hover_text(format!(
                "{}\n{} · {}",
                b.name,
                timestamp(b.timestamp),
                if b.automatic {
                    "Automatic backup"
                } else if b.trigger == "pre-update" {
                    "Restore point"
                } else {
                    "Saved backup"
                }
            ));
            let selected = list.selected.contains(&b.name);
            if response.hovered() || selected {
                surface(
                    ui,
                    line,
                    0,
                    if selected { PRIMARY } else { BUTTON },
                    Stroke::NONE,
                );
            }
            response.context_menu(|ui| {
                if ui.button("Export").clicked() {
                    request = Some(Action::Export(b.name.clone()));
                    ui.close();
                }
                if b.scope == Scope::Full
                    && ui
                        .add_enabled(enabled, egui::Button::new("Restore world"))
                        .clicked()
                {
                    request = Some(Action::Restore(b.clone(), Scope::World));
                    ui.close();
                }
            });
            if response.clicked() {
                if selected {
                    list.selected.remove(&b.name);
                } else {
                    list.selected.insert(b.name.clone());
                }
            }
            focus(ui, &response);
            square(ui, pos2(x + 25., cy), selected);
            let font = if compact { 14. } else { 16. };
            let badge = if b.automatic { 25. } else { 0. };
            let available = (name.width() - badge - 11.).max(1.);
            let display = if b.name.starts_with("restore-point-") && b.trigger == "pre-update" {
                "Restore point"
            } else {
                &b.name
            };
            truncate(
                ui,
                at(name.left(), name.top(), available, name.height()),
                display,
                medium(font),
                HINT,
                Align::Min,
            );
            if b.automatic {
                let p = pos2(
                    name.left() + width(ui, &b.name, medium(font)).min(available) + 14.,
                    cy,
                );
                glyph(ui, p, Icon::History, 15., LIGHT);
            }
            let created = DateTime::from_timestamp_millis(b.timestamp)
                .map(|stamp| {
                    stamp
                        .with_timezone(&Local)
                        .format(if compact {
                            "%b %-d, %H:%M"
                        } else {
                            "%b %-d, %Y  %H:%M"
                        })
                        .to_string()
                })
                .unwrap_or_default();
            for (from, to, text) in [
                (kind, size, label(b.scope).to_string()),
                (size, date, bytes(b.size)),
                (date, actions, created),
            ] {
                truncate(
                    ui,
                    at(from, line.top(), to - from - 6., line.height()),
                    &text,
                    regular(font),
                    DIM,
                    Align::Min,
                );
            }
            let full = b.scope == Scope::Full;
            let restore = if !full {
                "Restore world"
            } else if b.trigger == "pre-update" {
                "Review restore point"
            } else if list.managed {
                "Restore world only · managed modpack"
            } else {
                "Restore full server"
            };
            for (index, kind) in [
                ("Restore", Icon::RotateCcw, restore),
                ("Rename", Icon::Pencil, "Rename backup"),
                ("Export", Icon::Download, "Export backup"),
                ("Delete", Icon::Trash2, "Delete backup"),
            ]
            .into_iter()
            .enumerate()
            {
                let button = at(actions + index as f32 * 37., cy - 17., 34., 34.);
                let available = enabled && (index != 1 || !b.name.starts_with("restore-point-"));
                if command(ui, button, kind, i, available) {
                    match index {
                        0 => {
                            request = Some(Action::Restore(
                                b.clone(),
                                if full && list.managed && b.trigger != "pre-update" {
                                    Scope::World
                                } else {
                                    b.scope
                                },
                            ))
                        }
                        1 => list.rename = Some(Rename::for_backup(b)),
                        2 => request = Some(Action::Export(b.name.clone())),
                        _ => request = Some(Action::Delete(b.name.clone())),
                    }
                }
            }
            rule(ui, x, line.bottom() - 1., w, EDGE);
        }
        if let Some(action) = request {
            self.backup_action(action)?;
        }
        Ok(())
    }
}
