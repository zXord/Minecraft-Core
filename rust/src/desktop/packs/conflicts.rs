//! A choice is bound to the path in this review, never to a visible row number.
//! No existing file changes until the user approves the full plan.
use super::*;
use egui::{Rect, Stroke};
mod browser;
pub(super) use browser::Browser;

pub(super) fn optional(plan: &Review) -> bool {
    matches!(
        plan.action,
        Action::Update | Action::Downgrade | Action::Switch
    )
}

pub(super) fn summary(
    ui: &mut Ui,
    plan: &Review,
    choices: &mut Decisions,
    browser: &mut Browser,
    enabled: bool,
) {
    let mut replace = 0;
    let mut remove = 0;
    let mut copies = 0;
    for (path, choice) in choices.iter() {
        match choice {
            Decision::UsePack if plan.replaces(path) => replace += 1,
            Decision::UsePack => remove += 1,
            Decision::KeepBoth => copies += 1,
            Decision::KeepMine => (),
        }
    }
    let kept = choices.len() - replace - remove;
    let note = if choices.is_empty() {
        let c = &plan.changes;
        let n = c.additions.len() + c.removals.len() + c.replacements.len();
        match n {
            0 => "Pack files match".to_owned(),
            1 => "1 file change".to_owned(),
            _ => format!("{} file changes", number(n as u64)),
        }
    } else if replace + remove + copies == 0 {
        if kept == 1 {
            "Keeping 1 local edit".to_owned()
        } else {
            format!("Keeping {kept} local edits")
        }
    } else {
        let mut parts = vec![format!("{kept} kept")];
        if replace != 0 {
            parts.push(format!("{replace} replaced"));
        }
        if remove != 0 {
            parts.push(format!("{remove} removed"));
        }
        if copies != 0 {
            parts.push(format!("{copies} copied"));
        }
        format!("Local edits  ·  {}", parts.join("  ·  "))
    };
    let r = row(ui, 51.);
    let label = if browser.open { "Done" } else { "Review files" };
    let b = at(r.right() - 142., r.top() + 6., 142., 39.);
    let text = at(r.left() + 2., r.top(), r.width() - 160., r.height());
    truncate(
        ui,
        text,
        &note,
        medium(16.),
        if remove + replace > 0 { WARN } else { WHITE },
        Align::Min,
    );
    ui.interact(
        text,
        ui.id().with("local-edit-counts"),
        egui::Sense::hover(),
    )
    .on_hover_text(&note);
    if ActionStyle::Secondary.button(ui, b, None, label, enabled, 15.) {
        if browser.open {
            browser.close();
        } else {
            browser.open = true;
        }
    }
    if browser.skipped_settings(choices) {
        let r = row(ui, 47.);
        truncate(
            ui,
            at(r.left(), r.top(), r.width() - 190., r.height()),
            "Keeping old pack settings can prevent joining.",
            medium(15.),
            WARN,
            Align::Min,
        );
        if ActionStyle::Secondary.button(
            ui,
            at(r.right() - 179., r.top(), 179., 38.),
            None,
            "Reset to suggested",
            enabled,
            15.,
        ) {
            browser.reset(choices);
        }
    }
    if browser.open {
        browser.details(ui, plan, choices, enabled);
    }
}

pub(super) fn answered(plan: &Review, choices: &Decisions) -> bool {
    let files = &plan.changes.conflicts;
    files.len() == choices.len() && files.iter().all(|path| choices.contains_key(path))
}

fn labels(replaces: bool, copy: bool) -> impl Iterator<Item = (Decision, &'static str)> {
    [
        (Decision::KeepMine, "Keep mine"),
        (
            Decision::UsePack,
            if replaces {
                "Use pack file"
            } else {
                "Remove file"
            },
        ),
        (Decision::KeepBoth, "Keep both"),
    ]
    .into_iter()
    .take(if copy { 3 } else { 2 })
}

