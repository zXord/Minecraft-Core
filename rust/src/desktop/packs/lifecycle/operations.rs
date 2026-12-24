use super::*;
const CHECKS: [(Icon, &str, &str); 3] = [
    (
        Icon::ShieldCheck,
        "Check pack and game files without changing them.",
        "Verify",
    ),
    (
        Icon::Wrench,
        "Replace damaged or missing files after review.",
        "Review repair",
    ),
    (
        Icon::History,
        "Return to a previous server snapshot.",
        "Choose restore point",
    ),
];
const REMOVAL: [(Icon, &str, &str); 2] = [
    (
        Icon::Link,
        "Stop managing the pack and keep all files.",
        "Review detach",
    ),
    (
        Icon::Trash2,
        "Remove unchanged pack files. Keep worlds and edits.",
        "Review uninstall",
    ),
];
fn actions(ui: &mut Ui, set: &[(Icon, &str, &str)], enabled: bool) -> Option<usize> {
    let mut result = None;
    for (i, &(icon, note, button)) in set.iter().enumerate() {
        let w = ui.available_width() - 276.;
        let h = lines_height(ui, w, note, regular(16.), 22.);
        let r = row(ui, (h + 28.).max(69.));
        if i > 0 {
            rule(ui, r.left(), r.top(), r.width(), BORDER);
        }
        glyph(
            ui,
            r.left_center() + vec2(13., 0.),
            icon,
            22.,
            if button == "Review uninstall" {
                ERROR
            } else {
                LIGHT
            },
        );
        paragraph(
            ui,
            at(r.left() + 42., r.center().y - h * 0.5, w, h),
            note,
            regular(16.),
            DIM,
            22.,
            false,
        );
        let b = right_button(r, 210.);
        if pack_button(ui, b, button, button == "Verify" || set.len() == 1, enabled) {
            result = Some(i);
        }
    }
    result
}

