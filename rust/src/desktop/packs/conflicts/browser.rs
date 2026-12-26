//! Optional details for both sides of an upgrade. Build a lightweight index
//! only on open or a change to the filter. Scroll lists render visible rows.
use super::*;

#[derive(Clone, Copy)]
enum Change {
    Add,
    Replace,
    Remove,
    Keep,
}
impl Change {
    fn label(self) -> (&'static str, Color32) {
        match self {
            Self::Add => ("Add", GOOD),
            Self::Replace => ("Replace", LIGHT),
            Self::Remove => ("Remove", WARN),
            Self::Keep => ("Keep", DIM),
        }
    }
    fn paths(self, review: &Review) -> &[String] {
        let c = &review.changes;
        match self {
            Self::Add => &c.additions,
            Self::Replace => &c.replacements,
            Self::Remove => &c.removals,
            Self::Keep => &c.preserved,
        }
    }
}

#[derive(Default)]
pub(in crate::desktop::packs) struct Browser {
    pub(in crate::desktop::packs) open: bool,
    recommended: Decisions,
    query: String,
    edits: Vec<usize>,
    files: Vec<(Change, usize)>,
    indexed: bool,
}
impl Browser {
    pub(in crate::desktop::packs) fn new(defaults: &Decisions) -> Self {
        Self {
            recommended: defaults.clone(),
            ..Default::default()
        }
    }
    pub(super) fn close(&mut self) {
        let recommended = std::mem::take(&mut self.recommended);
        *self = Self {
            recommended,
            ..Default::default()
        };
    }
    pub(super) fn skipped_settings(&self, choices: &Decisions) -> bool {
        self.recommended
            .iter()
            .any(|(p, decision)| *decision == Decision::UsePack && choices.get(p) != Some(decision))
    }
    pub(super) fn reset(&self, choices: &mut Decisions) {
        choices.clone_from(&self.recommended);
    }
    fn filter(&mut self, plan: &Review) {
        self.edits.clear();
        self.files.clear();
        let query = self.query.to_lowercase().replace('\\', "/");
        let query = query.trim();
        let matches = |s: &str| query.is_empty() || s.to_lowercase().contains(query);
        for (i, p) in plan.changes.conflicts.iter().enumerate() {
            if matches(p) || plan.alternate(p).is_some_and(matches) {
                self.edits.push(i);
            }
        }
        for group in [Change::Remove, Change::Replace, Change::Add, Change::Keep] {
            for (i, path) in group.paths(plan).iter().enumerate() {
                if matches(path) {
                    self.files.push((group, i));
                }
            }
        }
        self.indexed = true;
    }

    pub(super) fn details(
        &mut self,
        ui: &mut Ui,
        plan: &Review,
        choices: &mut Decisions,
        enabled: bool,
    ) {
        let r = row(ui, 40.);
        let field = Entry {
            px: 15.,
            enabled,
            ..Default::default()
        }
        .search(
            ui,
            at(r.left(), r.top(), r.width() - 130., 38.),
            &mut self.query,
            "Search files",
        );
        if !self.indexed || field.changed() {
            self.filter(plan);
        }
        let count = self.edits.len() + self.files.len();
        end(ui, r.right_center(), file_count(count), medium(15.), DIM);
        if count == 0 {
            let r = row(ui, 42.);
            left(ui, r.left_center(), "No matching files", regular(15.), DIM);
            return;
        }
        let new_query = field.changed();
        if !self.edits.is_empty() {
            if plan.kind == Kind::Client {
                let r = row(ui, 34.);
                truncate(
                    ui,
                    r,
                    "Replaced edits are saved in .minecraft-core-state/previous-settings.",
                    regular(14.),
                    DIM,
                    Align::Min,
                );
            }
            let r = row(ui, 39.);
            left(ui, r.left_center(), "Local edits", bold(16.), WHITE);
            let edits = &plan.changes.conflicts;
            let removes = self
                .edits
                .iter()
                .filter(|i| !plan.replaces(&edits[**i]))
                .count();
            let changes = format!(
                "Pack changes  ·  {} replaced  ·  {removes} removed",
                self.edits.len() - removes
            );
            end(
                ui,
                r.right_center(),
                changes,
                regular(14.),
                if removes > 0 { WARN } else { DIM },
            );
            if edits.len() > 1 {
                let labels = if self.query.trim().is_empty() {
                    ["Keep all my files", "Use all pack changes"]
                } else {
                    ["Keep matching files", "Use pack for matches"]
                };
                let r = row(ui, 48.);
                for (i, choice) in [Decision::KeepMine, Decision::UsePack]
                    .into_iter()
                    .enumerate()
                {
                    let button = at(r.left() + i as f32 * 210., r.top(), 201., 40.);
                    if ActionStyle::Secondary.button(ui, button, None, labels[i], enabled, 15.) {
                        for &idx in &self.edits {
                            choices.insert(edits[idx].clone(), choice);
                        }
                    }
                }
            }
            let mut scroll = ScrollArea::vertical()
                .id_salt("pack-edits")
                .max_height(272.);
            if new_query {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show_rows(ui, 72., self.edits.len(), |ui, range| {
                for idx in range {
                    let r = row(ui, 72.);
                    file(
                        ui,
                        at(r.left(), r.top(), r.width(), 64.),
                        plan,
                        &edits[self.edits[idx]],
                        choices,
                        enabled,
                    );
                }
            });
        }
        if !self.files.is_empty() {
            let r = row(ui, 36.);
            left(ui, r.left_center(), "Pack files", bold(16.), WHITE);
            let mut scroll = ScrollArea::vertical()
                .id_salt("pack-files")
                .max_height(216.);
            if new_query {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show_rows(ui, 34., self.files.len(), |ui, range| {
                for i in range {
                    let (group, index) = self.files[i];
                    let name = &group.paths(plan)[index];
                    let (action, color) = group.label();
                    let r = row(ui, 34.);
                    left(
                        ui,
                        r.left_center() + vec2(10., 0.),
                        action,
                        medium(15.),
                        color,
                    );
                    let bounds = at(r.left() + 104., r.top(), r.width() - 125., r.height());
                    path_label(ui, bounds, name, 15., WHITE);
                    ui.interact(
                        bounds,
                        ui.id().with(("review-path", i)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(name);
                }
            });
        }
    }
}

fn file_count(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{} files", number(count as u64))
    }
}
