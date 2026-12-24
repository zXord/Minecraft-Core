//! A choice is bound to the path in this review, never to a visible row number.
//! No existing file changes until the user approves the full plan.
use super::*;
use egui::{Rect, Stroke};

fn config_file(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    (path.starts_with("config/") || path.starts_with("defaultconfigs/"))
        && ![
            "password",
            "secret",
            "token",
            "credential",
            "private",
            "key.pem",
            "auth.",
            "/ops.json",
        ]
        .iter()
        .any(|p| path.contains(p))
        && [
            ".toml",
            ".json",
            ".json5",
            ".cfg",
            ".properties",
            ".yml",
            ".yaml",
            ".txt",
            ".conf",
        ]
        .iter()
        .any(|ext| path.ends_with(ext))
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
            if selected {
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
                at(r.left(), r.top(), 183., 40.),
                None,
                "Keep all remaining",
                enabled,
                15.,
            ) {
                for path in paths {
                    choices.entry(path.clone()).or_insert(Decision::KeepMine);
                }
            }
            if plan.kind == Kind::Server
                && paths
                    .iter()
                    .any(|p| !choices.contains_key(p) && config_file(p) && plan.replaces(p))
                && ActionStyle::Secondary.button(
                    ui,
                    at(r.left() + 193., r.top(), 278., 40.),
                    None,
                    "Use pack for remaining configs",
                    enabled,
                    15.,
                )
            {
                for path in paths.iter().filter(|p| config_file(p) && plan.replaces(p)) {
                    choices.entry(path.clone()).or_insert(Decision::UsePack);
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
