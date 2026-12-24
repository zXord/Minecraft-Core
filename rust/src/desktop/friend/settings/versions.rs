use super::*;
use crate::profile::versions::Version;
mod support;
mod worlds;

fn description(rt: &Runtime) -> String {
    let loader = loader_title(&rt.loader_family);
    if rt.loader_family == "vanilla" {
        format!("Minecraft {}  ·  Vanilla", rt.minecraft_version)
    } else {
        format!(
            "Minecraft {}  ·  {loader} {}",
            rt.minecraft_version, rt.loader_version
        )
    }
}

impl Desktop {
    pub(super) fn game_version_entry(
        &mut self,
        ui: &mut Ui,
        item: &Instance,
        enabled: bool,
    ) -> Result<bool> {
        let Some(rt) = self.friend.config.standalone_runtime.as_ref() else {
            return Ok(false);
        };
        let r = row(ui, 64.);
        panel(ui, r);
        let vanilla = rt.loader_family == "vanilla";
        let actions = if vanilla { 409. } else { 211. };
        truncate(
            ui,
            at(r.left() + 17., r.top(), r.width() - actions, r.height()),
            &description(rt),
            medium(16.),
            WHITE,
            Align::Min,
        );
        if vanilla
            && ActionStyle::Secondary.button(
                ui,
                at(r.right() - 380., r.top() + 12., 188., 40.),
                Some(Icon::Blocks),
                "Add mod support",
                enabled,
                15.,
            )
        {
            self.open_mod_support()?;
            return Ok(true);
        }
        let clicked = pack_button(
            ui,
            at(r.right() - 182., r.top() + 12., 166., 40.),
            "Change version",
            false,
            enabled,
        );
        row(ui, 12.);
        if clicked {
            ensure!(
                item.is_standalone() && self.friend.config.personal_pack.is_none(),
                "Open a standalone Minecraft profile first."
            );
            self.setup = Default::default();
            self.setup.use_runtime(rt);
            self.profile_tab = ProfileTab::Versions;
            self.get_versions();
        }
        Ok(clicked)
    }

    pub(super) fn game_versions(
        &mut self,
        ui: &mut Ui,
        item: &Instance,
        enabled: bool,
    ) -> Result<()> {
        if let Some(from) = self.setup.mod_support_from {
            return self.mod_support(ui, item, enabled, from);
        }
        let back = row(ui, 50.);
        if scene::back(
            ui,
            back,
            "Back to files",
            !self.busy() || self.loading_versions(),
        ) {
            self.stop_setup_lookup();
            self.profile_tab = ProfileTab::Files;
            self.setup = Default::default();
            return Ok(());
        }
        let current = self
            .friend
            .config
            .standalone_runtime
            .as_ref()
            .context("Reopen the Minecraft profile.")?;
        let saved = item.saved_versions()?;
        let header = row(ui, 60.);
        truncate(
            ui,
            at(header.left(), header.top(), header.width(), 31.),
            &description(current),
            bold(20.),
            WHITE,
            Align::Min,
        );
        left(
            ui,
            header.left_bottom() - vec2(0., 21.),
            "Same worlds. Separate mods and game settings.",
            regular(15.),
            LIGHT,
        );
        if let Some(origin) = &self.friend.config.personal_pack {
            let local = origin.provider == "Local archive";
            let unidentified = origin.identity.is_none()
                && !saved
                    .iter()
                    .any(|v| v.pack.as_ref().is_some_and(|p| p.identity.is_some()));
            let card = row(ui, 94.);
            panel(ui, card);
            let area = card.shrink(16.);
            let label = origin.label();
            let rect = at(area.left(), area.top(), area.width() - 188., 28.);
            truncate(ui, rect, &label, bold(17.), WHITE, Align::Min);
            ui.interact(rect, ui.id().with("current-release"), egui::Sense::hover())
                .on_hover_text(label);
            let hint = if local {
                "Choose or drop another archive."
            } else if unidentified {
                "Select the original project once."
            } else {
                "Minecraft follows the pack release."
            };
            truncate(
                ui,
                at(area.left(), area.top() + 30., area.width() - 188., 30.),
                hint,
                regular(15.),
                LIGHT,
                Align::Min,
            );
            let dropped = if local
                && enabled
                && !self.sidebar
                && !self.preferences.open
                && self.confirm.is_none()
                && !self.notifications_open
            {
                ui.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
            } else {
                None
            };
            if pack_button(
                ui,
                at(area.right() - 174., area.top() + 10., 174., 42.),
                if local {
                    "Choose archive"
                } else if unidentified {
                    "Find project"
                } else {
                    "Browse releases"
                },
                true,
                enabled,
            ) || dropped.is_some()
            {
                return self.browse_personal_versions(dropped);
            }
            return self.saved_version_rows(ui, item, saved, enabled);
        }
        let modded = self.setup.loader != "vanilla";
        let card = row(ui, 172.);
        panel(ui, card);
        let area = card.shrink(16.);
        let target = self.setup.runtime().ok().filter(|rt| rt != current);
        if self.version_fields(ui, area, true, false) {
            let known = target
                .as_ref()
                .is_some_and(|rt| saved.iter().any(|v| v.runtime == *rt));
            let ready =
                target.is_some() && (!modded || self.setup.loaders.contains(&self.setup.version));
            let action = at(area.right() - 151., area.bottom() - 42., 151., 42.);
            let hint = if !enabled {
                "Close Minecraft to switch."
            } else if known {
                "Reuses installed files."
            } else if ready {
                "Downloads when you play."
            } else if modded && self.setup.version.is_empty() {
                "Choose a loader build."
            } else {
                "Choose a different version."
            };
            truncate(
                ui,
                at(area.left(), action.top(), area.width() - 162., 42.),
                hint,
                regular(15.),
                DIM,
                Align::Min,
            );
            if pack_button(ui, action, "Use version", true, enabled && ready)
                && let Some(rt) = target
            {
                return self.review_worlds(rt.clone(), false, move |app| app.use_runtime(rt));
            }
        }
        self.saved_version_rows(ui, item, saved, enabled || self.loading_versions())
    }

