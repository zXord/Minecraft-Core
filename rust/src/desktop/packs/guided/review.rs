use super::*;

pub(super) fn detail(ui: &mut Ui, name: &str, value: &str) {
    let w = ui.available_width() - 140.;
    let h = lines_height(ui, w, value, regular(16.), 24.).max(24.);
    let r = row(ui, h);
    left(ui, r.min + vec2(0., 12.), name, regular(16.), MP_FADE);
    paragraph(
        ui,
        at(r.left() + 140., r.top(), w, h),
        value,
        regular(16.),
        WHITE,
        24.,
        false,
    );
}

/// Show the same files that the plan and explicit conflict decisions affect.
/// Keep large pack lists out of the layout until the user opens them.
fn changes(ui: &mut Ui, plan: &Review, decisions: &Decisions, expanded: &mut bool) {
    let c = &plan.changes;
    let groups = [
        ("removed", "Remove", &c.removals, WARN),
        ("replaced", "Replace", &c.replacements, LIGHT),
        ("added", "Add", &c.additions, GOOD),
        ("kept", "Keep", &c.preserved, DIM),
    ];
    let mut totals = groups.map(|(_, _, files, _)| files.len());
    let mut extra: [Vec<&str>; 4] = Default::default();
    for (path, choice) in decisions {
        let group = match choice {
            Decision::UsePack if !plan.replaces(path) => 0,
            Decision::UsePack => 1,
            Decision::KeepMine => 3,
            Decision::KeepBoth => {
                if let Some(copy) = plan.alternate(path) {
                    totals[2] += 1;
                    if *expanded {
                        extra[2].push(copy);
                    }
                }
                3
            }
        };
        totals[group] += 1;
        if *expanded {
            extra[group].push(path);
        }
    }
    let total = totals.iter().sum::<usize>();
    if total == 0 {
        return;
    }
    let caption = totals
        .iter()
        .enumerate()
        .filter(|(_, n)| **n != 0)
        .map(|(i, n)| format!("{} {}", number(*n as u64), groups[i].0))
        .collect::<Vec<_>>()
        .join("   ·   ");
    let r = row(ui, 49.);
    let label = if *expanded {
        "Hide files"
    } else {
        "View files"
    };
    let action = hit(ui, r, label, true);
    surface(ui, r, 9, tint(DARK, &action), Stroke::new(1_f32, BORDER));
    let summary = at(r.left() + 14., r.top(), r.width() - 150., r.height());
    truncate(
        ui,
        summary,
        &caption,
        medium(16.),
        if totals[0] > 0 { WARN } else { WHITE },
        Align::Min,
    );
    end(
        ui,
        r.right_center() - vec2(39., 0.),
        label,
        medium(15.),
        LIGHT,
    );
    glyph(
        ui,
        r.right_center() - vec2(20., 0.),
        if *expanded {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        },
        18.,
        LIGHT,
    );
    focus(ui, &action);
    if action.on_hover_text(&caption).clicked() {
        *expanded = !*expanded;
        ui.ctx().request_repaint();
        return;
    }
    if !*expanded {
        return;
    }
    ui.add_space(5.);
    ScrollArea::vertical()
        .id_salt("server-plan-files")
        .max_height(224.)
        .show_rows(ui, 32., total, |ui, range| {
            for i in range {
                let mut offset = i;
                for (j, (_, action, items, color)) in groups.iter().enumerate() {
                    if offset >= totals[j] {
                        offset -= totals[j];
                        continue;
                    }
                    let path = if offset < items.len() {
                        items[offset].as_str()
                    } else {
                        extra[j][offset - items.len()]
                    };
                    let line = row(ui, 32.);
                    left(
                        ui,
                        line.left_center() + vec2(14., 0.),
                        *action,
                        medium(15.),
                        *color,
                    );
                    let name = at(
                        line.left() + 101.,
                        line.top(),
                        line.width() - 127.,
                        line.height(),
                    );
                    path_label(ui, name, path, 15., WHITE);
                    ui.interact(name, ui.id().with(("file", i)), egui::Sense::hover())
                        .on_hover_text(path);
                    break;
                }
            }
        });
}

fn destination(ui: &mut Ui, item: &Instance) {
    let r = row(ui, 32.);
    let folder = item.path.display().to_string();
    let name = at(r.left() + 140., r.top(), r.width() - 140., r.height());
    left(ui, r.left_center(), "Server folder", regular(16.), MP_FADE);
    path_label(ui, name, &folder, 16., WHITE);
    ui.interact(name, ui.id().with("server-folder"), egui::Sense::hover())
        .on_hover_text(folder);
}

