use super::*;

pub(super) const LOCATION_NAMES: [&str; 4] = [
    "Server Only",
    "Client Only",
    "Client & Server",
    "Select location",
];
pub(super) const CATEGORIES: [&str; 4] = ["server-only", "client-only", "both", "unassigned"];

fn counter_width(n: usize) -> f32 {
    match n {
        0 => 0.,
        1..=9 => 20.,
        10..=99 => 24.,
        100..=999 => 31.,
        _ => 39.,
    }
}

pub(in crate::desktop) fn counter(ui: &Ui, center: egui::Pos2, n: usize) {
    if n == 0 {
        return;
    }
    let rect = Rect::from_center_size(center, vec2(counter_width(n), 20.));
    surface(ui, rect, 10, STOP, Stroke::NONE);
    let label = if n > 999 {
        "999+".into()
    } else {
        n.to_string()
    };
    mid(ui, center, label, bold(11.), WHITE);
}

// Category and task are separate. Moving between Shaders and Resource
// Packs keeps a search open, but never carries a pending install with it.
impl Desktop {
    pub(in crate::desktop) fn open_installed(&mut self, location: Location) {
        self.content.pack_tab = false;
        if self.content.location != location {
            self.content = Content {
                location,
                ..Default::default()
            };
        }
        self.content.mode = Mode::Installed;
        self.go(Page::Mods);
    }
    pub(in crate::desktop) fn pack_tabs_bar(&mut self, ui: &mut Ui) -> bool {
        let server = self.kind() == Some(Kind::Server);
        let enabled = !self.busy();
        if self.vanilla_profile() && self.friend.config.personal_pack.is_none() {
            let header = row(ui, 58.);
            let bar = Rect::from_center_size(header.center(), vec2(header.width().min(920.), 44.));
            glyph(
                ui,
                bar.left_center() + vec2(17., 0.),
                Icon::Palette,
                22.,
                CORAL,
            );
            let title = left(
                ui,
                bar.left_center() + vec2(38., 0.),
                "Resource Packs",
                bold(18.),
                WHITE,
            );
            let n = self.tab_update_count(Some(Location::Resources));
            let extra = counter_width(n);
            counter(ui, title.right_center() + vec2(8. + extra / 2., 0.), n);
            let playing = self.hub.active(&self.id());
            let hint = if playing {
                "Close Minecraft to add mods."
            } else {
                "Use a loader for mods and shaders."
            };
            truncate(
                ui,
                at(
                    bar.left() + 186. + extra,
                    bar.top(),
                    (bar.width() - 395. - extra).max(0.),
                    bar.height(),
                ),
                hint,
                regular(15.),
                DIM,
                Align::Min,
            );
            if ActionStyle::Secondary.button(
                ui,
                at(bar.right() - 196., bar.top() + 1., 190., 42.),
                Some(Icon::Blocks),
                "Add mod support",
                enabled && !playing,
                15.,
            ) {
                let result = self.open_mod_support();
                self.handle(result);
                return true;
            }
            return false;
        }
        let choices = [
            (Some(Location::Mods), "Mods", Icon::Blocks),
            (Some(Location::Shaders), "Shaders", Icon::Sparkles),
            (Some(Location::Resources), "Resource Packs", Icon::Palette),
            (None, "Modpack", Icon::Box),
        ];
        let paired = !server && self.friend.managed;
        let choices = if self.vanilla_profile() {
            &choices[2..3]
        } else {
            &choices[..choices.len() - usize::from(!server && !paired)]
        };
        let header = row(ui, 58.);
        let w = (header.width() / choices.len() as f32).min(211.);
        let x = header.center().x - w * choices.len() as f32 * 0.5;
        for (i, &(location, name, icon)) in choices.iter().enumerate() {
            let r = at(x + i as f32 * w + 3., header.top() + 6., w - 6., 45.);
            let chosen = match location {
                None => self.page == Page::Modpack || paired && self.content.pack_tab,
                Some(l) => {
                    self.page == Page::Mods
                        && l == self.content.location
                        && !(paired && self.content.pack_tab)
                }
            };
            let res = hit(ui, r, name, enabled);
            if chosen || res.hovered() {
                surface(
                    ui,
                    r,
                    10,
                    if chosen {
                        BUTTON
                    } else {
                        Color32::from_white_alpha(16)
                    },
                    Stroke::NONE,
                );
            }
            let color = if chosen { CORAL } else { DIM };
            let count = self.tab_update_count(location);
            let badge = counter_width(count);
            let pad = if count > 0 { badge + 8. } else { 0. };
            let mut font = medium(if w < 181. { 15. } else { 17. });
            let mut label = width(ui, name, font.clone());
            if label + pad + 8. > r.width() {
                font = medium(13.);
                label = width(ui, name, font.clone());
            }
            let icon_width = if label + pad + 36. <= r.width() {
                28.
            } else {
                0.
            };
            let p = r.center() - vec2((label + icon_width + pad) * 0.5, 0.);
            if icon_width > 0. {
                glyph(ui, p + vec2(10., 0.), icon, 20., color);
            }
            left(ui, p + vec2(icon_width, 0.), name, font, color);
            if count > 0 {
                counter(
                    ui,
                    p + vec2(icon_width + label + 8. + badge * 0.5, 0.),
                    count,
                );
            }
            focus(ui, &res);
            if res.clicked() && enabled && !chosen {
                if let Some(location) = location {
                    self.content.pack_tab = false;
                    if location != self.content.location {
                        self.content = Content {
                            location,
                            focus_search: self.page == Page::Mods
                                && self.content.mode == Mode::Browse,
                            mode: if self.page == Page::Mods && self.content.mode == Mode::Browse {
                                Mode::Browse
                            } else {
                                Mode::Installed
                            },
                            ..Default::default()
                        };
                    }
                    if self.page == Page::Mods {
                        self.refresh_content();
                    } else {
                        self.go(Page::Mods);
                    }
                } else if paired {
                    self.content.pack_tab = true;
                } else {
                    self.go(Page::Modpack);
                }
                return true;
            }
        }
        false
    }
}

