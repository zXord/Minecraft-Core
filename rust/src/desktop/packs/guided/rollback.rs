use super::review::detail;
use super::*;

pub(in crate::desktop::packs) type Restore = Arc<plan::RestorePoint>;

impl Desktop {
    pub(in crate::desktop) fn rollback_to(&mut self, name: Option<String>) -> Result<()> {
        let Some(name) = name else {
            return Ok(());
        };
        let item = self.selected()?.clone();
        self.run(
            "Reviewing restore point",
            move |hub, job| {
                plan::check_layout(&item, &hub.instances())?;
                plan::RestorePoint::inspect(&item.root()?, &name, &job)
            },
            |app, point| {
                app.pack.restore = Some(Arc::new(point));
                Ok(())
            },
        );
        Ok(())
    }

    pub(in crate::desktop::packs) fn restore_plan(&mut self, ui: &mut Ui) -> Result<()> {
        let point = self
            .pack
            .restore
            .clone()
            .context("Select a restore point")?;
        let item = self.selected()?.clone();
        let result = panel(ui, |ui| -> Result<()> {
            if !self.review_header(ui, "Review server restore") {
                return Ok(());
            }
            detail(ui, "Server", &item.name);
            if let Some(server) = self.pack.current.as_ref() {
                detail(
                    ui,
                    "Current pack",
                    &format!("{} · {}", server.title(), server.version()),
                );
            }
            let mut restore_name = self.pack.restore_label(&point.name);
            if let Some(saved) = self.pack.points.iter().find(|b| b.name == point.name)
                && let Some(when) = chrono::DateTime::from_timestamp_millis(saved.timestamp)
            {
                restore_name.push_str("  ·  ");
                restore_name.push_str(&lifecycle::date(&when.to_rfc3339()));
            }
            let before = ui.cursor().min;
            detail(ui, "Restore point", &restore_name);
            let line = at(
                before.x,
                before.y,
                ui.available_width(),
                ui.cursor().min.y - before.y,
            );
            ui.interact(line, ui.id().with("point-file"), egui::Sense::hover())
                .on_hover_text(&point.name);
            if let Some(revision) = point.revision {
                detail(ui, "Revision", &revision.to_string());
            }
            if let Some(rt) = &point.runtime {
                detail(ui, "Game", &runtime_label(rt));
            }
            ui.add_space(12.);
            let action = if point.world {
                strip(
                    ui,
                    "Replace the server and its worlds?",
                    "Only files and worlds in this snapshot will remain. Your current setup is backed up first.",
                );
                "Restore server and worlds"
            } else {
                strip(
                    ui,
                    "No saved world found",
                    "This replaces all server files and removes current worlds. Your current setup is backed up first.",
                );
                "Restore without worlds"
            };
            ui.add_space(14.);
            if self.hub.active(&item.id) {
                text(ui, "The server will stop before the restore.");
                ui.add_space(12.);
            }
            let r = row(ui, 46.);
            let b = at(
                r.left(),
                r.top(),
                (width(ui, action, medium(16.)) + 77.).min(r.width()),
                46.,
            );
            if ActionStyle::Stop.button(ui, b, Some(Icon::History), action, !self.busy(), 16.) {
                if point.world {
                    self.restore_reviewed_point(item, point)?;
                } else {
                    self.confirm(crate::desktop::Confirmation::Protected,
                        "Restore without worlds?",
                        format!("This will remove any current worlds from {}. A restore point will be created first.",item.name),
                        "Restore without worlds",
                        move |app| app.restore_reviewed_point(item,point));
                }
            }
            Ok(())
        });
        ui.add_space(32.);
        result
    }

    fn restore_reviewed_point(&mut self, item: Instance, point: Restore) -> Result<()> {
        self.begin_operation(&item, Purpose::Restore)?;
        self.run(
            "Restoring server",
            move |hub, job| {
                plan::check_layout(&item, &hub.instances())?;
                point.verify(&item.root()?)?;
                let running = hub.active(&item.id);
                let (installed, warning) = with_stopped_instance(&hub, &item, false, &job, || {
                    point.install(&hub.web, running, &job)
                })?;
                Ok((item, installed, warning))
            },
            |app, (item, mut installed, warning)| {
                if installed.process().is_some() {
                    app.hub.adopt_validated(&item.id, &mut installed)?;
                }
                app.pack = Default::default();
                app.refresh();
                app.refresh_pack();
                if let Some(problem) = warning {
                    app.error(problem);
                } else {
                    app.notify("Restore complete.");
                }
                Ok(())
            },
        );
        Ok(())
    }
}
