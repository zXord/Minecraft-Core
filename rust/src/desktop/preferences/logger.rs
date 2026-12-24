//! Log viewer follows the profile's filters and retention limits. The table
//! lays out just the rows visible in the scroll area, even with 10,000 entries.
use super::*;
use crate::diagnostics::{Entry as Record, Filter, Format, Level, Log, Settings as LogSettings};
use egui::{Rect, Stroke, pos2};
use std::collections::{BTreeMap, BTreeSet};
mod dialogs;
mod filters;
const BG: Color32 = NIGHT;
const TILE: Color32 = PANEL;
const BAR: Color32 = BUTTON;
const LABEL: Color32 = MUTED;
const EDGE: Color32 = LINE;
const ACCENT: Color32 = PRIMARY;

struct Results {
    filter: Filter,
    indices: Vec<usize>,
    latest: u64,
    len: usize,
}

pub(super) struct Window {
    filter: Filter,
    edit: Option<LogSettings>,
    selected: Option<Record>,
    stats: bool,
    expanded: bool,
    results: Option<Results>,
    reveal: Option<u64>,
    scroll_to: Option<usize>,
    error: Option<String>,
    exported: Option<(PathBuf, usize)>,
    dates: [filters::Date; 2],
    date_range: bool,
    ctx: Option<Context>,
    copied: Option<(Option<u64>, std::time::Instant)>,
}

fn timestamps(s: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .map(|v| v.format("%-m/%-d/%Y, %-I:%M:%S %p").to_string())
        .unwrap_or_else(|_| s.to_string())
}
fn color(level: Level) -> Color32 {
    match level {
        Level::All | Level::Debug => MUTED,
        Level::Info => LIGHT,
        Level::Warn => WARN,
        Level::Error => ERROR,
        Level::Fatal => CORAL,
    }
}
fn initial(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}
fn stroke(ui: &Ui, p: egui::Pos2, points: &[(f32, f32)], c: Color32) {
    ui.painter().add(egui::Shape::line(
        points.iter().map(|(x, y)| p + vec2(*x, *y)).collect(),
        Stroke::new(1.35_f32, c),
    ));
}
fn tool(ui: &mut Ui, r: Rect, name: &str) -> bool {
    let resp = hit_id(ui, egui::Id::new(("log-tool", name)), r, name, true).on_hover_text(name);
    let glyph_id = if name == "Log settings" {
        Icon::Settings
    } else {
        Icon::Copy
    };
    surface(ui, r, 8, tint(BAR, &resp), Stroke::NONE);
    let fg = if resp.hovered() { WHITE } else { INK };
    glyph(ui, r.center(), glyph_id, 18., fg);
    focus(ui, &resp);
    resp.clicked()
}
// The complete error chain is already present in the readable message.
// Keep its structured copy in clipboard/JSON, and only show extra context.
fn repeated_causes(message: &str, data: &serde_json::Value) -> bool {
    if data.as_object().is_none_or(|map| map.len() != 1) {
        return false;
    }
    data["causes"].as_array().is_some_and(|causes| {
        !causes.is_empty()
            && causes
                .iter()
                .all(|cause| cause.as_str().is_some_and(|text| message.contains(text)))
    })
}

fn copy_block(ui: &mut Ui, label: &str, action: &str, text: &str) {
    let heading = row(ui, 26.);
    left(ui, heading.left_center(), label, regular(13.), LABEL);
    let font = egui::FontId::monospace(12.8);
    let width = (ui.available_width() - 54.).max(20.);
    let h = lines_height(ui, width, text, font.clone(), 19.2).max(19.2);
    let area = row(ui, h + 32.);
    surface(ui, area, 6, BG, Stroke::new(1_f32, EDGE));
    paragraph(
        ui,
        at(area.left() + 16., area.top() + 16., width, h),
        text,
        font,
        WHITE,
        19.2,
        false,
    );
    let button = at(area.right() - 34., area.top() + 8., 26., 26.);
    surface(ui, button, 4, BAR, Stroke::NONE);
    if tool(ui, button, action) {
        ui.ctx().copy_text(text.to_owned());
    }
    row(ui, 24.);
}

