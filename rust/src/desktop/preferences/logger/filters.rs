use super::*;
use chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveDateTime};

fn choose<T: Ord + Clone>(
    ui: &mut Ui,
    r: Rect,
    name: &str,
    selected: &mut BTreeSet<T>,
    choices: impl FnOnce() -> Vec<T>,
    label: impl Fn(&T) -> String,
) {
    let all = format!("All {name}");
    let text = match selected.len() {
        0 => all.clone(),
        1 => label(selected.first().unwrap()),
        n => format!("{n} {name}"),
    };
    let button = hit(ui, r, &text, true);
    let popup = egui::Popup::menu(&button)
        .width(210.)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            Frame::new()
                .fill(TILE)
                .stroke(Stroke::new(1_f32, EDGE))
                .corner_radius(8)
                .inner_margin(4),
        );
    surface(ui, r, 8, tint(BAR, &button), Stroke::NONE);
    truncate(
        ui,
        at(r.left() + 16., r.top(), r.width() - 48., r.height()),
        &text,
        regular(14.),
        WHITE,
        Align::Min,
    );
    let d = if popup.is_open() { -3. } else { 3. };
    stroke(
        ui,
        r.right_center() - vec2(26., 0.),
        &[(-7., -d), (0., d), (7., -d)],
        WHITE,
    );
    focus(ui, &button);
    popup.show(|ui| {
        ui.set_width(202.);
        ui.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical().max_height(250.).show(ui, |ui| {
            let values = choices();
            for value in std::iter::once(None).chain(values.iter().map(Some)) {
                let on = value.map_or(selected.is_empty(), |v| selected.contains(v));
                let text = value.map_or_else(|| all.clone(), &label);
                let rect = row(ui, 34.);
                let pick = hit(ui, rect, &text, true);
                if on || pick.hovered() {
                    surface(
                        ui,
                        rect,
                        5,
                        if on { rgb(0x174370) } else { BAR },
                        Stroke::NONE,
                    );
                }
                let box_ =
                    Rect::from_center_size(rect.left_center() + vec2(19., 0.), vec2(15., 15.));
                surface(
                    ui,
                    box_,
                    3,
                    if on { ACCENT } else { TILE },
                    Stroke::new(1_f32, if on { ACCENT } else { LABEL }),
                );
                if on {
                    stroke(ui, box_.center(), &[(-4., 0.), (-1., 3.), (4., -3.)], WHITE);
                }
                truncate(
                    ui,
                    at(rect.left() + 36., rect.top(), rect.width() - 44., 34.),
                    &text,
                    regular(14.),
                    WHITE,
                    Align::Min,
                );
                if pick.clicked() {
                    if let Some(v) = value {
                        if !selected.remove(v) {
                            selected.insert(v.clone());
                        }
                    } else {
                        selected.clear();
                    }
                }
            }
        });
    });
}

