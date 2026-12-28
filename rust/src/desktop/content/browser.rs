use super::*;
use crate::catalog::{Filter, Hit, PAGE_SIZE};

mod actions;
mod messages;
const ACTION: Color32 = BLUE;
const BOX: Color32 = PANEL;

enum Command {
    Search(usize),
    Cancel,
    Retry(usize, Duration),
    ShowAll,
    ShowInstalled,
    Expand(Hit),
    Latest(Hit, usize),
    Choose(Box<Release>),
    Collapse,
}
fn plural(kind: &str) -> &'static str {
    match kind {
        "shader" => "shaders",
        "resourcepack" => "resource packs",
        _ => "mods",
    }
}
fn pages(ui: &mut Ui, r: Rect, filter: &Filter, total: usize, enabled: bool) -> Option<Command> {
    surface(ui, r, 3, NIGHT, Stroke::NONE);
    let first = filter.page.max(1);
    let last = total.div_ceil(PAGE_SIZE).clamp(1, 10_000);
    let title = format!("Page {first} of {last} ({total} {})", plural(&filter.kind));
    let t = mid(ui, r.center(), title, regular(14.), TEXT);
    for (x, s, n, active) in [
        (t.left() - 102., "«", 1, first > 1),
        (t.left() - 55., "‹", first.saturating_sub(1), first > 1),
        (t.right() + 16., "›", first + 1, first < last),
        (t.right() + 63., "»", last, first < last),
    ] {
        if ActionStyle::Secondary.button(
            ui,
            at(x, r.top() + 8., 39., 32.),
            None,
            s,
            enabled && active,
            15.,
        ) {
            return Some(Command::Search(n));
        }
    }
    None
}

fn select(
    ui: &mut Ui,
    r: Rect,
    title: &str,
    value: &mut String,
    labels: &[(&str, &str)],
    enabled: bool,
) -> bool {
    left(ui, r.left_top() + vec2(0., 8.), title, medium(12.8), TEXT);
    let field = at(r.left(), r.top() + 23., r.width(), 35.);
    let label = labels
        .iter()
        .find(|(k, _)| k == value)
        .map(|v| v.1)
        .unwrap_or(value.as_str());
    let btn = hit(ui, field, label, enabled);
    surface(
        ui,
        field,
        4,
        if enabled { DARK } else { BOX },
        Stroke::new(1_f32, BUTTON),
    );
    let text = if enabled { WHITE } else { STEEL };
    left(
        ui,
        field.left_center() + vec2(12., 0.),
        label,
        regular(13.6),
        text,
    );
    let p = field.right_center() - vec2(9., 0.);
    ui.painter().add(egui::Shape::line(
        vec![p - vec2(4., 2.), p + vec2(0., 2.), p + vec2(4., -2.)],
        Stroke::new(1.65_f32, text),
    ));
    focus(ui, &btn);
    if enabled {
        let names = labels.iter().map(|s| s.1).collect::<Vec<_>>();
        if let Some(i) = option_menu(ui, field, label, &names, 13.6, &btn)
            && *value != labels[i].0
        {
            *value = labels[i].0.into();
            return true;
        }
    }
    false
}

/// The search filters wrap as a group, with the same 180px controls and
/// separate action row at narrower window presets.
fn filter_positions(width: f32, mods: bool) -> (Vec<Rect>, f32) {
    let fields = if mods { 3 } else { 2 };
    let n = if width < 575. && mods { 2 } else { fields };
    let w = (width - 12. * (n - 1) as f32) / n as f32;
    let mut positions = Vec::new();
    for i in 0..fields {
        positions.push(at((i % n) as f32 * (w + 12.), (i / n) as f32 * 73., w, 58.));
    }
    (positions, if n == fields { 68. } else { 141. })
}

