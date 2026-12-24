use super::*;
use crate::mods::transition::{Change, Effect};
use std::collections::BTreeMap;
mod controls;
mod details;
use details::Details;

const GROUPS: [Effect; 5] = [
    Effect::Disable,
    Effect::Manual,
    Effect::Update,
    Effect::Add,
    Effect::Keep,
];

struct Group {
    kind: Effect,
    indices: Vec<usize>,
    collapsed: bool,
}

impl Group {
    fn build(rows: &[Change]) -> Vec<Self> {
        GROUPS
            .into_iter()
            .filter_map(|kind| {
                let indices = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| (c.effect == kind).then_some(i))
                    .collect::<Vec<_>>();
                (!indices.is_empty()).then_some(Self {
                    kind,
                    collapsed: kind == Effect::Keep || indices.len() > 10,
                    indices,
                })
            })
            .collect()
    }
    fn intro(&self) -> f32 {
        match self.kind {
            Effect::Disable | Effect::Manual => 68.,
            _ => 45.,
        }
    }
    fn heading(&self, ui: &Ui, r: Rect) -> bool {
        let (icon, title, color) = match self.kind {
            Effect::Keep => (Icon::CircleCheck, "Compatible mods", GOOD),
            Effect::Update => (Icon::RefreshCw, "Mod updates", LIGHT),
            Effect::Add => (Icon::Box, "Required dependencies", LIGHT),
            Effect::Disable => (Icon::TriangleAlert, "Will be disabled", WARN),
            Effect::Manual => (Icon::CircleAlert, "Check manually", WARN),
        };
        let label = format!("{title} ({})", self.indices.len());
        let response = hit_id(
            ui,
            ui.id().with(title),
            at(r.left(), r.top(), r.width(), self.intro()),
            &label,
            true,
        );
        surface(ui, r, 10, tint(DARK, &response), Stroke::new(1_f32, BORDER));
        let p = r.min + vec2(22., 22.);
        glyph(ui, p, icon, 19., color);
        left(ui, p + vec2(18., 0.), label, bold(16.), color);
        glyph(
            ui,
            pos2(r.right() - 23., p.y),
            if self.collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            18.,
            DIM,
        );
        let note = match self.kind {
            Effect::Disable => Some("No compatible version was found."),
            Effect::Manual => Some("These mods will stay enabled. Check with the author."),
            _ => None,
        };
        if let Some(note) = note {
            left(ui, p + vec2(18., 24.), note, regular(15.), DIM);
        }
        focus(ui, &response);
        response.clicked()
    }
}

pub(super) struct Compatibility {
    rows: Vec<Change>,
    groups: Vec<Group>,
    expanded: BTreeMap<usize, Details>,
    pub(super) watched: Vec<mods::Watch>,
}
impl Compatibility {
    pub(super) fn new(rows: Vec<Change>) -> Self {
        let groups = Group::build(&rows);
        Self {
            rows,
            groups,
            expanded: BTreeMap::new(),
            watched: vec![],
        }
    }
    pub(super) fn into_rows(self) -> Vec<Change> {
        self.rows
    }
    fn count(&self, kind: Effect) -> usize {
        self.groups
            .iter()
            .find(|g| g.kind == kind)
            .map_or(0, |g| g.indices.len())
    }
    pub(super) fn has(&self, kind: Effect) -> bool {
        self.count(kind) > 0
    }
    pub(super) fn refresh(&mut self) {
        self.expanded.values_mut().for_each(Details::poll)
    }
    fn group_height(&self, ui: &Ui, w: f32, g: &Group) -> f32 {
        if g.collapsed {
            return g.intro();
        }
        g.intro()
            + 5.
            + 48. * g.indices.len() as f32
            + g.indices
                .iter()
                .filter_map(|i| self.expanded.get(i))
                .map(|d| d.height(ui, w - 34.))
                .sum::<f32>()
    }
    pub(super) fn height(&self, ui: &Ui, w: f32) -> f32 {
        if self.groups.is_empty() {
            return 63.;
        }
        self.groups
            .iter()
            .map(|g| self.group_height(ui, w, g) + 12.)
            .sum()
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        hub: &Hub,
        repaint: &Repaint,
        runtime: &Runtime,
        enabled: bool,
    ) -> Result<Option<(mods::Watch, bool)>> {
        let w = area.width();
        let mut y = area.top();
        let mut change = None;
        let mut toggle = None;
        if self.groups.is_empty() {
            glyph(
                ui,
                area.left_center() + vec2(12., 0.),
                Icon::CircleCheck,
                22.,
                GOOD,
            );
            left(
                ui,
                area.left_center() + vec2(35., 0.),
                "No enabled mods need changes.",
                medium(16.),
                GOOD,
            );
            return Ok(None);
        }
        let mut change_group = None;
        for (index, group) in self.groups.iter().enumerate() {
            let r = at(area.left(), y, w, self.group_height(ui, w, group));
            let top = r.top() + group.intro();
            y = r.bottom() + 12.;
            if !ui.is_rect_visible(r) {
                continue;
            }
            if group.heading(ui, r) {
                change_group = Some(index);
            }
            if group.collapsed {
                continue;
            }
            let mut next = top;
            for &i in &group.indices {
                let details = self.expanded.get(&i);
                let extra = details.map_or(0., |d| d.height(ui, w - 34.));
                let rect = at(r.left() + 9., next, w - 18., 44. + extra);
                next = rect.bottom() + 4.;
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                surface(ui, rect, 4, Color32::from_white_alpha(13), Stroke::NONE);
                let control = controls::Row {
                    item: &self.rows[i],
                    i,
                    open: details.is_some(),
                    enabled,
                };
                match control.show(ui, rect, runtime, &self.watched)? {
                    Some(controls::Action::Details) => toggle = Some(i),
                    Some(controls::Action::Watch(target, value)) => change = Some((target, value)),
                    None => (),
                }
                if let Some(details) = details {
                    details.paint(
                        ui,
                        at(
                            rect.left() + 8.,
                            rect.top() + 43.2,
                            rect.width() - 16.,
                            extra - 7.2,
                        ),
                    );
                }
            }
        }
        if let Some(i) = toggle {
            if self.expanded.remove(&i).is_none() {
                self.expanded
                    .insert(i, Details::new(&self.rows[i], hub, repaint));
            }
            ui.ctx().request_repaint();
        }
        if let Some(i) = change_group {
            self.groups[i].collapsed = !self.groups[i].collapsed;
            ui.ctx().request_repaint();
        }
        Ok(change)
    }
    #[cfg(test)]
    pub(super) fn fixture_expand(&mut self, i: usize) {
        self.expanded.insert(i, Details::fixture());
    }
}
