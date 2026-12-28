use super::library::{Column, SECTION_HEIGHT};
use super::manager::{CATEGORIES, LOCATION_NAMES};
use super::*;

const GREEN: Color32 = GOOD;

fn update_status(ui: &mut Ui, status: Rect, checked: bool, unavailable: bool, item: &Item) {
    let area = Rect::from_center_size(status.center(), vec2(67., 18.));
    let (label, color, background) = if !checked || item.managed || item.project_id.is_empty() {
        ("—", STEEL, PANEL)
    } else if unavailable {
        ui.interact(
            area,
            ui.id().with(("no-match", item.location, &item.file)),
            egui::Sense::hover(),
        )
        .on_hover_text("Modrinth has no matching release for this setup. Check the file’s requirements before enabling it.");
        ("No match", WARN, PANEL)
    } else {
        ("Up to date", GREEN, rgb(0x124038))
    };
    surface(ui, area, 3, background, Stroke::NONE);
    mid(ui, area.center(), label, regular(12.), color);
}

/// A divider occupies space before the first disabled row. Scrolling through it
/// must keep that row in the viewport even when the list starts disabled.
fn first_visible(offset: f32, h: f32, split: usize, divider: f32) -> usize {
    let boundary = split as f32 * h;
    let gap = (offset - boundary).clamp(0., divider);
    ((offset - gap) / h).floor().max(0.) as usize
}

#[test]
fn scroll_to_disabled_section_keeps_the_first_visible_row() {
    const DIVIDER: f32 = SECTION_HEIGHT;
    for n in [0, 1, 396] {
        let start = n as f32 * 78.;
        assert_eq!(first_visible(start, 78., n, DIVIDER), n);
        assert_eq!(first_visible(start + DIVIDER - 0.5, 78., n, DIVIDER), n);
        assert_eq!(first_visible(start + DIVIDER + 77., 78., n, DIVIDER), n);
        assert_eq!(first_visible(start + DIVIDER + 78., 78., n, DIVIDER), n + 1);
        assert_eq!(first_visible(start + 78., 78., n, 0.), n + 1);
    }
}

/// Group the server and player copies once per listing. Search the rows by
/// display name or JAR name without lowercasing thousands of strings per frame.
pub(super) struct Index {
    pub(super) rows: Vec<mods::rows::Row>,
    pub(super) duplicates: mods::Duplicates,
    search: Vec<String>,
}

impl Index {
    pub(super) fn matching(&self, filter: &str) -> Vec<&mods::rows::Row> {
        let filter = filter.trim().to_lowercase();
        self.rows
            .iter()
            .zip(&self.search)
            .filter_map(|(row, text)| (filter.is_empty() || text.contains(&filter)).then_some(row))
            .collect()
    }
}

impl Listing {
    pub(super) fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            let rows = mods::rows::library(&self.items);
            let search = rows
                .iter()
                .map(|row| {
                    let item = &self.items[row.index];
                    format!("{}\0{}", item.name, item.file).to_lowercase()
                })
                .collect();
            Index {
                rows,
                search,
                duplicates: mods::duplicates(&self.items),
            }
        })
    }

    pub(super) fn copy_choice(&self, entry: &mods::rows::Row) -> RowAction {
        let choices = entry
            .members
            .iter()
            .filter_map(|i| {
                let members = self.index().duplicates.get(i)?;
                Some(mods::KeepCopy {
                    keep: self.items[*i].clone(),
                    others: members
                        .iter()
                        .filter(|j| *j != i)
                        .map(|j| self.items[*j].clone())
                        .collect(),
                })
            })
            .collect();
        RowAction::Keep(choices)
    }
}

impl Content {
    pub(super) fn related(&self, item: &Item) -> Vec<Item> {
        self.data
            .items
            .iter()
            .filter(|other| same_entry(item, other))
            .cloned()
            .collect()
    }
    #[cfg(test)]
    pub(super) fn rows(&self) -> &[mods::rows::Row] {
        &self.data.index().rows
    }
    fn selected_items(&self) -> impl Iterator<Item = &Item> {
        self.data
            .index()
            .rows
            .iter()
            .filter(|row| self.selected.contains(&row.key))
            .flat_map(|row| row.members.iter().map(|&i| &self.data.items[i]))
    }
}

fn library_action(ui: &mut Ui, rect: Rect, icon: Icon, name: &str, enabled: bool) -> bool {
    let button = hit_id(ui, egui::Id::new(("mod-action", name)), rect, name, enabled);
    ActionStyle::Secondary.paint(ui, button, name, Some(icon), enabled, 14.)
}