fn removal(ui: &mut Ui, plan: &Review) {
    if plan.action == Action::Detach {
        strip(
            ui,
            "Keep all files",
            "Edit mods individually. Pack updates and client pairing stop. Your worlds, files and history stay.",
        );
    } else {
        let count = file_count(plan.changes.removals.len());
        strip(
            ui,
            &format!("Remove {count} after creating a restore point"),
            "Your worlds, additions and modified files stay. You may need to reinstall the server before it can run.",
        );
    }
}

impl Desktop {
    pub(in crate::desktop::packs) fn change_plan(&mut self) {
        if self.pack.restore.is_some() && !self.pack.rollback {
            self.go(Page::Backups);
            return;
        }
        if self.pack.resolved
            && self
                .pack
                .review
                .as_ref()
                .is_some_and(|p| !p.changes.conflicts.is_empty() && !conflicts::optional(p))
        {
            // Leave choices intact when stepping back to edit a resolved conflict.
            self.pack.resolved = false;
            self.pack.eula = false;
            self.pack.allow_world = false;
            return;
        }
        if self.page == Page::PackSetup {
            self.setup.reset_destination();
            self.pack.files_only = false;
        }
        self.pack.restore = None;
        self.pack.target = None;
        self.pack.review = None;
        self.pack.resolved = false;
        self.pack.decisions.clear();
        self.pack.allow_world = false;
        self.pack.eula = false;
    }
    pub(super) fn review_header(&mut self, ui: &mut Ui, name: &str) -> bool {
        let action = if self.pack.restore.is_some() {
            if self.pack.rollback {
                "Restore points"
            } else {
                "Back to backups"
            }
        } else if self
            .pack
            .review
            .as_ref()
            .is_some_and(|p| !p.changes.conflicts.is_empty() && !conflicts::optional(p))
        {
            "Edit file choices"
        } else if self.pack.selected.is_none() {
            "Cancel"
        } else {
            "Change selection"
        };
        let r = row(ui, 50.);
        truncate(
            ui,
            at(r.left(), r.top(), r.width() - 173., r.height()),
            name,
            bold(25.),
            WHITE,
            Align::Min,
        );
        if pack_button(ui, right_button(r, 151.), action, false, !self.busy()) {
            self.change_plan();
            return false;
        }
        ui.add_space(9.);
        true
    }
    fn review_footer(&mut self, ui: &mut Ui, plan: &Review, new: bool) -> Result<()> {
        let busy = self.busy();
        let detach = plan.action == Action::Detach;
        let uninstall = plan.action == Action::Uninstall;
        let destructive = detach || uninstall;
        let mut ready = !busy && !self.pack.destination_changed;
        if let Some(space) = plan.space
            && let Err(e) = space
                .for_start(plan::Start {
                    running: self.pack.start_after,
                    test_before_update: self.pack.test_before_update,
                    ..Default::default()
                })
                .check()
        {
            strip(ui, "Check disk space", &e.to_string());
            ui.add_space(16.);
            ready = false;
        }
        if plan.retained_world_risk {
            strip(
                ui,
                "This change could damage your world",
                "Changing versions or loaders can make this world incompatible. A verified restore point will be saved first.",
            );
            ui.add_space(16.);
            check_item(
                ui,
                "I understand the risk to this world.",
                "",
                &mut self.pack.allow_world,
                !busy,
            );
            ready &= self.pack.allow_world;
            ui.add_space(16.);
        }
        if !destructive && plan.action != Action::FilesOnly {
            if self.pack.needs_eula {
                ui.add_enabled_ui(!busy, |ui| setup::eula(ui, &mut self.pack.eula));
                ready &= self.pack.eula;
                ui.add_space(7.);
            }
            if new {
                let r = row(ui, 34.);
                let split = (r.width() * 0.5).min(265.);
                self.setup
                    .import_check(ui, at(r.left(), r.top(), split - 6., r.height()), !busy);
                if self.setup.import_after {
                    self.pack.start_after = false;
                }
                check(
                    ui,
                    at(r.left() + split, r.top(), r.width() - split, r.height()),
                    &mut self.pack.start_after,
                    "Start server after install",
                    !busy && !self.setup.import_after,
                    15.,
                );
            } else {
                let (test, start) = if plan.action == Action::Install {
                    (
                        "Test startup before installing",
                        "Start server after install",
                    )
                } else if plan.action == Action::Repair {
                    ("Test startup before repairing", "Start server after repair")
                } else {
                    ("Test startup before updating", "Start server after update")
                };
                let r = row(ui, 34.);
                let split = (r.width() * 0.52).min(286.);
                check(
                    ui,
                    at(r.left(),r.top(),split-4.,r.height()),
                    &mut self.pack.test_before_update,
                    test,
                    !busy,
                    15.
                )
                    .on_hover_text("Boot a private copy once. If startup fails, keep the original server. This can take several minutes.");
                check(
                    ui,
                    at(r.left() + split, r.top(), r.width() - split, r.height()),
                    &mut self.pack.start_after,
                    start,
                    !busy,
                    15.,
                )
                .on_hover_text("Start the installed server and leave it running.");
            }
            ui.add_space(if ui.ctx().content_rect().height() < 640. {
                7.
            } else {
                16.
            });
        }
        let label = if busy {
            "Starting…"
        } else if detach {
            "Detach and keep all files"
        } else if uninstall {
            "Remove managed pack files"
        } else if plan.action == Action::FilesOnly {
            "Import files"
        } else if new && self.setup.import_after {
            "Install, then import"
        } else if new && self.pack.start_after {
            "Install and start"
        } else if new {
            "Install server files"
        } else if plan.action == Action::Update {
            "Update modpack"
        } else {
            "Apply changes"
        };
        let r = row(ui, 45.81);
        let w = (width(ui, label, bold(16.)) + 65.).min(r.width());
        let b = at(r.left(), r.top(), w, r.height());
        let style = if uninstall {
            ActionStyle::Stop
        } else {
            ActionStyle::Primary
        };
        let icon = if uninstall {
            Icon::Trash2
        } else if detach {
            Icon::Folder
        } else {
            Icon::Check
        };
        let clicked = style.button(ui, b, Some(icon), label, ready, 16.);
        if clicked {
            if detach {
                self.confirm(
                    crate::desktop::Confirmation::Standard,
                    "Detach modpack management?",
                    "The server will stop and save a restore point. Your files stay. Pack updates and client pairing will stop.",
                    "Detach",
                    Self::apply_pack,
                );
            } else if uninstall {
                self.confirm(crate::desktop::Confirmation::Destructive,
                    "Remove managed pack files?",
                    "Only the unchanged files listed here will be removed. Your worlds and edits stay.",
                    "Remove managed files",
                    Self::apply_pack,
                );
            } else if self
                .pack
                .target
                .as_ref()
                .is_some_and(|target| self.hub.active(&target.id))
            {
                self.confirm(
                    crate::desktop::Confirmation::Standard,
                    "Apply changes",
                    "Minecraft will stop before applying the reviewed changes.",
                    "Apply",
                    Self::apply_pack,
                );
            } else {
                self.apply_pack()?;
            }
        }
        Ok(())
    }

