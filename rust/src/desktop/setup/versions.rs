use super::*;
use egui::pos2;

impl Desktop {
    pub(super) fn custom_versions(&mut self, ui: &mut Ui) -> Result<()> {
        let standalone = self.page == Page::Standalone;
        let enabled = !self.busy();
        let has_mc = !self.setup.mc.is_empty();
        let modded = has_mc && self.setup.loader != "vanilla";
        let ready = has_mc && (!modded || !self.setup.version.is_empty());
        let installing = self
            .task
            .as_ref()
            .is_some_and(|task| task.label == "Installing server");
        if installing && let Some(task) = &self.task {
            self.setup.installation.update(&task.job);
        }
        if installing || self.setup.installation.retrying() {
            return self.installation_status(ui, installing);
        }
        let compact = modded && ui.clip_rect().height() < 535.;
        let height = if compact {
            280.
        } else if modded {
            331.
        } else {
            239.
        } - if standalone { 43. } else { 0. };
        let title = if standalone {
            "Play Minecraft"
        } else {
            "Set up a server"
        };
        let Some(area) = self.setup_form(ui, title, height) else {
            return Ok(());
        };
        let x = area.left();
        let y = area.top();
        let w = area.width();
        if !self.version_fields(ui, area, standalone, compact) {
            return Ok(());
        }
        let low = y + height - 50.;
        if ready && !standalone {
            child(ui, at(x, low - 93., w, 31.), "custom-eula", |ui| {
                ui.add_enabled_ui(enabled, |ui| eula(ui, &mut self.setup.accept));
            });
        }
        let extra = if self.setup.existing {
            0.
        } else {
            (w * 0.46).min(255.)
        };
        if extra > 0. {
            self.setup
                .import_check(ui, at(x, low - 50., extra - 8., 50.), enabled);
        }
        let button = at(x + extra, low - 50., w - extra, 50.);
        let label = if standalone {
            "Create profile".into()
        } else if modded {
            format!("Install {} server", loader_title(&self.setup.loader))
        } else {
            "Install server".into()
        };
        if pack_button(
            ui,
            button,
            &label,
            true,
            enabled
                && ready
                && (standalone || self.setup.accept)
                && self.setup.destination().is_ok(),
        ) {
            if standalone {
                return self.create_standalone();
            }
            if let Err(e) = self.custom_install() {
                self.setup_failure(&e);
            }
        }
        Ok(())
    }
    pub(in crate::desktop) fn version_fields(
        &mut self,
        ui: &mut Ui,
        area: egui::Rect,
        standalone: bool,
        compact: bool,
    ) -> bool {
        let (x, y, w) = (area.left(), area.top(), area.width());
        let enabled = !self.busy();
        let has_mc = !self.setup.mc.is_empty();
        let modded = has_mc && self.setup.loader != "vanilla";
        let ready = has_mc && (!modded || !self.setup.version.is_empty());
        let inline = modded && self.page == Page::Settings;
        let step = (w + 16.) / if inline { 3. } else { 2. };
        let field_height = if compact { 38. } else { 44. };
        let section = |i: f32| {
            at(
                x + i * step,
                y + if compact { 27. } else { 35. },
                step - 16.,
                field_height,
            )
        };
        left(
            ui,
            pos2(x, y + 12.),
            "Minecraft version",
            medium(17.),
            WHITE,
        );
        let mc = if has_mc {
            &self.setup.mc
        } else if !enabled {
            "Loading…"
        } else {
            "Select version"
        };
        if let Some(i) = select_box(
            ui,
            section(0.),
            mc,
            &self.setup.releases,
            enabled && !self.setup.releases.is_empty(),
            16.,
        ) && self.setup.mc != self.setup.releases[i]
        {
            self.setup.mc = self.setup.releases[i].clone();
            self.setup.installation = Default::default();
            self.get_loaders();
            return false;
        }
        left(
            ui,
            pos2(x + step, y + 12.),
            if standalone {
                "Mod loader"
            } else {
                "Server loader"
            },
            medium(17.),
            WHITE,
        );
        let loaders = ["vanilla", "fabric", "forge"];
        let labels = ["Vanilla", "Fabric", "Forge"];
        let current = loader_title(&self.setup.loader);
        if let Some(i) = select_box(ui, section(1.), current, &labels, enabled && has_mc, 16.)
            && self.setup.loader != loaders[i]
        {
            self.setup.loader = loaders[i].into();
            self.setup.installation = Default::default();
            self.get_loaders();
            return false;
        }
        if modded {
            let title = format!("{current} version");
            let field = if inline {
                left(ui, pos2(x + 2. * step, y + 12.), title, medium(17.), WHITE);
                section(2.)
            } else {
                left(
                    ui,
                    pos2(x, y + if compact { 79. } else { 105. }),
                    title,
                    medium(16.),
                    DIM,
                );
                at(x, y + if compact { 93. } else { 130. }, w, field_height)
            };
            let build = if ready {
                &self.setup.version
            } else if !enabled {
                "Loading…"
            } else {
                "Select a build"
            };
            if let Some(i) = select_box(
                ui,
                field,
                build,
                &self.setup.loaders,
                enabled && !self.setup.loaders.is_empty(),
                16.,
            ) {
                self.setup.version = self.setup.loaders[i].clone();
                self.setup.installation = Default::default();
                return false;
            }
        }
        let retry =
            enabled && (self.setup.releases.is_empty() || modded && self.setup.loaders.is_empty());
        if retry {
            left(
                ui,
                area.left_bottom() - vec2(0., 35.),
                "No versions available.",
                medium(16.),
                WARN,
            );
            if pack_button(
                ui,
                at(area.right() - 138., area.bottom() - 56., 138., 42.),
                "Retry",
                false,
                true,
            ) {
                if self.setup.releases.is_empty() {
                    self.get_versions()
                } else {
                    self.get_loaders()
                }
            }
            return false;
        }
        true
    }
}