impl Desktop {
    pub(in crate::desktop::content) fn library_search(&mut self, ui: &mut Ui, rect: Rect) {
        let name = self.content.location.title();
        let field = Entry {
            border: BORDER,
            fill: BACK,
            radius: 8,
            padding: 11.,
            px: 15.,
            ..Default::default()
        }
        .search(
            ui,
            rect,
            &mut self.content.filter,
            &format!("Search {} ( / )", name.to_lowercase()),
        );
        if field.changed() {
            self.content.library.folded = [false; 2];
            self.content.selected.clear();
        }
        if !self.preferences.open
            && self.confirm.is_none()
            && !self.notifications_open
            && self.content.imports.is_empty()
            && !ui.ctx().wants_keyboard_input()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Slash))
        {
            field.request_focus();
            field.scroll_to_me(None);
        }
    }

    fn mod_toolbar(&mut self, ui: &mut Ui, writable: bool, metadata: bool) -> Result<()> {
        let location = self.content.location;
        let mods = location == Location::Mods;
        let toolbar = row(ui, 48.);
        let y = toolbar.center().y;
        let x = toolbar.left();
        let tools = at(toolbar.right() - 42., y - 20., 42., 40.);
        let mut end = tools.left();
        if self.content.drop_closed && (!self.content.data.managed || !mods) {
            let choose = at(end - 144., y - 20., 135., 40.);
            if ActionStyle::Secondary.button(
                ui,
                choose,
                Some(Icon::FolderOpen),
                "Choose files",
                writable,
                14.,
            ) {
                self.import_picker();
            }
            end = choose.left();
        }
        if mods {
            let scan = at(end - 180., y - 20., 171., 40.);
            if library_action(ui, scan, Icon::ShieldCheck, "Check compatibility", metadata) {
                self.check_mod_requirements()?;
            }
            end = scan.left();
        }
        if self.content.has_projects() {
            let updates = at(end - 177., y - 20., 168., 40.);
            let scanning =
                self.content.update_scan.is_some() || self.server.pending.checking(location);
            let label = if scanning {
                self.short_check_label()
            } else {
                "Check for updates".into()
            };
            if library_action(ui, updates, Icon::RefreshCw, &label, metadata && !scanning) {
                self.check_updates()?;
            }
            end = updates.left();
        }
        let w = end - 9. - x;
        self.library_search(ui, at(x, y - 20., w, 40.));
        let menu = hit_id(
            ui,
            egui::Id::new(("mod-action", "Mod tools")),
            tools,
            "File options",
            true,
        )
        .on_hover_text("File options");
        surface(
            ui,
            tools,
            10,
            tint(BUTTON, &menu),
            Stroke::new(1_f32, BORDER),
        );
        glyph(ui, tools.center(), Icon::SlidersHorizontal, 20., DIM);
        focus(ui, &menu);
        let mut auto = self.auto_updates();
        let mut changed = false;
        egui::Popup::menu(&menu).show(|ui| {
            changed = ui
                .add_enabled(
                    metadata,
                    egui::Checkbox::new(&mut auto, "Auto-check updates"),
                )
                .changed();
            if ui
                .add_enabled(metadata, egui::Button::new("Scan folder"))
                .clicked()
            {
                self.refresh_content();
                ui.close();
            }
            if writable {
                let label = if self.content.drop_closed {
                    "Show drop zone"
                } else {
                    "Collapse drop zone"
                };
                if ui.button(label).clicked() {
                    self.content.drop_closed = !self.content.drop_closed;
                    ui.close();
                }
            }
        });
        if changed {
            self.save_auto_updates(auto)?;
        }
        let count = self.content.selected.len();
        let updates = self.content.updates.as_ref().map_or(0, Vec::len);
        if count > 0 || updates > 1 {
            let controls = row(ui, 44.);
            let y = controls.center().y - 16.;
            if updates > 1
                && ActionStyle::Primary.button(
                    ui,
                    at(controls.left(), y, 153., 32.),
                    None,
                    &format!("Review all ({updates})"),
                    writable,
                    13.,
                )
            {
                self.review_updates()?;
            }
            if count > 0 {
                // The window repaints while the selection is unchanged. Read the
                // process state once and only copy metadata on the actual click.
                let active = writable && self.hub.active(&self.id());
                let mut disable = false;
                let mut can = writable;
                for item in self.content.selected_items() {
                    disable |= item.enabled;
                    can &= !(item.managed || active && item.location == Location::Mods);
                }
                let label = if disable { "Disable" } else { "Enable" };
                if ActionStyle::Stop.button(
                    ui,
                    at(controls.right() - 355., y, 166., 32.),
                    None,
                    &format!("Delete selected ({count})"),
                    can,
                    14.,
                ) {
                    let items = self.content.selected_items().cloned().collect::<Vec<_>>();
                    self.confirm(
                        crate::desktop::Confirmation::Destructive,
                        "Delete Selected",
                        format!("Delete {} selected files?", items.len()),
                        "Delete",
                        move |app| app.edit_items(items, Edit::Delete),
                    );
                } else if ActionStyle::Secondary.button(
                    ui,
                    at(controls.right() - 178., y, 178., 32.),
                    None,
                    &format!("{label} selected ({count})"),
                    can,
                    14.,
                ) {
                    let items = self
                        .content
                        .selected_items()
                        .filter(|r| r.enabled == disable)
                        .cloned()
                        .collect();
                    self.edit_items(items, Edit::Toggle)?;
                }
            }
        }
        if mods {
            self.dependency_results(ui, writable)?;
        }
        row(ui, 12.);
        if writable && drop_zone(ui, true, location, &mut self.content.drop_closed, writable) {
            self.import_picker();
        }
        if !self.content.drop_closed {
            row(ui, 8.);
        }
        Ok(())
    }

    fn download_warning(&mut self, ui: &mut Ui, enabled: bool) {
        let files = &self.content.data.unmatched;
        if files.is_empty() {
            return;
        }
        let title = mods::shared_file_warning(files.len());
        let r = row(ui, 76.);
        surface(ui, r, 10, rgb(0x302718), Stroke::new(1_f32, rgb(0x614728)));
        glyph(
            ui,
            r.left_center() + vec2(25., 0.),
            Icon::TriangleAlert,
            20.,
            WARN,
        );
        left(
            ui,
            r.left_top() + vec2(47., 25.),
            &title,
            medium(15.),
            WHITE,
        );
        let detail = at(r.left() + 47., r.top() + 36., r.width() - 357., 28.);
        left(
            ui,
            detail.left_center(),
            "Players need local copies or direct downloads.",
            regular(14.),
            MUTED,
        );
        ui.interact(detail, ui.id().with("unmatched"), egui::Sense::hover())
            .on_hover_ui(|ui| {
                for &index in files.iter().take(12) {
                    ui.label(&self.content.data.items[index].file);
                }
            });
        let only = self.content.data.show_unmatched;
        if ActionStyle::Quiet.button(
            ui,
            at(r.right() - 299., r.center().y - 19., 104., 38.),
            None,
            if only { "Show all" } else { "Show files" },
            enabled,
            14.,
        ) {
            self.content.data.show_unmatched = !only;
            self.content.filter.clear();
            self.content.selected.clear();
        }
        if ActionStyle::Secondary.button(
            ui,
            at(r.right() - 187., r.center().y - 19., 173., 38.),
            None,
            "Allow downloads…",
            enabled,
            14.,
        ) {
            let id = self.id();
            self.confirm(
                crate::desktop::Confirmation::Standard,
                "Allow direct downloads?",
                "Invited players can download shared files and a saved, paired client pack from this server.",
                "Allow downloads",
                move |app| {
                    ensure!(app.id()==id,"Reopen the server to confirm this change.");
                    app.set_server_downloads(true)?;
                    app.refresh_content();
                    Ok(())
                },
            );
        }
        row(ui, 9.);
    }

    pub(super) fn server_installed(
        &mut self,
        ui: &mut Ui,
        writable: bool,
        metadata: bool,
    ) -> Result<()> {
        let kind = self.content.location;
        if self.content.data.items.is_empty() && !self.content.data.managed && self.content.checked
        {
            let (browse, files) = empty_library(ui, kind, writable, false);
            if browse {
                self.content.select_mode(Mode::Browse);
            } else if files {
                self.import_picker();
            }
            return Ok(());
        }
        self.download_warning(ui, !self.busy());
        self.mod_toolbar(ui, writable, metadata)?;
        let mods = kind == Location::Mods;
        let pack_locations = mods && self.content.data.managed && self.kind() == Some(Kind::Server);
        let shared_asset = !mods && !self.content.data.managed && self.kind() == Some(Kind::Server);
        let mut list = self.content.data.index().matching(&self.content.filter);
        if self.content.data.show_unmatched {
            // Grouped rows can display the server member first. The client
            // member determines whether players need a direct download.
            list.retain(|r| {
                r.members
                    .iter()
                    .any(|i| self.content.data.unmatched.contains(i))
            });
        }
        let suggestion = |row: &mods::rows::Row| {
            if row.category != 3 {
                return None;
            }
            let item = &self.content.data.items[row.index];
            Some((&item.file, item.info.suggested_location?))
        };
        if list.is_empty() {
            let empty = row(ui, 72.);
            let msg = if self.content.filter.trim().is_empty() {
                format!("No {} installed", kind.title().to_lowercase())
            } else {
                "No matching files".into()
            };
            mid(ui, empty.center(), msg, medium(17.), MUTED);
            return Ok(());
        }
        let h = if mods { 78. } else { 68. };
        let max_width = ui.available_width();
        let w = max_width.max(684.);
        // The search result alone determines scroll height. Expanded rows
        // hidden by a filter must not leave an empty tail after the last hit.
        let uniform = self.content.suggestions.is_empty() && self.content.expanded.is_empty();
        let count = list.len();
        let active_count = if mods {
            list.partition_point(|r| self.content.data.items[r.index].enabled)
        } else {
            list.len()
        };
        let disabled_count = count - active_count;
        let running = self.hub.active(&self.id());
        let view = &mut self.content.library;
        if mods {
            view.arrange(&mut list, active_count, self.content.updates.as_deref());
            if view.folded[1] {
                list.truncate(active_count);
            }
            if view.folded[0] {
                list.drain(..active_count);
            }
        }
        let split = if mods && view.folded[0] {
            0
        } else {
            active_count
        };
        let has_suggestions = list[..split].iter().any(|row| suggestion(row).is_some());
        let start = if mods && active_count > 0 {
            SECTION_HEIGHT
        } else {
            0.
        };
        let divider = if disabled_count > 0 {
            SECTION_HEIGHT
        } else {
            0.
        };
        let section_height = |entries: &[&mods::rows::Row]| {
            let mut height = entries.len() as f32 * h;
            if uniform {
                return height;
            }
            for entry in entries {
                if self.content.suggestions.contains_key(&entry.key) {
                    height += 88.;
                }
                if self.content.expanded.contains(&entry.key) {
                    height += 104.;
                }
            }
            height
        };
        let active_height = section_height(&list[..split]);
        let body_height = start + active_height + divider + section_height(&list[split..]);
        let height = body_height + 43. + if w > max_width { 15. } else { 0. };
        let mut event = None;
        let mut answer = None;
        let mut fill = false;
        let mut update = None;
        let area = row(ui, height);
        child(ui, area, "files-list", |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(area));
            ScrollArea::horizontal()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    ui.set_width(w);
                    let columns = if mods {
                        [0.055, 0.275, 0.478, 0.687, 0.724, 0.724, 0.835, 1.]
                    } else {
                        [0.06, 0.316, 0.493, 0.706, 0.706, 0.706, 0.82, 1.]
                    };
                    let cell = |r: Rect, i: usize| {
                        at(
                            r.left() + w * columns[i],
                            r.top(),
                            w * (columns[i + 1] - columns[i]),
                            r.height(),
                        )
                    };
                    let header = row(ui, 43.);
                    let all = !list.is_empty()
                        && list.iter().all(|r| self.content.selected.contains(&r.key));
                    let mut select = all;
                    let mark = check_id(
                        ui,
                        egui::Id::new("installed-select-all"),
                        at(header.left() + 11., header.top(), 27., 43.),
                        &mut select,
                        "",
                        writable && !list.is_empty(),
                        15.,
                    )
                    .on_hover_text("Select all");
                    mark.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Checkbox,
                            writable && !list.is_empty(),
                            select,
                            "Select all",
                        )
                    });
                    if mark.changed() {
                        for r in &list {
                            if all {
                                self.content.selected.remove(&r.key);
                            } else {
                                self.content.selected.insert(r.key.clone());
                            }
                        }
                    }
                    let heading = match kind {
                        Location::Shaders => "Shader Name",
                        Location::Resources => "Resource Pack Name",
                        _ => "Mod Name",
                    };
                    let name = format!("{heading} ({count})");
                    let loc = cell(header, 1);
                    if mods {
                        view.heading(ui, cell(header, 0), Column::Name, &name);
                        view.heading(ui, loc, Column::Location, "Location");
                        view.heading(ui, cell(header, 5), Column::Update, "Update");
                    } else {
                        left(
                            ui,
                            cell(header, 0).left_center() + vec2(10., 0.),
                            name,
                            medium(14.),
                            DIM,
                        );
                        mid(ui, cell(header, 5).center(), "Update", medium(14.), DIM);
                        left(
                            ui,
                            loc.left_center() + vec2(6., 0.),
                            "Location",
                            medium(14.),
                            DIM,
                        );
                    }
                    for (i, label) in [(2, "Current"), (6, "Actions")] {
                        mid(ui, cell(header, i).center(), label, medium(14.), DIM);
                    }
                    let body = row(ui, body_height);
                    let rows_top = body.top() + start;
                    for (group, label, n, y, range) in [
                        (0, "Enabled mods", active_count, body.top(), 0..split),
                        (
                            1,
                            "Disabled mods",
                            disabled_count,
                            rows_top + active_height,
                            split..list.len(),
                        ),
                    ] {
                        if !mods || n == 0 {
                            continue;
                        }
                        let mut section = at(body.left(), y, body.width(), SECTION_HEIGHT);
                        if group == 0 && has_suggestions {
                            let button =
                                at(section.right() - 146., y + 3., 146., SECTION_HEIGHT - 6.);
                            section.max.x = button.left() - 6.;
                            fill = ActionStyle::Secondary.button(
                                ui,
                                button,
                                None,
                                "Use suggestions",
                                writable && !running,
                                13.8,
                            );
                        }
                        if view.section(ui, section, group, label, n) {
                            for entry in &list[range] {
                                self.content.selected.remove(&entry.key);
                            }
                        }
                    }
                    // A typical list has equal-height rows. Jump straight to
                    // the viewport. With an expanded row, walk the offsets but
                    // still only create widgets for visible entries.
                    let first = if uniform {
                        first_visible(ui.clip_rect().top() - rows_top, h, split, divider)
                    } else {
                        0
                    };
                    let mut top =
                        rows_top + first as f32 * h + if first > split { divider } else { 0. };
                    for (idx, entry) in list.iter().enumerate().skip(first) {
                        if top >= ui.clip_rect().bottom() {
                            break;
                        }
                        if idx == split {
                            top += divider;
                        }
                        let pending = self.content.suggestions.contains_key(&entry.key);
                        let r = at(
                            body.left(),
                            top,
                            body.width(),
                            h + if pending { 88. } else { 0. },
                        );
                        let suggestion = at(r.left(), r.top() + h, r.width(), 88.);
                        let open = self.content.expanded.contains(&entry.key);
                        let detail = open.then(|| at(r.left(), r.bottom(), r.width(), 104.));
                        top = detail.unwrap_or(r).bottom();
                        if top <= ui.clip_rect().top() {
                            continue;
                        }
                        // Key auto-generated button IDs to the file, even when
                        // the first visible row changes during a click.
                        let ui = &mut ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(("installed", &entry.key))
                                .max_rect(r.union(detail.unwrap_or(r))),
                        );
                        let item = &self.content.data.items[entry.index];
                        let copies = &self.content.data.index().duplicates;
                        let duplicate = entry.members.iter().any(|i| copies.contains_key(i));
                        let action = writable
                            && !item.managed
                            && (!running || entry.category == 1 || entry.category == 3);
                        let matching = metadata && !item.managed;
                        let mut selected = self.content.selected.contains(&entry.key);
                        let bg = if selected {
                            PRIMARY
                        } else if idx % 2 == 0 {
                            DARK
                        } else {
                            PANEL
                        };
                        surface(ui, r, 6, bg, Stroke::NONE);
                        let accent = [BLUE, GOOD, WARN, BORDER][entry.category];
                        surface(
                            ui,
                            at(r.left(), r.top(), 4., r.height()),
                            0,
                            accent,
                            Stroke::NONE,
                        );
                        let id = ui.id().with(("file", &entry.key));
                        let select = check_id(
                            ui,
                            id.with("select"),
                            at(r.left() + 11., r.top(), 26., h),
                            &mut selected,
                            "",
                            writable,
                            15.,
                        );
                        select.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Checkbox,
                                writable,
                                selected,
                                format!("Select {}", item.name),
                            )
                        });
                        if select.changed() {
                            if selected {
                                self.content.selected.insert(entry.key.clone());
                            } else {
                                self.content.selected.remove(&entry.key);
                            }
                        }
                        let r = at(r.left(), r.top(), r.width(), h);
                        let mut name = cell(r, 0).shrink2(vec2(10., 0.));
                        let inspect = hit_id(ui, id.with("name"), name, &item.file, true)
                            .on_hover_text(&item.file);
                        if mods {
                            mod_icon(ui, at(name.left(), name.center().y - 17., 34., 34.), item);
                            name.min.x += 43.;
                        }
                        let title = item
                            .name
                            .strip_suffix(".jar")
                            .or_else(|| item.name.strip_suffix(".zip"))
                            .unwrap_or(&item.name);
                        let mut text = name;
                        text.set_width(name.width() - 19.);
                        truncate(
                            ui,
                            text.translate(vec2(0., -11.)),
                            title,
                            medium(15.),
                            WHITE,
                            Align::Min,
                        );
                        left(
                            ui,
                            name.left_center() + vec2(0., 12.),
                            if duplicate { "Duplicate" } else if item.enabled { "Enabled" } else { "Disabled" },
                            regular(13.),
                            if duplicate { WARN } else if item.enabled { GREEN } else { MUTED },
                        );
                        glyph(
                            ui,
                            name.right_center() - vec2(7., 0.),
                            if open {
                                Icon::ChevronUp
                            } else {
                                Icon::ChevronDown
                            },
                            16.,
                            MUTED,
                        );
                        let loc = cell(r, 1);
                        if pack_locations && item.location == Location::Mods {
                            let difference = self.content.data.coverage.difference(&item.file, item.bytes, &item.sha256);
                            let changed = difference == Some(true);
                            let p = loc.left_center() + vec2(12., if changed { -11. } else { 0. });
                            left(ui, p, if difference.is_some() { "Both packs" } else { "On server" }, medium(14.), LIGHT);
                            if changed {
                                left(ui, p + vec2(0., 22.), "Files differ", regular(13.), WARN);
                            }
                            ui.interact(loc, id.with("pack-location"), egui::Sense::hover())
                                .on_hover_text(match difference {
                                    Some(true) => "The same filename has different contents. Players get the client pack’s copy.",
                                    Some(false) => "This file is also included in the paired client pack.",
                                    None => "This file is on the server. The paired client pack determines what players download.",
                                });
                        } else if mods {
                            let has_info = matches!(entry.category, 1 | 2)
                                || entry.category == 3 && item.info.suggested_location.is_some();
                            let b = at(
                                loc.left() + 6.,
                                loc.center().y - if has_info { 28. } else { 15. },
                                (loc.width() - 12.).min(177.),
                                30.,
                            );
                            let current = LOCATION_NAMES[entry.category];
                            let change = action && item.enabled;
                            let menu = hit_id(ui, id.with("location"), b, current, change);
                            surface(
                                ui,
                                b,
                                6,
                                DARK,
                                Stroke::new(
                                    1_f32,
                                    if entry.category == 3 { BORDER } else { accent },
                                ),
                            );
                            left(
                                ui,
                                b.left_center() + vec2(8., 0.),
                                current,
                                regular(13.4),
                                if change { WHITE } else { STEEL },
                            );
                            if change {
                                glyph(
                                    ui,
                                    b.right_center() - vec2(13., 0.),
                                    Icon::ChevronDown,
                                    15.,
                                    STEEL,
                                );
                            }
                            if change
                                && let Some(index) =
                                    option_menu(ui, b, current, &LOCATION_NAMES, 12., &menu)
                                && index != entry.category
                            {
                                event = Some(RowAction::Assign(
                                    item.file.clone(),
                                    CATEGORIES[index].into(),
                                ));
                            }
                            if matches!(entry.category, 1 | 2) {
                                let mut required = self
                                    .content
                                    .data
                                    .required
                                    .get(&item.file)
                                    .copied()
                                    .unwrap_or(true);
                                if check(
                                    ui,
                                    at(b.left() + 5., b.bottom() + 2., 101., 24.),
                                    &mut required,
                                    "Required",
                                    metadata && item.enabled,
                                    13.5,
                                )
                                .changed()
                                {
                                    event = Some(RowAction::Required(item.file.clone(), required));
                                }
                            } else if entry.category == 3
                                && let Some(category) = item.info.suggested_location
                            {
                                let suggestion = if category == "client-only" {
                                    "Client"
                                } else {
                                    "Server"
                                };
                                left(
                                    ui,
                                    b.left_bottom() + vec2(0., 14.),
                                    format!("Suggested {suggestion}"),
                                    regular(12.5),
                                    STEEL,
                                );
                            }
                        } else {
                            let y = if shared_asset { -12. } else { 0. };
                            left(
                                ui,
                                loc.left_center() + vec2(6., y),
                                "Client Only",
                                regular(13.),
                                LIGHT,
                            );
                            if shared_asset {
                                let mut required = item.installation.required_asset;
                                if check(
                                    ui,
                                    at(loc.left() + 4., loc.center().y + 1., 102., 24.),
                                    &mut required,
                                    "Required",
                                    metadata && item.enabled,
                                    13.5,
                                ).on_hover_text("Players must download this file to play. They choose whether to turn it on in Minecraft.").changed() {
                                    event = Some(RowAction::AssetRequired(item.clone(), required));
                                }
                            }
                        }
                        let v = cell(r, 2);
                        if let Some(candidate) = self.content.suggestions.get_mut(&entry.key)
                            && let Some(response) = candidate.show(ui, suggestion, matching)
                        {
                            answer = Some((item.clone(), response));
                        }
                        let unmatched = item.project_id.is_empty();
                        let txt = if item.version.is_empty() {
                            "Unknown version"
                        } else {
                            &item.version
                        };
                        if item.matched {
                            let font = egui::FontId::monospace(12.8);
                            let w = (width(ui, txt, font.clone()) + 10.).min(v.width() - 34.);
                            let code =
                                Rect::from_center_size(v.center() - vec2(13., 0.), vec2(w, 21.));
                            surface(ui, code, 3, BUTTON, Stroke::NONE);
                            truncate(
                                ui,
                                code.shrink2(vec2(4., 0.)),
                                txt,
                                font,
                                WHITE,
                                Align::Center,
                            );
                            let reset = at(code.right() + 5., code.top(), 22., 21.);
                            let label = "Reset Modrinth match and search again";
                            let b = hit_id(
                                ui,
                                egui::Id::new(("reset-mod-match", &entry.key)),
                                reset,
                                label,
                                matching,
                            )
                            .on_hover_text(label);
                            if b.hovered() {
                                surface(ui, reset, 3, EDGE, Stroke::NONE);
                            }
                            emoji(ui, reset.center(), "🔄", 12.);
                            focus(ui, &b);
                            if b.clicked() && matching {
                                event = Some(RowAction::ResetMatch(item.clone()));
                            }
                        } else {
                            truncate(
                                ui,
                                v.translate(vec2(0., if unmatched { -12. } else { 0. })),
                                txt,
                                regular(12.8),
                                WHITE,
                                Align::Center,
                            );
                        }
                        if unmatched && self.content.import_matches.searching(&entry.key) {
                            mid(
                                ui,
                                v.center() + vec2(0., 10.),
                                "Checking…",
                                regular(11.2),
                                STEEL,
                            );
                        } else if unmatched {
                            let p = v.center();
                            let x = v.center().x - 66.;
                            if ActionStyle::Secondary.button(
                                ui,
                                at(x, p.y + 3., 57., 27.),
                                Some(Icon::Search),
                                "Auto",
                                matching,
                                12.5,
                            ) {
                                event = Some(RowAction::Identify(item.clone()));
                            }
                            if ActionStyle::Secondary.button(
                                ui,
                                at(x + 61., p.y + 3., 70.5, 27.),
                                Some(Icon::Clipboard),
                                "Manual",
                                matching,
                                12.5,
                            ) {
                                event = Some(RowAction::Match(item.clone()));
                            }
                        }
                        if mods && let Some(warning) = self.content.data.row_warnings.get(&entry.index) {
                            let area = cell(r, 3);
                            glyph(ui, area.center(), Icon::TriangleAlert, 18., WARN);
                            hit_id(ui, id.with("issue"), area, "Compatibility warning", true)
                                .on_hover_text(warning);
                        }
                        let status = cell(r, 5).shrink2(vec2(6., 0.));
                        if duplicate {
                            let can_keep = writable && (!running || !entry.members.iter().any(|i| {
                                copies.contains_key(i) && self.content.data.items[*i].location == Location::Mods
                            }));
                            if ActionStyle::Secondary.button(
                                ui, status.shrink2(vec2(0., (status.height() - 32.) / 2.)),
                                None, "Keep this", can_keep, 12.,
                            ) {
                                event = Some(self.content.data.copy_choice(entry));
                            }
                        } else if let Some((source, release)) = self
                            .content
                            .updates
                            .iter()
                            .flatten()
                            .find(|(v, _)| same_entry(v, item))
                        {
                            let b = at(status.left(), status.center().y - 29., status.width(), 27.);
                            let label = if mods && !item.enabled {
                                format!("↑ {}", release.number)
                            } else {
                                "Update".into()
                            };
                            if ActionStyle::Primary.button(ui, b, None, &label, action, 12.) {
                                update = Some((source.clone(), release.clone()));
                            }
                            if ActionStyle::Secondary.button(
                                ui,
                                b.translate(vec2(0., 31.)),
                                None,
                                "Ignore",
                                matching,
                                11.,
                            ) {
                                event = Some(RowAction::Ignore(
                                    item.file.clone(),
                                    release.id.clone(),
                                    release.number.clone(),
                                ));
                            }
                        } else if let Some(pair) = self
                            .content
                            .data
                            .linked_update(item, self.content.updates.as_deref())
                        {
                            if library::linked_button(ui, status, &pair.0, action) {
                                update = Some(pair.clone());
                            }
                        } else {
                            update_status(
                                ui, status, self.content.updates.is_some(),
                                self.content.unavailable.contains(&item.project_id), item,
                            );
                        }
                        let actions = cell(r, 6).shrink2(vec2(4., 0.));
                        let del = at(actions.right() - 33., r.center().y - 18., 33., 36.);
                        let remove = hit_id(
                            ui,
                            egui::Id::new(("installed-delete", item.location, &item.file)),
                            del,
                            "Delete",
                            action,
                        )
                        .on_hover_text("Delete");
                        if remove.hovered() {
                            surface(ui, del, 7, STOP, Stroke::NONE);
                        }
                        glyph(
                            ui,
                            del.center(),
                            Icon::Trash2,
                            17.,
                            if !action {
                                DULL
                            } else if remove.hovered() {
                                WHITE
                            } else {
                                ERROR
                            },
                        );
                        focus(ui, &remove);
                        if remove.clicked() && action {
                            event = Some(RowAction::Edit(item.clone(), Edit::Delete));
                        }
                        let toggle = at(actions.left(), del.top(), actions.width() - 36., 36.);
                        if ActionStyle::Secondary.button(
                            ui,
                            toggle,
                            None,
                            if item.enabled { "Disable" } else { "Enable" },
                            action,
                            14.,
                        ) {
                            event = Some(RowAction::Edit(item.clone(), Edit::Toggle));
                        }
                        if inspect.clicked() {
                            if open {
                                self.content.expanded.remove(&entry.key);
                            } else {
                                self.content.expanded.insert(entry.key.clone());
                            }
                        }
                        if let Some(body) = detail {
                            surface(ui, body, 0, PANEL, Stroke::NONE);
                            let p = body.left_top() + vec2(20., 16.);
                            left(ui, p, &item.file, medium(13.6), WHITE);
                            let info = format!(
                                "{}   {}   {}",
                                item.info.loader,
                                human_bytes(item.bytes),
                                item.project_id
                            );
                            left(ui, p + vec2(0., 24.), info, regular(13.), STEEL);
                            let mut x = p.x;
                            for (label, what) in [
                                ("Versions", RowAction::Versions(item.clone())),
                                ("Match", RowAction::Match(item.clone())),
                                ("Watch", RowAction::Watch(item.clone())),
                                ("Unignore", RowAction::Unignore(item.file.clone())),
                            ] {
                                if matches!(label, "Versions" | "Watch")
                                    && item.project_id.is_empty()
                                    || label == "Watch" && !mods
                                    || label == "Unignore"
                                        && !self.content.data.ignored.contains_key(&item.file)
                                {
                                    continue;
                                }
                                if ActionStyle::Secondary.button(
                                    ui,
                                    at(x, p.y + 44., 100., 30.),
                                    None,
                                    label,
                                    matching,
                                    13.,
                                ) {
                                    event = Some(what);
                                }
                                x += 110.;
                            }
                        }
                    }
                });
        });
        if fill {
            let suggestions = list[..split]
                .iter()
                .filter_map(|row| suggestion(row))
                .map(|(file, side)| (file.clone(), side.to_owned()))
                .collect::<Vec<_>>();
            let target = self.selected()?.clone();
            self.run(
                "Moving mods",
                move |_, job| {
                    Store::new(&target.root()?, Kind::Server).assign_many(&suggestions, &job)
                },
                |app, ()| {
                    app.refresh_content();
                    Ok(())
                },
            );
        } else if let Some((item, response)) = answer {
            self.resolve_match(item, response)?;
        } else if let Some(op) = event {
            self.handle_row(op)?;
        } else if let Some((item, file)) = update {
            self.review_update(item, file)?;
        }
        Ok(())
    }
}
