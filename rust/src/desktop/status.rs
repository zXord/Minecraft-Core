//! Keep notices in a strip above the dock, away from workspace controls.
//! Confirmations and blocking work use modal overlays.
use super::*;
use egui::{Id, Key, Rect, Stroke};

fn line_height(ctx: &Context, body: &str, width: f32, font: egui::FontId, line: f32) -> f32 {
    let mut text = egui::text::LayoutJob::simple(body.to_owned(), font, WHITE, width.max(1.));
    text.sections[0].format.line_height = Some(line);
    ctx.fonts_mut(|fonts| fonts.layout_job(text)).size().y
}

fn choice(
    ui: &mut Ui,
    rect: Rect,
    text: &str,
    style: ActionStyle,
    primary: bool,
) -> egui::Response {
    let response = hit_id(
        ui,
        Id::new(("confirmation-choice", primary)),
        rect,
        text,
        true,
    );
    style.paint(ui, response.clone(), text, None, true, 16.);
    response
}

impl Desktop {
    pub(super) fn show_confirm(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.confirm.take() else {
            return;
        };
        let first = !dialog.opened;
        if first {
            dialog.opened = true;
            dialog.focus_before = ctx.memory(|m| m.focused());
        }
        let screen = ctx.content_rect();
        let w = (screen.width() - 48.).min(493.);
        let body_w = w - 48.;
        let head_font = bold(23.);
        let head_line = 31.;
        let head = line_height(ctx, &dialog.title, body_w, head_font.clone(), head_line) + 37.;
        let full = line_height(ctx, &dialog.body, body_w, regular(16.), 24.);
        let option = if matches!(dialog.action, ConfirmAction::WithOption { .. }) {
            38.
        } else {
            0.
        };
        let height = full.min((screen.height() - head - 144. - option).max(24.));
        let size = vec2(w, head + 119. + height + option);
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut confirm = false;
        let mut cancel = false;
        let (closed, ()) = overlay(ctx, "confirmation", size, 153, |ui, r| {
            let shade = egui::Shadow {
                offset: [0, 4],
                blur: 12,
                spread: 0,
                color: Color32::from_black_alpha(102),
            };
            ui.painter().add(shade.as_shape(r, 8));
            surface(ui, r, 16, PANEL, Stroke::new(1_f32, BORDER));
            let border = BORDER;
            let body_color = DIM;
            let title = at(r.left() + 24., r.top() + 18., body_w, head);
            paragraph(ui, title, &dialog.title, head_font, WHITE, head_line, false);
            rule(ui, r.left() + 1., r.top() + head, w - 2., border);
            let body = at(r.left() + 24., r.top() + head + 19., body_w, height);
            if full > height {
                scroll_box(ui, body, "confirm-text", |ui| {
                    let h = lines_height(ui, ui.available_width(), &dialog.body, regular(16.), 24.);
                    let r = row(ui, h);
                    paragraph(ui, r, &dialog.body, regular(16.), body_color, 24., false);
                });
            } else {
                paragraph(ui, body, &dialog.body, regular(16.), body_color, 24., false);
            }
            let option_focused =
                if let ConfirmAction::WithOption { label, checked, .. } = &mut dialog.action {
                    let r = at(
                        body.left() + 4.,
                        body.bottom() + 14.,
                        body.width() - 4.,
                        24.,
                    );
                    check(ui, r, checked, label, true, 14.4).has_focus()
                } else {
                    false
                };
            rule(ui, r.left() + 1., r.bottom() - 70., w - 2., border);
            let style = if dialog.kind == Confirmation::Standard {
                ActionStyle::Primary
            } else {
                ActionStyle::Stop
            };
            let button = match &dialog.action {
                ConfirmAction::WithOption {
                    checked: true,
                    checked_button: Some(button),
                    ..
                } => *button,
                _ => dialog.button.as_str(),
            };
            let width =
                (width(ui, button, medium(16.)) + 40.).clamp(102., (body_w - 120.).max(102.));
            let positive = at(r.right() - 24. - width, r.bottom() - 56., width, 42.);
            let negative = at(positive.left() - 116., positive.top(), 104., 42.);
            let secondary = match &dialog.action {
                ConfirmAction::Choice { secondary, .. } => *secondary,
                _ => "Cancel",
            };
            let no = choice(ui, negative, secondary, ActionStyle::Secondary, false);
            let yes = choice(ui, positive, button, style, true);
            if first || (!yes.has_focus() && !no.has_focus() && !option_focused) {
                no.request_focus();
            }
            cancel = no.clicked();
            confirm = yes.clicked() && !first;
        });
        let fixed = dialog.kind == Confirmation::Protected;
        if cancel || confirm || closed && (!fixed || escape) {
            if let Some(id) = dialog.focus_before {
                ctx.memory_mut(|m| m.request_focus(id));
            }
            let accepted = confirm && !cancel;
            let result = match dialog.action {
                ConfirmAction::Choice { apply, .. } => apply(self, accepted),
                _ if !accepted => return,
                ConfirmAction::Plain(action) => action(self),
                ConfirmAction::WithOption { apply, checked, .. } => apply(self, checked),
            };
            self.handle(result);
        } else {
            self.confirm = Some(dialog);
        }
    }
}

