use super::super::file_list::disclosure;
use super::*;

impl Desktop {
    pub(super) fn keep_client_files(&mut self, ui: &mut Ui) -> Result<()> {
        copy(
            ui,
            "This stops pack updates for this client. All mods and settings stay in place. Check which mods the host wants before playing.",
        );
        let review = self
            .pack
            .review
            .as_ref()
            .context("Review the client files first")?;
        disclosure(
            ui,
            &mut self.pack.expanded_sections,
            "Pack files",
            review.changes.preserved.len(),
            |i| &review.changes.preserved[i],
        );
        let action = row(ui, 46.);
        let enabled = !self.busy();
        if option_button(
            ui,
            at(action.left(), action.top(), 234., action.height()),
            "Keep files and switch",
            true,
            enabled && !self.hub.active(&self.id()),
        ) {
            self.apply_pack()?;
        } else if option_button(
            ui,
            at(action.left() + 246., action.top(), 109., action.height()),
            "Cancel",
            false,
            enabled,
        ) {
            self.discard_client_review();
        }
        Ok(())
    }

    pub(super) fn matching_review(&mut self, ui: &mut Ui) -> Result<()> {
        let totals = self.pack.totals()?;
        let review = self
            .pack
            .review
            .clone()
            .context("Review the matching client pack")?;
        let target = self.pack.target.as_ref().context("Missing destination")?;
        let busy = self.busy();
        let selected = self
            .pack
            .selected
            .clone()
            .context("Missing client selection")?;
        let rt = review.runtime().context("No runtime in client pack")?;
        let game = format!(
            "Minecraft {}  ·  {} {}",
            rt.minecraft_version,
            loader_title(&rt.loader_family),
            rt.loader_version
        );
        let mut info = row(ui, 70.);
        surface(ui, info, 10, DARK, Stroke::new(1_f32, BORDER));
        let compact = self.pack.memory.is_some();
        if let Some(memory) = &mut self.pack.memory {
            let r = at(info.right() - 226., info.top(), 226., info.height());
            memory.draw(ui, r, !busy);
            info.max.x = r.left();
        }
        let file_size = match totals.download_bytes {
            Some(size) if size > 0 && compact => format!("{} extra", human_bytes(size)),
            Some(size) if size > 0 => format!("{} extra  +  game files", human_bytes(size)),
            _ if compact => String::new(),
            _ => "Game files may download".into(),
        };
        let reserve = if file_size.is_empty() {
            28.
        } else if compact {
            151.
        } else {
            260.
        };
        let version = at(
            info.left() + 14.,
            info.top() + 6.,
            info.width() - reserve,
            29.,
        );
        truncate(ui, version, game.trim(), medium(16.), WHITE, Align::Min);
        ui.interact(
            version,
            ui.id().with("client-runtime"),
            egui::Sense::hover(),
        )
        .on_hover_text(game);
        end(
            ui,
            egui::pos2(info.right() - 14., version.center().y),
            file_size,
            regular(15.),
            DIM,
        );
        let line = at(info.left() + 14., info.top() + 35., info.width() - 28., 28.);
        let destination = target.path.display().to_string();
        path_label(ui, line, &destination, 15., DIM);
        ui.interact(
            line,
            ui.id().with("pack-client-target"),
            egui::Sense::hover(),
        )
        .on_hover_text(format!("{}\n{destination}", target.name));
        row(ui, 8.);
        if !selected.bundle.optional.is_empty() {
            for (i, entry) in selected.bundle.optional.iter().enumerate() {
                let r = row(ui, 40.);
                if i == 0 {
                    left(
                        ui,
                        r.left_center(),
                        "Optional client files",
                        medium(16.),
                        DIM,
                    );
                }
                let r = at(r.left() + 182., r.top(), r.width() - 182., r.height());
                let mut checked = self.pack.choices.contains(&entry.id);
                let response =
                    check(ui, r, &mut checked, "", !busy, 16.).on_hover_text(&entry.path);
                let text = at(r.left() + 26., r.top(), r.width() - 26., r.height());
                path_label(ui, text, &entry.path, 16., WHITE);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Checkbox,
                        !busy && ui.is_enabled(),
                        checked,
                        &entry.path,
                    )
                });
                if response.changed() {
                    self.pack.select_files(std::slice::from_ref(entry), checked);
                    self.pack.review = None;
                    self.review_pack()?;
                    return Ok(());
                }
            }
            row(ui, 4.);
        }
        if conflicts::optional(&review) || review.changes.conflicts.is_empty() {
            conflicts::summary(
                ui,
                &review,
                &mut self.pack.decisions,
                &mut self.pack.file_browser,
                !busy,
            );
        } else {
            let changes = &review.changes;
            for (title, items) in [
                ("Removals", &changes.removals),
                ("Additions", &changes.additions),
                ("Replacements", &changes.replacements),
                ("Preserved files", &changes.preserved),
            ] {
                super::super::file_list::disclosure_with_note(
                    ui,
                    &mut self.pack.expanded_sections,
                    title,
                    items.len(),
                    |i| &items[i],
                    if title == "Additions" {
                        &self.pack.additions_summary
                    } else {
                        ""
                    },
                );
            }
            conflicts::choose(ui, &review, &mut self.pack.decisions, !busy);
        }
        row(ui, 7.);
        let action = row(ui, 48.);
        let running = self.hub.active(&target.id);
        let can_install = !busy && !running && conflicts::answered(&review, &self.pack.decisions);
        left(
            ui,
            action.left_center(),
            if running {
                "Close Minecraft before installing."
            } else {
                "Worlds and sign-in stay in place."
            },
            regular(15.),
            if running { WARN } else { DIM },
        );
        if ActionStyle::Primary.button(
            ui,
            at(action.right() - 210., action.top() + 2., 210., 44.),
            Some(Icon::Download),
            if review.action == Action::Update {
                "Update client pack"
            } else {
                "Install client pack"
            },
            can_install,
            16.,
        ) {
            self.apply_pack()?;
        } else if ActionStyle::Secondary.button(
            ui,
            at(action.right() - 325., action.top() + 2., 103., 44.),
            None,
            "Back",
            !busy,
            16.,
        ) {
            self.discard_client_review();
        }
        row(ui, 8.);
        Ok(())
    }
}
