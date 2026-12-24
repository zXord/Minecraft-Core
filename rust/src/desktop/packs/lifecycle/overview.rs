use super::*;

pub(in crate::desktop::packs) fn provider(source: &Source) -> &'static str {
    match source.identity {
        Identity::Local { .. } => "Local archive",
        Identity::Github { .. } => "GitHub",
        Identity::Modrinth { .. } => "Modrinth",
    }
}
fn metrics(ui: &mut Ui, rt: Option<&Runtime>, count: usize, revision: u64) {
    let values = [
        (
            "Minecraft",
            rt.map_or("—".into(), |r| r.minecraft_version.clone()),
            rt.map_or("loader".into(), |r| {
                format!("{} {}", r.loader_family, r.loader_version)
            }),
        ),
        (
            "Java",
            rt.map_or("—".into(), |r| format!("Java {}", r.java_major)),
            rt.map_or("Windows".into(), |r| format!("{} {}", r.os, r.architecture)),
        ),
        ("Managed files", count.to_string(), "Pack files only".into()),
        ("Revision", revision.to_string(), "Saved changes".into()),
    ];
    tiles(ui, &values);
}

pub(in crate::desktop::packs) fn tiles(ui: &mut Ui, values: &[(&str, String, String); 4]) {
    let cols = (((ui.available_width() + 13.6) / 253.6) as usize).clamp(1, 4);
    let w = (ui.available_width() - 13.6 * (cols - 1) as f32) / cols as f32;
    for (i, group) in values.chunks(cols).enumerate() {
        if i > 0 {
            ui.add_space(13.6);
        }
        let h = group
            .iter()
            .map(|(_, _, sub)| lines_height(ui, w - 34., sub, regular(16.), 24.))
            .fold(24_f32, f32::max);
        let r = row(ui, 92. + h);
        for (j, (name, val, desc)) in group.iter().enumerate() {
            let boxr = at(r.left() + j as f32 * (w + 13.6), r.top(), w, r.height());
            pack_panel(ui, boxr, false);
            let ht = lines_height(ui, w - 34., desc, regular(16.), 24.);
            let margin = (h - ht) / 3.;
            let p = boxr.min + vec2(17., 17.);
            left(ui, p + vec2(0., 12.), name, regular(16.), MP_FADE);
            truncate(
                ui,
                at(p.x, p.y + 29. + margin, w - 34., 24.),
                val,
                bold(17.92),
                WHITE,
                Align::Min,
            );
            paragraph(
                ui,
                at(p.x, p.y + 58. + 2. * margin, w - 34., ht),
                desc,
                regular(16.),
                MP_FADE,
                24.,
                false,
            );
        }
    }
}
impl Desktop {
    pub(super) fn pack_overview(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = !self.busy();
        if let Some(installed) = self.pack.current.clone() {
            self.pairing_ui(ui)?;
            ui.add_space(14.);
            // Only count managed files while the user is looking at them.
            panel(ui, |ui| {
                let top = row(ui, 28.);
                left(ui, top.left_center(), "Managed modpack", bold(18.), WHITE);
                end(
                    ui,
                    top.right_center(),
                    format!("Installed {}", date(&installed.installed_at)),
                    regular(15.),
                    DIM,
                );
                ui.add_space(6.);
                ui.collapsing("Pack details", |ui| {
                    let files = installed
                        .entries
                        .values()
                        .filter(|s| !s.preserve && !s.seed)
                        .count();
                    metrics(ui, Some(&installed.runtime), files, installed.revision);
                });
            });
            return Ok(());
        }
        let Some(value) = self.pack.inactive.as_ref() else {
            self.source_cards(ui);
            return Ok(());
        };
        let (mode, name, release, rt, n, revision) = {
            let source = &value["source"];
            let provider = match source["provider"].as_str() {
                Some("github") => "GitHub",
                Some("modrinth") => "Modrinth",
                _ => "Local archive",
            };
            let release = source["version"]
                .as_str()
                .filter(|v| !v.is_empty() && *v != "local")
                .map(|v| format!("  ·  {v}"))
                .unwrap_or_default();
            (
                value["lifecycleMode"].as_str().unwrap_or("uninstalled"),
                source["title"].as_str().unwrap_or("Reviewed modpack"),
                format!(
                    "{provider}{release}  ·  {}",
                    date(value["installedAt"].as_str().unwrap_or(""))
                ),
                serde_json::from_value::<Runtime>(value["runtime"].clone()).ok(),
                value["managedFileCount"].as_u64().unwrap_or(0) as usize,
                value["contentRevision"].as_u64().unwrap_or(0),
            )
        };
        let mut install = false;
        let mut restore = false;
        panel(ui, |ui| {
            let files = mode == "files-only";
            let header = title(
                ui,
                if files {
                    "Imported archive"
                } else {
                    "Previous modpack"
                },
                name,
                &release,
                142.,
            );
            let (label, color) = match mode {
                "files-only" => ("Files imported", GOOD),
                "detached" => ("Detached", WARN),
                _ => ("Removed", WARN),
            };
            end(ui, header.right_center(), label, medium(16.), color);
            if !files {
                ui.add_space(12.);
                ui.collapsing("Pack details", |ui| metrics(ui, rt.as_ref(), n, revision));
            }
            ui.add_space(16.);
            let r = row(ui, 45.);
            install = pack_button(
                ui,
                at(r.left(), r.top(), 175., r.height()),
                "Install modpack",
                true,
                enabled,
            );
            restore = pack_button(
                ui,
                at(r.left() + 188., r.top(), 222., r.height()),
                "Choose restore point",
                false,
                enabled,
            );
        });
        if install {
            self.start_source(false);
        }
        if restore {
            self.open_restore_choices();
        }
        Ok(())
    }
    pub(super) fn pack_versions(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = !self.busy();
        let current = self.pack.current.clone();
        let inactive = self.pack.inactive.is_some();
        panel(ui, |ui| -> Result<()> {
            let remote = current
                .as_ref()
                .and_then(|p| p.source.as_ref())
                .is_some_and(|s| !matches!(s.identity, Identity::Local { .. }));
            let name = if inactive {
                "No active pack"
            } else if current.is_some() {
                "Update, downgrade, or switch"
            } else {
                "Choose a modpack"
            };
            let header = row(ui, 51.);
            left(ui, header.left_center(), name, bold(24.), WHITE);
            if let Some(pack) = &current {
                guided::text(ui, &format!("Installed  ·  {}", pack.version()));
            } else {
                guided::text(ui, "Install a pack to see available versions.");
            }
            ui.add_space(17.);
            if remote {
                let r = row(ui, 44.);
                if pack_button(
                    ui,
                    at(r.left(), r.top(), 177., 44.),
                    "Browse versions",
                    true,
                    enabled,
                ) {
                    self.available_versions()?;
                }
                if pack_button(
                    ui,
                    at(r.left() + 190., r.top(), 180., 44.),
                    "Switch modpack",
                    false,
                    enabled,
                ) {
                    self.start_source(false);
                }
                let r = row(ui, 51.);
                check(
                    ui,
                    r,
                    &mut self.pack.include_prerelease,
                    "Show prereleases",
                    enabled,
                    16.,
                );
            } else {
                let r = row(ui, 46.);
                if pack_button(
                    ui,
                    at(r.left(), r.top(), 199., 46.),
                    if current.is_some() {
                        "Switch modpack"
                    } else {
                        "Install modpack"
                    },
                    true,
                    enabled,
                ) {
                    self.start_source(false);
                }
            }
            Ok(())
        })
    }
}