impl Packs {
    fn restore_record(&self, name: &str) -> Option<&Value> {
        self.history.iter().find(|row| {
            row["safetyPoint"] == name || row["action"] != "Rollback" && row["restorePoint"] == name
        })
    }
    pub(in crate::desktop::packs) fn restore_label(&self, name: &str) -> String {
        let record = self.restore_record(name);
        let action = record
            .and_then(|v| v["kind"].as_str().or(v["action"].as_str()))
            .unwrap_or_default();
        match action.to_ascii_lowercase().as_str() {
            "detach" => "Before detaching the modpack".into(),
            "install" => "Before installation".into(),
            "switch" => "Before switching packs".into(),
            "update" => "Before the update".into(),
            "repair" => "Before the repair".into(),
            "uninstall" => "Before uninstalling".into(),
            "downgrade" => "Before the downgrade".into(),
            "rollback" => "Before restoring".into(),
            _ if name.starts_with("restore-point-") => "Server snapshot".into(),
            _ => name.to_owned(),
        }
    }
}
impl Desktop {
    pub(super) fn pack_actions(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = !self.busy();
        panel(ui, |ui| -> Result<()> {
            if self.pack.current.is_none() {
                return Ok(());
            }
            match actions(ui, &CHECKS, enabled) {
                Some(0) => self.verify_pack()?,
                Some(1) => self.repair_pack()?,
                Some(2) => self.open_restore_choices(),
                _ => {}
            }
            let gap = row(ui, 18.);
            rule(ui, gap.left(), gap.center().y, gap.width(), BORDER);
            if let Some(index) = actions(ui, &REMOVAL, enabled) {
                self.review_removal(index == 1)?;
            }
            Ok(())
        })
    }
    pub(in crate::desktop::packs) fn open_restore_choices(&mut self) {
        self.refresh_pack();
        if self.pack.error.is_none() {
            self.pack.rollback = true;
            self.pack.selected_point = None;
        }
    }
    pub(super) fn restore_choices(&mut self, ui: &mut Ui) -> Result<()> {
        let mut selected = None;
        panel(ui, |ui| {
            if self.pack.points.is_empty() {
                let r = row(ui, 58.);
                glyph(
                    ui,
                    r.left_center() + vec2(16., 0.),
                    Icon::History,
                    25.,
                    LIGHT,
                );
                left(
                    ui,
                    r.left_center() + vec2(45., 0.),
                    "No compatible restore points",
                    bold(21.),
                    WHITE,
                );
                return;
            }
            let r = row(ui, 44.);
            left(
                ui,
                r.left_center(),
                "Choose a restore point",
                bold(23.),
                WHITE,
            );
            ui.add_space(10.);
            for (i, point) in self.pack.points.iter().enumerate() {
                if i > 0 {
                    ui.add_space(8.8);
                }
                let record = self.pack.restore_record(&point.name);
                let name = self.pack.restore_label(&point.name);
                let when = chrono::DateTime::from_timestamp_millis(point.timestamp)
                    .map(|d| date(&d.to_rfc3339()))
                    .unwrap_or_default();
                let summary = if let Some(data) = record
                    && let Some(revision) = data["sourceRevision"].as_u64()
                {
                    let runtime = &data["sourceRuntime"];
                    let detail = if let Some(mc) = runtime["minecraftVersion"].as_str() {
                        format!(
                            "{mc} {}",
                            runtime["loaderFamily"].as_str().unwrap_or_default()
                        )
                    } else {
                        human_bytes(point.size)
                    };
                    format!("{when}  ·  Revision {revision}  ·  {detail}")
                } else {
                    format!("{when}  ·  {}", human_bytes(point.size))
                };
                let r = row(ui, 75.);
                let response = hit_id(
                    ui,
                    ui.id().with(("restore-point", &point.name)),
                    r,
                    &name,
                    !self.busy(),
                )
                .on_hover_text(&point.name);
                let current = self.pack.selected_point.as_ref() == Some(&point.name);
                surface(
                    ui,
                    r,
                    9,
                    tint(PANEL, &response),
                    Stroke::new(1_f32, if current { MP_GREEN } else { MP_BORDER }),
                );
                truncate(
                    ui,
                    at(r.left() + 14., r.top() + 13., r.width() - 166., 24.),
                    &name,
                    bold(16.),
                    WHITE,
                    Align::Min,
                );
                truncate(
                    ui,
                    at(r.left() + 14., r.top() + 37., r.width() - 166., 24.),
                    &summary,
                    regular(16.),
                    MP_FADE,
                    Align::Min,
                );
                let b = at(r.right() - 153., r.center().y - 20., 139., 40.);
                let verifying = current && self.busy();
                glyph(
                    ui,
                    b.right_center() - vec2(15., 0.),
                    if verifying {
                        Icon::ShieldCheck
                    } else {
                        Icon::ChevronRight
                    },
                    20.,
                    LIGHT,
                );
                end(
                    ui,
                    b.right_center() - vec2(33., 0.),
                    if verifying { "Verifying…" } else { "Review" },
                    medium(16.),
                    if response.hovered() { WHITE } else { LIGHT },
                );
                focus(ui, &response);
                if response.clicked() && !self.busy() {
                    selected = Some(point.name.clone());
                }
            }
        });
        if selected.is_some() {
            self.pack.selected_point = selected.clone();
        }
        ui.add_space(32.);
        self.rollback_to(selected)
    }
    pub(super) fn pack_history(&mut self, ui: &mut Ui) -> Result<()> {
        panel(ui, |ui| {
            let heading = row(ui, 48.);
            left(
                ui,
                heading.left_center(),
                "Modpack history",
                bold(23.),
                WHITE,
            );
            for (i, event) in self
                .pack
                .history
                .iter()
                .take(self.pack.history_limit)
                .enumerate()
            {
                let value = |key: &str| event[key].as_str().unwrap_or_default();
                if i > 0 {
                    ui.add_space(8.8);
                }
                let r = row(ui, 73.8);
                surface(ui, r, 8, PANEL, Stroke::new(1_f32, MP_BORDER));
                let action = event["kind"].as_str().unwrap_or(value("action"));
                let friendly = match action {
                    "files-only" => "Files imported",
                    "install" => "Pack installed",
                    "update" => "Pack updated",
                    "switch" => "Pack switched",
                    "downgrade" => "Older version installed",
                    "repair" => "Files repaired",
                    "uninstall" => "Pack removed",
                    "detach" => "Management stopped",
                    "rollback" => "Restore point applied",
                    _ => action,
                };
                let title = format!("{} {}", value("title"), value("version"));
                let text = if title.trim().is_empty() {
                    friendly.to_owned()
                } else {
                    format!("{friendly}  ·  {}", title.trim())
                };
                let time = date(event["timestamp"].as_str().unwrap_or(value("at")));
                let status = event["outcome"].as_str().unwrap_or("completed");
                let message = if status == "completed" {
                    time
                } else {
                    format!("{time}  ·  {status}")
                };
                let revision = match (
                    event["sourceRevision"].as_u64(),
                    event["targetRevision"].as_u64(),
                ) {
                    (Some(from), Some(to)) => format!("Revision {from} → {to}"),
                    (_, Some(to)) => format!("Revision {to}"),
                    _ => String::new(),
                };
                let w = (width(ui, &revision, regular(14.)) + 24.).min(r.width() * 0.45);
                if !revision.is_empty() {
                    truncate(
                        ui,
                        at(r.right() - w - 13., r.top(), w, r.height()),
                        &revision,
                        regular(14.),
                        DIM,
                        Align::Max,
                    );
                }
                truncate(
                    ui,
                    at(r.left() + 13., r.top() + 10., r.width() - w - 40., 25.),
                    &text,
                    bold(17.),
                    WHITE,
                    Align::Min,
                );
                truncate(
                    ui,
                    at(r.left() + 13., r.top() + 40., r.width() - w - 40., 23.),
                    &message,
                    regular(15.),
                    DIM,
                    Align::Min,
                );
                if !value("title").is_empty() {
                    ui.interact(r, ui.id().with(("history", i)), egui::Sense::hover())
                        .on_hover_text(format!(
                            "{} {}\n{}",
                            value("title"),
                            value("version"),
                            value("restorePoint")
                        ));
                }
            }
            if self.pack.history.len() > self.pack.history_limit {
                ui.add_space(16.);
                let r = row(ui, 45.81);
                if pack_button(ui, r, "Load older history", false, !self.busy()) {
                    self.pack.history_limit += 50;
                }
            }
            Ok(())
        })
    }
}
