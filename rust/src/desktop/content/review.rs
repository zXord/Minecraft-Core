use super::manager::LOCATION_NAMES;
use super::*;

#[cfg(test)]
mod fixtures;
mod guide;
mod placement;
mod table;
pub(super) use guide::{Guide, Project};

impl Content {
    pub(super) fn review_projects(&self, id: &str) -> guide::Projects {
        let mut projects = self
            .proposal
            .as_ref()
            .filter(|review| review.request.release.project == id)
            .map(|review| review.guide.projects.clone())
            .unwrap_or_default();
        if let Some(hit) = self.browse_hit(id) {
            projects.insert(id.to_owned(), Project::from_hit(hit));
        }
        projects
    }
}

fn heading(ui: &mut Ui, label: &str) {
    let rect = row(ui, 31.);
    left(ui, rect.left_center(), label, medium(15.2), WHITE);
}

fn file_info(ui: &mut Ui, title: &str, note: &str, color: Color32) {
    let r = row(ui, 38.);
    surface(ui, r, 4, PANEL, Stroke::NONE);
    truncate(
        ui,
        at(r.left() + 10., r.top(), r.width() - 128., r.height()),
        title,
        regular(14.4),
        WHITE,
        Align::Min,
    );
    ui.interact(
        r,
        ui.next_auto_id().with(("file-info", title)),
        egui::Sense::hover(),
    )
    .on_hover_text(title);
    end(
        ui,
        r.right_center() - vec2(11., 0.),
        note,
        regular(12.8),
        color,
    );
    row(ui, 4.);
}

// Collapse only identical replacements, leaving the transaction and all
// of its per-folder checks intact. Different versions keep separate cards.
fn review_cards(plan: &Proposal) -> Vec<(&mods::Group, bool)> {
    let mut cards: Vec<(&mods::Group, bool)> = vec![];
    let mut seen = BTreeMap::new();
    for group in &plan.groups {
        if let (Some(old), [new]) = (&group.replace, group.files.as_slice())
            && matches!(group.location, Location::Mods | Location::Shared)
        {
            let key = (
                mods::rows::key(old),
                &old.project_id,
                &old.version_id,
                &new.project,
                &new.id,
            );
            if let Some(&i) = seen.get(&key) {
                let (prior, both): &mut (&mods::Group, bool) = &mut cards[i];
                if !*both && prior.location != group.location {
                    *both = true;
                    continue;
                }
            }
            seen.insert(key, cards.len());
        }
        cards.push((group, false));
    }
    cards
}

fn replacement(ui: &mut Ui, old: &Item, next: &Release, location: &str, activate: bool) {
    let r = row(ui, 91.);
    surface(ui, r, 9, BUTTON, Stroke::NONE);
    let mut p = r.min + vec2(14., 0.);
    if old.location.kind() == "mod" && old.mod_icon().is_some() {
        mod_icon(ui, at(p.x, r.center().y - 19., 38., 38.), old);
        p.x += 49.;
    }
    let from = if old.version.is_empty() {
        &old.file
    } else {
        &old.version
    };
    let version = format!("{from} → {}", next.number);
    let names = format!("{} → {}", old.file, next.file);
    let status = match (activate, old.enabled) {
        (true, false) => format!("{location}  ·  Will enable"),
        (false, false) => format!("{location}  ·  Stays disabled"),
        _ => location.into(),
    };
    let side = end(
        ui,
        r.right_top() + vec2(-14., 20.),
        status,
        medium(14.),
        if old.enabled { LIGHT } else { WARN },
    );
    truncate(
        ui,
        at(p.x, p.y + 7., side.left() - p.x - 10., 25.),
        &old.name,
        bold(16.),
        WHITE,
        Align::Min,
    );
    let size = next.artifact.size.map(human_bytes).unwrap_or_default();
    end(
        ui,
        r.right_top() + vec2(-14., 46.),
        size,
        regular(13.),
        MUTED,
    );
    truncate(
        ui,
        at(p.x, p.y + 34., r.right() - p.x - 111., 23.),
        &version,
        medium(15.),
        GOOD,
        Align::Min,
    );
    truncate(
        ui,
        at(p.x, p.y + 60., r.right() - p.x - 14., 21.),
        &names,
        regular(13.),
        DIM,
        Align::Min,
    );
    ui.interact(
        r,
        ui.next_auto_id().with(("replacement", &old.file)),
        egui::Sense::hover(),
    )
    .on_hover_text(format!("{}\n{version}\n{names}", old.name));
    row(ui, 8.);
}

impl InstallReview {
    fn locked(&self, server: bool, active: bool) -> bool {
        active
            && (!server
                || self.request.target.contains(&Location::Mods)
                || self
                    .plan
                    .groups
                    .iter()
                    .chain(self.copies.group.iter())
                    .any(|group| group.location == Location::Mods))
    }

