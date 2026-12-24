use super::*;
use crate::process::Process;
use egui::{Stroke, pos2};
use std::collections::VecDeque;

/// Cache row measurements only. Cached font atlases can be released when the
/// window is minimized, and a new line shifts at most one old measurement.
#[derive(Default)]
struct Layout {
    heights: VecDeque<f32>,
    next: u64,
    width: f32,
    scale: f32,
    active: bool,
}
impl Layout {
    fn sync(&mut self, width: f32, scale: f32, snapshot: &crate::process::Snapshot) {
        let n = snapshot.lines.len();
        let added = snapshot.console_sequence.wrapping_sub(self.next) as usize;
        let keep = if self.width == width && self.scale == scale {
            n.saturating_sub(added)
        } else {
            0
        };
        self.heights
            .drain(..self.heights.len().saturating_sub(keep));
        self.next = snapshot.console_sequence;
        self.active = snapshot.state.active();
        self.width = width;
        self.scale = scale;
    }
}

pub(super) struct Terminal {
    pub(super) reopen: bool,
    pub(super) version: String,
    process: Process,
    search: String,
    current: Option<usize>,
    follow: bool,
    notice: Option<String>,
    layout: Layout,
    since: Option<u64>,
}
impl Desktop {
    pub(super) fn open_terminal(&mut self, id: String, version: String, process: Process) {
        self.terminals.insert(
            id,
            Terminal {
                layout: Default::default(),
                since: None,
                reopen: true,
                version,
                process,
                search: String::new(),
                current: None,
                follow: true,
                notice: None,
            },
        );
    }
}

fn search_next(indices: &[usize], selected: Option<usize>, back: bool) -> Option<usize> {
    if back {
        indices
            .iter()
            .rev()
            .find(|v| selected.is_none_or(|s| **v < s))
            .or_else(|| indices.last())
            .copied()
    } else {
        indices
            .iter()
            .find(|v| selected.is_none_or(|s| **v > s))
            .or_else(|| indices.first())
            .copied()
    }
}

fn line_color(text: &str) -> Color32 {
    if text.contains("DEBUG") {
        MUTED
    } else if text.contains("ERROR") || text.contains("Exception") || text.contains("FATAL") {
        ERROR
    } else if text.contains("WARN") {
        WARN
    } else {
        TEXT
    }
}

fn clock(stamp: Option<&i64>) -> String {
    stamp
        .and_then(|v| chrono::DateTime::from_timestamp_millis(*v))
        .map(|v| {
            v.with_timezone(&chrono::Local)
                .format("[%-I:%M:%S %p]")
                .to_string()
        })
        .unwrap_or_default()
}

fn text(
    ui: &Ui,
    width: f32,
    line: &str,
    search: &str,
    stamp: &str,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let plain = egui::TextFormat {
        font_id: egui::FontId::monospace(14.),
        color: line_color(line),
        line_height: Some(20.),
        ..Default::default()
    };
    let time = egui::TextFormat {
        font_id: egui::FontId::monospace(13.),
        color: MUTED,
        ..plain.clone()
    };
    job.append(stamp, 0., time);
    let mut last = 0;
    if !search.is_empty() {
        let highlight = egui::TextFormat {
            background: WARN,
            color: Color32::BLACK,
            ..plain.clone()
        };
        for (index, _) in line.to_ascii_lowercase().match_indices(search) {
            job.append(&line[last..index], 0., plain.clone());
            last = index + search.len();
            job.append(&line[index..last], 0., highlight.clone());
        }
    }
    job.append(&line[last..], 0., plain);
    ui.painter().layout_job(job)
}