impl Content {
    fn search_controls(&mut self, ui: &mut Ui, enabled: bool, searching: bool) -> Option<Command> {
        let (mc, loader) = self.current_target();
        let f = &mut self.picker.filter;
        let mods = f.kind == "mod";
        let kind = plural(&f.kind);
        let full_width = ui.available_width();
        let expanded = self.filters_open;
        let (controls, height) = filter_positions(full_width - 36., mods);
        let r = row(ui, 122. + if expanded { height + 8. } else { 0. });
        surface(ui, r, 12, PANEL, Stroke::new(1_f32, BORDER));
        let x = r.left() + 18.;
        let y = r.top() + 17.;
        let w = r.width() - 36.;
        let submit_width = if searching { 139. } else { 111. };
        let filters = at(x + w - submit_width - 131., y, 119., 45.);
        let input = Entry {
            fill: DARK,
            border: BORDER,
            px: 16.,
            radius: 8,
            padding: 14.,
            enabled,
            ..Default::default()
        };
        let field = input.search(
            ui,
            at(x, y, filters.left() - x - 12., 45.),
            &mut f.search,
            &format!("Search Modrinth for {kind}…"),
        );
        if enabled
            && (std::mem::take(&mut self.focus_search)
                || !ui.ctx().wants_keyboard_input()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Slash)))
        {
            field.request_focus();
        }
        if pack_button(
            ui,
            filters,
            if expanded { "Hide filters" } else { "Filters" },
            false,
            true,
        ) {
            self.filters_open = !expanded;
        }
        let submit =
            pack_button(
                ui,
                at(filters.right() + 12., y, submit_width, 45.),
                if searching { "Cancel search" } else { "Search" },
                !searching,
                enabled || searching,
            ) || enabled && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut apply = false;
        if expanded {
            let field = |i: usize| controls[i].translate(vec2(x, y + 60.));
            apply |= select(
                ui,
                field(0),
                "Sort by",
                &mut f.sort,
                crate::catalog::SORT_OPTIONS,
                enabled,
            );
            if mods {
                apply |= select(
                    ui,
                    field(1),
                    "Environment",
                    &mut f.side,
                    crate::catalog::ENVIRONMENTS,
                    enabled,
                );
            }
            let current = format!("{mc} (Current)");
            let mut versions = vec![("", "All Versions")];
            if !mc.is_empty() {
                versions.push((mc.as_str(), current.as_str()));
            }
            apply |= select(
                ui,
                field(if mods { 2 } else { 1 }),
                "Minecraft version",
                &mut f.mc,
                &versions,
                enabled,
            );
        }
        let foot = r.bottom() - 29.;
        let version = if f.mc.is_empty() {
            "All versions".to_owned()
        } else {
            format!("Minecraft {}", f.mc)
        };
        let summary = if mods && !loader.is_empty() {
            format!("Modrinth  ·  {version}  ·  {}", loader_title(&loader))
        } else {
            format!("Modrinth  ·  {version}")
        };
        truncate(
            ui,
            at(x, foot - 14., w - 176., 28.),
            &summary,
            medium(15.),
            DIM,
            Align::Min,
        );
        check(
            ui,
            at(x + w - 145., foot - 14., 145., 28.),
            &mut self.hide_installed,
            "Hide installed",
            true,
            15.,
        );
        let total = self.picker.result.as_ref().map_or(0, |r| r.total_hits);
        let page = if total > PAGE_SIZE {
            let pager = row(ui, 54.);
            pages(ui, pager, f, total, enabled)
        } else {
            None
        };
        if submit && searching {
            Some(Command::Cancel)
        } else if submit || apply {
            Some(Command::Search(1))
        } else {
            page
        }
    }
    fn results(
        &mut self,
        ui: &mut Ui,
        server: bool,
        enabled: bool,
        selectable: bool,
        searching: bool,
    ) -> Option<Command> {
        let wait = self.picker.remaining();
        if !wait.is_zero() {
            ui.ctx()
                .request_repaint_after(wait.min(Duration::from_secs(1)));
        }
        let mut action = self.search_controls(ui, enabled && wait.is_zero(), searching);
        row(ui, 12.);
        if searching {
            return action;
        }
        if let Some(error) = &self.picker.error {
            if self.picker.rate_limit.is_some() {
                let retry = Duration::from_secs(2);
                if messages::rate_limit(ui, server, enabled && wait <= retry, wait) {
                    return Some(Command::Retry(self.picker.filter.page, wait));
                }
            } else {
                messages::message(ui, server, &format!("Error: {error}"), ERROR);
            }
            return action;
        }
        let f = &self.picker.filter;
        let kind = plural(&f.kind);
        let installed = self
            .data
            .items
            .iter()
            .map(|m| m.project_id.as_str())
            .collect::<BTreeSet<_>>();
        let current = self
            .data
            .rt
            .as_ref()
            .map_or("", |v| v.minecraft_version.as_str());
        let open = self.picker.project.as_ref();
        let mut hits = self
            .picker
            .result
            .as_ref()
            .map(|s| {
                s.hits
                    .iter()
                    .filter(|h| !self.hide_installed || !installed.contains(h.project_id.as_str()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if let Some((project, _)) = open
            && !hits.iter().any(|h| h.project_id == project.project_id)
        {
            hits.insert(0, project);
        }
        if hits.is_empty()
            && let Some(result) = &self.picker.result
        {
            action = action.or(messages::empty(
                ui,
                server,
                enabled,
                kind,
                self.hide_installed && !result.hits.is_empty(),
                f,
            ));
        } else if hits.is_empty() {
            let empty = row(ui, 142.);
            glyph(ui, empty.center() - vec2(0., 21.), Icon::Search, 31., LIGHT);
            mid(
                ui,
                empty.center() + vec2(0., 24.),
                "Search by name or leave it blank to browse all.",
                medium(19.),
                DIM,
            );
        }
        for project in hits {
            let versions = open
                .filter(|(hit, _)| hit.project_id == project.project_id)
                .map(|(_, v)| v);
            let installed = installed.contains(project.project_id.as_str());
            let host_mod = server && f.kind == "mod";
            let narrow = host_mod && ui.available_width() < 665.;
            let description = if project.description.is_empty() {
                "No description available"
            } else {
                &project.description
            };
            let lines = lines_height(
                ui,
                ui.available_width() - 217.,
                description,
                medium(13.6),
                19.,
            )
            .clamp(19., 57.);
            let card = row(ui, 96. + lines + if narrow { 38. } else { 0. });
            let button = at(card.right() - 125., card.top() + 10., 111., 36.);
            let tools = at(
                card.left() + 14.,
                card.bottom() - 48.,
                card.width() - 28.,
                36.,
            );
            let tools_width: f32 = if host_mod { 461. } else { 150. };
            let tools = at(
                tools.right() - tools_width.min(tools.width()),
                tools.top(),
                tools_width.min(tools.width()),
                tools.height(),
            );
            let body = at(
                card.left(),
                card.top(),
                button.left() - card.left() - 6.,
                tools.top() - card.top() - 2.,
            );
            let header = hit_id(
                ui,
                egui::Id::new(("mod-project", &project.project_id)),
                body,
                &project.title,
                enabled,
            );
            let background = tint(PANEL, &header);
            surface(ui, card, 8, background, Stroke::new(1_f32, LINE));
            let icon = at(card.left() + 13., card.top() + 13., 48., 48.);
            if !project
                .icon_url
                .as_ref()
                .is_some_and(|url| thumbnail(ui, icon, url))
            {
                surface(ui, icon, 5, BORDER, Stroke::NONE);
                mid(
                    ui,
                    icon.center(),
                    project
                        .title
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string(),
                    bold(20.),
                    TEXT,
                );
            }
            let x = card.left() + 73.;
            let y = card.top();
            let title_area = at(x, y + 12., body.right() - x - 70., 23.);
            truncate(
                ui,
                title_area,
                &project.title,
                medium(16.),
                TEXT,
                Align::Min,
            );
            let side = |s: &str| matches!(s, "optional" | "required");
            if f.kind == "mod" && (side(&project.client_side) || side(&project.server_side)) {
                let (text, fill, fg) =
                    match (side(&project.client_side), side(&project.server_side)) {
                        (true, true) => ("Both", rgb(0x20482c), GOOD),
                        (true, false) => ("Client", rgb(0x153858), LIGHT),
                        (false, true) => ("Server", rgb(0x5d2e2f), ERROR),
                        _ => ("?", EDGE, WHITE),
                    };
                let tag = at(
                    x + width(ui, &project.title, medium(16.)).min(title_area.width()) + 12.,
                    y + 16.,
                    width(ui, text, medium(12.)) + 9.,
                    16.,
                );
                surface(ui, tag, 3, fill, Stroke::NONE);
                mid(ui, tag.center(), text, medium(12.), fg);
            }
            let desc = at(x, y + 37., body.right() - x - 20., lines);
            let old = ui.clip_rect();
            ui.set_clip_rect(old.intersect(desc));
            paragraph(ui, desc, description, medium(13.6), MUTED, 19., false);
            ui.set_clip_rect(old);
            let downloads = number(project.downloads);
            let meta_y = if narrow {
                desc.bottom() + 18.
            } else {
                tools.center().y
            };
            glyph(ui, pos2(x + 7., meta_y), Icon::Download, 14., STEEL);
            let after = left(ui, pos2(x + 21., meta_y), downloads, regular(13.), DIM).right() + 16.;
            let author = project.author.trim();
            let by = if author.is_empty() {
                String::new()
            } else {
                format!("by {author}")
            };
            truncate(
                ui,
                at(
                    after,
                    meta_y - 11.,
                    ((if narrow { body.right() } else { tools.left() }) - after - 12.).max(0.),
                    22.,
                ),
                &by,
                regular(13.),
                STEEL,
                Align::Min,
            );
            focus(ui, &header);
            let toggle = hit_id(
                ui,
                egui::Id::new(("browse-versions", &project.project_id)),
                button,
                "Versions",
                enabled,
            );
            if toggle.hovered() || versions.is_some() {
                surface(ui, button, 7, tint(BUTTON, &toggle), Stroke::NONE);
            }
            left(
                ui,
                button.left_center() + vec2(12., 0.),
                "Versions",
                medium(14.),
                LIGHT,
            );
            glyph(
                ui,
                button.right_center() - vec2(16., 0.),
                if versions.is_some() {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                },
                16.,
                LIGHT,
            );
            focus(ui, &toggle);
            if (header.clicked() || toggle.clicked()) && enabled {
                action = Some(if versions.is_some() {
                    Command::Collapse
                } else {
                    Command::Expand(project.clone())
                });
            }
            if project
                .project_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric())
            {
                header.context_menu(|ui| {
                    if ui.button("Open on Modrinth").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                            "https://modrinth.com/{}/{}",
                            f.kind, project.project_id
                        )));
                        ui.close();
                    }
                });
            }
            if installed {
                actions::installed_label(
                    ui,
                    tools,
                    &project.project_id,
                    &self.data.items,
                    host_mod,
                );
            } else if host_mod {
                if let Some(command) = actions::strip(ui, tools, project, selectable) {
                    action = Some(command);
                }
            } else {
                let supported = f.kind != "mod" || project.client_side != "unsupported";
                if ActionStyle::Secondary.button(
                    ui,
                    button.translate(vec2(0., tools.top() - button.top())),
                    Some(Icon::Download),
                    if supported { "Install" } else { "Server only" },
                    selectable && supported,
                    14.,
                ) {
                    action = Some(Command::Latest(project.clone(), 0));
                }
            }
            if let Some(list) = versions
                && let Some(command) = release_groups(
                    ui,
                    list,
                    current,
                    selectable
                        && (server || f.kind != "mod" || project.client_side != "unsupported"),
                    &mut self.groups,
                    &mut self.changelog,
                )
            {
                action = Some(command);
            }
            row(ui, 12.);
        }
        if let Some(results) = &self.picker.result
            && results.total_hits > PAGE_SIZE
        {
            let foot = row(ui, 48.);
            if let Some(page) = pages(ui, foot, f, results.total_hits, enabled) {
                action = Some(page);
            }
        }
        action
    }
}

