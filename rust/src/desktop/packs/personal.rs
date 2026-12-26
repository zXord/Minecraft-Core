//! Personal packs share the host's source browsers, then create an ordinary
//! standalone profile. A one-time import never enters the server lifecycle.
use super::*;
use crate::packs::personal::{Origin, Personal};
use crate::profile::versions::{NewVersion, Version};

#[derive(Clone)]
pub(super) struct Switch {
    item: Instance,
    config: control::Client,
    pub(super) source: Option<Source>,
    saved: Vec<Version>,
}

impl Switch {
    fn original(&self) -> Result<&Origin> {
        self.config
            .personal_pack
            .as_ref()
            .context("Select a personal modpack.")
    }

    pub(super) fn installed(&self, id: &str) -> bool {
        self.config
            .personal_pack
            .iter()
            .chain(self.saved.iter().filter_map(|v| v.pack.as_ref()))
            .any(|pack| match &pack.identity {
                Some(Identity::Modrinth { version_id, .. }) => version_id == id,
                Some(Identity::Github { release_id, .. }) => release_id == id,
                _ => false,
            })
    }

    fn check(&self, next: &Origin) -> Result<()> {
        Version::check_pack(self.original()?, &self.saved, next)
    }
}

fn release_change(previous: &Origin, next: &Origin) -> String {
    if previous.title == next.title
        && previous.version != next.version
        && previous.version != "local"
        && next.version != "local"
    {
        return format!("{}  →  {}", previous.version, next.version);
    }
    let name = |pack: &Origin| {
        let mut name = pack.title.clone();
        if pack.version != "local" && !name.ends_with(&pack.version) {
            name.push_str(&format!(" {}", pack.version));
        }
        if previous.title == next.title && previous.version == next.version {
            let key = match &pack.identity {
                Some(Identity::Local {
                    artifact_sha256, ..
                }) => artifact_sha256.get(..8).unwrap_or(artifact_sha256),
                Some(Identity::Github { release_id, .. }) => release_id,
                Some(Identity::Modrinth { version_id, .. }) => version_id,
                None => "installed",
            };
            name.push_str(&format!(" ({key})"));
        }
        name
    };
    format!("{}  →  {}", name(previous), name(next))
}

impl Desktop {
    #[cfg(test)]
    pub(in crate::desktop) fn fixture_pack_version(
        &mut self,
        next: Selected,
        installed: bool,
    ) -> Result<()> {
        let item = self.selected()?.clone();
        let config = self.friend.config.clone();
        if installed {
            let pack = Personal::new(next)?;
            let folder = NewVersion::pack(&item, &config, &pack)?;
            pack.write_game(
                &self.hub.web,
                &folder.root()?,
                folder.config(&item, &config),
                &[],
                &Job::default(),
            )?;
            folder.publish(&mut self.profile, &item, &config)?;
            self.version_changed();
            self.go(Page::Settings);
            self.profile_tab = ProfileTab::Versions;
        } else {
            self.start_setup(Page::PersonalPack);
            self.pack.switching = Some(Switch {
                item,
                config,
                source: None,
                saved: vec![],
            });
            self.choose_personal(next)?;
        }
        Ok(())
    }

