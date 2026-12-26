use super::*;

fn panel(ui: &mut Ui, r: Rect, title: &str, h: f32) -> bool {
    surface(ui, r, 8, TILE, Stroke::new(1_f32, BORDER));
    left(
        ui,
        r.left_top() + vec2(21., h / 2.),
        title,
        bold(18.72),
        TEXT,
    );
    rule(ui, r.left() + 1., r.top() + h, r.width() - 2., EDGE);
    close_button(
        ui,
        at(r.right() - 56., r.top() + h / 2. - 18., 38., 36.),
        true,
    )
}

impl Desktop {
    pub(super) fn backup_dialog(&mut self, ctx: &Context) -> Result<()> {
        let window = ctx.content_rect();
        if self.copies.stats {
            let (dismiss, close) = overlay(
                ctx,
                "backup-statistics",
                vec2(802., 575_f32.min(window.height() * 0.9)),
                180,
                |ui, r| {
                    let close = panel(ui, r, "Backup Statistics", 65.);
                    scroll_box(
                        ui,
                        at(
                            r.left() + 1.,
                            r.top() + 66.,
                            r.width() - 2.,
                            r.height() - 67.,
                        ),
                        "stats",
                        |ui| {
                            section(ui, 760., 20., |ui| {
                                self.copies.statistics(ui);
                            });
                        },
                    );
                    close
                },
            );
            if dismiss || close {
                self.copies.stats = false;
            }
        }
        if let Some(names) = &self.copies.preview {
            let (dismiss, (close, apply)) = overlay(
                ctx,
                "policy-preview",
                vec2(804., window.height() * 0.9 + 4.),
                180,
                |ui, r| {
                    let close = panel(ui, r, "Review cleanup", 72.);
                    scroll_box(
                        ui,
                        at(
                            r.left() + 2.,
                            r.top() + 74.,
                            r.width() - 4.,
                            r.height() - 156.,
                        ),
                        "impact",
                        |ui| {
                            section(ui, 760., 20., |ui| self.copies.impact(ui, names));
                        },
                    );
                    let y = r.bottom() - 82.;
                    rule(ui, r.left() + 2., y, r.width() - 4., EDGE);
                    let cancel = pack_button(
                        ui,
                        at(r.right() - 307., y + 19., 100., 43.),
                        "Cancel",
                        false,
                        true,
                    );
                    let count = names.len();
                    let verb = if count == 1 {
                        "Delete 1 backup".to_owned()
                    } else {
                        format!("Delete {count} backups")
                    };
                    let apply = ActionStyle::Stop.button(
                        ui,
                        at(r.right() - 195., y + 19., 174., 43.),
                        None,
                        &verb,
                        count > 0 && !self.busy(),
                        16.,
                    );
                    (close || cancel, apply)
                },
            );
            if dismiss || close {
                self.copies.preview = None;
            } else if apply && let Some(names) = self.copies.preview.take() {
                self.apply_retention(names)?;
            }
        }
        if let Some(mut rename) = self.copies.rename.take() {
            let (dismiss, (cancel, save)) =
                overlay(ctx, "rename-backup", vec2(464., 255.05), 128, |ui, r| {
                    let shadow = egui::Shadow {
                        offset: [0, 4],
                        blur: 15,
                        spread: 0,
                        color: Color32::from_black_alpha(77),
                    };
                    ui.painter().add(shadow.as_shape(r, 8));
                    surface(ui, r, 8, PANEL, Stroke::NONE);
                    let cx = r.center().x;
                    let y = r.top();
                    mid(ui, pos2(cx, y + 46.04), "Rename Backup", bold(18.72), DIM);
                    mid(ui, pos2(cx, y + 95.48), "New name:", regular(15.2), MUTED);
                    let field = at(r.left() + 32., y + 119.67, r.width() - 64., 39.19);
                    let edit = Entry {
                        fill: DARK,
                        border: BORDER,
                        px: 16.,
                        padding: 17.,
                        ..Default::default()
                    }
                    .text(ui, field, &mut rename.draft, "");
                    if rename.focus && !ui.is_sizing_pass() {
                        use egui::text::{CCursor, CCursorRange};
                        edit.request_focus();
                        let mut state =
                            egui::TextEdit::load_state(ctx, edit.id).unwrap_or_default();
                        state.cursor.set_char_range(Some(CCursorRange::two(
                            CCursor::new(0),
                            CCursor::new(rename.draft.chars().count()),
                        )));
                        egui::TextEdit::store_state(ctx, edit.id, state);
                        rename.focus = false;
                    }
                    let valid = !rename.draft.trim().is_empty()
                        && !self.busy()
                        && self.copies.reading.is_none();
                    let y = y + 182.86;
                    let save = pack_button(
                        ui,
                        at(field.right() - 114., y, 114., 42.),
                        "Rename",
                        true,
                        valid,
                    ) || valid
                        && edit.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let cancel = pack_button(
                        ui,
                        at(field.right() - 224., y, 98., 42.),
                        "Cancel",
                        false,
                        true,
                    );
                    (cancel, save)
                });
            if !dismiss && !cancel {
                if save {
                    if let Err(error) = self
                        .backup_action(Action::Rename(rename.name.clone(), rename.draft.clone()))
                    {
                        self.copies.rename = Some(rename);
                        return Err(error);
                    }
                } else {
                    self.copies.rename = Some(rename);
                }
            }
        }
        Ok(())
    }
}
impl Copies {
    fn statistics(&self, ui: &mut Ui) {
        let Some(newest) = self.items.first() else {
            return;
        };
        let oldest = self.items.last().unwrap();
        let size = total(&self.items);
        let n = self.items.len();
        let w = (ui.available_width() - 32.) / 3.;
        row(ui, 20.);
        for (index, fields) in [
            [
                ("TOTAL BACKUPS", n.to_string()),
                ("TOTAL SIZE", bytes(size)),
                ("AVERAGE SIZE", bytes(size / n as u64)),
            ],
            [
                ("STORAGE SAVED", bytes(self.saved)),
                (
                    "OLDEST BACKUP",
                    timestamp(oldest.timestamp).replace(", ", " "),
                ),
                (
                    "NEWEST BACKUP",
                    timestamp(newest.timestamp).replace(", ", " "),
                ),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            let line = row(ui, if index == 0 { 77. } else { 103. });
            for (i, (title, value)) in fields.into_iter().enumerate() {
                let r = at(
                    line.left() + (w + 16.) * i as f32,
                    line.top(),
                    w,
                    line.height(),
                );
                surface(ui, r, 6, AREA, Stroke::new(1_f32, EDGE));
                let p = r.left_top() + vec2(13., 23.8);
                left(ui, p, title, medium(14.4), DULL);
                let saved = title == "STORAGE SAVED";
                truncate(
                    ui,
                    at(p.x, p.y + 13., w - 26., 26.),
                    &value,
                    medium(if w < 212. { 15.2 } else { 17.6 }),
                    if saved { GREEN } else { TEXT },
                    Align::Min,
                );
                if saved {
                    left(
                        ui,
                        p + vec2(0., 58.),
                        "Space freed by retention policies",
                        italic(12.),
                        DULL,
                    );
                }
            }
            row(ui, if index == 0 { 16. } else { 24. });
        }
        let line = row(ui, 57.);
        rule(ui, line.left(), line.top(), line.width(), EDGE);
        left(
            ui,
            line.left_center(),
            "Size Growth (Last 30 Days)",
            medium(16.),
            TEXT,
        );
        let chart = row(ui, 118.);
        surface(ui, chart, 4, AREA, Stroke::new(1_f32, EDGE));
        let view = chart.shrink(9.);
        let mut sizes = std::collections::BTreeMap::<String, u64>::new();
        let cutoff = Local::now().timestamp_millis() - 30 * 86_400_000;
        for b in &self.items {
            if b.timestamp >= cutoff
                && let Some(when) = DateTime::from_timestamp_millis(b.timestamp)
            {
                let entry = sizes
                    .entry(when.with_timezone(&Local).format("%Y-%m-%d").to_string())
                    .or_default();
                *entry = entry.saturating_add(b.size);
            }
        }
        let peak = sizes.values().copied().max().unwrap_or_default().max(1);
        let w = (view.width() + 2.) / sizes.len().max(1) as f32;
        for (i, (date, size)) in sizes.iter().enumerate() {
            let h = (view.height() * (*size as f32 / peak as f32)).max(1.);
            let bar = at(view.left() + w * i as f32, view.bottom() - h, w - 2., h);
            shaded(ui, bar, 1, LIGHT, SKY);
            hit(ui, bar, date, false).on_hover_text(format!("{date} · {}", bytes(*size)));
        }
        row(ui, 16.);
        let avg = row(ui, 56.);
        surface(ui, avg, 4, AREA, Stroke::new(1_f32, EDGE));
        emoji(ui, avg.left_center() + vec2(26., 0.), "📊", 19.2);
        let text = if n > 1 {
            let interval = (newest.timestamp - oldest.timestamp) / (n - 1) as i64;
            let (unit, scale) = if interval >= 86_400_000 {
                ("day", 86_400_000)
            } else if interval >= 3_600_000 {
                ("hour", 3_600_000)
            } else {
                ("minute", 60_000)
            };
            let value = (interval as f64 / scale as f64).round() as i64;
            format!("{value} {unit}{}", if value == 1 { "" } else { "s" })
        } else {
            "—".into()
        };
        left(
            ui,
            avg.left_center() + vec2(47., 0.),
            format!("Average backup interval: {text}"),
            regular(14.4),
            HINT,
        );
        row(ui, 19.);
    }

    fn impact(&self, ui: &mut Ui, names: &[String]) {
        let removed: BTreeSet<_> = names.iter().collect();
        let sum = self
            .items
            .iter()
            .filter(|b| removed.contains(&b.name))
            .fold(0u64, |n, b| n.saturating_add(b.size));
        let heading = row(ui, 50.);
        glyph(
            ui,
            heading.left_center() + vec2(12., 0.),
            Icon::TriangleAlert,
            22.,
            WARN,
        );
        left(
            ui,
            heading.left_center() + vec2(34., 0.),
            "Deletion is permanent.",
            medium(17.),
            WARN,
        );
        end(
            ui,
            heading.right_center(),
            format!("Free {}", bytes(sum)),
            medium(16.),
            WHITE,
        );
        let text = self.limits.description();
        let height = lines_height(ui, ui.available_width(), &text, regular(15.), 22.);
        let details = row(ui, height + 8.);
        paragraph(ui, details, &text, regular(15.), DIM, 22., false);
        for (delete, label, n) in [
            (true, "To delete", names.len()),
            (
                false,
                "To keep",
                self.items.len().saturating_sub(names.len()),
            ),
        ] {
            if n == 0 {
                continue;
            }
            let title = row(ui, 47.);
            left(
                ui,
                title.left_center(),
                format!("{label} ({n})"),
                bold(17.),
                if delete { ERROR } else { GOOD },
            );
            for b in self
                .items
                .iter()
                .filter(|b| removed.contains(&b.name) == delete)
            {
                let line = row(ui, 53.).shrink2(vec2(0., 3.));
                if !ui.is_rect_visible(line) {
                    continue;
                }
                surface(
                    ui,
                    line,
                    7,
                    if delete { rgb(0x39293a) } else { DARK },
                    Stroke::NONE,
                );
                let name = at(
                    line.left() + 14.,
                    line.top(),
                    line.width() - 330.,
                    line.height(),
                );
                truncate(ui, name, &b.name, medium(16.), WHITE, Align::Min);
                ui.interact(
                    name,
                    ui.id().with(("review-backup", &b.name)),
                    egui::Sense::hover(),
                )
                .on_hover_text(&b.name);
                end(
                    ui,
                    line.right_center() - vec2(152., 0.),
                    timestamp(b.timestamp),
                    regular(14.),
                    DIM,
                );
                end(
                    ui,
                    line.right_center() - vec2(14., 0.),
                    bytes(b.size),
                    regular(15.),
                    WHITE,
                );
            }
        }
    }
}