fn file(
    ui: &mut Ui,
    area: Rect,
    plan: &Review,
    path: &str,
    choices: &mut Decisions,
    enabled: bool,
) {
    let alternate = plan.alternate(path);
    let replaces = plan.replaces(path);
    let count = if alternate.is_some() { 3. } else { 2. };
    let width = if area.width() < 730. { 123. } else { 136. };
    let split = area.right() - 6. - count * width;
    let label = at(
        area.left() + 13.,
        area.top(),
        split - area.left() - 22.,
        area.height(),
    );
    let name = if alternate.is_some() {
        at(label.left(), label.top() + 4., label.width(), 28.)
    } else {
        label
    };
    surface(ui, area, 10, PANEL, Stroke::new(1_f32, BORDER));
    path_label(ui, name, path, 16., WHITE);
    let mut tooltip = path.to_string();
    if let Some(copy) = alternate {
        let destination = format!("Copy to {copy}");
        let line = at(label.left(), label.top() + 32., label.width(), 26.);
        path_label(ui, line, &destination, 14., DIM);
        tooltip.push_str(&format!("\nKeep both saves the pack file as {copy}."));
    }
    ui.interact(label, ui.id().with(("path", path)), egui::Sense::hover())
        .on_hover_text(tooltip);
    for (index, (action, text)) in labels(replaces, alternate.is_some()).enumerate() {
        let r = at(
            split + index as f32 * width,
            area.center().y - 20.,
            width - 6.,
            40.,
        );
        let mut response = hit_id(
            ui,
            ui.id().with(("conflict", path, index)),
            r,
            text,
            enabled,
        );
        if let Some(copy) = alternate
            && action == Decision::KeepBoth
        {
            response = response.on_hover_text(format!("Save the pack file as {copy}"));
        }
        let selected = choices.get(path) == Some(&action);
        let removing = !replaces && action == Decision::UsePack;
        let color = if removing { ERROR } else { CORAL };
        let style = if removing {
            ActionStyle::Stop
        } else {
            ActionStyle::Secondary
        };
        let check = selected.then_some(Icon::Check);
        if style.paint(ui, response, text, check, enabled, 15.) {
            if selected && !optional(plan) {
                choices.remove(path);
            } else {
                choices.insert(path.to_string(), action);
            }
        }
        if selected {
            surface(ui, r, 10, Color32::TRANSPARENT, Stroke::new(1.6_f32, color));
        }
    }
}

pub(super) fn choose(ui: &mut Ui, plan: &Review, choices: &mut Decisions, enabled: bool) {
    let paths = &plan.changes.conflicts;
    if paths.is_empty() {
        return;
    }
    let header = row(ui, 41.);
    left(
        ui,
        header.left_center(),
        "Choose which files to keep",
        bold(18.),
        WHITE,
    );
    let remaining = paths.len().saturating_sub(choices.len());
    if paths.len() > 1 {
        let status = if remaining == 0 {
            "Ready".to_owned()
        } else {
            format!("{remaining} left")
        };
        end(
            ui,
            header.right_center(),
            status,
            medium(15.),
            if remaining == 0 { GOOD } else { WARN },
        );
        if remaining > 0 {
            let r = row(ui, 49.);
            if ActionStyle::Secondary.button(
                ui,
                at(r.left(), r.top(), 228., 40.),
                None,
                "Keep remaining local files",
                enabled,
                15.,
            ) {
                for path in paths {
                    choices.entry(path.clone()).or_insert(Decision::KeepMine);
                }
            }
        }
    }
    let draw = |ui: &mut Ui, index: usize| {
        let r = row(ui, 72.);
        file(
            ui,
            at(r.left(), r.top(), r.width(), 64.),
            plan,
            &paths[index],
            choices,
            enabled,
        );
    };
    let mut draw = draw;
    if paths.len() > 6 {
        ScrollArea::vertical()
            .id_salt("resolve-files")
            .max_height(322.)
            .show_rows(ui, 72., paths.len(), |ui, range| {
                for index in range {
                    draw(ui, index);
                }
            });
    } else {
        for index in 0..paths.len() {
            draw(ui, index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actions_say_which_files_will_be_removed_and_show_only_approved_copies() {
        let list = |replace, copy| labels(replace, copy).collect::<Vec<_>>();
        assert_eq!(
            list(false, false),
            [
                (Decision::KeepMine, "Keep mine"),
                (Decision::UsePack, "Remove file")
            ]
        );
        assert_eq!(
            list(true, false),
            [
                (Decision::KeepMine, "Keep mine"),
                (Decision::UsePack, "Use pack file")
            ]
        );
        assert_eq!(list(true, true)[2], (Decision::KeepBoth, "Keep both"));
    }
}