    fn compatible(&self, rt: Option<&Runtime>) -> bool {
        rt.is_none_or(|rt| {
            self.plan
                .groups
                .iter()
                .chain(self.copies.group.iter())
                .flat_map(|g| &g.files)
                .all(|file| file.supports(&rt.minecraft_version, &rt.loader_family))
        })
    }

    // A result-card click authorizes one new compatible file in each named
    // destination. Replacements, extra files and choices still need review.
    pub(super) fn direct(&self, rt: Option<&Runtime>, server: bool, active: bool) -> bool {
        self.request.release.channel == "release"
            && rt.is_some()
            && self.compatible(rt)
            && !self.locked(server,active)
            && self.copies.group.is_none()
            && self.selected.is_none()
            && self.plan.conflicts.is_empty()
            && self.plan.optional.is_empty()
            && !self.plan.groups.is_empty()
            && self.plan.groups.len() == self.request.target.len()
            && self.plan.groups.iter().all(|group| {
                group.replace.is_none()
                    && self.request.target.contains(&group.location)
                    && matches!(group.files.as_slice(), [file] if file.project == self.request.release.project && file.id == self.request.release.id)
            })
    }
}

impl Desktop {
    pub(super) fn installation_finished(&mut self) {
        if self.content.mode == Mode::Browse {
            self.read_inventory(BTreeSet::new(), true);
        } else {
            self.refresh_content();
        }
    }

