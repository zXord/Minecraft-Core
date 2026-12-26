use super::*;
use egui::{Align2, Id, Rect, Stroke, ViewportCommand, pos2};

mod legacy;
mod library;

const CLIENT_DOCK: &[(Page, &str, Icon)] = &[
    (Page::Play, "Play", Icon::Gamepad2),
    (Page::Mods, "Content", Icon::Box),
    (Page::Screenshots, "Screenshots", Icon::Camera),
    (Page::Settings, "Connection", Icon::Network),
];
const STANDALONE_DOCK: &[(Page, &str, Icon)] = &[
    (Page::Play, "Play", Icon::Gamepad2),
    (Page::Mods, "Content", Icon::Box),
    (Page::Screenshots, "Screenshots", Icon::Camera),
    (Page::Settings, "Settings", Icon::UserRound),
];
const SERVER_DOCK: &[(Page, &str, Icon)] = &[
    (Page::Dashboard, "Server", Icon::Server),
    (Page::Players, "Players", Icon::UsersRound),
    (Page::Mods, "Content", Icon::Box),
    (Page::Backups, "Backups", Icon::Database),
];

fn content_meter(
    ui: &Ui,
    center: egui::Pos2,
    progress: &crate::job::Progress,
    button: &egui::Response,
) {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let percent = progress.catalog_percent();
    let radius = if percent.is_some() { 14. } else { 10. };
    ui.painter().circle_filled(center, radius + 1.5, DARK);
    ui.painter()
        .circle_stroke(center, radius, Stroke::new(2_f32, LINE));
    let (start, sweep, tip) = if let Some(value) = percent {
        mid(
            ui,
            center,
            format!("{value}%"),
            bold(if value >= 100 { 10. } else { 11. }),
            WHITE,
        );
        (
            -FRAC_PI_2,
            progress.fraction() * TAU,
            format!(
                "Checking for updates  ·  {} of {} projects\n{}",
                progress.completed, progress.total, progress.label
            ),
        )
    } else {
        ui.ctx().request_repaint_after(Duration::from_millis(55));
        (
            ui.input(|i| (i.time * 4.8) as f32) % TAU,
            TAU * 0.33,
            "Reading your content…".to_owned(),
        )
    };
    if sweep > 0. {
        let points = (0..=32)
            .map(|i| center + egui::Vec2::angled(start + sweep * i as f32 / 32.) * radius)
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(2.5_f32, CORAL)));
    }
    button.clone().on_hover_text(tip);
    ui.ctx().request_repaint_after(Duration::from_millis(120));
}

fn toggle_maximize(ctx: &Context) {
    ctx.send_viewport_cmd(ViewportCommand::Maximized(
        !ctx.input(|i| i.viewport().maximized.unwrap_or(false)),
    ));
}

