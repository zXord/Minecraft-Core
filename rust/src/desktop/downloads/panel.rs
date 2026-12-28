use super::*;

fn percentage(bytes: u64, size: u64) -> String {
    if bytes == 0 || size == 0 {
        return "0%".into();
    }
    if bytes >= size {
        return "100%".into();
    }
    let scaled = u128::from(bytes) * 100;
    let total = u128::from(size);
    if scaled < total {
        return "<1%".into();
    }
    format!("{}%", ((scaled + total / 2) / total).min(99))
}

fn height(file: &Entry) -> f32 {
    match file.stage {
        Stage::Downloading | Stage::Verifying => {
            if file.speed > 0 {
                128.
            } else {
                110.
            }
        }
        Stage::Failed => 108.,
        _ => 77.,
    }
}
fn tool(ui: &mut Ui, p: egui::Pos2, mark: Icon, label: &str, enabled: bool) -> bool {
    let b = hit_id(
        ui,
        ui.id().with(label),
        Rect::from_center_size(p, vec2(30., 30.)),
        label,
        enabled,
    )
    .on_hover_text(label);
    if b.hovered() {
        surface(ui, b.rect, 7, BUTTON, Stroke::NONE);
    }
    glyph(ui, p, mark, 18., if enabled { DIM } else { DULL });
    focus(ui, &b);
    b.clicked() && enabled
}

pub(super) fn strip(
    ui: &mut Ui,
    bounds: Rect,
    summary: Summary,
    d: &mut Drawer,
    job: Option<&Job>,
    retry: bool,
) -> Option<Action> {
    let w = (bounds.width() - 50.).min(800.);
    let r = at(bounds.center().x - w * 0.5, bounds.bottom() - 55., w, 48.);
    if ui.rect_contains_pointer(r) && d.finished.is_some() {
        d.finished = Some(Instant::now());
    }
    surface(ui, r, 13, DARK, Stroke::new(1_f32, BORDER));
    let y = r.center().y;
    let Summary {
        failure,
        common,
        remaining,
        done,
        reused,
    } = summary;
    let label = if failure.is_some() {
        "Download failed".into()
    } else if d.active && remaining == 0 {
        "Saving files…".into()
    } else if d.active {
        format!("{} left", number(remaining as u64))
    } else if done == 0 {
        "Cancelled".into()
    } else {
        let unit = if done == 1 { "file" } else { "files" };
        let label = if reused { "ready" } else { "downloaded" };
        format!("{} {unit} {label}", number(done as u64))
    };
    let mut end = r.right() - 8.;
    if !d.active {
        end -= 34.;
        if tool(ui, pos2(end + 17., y), Icon::X, "Dismiss downloads", true) {
            return Some(Action::Close);
        }
    }
    if failure.is_some() {
        end -= 104.;
        if ActionStyle::Secondary.button(
            ui,
            at(end, y - 17., 98., 34.),
            Some(Icon::RefreshCw),
            "Retry",
            retry,
            14.,
        ) {
            return Some(Action::Retry);
        }
        end -= 94.;
        if ActionStyle::Secondary.button(ui, at(end, y - 17., 88., 34.), None, "Details", true, 14.)
        {
            return Some(Action::Details);
        }
    }
    let toggle = at(
        r.left() + 6.,
        r.top() + 5.,
        end - r.left() - 14.,
        r.height() - 10.,
    );
    let b = hit_id(
        ui,
        egui::Id::new("downloads-expand"),
        toggle,
        "Downloads",
        true,
    )
    .on_hover_text("Show download list");
    if b.hovered() {
        surface(ui, toggle, 9, BUTTON, Stroke::NONE);
    }
    glyph(ui, pos2(toggle.left() + 19., y), Icon::Download, 19., LIGHT);
    let heading = left(
        ui,
        pos2(toggle.left() + 39., y),
        "Downloads",
        medium(16.),
        WHITE,
    );
    let label = left(
        ui,
        pos2(heading.right() + 18., y),
        label,
        medium(15.),
        if failure.is_some() {
            ERROR
        } else if d.active {
            DIM
        } else {
            GOOD
        },
    );
    let transfer = job
        .filter(|_| d.active)
        .map(transfer_origin)
        .unwrap_or_default();
    let detail = if let Some(file) = failure {
        source(file)
    } else if !transfer.is_empty() {
        transfer.as_str()
    } else {
        common.map(source).unwrap_or_default()
    };
    if !detail.is_empty() && label.right() + width(ui, detail, regular(14.)) + 52. < toggle.right()
    {
        left(ui, pos2(label.right() + 15., y), detail, regular(14.), DIM);
    }
    glyph(ui, pos2(toggle.right() - 18., y), Icon::ChevronUp, 18., DIM);
    focus(ui, &b);
    b.clicked().then_some(Action::Collapse)
}