fn mode_tabs(ui: &mut Ui, kind: Location, current: Mode, enabled: bool) -> Mode {
    let all = ["Library", "Browse", "Updates", "Watchlist"];
    let modes = [Mode::Installed, Mode::Browse, Mode::Updates, Mode::Watch];
    let count = if kind == Location::Mods { 4 } else { 3 };
    let selected = modes.iter().position(|m| *m == current).unwrap_or_default();
    let next = tabs(ui, &all[..count], selected.min(count - 1), enabled);
    row(ui, 13.);
    modes[next]
}
/// Keep the file picker and the drop hint together. Dropping anywhere in
/// the library still works after this hint is collapsed.
pub(super) fn drop_zone(
    ui: &mut Ui,
    server: bool,
    location: Location,
    close: &mut bool,
    enabled: bool,
) -> bool {
    if server && *close {
        return false;
    }
    let r = row(ui, 66.);
    let hovering = enabled && ui.input(|i| !i.raw.hovered_files.is_empty());
    surface(
        ui,
        r,
        13,
        if hovering { BUTTON } else { DARK },
        Stroke::new(1_f32, if hovering { CORAL } else { BORDER }),
    );
    let label = format!("Drop .{} files here", location.extension());
    glyph(
        ui,
        r.left_center() + vec2(29., 0.),
        Icon::Upload,
        21.,
        LIGHT,
    );
    left(ui, r.left_center() + vec2(53., 0.), label, medium(16.), DIM);
    if server {
        let button = at(r.right() - 44., r.center().y - 17., 34., 34.);
        let btn = hit(ui, button, "Collapse drop zone", true).on_hover_text("Collapse drop zone");
        glyph(ui, button.center(), Icon::Minus, 19., MUTED);
        focus(ui, &btn);
        if btn.clicked() {
            *close = true;
        }
    }
    let button = at(
        r.right() - if server { 197. } else { 158. },
        r.center().y - 20.,
        146.,
        40.,
    );
    ActionStyle::Secondary.button(
        ui,
        button,
        Some(Icon::FolderOpen),
        "Choose files",
        enabled,
        15.,
    )
}