    pub(super) fn lifecycle_review(&mut self, ui: &mut Ui, plan: &Review) -> Result<()> {
        let item = self.pack.target.clone().context("Missing target")?;
        let result = panel(ui, |ui| -> Result<()> {
            if !self.review_header(ui, &plan.title) {
                return Ok(());
            }
            // The active server is already in the header on tall displays.
            // On small ones keep its name with the release and fit the action
            // above the dock without losing the restore-point information.
            let compact = ui.ctx().content_rect().height() < 640. && conflicts::optional(plan);
            if !compact {
                detail(ui, "Server", &item.name);
            }
            let destructive = matches!(plan.action, Action::Detach | Action::Uninstall);
            if let Some(source) = self
                .pack
                .selected
                .as_ref()
                .map(|d| &d.source)
                .or_else(|| self.pack.current.as_ref()?.source.as_ref())
            {
                ui.add_space(4.);
                let provider = match source.identity {
                    Identity::Local { .. } => "Local archive",
                    Identity::Github { .. } => "GitHub Releases",
                    Identity::Modrinth { .. } => "Modrinth",
                };
                let release = if source.version == "local" || source.version.is_empty() {
                    provider.to_owned()
                } else {
                    format!("{provider} · {}", source.version)
                };
                let release = if compact {
                    format!("{}  ·  {release}", item.name)
                } else {
                    release
                };
                detail(
                    ui,
                    if destructive {
                        "Current release"
                    } else {
                        "Selected release"
                    },
                    &release,
                );
            }
            ui.add_space(4.);
            detail(
                ui,
                "Game",
                &plan
                    .runtime()
                    .map(runtime_label)
                    .unwrap_or_else(|| "Files only".into()),
            );
            ui.add_space(8.);
            if destructive {
                removal(ui, plan);
            } else if plan.action != Action::FilesOnly {
                text(
                    ui,
                    if self.pack.test_before_update && self.pack.start_after {
                        "Core will start a private test copy first, then start your server if it passes."
                    } else if self.pack.test_before_update {
                        "A private copy will start first. A failed test leaves the original server in place."
                    } else if self.pack.start_after {
                        "Core will save a restore point, update the files and start your server."
                    } else {
                        "Core will save a restore point and check the files. The server will stay off."
                    },
                );
                ui.add_space(7.);
            }
            if conflicts::optional(plan) {
                let enabled = !self.busy();
                conflicts::summary(
                    ui,
                    plan,
                    &mut self.pack.decisions,
                    &mut self.pack.file_browser,
                    enabled,
                );
            } else if plan.action != Action::Detach {
                changes(ui, plan, &self.pack.decisions, &mut self.pack.show_changes);
            }
            ui.add_space(if compact { 4. } else { 10. });
            self.review_footer(ui, plan, false)
        });
        ui.add_space(64.);
        result
    }

