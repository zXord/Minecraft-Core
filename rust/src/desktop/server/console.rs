//! Keep the 400-line live window and 300-line history pages from ServerConsole.
//! Retain measurements, not copies of the process log or textures.
use super::*;
use crate::process::Snapshot;
use chrono::{DateTime, Local, NaiveDate};
use egui::{FontId, Rect, Stroke, text::LayoutJob};
use std::collections::VecDeque;

const LATEST: usize = 400;
const PAGE: usize = 300;

#[derive(Default)]
pub(super) struct Console {
    expanded: usize,
    heights: VecDeque<f32>,
    width: f32,
    scale: f32,
    next: u64,
    stamp: Option<i64>,
    offset: f32,
}
fn at_time(snap: &Snapshot, index: usize) -> DateTime<Local> {
    snap.line_times
        .get(index)
        .and_then(|&n| DateTime::from_timestamp_millis(n))
        .unwrap_or_default()
        .with_timezone(&Local)
}

fn format_line(raw: &str, stamp: &DateTime<Local>) -> String {
    if let Some((head, tail)) = raw.strip_prefix('[').and_then(|s| s.split_once(']')) {
        // A line already stamped by the launcher should not acquire another
        // date. Vanilla server output normally supplies just the time.
        if head.contains(':') && (head.contains('/') || head.contains('-') || head.contains(',')) {
            return raw.to_owned();
        }
        if (7..=8).contains(&head.len())
            && chrono::NaiveTime::parse_from_str(head, "%H:%M:%S").is_ok()
        {
            return format!("[{} {head}]{tail}", stamp.format("%b %-d, %Y"));
        }
    }
    format!("[{}] {raw}", stamp.format("%b %-d, %Y %H:%M:%S"))
}

pub(super) fn export(snap: &Snapshot) -> String {
    // Snapshot lines have already passed through the process log redactor.
    let mut text = String::new();
    for (i, line) in snap.lines.iter().enumerate() {
        text.push_str(&format_line(line, &at_time(snap, i)));
        text.push_str("\r\n");
    }
    text
}

fn layout(snap: &Snapshot, i: usize, width: f32) -> LayoutJob {
    let text = format_line(&snap.lines[i], &at_time(snap, i));
    let mut job = LayoutJob::simple(text, FontId::monospace(14.4), WHITE, width);
    job.sections[0].format.line_height = Some(20.16);
    job
}

fn action(ui: &mut Ui, rect: Rect, label: &str, primary: bool) -> bool {
    let b = hit(ui, rect, label, true);
    let edge = if primary {
        rgb(0x304965)
    } else {
        rgb(0x465364)
    };
    surface(
        ui,
        rect,
        4,
        if b.hovered() { BUTTON } else { DARK },
        Stroke::new(1_f32, edge),
    );
    mid(
        ui,
        rect.center(),
        label,
        regular(12.48),
        if primary { LIGHT } else { DIM },
    );
    focus(ui, &b);
    b.clicked()
}

impl Console {
    fn sync(&mut self, snap: &Snapshot, width: f32, scale: f32) {
        let count = snap.lines.len();
        let added = snap.console_sequence.wrapping_sub(self.next) as usize;
        let keep = count.saturating_sub(added);
        let same = keep != 0 && self.stamp == snap.line_times.get(keep - 1).copied();
        if !same && self.next != 0 {
            self.expanded = 0;
            self.offset = 0.;
        }
        let keep = if same && width == self.width && scale == self.scale {
            keep
        } else {
            0
        };
        self.heights
            .drain(..self.heights.len().saturating_sub(keep));
        self.heights.resize(count, 0.);
        self.next = snap.console_sequence;
        self.width = width;
        self.scale = scale;
        self.stamp = snap.line_times.back().copied();
    }

