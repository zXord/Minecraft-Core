use super::*;

fn fit(ui: &Ui, r: Rect, text: &str, font: egui::FontId, ink: Color32) {
    let needs_tip = r.width() < width(ui, text, font.clone());
    truncate(ui, r, text, font, ink, Align::Min);
    if needs_tip {
        ui.interact(
            r,
            ui.id()
                .with(("data-label", r.left().to_bits(), r.top().to_bits())),
            egui::Sense::hover(),
        )
        .on_hover_text(text);
    }
}
fn text_block(ui: &mut Ui, text: &str, ink: Color32) {
    let h = lines_height(ui, ui.available_width(), text, regular(15.), 22.);
    let rect = row(ui, h);
    paragraph(ui, rect, text, regular(15.), ink, 22., false);
    row(ui, 9.);
}
fn heading(ui: &mut Ui, r: Rect, icon: Icon, title: &str) -> bool {
    surface(ui, r, 17, PANEL, Stroke::new(1_f32, BORDER));
    glyph(ui, r.left_top() + vec2(36., 38.), icon, 24., CORAL);
    fit(
        ui,
        at(r.left() + 60., r.top() + 15., r.width() - 126., 45.),
        title,
        bold(23.),
        WHITE,
    );
    close_button(ui, at(r.right() - 55., r.top() + 18., 36., 36.), true)
}

pub(super) fn choose(ctx: &Context, item: &Instance, problem: Option<&str>) -> Option<Event> {
    let server = item.kind == Kind::Server;
    let size = vec2(557., if problem.is_some() { 316. } else { 272. });
    let (closed, action) = overlay(ctx, "choose-data", size, 154, |ui, r| {
        if heading(ui, r, Icon::FolderOpen, "Import game data") {
            return Some(Event::Close);
        }
        let inner = r.shrink(25.);
        let body = at(
            inner.left(),
            r.top() + 75.,
            inner.width(),
            r.height() - 155.,
        );
        scroll_box(ui, body, "folder-choice", |ui| {
            if let Some(message) = problem {
                text_block(ui, message, WARN);
            } else {
                let explanation = if server {
                    "Choose your previous server folder to bring over the world, player progress and custom settings."
                } else {
                    "Choose your old game folder or launcher instance to bring over saves, settings, maps and more."
                };
                text_block(ui, explanation, WHITE);
            }
            let name = row(ui, 24.);
            fit(
                ui,
                name,
                &format!("Import into {}", item.name),
                medium(15.),
                LIGHT,
            );
            text_block(
                ui,
                "You’ll review the files first. The original folder stays untouched.",
                DIM,
            );
        });
        let y = inner.bottom() - 43.;
        if ActionStyle::Quiet.button(
            ui,
            at(inner.left(), y, 110., 43.),
            None,
            "Cancel",
            true,
            16.,
        ) {
            return Some(Event::Close);
        }
        if ActionStyle::Primary.button(
            ui,
            at(inner.right() - 204., y, 204., 43.),
            Some(Icon::FolderOpen),
            "Choose folder",
            true,
            16.,
        ) {
            return Some(Event::Choose);
        }
        None
    });
    if closed { Some(Event::Close) } else { action }
}

fn file_count(n: usize) -> String {
    format!("{} file{}", number(n as u64), if n == 1 { "" } else { "s" })
}
fn summary(t: Totals) -> String {
    if t.files == 0 && t.originals > 0 {
        return "Replace world".into();
    }
    format!("{}  ·  {}", file_count(t.files), human_bytes(t.bytes))
}
fn explanation(kind: Group) -> &'static str {
    match kind {
        Group::ReplaceWorlds => {
            "Core will save a complete copy under backups before replacing each selected world, including its players and dimensions. Worlds are never merged."
        }
        Group::Replacements => {
            "Choose which installed files to replace. Originals will be saved under backups in this profile."
        }
        Group::Mods => {
            "Only add mods you trust. Core keeps mods already installed, even when their filenames differ."
        }
        Group::Scripts => {
            "These files can run code when the game starts. Choose only scripts you trust."
        }
        Group::Skipped => {
            "These files will stay out of the import. Core keeps the versions and files already in this profile."
        }
        Group::Worlds => "Each save includes player progress. A server’s dimensions stay together.",
        _ => "Select the files to bring over. The original folder stays untouched.",
    }
}

