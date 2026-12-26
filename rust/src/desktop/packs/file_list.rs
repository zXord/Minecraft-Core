use super::*;
use egui::Stroke;

/// Summarize the actual plan once per review, never once per animation frame.
pub(super) fn additions_summary(paths: &[String]) -> String {
    let mut mods = 0;
    let mut config = 0;
    for path in paths {
        let Some((folder, file)) = path.split_once('/') else {
            continue;
        };
        if folder.eq_ignore_ascii_case("mods")
            && !file.contains('/')
            && file
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("jar"))
        {
            mods += 1;
        } else if folder.eq_ignore_ascii_case("config")
            || folder.eq_ignore_ascii_case("defaultconfigs")
        {
            config += 1;
        }
    }
    [
        (mods, "mod"),
        (config, "config file"),
        (paths.len() - mods - config, "other file"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, label)| {
        format!(
            "{} {label}{}",
            number(count as u64),
            if count == 1 { "" } else { "s" }
        )
    })
    .collect::<Vec<_>>()
    .join("  ·  ")
}

pub(super) fn disclosure<'a>(
    ui: &mut Ui,
    open: &mut std::collections::BTreeSet<String>,
    title: &str,
    count: usize,
    path: impl Fn(usize) -> &'a str,
) {
    disclosure_with_note(ui, open, title, count, path, "");
}

pub(super) fn disclosure_with_note<'a>(
    ui: &mut Ui,
    open: &mut std::collections::BTreeSet<String>,
    title: &str,
    count: usize,
    path: impl Fn(usize) -> &'a str,
    note: &str,
) {
    let name = format!("{title} ({})", number(count as u64));
    if count == 0 {
        return;
    }
    let r = row(ui, 39.);
    let b = hit(ui, r, &name, true);
    if b.clicked() && !open.insert(title.to_string()) {
        open.remove(title);
    }
    let expanded = open.contains(title);
    surface(ui, r, 8, tint(PANEL, &b), Stroke::new(1_f32, BORDER));
    glyph(
        ui,
        r.left_center() + vec2(20., 0.),
        if expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        18.,
        DIM,
    );
    let label = left(
        ui,
        r.left_center() + vec2(38., 0.),
        name,
        medium(16.),
        if title == "Removals" { WARN } else { TEXT },
    );
    if !note.is_empty() {
        let detail = at(
            label.right() + 16.,
            r.top(),
            (r.right() - label.right() - 30.).max(0.),
            r.height(),
        );
        truncate(ui, detail, note, regular(14.), DIM, Align::Max);
        b.clone().on_hover_text(note);
    }
    focus(ui, &b);
    if expanded {
        paths(ui, title, count, path);
    }
    row(ui, 7.);
}

#[test]
fn summarizes_only_top_level_mod_jars_and_counts_every_addition_once() {
    let files = [
        "mods/one.JAR",
        "config/a",
        "defaultconfigs/b",
        "data/entry",
        "mods/unused/mod.jar",
        "icon.png",
    ];
    assert_eq!(
        additions_summary(&files.map(String::from)),
        "1 mod  ·  2 config files  ·  3 other files"
    );
    assert!(additions_summary(&[]).is_empty());
}

pub(super) fn paths<'a>(ui: &mut Ui, title: &str, count: usize, path: impl Fn(usize) -> &'a str) {
    path_rows(ui, title, count, 10, path)
}

pub(super) fn path_rows<'a>(
    ui: &mut Ui,
    title: &str,
    count: usize,
    rows: usize,
    path: impl Fn(usize) -> &'a str,
) {
    row(ui, 3.2);
    let height = count.min(rows) as f32 * 24.;
    let area = row(ui, height);
    child(ui, area, ("pack-files", title), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(area));
        ui.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical()
            .max_height(height)
            .id_salt(title)
            .show_rows(ui, 24., count, |ui, range| {
                for i in range {
                    let r = row(ui, 24.);
                    left(ui, r.left_center() + vec2(4., 0.), "•", regular(16.), TEXT);
                    let text = at(r.left() + 20., r.top(), r.width() - 20., r.height());
                    truncate(ui, text, path(i), regular(16.), TEXT, Align::Min);
                    ui.interact(text, ui.id().with(i), egui::Sense::hover())
                        .on_hover_text(path(i));
                }
            });
    });
}