fn release_groups(
    ui: &mut Ui,
    versions: &[Release],
    mc: &str,
    enabled: bool,
    open: &mut BTreeSet<String>,
    changelog: &mut Option<String>,
) -> Option<Command> {
    let groups = crate::catalog::release_groups(versions, mc);
    let mut command = None;
    let start = ui.cursor().min;
    let width = ui.available_width();
    let backdrop = ui.painter().add(egui::Shape::Noop);
    section(ui, f32::MAX, 13., |ui| {
        row(ui, 13.);
        if groups.is_empty() {
            let area = row(ui, 42.);
            mid(
                ui,
                area.center(),
                "No compatible versions found.",
                regular(14.),
                STEEL,
            );
        }
        for (i, (name, items)) in groups.into_iter().enumerate() {
            if i > 0 {
                row(ui, 8.);
            }
            let is_current = name == mc;
            let expanded = open.contains(name);
            let header = row(ui, 42.);
            let resp = hit_id(ui, ui.id().with(("mc-release", name)), header, name, true);
            surface(
                ui,
                header,
                6,
                tint(PANEL, &resp),
                Stroke::new(1_f32, if is_current { BORDER } else { EDGE }),
            );
            let p = header.left_center();
            mid(
                ui,
                p + vec2(18., 0.),
                if expanded { "▼" } else { "▶" },
                regular(12.),
                WHITE,
            );
            emoji(ui, p + vec2(47., 0.), "📦", 14.);
            let title = left(
                ui,
                p + vec2(62., 0.),
                format!("Minecraft {name}"),
                medium(14.4),
                WHITE,
            );
            if is_current {
                let current = at(title.right() + 10., p.y - 10., 52., 20.);
                surface(ui, current, 3, PRIMARY, Stroke::NONE);
                mid(ui, current.center(), "Current", medium(12.), WHITE);
            }
            end(
                ui,
                header.right_center() - vec2(13., 0.),
                format!(
                    "({} version{})",
                    items.len(),
                    if items.len() == 1 { "" } else { "s" }
                ),
                medium(13.6),
                MUTED,
            );
            if resp.clicked() {
                if expanded {
                    open.remove(name);
                } else {
                    open.insert(name.to_owned());
                }
            }
            focus(ui, &resp);
            if !expanded {
                continue;
            }
            section(ui, f32::MAX, 9., |ui| {
                row(ui, 8.);
                for version in items {
                    let r = row(ui, 45.);
                    let title = at(r.left() + 12., r.top(), r.width() * 0.5 - 12., 45.);
                    let info = hit(ui, title, &version.name, true).on_hover_text(format!(
                        "{}\n{}   {}   {}",
                        version.file,
                        version.channel,
                        version.published.split('T').next().unwrap_or_default(),
                        human_bytes(version.artifact.size.unwrap_or_default())
                    ));
                    surface(
                        ui,
                        r,
                        4,
                        if is_current { LINE } else { PANEL },
                        Stroke::NONE,
                    );
                    surface(ui, at(r.left(), r.top(), 3., 45.), 2, ACTION, Stroke::NONE);
                    truncate(ui, title, &version.name, regular(14.), WHITE, Align::Min);
                    if info.clicked() {
                        *changelog =
                            (changelog.as_ref() != Some(&version.id)).then(|| version.id.clone());
                    }
                    left(
                        ui,
                        r.center(),
                        format!("{} DL", number(version.downloads)),
                        regular(12.),
                        STEEL,
                    );
                    if ActionStyle::Primary.button(
                        ui,
                        at(r.right() - 72., r.top() + 8., 72., 29.),
                        None,
                        "Select",
                        enabled,
                        15.2,
                    ) {
                        command = Some(Command::Choose(Box::new(version.clone())));
                    }
                    if changelog.as_ref() == Some(&version.id) {
                        let msg = format!(
                            "{}  ·  {}  ·  {}\n{}\n{}",
                            version.file,
                            version.channel,
                            version.loaders.join(", "),
                            version.published,
                            version.changelog
                        );
                        let h = lines_height(ui, r.width() - 24., &msg, regular(13.6), 20.);
                        let area = row(ui, h + 20.);
                        paragraph(
                            ui,
                            area.shrink2(vec2(12., 10.)),
                            &msg,
                            regular(13.6),
                            MUTED,
                            20.,
                            false,
                        );
                    }
                    row(ui, 8.);
                }
            });
        }
        row(ui, 12.);
    });
    let area = Rect::from_min_size(start, vec2(width, ui.cursor().min.y - start.y));
    ui.painter()
        .set(backdrop, egui::Shape::rect_filled(area, 7, BOX));
    command
}
fn preferred<'a>(list: &'a [Release], mc: &str, loader: &str) -> Option<&'a Release> {
    // Versions arrive newest first. A non-stable version always needs review.
    let mut eligible = list.iter().filter(|r| r.supports(mc, loader));
    eligible
        .clone()
        .find(|r| r.channel == "release")
        .or_else(|| eligible.next())
}

