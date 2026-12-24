//! Retain only the server values and file changes that actually committed.
use super::*;
use crate::mods::transition::{Change, Effect};

pub(super) struct Completion {
    time: String,
    versions: Vec<(String, String)>,
    updated: Vec<Change>,
    added: Vec<Change>,
    disabled: Vec<Change>,
    manual: Vec<Change>,
    kept: usize,
}
fn loader(server: &Server) -> String {
    let name = loader_title(server.loader_name());
    match server
        .loader_version
        .as_deref()
        .filter(|v| !v.is_empty() && server.loader_name() != "vanilla")
    {
        Some(v) => format!("{name} {v}"),
        None => name.to_owned(),
    }
}
impl Completion {
    pub(super) fn new(before: &Server, after: &Server, rows: Vec<Change>) -> Self {
        let mut versions = vec![];
        if before.version != after.version {
            versions.push((
                "Minecraft".to_owned(),
                choice_label(
                    before.version.as_deref(),
                    after.version.as_deref().unwrap_or("–"),
                ),
            ));
        }
        let (from, to) = if before.loader_name() == after.loader_name() {
            (
                before.loader_version.clone().unwrap_or_default(),
                after.loader_version.clone().unwrap_or_default(),
            )
        } else {
            (loader(before), loader(after))
        };
        if from != to {
            versions.push((
                format!("{} loader", loader_title(after.loader_name())),
                choice_label(Some(&from), &to),
            ));
        }
        let mut summary = Self {
            time: chrono::Local::now()
                .format("Completed at %-m/%-d/%Y, %-I:%M:%S %p")
                .to_string(),
            versions,
            updated: vec![],
            added: vec![],
            disabled: vec![],
            manual: vec![],
            kept: 0,
        };
        for item in rows {
            match item.effect {
                Effect::Keep => summary.kept += 1,
                Effect::Update => summary.updated.push(item),
                Effect::Disable => summary.disabled.push(item),
                Effect::Add => summary.added.push(item),
                Effect::Manual => summary.manual.push(item),
            }
        }
        summary
    }
    pub(super) fn show(&self, ui: &mut Ui) -> bool {
        egui::Frame::new()
            .fill(PANEL)
            .corner_radius(12)
            .inner_margin(19)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let title = row(ui, 45.);
                glyph(
                    ui,
                    title.left_center() + vec2(12., 0.),
                    Icon::CircleCheck,
                    24.,
                    GOOD,
                );
                left(
                    ui,
                    title.left_center() + vec2(34., 0.),
                    "Server updated",
                    bold(20.),
                    WHITE,
                );
                end(ui, title.right_center(), &self.time, regular(14.), MUTED);
                for (label, value) in &self.versions {
                    let line = row(ui, 38.);
                    left(ui, line.left_center(), label, medium(16.), LIGHT);
                    let dx = width(ui, label, medium(16.)) + 20.;
                    truncate(
                        ui,
                        at(
                            line.left() + dx,
                            line.top(),
                            line.width() - dx,
                            line.height(),
                        ),
                        value,
                        medium(16.),
                        WHITE,
                        Align::Max,
                    );
                }
                for (items, label, note) in [
                    (&self.updated, "Updated mods", ""),
                    (&self.added, "Required dependencies", ""),
                    (
                        &self.disabled,
                        "Disabled mods",
                        "No compatible release was found.",
                    ),
                    (
                        &self.manual,
                        "Check manually",
                        "Still enabled. Check compatibility with the author.",
                    ),
                ] {
                    if items.is_empty() {
                        continue;
                    }
                    let header = row(ui, 44.);
                    rule(ui, header.left(), header.top(), header.width(), BORDER);
                    let heading = format!("{label} ({})", items.len());
                    left(
                        ui,
                        header.left_center(),
                        &heading,
                        bold(16.),
                        if note.is_empty() { DIM } else { WARN },
                    );
                    if !note.is_empty() {
                        let dx = width(ui, &heading, bold(16.)) + 16.;
                        truncate(
                            ui,
                            at(
                                header.left() + dx,
                                header.top(),
                                header.width() - dx,
                                header.height(),
                            ),
                            note,
                            regular(14.),
                            DIM,
                            Align::Max,
                        );
                    }
                    for item in items {
                        let line = row(ui, 55.);
                        if !ui.is_rect_visible(line) {
                            continue;
                        }
                        let (version, file) = match &item.target {
                            Some((new, file)) => (
                                choice_label(Some(&item.version), new),
                                choice_label(Some(&item.file), file),
                            ),
                            None => (item.version.clone(), item.file.clone()),
                        };
                        let badge = version_badge(
                            ui,
                            at(line.left(), line.top(), line.width(), 25.),
                            &version,
                        );
                        truncate(
                            ui,
                            at(
                                line.left(),
                                line.top(),
                                badge.left() - line.left() - 14.,
                                25.,
                            ),
                            &item.name,
                            medium(16.),
                            WHITE,
                            Align::Min,
                        );
                        let info = format!("{}  ·  {file}", item.location.title());
                        truncate(
                            ui,
                            at(line.left(), line.top() + 24., line.width(), 22.),
                            &info,
                            regular(14.),
                            MUTED,
                            Align::Min,
                        );
                        ui.interact(
                            line,
                            ui.make_persistent_id((
                                "changed-file",
                                label,
                                &item.file,
                                item.location.title(),
                            )),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(format!("{}  {version}\n{info}", item.name));
                    }
                }
                if self.kept > 0 {
                    let line = row(ui, 46.);
                    rule(ui, line.left(), line.top(), line.width(), BORDER);
                    left(
                        ui,
                        line.left_center(),
                        format!("Compatible mods ({})", self.kept),
                        medium(16.),
                        GOOD,
                    );
                    end(ui, line.right_center(), "Unchanged", regular(15.), DIM);
                }
                let line = row(ui, 52.);
                pack_button(
                    ui,
                    at(line.right() - 172., line.bottom() - 44., 172., 44.),
                    "Done",
                    true,
                    true,
                )
            })
            .inner
    }
}