impl Terminal {
    // Clear only this view. The process buffer remains available for a
    // crash report and the user can immediately bring the history back.
    fn skip(&self, snapshot: &crate::process::Snapshot) -> usize {
        self.since.map_or(0, |start| {
            snapshot
                .lines
                .len()
                .saturating_sub(snapshot.console_sequence.wrapping_sub(start) as usize)
        })
    }
    fn toggle_history(&mut self, snapshot: &crate::process::Snapshot) {
        self.since = self.since.is_none().then_some(snapshot.console_sequence);
        self.layout.heights.clear();
        self.current = None;
        self.notice = None;
        self.follow = true;
    }
    fn visible_log(&self, snap: &crate::process::Snapshot) -> String {
        let mut data = String::new();
        for (i, line) in snap.lines.iter().enumerate().skip(self.skip(snap)) {
            data.push_str(&format!("{} {line}\r\n", clock(snap.line_times.get(i))));
        }
        data
    }
    pub(super) fn changed(&self) -> bool {
        let snap = self.process.snapshot();
        self.layout.next != snap.console_sequence || self.layout.active != snap.state.active()
    }
    pub(super) fn ticking(&self) -> bool {
        self.layout.active
    }
    pub(super) fn draw(&mut self, ctx: &Context) {
        let snap = self.process.snapshot();
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BACK))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let compact = ui.available_width() < 785.;
                let header = row(ui, if compact { 108. } else { 62. });
                surface(ui, header, 0, PANEL, Stroke::NONE);
                rule(
                    ui,
                    header.left(),
                    header.bottom() - 1.,
                    header.width(),
                    BORDER,
                );
                let center = header.top() + 31.;
                glyph(
                    ui,
                    pos2(header.left() + 26., center),
                    Icon::Terminal,
                    22.,
                    CORAL,
                );
                left(
                    ui,
                    pos2(header.left() + 49., center),
                    "Game log",
                    bold(18.),
                    WHITE,
                );
                let search_width = if compact {
                    header.width() - 232.
                } else {
                    (header.width() * 0.23).clamp(182., 360.)
                };
                let search_left = header.right() - search_width - 93.;
                let x = if compact {
                    header.right() - 228.
                } else {
                    search_left - 346.
                };
                let y = center - 18.;
                if pack_button(
                    ui,
                    at(x, y, 114., 36.),
                    if self.since.is_some() {
                        "Show history"
                    } else {
                        "Clear view"
                    },
                    false,
                    self.since.is_some() || !snap.lines.is_empty(),
                ) {
                    self.toggle_history(&snap);
                }
                let skip = self.skip(&snap);
                if pack_button(
                    ui,
                    at(x + 122., y, 92., 36.),
                    "Save log",
                    false,
                    snap.lines.len() > skip,
                ) && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("minecraft-game.log")
                    .add_filter("Log", &["log", "txt"])
                    .save_file()
                {
                    let data = self.visible_log(&snap);
                    self.notice = Some(match crate::storage::write_bytes(&path, data.as_bytes()) {
                        Ok(()) => format!("Log saved to {}", path.display()),
                        Err(e) => e.to_string(),
                    });
                }
                let y = if compact { header.top() + 59. } else { y };
                check(
                    ui,
                    at(search_left - 123., y, 119., 36.),
                    &mut self.follow,
                    "Auto-scroll",
                    true,
                    15.,
                );
                let input = Entry {
                    fill: DARK,
                    border: BORDER,
                    radius: 8,
                    px: 15.,
                    padding: 10.,
                    ..Default::default()
                }
                .text(
                    ui,
                    at(search_left, y, search_width, 36.),
                    &mut self.search,
                    "Find in log",
                );
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
                    input.request_focus();
                }
                if input.changed() {
                    self.current = None;
                    self.notice = None;
                }
                let enter = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let arrow = |ui: &mut Ui, offset: f32, label: &str, icon: Icon| {
                    let r = at(header.right() - offset, y, 34., 36.);
                    let response = hit(ui, r, label, !self.search.is_empty()).on_hover_text(label);
                    surface(ui, r, 8, tint(BUTTON, &response), Stroke::NONE);
                    glyph(
                        ui,
                        r.center(),
                        icon,
                        19.,
                        if self.search.is_empty() { MUTED } else { WHITE },
                    );
                    focus(ui, &response);
                    response.clicked()
                };
                let back = arrow(ui, 81., "Previous match", Icon::ChevronUp);
                let forward = arrow(ui, 43., "Next match", Icon::ChevronDown);
                let find = self.search.to_ascii_lowercase();
                let jump = (back || forward || enter) && !find.is_empty();
                if jump {
                    let indices = snap
                        .lines
                        .iter()
                        .skip(skip)
                        .enumerate()
                        .filter_map(|(i, v)| v.to_ascii_lowercase().contains(&find).then_some(i))
                        .collect::<Vec<_>>();
                    self.current = search_next(
                        &indices,
                        self.current,
                        back || enter && ui.input(|i| i.modifiers.shift),
                    );
                    if self.current.is_some() {
                        self.follow = false;
                        self.notice = None;
                    } else {
                        self.notice = Some("No matches".into());
                    }
                    if enter {
                        input.request_focus();
                    }
                }
                if let Some(message) = &self.notice {
                    let rect = row(ui, 28.);
                    truncate(
                        ui,
                        rect.shrink2(vec2(12., 0.)),
                        message,
                        regular(12.),
                        DULL,
                        Align::Min,
                    );
                }
                ScrollArea::vertical()
                    .id_salt("debug-output")
                    .auto_shrink([false, false])
                    .stick_to_bottom(self.follow)
                    .show(ui, |ui| {
                        section(ui, f32::MAX, 12., |ui| {
                            row(ui, 12.);
                            let width = ui.available_width();
                            self.layout.sync(width, ctx.pixels_per_point(), &snap);
                            if skip == snap.lines.len() && snap.state.active() {
                                let empty = row(ui, 58.);
                                mid(
                                    ui,
                                    empty.center(),
                                    "Waiting for Minecraft output…",
                                    regular(15.),
                                    DIM,
                                );
                            }
                            let heights = &mut self.layout.heights;
                            let mut hidden = 0.;
                            for (i, line) in snap.lines.iter().skip(skip).enumerate() {
                                let target = jump && self.current == Some(i);
                                if let Some(&h) = heights.get(i) {
                                    let y = ui.cursor().min.y + hidden;
                                    let visible = ui.clip_rect();
                                    if !target && (y + h < visible.top() || y > visible.bottom()) {
                                        hidden += h;
                                        continue;
                                    }
                                }
                                if hidden > 0. {
                                    row(ui, hidden);
                                    hidden = 0.;
                                }
                                let stamp = clock(snap.line_times.get(i + skip)) + " ";
                                let galley = text(ui, width, line, &find, &stamp);
                                let height = galley.size().y.max(16.8) + 2.;
                                if heights.len() == i {
                                    heights.push_back(height);
                                }
                                let r = row(ui, height);
                                if ui.is_rect_visible(r) {
                                    ui.painter().galley(r.left_top(), galley, WHITE);
                                }
                                if target {
                                    ui.scroll_to_rect(r, Some(Align::Center));
                                }
                            }
                            if hidden > 0. {
                                row(ui, hidden);
                            }
                            if !snap.state.active() {
                                let r = row(ui, 20.);
                                left(
                                    ui,
                                    r.left_center(),
                                    format!(
                                        "Minecraft exited ({}).",
                                        snap.exit.map_or_else(
                                            || "stopped".to_owned(),
                                            |e| e.to_string()
                                        )
                                    ),
                                    egui::FontId::monospace(14.),
                                    DULL,
                                );
                            }
                            row(ui, 10.);
                        });
                    });
            });
    }
}

