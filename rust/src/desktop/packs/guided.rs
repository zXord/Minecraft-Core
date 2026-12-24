use super::*;
use egui::Stroke;
use lifecycle::{panel, right_button, strip};
mod choices;
mod review;
mod rollback;
pub(super) use rollback::Restore;

fn file_count(count: usize) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{} files", number(count as u64))
    }
}

fn heading(ui: &mut Ui, label: &str) {
    let r = row(ui, 28.08);
    left(ui, r.left_center(), label, bold(18.72), WHITE);
}

pub(super) fn text(ui: &mut Ui, body: &str) {
    let h = lines_height(ui, ui.available_width(), body, regular(16.), 24.);
    let r = row(ui, h);
    paragraph(ui, r, body, regular(16.), MP_FADE, 24., false);
}

pub(super) fn check_item(
    ui: &mut Ui,
    label: &str,
    description: &str,
    yes: &mut bool,
    enabled: bool,
) -> bool {
    let w = ui.available_width() - 30.;
    let font = if description.is_empty() {
        regular(16.)
    } else {
        bold(16.)
    };
    let title_h = lines_height(ui, w, label, font.clone(), 24.);
    let sub = if description.is_empty() {
        0.
    } else {
        lines_height(ui, w, description, regular(13.33), 20.) + 2.
    };
    let r = row(ui, title_h + sub);
    let mut response = hit(ui, r, label, enabled);
    if enabled && response.clicked() {
        *yes = !*yes;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            enabled && ui.is_enabled(),
            *yes,
            label,
        )
    });
    check_mark(
        ui,
        at(r.left(), r.top() + 3.5, 17., 17.),
        *yes,
        enabled,
        response.hovered(),
    );
    focus(ui, &response);
    paragraph(
        ui,
        at(r.left() + 30., r.top(), w, title_h),
        label,
        font,
        WHITE,
        24.,
        false,
    );
    if sub > 0. {
        paragraph(
            ui,
            at(r.left() + 30., r.top() + title_h + 2., w, sub),
            description,
            regular(13.33),
            WHITE,
            20.,
            false,
        );
    }
    response.changed()
}

pub(super) fn runtime_label(runtime: &Runtime) -> String {
    let game = format!("Minecraft {}", runtime.minecraft_version);
    let loader = if runtime.loader_family == "vanilla" {
        String::new()
    } else {
        format!(
            " · {} {}",
            loader_title(&runtime.loader_family),
            runtime.loader_version
        )
    };
    format!("{game}{loader} · Java {}", runtime.java_major)
}
fn evidence(ui: &mut Ui, data: &Selected) {
    let b = &data.bundle;
    let roots = b.roots.len();
    let confidence = if b.needs_root() {
        "multiple-roots"
    } else if b.runtime.is_some() {
        "exact"
    } else {
        "unknown"
    };
    let values = [
        (
            "Compressed data",
            "Checked".into(),
            format!("{} archive", b.archive_type),
        ),
        (
            "Archive tree",
            file_count(b.count),
            format!("{} expanded bytes", b.expanded),
        ),
        (
            "Classification",
            b.classification().into(),
            format!("{confidence} evidence"),
        ),
        (
            "Proposed root",
            b.selected_root
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("Archive root")
                .into(),
            format!(
                "{roots} root candidate{}",
                if roots == 1 { "" } else { "s" }
            ),
        ),
    ];
    lifecycle::tiles(ui, &values);
}

