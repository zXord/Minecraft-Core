//! Editing keeps the original properties document intact until Save changes.
//! Unknown keys stay editable in Misc and never disappear on an unrelated edit.
use super::*;
use std::collections::BTreeMap;

use crate::properties::fields::{CATEGORIES, boolean, choices, confidential, label, range, rows};

#[derive(Default)]
pub(in crate::desktop::server) struct Editor {
    original: BTreeMap<String, String>,
    expanded: [bool; 5],
    restart: bool,
}
impl Editor {
    pub(in crate::desktop::server) fn reload(&mut self, props: &Properties) {
        self.original = props.entries().clone();
        self.restart = false;
    }
}
impl Desktop {
    pub(super) fn property_editor(
        &mut self,
        ui: &mut Ui,
        item: &Instance,
        enabled: bool,
        active: bool,
    ) -> Result<()> {
        let modified = &self.server.editor.original != self.server.props.entries();
        let top = row(ui, 60.);
        let level = top.center().y;
        let search = at(top.left(), level - 21., top.width() - 368., 42.);
        if (Entry {
            fill: DARK,
            border: BORDER,
            px: 16.,
            padding: 13.,
            radius: 9,
            ..Default::default()
        })
        .text(
            ui,
            search,
            &mut self.server.property_filter,
            "Search properties...",
        )
        .changed()
        {
            self.server.editor.expanded = [!self.server.property_filter.trim().is_empty(); 5];
        }
        if pack_button(
            ui,
            at(top.right() - 356., level - 21., 88., 42.),
            "Reload",
            false,
            enabled,
        ) {
            if modified {
                let id = item.id.clone();
                self.confirm(
                    crate::desktop::Confirmation::Destructive,
                    "Reload properties",
                    "Discard unsaved changes?",
                    "Reload",
                    move |app| {
                        ensure!(app.id() == id, "Select this server first");
                        app.server.load(&app.selected()?.clone())
                    },
                );
            } else {
                self.server.load(item)?;
            }
        }
        if pack_button(
            ui,
            at(top.right() - 258., level - 21., 104., 42.),
            "Defaults",
            false,
            enabled && !active,
        ) {
            let id = item.id.clone();
            let stamp = self.server.stamp.clone();
            self.confirm(crate::desktop::Confirmation::Destructive,"Restore default properties","Reset gameplay properties? The world, network bindings and access settings will be kept.","Restore",move|app|{
                ensure!(app.id()==id&&!app.hub.active(&id),"Stop this server before restoring defaults");
                let root=app.hub.server(&id)?;
                let next=Properties::load(&root)?.restored_defaults(&root)?;
                app.hub.save(&id,&Server::load(&root)?,Some((&next,stamp)))?;
                app.refresh();
                app.notify("Server properties reset.");
                Ok(())
            });
        }
        if pack_button(
            ui,
            at(top.right() - 144., level - 21., 144., 42.),
            "Save changes",
            true,
            enabled && modified,
        ) {
            self.apply_properties(item, active)?;
        }
        if active && self.server.editor.restart {
            let notice = row(ui, 59.);
            left(
                ui,
                notice.left_center(),
                "Restart to apply saved changes.",
                medium(16.),
                WARN,
            );
            if pack_button(
                ui,
                at(notice.right() - 186., notice.top() + 8., 186., 42.),
                "Restart now",
                true,
                enabled,
            ) {
                let id = item.id.clone();
                self.run(
                    "Restarting server",
                    move |hub, job| {
                        hub.stop_and_wait(&id, &job)?;
                        hub.start_server(&id, &job)?;
                        Ok(())
                    },
                    |app, ()| {
                        app.server.editor.restart = false;
                        Ok(())
                    },
                );
            }
        }
        let filter = self.server.property_filter.trim().to_lowercase();
        let groups = rows(&self.server.props, &filter);
        if groups.is_empty() {
            let r = row(ui, 100.);
            mid(
                ui,
                r.center(),
                if filter.is_empty() {
                    "No server properties yet."
                } else {
                    "No properties match your search."
                },
                regular(16.),
                MUTED,
            );
        }
        for (index, keys) in groups {
            let title = CATEGORIES[index].0;
            let expanded = &mut self.server.editor.expanded[index];
            let rect = row(ui, 53.);
            let toggle = hit_id(
                ui,
                ui.id().with(("property-category", index)),
                rect,
                title,
                true,
            );
            if toggle.clicked() {
                *expanded = !*expanded;
            }
            surface(
                ui,
                rect,
                9,
                tint(PANEL, &toggle),
                Stroke::new(1_f32, BORDER),
            );
            glyph(
                ui,
                rect.left_center() + vec2(24., 0.),
                if *expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                19.,
                DIM,
            );
            left(
                ui,
                rect.left_center() + vec2(48., 0.),
                title,
                bold(17.),
                WHITE,
            );
            end(
                ui,
                rect.right_center() - vec2(19., 0.),
                keys.len(),
                regular(15.),
                MUTED,
            );
            focus(ui, &toggle);
            if *expanded {
                for key in keys {
                    let r = row(ui, 54.);
                    surface(ui, r, 3, DARK, Stroke::NONE);
                    let line = r.shrink2(vec2(16., 0.));
                    rule(ui, line.left(), line.top(), line.width(), BUTTON);
                    let w = (line.width() * 0.41).min(350.);
                    let input = at(line.right() - w, line.center().y - 19., w, 38.);
                    let name = at(
                        line.left(),
                        line.top(),
                        line.width() - w - 16.,
                        line.height(),
                    );
                    let prompt = format!("{}:", label(&key));
                    truncate(ui, name, &prompt, medium(15.5), DIM, Align::Min);
                    ui.interact(
                        name,
                        ui.id().with(("property-key", &key)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(if key=="online-mode" {
                        "Required for verified players. Back up older worlds before enabling this. Player IDs may change."
                    } else {&key});
                    let can_edit = enabled
                        && match key.as_str() {
                            "server-ip" => {
                                !active && self.server.config.network_access != "loopback"
                            }
                            "server-port" => !active,
                            "online-mode" => {
                                !active && self.server.props.require_authentication().is_err()
                            }
                            _ => true,
                        };
                    let mut v = self.server.props.get(&key).unwrap_or_default().to_owned();
                    let previous = v.clone();
                    child(ui, input, ("property", &key), |ui| {
                        if key == "online-mode" || boolean(&key, &v) {
                            let mut checked = v.eq_ignore_ascii_case("true");
                            if check_id(
                                ui,
                                egui::Id::new(("server-property", &key)),
                                input.translate(vec2(4., 0.)),
                                &mut checked,
                                "",
                                can_edit,
                                15.,
                            )
                            .changed()
                            {
                                v = checked.to_string();
                            }
                        } else if !choices(&key).is_empty() {
                            if let Some(i) = select_box(ui, input, &v, choices(&key), can_edit, 15.)
                            {
                                v = choices(&key)[i].to_string();
                            }
                        } else if let Some(bounds) = range(&key)
                            && let Ok(mut n) = v.parse::<i32>()
                        {
                            let before = n;
                            small_input(can_edit).number(ui, input, &mut n, bounds);
                            if before != n {
                                v = n.to_string();
                            }
                        } else {
                            let field = Entry {
                                password: confidential(&key),
                                ..small_input(can_edit)
                            };
                            field.text(ui, input, &mut v, "");
                        }
                    });
                    if v != previous {
                        self.server.props.set(&key, &v)?;
                    }
                }
            }
            row(ui, 9.);
        }
        if modified && !ui.is_rect_visible(top) {
            let footer = row(ui, 57.);
            if pack_button(
                ui,
                at(footer.right() - 144., footer.top(), 144., 42.),
                "Save changes",
                true,
                enabled,
            ) {
                self.apply_properties(item, active)?;
            }
        }
        Ok(())
    }

    fn apply_properties(&mut self, item: &Instance, active: bool) -> Result<()> {
        let edit = &self.server.editor;
        let mut cfg = self.server.config.clone();
        let props = &self.server.props;
        for (key, v) in props.entries() {
            if edit.original.get(key) == Some(v) {
                continue;
            }
            if let Some(limit) = range(key) {
                ensure!(
                    v.parse::<i32>().is_ok_and(|n| limit.contains(&n)),
                    "Invalid {}",
                    label(key)
                );
            }
            if key == "server-port" {
                cfg.port = v.parse()?;
            }
        }
        self.hub
            .save(&item.id, &cfg, Some((props, self.server.stamp.clone())))?;
        self.server.load(item)?;
        self.server.editor.restart = active;
        self.notify("Server properties saved.");
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_network_properties(&mut self) {
        self.server.editor.expanded[2] = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_preserve_unknowns_and_do_not_search_secrets() -> Result<()> {
        let props=Properties::parse(b"rcon.password=not-public\nonline-mode=true\nlevel-name=Friends\ndifficulty=easy\ncustom-toggle=true\n")?;
        assert_eq!(
            rows(&props, "authentication"),
            [(2, vec!["online-mode".to_string()])]
        );
        assert_eq!(
            rows(&props, "friends"),
            [(1, vec!["level-name".to_string()])]
        );
        assert_eq!(
            rows(&props, "custom"),
            [(4, vec!["custom-toggle".to_string()])]
        );
        let all = rows(&props, "");
        assert_eq!(
            all.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            [0, 1, 2, 4]
        );
        assert!(all.iter().all(|(_, keys)| !keys.is_empty()));
        assert!(rows(&Properties::parse(b"")?, "").is_empty());
        assert!(rows(&props, "not-public").is_empty());
        assert_eq!(choices("difficulty").len(), 4);
        Ok(())
    }
}