pub(super) fn risk(plan: &Review) -> Option<&'static str> {
    let active = |g: &Section| g.checked > 0;
    let code = plan.groups.iter().any(|g| active(g) && g.kind.code());
    let world = plan
        .groups
        .iter()
        .any(|g| active(g) && g.kind == Group::ReplaceWorlds);
    let replacing = plan.groups.iter().any(|g| active(g) && g.kind.replaces());
    if world && code {
        Some("I trust this code and want to replace the selected worlds and files.")
    } else if world {
        Some("Replace the selected worlds and save the originals under backups.")
    } else if code && replacing {
        Some("I trust this code and want to replace the selected files.")
    } else if code {
        Some("I trust the selected mods and scripts to run on this computer.")
    } else if replacing {
        Some("Replace the selected files and save the originals under backups.")
    } else if plan.version_note.is_some()
        && plan
            .groups
            .iter()
            .any(|g| active(g) && matches!(g.kind, Group::Worlds | Group::Config))
    {
        Some("I checked that these files are for this setup.")
    } else {
        None
    }
}

fn sections(ui: &mut Ui, plan: &mut Review, detail: &mut Option<usize>, confirmed: &mut bool) {
    for (index, section) in plan.groups.iter_mut().enumerate() {
        let r = row(ui, 53.);
        let kind = section.kind;
        let count = section.rows.len();
        let all = section.checked == count;
        let some = section.checked > 0;
        let protected = kind == Group::Skipped;
        let active = if some { BUTTON } else { DARK };
        surface(ui, r, 10, active, Stroke::NONE);
        let color = if kind.replaces() { WARN } else { WHITE };
        let x = r.left() + 14.;
        let world = matches!(kind, Group::Worlds | Group::ReplaceWorlds);
        let single_world = world && count == 1;
        let label = at(
            x + 32.,
            r.top() + 4.,
            r.width() - 308.,
            if single_world { 23. } else { 45. },
        );
        if protected {
            glyph(
                ui,
                r.left_center() + vec2(23., 0.),
                Icon::LockKeyhole,
                17.,
                DIM,
            );
        } else {
            let hitbox = at(x - 3., r.top(), r.width() - 130., r.height());
            let btn = hit(ui, hitbox, kind.name(), true);
            let mut selected = all;
            btn.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, selected, kind.name())
            });
            let square = at(x, r.center().y - 9., 18., 18.);
            check_mark(ui, square, selected, true, btn.hovered());
            if some && !all {
                rule(ui, x + 4., r.center().y, 10., WHITE);
            }
            if btn.clicked() {
                selected = !selected;
                section.select_all(selected);
                *confirmed = false;
            }
            focus(ui, &btn);
        }
        fit(ui, label, kind.name(), medium(16.), color);
        if single_world {
            let only = &section.rows[0];
            let name = if only.detail.starts_with("Loads as ") {
                format!(
                    "{}  →  {}",
                    only.name,
                    only.detail.trim_start_matches("Loads as ")
                )
            } else {
                only.name.clone()
            };
            path_label(
                ui,
                at(label.left(), r.top() + 26., label.width(), 21.),
                &name,
                14.,
                DIM,
            );
        }
        let total = if protected {
            number(count as u64)
        } else if some && !all {
            format!(
                "{} of {}",
                number(section.checked as u64),
                number(count as u64)
            )
        } else if world {
            let size = human_bytes(section.totals.bytes);
            if single_world {
                size
            } else {
                format!("{} worlds  ·  {size}", number(count as u64))
            }
        } else if section.totals.files == 0 {
            number(count as u64)
        } else {
            summary(section.totals)
        };
        end(
            ui,
            r.right_center() - vec2(113., 0.),
            total,
            regular(14.),
            DIM,
        );
        if ActionStyle::Quiet.button(
            ui,
            at(r.right() - 102., r.top() + 6., 94., 41.),
            Some(Icon::ChevronRight),
            "View",
            true,
            15.,
        ) {
            *detail = Some(index);
        }
        row(ui, 7.);
    }
}

