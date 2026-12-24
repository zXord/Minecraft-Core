use super::*;
use crate::catalog::{Hit, PAGE_SIZE, Release as Version};
use egui::{Rect, Stroke};
use lifecycle::{date, panel, right_button, strip, title};

fn menu(ui: &mut Ui, r: Rect, field: &mut String, options: &[(&str, &str)], enabled: bool) {
    let value = options
        .iter()
        .find(|(key, _)| key == field)
        .unwrap_or(&options[0])
        .1;
    let labels = options.iter().map(|(_, label)| *label).collect::<Vec<_>>();
    let response = hit(ui, r, value, enabled);
    surface(
        ui,
        r,
        8,
        NIGHT,
        Stroke::new(
            1_f32,
            if response.hovered() {
                MP_ACCENT
            } else {
                MP_BORDER
            },
        ),
    );
    truncate(
        ui,
        at(r.left() + 15., r.top(), r.width() - 35., r.height()),
        value,
        regular(13.6),
        WHITE,
        Align::Min,
    );
    let c = r.right_center() - vec2(9., 0.);
    ui.painter().add(egui::Shape::line(
        vec![c - vec2(3., 2.), c + vec2(0., 1.), c + vec2(3., -2.)],
        Stroke::new(1.7_f32, WHITE),
    ));
    focus(ui, &response);
    if let Some(i) = option_menu(ui, r, value, &labels, 13.6, &response) {
        *field = options[i].0.to_owned();
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_catalog(&mut self, name: &str) {
        use crate::catalog::{PackDetails, Page};
        let hits = [
            (
                "Alpine Adventure",
                "Explore glaciers, mine crystal caves and build a mountain village.",
            ),
            (
                "Overworld",
                "A lighter survival pack with new biomes and structures.",
            ),
            (
                "Oak Valley",
                "Farming and cooking for a small group of friends.",
            ),
            (
                "The Inventor’s Workshop",
                "Create machines, power a town and explore with friends.",
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (title, description))| Hit {
            project_id: format!("proj{i}"),
            title: title.into(),
            description: description.into(),
            downloads: 211_527 / (i + 1) as u64,
            date_modified: "2026-12-02T10:42:00Z".into(),
            server_side: "required".into(),
            ..Default::default()
        })
        .collect::<Vec<_>>();
        let mut picker = Picker::modpacks(self.pack_side());
        picker.attempted = true;
        picker.filter.page = 1;
        picker.filters_open = name == "pack-filters";
        if name == "pack-project" {
            let hit = hits[0].clone();
            picker.details = Some(Ok(PackDetails {
                title: hit.title.clone(),
                description: hit.description.clone(),
                server_side: hit.server_side.clone(),
                game_versions: vec!["1.21.1".into()],
                loaders: vec!["fabric".into()],
                source_url: Some("https://github.com/example/alpine".into()),
                ..Default::default()
            }));
            let versions = ["2.1-beta", "2.0.2", "2.0.1", "1.9.5"]
                .into_iter()
                .enumerate()
                .map(|(i, n)| Version {
                    kind: "modpack".into(),
                    id: format!("ver{i}"),
                    project: hit.project_id.clone(),
                    number: n.into(),
                    name: format!("Alpine {n}"),
                    channel: if i == 0 { "beta" } else { "release" }.into(),
                    published: format!("2026-12-0{}T10:42:00Z", 5 - i),
                    file: format!("Alpine-{n}.mrpack"),
                    mc: vec!["1.21.1".into()],
                    loaders: vec!["fabric".into()],
                    ..Default::default()
                })
                .collect();
            picker.project = Some((hit, versions));
        }
        picker.result = Some(Page {
            hits,
            total_hits: 46,
        });
        self.pack.picker = picker;
    }
}
fn filters(ui: &mut Ui, picker: &mut Picker, enabled: bool, searching: bool, side: Kind) -> bool {
    let personal = side == Kind::Client;
    let more = picker.filters_open;
    let field_style = Entry {
        fill: DARK,
        border: BORDER,
        px: 16.,
        padding: 12.,
        radius: 9,
        enabled: enabled || searching,
        ..Default::default()
    };
    let top = row(ui, 46.);
    let go = at(top.right() - 122., top.top(), 122., top.height());
    let toggle = go.translate(vec2(-134., 0.));
    let text = at(
        top.left(),
        top.top(),
        toggle.left() - top.left() - 12.,
        top.height(),
    );
    let f = &mut picker.filter;
    let mut submit = false;
    let was = f.clone();
    let response = field_style.text(
        ui,
        text,
        &mut f.search,
        if personal {
            "Search Modrinth for modpacks…"
        } else {
            "Search Modrinth for server modpacks…"
        },
    );
    if pack_button(
        ui,
        toggle,
        if more { "Hide filters" } else { "Filters" },
        false,
        enabled || searching,
    ) {
        picker.filters_open = !more;
    }
    submit |= pack_button(ui, go, "Search", true, enabled || searching)
        || response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if more {
        let names: &[&str] = if personal {
            &["Categories", "Minecraft", "Loader", "Sort"]
        } else {
            &[
                "Categories",
                "Minecraft",
                "Loader",
                "Server support",
                "Sort",
            ]
        };
        let count = if top.width() >= 848. {
            names.len()
        } else {
            names.len().div_ceil(2)
        };
        let w = (top.width() + 12.) / count as f32 - 12.;
        let bounds = row(ui, names.len().div_ceil(count) as f32 * 82.);
        for (i, label) in names.iter().enumerate() {
            let p = bounds.min + vec2((i % count) as f32 * (w + 12.), (i / count) as f32 * 82.);
            left(ui, p + vec2(0., 24.), *label, medium(14.), DIM);
            let r = at(p.x, p.y + 40., w, 40.);
            match i {
                2 => menu(
                    ui,
                    r,
                    &mut f.loader,
                    &[
                        ("", "Any loader"),
                        ("fabric", "Fabric"),
                        ("forge", "Forge"),
                        ("neoforge", "NeoForge"),
                        ("quilt", "Quilt"),
                        ("vanilla", "Vanilla"),
                    ],
                    enabled,
                ),
                3 if !personal => menu(
                    ui,
                    r,
                    &mut f.side,
                    &[
                        ("server", "Compatible"),
                        ("required", "Required"),
                        ("optional", "Optional"),
                        ("unknown", "Unknown"),
                    ],
                    enabled,
                ),
                3 | 4 => menu(
                    ui,
                    r,
                    &mut f.sort,
                    &[("updated", "Recently updated"), ("downloads", "Downloads")],
                    enabled,
                ),
                _ => {
                    let (value, hint) = if i == 0 {
                        (&mut f.categories, "Quests, magic")
                    } else {
                        (&mut f.mc, "Any version")
                    };
                    let edit = field_style.text(ui, r, value, hint);
                    submit |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                }
            }
        }
    }
    let active = !f.mc.is_empty()
        || !f.loader.is_empty()
        || (!personal && f.side != "server")
        || !f.categories.is_empty()
        || f.sort != "updated";
    if active {
        let line = row(ui, 43.);
        let tags = [
            f.mc.as_str(),
            f.loader.as_str(),
            f.side.as_str(),
            f.categories.as_str(),
            f.sort.as_str(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty() && !matches!(*s, "server" | "client" | "updated"))
        .collect::<Vec<_>>()
        .join("  ·  ");
        truncate(
            ui,
            at(line.left(), line.top(), line.width() - 160., 43.),
            &tags,
            medium(15.),
            DIM,
            Align::Min,
        );
        if pack_button(
            ui,
            at(line.right() - 140., line.top() + 7., 140., 34.),
            "Reset filters",
            false,
            enabled,
        ) {
            let search = std::mem::take(&mut f.search);
            *f = Picker::modpacks(side).filter;
            f.search = search;
            submit = true;
        }
    }
    if *f != was {
        picker.result = None;
        picker.error = None;
    }
    submit
}

fn results(ui: &mut Ui, picker: &Picker, enabled: bool) -> (Option<Hit>, Option<usize>) {
    let page = picker.filter.page;
    if let Some(err) = &picker.error {
        let row = row(ui, 58.);
        left(
            ui,
            row.left_center(),
            "Couldn’t load Modrinth",
            medium(18.),
            WARN,
        );
        let retry = pack_button(ui, right_button(row, 118.), "Retry", false, enabled);
        ui.collapsing("Error details", |ui| ui.label(err));
        return (None, retry.then_some(page));
    }
    let Some(result) = &picker.result else {
        let line = row(ui, 54.);
        left(
            ui,
            line.left_center(),
            if enabled {
                "Search by name or leave it blank to browse."
            } else {
                "Searching Modrinth…"
            },
            regular(16.),
            MUTED,
        );
        return (None, None);
    };
    if result.hits.is_empty() {
        let line = row(ui, 54.);
        left(
            ui,
            line.left_center(),
            "No results. Try a different search or filter.",
            regular(16.),
            DIM,
        );
        return (None, None);
    }
    let mut change = None;
    let mut picked = None;
    let total = result.total_hits;
    let pages = total.div_ceil(PAGE_SIZE).clamp(1, 10_000);
    let r = row(ui, 56.);
    left(
        ui,
        r.left_center(),
        format!("{total} modpacks"),
        medium(17.),
        WHITE,
    );
    if pages > 1 {
        end(
            ui,
            r.right_center() - vec2(209., 0.),
            format!("Page {page} of {pages}"),
            regular(15.),
            MUTED,
        );
        if pack_button(
            ui,
            at(r.right() - 192., r.top() + 8., 100., 40.),
            "Previous",
            false,
            enabled && page > 1,
        ) {
            change = Some(page - 1);
        }
        if pack_button(
            ui,
            at(r.right() - 82., r.top() + 8., 82., 40.),
            "Next",
            false,
            enabled && page < pages,
        ) {
            change = Some(page + 1);
        }
    }
    for item in &result.hits {
        let r = row(ui, 106.);
        let area = r.shrink2(vec2(0., 5.));
        if !ui.is_rect_visible(area) {
            continue;
        }
        let b = hit(ui, area, &item.title, enabled).on_hover_text(&item.description);
        surface(
            ui,
            area,
            10,
            if b.hovered() { BUTTON } else { PANEL },
            Stroke::new(1_f32, if b.hovered() { LIGHT } else { BORDER }),
        );
        let icon = at(area.left() + 15., area.top() + 17., 62., 62.);
        if !item
            .icon_url
            .as_deref()
            .is_some_and(|url| thumbnail(ui, icon, url))
        {
            surface(ui, icon, 9, DARK, Stroke::NONE);
            glyph(ui, icon.center(), Icon::Box, 32., LIGHT);
        }
        let x = area.left() + 95.;
        let w = area.width() - 151.;
        truncate(
            ui,
            at(x, area.top() + 9., w, 25.),
            &item.title,
            bold(18.),
            WHITE,
            Align::Min,
        );
        truncate(
            ui,
            at(x, area.top() + 35., w, 24.),
            &item.description,
            regular(15.),
            DIM,
            Align::Min,
        );
        let when = date(&item.date_modified);
        let mut info = format!(
            "{} downloads  ·  Updated {}",
            number(item.downloads),
            when.split(',').next().unwrap_or_default(),
        );
        if picker.filter.side != "client" {
            info.push_str(&format!("  ·  Server support {}", item.server_side));
        }
        truncate(
            ui,
            at(x, area.top() + 61., w, 23.),
            &info,
            regular(14.),
            MUTED,
            Align::Min,
        );
        glyph(
            ui,
            area.right_center() - vec2(28., 0.),
            Icon::ChevronRight,
            23.,
            LIGHT,
        );
        focus(ui, &b);
        if b.clicked() && enabled {
            picked = Some(item.clone());
        }
    }
    (picked, change)
}

fn detail_panels(ui: &mut Ui, details: &crate::catalog::PackDetails, side: Kind) {
    ui.collapsing("Project details", |ui| {
        for (key, items) in [
            ("Minecraft", &details.game_versions),
            ("Loaders", &details.loaders),
        ] {
            if !items.is_empty() {
                ui.label(format!("{key}  ·  {}", items.join(", ")));
            }
        }
        if side == Kind::Server {
            ui.label(format!("Server support  ·  {}", details.server_side));
        }
        if !details.gallery.is_empty() {
            ui.label(format!(
                "{} project images on Modrinth",
                details.gallery.len()
            ));
        }
    });
}

fn version_row(
    ui: &mut Ui,
    v: &Version,
    rt: Option<&Runtime>,
    enabled: bool,
    installed: bool,
) -> bool {
    let mismatch = rt.is_some_and(|r| !v.supports(&r.minecraft_version, &r.loader_family));
    let summary = format!(
        "{}  ·  {}  ·  {}",
        date(&v.published).split(',').next().unwrap_or_default(),
        v.mc.join(", "),
        v.loaders.join(", ")
    );
    let r = row(ui, if mismatch { 95. } else { 72. });
    let b = hit(ui, r, &v.number, enabled && !installed)
        .on_hover_text(format!("{}\n{summary}", v.file));
    surface(
        ui,
        r,
        9,
        tint(DARK, &b),
        Stroke::new(1_f32, if b.hovered() { LIGHT } else { BORDER }),
    );
    let w = r.width() - 163.;
    let p = r.min + vec2(15., 10.);
    truncate(
        ui,
        at(p.x, p.y, w, 26.),
        &v.number,
        medium(17.),
        WHITE,
        Align::Min,
    );
    truncate(
        ui,
        at(p.x, p.y + 26., w, 24.),
        &summary,
        regular(15.),
        DIM,
        Align::Min,
    );
    if mismatch {
        left(
            ui,
            p + vec2(0., 61.),
            "Different Minecraft version or loader",
            regular(14.),
            WARN,
        );
    }
    end(
        ui,
        r.right_center() - vec2(41., 0.),
        if installed { "Installed" } else { &v.channel },
        medium(14.),
        if v.channel == "release" { GOOD } else { WARN },
    );
    if !installed {
        glyph(
            ui,
            r.right_center() - vec2(19., 0.),
            Icon::ChevronRight,
            19.,
            LIGHT,
        );
    }
    focus(ui, &b);
    row(ui, 9.);
    b.clicked() && enabled && !installed
}
impl Desktop {
    pub(super) fn pack_browser(&mut self, ui: &mut Ui) -> Result<Option<Version>> {
        let side = self.pack_side();
        let searching = self
            .task
            .as_ref()
            .is_some_and(|t| t.label == market::SEARCH);
        let enabled = !self.busy();
        let hold = self.pack.picker.remaining();
        if !hold.is_zero() {
            ui.ctx()
                .request_repaint_after(hold.min(Duration::from_secs(1)));
        }
        let enabled = enabled && hold.is_zero();
        let back = row(ui, 44.);
        if scene::back(ui, back, self.browser_back_label(), !self.busy()) {
            self.leave_browser();
            return Ok(None);
        }
        if self.pack.picker.project.is_none() {
            let title = row(ui, 74.);
            glyph(
                ui,
                title.left_center() + vec2(18., 0.),
                Icon::Compass,
                33.,
                WHITE,
            );
            left(
                ui,
                title.left_center() + vec2(48., 0.),
                "Modrinth",
                bold(30.),
                WHITE,
            );
            if !hold.is_zero() {
                end(
                    ui,
                    title.right_center(),
                    format!("Retry in {}s", hold.as_secs() + 1),
                    regular(15.),
                    WARN,
                );
            }
            let picker = &mut self.pack.picker;
            if filters(ui, picker, enabled, searching, side) {
                picker.queued = true;
            }
            let browse = !picker.attempted && self.worker.is_some() && !self.pack.versions;
            if enabled && (picker.queued || browse) {
                picker.queued = false;
                self.pack.versions = false;
                self.market_page(Route::Pack, 1);
            }
            let (choice, page) = results(ui, &self.pack.picker, enabled && !self.busy());
            if let Some(hit) = choice {
                self.market_versions(Route::Pack, hit);
            }
            if let Some(page) = page {
                self.market_page(Route::Pack, page);
            }
            return Ok(None);
        }
        let picker = &self.pack.picker;
        let Some((hit, versions)) = &picker.project else {
            return Ok(None);
        };
        let mut github = None;
        let mut version = None;
        let current = self.pack.current.as_ref();
        let rt = current.map(|p| &p.runtime);
        let current_id = current
            .and_then(|p| p.source.as_ref())
            .and_then(|s| match &s.identity {
                Identity::Modrinth { version_id, .. } => Some(version_id),
                _ => None,
            });
        panel(ui, |ui| {
            let details = picker.details.as_ref().and_then(|r| r.as_ref().ok());
            title(
                ui,
                "Modrinth",
                details.map_or(&hit.title, |d| &d.title),
                details.map_or(&hit.description, |d| &d.description),
                0.,
            );
            ui.add_space(16.);
            if let Some(Err(e)) = &picker.details {
                strip(ui, "Project details unavailable", &format!("{e:#}"));
                ui.add_space(16.);
            }
            if let Some(data) = details {
                detail_panels(ui, data, side);
                if self.pack.switching.is_none()
                    && let Some(url) = &data.source_url
                    && Github::parse(url).is_ok()
                {
                    let button = row(ui, 48.);
                    if pack_button(
                        ui,
                        at(button.left(), button.top(), 249., 42.),
                        "Review linked GitHub releases",
                        false,
                        enabled,
                    ) {
                        github = Some(url.clone());
                    }
                }
            }
            let r = row(ui, 46.);
            left(ui, r.left_center(), "Versions", bold(19.), WHITE);
            {
                let r = row(ui, 38.);
                check(
                    ui,
                    r,
                    &mut self.pack.include_prerelease,
                    "Show prerelease versions",
                    enabled,
                    16.,
                );
            }
            if let Some(error) = &picker.error {
                strip(ui, "Version history unavailable", error);
            } else if versions.is_empty() {
                strip(ui, "", "This project has no published versions.");
            }
            if !versions.is_empty()
                && !self.pack.include_prerelease
                && versions
                    .iter()
                    .all(|v| v.channel != "release" && current_id != Some(&v.id))
            {
                ui.colored_label(
                    WARN,
                    "Only prereleases are available. Show prerelease versions to see them.",
                );
            }
            for item in versions {
                if !self.pack.include_prerelease
                    && item.channel != "release"
                    && current_id != Some(&item.id)
                {
                    continue;
                }
                if self.pack.requested_version.as_ref() == Some(&item.id) {
                    ui.scroll_to_cursor(Some(Align::Center));
                    self.pack.requested_version = None;
                }
                let installed = current_id == Some(&item.id)
                    || self
                        .pack
                        .switching
                        .as_ref()
                        .is_some_and(|s| s.installed(&item.id));
                if version_row(ui, item, rt, enabled, installed) {
                    version = Some(item.clone());
                }
            }
        });
        if self.pack.versions
            && self.pack.switching.is_none()
            && let Some(chosen) = &version
        {
            let previous=versions.iter().find(|v|Some(&v.id)==current_id)
                .context("This version is no longer listed. Use Switch modpack to choose another source.")?;
            self.pack.change = Some(github::change(&previous.published, &chosen.published)?);
        }
        if let Some(url) = github {
            self.pack.mode = 1;
            self.pack.versions = false;
            self.pack.github = Default::default();
            self.pack.github.linked = Some(url.clone());
            self.pack.url = url;
            self.pack.releases.clear();
        }
        Ok(version)
    }
}