// A failure carries the exact log record, even if newer events arrive.
pub(super) type Notice = (String, Option<u64>, Instant);

fn waiting(ctx: &Context, task: &Task, background: bool) {
    let age = task.started.elapsed();
    ctx.request_repaint_after(Duration::from_millis(100));
    if !background
        && age < Duration::from_millis(500)
        && !super::data_import::operation(&task.label)
    {
        return;
    }
    let progress = task.job.progress();
    let upgrading = progress.world_upgrade;
    let traffic = task.job.traffic();
    let source = transfer_summary(&task.job);
    let fraction = if progress.backup.is_none() && traffic.transferring() {
        traffic.fraction()
    } else {
        (progress.total > 0).then(|| progress.fraction())
    };
    let label = if let Some((phase, detail)) = backup_summary(&progress) {
        match progress.percent() {
            Some(pct)
                if task.label == "Creating backup"
                    && matches!(progress.backup, Some(crate::job::BackupStep::Write { .. })) =>
            {
                format!("{pct}%  ·  {detail}")
            }
            Some(pct) => format!("{phase}  ·  {pct}%  ·  {detail}"),
            None => detail,
        }
    } else if upgrading && let Some(pct) = progress.percent() {
        format!("{}  ·  {pct}%", progress.label)
    } else if task.label == "Moving profile folder" && progress.total > 0 {
        format!(
            "{}   ·   {}%   ·   {} / {}",
            progress.label,
            (100. * progress.fraction()).floor(),
            human_bytes(progress.completed),
            human_bytes(progress.total)
        )
    } else if (super::data_import::operation(&task.label) || task.label == "Finishing folder move")
        && progress.total > 0
    {
        format!(
            "{}   ·   {}%   ·   {} / {}",
            progress.label,
            (100. * progress.fraction()).floor(),
            number(progress.completed),
            number(progress.total)
        )
    } else if source.is_empty() {
        progress.label
    } else {
        source
    };
    let size = vec2(
        (ctx.content_rect().width() - 32.).min(500.),
        if upgrading {
            111.
        } else if label.is_empty() {
            63.
        } else {
            87.
        },
    );
    egui::Area::new("task-progress".into())
        .order(egui::Order::Foreground)
        .anchor(
            egui::Align2::CENTER_BOTTOM,
            vec2(0., -104. * scene::screen_scale(ctx)),
        )
        .movable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            let r = Rect::from_min_size(ui.min_rect().min, size);
            surface(ui, r, 6, PANEL, Stroke::new(1_f32, BORDER));
            let t = at(r.left() + 14., r.top() + 12., r.width() - 122., 26.);
            let title = if upgrading {
                "Upgrading your world on a local copy"
            } else {
                &task.label
            };
            truncate(ui, t, title, medium(15.), WHITE, Align::Min);
            if upgrading {
                let note = at(t.left(), t.top() + 47., r.width() - 28., 22.);
                truncate(
                    ui,
                    note,
                    "Core saves a backup and keeps your server in the same folder.",
                    regular(13.2),
                    DIM,
                    Align::Min,
                );
            }
            if !label.is_empty() {
                truncate(
                    ui,
                    t.translate(vec2(0., 24.)),
                    &label,
                    regular(13.6),
                    DIM,
                    Align::Min,
                );
            }
            let stopped = task.job.check().is_err();
            let active = task.job.committing();
            let finishing = active
                && matches!(
                    label.as_str(),
                    crate::backup::FINISHING_RESTORE | crate::backup::FINISHING_CLEANUP
                );
            let label = if stopped {
                "Cancelling…"
            } else if active {
                "Saving…"
            } else {
                "Cancel"
            };
            if !background
                && !finishing
                && ActionStyle::Secondary.button(
                    ui,
                    at(r.right() - 106., r.top() + 12., 94., 31.),
                    None,
                    label,
                    !stopped && !active,
                    13.6,
                )
            {
                task.job.request_cancel();
            }
            let bar = at(r.left() + 14., r.bottom() - 13., r.width() - 28., 5.);
            surface(ui, bar, 3, BUTTON, Stroke::NONE);
            let (offset, pct) = fraction.map_or_else(
                || (0.35 * (1. + (age.as_secs_f32() * 3.).sin()), 0.3),
                |p| (0., p),
            );
            if pct > 0. {
                surface(
                    ui,
                    at(
                        bar.left() + bar.width() * offset,
                        bar.top(),
                        bar.width() * pct,
                        5.,
                    ),
                    3,
                    BLUE,
                    Stroke::NONE,
                );
            }
        });
}