impl Window {
    pub fn new(settings: &LogSettings) -> Self {
        Self {
            filter: Filter::from_level(settings.log_level),
            edit: None,
            selected: None,
            stats: false,
            expanded: false,
            results: None,
            reveal: None,
            scroll_to: None,
            error: None,
            exported: None,
            dates: Default::default(),
            date_range: false,
            ctx: None,
            copied: None,
        }
    }
    fn save(&mut self, app: &mut Desktop) -> Result<()> {
        let cfg = self.edit.as_ref().context("Choose logger settings")?;
        app.profile.edit(|data| cfg.write(data))?;
        app.logs.apply_settings(cfg.clone())?;
        let ctx = self.ctx.take();
        *self = Self::new(cfg);
        self.ctx = ctx;
        app.ctx.request_repaint();
        Ok(())
    }
    fn export(&mut self, app: &mut Desktop) -> Result<()> {
        self.filter.validate()?;
        let ext = app.logs.settings().export_format.extension();
        let file = rfd::FileDialog::new()
            .set_file_name(format!(
                "minecraft-core-{}.{ext}",
                chrono::Local::now().format("%Y%m%d-%H%M%S")
            ))
            .add_filter("Diagnostic log", &["json", "csv", "txt", "log"])
            .save_file();
        if let Some(path) = file {
            let n = app.logs.export_filtered(&path, &self.filter)?;
            self.exported = Some((path, n));
        }
        Ok(())
    }
    fn table(&mut self, ui: &mut Ui, r: Rect, visible: &[&Record]) {
        let compact = self.selected.is_some();
        // With details open, keep the time, severity and message visible.
        // The full date, instance and category are also in the detail pane.
        let tiny = compact && r.width() < 570.;
        let col = if tiny {
            [0., 86., 0., 0.]
        } else if compact {
            [109., 92., 0., 0.]
        } else if r.width() < 950. {
            [194., 94., 124., 112.]
        } else {
            [202., 112., 158., 132.]
        };
        let w = r.width().max(col.iter().sum::<f32>() + 160.);
        let cell = |i: usize, y: f32, h: f32| {
            at(
                r.left() + col[..i].iter().sum::<f32>() + 16.,
                y,
                (col.get(i).copied().unwrap_or(w - col.iter().sum::<f32>()) - 22.).max(0.),
                h,
            )
        };
        surface(ui, r, 8, BG, Stroke::new(1_f32, EDGE));
        child(ui, r, "table-scroll", |ui| {
            ui.set_max_height(r.height());
            ScrollArea::horizontal()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let delta = ui.cursor().min.x - r.left();
                    ui.set_width(w);
                    let head = row(ui, 47.);
                    surface(ui, head, 8, TILE, Stroke::new(1_f32, EDGE));
                    surface(
                        ui,
                        at(head.left() + 1., head.bottom() - 12., w - 2., 11.),
                        0,
                        TILE,
                        Stroke::NONE,
                    );
                    for (i, title) in ["Timestamp", "Level", "Instance", "Category", "Message"]
                        .iter()
                        .enumerate()
                    {
                        if col.get(i) == Some(&0.) {
                            continue;
                        }
                        let title = if compact && i == 0 { "Time" } else { *title };
                        left(
                            ui,
                            cell(i, head.top(), 47.).left_center() + vec2(delta, 0.),
                            title,
                            medium(15.),
                            WHITE,
                        );
                    }
                    let row_height = 54.;
                    let container = ui.available_height().max(48.);
                    let mut rows = ScrollArea::vertical().id_salt("log-lines");
                    if let Some(index) = self.scroll_to.take() {
                        rows = rows
                            .vertical_scroll_offset(index.saturating_sub(1) as f32 * row_height);
                    }
                    rows.auto_shrink([false, false])
                        .max_height(container)
                        .show_rows(ui, row_height, visible.len(), |ui, range| {
                            for i in range {
                                let rec = visible[i];
                                let line = row(ui, row_height);
                                let response =
                                    hit_id(ui, ui.id().with(("row", i)), line, &rec.text, true);
                                let chosen = self.selected.as_ref() == Some(rec);
                                if chosen || response.hovered() {
                                    surface(
                                        ui,
                                        line.shrink2(vec2(1., 0.)),
                                        0,
                                        if chosen { rgb(0x172f4c) } else { TILE },
                                        Stroke::NONE,
                                    );
                                }
                                let y = line.top() + 13.;
                                let offset = vec2(delta, 0.);
                                if !tiny {
                                    let date = cell(0, y, 27.).translate(offset);
                                    let stamp = if compact {
                                        rec.at
                                            .split_whitespace()
                                            .last()
                                            .unwrap_or(&rec.at)
                                            .to_string()
                                    } else {
                                        timestamps(&rec.at)
                                    };
                                    truncate(
                                        ui,
                                        date,
                                        &stamp,
                                        egui::FontId::monospace(13.),
                                        LABEL,
                                        Align::Min,
                                    );
                                }
                                let mut badge = cell(1, y, 27.).translate(offset);
                                badge.max.x = badge.min.x + 65.;
                                let fg = color(rec.level);
                                surface(ui, badge, 6, fg.gamma_multiply(0.13), Stroke::NONE);
                                mid(ui, badge.center(), rec.level.name(), medium(14.), fg);
                                for (i, text) in [
                                    (
                                        2,
                                        if rec.instance.is_empty() {
                                            "Application"
                                        } else {
                                            &rec.instance
                                        },
                                    ),
                                    (3, &initial(&rec.category)),
                                    (4, &rec.text),
                                ] {
                                    if col.get(i) == Some(&0.) {
                                        continue;
                                    }
                                    truncate(
                                        ui,
                                        cell(i, y, 27.).translate(offset),
                                        text,
                                        regular(15.),
                                        if i == 4 { WHITE } else { DIM },
                                        Align::Min,
                                    );
                                }
                                rule(ui, line.left(), line.bottom() - 1., w, EDGE);
                                if response.clicked() {
                                    self.copied = None;
                                    self.selected = (!chosen).then(|| rec.clone());
                                }
                            }
                        });
                    if visible.is_empty() {
                        mid(
                            ui,
                            head.center_bottom() + vec2(0., 49.),
                            if self.filter.after.is_some() && !self.has_filters() {
                                "Waiting for new events"
                            } else if self.issues()
                                && self.filter.query.is_empty()
                                && !self.has_scope()
                            {
                                "No issues"
                            } else if self.has_filters() {
                                "No matches. Try resetting the filters."
                            } else {
                                "No events yet"
                            },
                            regular(14.),
                            LABEL,
                        );
                    }
                })
        });
    }
    fn details(&mut self, ui: &mut Ui, r: Rect) {
        let Some(rec) = &self.selected else {
            return;
        };
        surface(ui, r, 8, TILE, Stroke::new(1_f32, EDGE));
        let bar = at(r.left() + 1., r.top() + 1., r.width() - 2., 61.);
        surface(ui, bar, 7, BAR, Stroke::NONE);
        left(
            ui,
            bar.left_center() + vec2(16., 0.),
            "Entry details",
            bold(16.),
            WHITE,
        );
        let close = close_button(ui, at(bar.right() - 49., bar.top() + 11., 36., 36.), true);
        let time = timestamps(&rec.at);
        let copied = self.copied.is_some_and(|(id, when)| {
            id == rec.details.id && when.elapsed() < std::time::Duration::from_millis(1500)
        });
        if copied {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        let name = "Copy full log entry to clipboard";
        let button = at(bar.right() - 175., bar.top() + 11., 120., 37.);
        let response =
            hit_id(ui, egui::Id::new(("log-tool", name)), button, name, true).on_hover_text(name);
        if ActionStyle::Secondary.paint(
            ui,
            response,
            if copied { "Copied" } else { "Copy entry" },
            Some(if copied { Icon::Check } else { Icon::Copy }),
            true,
            14.,
        ) {
            ui.ctx().copy_text(rec.clipboard());
            self.copied = Some((rec.details.id, std::time::Instant::now()));
        }
        let content = at(
            r.left() + 1.,
            bar.bottom() + 1.,
            r.width() - 2.,
            (r.height() - 66.).max(1.),
        );
        scroll_box(ui, content, ("record", rec.details.id), |ui| {
            section(ui, f32::MAX, 16., |ui| {
                row(ui, 12.);
                let header = row(ui, 34.);
                left(
                    ui,
                    header.left_center(),
                    rec.level.name(),
                    medium(15.),
                    color(rec.level),
                );
                end(ui, header.right_center(), time, regular(14.), DIM);
                let origin = if rec.instance.is_empty() {
                    "Application"
                } else {
                    &rec.instance
                };
                let subtitle = format!("{origin}  ·  {}", initial(&rec.category));
                let width = ui.available_width();
                let height = lines_height(ui, width, &subtitle, regular(15.), 22.);
                let block = row(ui, height + 16.);
                paragraph(ui, block, &subtitle, regular(15.), WHITE, 22., false);
                copy_block(ui, "Message", "Copy message to clipboard", &rec.text);
                if let Some(stack) = &rec.details.stack_trace {
                    copy_block(ui, "Stack trace", "Copy stack trace to clipboard", stack);
                }
                if let Some(data) = &rec.details.data
                    && !repeated_causes(&rec.text, data)
                {
                    let formatted = serde_json::to_string_pretty(data).unwrap_or_default();
                    copy_block(ui, "Context", "Copy context data to clipboard", &formatted);
                }
                let id = rec.details.id.map(|number| number.to_string());
                for (key, value) in [
                    ("Entry ID", id.as_ref()),
                    ("Source", rec.details.source.as_ref()),
                ] {
                    if let Some(text) = value {
                        let area = row(ui, 23.);
                        left(ui, area.left_center(), key, regular(13.), LABEL);
                        let area = row(ui, 36.);
                        truncate(ui, area, text, regular(14.), WHITE, Align::Min);
                    }
                }
            });
        });
        if close {
            self.selected = None;
        }
    }
    fn contents(&mut self, ui: &mut Ui, app: &mut Desktop) {
        let modal =
            self.edit.is_some() || self.stats || self.exported.is_some() || self.error.is_some();
        if !modal && !egui::Popup::is_any_open(ui.ctx()) {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                ui.memory_mut(|m| m.request_focus(egui::Id::new("log-query")));
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                && self.selected.take().is_none()
            {
                self.expanded = false;
            }
        }
        let head = row(ui, 68.);
        surface(ui, head, 0, PANEL, Stroke::NONE);
        glyph(
            ui,
            head.left_center() + vec2(34., 0.),
            Icon::Terminal,
            23.,
            CORAL,
        );
        left(
            ui,
            head.left_center() + vec2(57., 0.),
            "App log",
            bold(21.),
            WHITE,
        );
        rule(ui, head.left(), head.bottom() - 1., head.width(), BAR);
        let y = head.top() + 15.;
        let folder = app.profile.root.path().join("logs");
        if ActionStyle::Quiet.button(
            ui,
            at(head.right() - 325., y, 138., 38.),
            Some(Icon::FolderOpen),
            "Open folder",
            folder.is_dir(),
            14.,
        ) && let Err(e) = open_folder(&folder)
        {
            self.error = Some(e.to_string());
        }
        if tool(ui, at(head.right() - 60., y, 38., 38.), "Log settings") {
            self.edit = Some(app.logs.settings().clone());
        }
        section(ui, 1440., 24., |ui| {
            row(ui, 20.);
            self.filters(ui, &app.logs);
            let valid = self.filter.validate();
            if let Err(e) = &valid {
                let msg = row(ui, 28.);
                left(ui, msg.left_center(), e, regular(14.), WARN);
            }
            if app.logs.unsaved() {
                let msg = row(ui, 48.);
                glyph(
                    ui,
                    msg.left_center() + vec2(10., 0.),
                    Icon::TriangleAlert,
                    17.,
                    WARN,
                );
                left(
                    ui,
                    msg.left_center() + vec2(28., 0.),
                    "Saving paused. Export to keep a copy.",
                    regular(15.),
                    WARN,
                );
                if ActionStyle::Secondary.button(
                    ui,
                    at(msg.right() - 147., msg.center().y - 18., 147., 36.),
                    Some(Icon::RefreshCw),
                    "Retry saving",
                    true,
                    14.,
                ) {
                    match LogSettings::read(&app.profile.data)
                        .and_then(|cfg| app.logs.retry_saving(&app.profile.root, cfg))
                    {
                        Ok(()) => {
                            self.results = None;
                            self.error = None;
                            ui.ctx().request_repaint();
                        }
                        Err(e) => {
                            self.error = Some(crate::diagnostics::scrub(&format!(
                                "Check the log folder and available space, then retry.\n{e}"
                            )))
                        }
                    }
                }
            }
            let logs = app.logs.entries();
            let filter_changed = self
                .results
                .as_ref()
                .is_none_or(|old| old.filter != self.filter);
            if filter_changed
                || self
                    .results
                    .as_ref()
                    .is_none_or(|old| old.latest != app.logs.latest_id() || old.len != logs.len())
            {
                let indices = logs
                    .iter()
                    .enumerate()
                    .rev()
                    .filter_map(|(index, entry)| self.filter.matches(entry).then_some(index))
                    .collect();
                self.results = Some(Results {
                    filter: self.filter.clone(),
                    indices,
                    latest: app.logs.latest_id(),
                    len: logs.len(),
                });
            }
            let visible = self
                .results
                .as_ref()
                .unwrap()
                .indices
                .iter()
                .map(|&index| &logs[index])
                .collect::<Vec<_>>();
            if self
                .selected
                .as_ref()
                .is_some_and(|selected| !visible.contains(&selected))
            {
                self.selected = None;
            }
            if let Some(id) = self.reveal.take() {
                self.scroll_to = visible
                    .iter()
                    .position(|record| record.details.id == Some(id));
            } else if filter_changed {
                self.scroll_to = Some(0);
            }
            let export = ActionStyle::Primary.button(
                ui,
                at(head.right() - 176., y, 104., 38.),
                Some(Icon::Download),
                "Export",
                valid.is_ok() && !visible.is_empty(),
                14.,
            );
            let area = row(ui, (ui.available_height() - 70.).max(100.));
            if self.selected.is_some() {
                let w = area.width() - (area.width() * 0.38).clamp(333., 510.) - 16.;
                self.table(ui, at(area.left(), area.top(), w, area.height()), &visible);
                self.details(
                    ui,
                    at(
                        area.left() + w + 16.,
                        area.top(),
                        area.width() - w - 16.,
                        area.height(),
                    ),
                );
            } else {
                self.table(ui, area, &visible);
            }
            let footer = row(ui, 66.);
            let count = if visible.len() != logs.len() {
                format!(
                    "{} of {} {}",
                    visible.len(),
                    logs.len(),
                    if logs.len() == 1 { "entry" } else { "entries" }
                )
            } else if logs.len() == 1 {
                "1 entry".into()
            } else {
                format!("{} entries", logs.len())
            };
            left(ui, footer.left_center(), count, regular(14.), LABEL);
            let y = footer.center().y - 18.;
            if ActionStyle::Quiet.button(
                ui,
                at(footer.right() - 280., y, 124., 36.),
                Some(Icon::ChartNoAxesCombined),
                "Statistics",
                !logs.is_empty(),
                14.,
            ) {
                self.stats = true;
            }
            if self.filter.after.is_some() {
                if ActionStyle::Secondary.button(
                    ui,
                    at(footer.right() - 144., y, 144., 36.),
                    Some(Icon::History),
                    "Show history",
                    true,
                    14.,
                ) {
                    self.filter.after = None;
                }
            } else if ActionStyle::Quiet.button(
                ui,
                at(footer.right() - 132., y, 132., 36.),
                None,
                "Clear view",
                !visible.is_empty(),
                14.,
            ) {
                self.filter.after = Some(app.logs.latest_id());
                self.selected = None;
            }
            if self.stats {
                self.statistics(ui.ctx(), &visible, logs.len());
            }
            if export && let Err(e) = self.export(app) {
                self.error = Some(e.to_string());
            }
        });
    }

    pub(super) fn reveal(&mut self, log: &Log, id: u64) {
        self.copied = None;
        self.selected = log
            .entries()
            .iter()
            .rev()
            .find(|entry| entry.details.id == Some(id))
            .cloned();
        if self.selected.is_none() {
            self.error = Some("That entry is no longer available.".into());
        } else {
            self.reveal = Some(id);
            self.filter = Filter::default();
            self.dates = Default::default();
            self.expanded = false;
            self.date_range = false;
            self.stats = false;
        }
        self.refresh();
    }

    pub(super) fn refresh(&self) {
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }
    pub fn show(&mut self, ctx: &Context, app: &mut Desktop) -> bool {
        self.ctx.get_or_insert_with(|| ctx.clone());
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                self.contents(ui, app);
            });
        self.dialogs(ctx, app);
        true
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_logger(&mut self, name: &str) -> Result<()> {
        self.logs.clear_memory();
        self.logs
            .record("Server online", Level::Info, "server", "server1")?;
        let mut window = Window::new(self.logs.settings());
        match name {
            "logger-dates" => {
                window.date_range = true;
                window.expanded = true;
            }
            "logger-filters" => window.expanded = true,
            "logger-issues" => {
                self.logs.record(
                    "The server port is in use",
                    Level::Error,
                    "server",
                    "Alpine Valley",
                )?;
                self.logs
                    .record("Download paused", Level::Warn, "modpack", "Friends")?;
                window.filter = Filter::from_level(Level::Warn);
            }
            "logger-unsaved" => {
                self.logs = Log::default();
                self.logs
                    .record("Server online", Level::Info, "server", "Alpine Valley")?;
            }
            "logger-failure" => {
                self.record_error(
                    &anyhow::anyhow!("The server port is already in use.")
                        .context("Couldn’t start the server"),
                );
                window.reveal(&self.logs, self.logs.latest_id());
            }
            "logger-cleared" => window.filter.after = Some(self.logs.latest_id()),
            "logger-preferences" => window.edit = Some(self.logs.settings().clone()),
            "logger-stats" => window.stats = true,
            "logger-export" => {
                window.exported = Some((PathBuf::from(r"C:\Minecraft\Logs\minecraft-core.json"), 1))
            }
            "logger-details" => window.selected = self.logs.entries().back().cloned(),
            _ => {}
        }
        self.preferences.logger = Some(window);
        Ok(())
    }
}