pub(super) fn empty_library(
    ui: &mut Ui,
    location: Location,
    enabled: bool,
    personal: bool,
) -> (bool, bool) {
    let r = row(ui, 163.);
    let hovering = enabled && ui.input(|i| !i.raw.hovered_files.is_empty());
    surface(
        ui,
        r,
        17,
        if hovering { BUTTON } else { PANEL },
        Stroke::new(1_f32, if hovering { CORAL } else { BORDER }),
    );
    let x = r.left() + 24.;
    let kind = location.title().to_lowercase();
    let mark = match location {
        Location::Shaders => Icon::Sparkles,
        Location::Resources => Icon::Palette,
        _ => Icon::Blocks,
    };
    glyph(ui, pos2(x + 15., r.top() + 45.), mark, 31., LIGHT);
    left(
        ui,
        pos2(x + 53., r.top() + 31.),
        if personal {
            format!("Add your own {kind}")
        } else {
            format!("No {kind} installed")
        },
        bold(22.),
        WHITE,
    );
    left(
        ui,
        pos2(x + 53., r.top() + 63.),
        format!("Drop .{} files here", location.extension()),
        regular(16.),
        DIM,
    );
    let y = r.bottom() - 66.;
    let browse = ActionStyle::Primary.button(
        ui,
        at(x + 53., y, 206., 44.),
        Some(Icon::Compass),
        "Browse Modrinth",
        enabled,
        16.,
    );
    let files = ActionStyle::Secondary.button(
        ui,
        at(x + 271., y, 167., 44.),
        Some(Icon::FolderOpen),
        "Choose files",
        enabled,
        16.,
    );
    (browse, files)
}