#[derive(Default)]
pub(super) struct Date {
    display: String,
    month: Option<NaiveDate>,
}
fn parse(value: &str) -> String {
    let raw = value.trim();
    for fmt in ["%m/%d/%Y %I:%M %p", "%m/%d/%Y %H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(date) = NaiveDateTime::parse_from_str(raw, fmt) {
            return date.format("%Y-%m-%d %H:%M").to_string();
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%m/%d/%Y") {
        return date.to_string();
    }
    raw.to_owned()
}
impl Date {
    fn show(&mut self, ui: &mut Ui, r: Rect, label: &str, value: &mut String) {
        left(ui, r.left_top() - vec2(0., 15.), label, regular(14.), LABEL);
        surface(ui, r, 6, BAR, Stroke::new(1_f32, EDGE));
        let edit = Entry {
            fill: BAR,
            border: BAR,
            radius: 5,
            padding: 12.,
            px: 14.,
            ..Default::default()
        }
        .text(
            ui,
            at(
                r.left() + 1.,
                r.top() + 1.,
                r.width() - 35.,
                r.height() - 2.,
            ),
            &mut self.display,
            "",
        );
        if self.display.is_empty() && !edit.has_focus() {
            left(
                ui,
                r.left_center() + vec2(14., 0.),
                "mm/dd/yyyy  --:-- --",
                egui::FontId::monospace(13.),
                WHITE,
            );
        }
        if edit.changed() {
            *value = parse(&self.display);
            self.month = None;
        }
        let button = hit(
            ui,
            at(r.right() - 34., r.top(), 33., r.height()),
            &format!("Choose {label}"),
            true,
        );
        let p = button.rect.center();
        let c = if button.hovered() { WHITE } else { LABEL };
        surface(
            ui,
            Rect::from_center_size(p, vec2(10., 10.)),
            1,
            Color32::TRANSPARENT,
            Stroke::new(1.3_f32, c),
        );
        stroke(ui, p, &[(-5., -2.), (5., -2.)], c);
        for x in [-3., 3.] {
            stroke(ui, p, &[(x, -6.), (x, -3.)], c);
        }
        egui::Popup::menu(&button)
            .width(256.)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                Frame::new()
                    .fill(TILE)
                    .stroke(Stroke::new(1_f32, EDGE))
                    .corner_radius(8)
                    .inner_margin(9),
            )
            .show(|ui| {
                ui.set_width(238.);
                ui.spacing_mut().item_spacing.y = 0.;
                let today = Local::now().date_naive();
                let current = value.get(..10).and_then(|s| s.parse::<NaiveDate>().ok());
                let month = *self
                    .month
                    .get_or_insert_with(|| current.unwrap_or(today).with_day(1).unwrap());
                let title = row(ui, 32.);
                mid(ui, title.center(), month.format("%B %Y"), bold(14.), WHITE);
                if ActionStyle::Secondary.button(
                    ui,
                    at(title.left(), title.top(), 30., 28.),
                    None,
                    "‹",
                    true,
                    18.,
                ) {
                    self.month = month.checked_sub_months(Months::new(1));
                }
                if ActionStyle::Secondary.button(
                    ui,
                    at(title.right() - 30., title.top(), 30., 28.),
                    None,
                    "›",
                    true,
                    18.,
                ) {
                    self.month = month.checked_add_months(Months::new(1));
                }
                let labels = row(ui, 28.);
                for (i, name) in ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
                    .iter()
                    .enumerate()
                {
                    mid(
                        ui,
                        labels.left_center() + vec2(17. + i as f32 * 34., 0.),
                        name,
                        regular(13.),
                        LABEL,
                    );
                }
                let start = month.weekday().num_days_from_sunday() as i32;
                let mut pick = None;
                for k in 0..6 {
                    let week = row(ui, 29.);
                    for i in 0..7 {
                        let offset = k * 7 + i - start;
                        if offset < 0 {
                            continue;
                        }
                        let Some(date) = month.checked_add_days(Days::new(offset as u64)) else {
                            continue;
                        };
                        if date.month() != month.month() {
                            continue;
                        }
                        let area = at(week.left() + 34. * i as f32, week.top(), 33., 28.);
                        if date == today && current != Some(date) {
                            surface(ui, area, 6, Color32::TRANSPARENT, Stroke::new(1_f32, LIGHT));
                        }
                        if (if current == Some(date) {
                            ActionStyle::Primary
                        } else {
                            ActionStyle::Quiet
                        })
                        .button(
                            ui,
                            area,
                            None,
                            &date.day().to_string(),
                            true,
                            13.,
                        ) {
                            pick = Some(date);
                        }
                    }
                }
                row(ui, 6.);
                let foot = row(ui, 29.);
                if ActionStyle::Primary.button(
                    ui,
                    at(foot.left(), foot.top(), 80., 28.),
                    None,
                    "Today",
                    true,
                    14.,
                ) {
                    pick = Some(today);
                }
                if ActionStyle::Secondary.button(
                    ui,
                    at(foot.right() - 80., foot.top(), 80., 28.),
                    None,
                    "Clear",
                    true,
                    14.,
                ) {
                    value.clear();
                    *self = Self::default();
                    ui.close();
                }
                if let Some(date) = pick {
                    let time = value
                        .get(10..)
                        .filter(|s| s.starts_with(' '))
                        .unwrap_or_default();
                    self.display = format!("{}{time}", date.format("%m/%d/%Y"));
                    *value = format!("{date}{time}");
                    ui.close();
                }
            });
    }
}

