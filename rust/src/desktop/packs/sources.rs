use super::*;

#[cfg(test)]
impl Packs {
    pub(in crate::desktop) fn set_github(&mut self) {
        self.mode = 1;
    }
}

impl Desktop {
    /// Treat Escape and the visible back links as the same one-level navigation.
    /// A pending installation owns its ticket until the worker settles.
    pub(in crate::desktop) fn back_from_pack(&mut self) {
        if self.busy() || self.pack.operation_active() {
            return;
        }
        if self.pack.operation.is_some() {
            self.cancel_source();
            if self.page == Page::PackSetup {
                self.setup = Default::default();
            } else {
                self.refresh_pack();
            }
        } else if self.pack.review.is_some() || self.pack.restore.is_some() {
            self.change_plan();
        } else if self.pack.personal.take().is_some() {
            if self.pack.switching.is_some() && self.pack.mode == 2 {
                self.leave_personal_pack();
                return;
            }
            self.setup.reset_destination();
            self.pack.memory = None;
            self.pack.totals = None;
            self.pack.choices.clear();
            self.pack.expanded_sections.clear();
        } else if self.pack.selected.is_some() {
            self.another_asset();
        } else if self.pack.choosing {
            if self.pack.mode == 1 && self.pack.github.release.is_some() {
                self.leave_release();
            } else {
                self.leave_browser();
            }
        } else if self.page == Page::PersonalPack {
            self.leave_personal_pack();
        } else if self.page == Page::PackSetup {
            self.start_setup(Page::Method);
        } else if self.pack.sourcing || self.pack.rollback {
            self.cancel_source();
        }
    }

    pub(super) fn browser_back_label(&self) -> &'static str {
        if self.pack.switching.is_some()
            && (self.pack.versions || self.pack.picker.project.is_none())
        {
            "Back to pack versions"
        } else if self.pack.versions {
            "Back to versions"
        } else if self.pack.mode == 1 && self.pack.github.linked.is_some() {
            "Back to Modrinth"
        } else if self.pack.mode == 0 && self.pack.picker.project.is_some() {
            "Back to results"
        } else {
            "Change source"
        }
    }

    pub(super) fn leave_browser(&mut self) {
        if self.pack.switching.is_some()
            && (self.pack.versions || self.pack.picker.project.is_none())
        {
            self.leave_personal_pack();
        } else if self.pack.versions {
            self.cancel_source();
            self.pack.tab = 1;
        } else if self.pack.mode == 1 && self.pack.github.linked.is_some() {
            self.pack.mode = 0;
            self.pack.github = Default::default();
            self.pack.releases.clear();
            self.pack.change = None;
            self.pack.url.clear();
            self.pack.page = 0;
        } else if self.pack.mode == 0 && self.pack.picker.project.is_some() {
            self.pack.picker.project = None;
            self.pack.picker.details = None;
            self.pack.picker.error = None;
            self.pack.change = None;
        } else {
            let files_only = self.pack.files_only;
            let switch = self.pack.current.is_some() && self.pack.sourcing;
            self.cancel_source();
            self.pack.sourcing = switch;
            self.pack.files_only = files_only;
        }
    }

    pub(super) fn setup_source(&mut self, ui: &mut Ui) -> Result<()> {
        if self.pack.picking_source() {
            self.source_cards(ui);
            return Ok(());
        }
        ui.add_space(16.);
        section(ui, 1120., 12., |ui| {
            if self.pack.operation.is_some() {
                self.operation_ui(ui)
            } else if self.pack.selected.is_some() || self.pack.review.is_some() {
                self.guided(ui)
            } else {
                self.pack_sources(ui)
            }
        })
    }

    pub(super) fn source_cards(&mut self, ui: &mut Ui) {
        let fresh = matches!(self.page, Page::PackSetup | Page::PersonalPack);
        let quick = !fresh && !self.pack.sourcing;
        if let Some(status) = self.preparation() {
            status.render(ui);
            return;
        }
        if self.pack.switching.is_some() {
            if !self.busy() {
                // A rejected archive returns here without a review. Preserve
                // its explanation when navigating back to the same profile.
                let feedback = self.notice.take();
                self.leave_personal_pack();
                if self.notice.is_none() {
                    self.notice = feedback;
                }
            }
            return;
        }
        if !self.busy()
            && !self.sidebar
            && !self.preferences.open
            && self.confirm.is_none()
            && !self.notifications_open
            && let Some(path) =
                ui.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            if quick {
                self.start_source(self.pack.files_only);
            }
            self.pack.mode = 2;
            self.open_archive(path);
            return;
        }
        let s = if fresh { scene::scale(ui) } else { 0.79 };
        let enabled = !self.busy();
        let head = if fresh { 174. * s } else { 57. };
        let choices = [
            (Icon::Compass, "Modrinth", "Search for a modpack"),
            (Icon::Github, "GitHub", "Paste a repository or release link"),
            (
                Icon::FileArchive,
                "Local archive",
                if self.page == Page::PersonalPack {
                    "Choose or drop a .mrpack or MultiMC ZIP"
                } else {
                    "Choose or drop a ZIP, MRPACK or RAR"
                },
            ),
        ];
        let line_height = if fresh {
            (103. * s).clamp(72., 116.)
        } else {
            78.
        };
        let height = head + line_height * choices.len() as f32 + 14.;
        let w = (682. * s).max(464.);
        let area = if fresh {
            scene::stage(ui, w, height)
        } else {
            row(ui, height)
        };
        let x = area.left();
        if fresh {
            if scene::back(ui, at(x, area.top(), 220., 50. * s), "Back", enabled) {
                self.back_from_setup();
                return;
            }
            scene::title(
                ui,
                at(x, area.top() + 52. * s, area.width(), 100. * s),
                "Install a modpack",
                70. * s,
            );
        } else {
            let label = if quick {
                "Add a modpack"
            } else if self.pack.files_only {
                "Import files only"
            } else {
                "Choose a source"
            };
            left(ui, area.min + vec2(0., 23.), label, bold(24.), WHITE);
            if quick {
                let toggle = at(area.right() - 166., area.top() + 3., 166., 40.);
                check(
                    ui,
                    toggle,
                    &mut self.pack.files_only,
                    "Import files only",
                    enabled,
                    16.,
                )
                .on_hover_text(
                    "Keep your current server software and import only compatible files.",
                );
            }
        }
        let panel = at(
            x,
            area.top() + head,
            if fresh {
                w.min(area.width())
            } else {
                area.width()
            },
            line_height * choices.len() as f32,
        );
        if fresh {
            scene::glass(ui, panel, 22);
        } else {
            pack_panel(ui, panel, false);
        }
        for (i, (icon, label, description)) in choices.into_iter().enumerate() {
            let r = at(
                x,
                panel.top() + i as f32 * line_height,
                panel.width(),
                line_height,
            );
            if i > 0 {
                rule(
                    ui,
                    x + 20.,
                    r.top(),
                    r.width() - 40.,
                    Color32::from_white_alpha(48),
                );
            }
            if scene::option(ui, r, icon, label, description, enabled) {
                let file = if i == 2 {
                    let Some(file) = archive_dialog(self.pack_side()) else {
                        return;
                    };
                    Some(file)
                } else {
                    None
                };
                if quick {
                    self.start_source(self.pack.files_only);
                }
                self.pack.mode = i;
                self.pack.change = None;
                self.pack.choosing = true;
                self.pack.github = Default::default();
                self.pack.github.focus_link = i == 1;
                if let Some(file) = file {
                    self.open_archive(file);
                }
                return;
            }
        }
    }
}
