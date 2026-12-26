use super::library::{Column, SECTION_HEIGHT, View};
use super::*;
mod local;

fn column_header(ui: &mut Ui, mods: bool, view: &mut View) {
    let r = row(ui, 34.);
    surface(ui, r, 0, DARK, Stroke::NONE);
    let c = Columns::new(r, mods);
    if mods {
        view.heading(ui, c.title, Column::Name, "Mod Name");
        view.heading(ui, c.update, Column::Update, "Update");
        mid(ui, c.status.center(), "Status", medium(14.), DIM);
    } else {
        left(ui, c.title.left_center(), "File", medium(14.), DIM);
        mid(ui, c.update.center(), "Update", medium(14.), DIM);
    }
    for (slot, name) in [(c.version, "Version"), (c.actions, "Actions")] {
        mid(ui, slot.center(), name, medium(14.), DIM);
    }
}

pub(super) struct Controls<'a> {
    pub connected: bool,
    pub enabled: bool,
    pub writable: bool,
    pub location: Location,
    pub retry: Option<Source>,
    pub last: &'a str,
    pub managed: bool,
    pub source: Source,
    pub direct: bool,
}

pub(super) fn connection_message(ui: &mut Ui, loading: bool, enabled: bool) -> bool {
    let r = row(ui, 89.);
    surface(ui, r, 10, PANEL, Stroke::new(1_f32, BORDER));
    let p = r.left_center() + vec2(29., 0.);
    if loading {
        glyph(ui, p, Icon::RefreshCw, 22., DIM);
        left(
            ui,
            p + vec2(25., 0.),
            "Checking server files…",
            medium(17.),
            DIM,
        );
        false
    } else {
        glyph(ui, p, Icon::Network, 23., WARN);
        left(
            ui,
            p + vec2(25., -13.),
            "Server unavailable",
            medium(18.),
            WHITE,
        );
        left(
            ui,
            p + vec2(25., 12.),
            "Check that the host is online.",
            regular(15.),
            MUTED,
        );
        pack_button(
            ui,
            at(r.right() - 191., r.center().y - 21., 174., 42.),
            "Reconnect",
            true,
            enabled,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sources {
    Single,
    Mixed,
    Restricted,
}

impl Table {
    pub(super) fn show(
        &self,
        ui: &mut Ui,
        c: Controls<'_>,
        collapsed: &mut [bool; 3],
        views: &mut [View; 3],
        error: Option<&str>,
    ) -> Option<Event> {
        if !c.connected {
            return (connection_message(ui, false, c.enabled) && c.enabled)
                .then_some(Event::Refresh);
        }
        let mut requested = None;
        let r = row(ui, 58.);
        surface(ui, r, 10, DARK, Stroke::new(1_f32, BORDER));
        let direct = self.groups.iter().map(|g| g.server_only).sum::<usize>();
        let local = self.groups.iter().map(|g| g.local).sum::<usize>();
        let total: usize = self.groups.iter().map(|g| g.requests.len()).sum();
        let files = friend::Files {
            direct,
            catalog: total - local - direct,
        };
        let sources = if !c.direct && direct > 0 {
            Sources::Restricted
        } else if c.source == Source::Modrinth && direct > 0 && files.catalog > 0 {
            Sources::Mixed
        } else {
            Sources::Single
        };
        let switch = c.direct && !c.managed && error.is_none() && files.catalog > 0;
        let extra = if switch { 181. } else { 0. };
        let info = at(
            r.left() + 16.,
            r.top(),
            r.width() - 160. - extra,
            r.height(),
        );
        let (icon, color, text) = if c.managed {
            (
                Icon::LockKeyhole,
                LIGHT,
                "Your modpack manages these files.".to_owned(),
            )
        } else if let Some(reason) = error {
            (Icon::TriangleAlert, WARN, reason.to_owned())
        } else if self.groups.iter().all(|g| g.items.is_empty()) {
            (
                Icon::Server,
                DIM,
                format!(
                    "No {} shared by this server",
                    c.location.title().to_lowercase()
                ),
            )
        } else if let Some(changes) = &self.repairs {
            let n = changes.repairs();
            (
                Icon::Info,
                WARN,
                if n == 1 {
                    "One older server copy is still active".into()
                } else {
                    format!("{n} older server copies are still active")
                },
            )
        } else if total == 0 {
            if self
                .groups
                .iter()
                .flat_map(|g| &g.items)
                .any(|item| item.state == State::Withdrawn)
            {
                (
                    Icon::Info,
                    WARN,
                    "Some files are no longer shared".to_owned(),
                )
            } else {
                (
                    Icon::CircleCheck,
                    GOOD,
                    "Shared files are up to date".to_owned(),
                )
            }
        } else {
            if sources == Sources::Restricted {
                (Icon::TriangleAlert, WARN, files.origin(c.source, c.direct))
            } else if files.total() == 0 {
                (Icon::Info, GOOD, "Enable installed files".into())
            } else {
                (Icon::Download, GOOD, files.origin(c.source, c.direct))
            }
        };
        glyph(ui, info.left_center() + vec2(9., 0.), icon, 20., color);
        let slot = at(
            info.left() + 33.,
            info.top(),
            info.width() - 33.,
            info.height(),
        );
        let text_width = width(ui, &text, medium(16.));
        truncate(
            ui,
            slot,
            &text,
            medium(16.),
            if color == WARN { WARN } else { WHITE },
            Align::Min,
        );
        if text_width > slot.width() {
            ui.interact(info, ui.id().with("sync-note"), egui::Sense::hover())
                .on_hover_text(&text);
        }
        if !c.last.is_empty() && error.is_none() {
            let time = format!("Checked {}", c.last);
            if text_width + width(ui, &time, regular(14.)) + 20. < slot.width() {
                end(ui, info.right_center(), time, regular(14.), MUTED);
            }
        }
        if switch
            && ActionStyle::Quiet.button(
                ui,
                at(r.right() - 309., r.center().y - 19., 178., 38.),
                None,
                friend::switch_label(c.source),
                c.enabled,
                14.5,
            )
        {
            requested = Some(Event::Switch);
        }
        if pack_button(
            ui,
            at(r.right() - 121., r.center().y - 19., 109., 38.),
            "Refresh",
            false,
            c.enabled,
        ) {
            requested = Some(Event::Refresh);
        }
        let on = c.writable && c.connected;
        if self.repairs.is_some() && !c.managed && error.is_none() {
            let repair = row(ui, 51.);
            if pack_button(
                ui,
                at(repair.left(), repair.top() + 6., 175., 39.),
                "Review older copies",
                true,
                on,
            ) {
                return Some(Event::Repair);
            }
            truncate(
                ui,
                at(
                    repair.left() + 190.,
                    repair.top(),
                    (repair.width() - 195.).max(0.),
                    repair.height(),
                ),
                "Keep the current server files.",
                regular(14.),
                DIM,
                Align::Min,
            );
        }
        if let Some(source) = c.retry {
            let r = row(ui, 57.);
            left(
                ui,
                r.left_center() + vec2(14., 0.),
                if source == Source::Server {
                    "Modrinth download failed."
                } else {
                    "Download from your server failed."
                },
                medium(16.),
                WARN,
            );
            if pack_button(
                ui,
                at(r.right() - 186., r.center().y - 20., 178., 40.),
                &format!("Try {}", source.label()),
                true,
                on,
            ) {
                return Some(Event::Retry);
            }
        }
        for section in [Section::Required, Section::Optional, Section::Unshared] {
            let i = section as usize;
            let group = &self.groups[i];
            if group.items.is_empty() {
                continue;
            }
            if let Some(event) =
                group.show(ui, &c, section, &mut collapsed[i], &mut views[i], sources)
            {
                requested = Some(event);
            }
        }
        requested
    }
}

impl Group {
    fn show(
        &self,
        ui: &mut Ui,
        controls: &Controls<'_>,
        section: Section,
        collapsed: &mut bool,
        view: &mut View,
        sources: Sources,
    ) -> Option<Event> {
        let location = controls.location;
        let on = controls.writable && controls.connected;
        let mods = location == Location::Mods;
        let required = section == Section::Required;
        let label = match section {
            Section::Unshared => "No longer shared".into(),
            Section::Required => format!("Required {}", location.title()),
            Section::Optional => format!("Optional {}", location.title()),
        };
        let count = self.items.len();
        let limited = sources == Sources::Restricted && self.server_only > 0;
        let needs = self.requests.len() - if limited { self.server_only } else { 0 };
        row(ui, 14.);
        let header = row(ui, 60.);
        surface(ui, header, 9, PANEL, Stroke::NONE);
        let title = left(
            ui,
            header.left_center() + vec2(16., 0.),
            label,
            medium(17.),
            WHITE,
        );
        let mut event = None;
        let right = header.right() - 13.;
        let show = at(right - 102., header.center().y - 18., 102., 36.);
        toggle(ui, show, collapsed);
        let mut end = show.left() - 10.;
        if needs > 0 && (count > 1 || *collapsed) {
            let button = at(end - 212., header.center().y - 19., 212., 38.);
            let verb = if self.missing == 0 {
                "Update"
            } else if self.updates == 0 {
                "Download"
            } else {
                "Sync"
            };
            let group = if limited {
                "available"
            } else if required {
                "required"
            } else {
                "optional"
            };
            let text = format!("{verb} {group} ({needs})");
            if pack_button(ui, button, &text, required, on) {
                event = Some(Event::Apply(
                    SharedAction::DownloadOrUpdate,
                    if limited {
                        self.items
                            .iter()
                            .filter(|item| {
                                (item.catalog || item.restore)
                                    && matches!(item.state, State::Missing | State::Update)
                            })
                            .map(|v| v.file.clone())
                            .collect()
                    } else {
                        self.requests.clone()
                    },
                ));
            }
            end = button.left() - 8.;
        }
        let note = match (self.missing, self.updates) {
            (0, 0) if count == 1 => "1 file".into(),
            (0, 0) => format!("{count} files"),
            (new, 0) => format!("{new} new"),
            (0, 1) => "1 update".into(),
            (0, n) => format!("{n} updates"),
            (new, 1) => format!("{new} new, 1 update"),
            (new, n) => format!("{new} new, {n} updates"),
        };
        if title.right() + width(ui, &note, regular(14.)) + 20. < end {
            left(
                ui,
                title.right_center() + vec2(14., 0.),
                note,
                regular(14.),
                MUTED,
            );
        }
        if !*collapsed {
            column_header(ui, mods, view);
            let split = self.items.partition_point(|v| v.state != State::Disabled);
            let mut rows = self.items.iter().collect::<Vec<_>>();
            let (active, disabled) = rows.split_at_mut(split);
            for (i, rows) in [active, disabled].into_iter().enumerate() {
                if rows.is_empty() {
                    continue;
                }
                // Required and Optional already have a show/hide control.
                // Add subheadings only when there are disabled copies.
                if mods && split < self.items.len() {
                    let label = if i == 1 {
                        "Disabled mods"
                    } else if self.missing > 0 {
                        "Available mods"
                    } else {
                        "Enabled mods"
                    };
                    let r = row(ui, SECTION_HEIGHT);
                    view.section(ui, r, i, label, rows.len());
                    if view.folded[i] {
                        continue;
                    }
                }
                view.arrange_shared(rows, |item| item.state == State::Update);
                for item in rows {
                    if let Some(op) = item.show(ui, mods, section, on, sources) {
                        event = Some(Event::Apply(op, vec![item.file.clone()]));
                    }
                }
            }
        }
        event
    }
}

struct Columns {
    title: Rect,
    status: Rect,
    version: Rect,
    update: Rect,
    actions: Rect,
}
impl Columns {
    fn new(r: Rect, mods: bool) -> Self {
        let scale = (r.width() / 715.).min(1.);
        let a = if mods { 158. } else { 152. } * scale;
        let v = if mods { 112. } else { 152. } * scale;
        let s = if mods { 92. } else { 0. } * scale;
        let slot = |offset, w| at(r.right() - offset, r.top(), w, r.height());
        let fixed = a + 2. * v + s;
        Self {
            title: at(r.left() + 14., r.top(), r.width() - fixed - 22., r.height()),
            status: slot(fixed, s),
            version: slot(a + 2. * v, v),
            update: slot(a + v, v),
            actions: slot(a, a),
        }
    }
}

fn tag(ui: &Ui, slot: Rect, label: &str, color: Color32) {
    truncate(
        ui,
        slot.shrink2(vec2(4., 0.)),
        label,
        regular(13.5),
        color,
        Align::Center,
    );
}

fn remove_button(ui: &mut Ui, id: egui::Id, area: Rect, on: bool) -> bool {
    let b = hit_id(ui, id, area, "Remove", on).on_hover_text("Remove");
    if b.hovered() {
        surface(ui, area, 7, STOP, Stroke::NONE);
    }
    glyph(
        ui,
        area.center(),
        Icon::Trash2,
        17.,
        if !on {
            DULL
        } else if b.hovered() {
            WHITE
        } else {
            ERROR
        },
    );
    focus(ui, &b);
    on && b.clicked()
}

impl EntryRow {
    fn show(
        &self,
        ui: &mut Ui,
        mods: bool,
        section: Section,
        on: bool,
        sources: Sources,
    ) -> Option<SharedAction> {
        let r = row(ui, 53.);
        let mut action = None;
        if ui.is_rect_visible(r) {
            let c = Columns::new(r, mods);
            surface(
                ui,
                r,
                0,
                if ui.rect_contains_pointer(r) {
                    BUTTON
                } else {
                    PANEL
                },
                Stroke::NONE,
            );
            rule(ui, r.left(), r.bottom() - 1., r.width(), BORDER);
            let name = if mods { &self.title } else { &self.file };
            ui.interact(
                c.title,
                ui.id().with(("remote-name", &self.file)),
                egui::Sense::hover(),
            )
            .on_hover_text(&self.file);
            let blocked = sources == Sources::Restricted
                && !self.catalog
                && !self.restore
                && matches!(self.state, State::Missing | State::Update);
            if sources != Sources::Single && matches!(self.state, State::Missing | State::Update) {
                let slot = c.title.translate(vec2(0., -9.));
                truncate(ui, slot, name, medium(15.), WHITE, Align::Min);
                left(
                    ui,
                    c.title.left_center() + vec2(0., 11.),
                    if blocked {
                        "No Modrinth match"
                    } else if self.restore {
                        "This PC"
                    } else if self.catalog {
                        "Modrinth"
                    } else {
                        "Server only"
                    },
                    regular(13.),
                    LIGHT,
                );
            } else {
                truncate(ui, c.title, name, medium(15.), WHITE, Align::Min);
            }
            if mods {
                let (label, tint) = match self.state {
                    State::Missing => ("Missing", WARN),
                    State::Update => ("Update", WARN),
                    State::Disabled => ("Disabled", STEEL),
                    State::Withdrawn => ("Withdrawn", WARN),
                    State::Needed => ("Dependency", LIGHT),
                    State::Previous => ("Imported", LIGHT),
                    State::Installed => ("Installed", GOOD),
                };
                tag(ui, c.status, label, tint);
            }
            tag(
                ui,
                c.version,
                if self.version.is_empty() {
                    "—"
                } else {
                    &self.version
                },
                DIM,
            );
            let status = match self.state {
                State::Update if blocked => Some(("Ask host", WARN)),
                State::Update => {
                    if ActionStyle::Secondary.button(
                        ui,
                        c.update.shrink2(vec2(5., 9.)),
                        None,
                        if self.restore { "Enable" } else { "Update" },
                        on && self.owned,
                        14.,
                    ) {
                        action = Some(SharedAction::DownloadOrUpdate);
                    }
                    None
                }
                State::Missing if !mods => Some(("Missing", WARN)),
                State::Withdrawn if mods => Some(("To disable", WARN)),
                State::Withdrawn => Some(("To remove", WARN)),
                State::Disabled if section == Section::Unshared => Some(("—", MUTED)),
                State::Missing | State::Needed | State::Previous => Some(("—", MUTED)),
                _ => Some(("Up to date", GOOD)),
            };
            if let Some((text, color)) = status {
                tag(ui, c.update, text, color);
            }
            if blocked && self.state == State::Missing {
                tag(ui, c.actions, "Ask host", WARN);
                ui.interact(
                    c.actions,
                    ui.id().with(("unavailable", &self.file)),
                    egui::Sense::hover(),
                )
                .on_hover_text(
                    "Ask the host to allow direct downloads or match this file on Modrinth.",
                );
            } else if let Some(next) = self.actions(ui, c.actions, mods, section, on) {
                action = Some(next);
            }
        }
        if let Some(message) = &self.dependency {
            let note = line(ui, 33.);
            truncate(
                ui,
                note.shrink2(vec2(12., 0.)),
                message,
                regular(14.),
                LIGHT,
                Align::Min,
            );
        }
        action
    }
    fn actions(
        &self,
        ui: &mut Ui,
        slot: Rect,
        mods: bool,
        section: Section,
        on: bool,
    ) -> Option<SharedAction> {
        let button = slot.shrink2(vec2(10., 9.));
        match self.state {
            State::Missing => ActionStyle::Secondary
                .button(ui, button, None, "Download", on, 14.)
                .then_some(SharedAction::Download),
            State::Withdrawn if !mods => ActionStyle::Stop
                .button(ui, button, None, "Remove", on, 14.)
                .then_some(SharedAction::Remove),
            _ if section == Section::Unshared && mods => {
                let mut keep = button;
                if self.state == State::Withdrawn {
                    let remove = at(button.right() - 34., button.top(), 34., button.height());
                    keep.max.x = remove.left() - 5.;
                    if remove_button(
                        ui,
                        ui.id().with(("remove-withdrawn", &self.file)),
                        remove,
                        on,
                    ) {
                        return Some(SharedAction::Remove);
                    }
                }
                ui.interact(
                    keep,
                    ui.id().with(("keep-unshared", &self.file)),
                    egui::Sense::hover(),
                )
                .on_hover_text("Move to My Mods without changing whether it is enabled.");
                ActionStyle::Secondary
                    .button(ui, keep, None, "Keep", on, 14.)
                    .then_some(SharedAction::Keep)
            }
            _ if section == Section::Required => {
                let res = ui.interact(
                    slot,
                    ui.id().with(("required", &self.file)),
                    egui::Sense::hover(),
                );
                res.on_hover_text("Required by this server");
                glyph(ui, slot.center(), Icon::LockKeyhole, 18., MUTED);
                None
            }
            _ => {
                let mut del = button;
                if mods {
                    let off = self.state == State::Disabled;
                    del.min.x = del.right() - 34.;
                    let toggle = at(
                        button.left(),
                        button.top(),
                        button.width() - 39.,
                        button.height(),
                    );
                    if ActionStyle::Secondary.button(
                        ui,
                        toggle,
                        None,
                        if off { "Enable" } else { "Disable" },
                        on && self.owned,
                        14.,
                    ) {
                        return Some(if off {
                            SharedAction::Enable
                        } else {
                            SharedAction::Disable
                        });
                    }
                }
                remove_button(
                    ui,
                    ui.id().with(("remove-shared", &self.file)),
                    del,
                    on && self.owned,
                )
                .then_some(SharedAction::Remove)
            }
        }
    }
}