impl Desktop {
    fn install_from_result(&mut self, project: Hit) -> Result<()> {
        let instance = self.selected()?.clone();
        let jars = mods::ReviewJars::from_listing(&self.content.data.items);
        let server = instance.kind == Kind::Server;
        let runtime = self.content.data.rt.clone();
        let target = self.content.destinations();
        let kind = self.content.location.kind();
        let (mc, loader) = self.content.current_target();
        let visible = self
            .content
            .visible_release(&project.project_id, &mc, &loader)
            .cloned();
        self.content.allow_incompatible = false;
        self.run_download(
            "Installing files",
            move |hub, job| {
                let root = instance.root()?;
                let store = Store::new(&root, instance.kind).for_review(&jars);
                market::lookup(&job, &project, kind, &mc, &loader);
                let mut release = if let Some(release) = visible {
                    job.annotate(serde_json::json!({"usedOpenHistory":true}));
                    release
                } else {
                    let history =
                        catalog::history(&hub.web, &project.project_id, kind, &mc, &loader)?;
                    let list = market::checked_history(&job, &project.project_id, history)?;
                    preferred(&list, &mc, &loader).cloned().context(
                        "No compatible versions found. Open Versions to choose another release.",
                    )?
                };
                release.project_title.clone_from(&project.title);
                job.check()?;
                let request = Request {
                    release,
                    mc,
                    loader,
                    target,
                    optional: vec![],
                };
                request.trace(&job, "dependencies");
                let plan = store.propose(&hub.web, &request, &job)?;
                let guide = review::Guide::load(
                    &mods::Copies::default(),
                    &plan,
                    &request,
                    instance.kind,
                    BTreeMap::from([(
                        project.project_id.clone(),
                        review::Project::from_hit(&project),
                    )]),
                    &hub.web,
                    &job,
                )?;
                let review = InstallReview {
                    copies: Default::default(),
                    request,
                    plan,
                    guide,
                    selected: None,
                };
                job.check()?;
                if !review.direct(runtime.as_ref(), server, hub.active(&instance.id)) {
                    job.annotate(serde_json::json!({"outcome":"review needed"}));
                    return Ok(Some(review));
                }
                review.request.trace(&job, "install");
                store.apply(&hub.web, &review.plan, &job)?;
                Ok(None)
            },
            |app, review| {
                if let Some(plan) = review {
                    app.content.show_review(plan);
                } else {
                    app.installation_finished();
                }
                Ok(())
            },
        );
        Ok(())
    }