    fn saved_version_rows(
        &mut self,
        ui: &mut Ui,
        item: &Instance,
        saved: Vec<Version>,
        enabled: bool,
    ) -> Result<()> {
        if !saved.is_empty() {
            let r = row(ui, 45.);
            left(ui, r.left_center(), "Saved versions", bold(17.), WHITE);
        }
        for (index, target) in saved.iter().enumerate() {
            let r = row(ui, 62.);
            panel(ui, r);
            let mut label = description(&target.runtime);
            if let Some(pack) = &target.pack {
                label = format!("{}  ·  {label}", pack.label());
            }
            let name = at(r.left() + 16., r.top(), r.width() - 176., r.height());
            truncate(ui, name, &label, medium(16.), WHITE, Align::Min);
            ui.interact(
                name,
                ui.id().with(("version-name", index)),
                egui::Sense::hover(),
            )
            .on_hover_text(label);
            if ui
                .push_id(("switch", index), |ui| {
                    pack_button(
                        ui,
                        at(r.right() - 144., r.top() + 11., 128., 40.),
                        "Switch back",
                        false,
                        enabled,
                    )
                })
                .inner
            {
                self.stop_setup_lookup();
                let target = target.clone();
                let item = item.clone();
                self.review_worlds(target.runtime.clone(), false, move |app| {
                    app.hub
                        .change_version(&mut app.profile, &item.id, |profile| {
                            profile.use_version(&item, &app.friend.config, &target)
                        })?;
                    app.version_changed();
                    Ok(())
                })?;
                break;
            }
            row(ui, 8.);
        }
        Ok(())
    }

    fn use_runtime(&mut self, rt: Runtime) -> Result<()> {
        let item = self.selected()?.clone();
        self.hub
            .change_version(&mut self.profile, &item.id, |profile| {
                profile.switch_runtime(&item, &self.friend.config, rt)
            })?;
        self.version_changed();
        Ok(())
    }

    pub(in crate::desktop) fn version_changed(&mut self) {
        self.preferences.size = None;
        self.preferences.measuring = None;
        self.reload();
    }
}