impl Desktop {
    pub(super) fn enqueue_notice(&mut self, msg: String, failed: Option<u64>) {
        if let Some(last) = self.notice.take()
            && last.0 != msg
            && last.2.elapsed() < Duration::from_secs(5)
        {
            if self.earlier_notices.len() >= 5 {
                self.earlier_notices.pop_front();
            }
            self.earlier_notices.push_back(last);
        }
        self.notice = Some((msg, failed, Instant::now()));
    }
    pub(super) fn clear_notices(&mut self) {
        self.notice = None;
        self.earlier_notices.clear();
    }
    pub(super) fn show_task(&mut self, ctx: &Context) {
        if self.pack.operation_active() {
            return;
        }
        if let Some(task) = self.task.as_ref() {
            if self.version_task().is_some()
                || self.showing_connection()
                || self.loading_versions()
                || self.showing_catalog_search()
                || self.showing_signin()
                || self.showing_preparation()
                || self.inspecting_companion()
                || self.showing_launch_progress()
                || self.downloads.visible()
                || self.matching_task().is_some() && matches!(self.page, Page::Play | Page::Mods)
                || self.downloading_update()
                    && (self.preferences.open
                        || self.updates.popup
                        || self.instance.as_ref().is_some_and(|i| i.blocked))
                || self.downloading_host_version() && self.page == Page::Play
                || self.page == Page::Custom && task.label == "Installing server"
            {
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                waiting(ctx, task, false);
            }
        } else if let Some(job) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.upgrading_world())
        {
            // The background scheduler reuses its job across servers. Never
            // attach a foreground Cancel button to its shared shutdown token.
            waiting(
                ctx,
                &Task {
                    label: "Starting Minecraft".into(),
                    started: Instant::now(),
                    job,
                },
                true,
            );
        }
    }
    /// Reserve the strip before laying out the scrollable pane. A notification
    /// must never take a click meant for Retry, Refresh or form controls.
    pub(super) fn notice_strip(&mut self, ui: &mut egui::Ui, bounds: Rect, startup: bool) -> f32 {
        if self.preferences.open
            || self.confirm.is_some()
            || self.pack.operation_active()
            || self.downloads.visible()
            || self.updates.popup
            || self.sidebar
            || self.notifications_open
        {
            return 0.;
        }
        while self.notice.as_ref().is_some_and(|(_, error, when)| {
            when.elapsed() >= Duration::from_secs(if error.is_some() { 10 } else { 5 })
        }) {
            self.notice = self.earlier_notices.pop_back();
        }
        let (msg, error, health) = if let Some((msg, error, _)) = self.notice.as_ref() {
            (msg.as_str(), *error, false)
        } else if startup
            && !self.health.hidden
            && let Some(summary) = self.health.summary()
        {
            (summary, None, true)
        } else {
            return 0.;
        };
        let (color, icon) = if health {
            (WARN, Icon::TriangleAlert)
        } else if error.is_some() {
            (ERROR, Icon::TriangleAlert)
        } else {
            (GOOD, Icon::CircleCheck)
        };
        let extra = if error.is_some() || health { 122. } else { 0. };
        let label = msg.split_whitespace().collect::<Vec<_>>().join(" ");
        let w = (width(ui, &label, regular(15.)) + 108. + extra)
            .max(235.)
            .min((bounds.width() - 48.).min(945.));
        let bar = at(bounds.center().x - w * 0.5, bounds.bottom() - 55., w, 48.);
        let id = Id::new(("status-notice", error, health));
        surface(ui, bar, 13, DARK, Stroke::new(1_f32, BORDER));
        glyph(ui, bar.left_center() + vec2(24., 0.), icon, 20., color);
        let area = at(
            bar.left() + 45.,
            bar.top(),
            bar.width() - 96. - extra,
            bar.height(),
        );
        truncate(ui, area, &label, regular(15.), INK, Align::Min);
        ui.interact(area, id, egui::Sense::hover())
            .on_hover_text(msg);
        let open = (error.is_some() || health)
            && ActionStyle::Secondary.button(
                ui,
                at(bar.right() - 161., bar.top() + 6., 114., 36.),
                Some(if health {
                    Icon::Settings
                } else {
                    Icon::Terminal
                }),
                if health { "Review" } else { "Open log" },
                true,
                14.,
            );
        let dismiss = at(bar.right() - 41., bar.top() + 6., 36., 36.);
        let hit = hit_id(ui, id.with("dismiss"), dismiss, "Close message", true);
        glyph(
            ui,
            dismiss.center(),
            Icon::X,
            18.,
            if hit.hovered() { WHITE } else { MUTED },
        );
        focus(ui, &hit);
        if ui.rect_contains_pointer(bar)
            && let Some((_, _, when)) = &mut self.notice
        {
            *when = Instant::now();
        }
        if hit.clicked() || open {
            if health {
                self.health.hidden = true;
                if open {
                    self.open_settings();
                    self.preferences.tab = preferences::SettingsTab::Diagnostics;
                }
            } else {
                self.notice = self.earlier_notices.pop_back();
                if open && let Some(id) = error {
                    self.open_log_entry(id);
                }
            }
            ui.ctx().request_repaint();
        }
        59.
    }
}