fn resize_borders(ui: &mut Ui, r: Rect) {
    use egui::{CursorIcon as C, ResizeDirection as D};
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let (x, y, w, h) = (r.left(), r.top(), r.width(), r.height());
    for (i, (area, dir, cursor)) in [
        (at(x + 8., y, w - 16., 4.), D::North, C::ResizeVertical),
        (
            at(x + 8., y + h - 4., w - 16., 4.),
            D::South,
            C::ResizeVertical,
        ),
        (at(x, y + 8., 4., h - 16.), D::West, C::ResizeHorizontal),
        (
            at(x + w - 4., y + 8., 4., h - 16.),
            D::East,
            C::ResizeHorizontal,
        ),
        (at(x, y, 8., 8.), D::NorthWest, C::ResizeNwSe),
        (
            at(x + w - 8., y + h - 8., 8., 8.),
            D::SouthEast,
            C::ResizeNwSe,
        ),
        (at(x + w - 8., y, 8., 8.), D::NorthEast, C::ResizeNeSw),
        (at(x, y + h - 8., 8., 8.), D::SouthWest, C::ResizeNeSw),
    ]
    .into_iter()
    .enumerate()
    {
        let edge = ui
            .interact(area, Id::new(("resize", i)), egui::Sense::drag())
            .on_hover_cursor(cursor);
        if edge.drag_started() {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}

impl Desktop {
    pub(super) fn panel_inset(&self, width: f32) -> f32 {
        let margin = (width * 0.022).clamp(11., 44.);
        // Keep a shared tab strip fixed when its contents change. Give the
        // console and the multi-column management tables a wider reading area.
        let limit = match self.page {
            Page::Dashboard | Page::Players | Page::Backups => 1440.,
            _ => 1220.,
        };
        margin.max((width - limit) * 0.5)
    }

    pub(super) fn interface(&mut self, ctx: &Context) {
        let page = self.page;
        let instance = HOST_TABS.iter().chain(CLIENT_TABS).any(|&(p, _)| p == page);
        let home = matches!(page, Page::Home | Page::Choose | Page::Method);
        let busy = self.busy();
        let recovery = self.recovery.is_some();
        let blocked = instance && self.instance.as_ref().is_some_and(|i| i.blocked);
        let missing = instance && self.folder_unavailable();
        let workspace = instance && !recovery && !blocked && !missing;
        let setup = matches!(
            page,
            Page::Method
                | Page::Standalone
                | Page::ClientSetup
                | Page::Custom
                | Page::Choose
                | Page::PackSetup
                | Page::PersonalPack
        );
        let github = self.github_scene();
        let stage = home
            || github
            || matches!(page, Page::Custom | Page::Standalone | Page::ClientSetup)
            || (page == Page::Dashboard && !self.host_tools)
            || (page == Page::Play && self.play_scene())
            || (page == Page::PackSetup && self.pack.picking_source())
            || (page == Page::PersonalPack
                && (self.pack.picking_source() || self.pack.personal.is_some()));
        let scenic = stage && !recovery && !blocked && !missing;
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BACK))
            .show(ctx, |ui| {
                let screen = ui.max_rect();
                let s = scene::scale(ui);
                let moment = self.sky_moment(ctx);
                let weather = self.landscape(ctx, scenic);
                scene::background(ui, moment, weather);
                let header_height = (93. * s).max(56.);
                // The compact dock keeps the complete file picker in short windows.
                let tall_dock = scenic
                    && screen.height()
                        >= 910. * s
                            + if self.health.summary().is_some() && !self.health.hidden {
                                59.
                            } else {
                                0.
                            };
                let dock_height = if workspace {
                    if tall_dock { 177. * s } else { 104. * s }
                } else {
                    20. * s
                };
                let mut bounds = at(
                    screen.left(),
                    screen.top() + header_height,
                    screen.width(),
                    screen.height() - header_height - dock_height,
                );
                let progress = self.download_strip(ui, bounds);
                bounds.max.y -= if progress > 0. {
                    progress
                } else {
                    self.notice_strip(ui, bounds, !blocked)
                };
                let inset = self.panel_inset(bounds.width());
                let glass = (!scenic).then(|| ui.painter().add(egui::Shape::Noop));
                ui.spacing_mut().item_spacing.y = 0.;
                self.title_bar(ui, screen, workspace, s);
                if workspace {
                    self.dock(ui, screen, tall_dock, s);
                }
                if self.page != page {
                    ctx.request_repaint();
                    return;
                }
                let view = if scenic {
                    bounds
                } else {
                    bounds.shrink2(vec2(inset, 10.))
                };
                let used = child(ui, view, ("workspace", page), |ui| {
                    ui.set_clip_rect(view);
                    ui.set_max_height(view.height());
                    let mut scroll = egui::style::ScrollStyle::floating();
                    scroll.bar_width = 7.;
                    // Leave a visible thumb until the last row fits. The glass
                    // margin keeps the handle clear of file actions.
                    scroll.floating_width = 4.;
                    scroll.dormant_handle_opacity = 0.52;
                    scroll.active_handle_opacity = 0.68;
                    scroll.dormant_background_opacity = 0.18;
                    ui.spacing_mut().scroll = scroll;
                    let key = (
                        "page",
                        page,
                        self.epoch,
                        self.pack.operation_id(),
                        self.host_tools,
                        self.play_panel,
                        scenic,
                        github,
                    );
                    ScrollArea::vertical()
                        .id_salt(key)
                        .max_height(view.height())
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let pad = if scenic { 0. } else { 6. };
                            section(ui, f32::MAX, pad, |ui| {
                                if blocked {
                                    self.startup_banner(ui);
                                    return;
                                }
                                if recovery {
                                    self.recovery_ui(ui);
                                    return;
                                }
                                if missing {
                                    self.missing_folder_ui(ui);
                                    return;
                                }
                                let library = self.kind() == Some(Kind::Server)
                                    || !self.client_content_blocked();
                                if !github
                                    && matches!(page, Page::Modpack | Page::Mods)
                                    && library
                                    && self.pack_tabs_bar(ui)
                                {
                                    return;
                                }
                                let result = if github {
                                    self.github_scene_ui(ui)
                                } else {
                                    match page {
                                        Page::Home
                                        | Page::Choose
                                        | Page::Method
                                        | Page::Custom
                                        | Page::Standalone
                                        | Page::ClientSetup => self.setup_ui(ui),
                                        Page::PackSetup | Page::PersonalPack | Page::Modpack => {
                                            self.pack_ui(ui)
                                        }
                                        Page::Dashboard | Page::Players => self.server_ui(ui),
                                        Page::Backups => self.backups_ui(ui),
                                        Page::Mods if self.kind() == Some(Kind::Client) => {
                                            self.friend_ui(ui)
                                        }
                                        Page::Mods => self.content_ui(ui),
                                        Page::Screenshots => self.screenshots_ui(ui),
                                        Page::Settings if self.kind() == Some(Kind::Server) => {
                                            self.server_ui(ui)
                                        }
                                        Page::Play | Page::Settings => self.friend_ui(ui),
                                    }
                                };
                                self.handle(result)
                            })
                        })
                        .content_size
                        .y
                });
                if let Some(layer) = glass {
                    let mut pane = bounds.shrink2(vec2(inset, 4.));
                    pane.max.y = pane.bottom().min(view.top() + used.ceil().max(42.) + 12.);
                    ui.painter()
                        .set(layer, scene::glass_shape(ui, pane, 20, true));
                }
                resize_borders(ui, screen);
            });
        if self.sidebar {
            self.sidebar(ctx);
        }
        if self.page == page
            && !self.sidebar
            && !self.preferences.open
            && self.confirm.is_none()
            && !self.notifications_open
            && (!busy || self.loading_versions())
            && !self.updates.popup
            && !self.downloads.visible()
            && !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if setup {
                self.back_from_setup();
            } else if page == Page::Modpack {
                self.back_from_pack();
            } else if page == Page::Dashboard {
                self.host_tools = false;
            } else if page == Page::Play {
                self.play_panel = PlayPanel::Home;
            } else if page == Page::Screenshots {
                self.gallery.back();
            } else if page == Page::Settings
                && self.kind() == Some(Kind::Client)
                && matches!(self.profile_tab, ProfileTab::Remove | ProfileTab::Versions)
            {
                if self.profile_tab == ProfileTab::Versions {
                    if let Some(from) = self.setup.mod_support_from {
                        self.close_mod_support(from);
                        return;
                    }
                    self.stop_setup_lookup();
                    self.setup = Default::default();
                }
                self.preferences.delete_files = false;
                self.profile_tab = ProfileTab::Files;
            } else if page == Page::Settings {
                self.go(if self.kind() == Some(Kind::Client) {
                    Page::Play
                } else {
                    Page::Dashboard
                });
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui, r: Rect, instance: bool, s: f32) {
        let y = r.top() + 45. * s;
        let x = r.left() + 60. * s;
        let name = native::TITLE;
        let brand_width = width(ui, name, bold(34. * s));
        let brand = at(x - 9. * s, y - 31. * s, brand_width + 108. * s, 62. * s);
        if !self.profile.data.instances.is_empty() {
            let library = hit_id(
                ui,
                Id::new("sidebar-toggle"),
                brand,
                "Servers and clients",
                true,
            )
            .on_hover_text("Switch or add a profile or server");
            if library.hovered() {
                surface(ui, brand, 12, Color32::from_white_alpha(20), Stroke::NONE);
            }
            glyph(
                ui,
                brand.right_center() - vec2(22. * s, 0.),
                Icon::ChevronDown,
                23. * s,
                DIM,
            );
            focus(ui, &library);
            if library.clicked() {
                self.sidebar = true;
                self.legacy_rows = None;
                self.rename = None;
                self.preferences.delete_files = false;
            }
        }
        style::icons::brand(ui, pos2(x + 19. * s, y), 44. * s);
        left(ui, pos2(x + 51. * s, y), name, bold(34. * s), WHITE);
        let mut edge = r.right() - 21. * s;
        for (label, mark) in [
            ("Close window", Icon::X),
            ("Maximize or restore", Icon::Square),
            ("Minimize", Icon::Minus),
        ] {
            let button = at(edge - 56. * s, y - 28. * s, 56. * s, 56. * s);
            let res = hit_id(ui, Id::new(label), button, label, true).on_hover_text(label);
            if res.hovered() {
                surface(
                    ui,
                    button,
                    9,
                    if matches!(mark, Icon::X) {
                        STOP
                    } else {
                        Color32::from_white_alpha(28)
                    },
                    Stroke::NONE,
                );
            }
            glyph(
                ui,
                button.center(),
                mark,
                if matches!(mark, Icon::Square) {
                    24. * s
                } else {
                    31. * s
                },
                WHITE,
            );
            focus(ui, &res);
            if res.clicked() {
                match mark {
                    Icon::X => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
                    Icon::Minus => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
                    _ => toggle_maximize(ui.ctx()),
                }
            }
            edge = button.left();
        }
        let gear = at(edge - 69. * s, y - 27. * s, 54. * s, 54. * s);
        let res = hit_id(
            ui,
            Id::new("app-settings-button"),
            gear,
            "Open app settings",
            true,
        )
        .on_hover_text("App settings");
        if res.hovered() {
            surface(ui, gear, 9, Color32::from_white_alpha(30), Stroke::NONE);
        }
        glyph(ui, gear.center(), Icon::Settings, 38. * s, WHITE);
        focus(ui, &res);
        if res.clicked() {
            self.open_settings()
        }
        let mut drag_end = gear.left() - 5.;
        if instance {
            let client = self.kind() == Some(Kind::Client);
            let caption = if client {
                self.friend.name().unwrap_or("Profile")
            } else {
                "Server settings"
            };
            let font = medium(25. * s);
            let w = (width(ui, caption, font.clone()) + 116. * s).min(303. * s);
            let profile = at(gear.left() - w - 53. * s, y - 29. * s, w, 58. * s);
            let active = !self.busy() && self.recovery.is_none();
            let resp = hit_id(
                ui,
                Id::new("instance-settings"),
                profile,
                "Settings",
                active,
            )
            .on_hover_text(if client {
                "Profile and client settings"
            } else {
                "Server settings"
            });
            if resp.hovered() {
                surface(ui, profile, 10, Color32::from_white_alpha(22), Stroke::NONE);
            }
            let mark = Rect::from_center_size(
                profile.left_center() + vec2(27. * s, 0.),
                vec2(43., 43.) * s,
            );
            if client {
                scene::avatar(ui, mark, self.friend.avatar());
            } else {
                glyph(ui, mark.center(), Icon::SlidersHorizontal, 31. * s, WHITE);
            }
            truncate(
                ui,
                at(
                    mark.right() + 14. * s,
                    profile.top(),
                    w - 102. * s,
                    profile.height(),
                ),
                caption,
                font,
                WHITE,
                Align::Min,
            );
            glyph(
                ui,
                profile.right_center() - vec2(18. * s, 0.),
                Icon::ChevronDown,
                23. * s,
                WHITE,
            );
            let x = profile.right() + 24. * s;
            ui.painter().vline(
                x,
                y - 14. * s..=y + 14. * s,
                Stroke::new(1_f32, Color32::from_white_alpha(124)),
            );
            focus(ui, &resp);
            if resp.clicked() && active {
                if self.page != Page::Settings {
                    self.go(Page::Settings);
                } else if client {
                    self.preferences.delete_files = false;
                    self.profile_tab = ProfileTab::Connection;
                } else {
                    self.profile_tab = ProfileTab::Overview;
                }
            }
            drag_end = profile.left() - 4.;
        }
        if self.has_app_update() {
            let size = (15.5 * s).clamp(13., 18.);
            let w = (width(ui, "App update", medium(size)) + size * 2.7)
                .min(drag_end - brand.right() - 10.);
            if w > 0. {
                let h = (43. * s).clamp(30., 46.);
                let area = at(drag_end - w - 5., y - h / 2., w, h);
                let enabled = !self.busy() && self.recovery.is_none();
                let res = hit_id(ui, Id::new("launcher-update"), area, "App update", enabled)
                    .on_hover_text("Review the Core Launcher update");
                if ActionStyle::Secondary.paint(
                    ui,
                    res,
                    "App update",
                    Some(Icon::Download),
                    enabled,
                    size,
                ) {
                    self.open_update();
                }
                drag_end = area.left() - 5.;
            }
        }
        let title = at(
            brand.right(),
            r.top() + 4.,
            (drag_end - brand.right()).max(0.),
            75. * s,
        );
        if instance
            && let Some(item) = &self.instance
            && title.width() >= 215. * s
            && !(self.page == Page::Dashboard && !self.host_tools
                || self.page == Page::Play && self.play_scene())
        {
            let p = pos2(title.left() + 20. * s, y);
            ui.painter().vline(
                p.x,
                y - 14. * s..=y + 14. * s,
                Stroke::new(1_f32, Color32::from_white_alpha(110)),
            );
            let role = if item.kind == Kind::Server {
                "Server"
            } else if item.is_standalone() {
                "Profile"
            } else {
                "Client"
            };
            let name = at(p.x + 26. * s, y - 18. * s, title.width() - 70. * s, 36. * s);
            let full = if item.name.trim().eq_ignore_ascii_case(role) {
                role.to_owned()
            } else {
                format!("{role}  ·  {}", item.name)
            };
            let font = medium((21. * s).max(14.));
            let label = if width(ui, &full, font.clone()) <= name.width() {
                &full
            } else {
                &item.name
            };
            truncate(ui, name, label, font, INK, Align::Min);
            ui.interact(name, Id::new("instance-name"), egui::Sense::hover())
                .on_hover_text(full);
        }
        let drag = ui.interact(title, Id::new("window-drag"), egui::Sense::click_and_drag());
        if drag.double_clicked() {
            toggle_maximize(ui.ctx())
        } else if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag)
        }
    }

    fn dock(&mut self, ui: &mut Ui, r: Rect, tall: bool, s: f32) {
        let client = self.kind() == Some(Kind::Client);
        let items = if self.standalone() {
            STANDALONE_DOCK
        } else if client {
            CLIENT_DOCK
        } else {
            SERVER_DOCK
        };
        let h = if tall { 118. * s } else { (78. * s).max(55.) };
        let target = if tall { 158. * s } else { (144. * s).max(108.) };
        let w = (target * items.len() as f32 + 32. * s).min(r.width() - 28.);
        let dock = at(
            r.center().x - w * 0.5,
            r.bottom() - h - if tall { 42. * s } else { 12. * s },
            w,
            h,
        );
        scene::glass(ui, dock, (h * 0.28) as u8);
        let slot = (w - 40. * s) / items.len() as f32;
        let current = match self.page {
            Page::Modpack if !client => Page::Mods,
            Page::Settings if !client => Page::Dashboard,
            p => p,
        };
        let enabled = !self.busy()
            && self.recovery.is_none()
            && !self.instance.as_ref().is_some_and(|i| i.blocked);
        for (i, &(page, label, icon)) in items.iter().enumerate() {
            let item = at(
                dock.left() + 20. * s + slot * i as f32,
                dock.top() + 3.,
                slot,
                h - 6.,
            );
            let selected = current == page;
            let c = if selected { CORAL } else { WHITE };
            let response = hit_id(ui, Id::new(("dock", label)), item, label, enabled);
            let cx = item.center().x;
            if response.hovered() && enabled {
                surface(
                    ui,
                    item.shrink2(vec2(3., 2.)),
                    14,
                    Color32::from_white_alpha(20),
                    Stroke::NONE,
                );
            }
            let icon_size = if tall { 43. * s } else { (27. * s).max(20.) };
            let font_size = if tall { 23. * s } else { (17. * s).max(13.) };
            glyph(ui, pos2(cx, dock.top() + h * 0.32), icon, icon_size, c);
            mid(
                ui,
                pos2(cx, dock.top() + h * 0.66),
                label,
                if selected {
                    bold(font_size)
                } else {
                    medium(font_size)
                },
                c,
            );
            if selected {
                ui.painter()
                    .circle_filled(pos2(cx, dock.top() + h * 0.87), h * 0.049, CORAL);
            }
            if page == Page::Mods {
                let pending = if client {
                    self.client_update_count()
                } else {
                    self.server.pending.count() + self.tab_update_count(None)
                };
                if let Some(progress) = self.content_progress() {
                    let center = pos2(cx + icon_size * 0.5 + 14., dock.top() + (h * 0.26).max(16.));
                    content_meter(ui, center, &progress, &response);
                } else if pending > 0 {
                    let center = pos2(cx + icon_size * 0.74, dock.top() + h * 0.24);
                    content::counter(ui, center, pending);
                }
            }
            focus(ui, &response);
            if response.clicked() && enabled {
                self.navigate_dock(page);
                break;
            }
        }
    }

    fn navigate_dock(&mut self, page: Page) {
        // Dock actions always belong to the selected instance. Changing
        // instances is explicit in the library, even with both roles saved.
        if page == Page::Settings {
            if self.page == Page::Settings {
                self.preferences.delete_files = false;
                self.profile_tab = ProfileTab::Connection;
            } else {
                self.connection_settings();
            }
        } else if page == Page::Mods && self.page != page && self.kind() == Some(Kind::Server) {
            self.open_installed(crate::mods::Location::Mods);
        } else if self.page != page {
            self.go(page);
        } else if page == Page::Dashboard {
            self.host_tools = false;
        } else if page == Page::Play {
            self.play_panel = PlayPanel::Home;
        } else if page == Page::Screenshots {
            self.gallery.back();
        }
    }
}
