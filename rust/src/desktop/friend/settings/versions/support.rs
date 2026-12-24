//! A direct route from vanilla Content to a loader for the current game.
//! Version switching owns the file layout, save checks and rollback.
use super::*;

impl Desktop {
    pub(in crate::desktop) fn open_mod_support(&mut self) -> Result<()> {
        let from = self.page;
        let item = self.selected()?;
        ensure!(
            matches!(from, Page::Mods | Page::Settings)
                && !self.busy()
                && !self.hub.active(&item.id)
                && item.is_standalone()
                && self.friend.config.personal_pack.is_none(),
            "Close Minecraft and open a vanilla profile first."
        );
        let rt = self.friend.config.local_runtime(item)?;
        ensure!(
            rt.loader_family == "vanilla",
            "This profile already supports mods."
        );
        if from != Page::Settings {
            self.go(Page::Settings);
        }
        self.setup = Default::default();
        self.setup.use_runtime(&rt);
        self.setup.mod_support_from = Some(from);
        self.profile_tab = ProfileTab::Versions;
        Ok(())
    }

    pub(in crate::desktop) fn close_mod_support(&mut self, from: Page) {
        self.stop_setup_lookup();
        self.setup = Default::default();
        if from == Page::Mods {
            self.go(from);
        } else {
            self.profile_tab = ProfileTab::Files;
        }
    }

    pub(super) fn mod_support(
        &mut self,
        ui: &mut Ui,
        item: &Instance,
        enabled: bool,
        from: Page,
    ) -> Result<()> {
        let back = row(ui, 50.);
        if scene::back(
            ui,
            back,
            if from == Page::Mods {
                "Back to content"
            } else {
                "Back to files"
            },
            !self.busy() || self.loading_versions(),
        ) {
            self.close_mod_support(from);
            return Ok(());
        }
        let rt = self
            .friend
            .config
            .standalone_runtime
            .as_ref()
            .context("Reopen your vanilla profile.")?;
        ensure!(
            item.is_standalone()
                && rt.loader_family == "vanilla"
                && rt.minecraft_version == self.setup.mc
                && self.friend.config.personal_pack.is_none(),
            "Reopen your vanilla profile."
        );
        let heading = row(ui, 77.);
        left(
            ui,
            heading.left_top() + vec2(0., 17.),
            "Add mod support",
            bold(23.),
            WHITE,
        );
        truncate(
            ui,
            at(heading.left(), heading.top() + 34., heading.width(), 29.),
            &format!(
                "Minecraft {}  ·  Same profile and worlds. Mods and settings stay separate.",
                rt.minecraft_version
            ),
            regular(15.),
            LIGHT,
            Align::Min,
        );
        let card = row(ui, 184.);
        panel(ui, card);
        let a = card.shrink(18.);
        let (x, y, w) = (a.left(), a.top(), a.width());
        left(
            ui,
            pos2(x, y + 10.),
            "Choose the loader your mods need",
            medium(17.),
            WHITE,
        );
        let half = (w - 12.) / 2.;
        for (i, (family, name)) in [("fabric", "Fabric"), ("forge", "Forge")]
            .iter()
            .enumerate()
        {
            let chosen = self.setup.loader == *family;
            if pack_button(
                ui,
                at(x + (half + 12.) * i as f32, y + 33., half, 44.),
                name,
                chosen,
                enabled,
            ) && !chosen
            {
                self.setup.loader = family.to_string();
                self.get_loaders();
                return Ok(());
            }
        }
        let y = y + 99.;
        let loader = loader_title(&self.setup.loader);
        if self.setup.loader == "vanilla" {
            left(
                ui,
                pos2(x, y + 22.),
                "For shaders, you’ll also need a compatible shader mod.",
                regular(15.),
                DIM,
            );
        } else if self.setup.loaders.is_empty() {
            let message = if self.loading_versions() {
                format!("Finding {loader} builds…")
            } else {
                format!("No {loader} builds available for {}.", self.setup.mc)
            };
            truncate(
                ui,
                at(x, y, w - 125., 42.),
                &message,
                regular(15.),
                LIGHT,
                Align::Min,
            );
            if enabled && pack_button(ui, at(a.right() - 110., y, 110., 42.), "Retry", false, true)
            {
                self.get_loaders();
                return Ok(());
            }
        } else {
            left(ui, pos2(x, y + 21.), "Build", medium(16.), LIGHT);
            if let Some(i) = select_box(
                ui,
                at(x + 60., y, w - 246., 42.),
                &self.setup.version,
                &self.setup.loaders,
                enabled,
                16.,
            ) {
                self.setup.version = self.setup.loaders[i].clone();
            }
            if pack_button(
                ui,
                at(a.right() - 174., y, 174., 42.),
                &format!("Enable {loader}"),
                true,
                enabled && self.setup.loaders.contains(&self.setup.version),
            ) {
                let target = self.setup.runtime()?;
                self.review_worlds(target.clone(), false, move |app| {
                    app.use_runtime(target)?;
                    app.go(Page::Mods);
                    app.notify("Mod support enabled. Game files download when you play.");
                    Ok(())
                })?;
                return Ok(());
            }
        }
        let row = row(ui, 66.);
        truncate(
            ui,
            at(row.left(), row.top(), row.width() - 204., row.height()),
            "Need another Minecraft version?",
            regular(15.),
            DIM,
            Align::Min,
        );
        if ActionStyle::Quiet.button(
            ui,
            at(row.right() - 190., row.top() + 12., 190., 42.),
            None,
            "Change version",
            enabled,
            15.,
        ) {
            self.setup = Default::default();
            self.setup.use_runtime(rt);
            self.get_versions();
        }
        Ok(())
    }
}
