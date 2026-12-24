use super::*;

const ACCENT: Color32 = LIGHT;
const GREEN: Color32 = GOOD;
const SHEET: Color32 = PANEL;

pub(in crate::desktop::content) struct Manual {
    item: Item,
    loader: String,
    query: String,
    due: Option<Instant>,
    results: Vec<Hit>,
    search: Option<Lookup<Vec<Hit>>>,
    project: Option<String>,
    versions: Vec<Release>,
    loading: Option<Lookup<Vec<Release>>>,
    selected: Option<usize>,
    failure: Option<String>,
}

impl Manual {
    pub(in crate::desktop::content) fn new(item: Item, loader: String) -> Self {
        Self {
            query: query_name(&item),
            loader,
            item,
            due: Some(Instant::now()),
            results: vec![],
            search: None,
            project: None,
            versions: vec![],
            loading: None,
            selected: None,
            failure: None,
        }
    }
    fn reset(&mut self) {
        self.search = None;
        self.project = None;
        self.loading = None;
        self.versions.clear();
        self.selected = None;
        self.failure = None;
        self.results.clear();
    }
    fn tick(&mut self, app: &Desktop, ctx: &Context) {
        if let Some(due) = self.due {
            if due > Instant::now() {
                ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
            } else {
                self.due = None;
                if !self.query.trim().is_empty() && app.worker.is_some() {
                    let kind = self.item.location.kind();
                    let loader = self.loader.clone();
                    let query = self.query.trim().to_owned();
                    self.search = Some(Lookup::spawn(app, move |web| {
                        search(web, kind, &loader, &query)
                    }));
                }
            }
        }
        if let Some(result) = Lookup::poll(&mut self.search) {
            match result {
                Ok(hits) => self.results = hits,
                Err(e) => self.failure = Some(e.to_string()),
            }
        }
        if let Some(result) = Lookup::poll(&mut self.loading) {
            match result {
                Ok(mut versions) => {
                    versions.retain(|r| Some(&r.project) == self.project.as_ref());
                    versions.truncate(10);
                    let mut exact = versions.iter().enumerate().filter(|(_, file)| {
                        !self.item.version.is_empty()
                            && version_name(file).eq_ignore_ascii_case(&self.item.version)
                    });
                    self.selected = exact
                        .next()
                        .map(|(i, _)| i)
                        .filter(|_| exact.next().is_none());
                    self.versions = versions;
                }
                Err(e) => self.failure = Some(e.to_string()),
            }
        }
    }

    fn select(&mut self, app: &Desktop, id: String) {
        self.project = Some(id.clone());
        self.versions.clear();
        self.selected = None;
        self.failure = None;
        let kind = self.item.location.kind();
        let loader = self.loader.clone();
        self.loading = app.worker.as_ref().map(|_| {
            Lookup::spawn(app, move |web| {
                catalog::versions(web, &id, kind, "", &loader)
            })
        });
    }
}

fn downloads(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

fn choice(ui: &mut Ui, hit: &Hit, selected: bool, enabled: bool) -> bool {
    let h = lines_height(
        ui,
        ui.available_width() - 114.,
        &hit.description,
        regular(13.),
        19.5,
    )
    .clamp(19.5, 39.);
    let r = row(ui, 78. + h);
    let response = hit_id(
        ui,
        ui.id().with(&hit.project_id),
        r,
        &format!("Select {} by {}", hit.title, hit.author),
        enabled,
    );
    let (fill, edge) = if selected {
        (BUTTON, CORAL)
    } else if response.hovered() {
        (BUTTON, ACCENT)
    } else {
        (SHEET, BORDER)
    };
    surface(ui, r, 11, fill, Stroke::new(1_f32, edge));
    let icon = Rect::from_center_size(r.left_center() + vec2(33., 0.), vec2(40., 40.));
    if !hit
        .icon_url
        .as_ref()
        .is_some_and(|url| thumbnail(ui, icon, url))
    {
        surface(ui, icon, 6, BORDER, Stroke::NONE);
        emoji(ui, icon.center(), "📦", 20.);
    }
    let x = r.left() + 65.;
    let y = r.top() + 13.;
    let w = r.width() - 114.;
    truncate(
        ui,
        at(x, y, w, 24.),
        &hit.title,
        bold(16.),
        WHITE,
        Align::Min,
    );
    let description = at(x, y + 28., w, h);
    ui.scope(|ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(description));
        paragraph(
            ui,
            description,
            &hit.description,
            regular(13.),
            TEXT,
            19.5,
            false,
        );
    });
    let mut p = x;
    let categories = hit
        .categories
        .iter()
        .take(2)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    for (s, c) in [
        (format!("by {}", hit.author), ACCENT),
        (format!("{} downloads", downloads(hit.downloads)), GREEN),
        (categories, WARN),
    ] {
        if p >= x + w {
            break;
        }
        truncate(
            ui,
            at(p, r.bottom() - 31., x + w - p, 18.),
            &s,
            regular(12.),
            c,
            Align::Min,
        );
        p += width(ui, &s, regular(12.)) + 12.;
    }
    if selected {
        glyph(
            ui,
            r.right_center() - vec2(25., 0.),
            Icon::CircleCheck,
            20.,
            CORAL,
        );
    }
    focus(ui, &response);
    enabled && response.clicked()
}

