//! Settings on the installed server's Overview tab.
use super::*;
use crate::job::PackStep;
use egui::Stroke;
use matching::copy;

pub(super) enum Action {
    Inspect,
    Accept,
    Another,
    Cancel,
    Refresh,
}
fn candidates(
    ui: &mut Ui,
    items: &[Candidate],
    choice: &mut Option<String>,
    enabled: bool,
) -> bool {
    let mut changed = false;
    for asset in items {
        let r = row(
            ui,
            if ui.ctx().content_rect().height() < 710. {
                44.
            } else {
                51.
            },
        );
        let b = hit_id(
            ui,
            ui.id().with(("companion", &asset.id)),
            r,
            &asset.file,
            enabled,
        )
        .on_hover_text(&asset.file);
        if enabled && b.clicked() && choice.as_ref() != Some(&asset.id) {
            *choice = Some(asset.id.clone());
            changed = true;
        }
        let selected = choice.as_ref() == Some(&asset.id);
        let bg = if selected || b.hovered() {
            BUTTON
        } else {
            DARK
        };
        surface(
            ui,
            r,
            8,
            bg,
            Stroke::new(1_f32, if selected { GOOD } else { BORDER }),
        );
        let p = r.left_center() + vec2(24., 0.);
        if selected {
            glyph(ui, p, Icon::CircleCheck, 22., GOOD);
        } else {
            ui.painter()
                .circle_stroke(p, 9., Stroke::new(1.5_f32, MUTED));
        }
        let suggested = asset.matches_server && items.len() > 1 && r.width() > 510.;
        let space = if suggested { 114. } else { 0. };
        let file = at(
            r.left() + 49.,
            r.top(),
            r.width() - 186. - space,
            r.height(),
        );
        truncate(ui, file, &asset.file, medium(16.), WHITE, Align::Min);
        if suggested {
            end(
                ui,
                r.right_center() - vec2(119., 0.),
                "Suggested",
                medium(14.),
                GOOD,
            );
        }
        end(
            ui,
            r.right_center() - vec2(16., 0.),
            human_bytes(asset.size),
            regular(14.),
            DIM,
        );
        focus(ui, &b);
        row(
            ui,
            if ui.ctx().content_rect().height() < 660. {
                5.
            } else {
                8.
            },
        );
    }
    changed
}
fn review(
    ui: &mut Ui,
    review: &companion::Inspection,
    enabled: bool,
    alternatives: bool,
) -> Option<Action> {
    let companion::Inspection {
        descriptor,
        title: name,
        extra_bytes: amount,
        mods,
    } = review;
    let different = mods.different.len();
    let rt = descriptor.runtime.as_ref()?;
    let small = ui.ctx().content_rect().height() < 660.;
    let game = format!(
        "Minecraft {}  ·  {} {}",
        rt.minecraft_version,
        loader_title(&rt.loader_family),
        rt.loader_version
    );
    let h = row(ui, if small { 31. } else { 46. });
    glyph(
        ui,
        h.left_center() + vec2(12., 0.),
        if different == 0 {
            Icon::CircleCheck
        } else {
            Icon::CircleAlert
        },
        21.,
        if different == 0 { GOOD } else { WARN },
    );
    let right = if different == 0 && mods.identical > 0 {
        let label = if mods.identical == 1 {
            "shared mod matches"
        } else {
            "shared mods match"
        };
        end(
            ui,
            h.right_center(),
            format!("{} {label}", mods.identical),
            regular(15.),
            GOOD,
        )
        .left()
            - 18.
    } else if small && different > 0 {
        let rt = at(h.center().x, h.top(), h.width() / 2., h.height());
        truncate(ui, rt, game.trim(), regular(14.), DIM, Align::Max);
        rt.left() - 10.
    } else {
        h.right()
    };
    truncate(
        ui,
        at(h.left() + 34., h.top(), right - h.left() - 34., h.height()),
        name,
        bold(18.),
        WHITE,
        Align::Min,
    );
    if !small || different == 0 {
        copy(ui, game.trim());
    }
    if different > 0 {
        let subject = if different == 1 {
            "1 shared mod differs".to_owned()
        } else {
            format!("{different} shared mods differ")
        };
        matching::issue(
            ui,
            &format!("{subject}. Players get the client pack’s files. Joining may fail."),
        );
        super::super::file_list::path_rows(
            ui,
            "shared-differences",
            different,
            if small { 2 } else { 4 },
            |i| {
                let path = &mods.different[i];
                path.strip_prefix("mods/").unwrap_or(path)
            },
        );
        row(ui, 6.);
    }
    if *amount > 0 && different == 0 {
        copy(
            ui,
            &format!(
                "{} extra files, plus the archive and game.",
                human_bytes(*amount)
            ),
        );
    }
    let r = row(ui, 44.);
    if different > 0 {
        if ActionStyle::Primary.button(
            ui,
            at(r.left(), r.top(), 213., 44.),
            None,
            if alternatives {
                "Choose another"
            } else {
                "Back to list"
            },
            enabled,
            16.,
        ) {
            return Some(Action::Another);
        }
        return ActionStyle::Quiet
            .button(
                ui,
                at(r.left() + 225., r.top(), 155., 44.),
                None,
                "Pair anyway",
                enabled,
                16.,
            )
            .then_some(Action::Accept);
    }
    ActionStyle::Primary
        .button(
            ui,
            at(r.left(), r.top(), 198., 44.),
            Some(Icon::Link),
            "Pair client pack",
            enabled,
            16.,
        )
        .then_some(Action::Accept)
}

