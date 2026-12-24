use super::*;

fn entry(enabled: bool) -> Entry {
    Entry {
        fill: NIGHT,
        border: PANEL,
        px: 16.,
        radius: 8,
        padding: 12.,
        enabled,
        ..Default::default()
    }
}

impl Desktop {
    fn server_options(&mut self, ui: &mut Ui, b: &crate::packs::input::Bundle, editable: bool) {
        let advice = &b.server_advice;
        let count = advice.player_only.len();
        if advice.unavailable {
            ui.add_space(12.);
            text(
                ui,
                "Couldn’t check which mods are player-only. Using the pack’s server list.",
            );
        }
        if count > 0 {
            ui.add_space(14.);
            // A repair replays the installed choices, including choices from
            // older versions. It does not query the current Modrinth catalog.
            let (label, key, hint) = if self.pack.repair {
                (
                    if count == 1 {
                        "Keep 1 saved exclusion".into()
                    } else {
                        format!("Keep {count} saved exclusions")
                    },
                    "Saved exclusions",
                    "This server was installed without these files.",
                )
            } else {
                (
                    if count == 1 {
                        "Skip 1 player-only mod".into()
                    } else {
                        format!("Skip {count} player-only mods")
                    },
                    "Player-only mods",
                    "Modrinth marks these as client-only. Players still get them.",
                )
            };
            let bounds = ui.available_rect_before_wrap();
            let open = self.pack.expanded_sections.contains(key);
            ui.scope(|ui| {
                ui.set_width((bounds.width() - 120.).max(1.));
                self.server_choice(ui, &advice.player_only, &label, hint, editable);
            });
            let r = at(bounds.right() - 106., bounds.top() + 2., 106., 38.);
            let action = if open { "Hide list" } else { "View list" };
            let link = hit(ui, r, action, true);
            let color = if link.hovered() { WHITE } else { LIGHT };
            left(
                ui,
                r.left_center() + vec2(8., 0.),
                action,
                medium(15.),
                color,
            );
            glyph(
                ui,
                r.right_center() - vec2(16., 0.),
                if open {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                },
                16.,
                color,
            );
            focus(ui, &link);
            if link.clicked() && !self.pack.expanded_sections.insert(key.into()) {
                self.pack.expanded_sections.remove(key);
            }
            if open {
                file_list::paths(ui, key, count, |i| &advice.player_only[i].path);
            }
        }
    }

    fn server_choice(
        &mut self,
        ui: &mut Ui,
        files: &[crate::packs::input::Choice],
        label: &str,
        hint: &str,
        editable: bool,
    ) {
        let mut checked = self.pack.choices.contains(&files[0].id);
        if check_item(ui, label, hint, &mut checked, editable && !self.pack.repair) {
            self.pack.select_files(files, checked);
        }
    }