#[test]
fn console_search_wraps_and_handles_a_cleared_buffer() {
    assert_eq!(search_next(&[0, 5, 7], None, false), Some(0));
    assert_eq!(search_next(&[0, 5, 7], Some(0), true), Some(7));
    assert_eq!(search_next(&[0, 5, 7], Some(7), false), Some(0));
    assert_eq!(search_next(&[], Some(1), true), None);
}

#[test]
fn measurements_follow_scrollback_and_reset_on_resize_or_clear() {
    let mut layout = Layout::default();
    let p = Process::fixture_client(&["one", "two", "three"]);
    let mut snap = p.snapshot();
    layout.sync(650., 1., &snap);
    layout.heights.extend([16., 32., 48.]);
    snap.console_sequence += 1;
    layout.sync(650., 1., &snap);
    assert_eq!(layout.heights, [32., 48.]);
    layout.sync(690., 1., &snap);
    assert!(layout.heights.is_empty());
    layout.heights.extend([10., 20., 30.]);
    p.clear();
    layout.sync(690., 1., &p.snapshot());
    assert!(layout.heights.is_empty());
}

#[test]
fn clearing_the_game_log_is_reversible_and_only_exports_visible_lines() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut app = Desktop::open(tmp.path(), &Context::default())?;
    let p = Process::fixture_client(&["First line", "https://localhost/#secret=do-not-export"]);
    app.open_terminal("game".into(), "1.21.1".into(), p.clone());
    let t = app.terminals.get_mut("game").unwrap();
    let mut snap = p.snapshot();
    let original = t.visible_log(&snap);
    assert!(original.contains("First line") && !original.contains("do-not-export"));
    t.toggle_history(&snap);
    assert!(t.visible_log(&snap).is_empty());
    assert_eq!(p.snapshot().lines.len(), 2);
    std::sync::Arc::make_mut(&mut snap.lines).push_back("New event".into());
    snap.console_sequence += 1;
    let latest = t.visible_log(&snap);
    assert!(latest.contains("New event") && !latest.contains("First line"));
    t.toggle_history(&snap);
    assert!(t.visible_log(&snap).starts_with(&original));
    Ok(())
}