    pub(super) fn review_mod(&mut self, ctx: &Context, server: bool, enabled: bool) -> Result<()> {
        let review = self
            .content
            .proposal
            .as_ref()
            .context("Missing release review")?;
        let InstallReview {
            request,
            plan,
            guide,
            selected,
            ..
        } = review;
        let enable = server
            && request.release.kind == "mod"
            && selected.as_ref().is_some_and(|row| !row.enabled);
        let multiple = plan.groups.iter().any(|group| {
            group
                .files
                .first()
                .is_some_and(|r| r.project != request.release.project)
        });
        let replacing = plan.groups.iter().any(|group| group.replace.is_some());
        let dependencies = guide.required > 0;
        let compatible = review.compatible(self.content.data.rt.as_ref());
        let mismatched = guide.warning.is_some();
        let locked = review.locked(server, self.hub.active(&self.id()));
        let can_change = selected.is_none()
            && !multiple
            && server
            && request.release.kind == "mod"
            && self.content.locations.is_empty();
        let supported = self.content.browse_targets(&request.release.project);
        let cards = if guide.rows.is_empty() {
            review_cards(plan)
        } else {
            vec![]
        };
        let file_height = if guide.rows.is_empty() {
            cards
                .iter()
                .map(|(g, _)| {
                    if g.replace.is_some() {
                        99.
                    } else {
                        31. + g.files.len() as f32 * 42.
                    }
                })
                .sum::<f32>()
        } else {
            29. + guide
                .rows
                .iter()
                .map(|r| {
                    if r.inline_change() {
                        64.
                    } else {
                        58. + r.changes.len() as f32 * 26.
                    }
                })
                .sum::<f32>()
        };
        let extra_count = plan.optional.len();
        let extras_visible = extra_count == 1 || self.content.extra_open;
        let mut next = None;
        let mut destination = None;
        let mut change = None;
        let problem_height = if guide.problem.is_some() { 28. } else { 0. };
        let body = 187.
            + problem_height
            + if can_change { 54. } else { 0. }
            + file_height
            + if !compatible || mismatched { 58. } else { 0. }
            + if locked { 48. } else { 0. }
            + if extra_count == 0 {
                0.
            } else if extras_visible {
                40. + 32. * extra_count as f32
            } else {
                40.
            }
            + if plan.conflicts.is_empty() { 0. } else { 100. };
        let h = (ctx.content_rect().height() * 0.90).min(body.clamp(298., 610.));
        let (dismiss, (back, apply)) =
            overlay(ctx, "dependency-review", vec2(601., h), 178, |ui, r| {
                surface(ui, r, 17, PANEL, Stroke::new(1_f32, LINE));
                let bounds = r.shrink(23.);
                if dependencies {
                    guide.title(ui, bounds, multiple);
                } else {
                    let heading_text = if multiple {
                        "Review updates"
                    } else if replacing {
                        "Review update"
                    } else {
                        &request.release.name
                    };
                    truncate(
                        ui,
                        at(bounds.left(), bounds.top(), bounds.width(), 29.),
                        heading_text,
                        bold(22.),
                        WHITE,
                        Align::Min,
                    );
                    left(
                        ui,
                        bounds.left_top() + vec2(0., 47.),
                        "Modrinth",
                        regular(15.),
                        DIM,
                    );
                }
                if let Some(problem) = &guide.problem {
                    let r = at(
                        bounds.left(),
                        bounds.top() + 60.,
                        bounds.width(),
                        problem_height,
                    );
                    truncate(ui, r, problem, regular(14.), WARN, Align::Min);
                    ui.interact(r, ui.id().with("location-problem"), egui::Sense::hover())
                        .on_hover_text(problem);
                }
                let scroll = at(
                    bounds.left(),
                    bounds.top() + 65. + problem_height,
                    bounds.width(),
                    bounds.height() - 120. - problem_height,
                );
                scroll_box(ui, scroll, "dependency-list", |ui| {
                    if can_change {
                        let target = row(ui, 46.);
                        let active = match request.target.as_slice() {
                            [Location::Shared] => 1,
                            [Location::Mods, Location::Shared] => 2,
                            [Location::Unassigned] => 3,
                            _ => 0,
                        };
                        destination = guide.location(ui, target, active, supported, enabled);
                    }
                    if !compatible || mismatched {
                        let r = row(ui, 54.);
                        let warning = match (compatible, guide.warning.as_deref()) {
                            (false, Some(_)) => {
                                "Check the game version, loader and highlighted install locations."
                            }
                            (true, Some(message)) => message,
                            _ => "This release lists a different Minecraft version or loader.",
                        };
                        let note = at(r.left(), r.top(), r.width(), 23.);
                        truncate(ui, note, warning, regular(13.6), WARN, Align::Min);
                        ui.interact(note, ui.id().with("review-warning"), egui::Sense::hover())
                            .on_hover_text(warning);
                        check(
                            ui,
                            at(r.left(), r.top() + 23., 230., 28.),
                            &mut self.content.allow_incompatible,
                            "Install anyway",
                            enabled,
                            14.,
                        );
                    }
                    let bg = ui.painter().add(egui::Shape::Noop);
                    let start = ui.cursor().min;
                    let width = ui.available_width();
                    section(ui, f32::MAX, 10., |ui| {
                        row(ui, 10.);
                        if guide.rows.is_empty() {
                            for &(group, both) in &cards {
                                if let (Some(old), [file]) =
                                    (&group.replace, group.files.as_slice())
                                {
                                    let activate = enable
                                        || plan
                                            .dependency_replacement(group.location, &file.project)
                                            .is_some_and(|old| !old.enabled);
                                    let location = if both {
                                        LOCATION_NAMES[2]
                                    } else {
                                        folder_name(old.location, server)
                                    };
                                    replacement(ui, old, file, location, activate);
                                    continue;
                                }
                                heading(ui, folder_name(group.location, server));
                                for file in &group.files {
                                    let size =
                                        file.artifact.size.map(human_bytes).unwrap_or_default();
                                    file_info(ui, &file.file, &size, STEEL);
                                }
                            }
                        } else {
                            change = guide.table(ui, can_change, enabled, &self.content.data.items);
                        }
                        if !plan.conflicts.is_empty() {
                            heading(ui, "Version conflicts");
                            for text in &plan.conflicts {
                                let h =
                                    lines_height(ui, ui.available_width(), text, regular(14.), 20.);
                                let msg = row(ui, h + 5.);
                                paragraph(ui, msg, text, regular(14.), ERROR, 20., false);
                            }
                        }
                        if extra_count > 1 {
                            let header = row(ui, 36.);
                            let label = format!("Optional add-ons ({extra_count})");
                            let button = hit_id(
                                ui,
                                ui.id().with("optional-add-ons"),
                                header,
                                &label,
                                enabled,
                            );
                            let p = header.left_center();
                            glyph(
                                ui,
                                p + vec2(9., 0.),
                                if extras_visible {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                17.,
                                LIGHT,
                            );
                            left(
                                ui,
                                p + vec2(25., 0.),
                                label,
                                medium(15.),
                                if button.hovered() { LIGHT } else { WHITE },
                            );
                            let selected = if request.optional.is_empty() {
                                "None selected".into()
                            } else {
                                format!("{} selected", request.optional.len())
                            };
                            end(
                                ui,
                                header.right_center() - vec2(9., 0.),
                                selected,
                                regular(13.),
                                MUTED,
                            );
                            focus(ui, &button);
                            if enabled && button.clicked() {
                                self.content.extra_open = !self.content.extra_open;
                            }
                        } else if extra_count == 1 {
                            heading(ui, "Optional add-ons");
                        }
                        if extras_visible {
                            for (i, dep) in plan.optional.iter().enumerate() {
                                let same = |d: &catalog::Dependency| {
                                    d.project_id == dep.project_id && d.version_id == dep.version_id
                                };
                                let mut picked = request.optional.iter().any(same);
                                let fallback = format!("Optional add-on {}", i + 1);
                                let label = guide.optional_label(dep).unwrap_or(&fallback);
                                let area = row(ui, 32.);
                                let mut name = area;
                                let kind = if server { Kind::Server } else { Kind::Client };
                                if let Some(side) = guide.optional_side(dep, &request.target, kind)
                                {
                                    end(
                                        ui,
                                        area.right_center() - vec2(9., 0.),
                                        side.label(),
                                        regular(13.),
                                        MUTED,
                                    );
                                    name.max.x -= 115.;
                                }
                                let choice = check(ui, area, &mut picked, "", enabled, 14.);
                                name.min.x += 21.;
                                truncate(
                                    ui,
                                    name,
                                    label,
                                    regular(14.),
                                    if enabled { WHITE } else { MUTED },
                                    Align::Min,
                                );
                                choice.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::Checkbox,
                                        enabled,
                                        picked,
                                        label,
                                    )
                                });
                                if choice
                                    .on_hover_text(format!(
                                        "{label} is optional. Leave it unchecked to skip it."
                                    ))
                                    .changed()
                                {
                                    let mut updated = request.clone();
                                    if picked {
                                        updated.optional.push(dep.clone());
                                    } else {
                                        updated.optional.retain(|d| !same(d));
                                    }
                                    next = Some(updated);
                                }
                            }
                        }
                        row(ui, 8.);
                    });
                    ui.painter().set(
                        bg,
                        egui::Shape::rect_filled(
                            Rect::from_min_size(start, vec2(width, ui.cursor().min.y - start.y)),
                            6,
                            PANEL,
                        ),
                    );
                    if locked {
                        row(ui, 12.);
                        let message = if server {
                            "Stop the server before changing these files."
                        } else {
                            "Close Minecraft before changing these files."
                        };
                        let line = row(ui, 36.);
                        left(ui, line.left_center(), message, regular(15.), WARN);
                    }
                });
                let can_apply = enabled
                    && !locked
                    && plan.conflicts.is_empty()
                    && next.is_none()
                    && destination.is_none()
                    && change.is_none()
                    && ((compatible && !mismatched) || self.content.allow_incompatible);
                let count_label;
                let label = if enable || plan.dependency_replacements.iter().any(|old| !old.enabled)
                {
                    "Enable and update"
                } else if guide.linked.is_some() {
                    "Update together"
                } else if multiple {
                    "Update all"
                } else if replacing {
                    "Update files"
                } else if dependencies {
                    count_label = format!("Install {} mods", guide.rows.len());
                    &count_label
                } else {
                    "Install"
                };
                let width = (width(ui, label, bold(16.)) + 49.).max(124.);
                let confirm = at(bounds.right() - width, bounds.bottom() - 42., width, 42.);
                let back = ActionStyle::Secondary.button(
                    ui,
                    at(confirm.left() - 124., confirm.top(), 112., 42.),
                    None,
                    "Cancel",
                    enabled,
                    14.4,
                );
                let apply = ActionStyle::Primary.button(ui, confirm, None, label, can_apply, 16.);
                (back, apply)
            });
        if apply {
            let instance = self.selected()?.clone();
            let InstallReview {
                request,
                mut plan,
                copies,
                ..
            } = self
                .content
                .proposal
                .take()
                .context("Missing release review")?;
            self.run_download(
                "Installing files",
                move |hub, job| {
                    request.trace(&job, "install");
                    let root = instance.root()?;
                    let store = Store::new(&root, instance.kind);
                    if let Some(extra) = &copies.group {
                        job.annotate(serde_json::json!({"extraTarget":extra.location.title(),"extraFiles":extra.files.len()}));
                    }
                    copies.confirm(&store,&mut plan,&job)?;
                    ensure!(
                        !hub.active(&instance.id)
                            || instance.kind == Kind::Server
                                && !plan.groups.iter().any(|g| g.location == Location::Mods),
                        "Stop the game before changing these files."
                    );
                    store.apply_review(&hub.web, &plan, &job, enable)
                },
                |app, changes| {
                    if !app.apply_server_updates(changes)? {
                        app.installation_finished();
                    }
                    Ok(())
                },
            );
        } else if enabled && (dismiss || back) {
            self.content.proposal = None;
        } else if let Some((version, both)) = change {
            self.change_dependency(version, both)?;
        } else if let Some(index) = destination {
            self.content.destination = index;
            let mut updated = request.clone();
            updated.target = self.content.destinations();
            self.propose_mod(updated)?;
        } else if let Some(request) = next {
            self.propose_for(request, selected.clone())?;
        }
        Ok(())
    }
}