    pub(in crate::desktop::packs) fn current_destination(
        &self,
        target: &Instance,
        plan: &Review,
    ) -> bool {
        self.setup.folder.as_ref() == Some(&target.path)
            && target
                .root()
                .is_ok_and(|root| root == *plan.root() && plan::check_destination(&root).is_ok())
    }

    fn refresh_stale_review(&mut self) -> Result<()> {
        let source = self
            .pack
            .selected
            .as_ref()
            .context("Choose a server pack")?
            .source
            .clone();
        self.setup.reset_destination();
        self.setup.name.clear();
        let github = std::mem::take(&mut self.pack.github);
        self.pack = Packs {
            github,
            ..Default::default()
        };
        if matches!(source.identity, Identity::Local { .. }) {
            self.error(anyhow::anyhow!(
                "Select the archive and folder again. Nothing was installed."
            ));
        } else {
            self.run(
                "Inspecting archive",
                move |hub, job| source.repair(&hub.web, None, &job),
                |app, selected| app.choose_pack(selected, false),
            );
        }
        Ok(())
    }

    pub(super) fn install_review(&mut self, ui: &mut Ui, plan: &Review) -> Result<()> {
        let was_stale = self.pack.destination_changed;
        let result = panel(ui, |ui| -> Result<()> {
            if !self.review_header(ui, &plan.title) {
                return Ok(());
            }
            let selected = self.pack.selected.as_ref().context("Missing archive")?;
            let target = self.pack.target.as_ref().context("Missing destination")?;
            let provider = match selected.source.identity {
                Identity::Github { .. } => "GitHub",
                Identity::Local { .. } => "Local archive",
                Identity::Modrinth { .. } => "Modrinth",
            };
            destination(ui, target);
            detail(ui, "Release", &format!("{provider}  ·  {}", plan.version));
            if plan.action == Action::FilesOnly {
                text(ui, "This copies the files. Set up Minecraft separately.");
            } else {
                if let Some(rt) = plan.runtime() {
                    detail(ui, "Game", &runtime_label(rt));
                }
                let cfg = &self.setup.config;
                let access = if cfg.network_access == "loopback" {
                    "This computer only"
                } else {
                    "Pack default network access"
                };
                detail(
                    ui,
                    "Server",
                    &format!("{} GB RAM  ·  Port {}  ·  {access}", cfg.max_ram, cfg.port),
                );
            }
            ui.add_space(18.);
            changes(ui, plan, &self.pack.decisions, &mut self.pack.show_changes);
            ui.add_space(14.);
            self.review_footer(ui, plan, true)
        });
        if self.pack.destination_changed {
            ui.add_space(16.);
            strip(
                ui,
                "Review could not continue",
                "The destination changed. Choose a folder again. Nothing was installed.",
            );
            let r = row(ui, 45.81);
            let retry = at(r.left(), r.top(), 235., r.height());
            if pack_button(ui, retry, "Review again", false, !self.busy()) {
                return self.refresh_stale_review();
            }
            if !was_stale {
                ui.scroll_to_rect(r, None);
            }
        }
        result
    }
}