    pub(super) fn render(&mut self, ui: &mut Ui, mut frame: Rect, id: String, snap: &Snapshot) {
        let count = snap.lines.len();
        let width = (frame.width() - 16.).max(1.);
        self.sync(snap, width, ui.ctx().pixels_per_point());
        let previous = count.saturating_sub(LATEST + self.expanded);
        let mut jump = false;
        if previous > 0 {
            let label = format!("Load Older Logs ({previous})");
            if action(ui, at(frame.left(), frame.top(), 155., 29.), &label, true) {
                self.expanded += PAGE.min(previous);
            }
            if action(
                ui,
                at(frame.left() + 163., frame.top(), 109., 29.),
                "Jump To Latest",
                false,
            ) {
                self.expanded = 0;
                jump = true;
            }
            frame.min.y += if frame.height() < 120. { 36. } else { 49. };
        }
        let first = count.saturating_sub(LATEST + self.expanded);
        let dates = at_time(snap, first).date_naive() != at_time(snap, count - 1).date_naive();
        let mut day: Option<NaiveDate> = None;
        let mut headers = vec![];
        let mut total = 0.;
        let mut before = 0.;
        for (i, height) in self.heights.iter_mut().enumerate().skip(first) {
            if dates {
                let date = at_time(snap, i).date_naive();
                if day != Some(date) {
                    day = Some(date);
                    headers.push((i, date));
                    total += 40.;
                }
            }
            if *height == 0. {
                *height = ui
                    .painter()
                    .layout_job(layout(snap, i, width))
                    .size()
                    .y
                    .max(20.16)
                    + 2.;
            }
            total += *height;
            if i < previous {
                before = total;
            }
        }
        let start = if jump {
            Some((total - frame.height()).max(0.))
        } else if first < previous {
            Some(self.offset + before)
        } else {
            None
        };
        self.offset = child(ui, frame, "server-console", |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(frame));
            ui.spacing_mut().item_spacing.y = 0.;
            let mut scroll = ScrollArea::vertical()
                .id_salt(("log", id))
                // At the minimum window height the history controls can
                // leave less than egui's default minimum above the input.
                .min_scrolled_height(0.)
                .auto_shrink([false, false])
                .stick_to_bottom(true);
            if let Some(y) = start {
                scroll = scroll.vertical_scroll_offset(y);
            }
            scroll
                .show(ui, |ui| {
                    let body = row(ui, total);
                    let clip = ui.clip_rect();
                    let mut y = body.top();
                    let mut headers = headers.into_iter().peekable();
                    for (i, &h) in self.heights.iter().enumerate().skip(first) {
                        if y > clip.bottom() {
                            break;
                        }
                        if headers.peek().is_some_and(|(n, _)| *n == i) {
                            let (_, date) = headers.next().unwrap();
                            rule(ui, body.left(), y + 8., width, BUTTON);
                            mid(
                                ui,
                                egui::pos2(body.left() + width * 0.5, y + 22.),
                                format!("--- {} ---", date.format("%a %b %d %Y")),
                                bold(14.4),
                                LIGHT,
                            );
                            y += 40.;
                        }
                        if y + h >= clip.top() {
                            // Give each selectable line a stable identity as it moves
                            // through the process's bounded ring of log records.
                            let key = snap.console_sequence.wrapping_sub((count - i) as u64);
                            let r = at(body.left(), y + 1., width, h - 2.);
                            child(ui, r, key, |ui| {
                                ui.add(
                                    egui::Label::new(layout(snap, i, width))
                                        .wrap()
                                        .selectable(true),
                                );
                            });
                        }
                        y += h;
                    }
                })
                .state
                .offset
                .y
        });
    }
}

#[test]
fn server_console_keeps_explicit_times_and_stamps_ordinary_lines() {
    let when = DateTime::from_timestamp(1781301600, 0)
        .unwrap()
        .with_timezone(&Local);
    let day = when.format("%b %-d, %Y");
    assert_eq!(
        format_line("[3:04:05] [Server/INFO]: ready", &when),
        format!("[{day} 3:04:05] [Server/INFO]: ready")
    );
    let raw = "[2026-06-12 04:04:00] message";
    assert_eq!(format_line(raw, &when), raw);
    assert_eq!(
        format_line("no timestamp", &when),
        format!("[{}] no timestamp", when.format("%b %-d, %Y %H:%M:%S"))
    );
}
