use super::*;

fn header(ui: &mut Ui, r: Rect, title: &str) -> bool {
    surface(ui, r, 12, TILE, Stroke::new(1_f32, EDGE));
    left(ui, r.left_top() + vec2(25., 47.), title, bold(21.), WHITE);
    rule(ui, r.left() + 1., r.top() + 93., r.width() - 2., EDGE);
    close_button(ui, at(r.right() - 64., r.top() + 25., 40., 40.), true)
}
fn title(ui: &mut Ui, name: &str) {
    let heading = row(ui, 43.);
    left(
        ui,
        heading.left_top() + vec2(0., 13.),
        name,
        bold(18.),
        WHITE,
    );
}
fn field<T: Copy + PartialEq>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, &str)]) {
    let card = row(ui, 52.);
    left(ui, card.left_center(), name, regular(15.), WHITE);
    let selection = at(card.right() - 225., card.top() + 7., 225., 38.);
    let text = options
        .iter()
        .find(|(v, _)| v == value)
        .map(|(_, s)| *s)
        .unwrap_or("Custom");
    let response = hit(ui, selection, text, true);
    surface(
        ui,
        selection,
        6,
        tint(EDGE, &response),
        Stroke::new(1_f32, rgb(0x3d607f)),
    );
    left(
        ui,
        selection.left_center() + vec2(17., 0.),
        text,
        regular(14.),
        WHITE,
    );
    stroke(
        ui,
        selection.right_center() - vec2(9., 1.),
        &[(-4., -2.), (0., 2.), (4., -2.)],
        WHITE,
    );
    focus(ui, &response);
    let labels = options.iter().map(|(_, s)| *s).collect::<Vec<_>>();
    if let Some(i) = option_menu(ui, selection, text, &labels, 14., &response) {
        *value = options[i].0;
    }
}
fn settings(ui: &mut Ui, cfg: &mut LogSettings) {
    section(ui, f32::MAX, 26., |ui| {
        row(ui, 12.);
        field(
            ui,
            "Entries in memory",
            &mut cfg.max_logs,
            &[
                (100, "100 logs"),
                (500, "500 logs"),
                (1000, "1,000 logs"),
                (2000, "2,000 logs"),
                (5000, "5,000 logs"),
                (10000, "10,000 logs"),
            ],
        );
        field(
            ui,
            "Show on open",
            &mut cfg.log_level,
            &[
                (Level::All, "All Levels"),
                (Level::Debug, "Debug & Above"),
                (Level::Info, "Info & Above"),
                (Level::Warn, "Warning & Above"),
                (Level::Error, "Error & Above"),
                (Level::Fatal, "Fatal Only"),
            ],
        );
        field(
            ui,
            "Default export format",
            &mut cfg.export_format,
            &[
                (Format::Json, "JSON"),
                (Format::Csv, "CSV"),
                (Format::Txt, "Plain Text"),
            ],
        );
        field(
            ui,
            "Start a new file at",
            &mut cfg.max_file_size,
            &[
                (10, "10 MB"),
                (25, "25 MB"),
                (50, "50 MB"),
                (100, "100 MB"),
                (250, "250 MB"),
            ],
        );
        field(
            ui,
            "Keep up to",
            &mut cfg.max_files,
            &[
                (3, "3 files"),
                (5, "5 files"),
                (10, "10 files"),
                (15, "15 files"),
                (20, "20 files"),
            ],
        );
        field(
            ui,
            "Delete older files after",
            &mut cfg.retention_days,
            &[
                (3, "3 days"),
                (7, "7 days"),
                (14, "14 days"),
                (30, "30 days"),
                (90, "90 days"),
                (365, "1 year"),
            ],
        );
    });
}
fn ranked(ui: &mut Ui, heading: &str, counts: BTreeMap<&str, usize>) {
    row(ui, 24.);
    title(ui, heading);
    let mut sorted = counts.into_iter().collect::<Vec<_>>();
    sorted.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (label, count) in sorted.into_iter().take(10) {
        let card = row(ui, 48.);
        surface(ui, card, 8, BAR, Stroke::NONE);
        truncate(
            ui,
            at(card.left() + 12., card.top(), card.width() - 116., 48.),
            label,
            regular(16.),
            WHITE,
            Align::Min,
        );
        end(
            ui,
            card.right_center() - vec2(12., 0.),
            count,
            regular(14.),
            LABEL,
        );
        row(ui, 8.);
    }
}
fn counts(ui: &mut Ui, visible: &[&Record], total: usize) {
    let mut levels = BTreeMap::new();
    let mut categories = BTreeMap::new();
    let mut instances = BTreeMap::new();
    for log in visible {
        *levels.entry(log.level).or_insert(0usize) += 1;
        *categories.entry(log.category.as_str()).or_default() += 1;
        *instances
            .entry(if log.instance.is_empty() {
                "Application"
            } else {
                &log.instance
            })
            .or_default() += 1;
    }
    section(ui, f32::MAX, 24., |ui| {
        row(ui, 24.);
        title(ui, "Overview");
        let first = row(ui, 93.);
        let w = (first.width() - 48.) / 4.;
        for (i, (name, n)) in [
            ("Total Logs", total),
            ("Filtered Logs", visible.len()),
            ("Log Levels", levels.len()),
            ("Categories", categories.len()),
        ]
        .into_iter()
        .enumerate()
        {
            let metric = at(first.left() + i as f32 * (w + 16.), first.top(), w, 93.);
            surface(ui, metric, 8, BAR, Stroke::NONE);
            mid(ui, metric.center_top() + vec2(0., 34.), n, bold(24.), WHITE);
            mid(
                ui,
                metric.center_top() + vec2(0., 66.),
                name,
                regular(14.),
                LABEL,
            );
        }
        row(ui, 32.);
        title(ui, "Log Levels");
        for (level, n) in levels {
            let card = row(ui, 48.);
            let p = card.left_center();
            let ratio = n as f32 / visible.len() as f32;
            surface(ui, card, 8, BAR, Stroke::NONE);
            ui.painter()
                .circle_filled(p + vec2(18., 0.), 6., color(level));
            left(ui, p + vec2(32., 0.), level.name(), regular(16.), WHITE);
            end(ui, p + vec2(116., 0.), n, bold(16.), WHITE);
            left(
                ui,
                p + vec2(125., 0.),
                format!("{:.1}%", 100. * ratio),
                regular(14.),
                LABEL,
            );
            let mut bar = at(
                card.left() + 224.,
                p.y - 4.,
                (card.width() - 236.).max(0.),
                8.,
            );
            surface(ui, bar, 4, EDGE, Stroke::NONE);
            bar.max.x = bar.min.x + bar.width() * ratio;
            surface(ui, bar, 4, color(level), Stroke::NONE);
            row(ui, 8.);
        }
        ranked(ui, "Top Categories", categories);
        ranked(ui, "Top Instances", instances);
        row(ui, 16.);
    });
}

