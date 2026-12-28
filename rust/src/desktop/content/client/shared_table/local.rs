use super::*;

impl Desktop {
    fn expand_local(&mut self, file: String, id: String) {
        if !self.content.expanded.insert(file.clone()) {
            self.content.expanded.remove(&file);
        } else if !self.content.local_versions.contains_key(&id) {
            let kind = self.content.location.kind();
            self.run(
                "Loading versions",
                move |hub, _| {
                    let mut versions = catalog::versions(&hub.web, &id, kind, "", "")?;
                    versions.truncate(10);
                    Ok((id, versions))
                },
                |app, (id, versions)| {
                    app.content.local_versions.insert(id, versions);
                    Ok(())
                },
            );
        }
    }

    pub(in crate::desktop::content::client) fn local_table(
        &mut self,
        ui: &mut Ui,
        writable: bool,
    ) -> Result<()> {
        let name = self.content.location.title();
        let mods = self.content.location == Location::Mods;
        let mut event = None;
        let mut choose = None;
        let mut update_row = None;
        let mut expand = None;
        let mut check_updates = false;
        let mut review = false;
        let paired = self.friend.managed;
        let scanning = mods && (self.checking_client_mods() || self.content.update_scan.is_some());
        let count = self
            .content
            .data
            .items
            .iter()
            .filter(|v| !v.managed)
            .count();
        let personal = self.standalone() || paired;
        if count == 0 {
            return Ok(());
        }
        let connected = mods
            && !personal
            && self.friend.session.is_some()
            && self.content.data.unavailable.is_none();
        let required = if connected {
            self.content.data.remote.required_local.len()
        } else {
            0
        };
        let include_required = required > 0 && self.content.show_required_local;
        let visible = if include_required {
            count
        } else {
            count.saturating_sub(required)
        };
        row(ui, 14.);
        let head = row(ui, 60.);
        surface(ui, head, 9, PANEL, Stroke::NONE);
        let title = left(
            ui,
            head.left_center() + vec2(16., 0.),
            format!("My {name}"),
            medium(17.),
            WHITE,
        );
        let noun = if required > 0 && !include_required {
            "extra mod"
        } else if mods {
            "mod"
        } else {
            "file"
        };
        let badge = left(
            ui,
            title.right_center() + vec2(14., 0.),
            format!("{visible} {noun}{}", if visible == 1 { "" } else { "s" }),
            regular(14.),
            MUTED,
        );
        let width = if personal { 137. } else { 102. };
        let r = at(
            head.right() - width - 13.,
            head.center().y - 18.,
            width,
            36.,
        );
        if personal {
            if ActionStyle::Secondary.button(
                ui,
                r,
                Some(Icon::FolderOpen),
                "Choose files",
                writable,
                14.,
            ) {
                self.import_picker();
            }
        } else if visible > 0 {
            toggle(ui, r, &mut self.content.personal_collapsed);
        }
        if required > 0 {
            let end = if visible > 0 {
                r.left() - if count > required { 178. } else { 10. }
            } else {
                r.right()
            };
            let slot = if end - badge.right() > 188. {
                at(end - 178., r.top(), 178., 36.)
            } else {
                let more = row(ui, 42.);
                at(more.right() - 178., more.top() + 3., 178., 36.)
            };
            let action = if include_required { "Hide" } else { "Show" };
            if ActionStyle::Secondary.button(
                ui,
                slot,
                None,
                &format!("{action} required ({required})"),
                true,
                14.,
            ) {
                self.content.show_required_local = !include_required;
                self.content.personal_collapsed = false;
            }
            if visible == 0 {
                return Ok(());
            }
        }
        if mods && count > required {
            let label = if scanning {
                self.short_check_label()
            } else {
                "Check for updates".into()
            };
            check_updates = pack_button(
                ui,
                at(r.left() - 168., r.top(), 158., 36.),
                &label,
                false,
                writable && !scanning,
            );
        }
        if personal || !self.content.personal_collapsed {
            if personal {
                let x = badge.right() + 16.;
                let end = r.left() - if mods { 178. } else { 10. };
                let field = if end - x >= 150. {
                    at(x, head.center().y - 20., end - x, 40.)
                } else {
                    row(ui, 42.)
                };
                self.library_search(ui, field);
            }
            let mut view = self.content.library;
            let report = self.client_mod_check();
            let filter = if personal { &self.content.filter } else { "" };
            let mut list = self.content.data.index().matching(filter);
            list.retain(|r| {
                !self.content.data.items[r.index].managed
                    && (required == 0
                        || include_required
                        || !self.content.data.remote.required_local.contains(&r.index))
            });
            if list.is_empty() {
                let r = row(ui, 54.);
                mid(ui, r.center(), "No matching files", regular(15.), DIM);
            } else {
                column_header(ui, mods, &mut view);
            }
            let split = list.partition_point(|r| self.content.data.items[r.index].enabled);
            if mods {
                view.arrange(&mut list, split, self.content.updates.as_deref());
            }
            for (idx, entry) in list.iter().enumerate() {
                let item = &self.content.data.items[entry.index];
                let duplicate = self
                    .content
                    .data
                    .index()
                    .duplicates
                    .contains_key(&entry.index);
                if mods {
                    let i = usize::from(idx >= split);
                    if idx == 0 || idx == split {
                        let (label, n) = if i == 0 {
                            ("Enabled mods", split)
                        } else {
                            ("Disabled mods", list.len() - split)
                        };
                        let r = row(ui, SECTION_HEIGHT);
                        view.section(ui, r, i, label, n);
                    }
                    if view.folded[i] {
                        continue;
                    }
                }
                let r = row(ui, 53.);
                let open = self.content.expanded.contains(&item.file);
                if ui.is_rect_visible(r) {
                    let mut cols = Columns::new(r, mods);
                    surface(
                        ui,
                        r,
                        0,
                        if ui.rect_contains_pointer(r) {
                            BUTTON
                        } else {
                            PANEL
                        },
                        Stroke::NONE,
                    );
                    rule(ui, r.left(), r.bottom() - 1., r.width(), BORDER);
                    if !mods && !item.project_id.is_empty() {
                        let but = at(cols.title.left(), r.top(), 19., r.height());
                        let b = hit(ui, but, "Toggle versions", writable);
                        glyph(
                            ui,
                            but.center(),
                            if open {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            },
                            17.,
                            LIGHT,
                        );
                        focus(ui, &b);
                        if b.clicked() && writable {
                            expand = Some((item.file.clone(), item.project_id.clone()));
                        }
                        cols.title.min.x += 22.;
                    }
                    let title = if mods { &item.name } else { &item.file };
                    let text = hit(ui, cols.title, title, writable).on_hover_text(&item.file);
                    if mods {
                        mod_icon(
                            ui,
                            at(cols.title.left(), cols.title.center().y - 14., 28., 28.),
                            item,
                        );
                        cols.title.min.x += 36.;
                    }
                    truncate(ui, cols.title, title, medium(14.4), INK, Align::Min);
                    if writable {
                        text.context_menu(|ui| {
                            if item.project_id.is_empty() {
                                if ui.button("Match").clicked() {
                                    event = Some(RowAction::Match(item.clone()));
                                    ui.close();
                                }
                            } else if ui.button("Versions").clicked() {
                                event = Some(RowAction::Versions(item.clone()));
                                ui.close();
                            }
                            if item.matched && ui.button("Reset Modrinth match").clicked() {
                                event = Some(RowAction::ResetMatch(item.clone()));
                                ui.close();
                            }
                        });
                    }
                    if mods {
                        tag(
                            ui,
                            cols.status,
                            if duplicate {
                                "Duplicate"
                            } else if item.enabled {
                                "Enabled"
                            } else {
                                "Disabled"
                            },
                            if duplicate {
                                WARN
                            } else if item.enabled {
                                GOOD
                            } else {
                                MUTED
                            },
                        );
                    }
                    tag(
                        ui,
                        cols.version,
                        if item.version.is_empty() {
                            "—"
                        } else {
                            &item.version
                        },
                        DIM,
                    );
                    if duplicate {
                        if ActionStyle::Secondary.button(
                            ui,
                            cols.update.shrink2(vec2(6., 9.)),
                            None,
                            "Keep this",
                            writable,
                            12.,
                        ) {
                            event = Some(self.content.data.copy_choice(entry));
                        }
                    } else if let Some((_, update)) = self
                        .content
                        .updates
                        .iter()
                        .flatten()
                        .find(|(v, _)| same_entry(v, item))
                    {
                        let b = cols.update.shrink2(vec2(6., 9.));
                        let label = if mods {
                            format!("↑ {}", update.number)
                        } else {
                            format!("Update to {}", update.number)
                        };
                        if ActionStyle::Primary.button(ui, b, None, &label, writable, 12.) {
                            if mods {
                                update_row = Some((item.clone(), update.clone()));
                            } else {
                                choose = Some((item.clone(), update.clone()));
                            }
                        }
                    } else if let Some(pair) = self
                        .content
                        .data
                        .linked_update(item, self.content.updates.as_deref())
                    {
                        if library::linked_button(
                            ui,
                            cols.update.shrink2(vec2(6., 0.)),
                            &pair.0,
                            writable,
                        ) {
                            update_row = Some(pair.clone());
                        }
                    } else if mods
                        && report
                            .is_some_and(|r| r.incompatible.iter().any(|v| same_entry(v, item)))
                    {
                        review |= ActionStyle::Stop.button(
                            ui,
                            cols.update.shrink2(vec2(6., 9.)),
                            None,
                            "Incompatible",
                            writable,
                            12.,
                        );
                    } else if scanning && item.enabled && !item.project_id.is_empty() {
                        tag(ui, cols.update, "Checking…", WARN);
                    } else if mods
                        && report.is_some_and(|r| {
                            r.unknown.iter().any(|v| same_entry(v, item))
                                || r.errors.iter().any(|(v, _)| same_entry(v, item))
                        })
                    {
                        tag(ui, cols.update, "Unknown", WARN);
                    } else if mods
                        && !paired
                        && !report.is_some_and(|r| r.compatible.iter().any(|v| same_entry(v, item)))
                        || (!mods || paired)
                            && self.content.updates.is_none()
                            && self.content.update_scan.is_none()
                    {
                        tag(ui, cols.update, "—", DIM);
                    } else if (!mods || paired)
                        && (item.project_id.is_empty() || self.content.update_scan.is_some())
                    {
                        tag(
                            ui,
                            cols.update,
                            if item.project_id.is_empty() {
                                "—"
                            } else {
                                "Checking…"
                            },
                            WARN,
                        );
                    } else {
                        tag(ui, cols.update, "Up to date", GOOD);
                    }
                    let mut del = cols.actions.shrink2(vec2(10., 9.));
                    if mods {
                        let button = at(del.left(), del.top(), del.width() - 39., del.height());
                        del.min.x = del.right() - 34.;
                        if ActionStyle::Secondary.button(
                            ui,
                            button,
                            None,
                            if item.enabled { "Disable" } else { "Enable" },
                            writable,
                            14.,
                        ) {
                            event = Some(RowAction::Edit(item.clone(), Edit::Toggle));
                        }
                    }
                    if remove_button(
                        ui,
                        egui::Id::new(("client-delete", &item.file)),
                        del,
                        writable,
                    ) {
                        event = Some(RowAction::Edit(item.clone(), Edit::Delete));
                    }
                }
                if open
                    && let Some(release) = version_list(
                        ui,
                        self.content.local_versions.get(&item.project_id),
                        writable,
                    )
                {
                    choose = Some((item.clone(), release));
                }
            }
            self.content.library = view;
            row(ui, 1.);
        }
        if review {
            self.review_client_mods();
        } else if check_updates && paired {
            self.check_updates()?;
        } else if check_updates {
            self.check_client_updates(true)?;
        } else if let Some(op) = event {
            self.handle_row(op)?;
        } else if let Some((item, release)) = update_row {
            self.review_update(item, release)?;
        } else if let Some((item, release)) = choose {
            self.content.locations = vec![item.location];
            self.release_selected(release)?;
        } else if let Some((name, project)) = expand {
            self.expand_local(name, project);
        }
        Ok(())
    }
}