fn progress(ui: &mut Ui, task: &Task) {
    let flow = task.job.traffic();
    let p = task.job.progress();
    let cancelled = task.job.check().is_err();
    let phase = if cancelled {
        "Cancelling…"
    } else if flow.reusing() {
        "Checking local copy"
    } else if flow.active > 0 {
        "Downloading client archive"
    } else {
        match p.pack_step {
            Some(PackStep::Asset) => "Locating client archive",
            Some(PackStep::Verify) => "Verifying client archive",
            Some(
                PackStep::Archive | PackStep::Classify | PackStep::Safety | PackStep::Workspace,
            ) => "Checking archive",
            _ if p.total > 0 => "Checking installed files",
            _ => "Inspecting matching client pack",
        }
    };
    let r = row(ui, 53.);
    let source = transfer_origin(&task.job);
    let text = if source.is_empty() {
        phase.into()
    } else {
        format!("{phase}  ·  {source}")
    };
    truncate(
        ui,
        at(r.left(), r.top(), r.width() - 170., r.height()),
        &text,
        medium(16.),
        WHITE,
        Align::Min,
    );
    if pack_button(
        ui,
        lifecycle::right_button(r, 150.),
        "Cancel request",
        false,
        !cancelled,
    ) {
        task.job.request_cancel();
    }
    let fraction = if flow.transferring() {
        flow.fraction()
    } else {
        (p.total > 0).then(|| p.fraction())
    };
    let r = row(ui, 14.);
    matching::meter(ui, r, task, fraction);
}