impl Window {
    pub(super) fn statistics(&mut self, ctx: &Context, visible: &[&Record], total: usize) {
        let (dismiss, close) = overlay(
            ctx,
            "logger-stats",
            vec2(800., ctx.content_rect().height() * 0.8),
            179,
            |ui, r| {
                let x = header(ui, r, "Log statistics");
                scroll_box(
                    ui,
                    at(
                        r.left() + 1.,
                        r.top() + 94.,
                        r.width() - 2.,
                        r.height() - 176.,
                    ),
                    "stats-panel",
                    |ui| counts(ui, visible, total),
                );
                rule(ui, r.left() + 1., r.bottom() - 82., r.width() - 2., EDGE);
                ActionStyle::Primary.button(
                    ui,
                    at(r.right() - 95., r.bottom() - 57., 70., 32.),
                    None,
                    "Close",
                    true,
                    14.,
                ) || x
            },
        );
        if dismiss || close {
            self.stats = false;
        }
    }
    pub(super) fn dialogs(&mut self, ctx: &Context, app: &mut Desktop) {
        if let Some(cfg) = self.edit.as_mut() {
            let (dismiss, (close, save)) = overlay(
                ctx,
                "logger-settings",
                vec2(600., 520_f32.min(ctx.content_rect().height() - 32.)),
                179,
                |ui, r| {
                    let x = header(ui, r, "Log settings");
                    scroll_box(
                        ui,
                        at(
                            r.left() + 1.,
                            r.top() + 94.,
                            r.width() - 2.,
                            r.height() - 172.,
                        ),
                        "logger-panel",
                        |ui| settings(ui, cfg),
                    );
                    rule(ui, r.left() + 1., r.bottom() - 78., r.width() - 2., EDGE);
                    let y = r.bottom() - 53.;
                    if ActionStyle::Secondary.button(
                        ui,
                        at(r.left() + 25., y, 145., 36.),
                        None,
                        "Restore defaults",
                        true,
                        13.,
                    ) {
                        *cfg = LogSettings::default();
                    }
                    let cancel = ActionStyle::Secondary.button(
                        ui,
                        at(r.right() - 221., y, 84., 36.),
                        None,
                        "Cancel",
                        true,
                        13.,
                    );
                    let save = ActionStyle::Primary.button(
                        ui,
                        at(r.right() - 125., y, 100., 36.),
                        None,
                        "Save",
                        true,
                        13.,
                    );
                    (cancel || x, save)
                },
            );
            if dismiss || close {
                self.edit = None;
            } else if save && let Err(e) = self.save(app) {
                self.error = Some(e.to_string());
            }
        }
        if let Some((path, count)) = &self.exported {
            let width = (ctx.content_rect().width() * 0.9).min(500.);
            let text = path.to_string_lossy();
            let mut job = egui::text::LayoutJob::simple(
                text.to_string(),
                egui::FontId::monospace(12.8),
                WHITE,
                (width - 72.).max(1.),
            );
            job.sections[0].format.line_height = Some(19.2);
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            let height = (166. + galley.size().y).min(ctx.content_rect().height() * 0.9);
            let (dismiss, (open, close)) =
                overlay(ctx, "logger-export", vec2(width, height), 153, |ui, r| {
                    surface(ui, r, 15, TILE, Stroke::new(1_f32, EDGE));
                    let x = r.left() + 24.;
                    let top = pos2(x, r.top() + 34.);
                    glyph(ui, top + vec2(11., 0.), Icon::CircleCheck, 23., GOOD);
                    let saved = if *count == 1 {
                        "1 entry exported".to_string()
                    } else {
                        format!("{count} entries exported")
                    };
                    left(ui, top + vec2(35., 0.), saved, bold(20.), WHITE);
                    let file = at(
                        x,
                        r.top() + 60.,
                        r.width() - 48.,
                        (r.height() - 146.).max(1.),
                    );
                    surface(ui, file, 8, BG, Stroke::new(1_f32, EDGE));
                    let line_pad = (19.2
                        - ui.fonts_mut(|f| f.row_height(&egui::FontId::monospace(12.8))))
                        * 0.5;
                    let content = file.shrink2(vec2(12., 10.)).translate(vec2(0., line_pad));
                    scroll_box(ui, content, "export-path", |ui| {
                        ui.add(egui::Label::new(galley).selectable(true));
                    });
                    let y = r.bottom() - 64.;
                    let open = ActionStyle::Secondary.button(
                        ui,
                        at(r.right() - 322., y, 182., 40.),
                        Some(Icon::FolderOpen),
                        "Open export folder",
                        true,
                        15.,
                    );
                    let close = ActionStyle::Primary.button(
                        ui,
                        at(r.right() - 128., y, 104., 40.),
                        None,
                        "Done",
                        true,
                        15.,
                    );
                    (open, close)
                });
            if open {
                let result = path
                    .parent()
                    .filter(|p| p.is_dir())
                    .context("Export folder is no longer available")
                    .and_then(open_folder);
                if let Err(e) = result {
                    self.error = Some(e.to_string());
                }
            }
            if dismiss || open || close {
                self.exported = None;
            }
        }
        if let Some(status) = &self.error {
            let (dismiss, close) = overlay(ctx, "logger-notice", vec2(460., 255.), 179, |ui, r| {
                let x = header(ui, r, "Error");
                let inner = at(r.left() + 25., r.top() + 108., r.width() - 50., 80.);
                scroll_box(ui, inner, "log-message", |ui| {
                    let h = lines_height(ui, ui.available_width(), status, regular(14.), 20.);
                    let text = row(ui, h);
                    paragraph(ui, text, status, regular(14.), WHITE, 20., false);
                });
                ActionStyle::Primary.button(
                    ui,
                    at(r.right() - 95., r.bottom() - 57., 70., 32.),
                    None,
                    "OK",
                    true,
                    14.,
                ) || x
            });
            if dismiss || close {
                self.error = None;
            }
        }
    }
}