    pub(super) fn archive_options(
        &mut self,
        ui: &mut Ui,
        data: &Arc<Selected>,
        editable: bool,
    ) -> Result<()> {
        let b = &data.bundle;

        let runtime = b.runtime.as_ref().or_else(|| {
            self.pack
                .current
                .as_ref()
                .filter(|_| self.pack.repair)
                .map(|p| &p.runtime)
        });
        let known = runtime.is_some();
        if let Some(runtime) = runtime {
            text(ui, &runtime_label(runtime));
        } else if !b.needs_root() && !self.pack.files_only {
            text(
                ui,
                "No game version detected. Enter the versions listed by the pack author.",
            );
        }
        if b.needs_root() || b.roots.len() > 1 && !self.pack.repair {
            ui.add_space(16.);
            heading(ui, "Which folder contains the server?");
            for folder in &b.roots {
                let r = row(ui, 45.);
                let resp = hit(ui, r, folder, editable);
                let chosen = b.selected_root.as_ref() == Some(folder);
                surface(
                    ui,
                    r,
                    8,
                    tint(MP_CARD, &resp),
                    Stroke::new(1_f32, if chosen { MP_ACCENT } else { MP_BORDER }),
                );
                let dot = r.left_center() + vec2(21., 0.);
                ui.painter().circle_stroke(
                    dot,
                    6.,
                    Stroke::new(1_f32, if chosen { MP_ACCENT } else { MP_FADE }),
                );
                if chosen {
                    ui.painter().circle_filled(dot, 3., MP_ACCENT);
                }
                let name = if folder.is_empty() {
                    "Archive root"
                } else {
                    folder.as_str()
                };
                truncate(
                    ui,
                    at(r.left() + 38., r.top() + 9., r.width() - 52., 24.),
                    name,
                    bold(16.),
                    WHITE,
                    Align::Min,
                );
                focus(ui, &resp);
                if resp.clicked() && !chosen {
                    let (selection, key, repair) = (data.clone(), folder.clone(), self.pack.repair);
                    self.run(
                        "Inspecting server root",
                        move |hub, job| {
                            selection
                                .choose_root(&key, &job)?
                                .with_server_options(&hub.web, None, &job)
                        },
                        move |app, new| {
                            let config = app.setup.config.clone();
                            app.choose_pack(new, repair)?;
                            app.setup.config = config;
                            Ok(())
                        },
                    );
                }
                ui.add_space(10.);
            }
        }
        if !b.needs_root() && !known && !self.pack.files_only {
            ui.add_space(12.);
            let labels = row(ui, 27.);
            let line = row(ui, 42.);
            let w = (line.width() - 32.) / 3.;
            let field = |i: usize| {
                at(
                    line.left() + i as f32 * (w + 16.),
                    line.top(),
                    w,
                    line.height(),
                )
            };
            for (i, name) in ["Minecraft version", "Loader", "Loader version"]
                .into_iter()
                .enumerate()
            {
                left(
                    ui,
                    egui::pos2(field(i).left(), labels.center().y),
                    name,
                    medium(15.),
                    DIM,
                );
            }
            entry(editable).text(ui, field(0), &mut self.setup.mc, "e.g. 1.21.1");
            let families = ["vanilla", "fabric", "forge", "neoforge", "quilt"];
            let value = if self.setup.loader.is_empty() {
                "Select loader"
            } else {
                &self.setup.loader
            };
            if let Some(i) = select_box(ui, field(1), value, &families, editable, 16.)
                && self.setup.loader != families[i]
            {
                self.setup.loader = families[i].into();
                self.setup.version.clear();
            }
            let vanilla = self.setup.loader == "vanilla";
            entry(editable && !vanilla).text(
                ui,
                field(2),
                &mut self.setup.version,
                if vanilla { "Not needed" } else { "Version" },
            );
        }
        if self.page == Page::PackSetup && !self.pack.files_only {
            let config = &mut self.setup.config;
            ui.add_space(17.);
            let labels = row(ui, 28.);
            let line = row(ui, 42.);
            let w = (line.width() * 0.19).clamp(104., 164.);
            for (i, label) in ["RAM (GB)", "Server port", "Network access"]
                .into_iter()
                .enumerate()
            {
                left(
                    ui,
                    labels.left_center() + vec2(i as f32 * (w + 14.), 0.),
                    label,
                    medium(15.),
                    DIM,
                );
            }
            entry(editable).number(
                ui,
                at(line.left(), line.top(), w, line.height()),
                &mut config.max_ram,
                1..=64,
            );
            entry(editable).number(
                ui,
                at(line.left() + w + 14., line.top(), w, line.height()),
                &mut config.port,
                1025..=65535,
            );
            let start = (w + 14.) * 2.;
            let r = at(
                line.left() + start,
                line.top(),
                line.width() - start,
                line.height(),
            );
            let labels = ["Pack default", "This computer only"];
            if let Some(i) = select_box(
                ui,
                r,
                labels[usize::from(config.network_access == "loopback")],
                &labels,
                editable,
                16.,
            ) {
                config.network_access = ["pack-default", "loopback"][i].into();
            }
            ui.add_space(11.);
            text(
                ui,
                if config.network_access == "loopback" {
                    "Only players on this computer can connect."
                } else {
                    "The pack’s network settings may allow other devices to connect."
                },
            );
        }
        self.server_options(ui, b, editable);
        if !b.optional.is_empty() {
            ui.add_space(16.);
            heading(ui, "Optional pack files");
            for file in &b.optional {
                let mut yes = self.pack.choices.contains(&file.id);
                ui.add_space(12.);
                if check_item(ui, &file.path, "", &mut yes, editable && !self.pack.repair) {
                    self.pack.select_files(std::slice::from_ref(file), yes);
                }
            }
        }
        Ok(())
    }

    pub(super) fn conflict_resolution(&mut self, ui: &mut Ui, plan: &Review) -> Result<()> {
        let enabled = !self.busy();
        conflicts::choose(ui, plan, &mut self.pack.decisions, enabled);
        row(ui, 8.);
        if self.pack.selected.is_none() {
            self.resolve_button(ui, plan);
        }
        Ok(())
    }

    pub(super) fn resolve_button(&mut self, ui: &mut Ui, plan: &Review) {
        let enabled = !self.busy() && conflicts::answered(plan, &self.pack.decisions);
        let r = row(ui, 45.81);
        if pack_button(
            ui,
            at(r.left(), r.top(), 185., r.height()),
            "Review choices",
            true,
            enabled,
        ) && let Some(plan) = self.pack.review.clone()
        {
            let decisions = self.pack.decisions.clone();
            self.run(
                "Reviewing file choices",
                move |_, job| {
                    plan.verify_inputs(&job)?;
                    plan.validate_choices(&decisions)
                },
                |app, _| {
                    app.pack.resolved = true;
                    Ok(())
                },
            );
        }
    }
}
