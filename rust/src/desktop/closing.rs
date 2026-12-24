//! Keep controls on the closing screen limited to the work still running
//! and the server folders that need attention after a failed save.
use super::*;

impl Desktop {
    pub(super) fn drained(&self) -> bool {
        !self.running() && !self.busy() && !self.draining()
    }

    pub(super) fn closing(&mut self, ctx: &Context) {
        let since = self
            .closing_since
            .get_or_insert_with(Instant::now)
            .elapsed();
        let running = self.hub.running();
        let draining = self.draining();
        let done = running.is_empty() && !self.busy() && !draining;
        let warning = !self.closing_failures.is_empty()
            || running.iter().any(|i| {
                self.hub
                    .process(&i.id)
                    .is_some_and(|p| p.snapshot().shutdown_failed)
            });
        if done && !warning {
            return;
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BACK))
            .show(ctx, |ui| {
                scene::background(ui, self.sky_moment(ctx), self.landscape(ctx, false));
                let screen = ui.max_rect();
                ui.painter()
                    .rect_filled(screen, 0, Color32::from_black_alpha(78));
                let w = (screen.width() - 48.).min(638.);
                let note = if warning {
                    lines_height(ui, w - 56., crate::process::STOP_ERROR, regular(16.), 23.) + 12.
                } else {
                    0.
                };
                let footer = if done { 69. } else { 0. };
                let rows = (running.len() + self.closing_failures.len()) as f32;
                let tasks = (usize::from(self.busy()) + usize::from(draining)) as f32;
                let height = 100. + note + rows * 58. + tasks * 38. + footer;
                let size = vec2(w, height.min(screen.height() - 48.));
                let panel = egui::Rect::from_center_size(screen.center(), size);
                scene::glass(ui, panel, 24);
                let r = panel.shrink(28.);
                let icon = if warning {
                    Icon::TriangleAlert
                } else {
                    Icon::Power
                };
                glyph(
                    ui,
                    r.min + vec2(14., 14.),
                    icon,
                    26.,
                    if warning { WARN } else { LIGHT },
                );
                left(
                    ui,
                    r.min + vec2(43., 14.),
                    "Closing Core Launcher",
                    bold(25.),
                    WHITE,
                );
                let mut body = r;
                body.min.y += 44.;
                if warning {
                    paragraph(
                        ui,
                        body,
                        crate::process::STOP_ERROR,
                        regular(16.),
                        WARN,
                        23.,
                        false,
                    );
                    body.min.y += note;
                }
                body.max.y -= footer;
                scroll_box(ui, body, "closing-progress", |ui| {
                    for item in &self.closing_failures {
                        let r = row(ui, 58.);
                        let name = at(r.left(), r.top(), r.width() - 220., r.height());
                        truncate(ui, name, &item.name, medium(18.), WHITE, Align::Min);
                        let open = at(r.right() - 210., r.top() + 7., 210., 44.);
                        if ActionStyle::Secondary.button(
                            ui,
                            open,
                            Some(Icon::FolderOpen),
                            "Open server folder",
                            true,
                            16.,
                        ) && let Err(error) = preferences::open_folder(&item.path)
                        {
                            ui.colored_label(WARN, error.to_string());
                        }
                    }
                    if let Some(task) = &self.task {
                        let r = row(ui, 38.);
                        truncate(
                            ui,
                            r,
                            &format!("Cancelling {}", task.label),
                            regular(16.),
                            LIGHT,
                            Align::Min,
                        );
                    }
                    if draining {
                        let r = row(ui, 38.);
                        left(
                            ui,
                            r.left_center(),
                            "Stopping background services…",
                            regular(16.),
                            LIGHT,
                        );
                    }
                    for instance in &running {
                        ui.push_id(&instance.id, |ui| {
                            self.stopping_instance(ui, instance, since)
                        });
                    }
                });
                if done {
                    let close = at(r.right() - 212., r.bottom() - 46., 212., 46.);
                    if ActionStyle::Primary.button(
                        ui,
                        close,
                        None,
                        "Close Core Launcher",
                        true,
                        17.,
                    ) {
                        self.closing_failures.clear();
                    }
                }
            });
        self.show_confirm(ctx);
        ctx.request_repaint_after(Duration::from_millis(160));
    }

    fn stopping_instance(&mut self, ui: &mut Ui, instance: &Instance, since: Duration) {
        let r = row(ui, 58.);
        let can_force = instance.kind == Kind::Server && since >= Duration::from_secs(120);
        let mut name = r;
        if can_force {
            name.max.x -= 162.;
        }
        let label = format!("Stopping {}", instance.name);
        truncate(ui, name, &label, medium(17.), LIGHT, Align::Min);
        if can_force && let Some(process) = self.hub.process(&instance.id) {
            let stop = at(r.right() - 150., r.top() + 7., 150., 44.);
            if ActionStyle::Stop.button(ui, stop, Some(Icon::CircleStop), "Force stop", true, 16.) {
                self.confirm(
                    Confirmation::Destructive,
                    "Force stop server",
                    format!(
                        "{} is still shutting down. Unsaved world changes may be lost.",
                        instance.name
                    ),
                    "Force stop",
                    move |_| {
                        if process.active() {
                            process.kill()?;
                        }
                        Ok(())
                    },
                );
            }
        }
    }
}
