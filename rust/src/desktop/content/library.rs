//! Presentation only. Never reorder the inventory or the update requests:
//! a row may represent two files, and selections refer to their stable key.
use super::*;

pub(super) const SECTION_HEIGHT: f32 = 36.;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Column {
    #[default]
    Name,
    Location,
    Update,
}

#[derive(Clone, Copy, Default)]
pub(super) struct View {
    column: Column,
    reverse: bool,
    pub(super) folded: [bool; 2],
}

impl Listing {
    /// The parent is the one actionable update. Either row can open its
    /// review without offering the library as an independent update.
    pub(super) fn linked_update<'a>(
        &self,
        item: &Item,
        updates: Option<&'a [(Item, Release)]>,
    ) -> Option<&'a (Item, Release)> {
        if item.managed || item.project_id.is_empty() || item.location.kind() != "mod" {
            return None;
        }
        updates?.iter().find(|(parent, release)| {
            parent.enabled
                && release.dependencies.iter().any(|d| {
                    d.dependency_type == "required"
                        && d.project_id.as_ref() == Some(&item.project_id)
                        && d.pin()
                            .is_some_and(|id| id != item.version_id || !item.enabled)
                })
                && (parent.location == item.location
                    || self.items.iter().any(|other| {
                        other.location == item.location && same_entry(other, parent)
                            || other.location == parent.location && same_entry(other, item)
                    }))
        })
    }
}

pub(super) fn linked_button(ui: &mut Ui, slot: Rect, parent: &Item, enabled: bool) -> bool {
    let r = Rect::from_center_size(slot.center(), vec2(slot.width().min(104.), 30.));
    let hint = format!("Review together with {}", parent.name);
    let response = hit(ui, r, &hint, enabled).on_hover_text(hint);
    ActionStyle::Secondary.paint(ui, response, "Linked", Some(Icon::Link), enabled, 12.)
}

impl View {
    /// Shared files have a server-provided state instead of catalog offers.
    pub(super) fn arrange_shared<T>(&self, entries: &mut [&T], pending: impl Fn(&T) -> bool) {
        match self.column {
            Column::Name if self.reverse => entries.reverse(),
            Column::Update => entries.sort_by_key(|entry| pending(entry) == self.reverse),
            _ => (),
        }
    }

    pub(super) fn heading(&mut self, ui: &mut Ui, r: Rect, column: Column, text: &str) {
        let active = self.column == column;
        let reverse = active && !self.reverse;
        let hint = match (column, reverse) {
            (Column::Name, false) => "Sort by name, A to Z",
            (Column::Name, true) => "Sort by name, Z to A",
            (Column::Location, false) => "Group by location, server first",
            (Column::Location, true) => "Reverse location order",
            (Column::Update, false) => "Show available updates first",
            (Column::Update, true) => "Show available updates last",
        };
        let area = r.shrink2(vec2(2., 3.));
        let button = hit(ui, area, hint, true).on_hover_text(hint);
        if button.hovered() {
            surface(ui, area, 6, BUTTON, Stroke::NONE);
        }
        let mut x = r.left() + 6.;
        if column == Column::Update {
            x = r.center().x - (width(ui, text, medium(14.)) + 18.) / 2.;
        }
        let ink = if active || button.hovered() {
            WHITE
        } else {
            DIM
        };
        let label = left(ui, pos2(x, r.center().y), text, medium(14.), ink);
        let center = pos2(label.right() + 11., r.center().y);
        if active {
            glyph(
                ui,
                center,
                if self.reverse {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronUp
                },
                16.,
                CORAL,
            );
        } else {
            glyph(ui, center - vec2(0., 3.5), Icon::ChevronUp, 11., MUTED);
            glyph(ui, center + vec2(0., 3.5), Icon::ChevronDown, 11., MUTED);
        }
        focus(ui, &button);
        if button.clicked() {
            self.column = column;
            self.reverse = reverse;
        }
    }

    /// True on collapse, so the caller can clear any hidden selections.
    pub(super) fn section(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        group: usize,
        label: &str,
        count: usize,
    ) -> bool {
        let folded = &mut self.folded[group];
        let text = format!("{label} ({count})");
        let action = if *folded { "Expand" } else { "Collapse" };
        let button = hit(
            ui,
            r.shrink2(vec2(0., 2.)),
            &format!("{action} {text}"),
            true,
        );
        if button.hovered() {
            surface(ui, button.rect, 6, BUTTON, Stroke::NONE);
        }
        let ink = if button.hovered() { WHITE } else { DIM };
        glyph(
            ui,
            r.left_center() + vec2(16., 0.),
            if *folded {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            17.,
            ink,
        );
        let title = left(ui, r.left_center() + vec2(32., 0.), text, medium(14.5), ink);
        let x = title.right() + 14.;
        rule(ui, x, r.center().y, (r.right() - x - 10.).max(0.), BORDER);
        focus(ui, &button);
        if button.clicked() {
            *folded = !*folded;
            return *folded;
        }
        false
    }

    // The underlying index is already alphabetical. Stable sorts leave ties
    // in that order. Look up each offer once, including grouped copies.
    pub(super) fn arrange(
        &self,
        rows: &mut [&mods::rows::Row],
        split: usize,
        updates: Option<&[(Item, Release)]>,
    ) {
        let (enabled, disabled) = rows.split_at_mut(split);
        let offers = if self.column == Column::Update {
            updates
                .unwrap_or_default()
                .iter()
                .map(|(v, _)| item_key(v))
                .collect::<std::collections::HashSet<_>>()
        } else {
            Default::default()
        };
        for group in [enabled, disabled] {
            match self.column {
                Column::Name if self.reverse => group.reverse(),
                Column::Name => (),
                Column::Location => group.sort_by_key(|r| {
                    if self.reverse {
                        3 - r.category
                    } else {
                        r.category
                    }
                }),
                Column::Update => {
                    group.sort_by_cached_key(|r| offers.contains(&r.key) == self.reverse)
                }
            }
        }
    }
}