impl Desktop {
    pub(super) fn another_asset(&mut self) {
        if self.pack.repair || self.pack.selected.is_none() {
            self.cancel_source();
            return;
        }
        self.pack.review = None;
        self.pack.resolved = false;
        self.pack.selected = None;
        self.pack.target = None;
        self.pack.decisions.clear();
        self.pack.choices.clear();
        self.pack.expanded_sections.clear();
        self.setup.reset_destination();
        if self.pack.mode == 2 {
            self.pack.choosing = false;
            self.pack.sourcing = self.pack.current.is_some();
        }
    }
    fn initial_review(&mut self, files_only: bool) -> Result<()> {
        if self.page == Page::PackSetup {
            self.ensure_destination(Kind::Server)?;
        }
        self.pack.files_only = files_only;
        self.review_pack()
    }
    pub(super) fn needs_digest_ack(&self, selected: &Selected) -> bool {
        if let Identity::Github {
            selected_asset_ids, ..
        } = &selected.source.identity
            && let Some(release) = &self.pack.github.release
        {
            return release
                .assets
                .iter()
                .any(|a| selected_asset_ids.contains(&a.id) && a.artifact.sha256.is_none());
        }
        false
    }
    fn risk_controls(&mut self, ui: &mut Ui, selected: &Selected, editable: bool) -> bool {
        let digest = self.needs_digest_ack(selected);
        if digest {
            check_item(
                ui,
                "I trust this download without a published checksum",
                "GitHub did not provide one. Future changes will be checked against this copy.",
                &mut self.pack.acknowledge_digest,
                editable,
            );
            ui.add_space(16.);
        }
        let downgrade = self.pack.change == Some(Action::Downgrade);
        if downgrade {
            check_item(
                ui,
                "I understand an older version may not open this world.",
                "",
                &mut self.pack.acknowledge_downgrade,
                editable,
            );
            ui.add_space(16.);
        }
        (!digest || self.pack.acknowledge_digest) && (!downgrade || self.pack.acknowledge_downgrade)
    }
    pub(in crate::desktop::packs) fn guided(&mut self, ui: &mut Ui) -> Result<()> {
        let new = self.page == Page::PackSetup;
        let busy = self.busy();
        let review = self.pack.review.clone();
        if let Some(plan) = &review
            && self.pack.resolved
        {
            return if new {
                self.install_review(ui, plan)
            } else {
                self.lifecycle_review(ui, plan)
            };
        }
        let Some(selected) = self.pack.selected.clone() else {
            return self.conflict_resolution(ui, review.as_deref().context("No review")?);
        };
        let compact = new && review.is_none() && ui.ctx().content_rect().height() < 680.;
        let h = row(ui, if compact { 44. } else { 52. });
        let back = if compact {
            at(h.left(), h.top(), 205., h.height())
        } else {
            h
        };
        if scene::back(
            ui,
            back,
            if review.is_some() {
                "Back to archive"
            } else if self.pack.repair {
                "Cancel repair"
            } else {
                "Choose another file"
            },
            !busy || self.showing_preparation(),
        ) {
            self.stop_preparation();
            if review.is_some() {
                self.change_plan();
            } else {
                self.another_asset();
            }
            return Ok(());
        }
        if let Some(status) = self.preparation() {
            status.render(ui);
            return Ok(());
        }
        if let Some(plan) = &review {
            self.conflict_resolution(ui, plan)?;
            self.resolve_button(ui, plan);
            return Ok(());
        }
        let title = if compact {
            at(
                back.right() + 12.,
                h.top(),
                h.width() - back.width() - 12.,
                h.height(),
            )
        } else {
            row(ui, 56.)
        };
        truncate(
            ui,
            title,
            &selected.source.title,
            bold(if compact { 23. } else { 32. }),
            WHITE,
            Align::Min,
        );
        let from = match &selected.source.identity {
            Identity::Github {
                github_owner,
                github_repo,
                ..
            } => format!("GitHub  ·  {github_owner}/{github_repo}"),
            Identity::Modrinth { .. } => "Modrinth".into(),
            Identity::Local { .. } => "Local archive".into(),
        };
        let sub = row(ui, if compact { 26. } else { 33. });
        let totals = self.pack.totals()?;
        let summary = match totals.mods {
            _ if selected.bundle.needs_root() => file_count(selected.bundle.count),
            0 => file_count(totals.files),
            1 => "1 mod".into(),
            mods => format!("{} mods", number(mods as u64)),
        };
        let label = format!("{from}  ·  {}  ·  {summary}", selected.source.version);
        truncate(
            ui,
            sub,
            &label,
            medium(if compact { 15. } else { 17. }),
            LIGHT,
            Align::Min,
        );
        ui.add_space(if compact { 6. } else { 9. });
        let editing = panel(ui, |ui| -> Result<bool> {
            if new {
                let h = if ui.available_width() >= 820. {
                    44.
                } else {
                    94.
                };
                let area = row(ui, h);
                if self.destination_fields(ui, area, Kind::Server) {
                    return Ok(true);
                }
                let divider = row(ui, if compact { 17. } else { 27. });
                rule(
                    ui,
                    divider.left(),
                    divider.center().y,
                    divider.width(),
                    BORDER,
                );
            }
            self.archive_options(ui, &selected, !busy)?;
            Ok(false)
        })?;
        if editing {
            return Ok(());
        }
        ui.add_space(if compact { 9. } else { 14. });
        let files = selected.bundle.runtime.is_none()
            && !selected.bundle.needs_root()
            && self.pack.current.is_none();
        let unresolved = selected.bundle.needs_root() || self.setup.runtime().is_err();
        let acknowledged = self.risk_controls(ui, &selected, !busy);
        let valid_cfg = !new
            || ((1..=64).contains(&self.setup.config.max_ram) && self.setup.config.port > 1024);
        if !valid_cfg && !self.pack.files_only {
            ui.colored_label(
                WARN,
                "Use 1–64 GB of RAM and a port between 1025 and 65535.",
            );
        }
        if self.pack.files_only && !files {
            text(
                ui,
                "This pack has a runtime. Choose another archive or use a managed install.",
            );
        } else {
            if files {
                text(
                    ui,
                    "Files only copies the data without setting up a runnable server.",
                );
                ui.add_space(9.);
            }
            let r = row(ui, if compact { 45. } else { 49. });
            let mut x = r.left();
            if !self.pack.files_only {
                let label = if new {
                    "Review installation"
                } else {
                    "Review changes"
                };
                if pack_button(
                    ui,
                    at(x, r.top(), 240., r.height()),
                    label,
                    true,
                    !busy
                        && acknowledged
                        && !unresolved
                        && valid_cfg
                        && (!new || self.setup.destination().is_ok()),
                ) {
                    self.initial_review(false)?;
                }
                x += 252.;
            }
            if files
                && pack_button(
                    ui,
                    at(x, r.top(), 185., r.height()),
                    "Import files only",
                    self.pack.files_only,
                    !busy && acknowledged && (!new || self.setup.destination().is_ok()),
                )
            {
                self.initial_review(true)?;
            }
        }
        ui.add_space(19.);
        ui.push_id(("archive-details", &selected.source.version), |ui| {
            ui.collapsing("Archive details", |ui| evidence(ui, &selected))
        });
        ui.add_space(32.);
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::desktop::packs) fn fixture_review(&mut self, name: &str) -> Result<()> {
        use std::io::{Cursor, Write};
        let advice = matches!(name, "new-advice" | "new-advice-files" | "repair-advice");
        let new = advice || matches!(name, "new-inspection" | "new-plan");
        if new {
            self.go(Page::PackSetup);
        }
        self.pack.choosing = true;
        self.pack.mode = 1;
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join("Example Pack 1.2.3.zip");
        let opts = zip::write::SimpleFileOptions::default();
        let mut jar = zip::ZipWriter::new(Cursor::new(Vec::new()));
        jar.start_file("version.json", opts)?;
        jar.write_all(br#"{"id":"1.21.1"}"#)?;
        let data = jar.finish()?.into_inner();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive)?);
        zip.start_file("server.jar", opts)?;
        zip.write_all(&data)?;
        zip.start_file(
            "libraries/net/fabricmc/fabric-loader/0.16.12/loader.jar",
            opts,
        )?;
        zip.write_all(b"loader")?;
        zip.start_file("config/choice.txt", opts)?;
        zip.write_all(&vec![b'a'; 1536 - data.len() - 6])?;
        drop(zip.finish()?);
        let job = crate::job::Job::default();
        let mut data = remote::local(&archive, &job)?;
        data.source.identity = Identity::Github {
            repository_id: "123".into(),
            github_owner: "sample".into(),
            github_repo: "example".into(),
            release_id: "341".into(),
            selected_asset_ids: vec!["50".into()],
            artifact_set_digest: "f".repeat(64),
        };
        data.source.version = "1.2.3".into();
        if advice {
            use crate::packs::input::Choice;
            data.source.identity = Identity::Modrinth {
                project_id: "NHUidpfR".into(),
                version_id: "OdTbhRit".into(),
                artifact_set_digest: "f".repeat(64),
            };
            data.source.title = "Better MC [FABRIC] - BMC3".into();
            data.source.version = "v30".into();
            data.bundle.runtime.as_mut().unwrap().loader_version = "0.16.14".into();
            data.bundle.count = 1157;
            data.bundle.server_advice.player_only = (0..66)
                .map(|i| Choice {
                    id: format!("omit-{i:048}"),
                    path: format!("mods/player-interface-{i}.jar"),
                })
                .collect();
            data.bundle.preview_server_mods(226);
        }
        self.choose_pack(data, name == "repair-advice")?;
        if advice {
            self.setup.config.max_ram = 8;
        }
        if name == "new-advice-files" {
            self.pack
                .expanded_sections
                .insert("Player-only mods".into());
        }
        if matches!(
            name,
            "pack-plan" | "new-plan" | "pack-conflicts" | "pack-files-expanded"
        ) {
            let item = if new {
                let root = self.profile.root.dir("fresh")?;
                self.folder_selected(root.path().to_owned(), Kind::Server)?;
                self.setup.name = "Test Server".into();
                self.setup.config.max_ram = 4;
                self.setup.folder_instance(Kind::Server)?
            } else {
                self.selected()?.clone()
            };
            let root = item.root()?;
            if name == "pack-conflicts" {
                std::fs::write(root.dir("config")?.child("choice.txt")?, b"user settings")?;
            }
            let plan = Review::server(
                &root,
                self.pack.selected.as_ref().unwrap().as_ref(),
                ServerOptions {
                    config: Server::load(&root)?,
                    runtime: self.setup.runtime()?,
                    choices: vec![],
                    accept: false,
                    repair: false,
                },
                &self.hub.web,
                &job,
            )?;
            self.begin_review(item, plan)?;
            self.pack.show_changes = name == "pack-files-expanded";
        }
        Ok(())
    }
}