fn details(ui: &mut Ui, body: Rect, section: &mut Section, confirmed: &mut bool) {
    let protected = section.kind == Group::Skipped;
    let compact = !protected
        && !matches!(
            section.kind,
            Group::Mods | Group::Worlds | Group::ReplaceWorlds
        );
    let stride = if compact { 46. } else { 61. };
    let h = lines_height(
        ui,
        body.width(),
        explanation(section.kind),
        regular(15.),
        22.,
    );
    paragraph(
        ui,
        at(body.left(), body.top(), body.width(), h),
        explanation(section.kind),
        regular(15.),
        DIM,
        22.,
        false,
    );
    let mut top = body.top() + h + 7.;
    if !protected {
        let count = section.rows.len();
        let status = at(body.left(), top, body.width() - 164., 36.);
        fit(
            ui,
            status,
            &format!(
                "{} of {} selected",
                number(section.checked as u64),
                number(count as u64)
            ),
            medium(15.),
            WHITE,
        );
        let all = section.checked == count;
        if ActionStyle::Quiet.button(
            ui,
            at(body.right() - 135., top, 135., 36.),
            None,
            if all { "Clear selection" } else { "Select all" },
            true,
            14.,
        ) {
            section.select_all(!all);
            *confirmed = false;
        }
        top += 43.;
    }
    let scroll = at(
        body.left(),
        top,
        body.width(),
        (body.bottom() - top).max(1.),
    );
    child(ui, scroll, ("import-files", section.kind as u8), |ui| {
        ui.set_max_height(scroll.height());
        ui.spacing_mut().item_spacing.y = 0.;
        let mut bar = egui::style::ScrollStyle::solid();
        bar.bar_width = 8.;
        bar.bar_inner_margin = 4.;
        ui.spacing_mut().scroll = bar;
        ui.visuals_mut().widgets.inactive.bg_fill = BORDER;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(scroll.height())
            .show_rows(ui, stride, section.rows.len(), |ui, range| {
                for i in range {
                    let file = &section.rows[i];
                    let rect = row(ui, stride - 6.).shrink2(vec2(4., 0.));
                    row(ui, 6.);
                    let color = if file.selected { BUTTON } else { DARK };
                    surface(ui, rect, 9, color, Stroke::NONE);
                    let x = rect.left() + if protected { 14. } else { 45. };
                    let w = rect.right() - x - 16.;
                    let txt = at(
                        x,
                        rect.top() + if compact { 7. } else { 3. },
                        w - if protected { 0. } else { 104. },
                        25.,
                    );
                    path_label(ui, txt, &file.name, 15., WHITE);
                    if !protected {
                        end(
                            ui,
                            rect.right_top() + vec2(-14., if compact { 20. } else { 16. }),
                            human_bytes(file.totals.bytes),
                            regular(14.),
                            DIM,
                        );
                    }
                    let subtitle = if file.detail.is_empty() {
                        if file.totals.originals > 0 {
                            "Replace existing file"
                        } else {
                            "Add to profile"
                        }
                    } else {
                        &file.detail
                    };
                    if !compact {
                        truncate(
                            ui,
                            at(x, rect.top() + 27., w, 23.),
                            subtitle,
                            regular(14.),
                            DIM,
                            Align::Min,
                        );
                    }
                    let btn = hit_id(ui, ui.id().with(i), rect, &file.name, !protected)
                        .on_hover_text(format!("{}\n{subtitle}", file.name));
                    if !protected {
                        check_mark(
                            ui,
                            at(rect.left() + 13., rect.center().y - 9., 18., 18.),
                            file.selected,
                            true,
                            btn.hovered(),
                        );
                        focus(ui, &btn);
                        if btn.clicked() {
                            section.toggle(i);
                            *confirmed = false;
                        }
                    }
                }
            });
    });
}