impl Desktop {
    pub(super) fn import_picker(&mut self) {
        let location = self.content.location;
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter(location.title(), &[location.extension()])
            .pick_files()
        {
            self.stage_files(paths);
        }
    }
    fn stage_files(&mut self, paths: Vec<PathBuf>) {
        let location = self.content.location;
        if paths.len() > 1000 {
            self.error(anyhow::anyhow!("Choose up to 1,000 files at a time."));
            return;
        }
        for path in &paths {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if location.validate(name).is_err() || !path.is_file() {
                self.error(anyhow::anyhow!(
                    "Choose .{} files for {}.",
                    location.extension(),
                    location.title().to_lowercase()
                ));
                return;
            }
        }
        // A previous Modrinth proposal can have a different installation target.
        self.content.locations.clear();
        self.content.destination = 0;
        self.content.imports = paths;
    }
    fn import_dialog(&mut self, ctx: &Context, server: bool, writable: bool) -> Result<()> {
        let mod_location = server && self.content.location == Location::Mods;
        let warn = server
            && !self.content.data.managed
            && !self.server.config.allow_server_downloads
            && (!mod_location || self.content.destinations().contains(&Location::Shared));
        let h = if mod_location { 336. } else { 284. } + if warn { 34. } else { 0. };
        let (dismiss, (cancel, accept)) =
            overlay(ctx, "import-content", vec2(520., h), 160, |ui, r| {
                surface(ui, r, 9, PANEL, Stroke::new(1_f32, EDGE));
                left(
                    ui,
                    r.left_top() + vec2(24., 33.),
                    "Import files",
                    bold(20.),
                    WHITE,
                );
                let close = close_button(ui, at(r.right() - 49., r.top() + 13., 36., 36.), true);
                rule(ui, r.left(), r.top() + 63., r.width(), EDGE);
                let files = at(r.left() + 24., r.top() + 81., r.width() - 48., 115.);
                scroll_box(ui, files, "dropped-files", |ui| {
                    for file in &self.content.imports {
                        let line = row(ui, 26.);
                        truncate(
                            ui,
                            line,
                            &file.file_name().unwrap_or_default().to_string_lossy(),
                            regular(14.),
                            WHITE,
                            Align::Min,
                        );
                    }
                });
                if mod_location {
                    left(
                        ui,
                        r.left_top() + vec2(24., 226.),
                        "Location",
                        medium(14.4),
                        WHITE,
                    );
                    let current = self.content.destination;
                    let mut names = LOCATION_NAMES;
                    names[3] = "Unassigned";
                    if let Some(i) = select_box(
                        ui,
                        at(r.left() + 136., r.top() + 208., r.width() - 160., 36.),
                        names[current],
                        &names,
                        writable,
                        14.4,
                    ) {
                        self.content.destination = i;
                    }
                }
                if warn {
                    left(
                        ui,
                        r.left_bottom() + vec2(24., -98.),
                        "Players need a Modrinth match or direct downloads.",
                        medium(14.),
                        WARN,
                    );
                }
                rule(ui, r.left(), r.bottom() - 72., r.width(), EDGE);
                let cancel = ActionStyle::Secondary.button(
                    ui,
                    at(r.right() - 220., r.bottom() - 54., 90., 36.),
                    None,
                    "Cancel",
                    true,
                    14.4,
                );
                let import = ActionStyle::Primary.button(
                    ui,
                    at(r.right() - 118., r.bottom() - 54., 94., 36.),
                    None,
                    "Import",
                    writable,
                    14.4,
                );
                (close || cancel, import)
            });
        if dismiss || cancel {
            self.content.imports.clear();
        } else if accept {
            let item = self.selected()?.clone();
            let paths = std::mem::take(&mut self.content.imports);
            let targets = self.content.destinations();
            let names = paths
                .iter()
                .filter_map(|path| path.file_name()?.to_str().map(str::to_lowercase))
                .collect();
            self.run(
                "Importing files",
                move |_, job| {
                    Store::new(&item.root()?, item.kind).import_files(&targets, &paths, &job)
                },
                move |app, ()| {
                    app.refresh_imports(names);
                    app.notify("Files imported.");
                    Ok(())
                },
            );
        }
        Ok(())
    }
    pub(in crate::desktop) fn content_ui(&mut self, ui: &mut Ui) -> Result<()> {
        let server = self.kind() == Some(Kind::Server);
        if server {
            self.imported_matches()?;
        }
        if !server && (self.content.location != Location::Mods || self.friend.managed) {
            self.update_check_tick(ui)?;
        }
        section(ui, 1160., if server { 16. } else { 0. }, |ui| {
            let result = self.manager_body(ui, server);
            row(ui, 38.);
            result
        })
    }
    fn manager_body(&mut self, ui: &mut Ui, server: bool) -> Result<()> {
        let enabled = !self.busy();
        let data = &self.content.data;
        let edits = enabled
            && self.content.checked
            && (server
                || !self.hub.active(&self.id())
                    && (!data.managed || self.friend.managed && data.rt.is_some()));
        let writable = edits && (!server || !data.managed || self.content.location.kind() != "mod");
        if server && data.managed && self.content.location == Location::Mods {
            let msg = "Your modpack controls these mods. Customize to edit them individually.";
            let h =
                lines_height(ui, ui.available_width() - 210., msg, regular(14.4), 21.6).max(36.);
            let box_ = row(ui, h + 24.);
            surface(
                ui,
                box_,
                7,
                rgb(0x2d281d),
                Stroke::new(1_f32, rgb(0x695531)),
            );
            paragraph(
                ui,
                at(box_.left() + 16., box_.top() + 12., box_.width() - 210., h),
                msg,
                regular(14.4),
                rgb(0xfde6aa),
                21.6,
                false,
            );
            if ActionStyle::Secondary.button(
                ui,
                at(box_.right() - 181., box_.center().y - 18., 165., 36.),
                Some(Icon::Wrench),
                "Customize mods",
                enabled,
                14.,
            ) {
                self.go(Page::Modpack);
                return self.review_removal(false);
            }
            row(ui, 12.);
        }
        let mode = mode_tabs(ui, self.content.location, self.content.mode, enabled);
        if mode != self.content.mode {
            self.content.select_mode(mode);
        }
        if !self.content.checked && mode != Mode::Browse {
            let area = row(ui, 68.);
            let loading = self.busy();
            left(
                ui,
                area.left_center(),
                if loading {
                    "Reading files…"
                } else {
                    "Couldn’t read this folder"
                },
                medium(17.),
                DIM,
            );
            if !loading
                && pack_button(
                    ui,
                    at(area.right() - 130., area.center().y - 20., 130., 40.),
                    "Try again",
                    false,
                    true,
                )
            {
                self.refresh_content();
            }
            return Ok(());
        }
        let reviewing = self.content.proposal.is_some();
        let writable = writable && !reviewing;
        let edits = edits && !reviewing;
        if writable
            && mode == Mode::Installed
            && self.content.manual.is_none()
            && self.content.imports.is_empty()
            && !self.downloads.visible()
            && !self.updates.popup
            && !self.preferences.open
            && self.confirm.is_none()
            && !self.sidebar
            && !self.notifications_open
        {
            let dropped = ui.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect::<Vec<_>>()
            });
            if !dropped.is_empty() {
                self.stage_files(dropped);
            }
        }
        match mode {
            Mode::Installed if server => self.server_installed(ui, writable, edits)?,
            Mode::Installed => self.client_installed(ui, writable)?,
            Mode::Browse => self.catalog_browser(ui, server, writable)?,
            Mode::Updates => self.updates_ui(ui, writable, edits)?,
            Mode::Watch => self.watches_ui(ui, edits)?,
        }
        if self.content.manual.is_some() {
            self.manual_matching(ui.ctx(), edits)?;
        }
        if !self.content.imports.is_empty() {
            self.import_dialog(ui.ctx(), server, writable)?;
        }
        if reviewing && self.content.proposal.is_some() {
            self.review_mod(ui.ctx(), server, enabled)?;
        }
        Ok(())
    }
}