impl Pairing {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        snapshot: Option<&Descriptor>,
        inspection: Option<&Task>,
        source: &Source,
        enabled: bool,
    ) -> Option<Action> {
        let local = matches!(source.identity, Identity::Local { .. });
        let ready = snapshot.is_some_and(|d| d.status == "ready");
        let enabled = enabled && self.loading.is_none();
        lifecycle::panel(ui, |ui| {
            let concise = ui.ctx().content_rect().height() < 660.
                && self
                    .inspected
                    .as_ref()
                    .is_some_and(|v| !v.mods.different.is_empty());
            let r = row(ui, if concise { 35. } else { 45. });
            let changing = ready && self.candidates.is_some();
            let status = if changing {
                "Choose a new client pack"
            } else if ready {
                "Client pack paired"
            } else {
                "Client pack"
            };
            let icon = if ready && !changing {
                Icon::CircleCheck
            } else {
                Icon::Gamepad2
            };
            glyph(
                ui,
                r.left_center() + vec2(13., 0.),
                icon,
                23.,
                if ready && !changing { GOOD } else { DIM },
            );
            left(
                ui,
                r.left_center() + vec2(38., 0.),
                status,
                bold(21.),
                WHITE,
            );
            if local {
                copy(
                    ui,
                    "Players need a GitHub or Modrinth release for automatic downloads.",
                );
                return None;
            }
            let reviewing = self.inspected.is_some();
            let mismatch = self
                .inspected
                .as_ref()
                .is_some_and(|v| !v.mods.different.is_empty());
            if !mismatch && inspection.is_none() && self.loading.is_none() {
                let action = if reviewing {
                    "Choose another"
                } else if changing {
                    "Cancel"
                } else if ready {
                    "Change pairing"
                } else if self.candidates.is_none() {
                    "Find client packs"
                } else {
                    "Refresh list"
                };
                let secondary = lifecycle::right_button(r, 170.);
                if ActionStyle::Quiet.button(
                    ui,
                    secondary,
                    if action == "Refresh list" {
                        Some(Icon::RefreshCw)
                    } else {
                        None
                    },
                    action,
                    enabled,
                    15.,
                ) {
                    if reviewing {
                        self.inspected = None;
                        self.error = None;
                    } else if changing {
                        return Some(Action::Cancel);
                    } else {
                        return Some(Action::Refresh);
                    }
                }
            }
            let from = lifecycle::provider(source);
            let compact = ui.ctx().content_rect().height() < 710.;
            if ready && !changing {
                copy(ui, &format!("Original client pack available on {from}."));
            } else if reviewing && !compact && !mismatch {
                copy(ui, &format!("Pair this {from} pack for invited players."));
            } else if !compact
                && !reviewing
                && inspection.is_none()
                && self.loading.is_none()
                && self
                    .candidates
                    .as_ref()
                    .is_some_and(|result| result.as_ref().is_ok_and(|items| !items.is_empty()))
            {
                copy(ui, "Choose the download for players joining this server.");
            } else if !concise {
                row(ui, 6.);
            }
            if let Some(message) = &self.error {
                matching::issue(ui, message);
            }
            if let Some(Err(err)) = &self.candidates {
                matching::issue(ui, &crate::diagnostics::scrub(&format!("{err:#}")));
            }
            if self.loading.is_some() {
                copy(ui, "Finding client files…");
            }
            if let Some(Ok(items)) = &self.candidates {
                if items.is_empty() {
                    copy(ui, "No supported client archive in this release.");
                    return None;
                }
                if let Some(task) = inspection {
                    if let Some(asset) = items.iter().find(|a| Some(&a.id) == self.choice.as_ref())
                    {
                        let line = row(ui, 26.);
                        let size = human_bytes(asset.size);
                        truncate(
                            ui,
                            at(line.left(), line.top(), line.width() - 130., line.height()),
                            &asset.file,
                            medium(15.),
                            DIM,
                            Align::Min,
                        );
                        end(ui, line.right_center(), size, regular(14.), DIM);
                    }
                    progress(ui, task);
                } else if let Some(result) = &self.inspected {
                    return review(ui, result, enabled, items.len() > 1);
                } else {
                    if candidates(ui, items, &mut self.choice, enabled) {
                        self.error = None;
                    }
                    let r = row(ui, if compact { 45. } else { 51. });
                    if ActionStyle::Primary.button(
                        ui,
                        at(r.left(), r.bottom() - 44., 223., 44.),
                        Some(Icon::Download),
                        "Download & check",
                        enabled && self.choice.is_some() && snapshot.is_some(),
                        16.,
                    ) {
                        return Some(Action::Inspect);
                    }
                    if let Some(id) = self.choice.as_ref()
                        && let Some(asset) = items.iter().find(|entry| &entry.id == id)
                    {
                        let detail = format!("From {from}  ·  {}", human_bytes(asset.size));
                        left(
                            ui,
                            r.left_bottom() + vec2(240., -22.),
                            detail,
                            regular(15.),
                            DIM,
                        );
                    }
                }
            }
            None
        })
    }
}