pub(super) fn review(
    ctx: &Context,
    item: &Instance,
    plan: &mut Review,
    detail: &mut Option<usize>,
    confirmed: &mut bool,
) -> Option<Event> {
    let preferred = if let Some(i) = *detail {
        let group = &plan.groups[i];
        let stride = if matches!(
            group.kind,
            Group::Mods | Group::Worlds | Group::ReplaceWorlds | Group::Skipped
        ) {
            61.
        } else {
            46.
        };
        264. + stride * group.rows.len() as f32
    } else {
        let note = if plan.version_note.is_some() { 54. } else { 0. };
        315. + 60. * plan.groups.len() as f32 + note
    };
    let height = (ctx.content_rect().height() - 36.).min(preferred.clamp(358., 678.));
    let size = vec2(674., height);
    let (closed, action) = overlay(ctx, "folder-review", size, 161, |ui, r| {
        let title = detail.map_or("Review import", |i| plan.groups[i].kind.name());
        if heading(ui, r, Icon::FolderOpen, title) {
            return detail.take().is_none().then_some(Event::Close);
        }
        let a = r.shrink(24.);
        let x = a.left();
        let w = a.width();
        let buttons = a.bottom() - 44.;
        let totals = plan.totals();
        if let Some(index) = *detail {
            let body = at(x, r.top() + 75., w, buttons - r.top() - 89.);
            details(ui, body, &mut plan.groups[index], confirmed);
            if ActionStyle::Primary.button(
                ui,
                at(a.right() - 144., buttons, 144., 44.),
                None,
                "Done",
                true,
                16.,
            ) {
                *detail = None;
            }
            return None;
        }
        let location = at(x, r.top() + 65., w - 117., 34.);
        let path = plan.source().display().to_string();
        path_label(ui, location, &path, 14., DIM);
        ui.interact(
            location,
            ui.id().with("import-folder"),
            egui::Sense::hover(),
        )
        .on_hover_text(&path);
        if ActionStyle::Quiet.button(
            ui,
            at(a.right() - 109., location.top(), 109., 34.),
            None,
            "Change",
            true,
            15.,
        ) {
            return Some(Event::Choose);
        }
        let top = location.bottom() + 10.;
        let list = at(x, top, w, buttons - top - 63.);
        scroll_box(ui, list, "import-sections", |ui| {
            let into = row(ui, 30.);
            let mut label = format!("Into {}", item.name);
            if plan.matching == 1 {
                label.push_str("   ·   1 file already matches");
            } else if plan.matching > 1 {
                label.push_str(&format!(
                    "   ·   {} files already match",
                    number(plan.matching as u64)
                ));
            }
            fit(ui, into, &label, medium(15.), LIGHT);
            if let Some(note) = &plan.version_note {
                text_block(ui, note, WARN);
            }
            if plan.groups.is_empty() {
                text_block(
                    ui,
                    "Everything already matches. No files need copying.",
                    WHITE,
                );
            }
            sections(ui, plan, detail, confirmed);
            let kept = if item.kind == Kind::Server {
                "Core keeps the server installation, network settings and permissions."
            } else {
                "Core keeps your sign-in, connection and game installation."
            };
            text_block(ui, kept, DIM);
        });
        let totals_after = plan.totals();
        let selected = totals_after.files > 0 || totals_after.originals > 0;
        let room = totals_after.fits(plan.free);
        let risk = risk(plan);
        let hint = at(x, buttons - 54., w, 44.);
        if !room {
            fit(
                ui,
                hint,
                "There isn’t enough space. Select fewer files or free up space.",
                regular(15.),
                ERROR,
            );
        } else if let Some(caution) = risk {
            check(ui, hint, confirmed, caution, true, 15.);
        } else {
            let status = if selected {
                "The previous folder stays untouched."
            } else if plan.groups.is_empty() {
                "No changes selected."
            } else {
                "Choose what to bring over."
            };
            fit(ui, hint, status, regular(15.), DIM);
        }
        if ActionStyle::Quiet.button(
            ui,
            at(x, buttons, 100., 44.),
            None,
            if selected { "Cancel" } else { "Close" },
            true,
            16.,
        ) {
            return Some(Event::Close);
        }
        let amount = if totals_after.originals > 0 {
            format!(
                "{} to copy  ·  {} backup",
                human_bytes(totals_after.bytes),
                human_bytes(totals_after.saved)
            )
        } else {
            summary(totals_after)
        };
        if selected {
            end(
                ui,
                egui::pos2(a.right() - 203., buttons + 22.),
                amount,
                medium(15.),
                WHITE,
            );
        }
        if ActionStyle::Primary.button(
            ui,
            at(a.right() - 184., buttons, 184., 44.),
            Some(Icon::Download),
            "Import data",
            selected && totals_after == totals && room && (risk.is_none() || *confirmed),
            16.,
        ) {
            return Some(Event::Accept);
        }
        None
    });
    if closed {
        if detail.take().is_some() {
            None
        } else {
            Some(Event::Close)
        }
    } else {
        action
    }
}

pub(super) fn complete(ctx: &Context, item: &Instance, receipt: &Receipt) -> Option<Event> {
    let recovery = receipt.recovery.is_some();
    let (closed, action) = overlay(
        ctx,
        "import-complete",
        vec2(555., if recovery { 287. } else { 232. }),
        154,
        |ui, r| {
            if heading(ui, r, Icon::CircleCheck, "Import complete") {
                return Some(Event::Close);
            }
            let a = r.shrink(24.);
            let y = a.bottom() - 43.;
            scroll_box(
                ui,
                at(a.left(), r.top() + 72., a.width(), y - r.top() - 80.),
                "import-done",
                |ui| {
                    let message = if receipt.totals.files == 0 {
                        format!("Replaced the selected worlds in {}.", item.name)
                    } else {
                        format!(
                            "Imported {} into {}.",
                            file_count(receipt.totals.files),
                            item.name
                        )
                    };
                    text_block(ui, &message, WHITE);
                    let note = if recovery {
                        "The original folder is untouched. Replaced files are saved under backups in this profile."
                    } else {
                        "The previous folder is unchanged."
                    };
                    text_block(ui, note, DIM);
                },
            );
            if let Some(path) = &receipt.recovery
                && ActionStyle::Secondary.button(
                    ui,
                    at(a.left(), y, 244., 43.),
                    Some(Icon::FolderOpen),
                    "Show previous files",
                    true,
                    15.,
                )
            {
                return Some(Event::Open(path.clone()));
            }
            if ActionStyle::Primary.button(
                ui,
                at(a.right() - 127., y, 127., 43.),
                None,
                "Done",
                true,
                16.,
            ) {
                return Some(Event::Close);
            }
            None
        },
    );
    if closed { Some(Event::Close) } else { action }
}