    pub(in crate::desktop) fn showing_catalog_search(&self) -> bool {
        self.page == Page::Mods
            && self.content.mode == Mode::Browse
            && self
                .task
                .as_ref()
                .is_some_and(|t| t.label == market::SEARCH)
    }

    pub(super) fn catalog_browser(
        &mut self,
        ui: &mut Ui,
        server: bool,
        selectable: bool,
    ) -> Result<()> {
        let enabled = !self.busy();
        let searching = self
            .task
            .as_ref()
            .is_some_and(|t| t.label == market::SEARCH);
        let Some(action) = self
            .content
            .results(ui, server, enabled, selectable, searching)
        else {
            return Ok(());
        };
        match action {
            Command::Search(page) => {
                self.content.groups.clear();
                self.content.locations.clear();
                self.market_page(Route::Content, page);
            }
            Command::Cancel => {
                if let Some(t) = &self.task {
                    t.job.request_cancel();
                }
            }
            Command::Retry(page, delay) => self.search_page(Route::Content, page, delay),
            Command::ShowInstalled => self.content.hide_installed = false,
            Command::ShowAll => {
                self.content.picker.filter.side = "all".into();
                self.market_page(Route::Content, 1);
            }
            Command::Collapse => {
                self.content.picker.project = None;
                self.content.groups.clear();
            }
            Command::Expand(project) => {
                self.content.choose_destination(&project, server);
                self.content.groups.clear();
                self.market_versions(Route::Content, project);
            }
            Command::Latest(project, target) => {
                self.content.locations.clear();
                self.content.destination = target;
                self.install_from_result(project)?;
            }
            Command::Choose(release) => {
                self.content.use_open_project(&release.project, server);
                self.release_selected(*release)?;
            }
        }
        Ok(())
    }
}
impl Content {
    fn visible_release(&self, id: &str, mc: &str, loader: &str) -> Option<&Release> {
        let (hit, list) = self.picker.project.as_ref()?;
        if hit.project_id != id
            || !self.picker.filter.loader.is_empty() && self.picker.filter.loader != loader
        {
            return None;
        }
        preferred(list, mc, loader).filter(|r| r.project == id && r.kind == self.location.kind())
    }