impl Window {
    pub(super) fn issues(&self) -> bool {
        self.filter.levels.len() == 3
            && [Level::Warn, Level::Error, Level::Fatal]
                .iter()
                .all(|level| self.filter.levels.contains(level))
    }
    pub(super) fn has_scope(&self) -> bool {
        let f = &self.filter;
        !f.instances.is_empty()
            || !f.categories.is_empty()
            || !f.start.is_empty()
            || !f.end.is_empty()
    }
    pub(super) fn has_filters(&self) -> bool {
        !self.filter.query.is_empty() || !self.filter.levels.is_empty() || self.has_scope()
    }
    pub(super) fn filters(&mut self, ui: &mut Ui, logs: &Log) {
        let bounds = row(ui, 52.);
        let x = bounds.left();
        let y = bounds.top();
        let bar = at(x, y, bounds.width() - 382., 38.);
        let id = egui::Id::new("log-query");
        let active = ui.memory(|m| m.has_focus(id));
        surface(
            ui,
            bar,
            8,
            BAR,
            Stroke::new(1_f32, if active { LIGHT } else { EDGE }),
        );
        glyph(
            ui,
            bar.left_center() + vec2(20., 0.),
            Icon::Search,
            18.,
            LABEL,
        );
        Entry {
            fill: BAR,
            border: BAR,
            radius: 8,
            px: 15.,
            padding: 7.,
            ..Default::default()
        }
        .edit(
            ui,
            at(x + 33., y + 1., bar.width() - 36., 36.),
            id,
            &mut self.filter.query,
            "Search logs",
        )
        .on_hover_text("Search logs  ·  Ctrl+F");
        let issues = self.issues();
        let style = |on| {
            if on {
                ActionStyle::Primary
            } else {
                ActionStyle::Secondary
            }
        };
        if style(issues).button(
            ui,
            at(bar.right() + 12., y, 123., 38.),
            Some(Icon::TriangleAlert),
            "Issues",
            true,
            14.,
        ) {
            if issues {
                self.filter.levels.clear();
            } else {
                self.filter.levels = Filter::from_level(Level::Warn).levels;
            }
        }
        let applied = self.has_scope() || (!issues && !self.filter.levels.is_empty());
        if style(self.expanded).button(
            ui,
            at(bar.right() + 145., y, 136., 38.),
            Some(Icon::SlidersHorizontal),
            if !self.expanded && applied {
                "Filtered"
            } else {
                "Filters"
            },
            true,
            14.,
        ) {
            self.expanded = !self.expanded;
        }
        if self.has_filters()
            && ActionStyle::Quiet.button(
                ui,
                at(bounds.right() - 88., y, 88., 38.),
                Some(Icon::RotateCcw),
                "Reset",
                true,
                14.,
            )
        {
            self.filter = Filter {
                after: self.filter.after,
                ..Default::default()
            };
            self.dates = Default::default();
        }
        if !self.expanded {
            return;
        }
        let main = 52.;
        let y = row(ui, main + if self.date_range { 78. } else { 0. }).top();
        let f = &mut self.filter;
        choose(
            ui,
            at(x, y, 120., 38.),
            "Levels",
            &mut f.levels,
            || Level::VALUES.into(),
            |l| l.name().into(),
        );
        choose(
            ui,
            at(x + 132., y, 139., 38.),
            "Instances",
            &mut f.instances,
            || {
                logs.entries()
                    .iter()
                    .map(|r| r.instance.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            },
            |s| {
                if s.is_empty() {
                    "Application".into()
                } else {
                    s.clone()
                }
            },
        );
        choose(
            ui,
            at(x + 283., y, 147., 38.),
            "Categories",
            &mut f.categories,
            || {
                logs.entries()
                    .iter()
                    .map(|r| r.category.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            },
            |s| initial(s),
        );
        let label = if self.date_range {
            "Hide dates"
        } else if !f.start.is_empty() || !f.end.is_empty() {
            "Dates set"
        } else {
            "Date range"
        };
        if pack_button(ui, at(x + 442., y, 121., 38.), label, false, true) {
            self.date_range = !self.date_range;
        }
        if self.date_range {
            let y = y + main + 26.;
            self.dates[0].show(ui, at(x, y, 227., 37.), "Start date", &mut f.start);
            self.dates[1].show(ui, at(x + 239., y, 227., 37.), "End date", &mut f.end);
            if pack_button(
                ui,
                at(x + 478., y, 100., 37.),
                "Clear",
                false,
                !f.start.is_empty() || !f.end.is_empty(),
            ) {
                self.dates = Default::default();
                f.start.clear();
                f.end.clear();
            }
        }
    }
}
#[cfg(test)]
#[test]
fn date_filter_keeps_optional_time_and_accepts_local_or_iso_text() {
    assert_eq!(parse("12/18/2026 04:08 PM"), "2026-12-18 16:08");
    assert_eq!(parse("12/18/2026"), "2026-12-18");
    assert_eq!(parse("2026-12-18 16:08"), "2026-12-18 16:08");
    assert_eq!(parse("12/32/2026"), "12/32/2026");
}