fn version_label(v: &Release) -> String {
    let mut parts = vec![version_name(v)];
    if !matches!(v.channel.as_str(), "" | "release") {
        parts.push(&v.channel);
    }
    if let Some(date) = v.published.split('T').next().filter(|s| !s.is_empty()) {
        parts.push(date);
    }
    parts.join("  ·  ")
}

impl Manual {
    fn draw(&mut self, app: &Desktop, ctx: &Context, enabled: bool) -> (bool, Option<Answer>) {
        self.tick(app, ctx);
        let screen = ctx.content_rect();
        let w = (screen.width() * 0.9).min(700.);
        let limit = screen.height() * 0.8;
        let extra = if self.project.is_some() { 77. } else { 0. };
        let list: f32 = if self.results.is_empty() {
            104.
        } else {
            self.results
                .iter()
                .map(|hit| {
                    let mut job = egui::text::LayoutJob::simple(
                        hit.description.clone(),
                        regular(13.),
                        TEXT,
                        w - 162.,
                    );
                    job.sections[0].format.line_height = Some(19.5);
                    86. + ctx
                        .fonts_mut(|fonts| fonts.layout_job(job))
                        .size()
                        .y
                        .clamp(19.5, 39.)
                })
                .sum()
        };
        let size = vec2(w, (226. + list + extra).min(limit));
        let mut closed = false;
        let mut pick = None;
        let mut answer = None;
        let (dismiss, ()) = overlay(ctx, "modrinth-manual", size, 179, |ui, r| {
            ui.painter().add(
                egui::Shadow {
                    offset: [0, 10],
                    blur: 30,
                    spread: 0,
                    color: Color32::from_black_alpha(128),
                }
                .as_shape(r, 18),
            );
            surface(ui, r, 18, SHEET, Stroke::new(1_f32, BORDER));
            let x = r.left() + 20.;
            let y = r.top();
            let header = left(ui, pos2(x, y + 31.), "Match on Modrinth", bold(19.), WHITE);
            truncate(
                ui,
                at(
                    header.right() + 14.,
                    y + 16.,
                    r.right() - header.right() - 76.,
                    30.,
                ),
                &self.item.file,
                regular(16.),
                ACCENT,
                Align::Min,
            );
            closed = close_button(ui, at(r.right() - 50., y + 16., 30., 30.), true);
            rule(ui, r.left(), y + 62., w, BORDER);
            let search_bar = at(x, y + 83., w - 99., 39.);
            let edit = Entry {
                fill: DARK,
                border: BORDER,
                px: 14.,
                enabled,
                padding: 12.,
                ..Default::default()
            }
            .text(ui, search_bar, &mut self.query, "Search Modrinth…");
            if edit.changed() {
                self.reset();
                self.due = Some(Instant::now() + Duration::from_millis(500));
                ctx.request_repaint();
            }
            let button = at(r.right() - 71., y + 83., 51., 39.);
            let response = hit(ui, button, "Search", enabled && self.search.is_none());
            surface(ui, button, 8, tint(CORAL, &response), Stroke::NONE);
            glyph(
                ui,
                button.center(),
                if self.search.is_some() {
                    Icon::RefreshCw
                } else {
                    Icon::Search
                },
                20.,
                NIGHT,
            );
            focus(ui, &response);
            if response.clicked()
                || edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                self.reset();
                self.due = Some(Instant::now());
                ctx.request_repaint();
            }
            let area = at(x, y + 138., w - 40., (size.y - 226. - extra).max(1.));
            if self.results.is_empty() {
                let label = if let Some(error) = &self.failure {
                    error.clone()
                } else if self.search.is_some() || self.due.is_some() {
                    "Searching Modrinth…".into()
                } else if self.query.is_empty() {
                    "Search by name".into()
                } else {
                    format!("No results for “{}”", self.query)
                };
                truncate(ui, area, &label, regular(16.), TEXT, Align::Center);
            } else {
                scroll_box(ui, area, ("manual-matches", &self.query), |ui| {
                    for hit in &self.results {
                        let selected = self.project.as_deref() == Some(&hit.project_id);
                        let width = ui.available_width();
                        ui.scope(|ui| {
                            ui.set_width(width - if list > area.height() { 1. } else { 8. });
                            if choice(ui, hit, selected, enabled) {
                                pick = Some(hit.project_id.clone());
                            }
                        });
                        row(ui, 8.);
                    }
                });
            }
            let bottom = r.bottom() - 68.;
            if let Some(project) = &self.project
                && let Some(hit) = self.results.iter().find(|v| &v.project_id == project)
            {
                let y = bottom - 77.;
                rule(ui, r.left(), y, w, BORDER);
                let name = at(x, y + 10., w * 0.42 - 30., 57.);
                truncate(ui, name, &hit.title, bold(16.), WHITE, Align::Min);
                ui.interact(name, ui.id().with("match-choice"), egui::Sense::hover())
                    .on_hover_text(&hit.title);
                let menu = at(r.left() + w * 0.42, y + 18., w * 0.58 - 20., 41.);
                if self.loading.is_some() || self.versions.is_empty() {
                    let label = if self.loading.is_some() {
                        "Loading versions…"
                    } else {
                        self.failure.as_deref().unwrap_or("No versions available")
                    };
                    truncate(ui, menu, label, regular(14.), STEEL, Align::Min);
                    ui.interact(menu, ui.id().with("match-error"), egui::Sense::hover())
                        .on_hover_text(label);
                } else {
                    let choices = self.versions.iter().map(version_label).collect::<Vec<_>>();
                    let current = self
                        .selected
                        .and_then(|i| choices.get(i))
                        .map_or("Choose version", String::as_str);
                    if let Some(index) = select_box(ui, menu, current, &choices, enabled, 15.) {
                        self.selected = Some(index);
                    }
                }
            }
            rule(ui, r.left(), bottom, w, BORDER);
            let confirm = at(r.right() - 176., bottom + 13., 156., 43.);
            let cancel = at(confirm.left() - 118., confirm.top(), 106., 43.);
            closed |= pack_button(ui, cancel, "Cancel", false, true);
            let key = item_key(&self.item);
            if (app.content.suggestions.contains_key(&key)
                || app.content.import_matches.contains(&key))
                && ActionStyle::Quiet.button(
                    ui,
                    at(x, confirm.top(), 191., 43.),
                    None,
                    "Dismiss suggestion",
                    enabled,
                    15.,
                )
            {
                answer = Some(Answer::Reject);
            }
            let choice = self
                .selected
                .and_then(|i| self.versions.get(i))
                .filter(|v| Some(&v.project) == self.project.as_ref());
            let ready = enabled && choice.is_some() && pick.is_none();
            if ActionStyle::Primary.button(ui, confirm, Some(Icon::Check), "Save match", ready, 16.)
                && let Some(release) = choice
            {
                answer = Some(Answer::Confirm(Box::new(release.clone())));
            }
        });
        if let Some(id) = pick {
            self.select(app, id);
        }
        (closed || dismiss, answer)
    }
}