    pub(in crate::desktop) fn browse_personal_versions(
        &mut self,
        path: Option<PathBuf>,
    ) -> Result<()> {
        let item = self.selected()?.clone();
        ensure!(
            self.page == Page::Settings
                && self.profile_tab == ProfileTab::Versions
                && item.is_standalone()
                && !self.busy()
                && !self.hub.active(&item.id),
            "Close Minecraft before changing versions."
        );
        let config = self.friend.config.clone();
        let runtime = config.local_runtime(&item)?;
        let origin = config
            .personal_pack
            .as_ref()
            .context("Open a personal modpack.")?;
        let saved = item.saved_versions()?;
        let source = origin
            .source()
            .or_else(|| saved.iter().find_map(|v| v.pack.as_ref()?.source()));
        let provider = origin.provider.clone();
        let title = origin.title.clone();
        if let Some(value) = &source {
            value.fingerprint(&runtime, &[])?;
        }
        let local = provider == "Local archive";
        ensure!(
            local || path.is_none(),
            "Choose a release from the original project."
        );
        let file = if local {
            let Some(file) = path.or_else(|| archive_dialog(Kind::Client)) else {
                return Ok(());
            };
            Some(file)
        } else {
            None
        };
        let direct = source.is_some() && !local;
        self.start_setup(Page::PersonalPack);
        self.pack.picker = Picker::modpacks(Kind::Client);
        self.pack.switching = Some(Switch {
            item,
            config,
            source,
            saved,
        });
        if let Some(file) = file {
            self.pack.mode = 2;
            self.open_archive(file);
        } else if direct {
            if let Err(error) = self.available_versions() {
                self.leave_personal_pack();
                return Err(error);
            }
        } else {
            self.pack.choosing = true;
            if provider == "GitHub" {
                self.pack.mode = 1;
                self.pack.github.focus_link = true;
            } else {
                self.pack.picker.filter.search = title;
            }
        }
        Ok(())
    }

    pub(in crate::desktop) fn start_personal_pack(&mut self) {
        self.stop_setup_lookup();
        if self.busy() {
            return;
        }
        let draft = std::mem::take(&mut self.setup);
        self.start_setup(Page::PersonalPack);
        self.setup.custom_parent = draft.custom_parent.clone();
        self.pack.draft = Some(Box::new(draft));
        self.pack.picker = Picker::modpacks(Kind::Client);
    }

    pub(super) fn leave_personal_pack(&mut self) {
        if self.pack.switching.is_some() {
            self.pack = Default::default();
            self.setup = Default::default();
            self.go(Page::Settings);
            self.profile_tab = ProfileTab::Versions;
            return;
        }
        let draft = self.pack.draft.take();
        if let Some(draft) = draft {
            self.pack = Default::default();
            self.setup = *draft;
            self.go(Page::Standalone);
            if self.setup.releases.is_empty() {
                self.get_versions();
            } else if self.setup.loader != "vanilla" && self.setup.loaders.is_empty() {
                self.get_loaders();
            }
        } else {
            self.start_setup(Page::Standalone);
        }
    }

    pub(in crate::desktop) fn choose_personal(&mut self, selected: Selected) -> Result<()> {
        let pack = Personal::new(selected)?;
        let selected = pack.selected();
        self.setup.use_runtime(
            selected
                .bundle
                .runtime
                .as_ref()
                .context("Missing Minecraft version")?,
        );
        if let Some(change) = &self.pack.switching {
            change.check(&pack.origin())?;
            self.setup.name = change.item.name.clone();
        } else {
            self.suggest_destination(Kind::Client, &selected.source.title);
        }
        self.pack.choices.clear();
        self.pack.totals = None;
        self.pack.acknowledge_digest = false;
        self.pack.personal = Some(Arc::new(pack));
        Ok(())
    }

    fn install_personal(&mut self, pack: Arc<Personal>) -> Result<()> {
        ensure!(
            self.page == Page::PersonalPack && !self.busy(),
            "Finish the current task first."
        );
        ensure!(
            !self.needs_digest_ack(pack.selected()) || self.pack.acknowledge_digest,
            "Check that you trust this download."
        );
        let memory = self
            .pack
            .memory
            .as_ref()
            .map_or_else(|| control::Client::default().max_memory, |m| m.value);
        crate::client::memory_mb(memory)?;
        let choices = self.pack.choices.clone();
        if let Some(change) = self.pack.switching.clone() {
            ensure!(
                !self.hub.active(&change.item.id),
                "Close Minecraft before changing versions."
            );
            let version = NewVersion::pack(&change.item, &change.config, &pack)?;
            let mut client = version.config(&change.item, &change.config);
            if self.pack.memory.is_some() {
                client.max_memory = memory;
            }
            self.run(
                "Installing personal modpack",
                move |hub, job| {
                    pack.write_game(&hub.web, &version.root()?, client, &choices, &job)?;
                    job.begin_commit()?;
                    Ok(version)
                },
                move |app, version| {
                    app.hub
                        .change_version(&mut app.profile, &change.item.id, |profile| {
                            version.publish(profile, &change.item, &change.config)
                        })?;
                    app.version_changed();
                    app.notify("Pack ready. Your previous release is in Pack versions.");
                    Ok(())
                },
            );
            return Ok(());
        }
        let path = self.new_destination(Kind::Client)?;
        self.run(
            "Installing personal modpack",
            move |hub, job| pack.install(&hub.web, &path, &choices, memory, &job),
            |app, mut item| {
                app.setup.remember_import(&mut item);
                app.profile.check_folder(&item.root()?, Kind::Client)?;
                app.register(item)
                    .context("Pack installed. Use Open existing to reopen its folder.")?;
                app.notify("Modpack installed. Customize it in Content.");
                Ok(())
            },
        );
        Ok(())
    }

