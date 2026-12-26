use super::*;

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

impl Desktop {
    pub(super) fn backup_header(&mut self, ui: &mut Ui) {
        let enabled = !self.busy();
        let stats = self.copies.reading.is_none() && !self.copies.items.is_empty();
        let saved = self.copies.tab == 0;
        let narrow = saved && ui.available_width() < 622.;
        let head = row(ui, if narrow { 122. } else { 72. });
        left(
            ui,
            head.left_top() + vec2(0., 20.),
            "Backups",
            bold(29.),
            WHITE,
        );
        let count = self.copies.items.len();
        let schedule = if self.server.clock.enabled {
            "Scheduled"
        } else {
            "Manual only"
        };
        let summary = if stats {
            format!(
                "{count} saved  ·  {}  ·  {schedule}",
                bytes(total(&self.copies.items))
            )
        } else {
            schedule.to_string()
        };
        truncate(
            ui,
            at(
                head.left(),
                head.top() + 38.,
                if narrow || !saved {
                    head.width()
                } else {
                    head.width() - 358.
                },
                24.,
            ),
            &summary,
            regular(15.),
            MUTED,
            Align::Min,
        );
        if !saved {
            if let Some((message, when)) = &self.copies.status {
                if when.elapsed() < Duration::from_secs(3) {
                    end(
                        ui,
                        head.right_top() + vec2(0., 21.),
                        message,
                        medium(15.),
                        GOOD,
                    );
                    ui.ctx().request_repaint_after(Duration::from_millis(800));
                } else {
                    self.copies.status = None;
                }
            }
            row(ui, 8.);
            return;
        }
        let y = if narrow {
            head.bottom() - 28.
        } else {
            head.center().y
        };
        let x = head.right() - 294.;
        if stats {
            let area = at(x - 54., y - 21., 42., 42.);
            let btn = hit(ui, area, "View backup statistics", true)
                .on_hover_text("Storage and backup statistics");
            surface(ui, area, 9, tint(BUTTON, &btn), Stroke::new(1_f32, BORDER));
            glyph(ui, area.center(), Icon::ChartNoAxesCombined, 21., DIM);
            focus(ui, &btn);
            if btn.clicked() {
                self.copies.stats = true;
            }
        }
        let scopes = ["World only", "Full server"];
        if let Some(i) = dropdown(
            ui,
            at(x, y - 21., 139., 42.),
            scopes[usize::from(self.copies.full)],
            &scopes,
            enabled,
            15.5,
        ) {
            self.copies.full = i == 1;
        }
        if pack_button(
            ui,
            at(x + 151., y - 21., 143., 42.),
            "Back up now",
            true,
            enabled,
        ) {
            self.copies.tab = 0;
            let scope = if self.copies.full {
                Scope::Full
            } else {
                Scope::World
            };
            self.create_copy(scope, "manual");
        }
        row(ui, 8.);
    }
    pub(super) fn automation(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = !self.busy();
        let old = self.server.clock.clone();
        let clock = &mut self.server.clock;
        let body = tile(ui, if clock.enabled { 304. } else { 64. });
        let x = body.left();
        let y = body.top();
        let w = body.width();
        toggle(
            ui,
            at(x + 4., y, 247., 26.),
            "Automatic backups",
            &mut clock.enabled,
            enabled,
            16.,
        );
        let mut run = false;
        if old.enabled {
            run = ActionStyle::Secondary.button(
                ui,
                at(body.right() - 188., y - 6., 188., 39.),
                Some(Icon::History),
                "Run schedule now",
                enabled && clock.enabled,
                15.,
            );
            rule(ui, x, y + 46., w, EDGE);
            let editable = enabled && clock.enabled;
            let step = (w + 16.) / 3.;
            let target = y + 149.;
            let choices = FREQUENCIES.iter().map(|(_, s)| *s).collect::<Vec<_>>();
            let frequency = FREQUENCIES
                .iter()
                .find(|(ms, _)| *ms == clock.frequency)
                .map_or("Custom", |(_, s)| *s);
            left(ui, pos2(x, target - 57.4), "Frequency", medium(14.4), HINT);
            if let Some(i) = dropdown(
                ui,
                at(x, target - 38.16, (step - 16.).min(227.), 38.16),
                frequency,
                &choices,
                editable,
                15.2,
            ) {
                clock.frequency = FREQUENCIES[i].0;
            }
            let timed = clock.frequency >= 86_400_000;
            if timed {
                let mut offset = x + step;
                left(
                    ui,
                    pos2(offset, target - 58.),
                    "Time (24h)",
                    medium(14.4),
                    HINT,
                );
                let weekly = clock.frequency == 604_800_000;
                let scale = if weekly {
                    ((step - 16.) / 298.).min(1.)
                } else {
                    1.
                };
                if weekly {
                    if let Some(i) = dropdown(
                        ui,
                        at(offset, target - 38., 122. * scale, 38.),
                        SHORT[clock.day.min(6) as usize],
                        &SHORT,
                        editable,
                        15.2,
                    ) {
                        clock.day = i as u32;
                    }
                    offset += 130. * scale;
                }
                let entry = box_input(editable, 15.2);
                entry.number(
                    ui,
                    at(offset, target - 31.2, 73.6 * scale, 31.2),
                    &mut clock.hour,
                    0..=23,
                );
                mid(
                    ui,
                    pos2(offset + 83.6 * scale, target - 15.6),
                    ":",
                    bold(16.),
                    DIM,
                );
                entry.number(
                    ui,
                    at(offset + 93.6 * scale, target - 31.2, 73.6 * scale, 31.2),
                    &mut clock.minute,
                    0..=59,
                );
            }
            let origin = x + if timed { step * 2. } else { step };
            left(
                ui,
                pos2(origin, target - 72.8),
                "Content",
                medium(14.4),
                HINT,
            );
            for (i, kind) in [Scope::Full, Scope::World].into_iter().enumerate() {
                let title = if kind == Scope::Full {
                    "Full"
                } else {
                    "World-only"
                };
                let area = at(origin + 6., target - 51. + i as f32 * 31., 118., 20.);
                let btn = hit(ui, area, title, editable);
                let p = area.left_center() + vec2(10., 0.);
                if btn.clicked() {
                    clock.scope = kind;
                }
                let selected = clock.scope == kind;
                let edge = if selected && editable { SKY } else { MUTED };
                ui.painter().circle(p, 9.5, DARK, Stroke::new(1_f32, edge));
                if selected {
                    ui.painter()
                        .circle_filled(p, 6., if editable { SKY } else { MUTED });
                }
                left(ui, p + vec2(25., -1.), title, regular(14.4), HINT);
                focus(ui, &btn);
            }
            if !editable {
                surface(
                    ui,
                    at(x, y + 71.8, w, 100.),
                    0,
                    Color32::from_rgba_unmultiplied(41, 45, 53, 67),
                    Stroke::NONE,
                );
            }
            toggle(
                ui,
                at(x, target + 15., 267., 26.),
                "Only after player activity",
                &mut clock.only_after_play,
                editable,
                15.,
            );
            toggle(
                ui,
                at(body.right() - 183., target + 15., 183., 26.),
                "Run on app launch",
                &mut clock.run_on_launch,
                editable,
                15.,
            );
            left(
                ui,
                pos2(x + 30., target + 55.),
                if clock.only_after_play {
                    "Skip idle periods. Players still online count, too."
                } else {
                    "Back up even when nobody has played."
                },
                regular(14.),
                HINT,
            );
            rule(ui, x, target + 77., w, EDGE);
            let next = if clock.frequency >= 86_400_000 {
                let day = if clock.frequency == 604_800_000 {
                    DAYS[clock.day.min(6) as usize]
                } else {
                    "daily"
                };
                format!("{day} at {:02}:{:02}", clock.hour, clock.minute)
            } else {
                format!(
                    "every {}h {}m",
                    clock.frequency / 3_600_000,
                    (clock.frequency % 3_600_000) / 60_000
                )
            };
            let last = clock
                .last_run
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|t| timestamp(t.timestamp_millis()))
                .unwrap_or_else(|| "Never".into());
            let cy = target + 106.;
            left(ui, pos2(x, cy), format!("Runs {next}"), medium(14.4), TEXT);
            end(
                ui,
                pos2(body.right(), cy),
                format!("Last run  ·  {last}"),
                regular(14.4),
                DULL,
            );
        }
        row(ui, 20.);
        if (
            clock.enabled,
            clock.frequency,
            clock.hour,
            clock.minute,
            clock.day,
            clock.scope,
            clock.only_after_play,
            clock.run_on_launch,
        ) != (
            old.enabled,
            old.frequency,
            old.hour,
            old.minute,
            old.day,
            old.scope,
            old.only_after_play,
            old.run_on_launch,
        ) && let Err(e) = self.save_schedule()
        {
            self.server.clock = old;
            return Err(e);
        }
        if run {
            let scope = self.server.clock.scope;
            self.create_copy(scope, "manual-auto");
        }
        Ok(())
    }
}