pub(super) fn draw(
    ctx: &Context,
    d: &Drawer,
    files: &[Entry],
    cancel: bool,
    retry: bool,
    job: Option<&Job>,
) -> Option<Action> {
    let mut counts = [0usize; 4];
    let mut total = 20.;
    for file in files {
        total += height(file) + 8.;
        match file.stage {
            Stage::Queued => counts[0] += 1,
            Stage::Downloading | Stage::Verifying => counts[1] += 1,
            Stage::Completed => counts[2] += 1,
            Stage::Failed => counts[3] += 1,
            _ => {}
        }
    }
    let [waiting, active, done, failed] = counts;
    let top = 56.;
    let scale = scene::screen_scale(ctx);
    let body = total.min((ctx.content_rect().height() - 226. * scale - top).clamp(145., 367.));
    let size = vec2(380., top + body);
    let mut event = None;
    egui::Area::new("download-panel".into())
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-20., -104. * scale))
        .movable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            let r = Rect::from_min_size(ui.min_rect().min, size);
            surface(ui, r, 8, PANEL, Stroke::new(1_f32, EDGE));
            let head = at(r.left() + 1., r.top() + 1., r.width() - 2., top - 2.);
            surface(ui, head, 7, DARK, Stroke::NONE);
            let y = head.center().y;
            let mut right = head.right() - 12.;
            if d.active {
                right -= 100.;
                if ActionStyle::Stop.button(
                    ui,
                    at(right, y - 17., 100., 34.),
                    Some(Icon::CircleStop),
                    if files.len() > 1 {
                        "Cancel all"
                    } else {
                        "Cancel"
                    },
                    cancel,
                    14.,
                ) {
                    event = Some(Action::Cancel);
                }
            } else {
                right -= 34.;
                if tool(ui, pos2(right + 17., y), Icon::X, "Dismiss downloads", true) {
                    event = Some(Action::Close);
                }
            }
            let toggle = at(
                head.left(),
                head.top(),
                right - head.left() - 15.,
                head.height(),
            );
            let b = hit_id(
                ui,
                egui::Id::new("downloads-toggle"),
                toggle,
                "Downloads",
                true,
            );
            focus(ui, &b);
            if b.clicked() {
                event = Some(Action::Collapse);
            }
            glyph(
                ui,
                head.left_center() + vec2(25., 0.),
                Icon::Download,
                20.,
                DIM,
            );
            let title = left(
                ui,
                head.left_center() + vec2(45., 0.),
                "Downloads",
                medium(17.),
                WHITE,
            );
            let speed = job
                .filter(|_| d.active)
                .map_or(0, |job| job.traffic().bytes_per_second);
            let count = if failed > 0 {
                format!("{failed} failed")
            } else if speed > 0 {
                format!("{}/s", human_bytes(speed))
            } else if active + waiting > 0 {
                format!("{} left", number((active + waiting) as u64))
            } else if d.active {
                "Saving files…".to_owned()
            } else if done == 0 {
                "Cancelled".to_owned()
            } else {
                format!("{} done", number(done as u64))
            };
            if title.right() + width(ui, &count, medium(14.)) + 46. < toggle.right() {
                left(
                    ui,
                    title.right_center() + vec2(14., 0.),
                    count,
                    medium(14.),
                    if failed > 0 { ERROR } else { DIM },
                );
            }
            glyph(
                ui,
                toggle.right_center() - vec2(19., 0.),
                Icon::ChevronDown,
                17.,
                MUTED,
            );
            let inside = at(
                r.left() + 11.,
                head.bottom() + 10.,
                r.width() - 22.,
                body - 20.,
            );
            scroll_box(ui, inside, "download-items", |ui| {
                // Reserve scroll space once. Thousands of pending files do
                // not need individual layout allocations on every redraw.
                let body = row(ui, total - 20.);
                let clip = ui.clip_rect();
                // Keep the worker index as the interaction ID even when
                // the player moves a pending item or another transfer ends.
                let mut order: Vec<_> = (0..files.len()).collect();
                order.sort_by_key(|&i| match files[i].stage {
                    Stage::Failed => (0, 0),
                    Stage::Downloading | Stage::Verifying => (1, 0),
                    Stage::Queued => (2, files[i].position),
                    _ => (3, 0),
                });
                let mut y = body.top();
                for index in order {
                    let file = &files[index];
                    if y >= clip.bottom() {
                        break;
                    }
                    let h = height(file);
                    if y + h > clip.top() {
                        let r = at(body.left(), y, body.width(), h);
                        ui.push_id(("transfer", index), |ui| {
                            if let Some(action) =
                                entry(ui, r, file, index, cancel, retry, d.error.as_deref())
                            {
                                if matches!(action, Action::Prioritize(_)) {
                                    ui.scroll_to_rect(body, Some(Align::Min));
                                }
                                event = Some(action);
                            }
                        });
                    }
                    y += h + 8.;
                }
            });
        });
    event
}