impl Desktop {
    pub(in crate::desktop::content) fn manual_matching(
        &mut self,
        ctx: &Context,
        enabled: bool,
    ) -> Result<()> {
        let Some(mut dialog) = self.content.manual.take() else {
            return Ok(());
        };
        let (cancel, answer) = dialog.draw(self, ctx, enabled);
        if !cancel {
            if let Some(answer) = answer {
                self.resolve_match(dialog.item, answer)?;
            } else {
                self.content.manual = Some(dialog);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(in crate::desktop::content) fn fixture(content: &mut Content, name: &str) {
    let item = content
        .data
        .items
        .iter()
        .find(|v| v.file == "fixture.jar")
        .unwrap()
        .clone();
    let mut dialog = Manual::new(item, "vanilla".into());
    dialog.due = None;
    dialog.results = ["Blue Skies", "Modern Blocks", "Moving Clouds"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Hit {
            project_id: format!("abcdefg{i}"),
            title: name.into(),
            author: "Example".into(),
            downloads: 12500,
            description: "Adds a selection of new features and improvements for Minecraft.".into(),
            categories: vec!["fabric".into(), "equipment".into()],
            ..Default::default()
        })
        .collect();
    if name != "manual-match" {
        dialog.project = Some("abcdefg0".into());
        dialog.versions.push(Release {
            id: "v1234567".into(),
            project: "abcdefg0".into(),
            kind: "mod".into(),
            file: "BlueSkies.jar".into(),
            name: "Blue Skies 1.2.0".into(),
            number: "1.2.0".into(),
            channel: "release".into(),
            published: "2026-12-18T00:00:00Z".into(),
            artifact: crate::net::Artifact {
                urls: vec![
                    "https://cdn.modrinth.com/data/abcdefg0/versions/v1234567/BlueSkies.jar".into(),
                ],
                sha512: Some("0".repeat(128)),
                size: Some(12),
                ..Default::default()
            },
            ..Default::default()
        });
        if matches!(name, "auto-match" | "manual-pending") {
            content.suggestions.insert(
                item_key(&dialog.item),
                Candidate {
                    local_version: "1.2.0".into(),
                    hit: dialog.results[0].clone(),
                    releases: dialog.versions.clone(),
                    selected: Some(0),
                    exact: true,
                },
            );
            if name == "auto-match" {
                return;
            }
            dialog.reset();
        }
        if name == "manual-confirm" {
            dialog.selected = Some(0);
        }
        if name == "manual-none" {
            dialog.reset();
            dialog.query = "none".into();
        }
    }
    content.manual = Some(dialog);
}