    pub(super) fn personal_review(&mut self, ui: &mut Ui) -> Result<()> {
        let pack = self.pack.personal.clone().context("Choose a modpack.")?;
        let selected = pack.selected();
        let origin = pack.origin();
        if let Some(status) = self.preparation() {
            if let Some(area) = self.setup_panel(ui, "Installing modpack", 212.) {
                truncate(
                    ui,
                    at(area.left(), area.top(), area.width(), 38.),
                    &self.setup.name,
                    bold(21.),
                    WHITE,
                    Align::Min,
                );
                child(
                    ui,
                    at(area.left(), area.top() + 48., area.width(), 124.),
                    "personal-progress",
                    |ui| status.render(ui),
                );
            }
            return Ok(());
        }

        let enabled = !self.busy();
        let optional = &selected.bundle.optional;
        let trust = self.needs_digest_ack(selected);
        let showing = self.pack.expanded_sections.contains("optional");
        let list_h = if showing {
            (optional.len() as f32 * 36.).min(171.) + 12.
        } else {
            0.
        };
        let extra =
            list_h + if optional.is_empty() { 0. } else { 43. } + if trust { 38. } else { 0. };
        let changed = self.pack.totals.is_none();
        let totals = self.pack.totals()?;
        if changed {
            let mut memory = memory::Choice::for_new_profile(totals.mods);
            if let (Some(after), Some(before)) = (&mut memory, &self.pack.memory) {
                after.carry_edit(before);
            }
            self.pack.memory = memory;
        }

        let switching = self.pack.switching.is_some();
        let Some(area) = self.setup_panel(
            ui,
            if switching {
                "Change pack version"
            } else {
                "Your modpack"
            },
            if switching { 298. } else { 321. } + extra,
        ) else {
            return Ok(());
        };
        let x = area.left();
        let y = area.top();
        let w = area.width();
        let label = if switching {
            format!("{}  ·  {}", origin.title, origin.provider)
        } else {
            origin.release_label()
        };
        let info = if let Some(choice) = self.pack.memory.as_mut() {
            choice.draw(ui, at(area.right() - 240., y, 240., 82.), enabled);
            w - 251.
        } else {
            w
        };
        let heading = at(x, y, info, 24.);
        truncate(ui, heading, &label, medium(15.), DIM, Align::Min);
        ui.interact(
            heading,
            ui.id().with("personal-title"),
            egui::Sense::hover(),
        )
        .on_hover_text(label);
        let runtime = selected
            .bundle
            .runtime
            .as_ref()
            .context("Missing Minecraft version")?;
        let version = guided::runtime_label(runtime);
        let short = version
            .rsplit_once(" · Java ")
            .map_or(&*version, |(s, _)| s);
        let line = at(x, y + 25., info, 28.);
        let detail = if width(ui, &version, bold(18.)) <= info {
            &version
        } else {
            short
        };
        truncate(ui, line, detail, bold(18.), WHITE, Align::Min);
        ui.interact(line, ui.id().with("personal-runtime"), egui::Sense::hover())
            .on_hover_text(version);
        let plural = |count: usize, noun: &str| {
            format!(
                "{} {noun}{}",
                number(count as u64),
                if count == 1 { "" } else { "s" }
            )
        };
        let mut summary = format!(
            "{}  ·  {}",
            plural(totals.mods, "mod"),
            plural(totals.files, "file")
        );
        if let Some(bytes) = totals.download_bytes.filter(|b| *b > 0) {
            summary.push_str(&format!("  ·  {}", human_bytes(bytes)));
            if width(ui, &format!("{summary} to download"), regular(15.)) <= info {
                summary.push_str(" to download");
            }
        }
        truncate(
            ui,
            at(x, y + 54., info, 24.),
            &summary,
            regular(15.),
            DIM,
            Align::Min,
        );
        rule(ui, x, y + 89., w, BORDER);
        if let Some(change) = &self.pack.switching {
            let releases = release_change(change.original()?, &origin);
            let line = at(x, y + 104., w, 28.);
            truncate(ui, line, &releases, bold(18.), WHITE, Align::Min);
            ui.interact(
                line,
                ui.id().with("personal-releases"),
                egui::Sense::hover(),
            )
            .on_hover_text(releases);
            left(
                ui,
                egui::pos2(x, y + 147.),
                "Same worlds. Each release keeps its mod edits.",
                regular(15.),
                DIM,
            );
        } else if self.destination_fields(ui, at(x, y + 104., w, 92.), Kind::Client) {
            return Ok(());
        }
        let mut at_y = y + if switching { 171. } else { 197. };
        if !optional.is_empty() {
            let line = at(x, at_y, w, 39.);
            let caption = format!(
                "Optional files  ·  {} of {}",
                self.pack.choices.len(),
                optional.len()
            );
            if ActionStyle::Secondary.button(
                ui,
                line,
                Some(if showing {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                }),
                &caption,
                enabled,
                15.,
            ) {
                if showing {
                    self.pack.expanded_sections.remove("optional");
                } else {
                    self.pack.expanded_sections.insert("optional".into());
                }
                return Ok(());
            }
            at_y += 43.;
            if showing {
                scroll_box(
                    ui,
                    at(x, at_y + 4., w, list_h - 10.),
                    "personal-optionals",
                    |ui| {
                        for file in optional {
                            let mut yes = self.pack.choices.contains(&file.id);
                            if guided::check_item(ui, &file.path, "", &mut yes, enabled) {
                                self.pack.select_files(std::slice::from_ref(file), yes);
                            }
                            ui.add_space(10.);
                        }
                    },
                );
                at_y += list_h;
            }
        }
        if trust {
            check(
                ui,
                at(x, at_y, w, 36.),
                &mut self.pack.acknowledge_digest,
                "I trust this GitHub file without a published checksum",
                enabled,
                15.,
            );
        }
        let hint = if totals.files == 0 {
            "Choose at least one optional file."
        } else if runtime.loader_family == "vanilla" {
            "Manage resource packs later in Content."
        } else {
            "Add or remove mods later in Content."
        };
        if switching || totals.files == 0 {
            left(
                ui,
                area.left_bottom() - vec2(0., 68.),
                hint,
                regular(15.),
                DIM,
            );
        } else {
            self.setup
                .import_check(ui, at(x, area.bottom() - 85., w, 34.), enabled);
        }
        if scene::cta(
            ui,
            at(x, area.bottom() - 48., w, 48.),
            Icon::Download,
            if switching {
                "Install version"
            } else {
                "Install modpack"
            },
            enabled
                && totals.files > 0
                && (switching || self.setup.destination().is_ok())
                && (!trust || self.pack.acknowledge_digest),
            19.,
        ) {
            if switching {
                let target = selected
                    .bundle
                    .runtime
                    .clone()
                    .context("Missing Minecraft version.")?;
                self.review_worlds(target, true, move |app| {
                    ensure!(
                        app.pack
                            .personal
                            .as_ref()
                            .is_some_and(|p| Arc::ptr_eq(p, &pack)),
                        "Review the selected release again."
                    );
                    app.install_personal(pack)
                })?;
            } else {
                self.install_personal(pack)?;
            }
        }
        Ok(())
    }
}