fn entry(
    ui: &mut Ui,
    r: Rect,
    file: &Entry,
    index: usize,
    cancel: bool,
    retry: bool,
    failure: Option<&str>,
) -> Option<Action> {
    let (text, accent) = match file.stage {
        Stage::Queued => (format!("Queued · #{}", number(file.position as u64)), MUTED),
        Stage::Downloading => match file.slow_action() {
            Some(action) => (action.into(), LIGHT),
            None if file.attempt > 1 => (format!("Retrying · attempt {}", file.attempt), WARN),
            None => ("Downloading…".into(), LIGHT),
        },
        Stage::Verifying if file.origin == Origin::Cache => ("Checking local copy".into(), LIGHT),
        Stage::Verifying => ("Verifying…".into(), LIGHT),
        Stage::Staged => ("Verified".into(), DIM),
        Stage::Completed if file.origin == Origin::Cache => ("Ready to use".into(), GOOD),
        Stage::Completed => ("Download completed".into(), GOOD),
        Stage::Failed => ("Download failed".into(), ERROR),
        Stage::Cancelled => ("Cancelled".into(), MUTED),
    };
    surface(ui, r, 9, DARK, Stroke::NONE);
    let x = r.left() + 14.;
    let y = r.top() + 21.;
    let w = r.width() - 28.;
    let active = matches!(
        file.stage,
        Stage::Queued | Stage::Downloading | Stage::Verifying
    );
    let mut right = r.right() - 8.;
    if file.stage == Stage::Queued && file.position > 1 {
        if tool(
            ui,
            pos2(right - 15., y),
            Icon::ArrowUp,
            "Move to top of queue",
            cancel,
        ) {
            return Some(Action::Prioritize(index));
        }
        right -= 32.;
    }
    let title = at(x, y - 13., right - x - 6., 26.);
    truncate(ui, title, &file.name, medium(15.5), WHITE, Align::Min);
    ui.interact(title, ui.id().with("file-name"), egui::Sense::hover())
        .on_hover_text(&*file.name);
    left(ui, pos2(x, y + 27.), text, medium(14.), accent);
    end(
        ui,
        pos2(x + w, y + 27.),
        source(file.origin),
        medium(14.),
        DIM,
    );
    if file.stage == Stage::Failed {
        let details = at(x, y + 43., w * 0.5 - 5., 33.);
        if pack_button(ui, details, "Details", false, true) {
            return Some(Action::Details);
        }
        ui.interact(details, ui.id().with("error-reason"), egui::Sense::hover())
            .on_hover_text(failure.unwrap_or("Download failed"));
        if pack_button(
            ui,
            details.translate(vec2(w * 0.5 + 5., 0.)),
            "Retry",
            true,
            retry,
        ) {
            return Some(Action::Retry);
        }
    } else if active && file.stage != Stage::Queued {
        let percent = file
            .size
            .filter(|size| *size > 0)
            .map(|size| (file.bytes as f32 / size as f32).min(1.));
        let bytes = match file.size {
            Some(size) => format!("{} of {}", human_bytes(file.bytes), human_bytes(size)),
            None => human_bytes(file.bytes),
        };
        left(ui, pos2(x, y + 51.), bytes, regular(13.5), MUTED);
        if let Some(pct) = percent {
            end(
                ui,
                pos2(x + w, y + 51.),
                percentage(file.bytes, file.size.unwrap_or_default()),
                regular(14.),
                WHITE,
            );
            let bar = at(x, r.bottom() - 17., w, 6.);
            surface(ui, bar, 3, BUTTON, Stroke::NONE);
            if pct > 0. {
                surface(
                    ui,
                    at(x, bar.top(), pct * w, bar.height()),
                    3,
                    GOOD,
                    Stroke::NONE,
                );
            }
        }
        if file.speed > 0 {
            let mut speed = format!("{}/s", human_bytes(file.speed));
            if let Some(size) = file.size
                && size > file.bytes
            {
                speed.push_str(&format!(
                    "  ·  {}s remaining",
                    (size - file.bytes).div_ceil(file.speed)
                ));
            }
            left(ui, pos2(x, y + 72.), speed, regular(13.5), DIM);
        }
    }
    None
}