fn version_list(ui: &mut Ui, versions: Option<&Vec<Release>>, on: bool) -> Option<Release> {
    let mut r = line(ui, 42.);
    if versions.is_none_or(Vec::is_empty) {
        left(
            ui,
            r.left_center() + vec2(8., 0.),
            if versions.is_some() {
                "No versions found."
            } else {
                "Loading versions…"
            },
            regular(13.),
            STEEL,
        );
    }
    let mut x = r.left() + 7.;
    for item in versions.into_iter().flatten().take(10) {
        let w = (width(ui, &item.number, medium(12.)) + 16.).min(r.width() - 14.);
        if x + w > r.right() - 6. {
            r = line(ui, 42.);
            x = r.left() + 7.;
        }
        let b = at(x, r.top() + 3., w, 22.);
        let resp = hit(ui, b, &item.number, on).on_hover_text(item.mc.join(", "));
        surface(ui, b, 11, tint(PANEL, &resp), Stroke::new(1_f32, EDGE));
        truncate(
            ui,
            b.shrink2(vec2(4., 0.)),
            &item.number,
            medium(12.),
            WHITE,
            Align::Center,
        );
        focus(ui, &resp);
        if on && resp.clicked() {
            return Some(item.clone());
        }
        x += w + 6.;
    }
    None
}