    // A quick install can refresh inventory while the versions of another
    // project remain open. Keep library updates bound to the original copy.
    fn use_open_project(&mut self, id: &str, server: bool) {
        if self.locations.is_empty()
            && let Some((project, _)) = &self.picker.project
            && project.project_id == id
        {
            self.choose_destination(&project.clone(), server);
        }
    }

    pub(super) fn browse_hit(&self, id: &str) -> Option<&Hit> {
        self.picker
            .result
            .iter()
            .flat_map(|p| &p.hits)
            .chain(self.picker.project.iter().map(|(hit, _)| hit))
            .find(|h| h.project_id == id)
    }

    pub(super) fn browse_targets(&self, id: &str) -> [bool; 4] {
        if self.mode != Mode::Browse {
            return [true; 4];
        }
        let hit = self.browse_hit(id);
        std::array::from_fn(|index| hit.is_none_or(|h| actions::supported(h, index)))
    }

    fn choose_destination(&mut self, project: &Hit, server: bool) {
        self.destination = 0;
        self.locations.clear();
        if !server || self.location != Location::Mods {
            return;
        }
        self.destination = match (project.client_side.as_str(), project.server_side.as_str()) {
            ("unsupported", "unsupported") => 3,
            (_, "unsupported") => 1,
            ("unsupported", _) => 0,
            ("required", "required") => 2,
            _ => match self.picker.filter.side.as_str() {
                "both" => 2,
                "client" => 1,
                _ => 0,
            },
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Desktop {
        pub(in crate::desktop) fn install_test_mod(&mut self) -> Result<()> {
            let (mc, loader) = self.content.current_target();
            assert_eq!(mc, "1.21.1");
            assert_eq!(loader, "fabric");
            self.content.select_mode(Mode::Browse);
            let result = catalog::search(
                &self.hub.web,
                &Filter {
                    mc,
                    loader,
                    side: "client".into(),
                    search: "Fabric API".into(),
                    ..Default::default()
                },
            )?;
            let project = result
                .hits
                .into_iter()
                .find(|hit| hit.project_id == "P7dR8mSH")
                .context("Missing Fabric API search result")?;
            self.install_from_result(project)
        }
    }

    #[test]
    fn expanded_project_keeps_its_supported_destinations_after_another_install() {
        let mut content = Content {
            mode: Mode::Browse,
            ..Default::default()
        };
        let hit = Hit {
            project_id: "ClntOnly".into(),
            client_side: "required".into(),
            server_side: "unsupported".into(),
            ..Default::default()
        };
        content.picker.project = Some((hit, vec![]));
        assert_eq!(
            content.browse_targets("ClntOnly"),
            [false, true, false, true]
        );
        assert_eq!(content.browse_targets("OtherMod"), [true; 4]);
        content.destination = 0;
        content.use_open_project("ClntOnly", true);
        assert_eq!(content.destinations(), [Location::Shared]);
        content.locations = vec![Location::Unassigned];
        content.use_open_project("ClntOnly", true);
        assert_eq!(content.destinations(), [Location::Unassigned]);
    }

    #[test]
    fn one_click_reuses_only_the_requested_projects_compatible_release() {
        let mut content = Content::default();
        let hit = Hit {
            project_id: "Selected".into(),
            ..Default::default()
        };
        let file = |id: &str, mc: &str, channel: &str| Release {
            kind: "mod".into(),
            project: hit.project_id.clone(),
            id: id.into(),
            mc: vec![mc.into()],
            loaders: vec!["fabric".into()],
            channel: channel.into(),
            ..Default::default()
        };
        let versions = vec![
            file("new", "1.22", "release"),
            file("test", "1.21", "beta"),
            file("stable", "1.21", "release"),
        ];
        content.picker.project = Some((hit, versions));
        assert_eq!(
            content
                .visible_release("Selected", "1.21", "fabric")
                .unwrap()
                .id,
            "stable"
        );
        assert!(content.visible_release("Other", "1.21", "fabric").is_none());
        assert!(
            content
                .visible_release("Selected", "1.19", "fabric")
                .is_none()
        );
        assert!(
            content
                .visible_release("Selected", "1.21", "forge")
                .is_none()
        );
    }

    #[test]
    fn filters_wrap_without_crossing_the_search_box() {
        for w in [550., 600., 735., 854., 872., 1020., 1200.] {
            for mods in [true, false] {
                let (controls, h) = filter_positions(w, mods);
                for (i, rect) in controls.iter().enumerate() {
                    assert!(rect.right() <= w && rect.left() >= 0. && rect.bottom() < h);
                    assert!(!controls[..i].iter().any(|other| rect.intersects(*other)));
                }
            }
        }
        assert_eq!(filter_positions(872., true).1, 68.);
        assert!(filter_positions(550., true).1 > filter_positions(872., true).1);
    }
}
