use super::*;

impl Desktop {
    pub(in crate::desktop) fn update_dialog(&mut self, ctx: &Context) {
        if !self.updates.enabled || self.confirm.is_some() || self.recovery.is_some() {
            return;
        }
        let Some(release) = self.updates.available.clone() else {
            return;
        };
        if self.preferences.open
            || self.sidebar
            || self.notifications_open
            || self.downloads.visible()
            || (self.busy() && !self.downloading_update())
        {
            return;
        }
        if !self.updates.popup {
            if !self.availability.pending()
                && !self.logger_open()
                && !self.legacy_prompt_pending
                && !egui::Popup::is_any_open(ctx)
                && ctx.memory(|m| m.top_modal_layer().is_none())
            {
                self.update_toast(ctx, &release);
            }
            return;
        }
        let version = release.version();
        let downloading = self.downloading_update();
        let ready = self.updates.ready;
        let running = self.running();
        let advice = self.update_guidance(&version);
        let extra = if advice.is_some() { 48. } else { 0. };
        let manual = advice.as_ref().is_some_and(|v| v.confirm);
        let height =
            if downloading { 254. } else { 243. } + extra - if manual && !ready { 46. } else { 0. };
        if manual {
            self.updates.auto_install = false;
        }
        let (dismiss, close) = overlay(
            ctx,
            "application-update",
            vec2(540., height),
            145,
            |ui, r| {
                surface(ui, r, 15, PANEL, Stroke::new(1_f32, BORDER));
                let a = r.shrink(22.);
                let p = a.min + vec2(12., 19.);
                glyph(
                    ui,
                    p,
                    if ready {
                        Icon::CircleCheck
                    } else {
                        Icon::Download
                    },
                    24.,
                    if ready { GOOD } else { LIGHT },
                );
                let title = if ready {
                    "Update downloaded"
                } else if downloading {
                    "Downloading update…"
                } else {
                    "Update available"
                };
                left(ui, p + vec2(26., 0.), title, bold(21.), WHITE);
                let close = close_button(ui, at(a.right() - 34., a.top(), 34., 35.), true);
                left(
                    ui,
                    a.min + vec2(0., 64.),
                    format!("Core Launcher  {CURRENT}  →  {version}"),
                    medium(16.),
                    DIM,
                );
                if pack_button(
                    ui,
                    at(a.right() - 143., a.top() + 45., 143., 38.),
                    "Release notes",
                    false,
                    true,
                ) {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(release.notes()));
                }
                if let Some(advice) = &advice {
                    paragraph(
                        ui,
                        at(a.left(), a.top() + 92., a.width(), extra),
                        &advice.text,
                        regular(14.5),
                        if manual { WARN } else { DIM },
                        19.,
                        false,
                    );
                }
                if downloading {
                    self.download_progress(ui, at(a.left(), a.top() + 96. + extra, a.width(), 68.));
                }
                if ready {
                    let tip = if running {
                        "Stop Minecraft before installing."
                    } else {
                        "Core Launcher will restart to finish installing."
                    };
                    left(
                        ui,
                        a.min + vec2(0., 116. + extra),
                        tip,
                        regular(15.),
                        if running { WARN } else { DIM },
                    );
                } else if !manual {
                    let y = a.bottom() - if downloading { 14. } else { 82. };
                    check(
                        ui,
                        at(a.left(), y - 15., a.width(), 30.),
                        &mut self.updates.auto_install,
                        "Install when the download finishes",
                        true,
                        15.,
                    );
                }
                if downloading {
                    return close;
                }
                let primary = at(a.right() - 195., a.bottom() - 44., 195., 44.);
                let ignore = at(a.left(), primary.top(), 110., 44.);
                let later = at(ignore.right() + 12., primary.top(), 149., 44.);
                if ready {
                    if pack_button(ui, primary, "Install & restart", true, !running) {
                        self.confirm_install(release.clone());
                    }
                } else if pack_button(ui, primary, "Download update", true, true) {
                    self.download_update(release.clone(), false);
                }
                let ignore = pack_button(ui, ignore, "Skip version", false, true);
                let later = pack_button(ui, later, "Remind me later", false, true);
                if later || ignore {
                    let result = self.ignore_version(ignore, &version);
                    self.handle(result);
                }
                close
            },
        );
        if dismiss || close {
            self.updates.popup = false;
            if !self.downloading_update() {
                self.updates.auto_install = false;
            }
        }
    }

    pub(in crate::desktop) fn download_progress(&self, ui: &mut Ui, r: Rect) {
        let Some(task) = self.task.as_ref() else {
            return;
        };
        let progress = task.job.traffic();
        let percent = progress.fraction().unwrap_or(0.);
        let label = if let Some(fraction) = progress.fraction() {
            format!("{:.0}% downloaded", (100. * fraction).floor())
        } else if progress.active > 0 {
            "Downloading…".into()
        } else if progress.received == 0 {
            "Preparing update…".into()
        } else {
            "Checking update…".into()
        };
        left(ui, r.left_top() + vec2(0., 14.), label, medium(15.), LIGHT);
        let cancel = at(r.right() - 84., r.top(), 84., 29.);
        if ActionStyle::Secondary.button(ui, cancel, None, "Cancel", task.job.check().is_ok(), 14.)
        {
            task.job.request_cancel();
        }
        let track = at(r.left(), r.top() + 35., r.width(), 6.);
        surface(ui, track, 3, BUTTON, Stroke::NONE);
        if percent > 0. {
            surface(
                ui,
                at(
                    track.left(),
                    track.top(),
                    track.width() * percent,
                    track.height(),
                ),
                3,
                CORAL,
                Stroke::NONE,
            );
        }
        left(
            ui,
            r.left_bottom() + vec2(0., -11.),
            transfer_origin(&task.job),
            regular(13.),
            GOOD,
        );
        end(
            ui,
            r.right_bottom() - vec2(0., 11.),
            transfer_amount(progress),
            regular(13.),
            DULL,
        );
    }

    fn update_toast(&mut self, ctx: &Context, release: &Release) {
        let Some(toast) = &mut self.updates.toast else {
            return;
        };
        let shown = *toast.shown.get_or_insert_with(Instant::now);
        let ready = self.updates.ready;
        let timeout = Duration::from_secs(if ready { 10 } else { 8 });
        if shown.elapsed() >= timeout {
            self.updates.toast = None;
            return;
        }
        ctx.request_repaint_after(timeout.saturating_sub(shown.elapsed()));
        let version = release.version();
        let size = vec2(390., 72.);
        // On a compact Play or Dashboard screen, the lower corner is also
        // where the user opens launch options and invites.
        let scale = scene::screen_scale(ctx);
        let compact =
            ctx.content_rect().width() < 960. && matches!(self.page, Page::Play | Page::Dashboard);
        let (anchor, dy) = if compact {
            (egui::Align2::RIGHT_TOP, 98. * scale)
        } else {
            (egui::Align2::RIGHT_BOTTOM, -175. * scale)
        };
        // A passive release check never opens a modal in front of a player's work.
        egui::Area::new("update-notice".into())
            .order(egui::Order::Foreground)
            .anchor(anchor, vec2(-23., dy))
            .movable(false)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                let r = Rect::from_min_size(ui.min_rect().min, size);
                surface(ui, r, 11, PANEL, Stroke::new(1_f32, BORDER));
                let p = r.left_center() + vec2(25., 0.);
                glyph(
                    ui,
                    p,
                    if ready {
                        Icon::CircleCheck
                    } else {
                        Icon::Download
                    },
                    21.,
                    if ready { GOOD } else { LIGHT },
                );
                left(
                    ui,
                    p + vec2(22., -12.),
                    if ready {
                        "Update downloaded"
                    } else {
                        "Update available"
                    },
                    medium(16.),
                    WHITE,
                );
                left(
                    ui,
                    p + vec2(22., 11.),
                    format!("Version {version}"),
                    regular(15.),
                    DIM,
                );
                let button = at(r.right() - 172., r.top() + 16., 123., 40.);
                if pack_button(
                    ui,
                    button,
                    if ready { "Install now" } else { "View details" },
                    ready,
                    !ready || !self.running(),
                ) {
                    self.updates.toast = None;
                    if ready {
                        self.confirm_install(release.clone());
                    } else {
                        self.updates.popup = true;
                    }
                }
                let close = at(r.right() - 44., r.top() + 19., 34., 34.);
                if scene::icon_control(ui, close, Icon::X, "Dismiss update message", true).clicked()
                {
                    self.updates.toast = None;
                }
            });
    }
}
