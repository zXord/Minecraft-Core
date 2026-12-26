//! Per-instance availability lists and the shared in-app notification stack.
use super::*;

struct Alert {
    label: String,
    target: String,
    shown: Option<Instant>,
}

#[derive(Default)]
pub(in crate::desktop) struct Alerts {
    list: std::collections::VecDeque<Alert>,
}

impl Alerts {
    pub(in crate::desktop) fn pending(&self) -> bool {
        !self.list.is_empty()
    }

    pub(super) fn push(&mut self, events: &[Value]) {
        for event in events {
            let name = event["modName"]
                .as_str()
                .or_else(|| event["projectId"].as_str())
                .unwrap_or("Mod");
            let target = &event["target"];
            let mc = target["mc"].as_str().unwrap_or("?");
            let fabric = target["fabric"].as_str().unwrap_or("");
            let loader = target["loader"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(if fabric.is_empty() { "" } else { "fabric" });
            let version = target["loaderVersion"]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(fabric);
            let engine = format!("{loader} {version}");
            let platform = if engine.trim().is_empty() {
                mc.to_string()
            } else {
                format!("{mc}/{}", engine.trim())
            };
            let release = event["versionFound"].as_str().unwrap_or("");
            self.list.push_front(Alert {
                label: format!("{name} now available"),
                target: format!("{platform} • {release}"),
                shown: None,
            });
        }
        self.list.truncate(20);
    }
    pub(in crate::desktop) fn show(&mut self, ctx: &Context) {
        // Keep the dock and the main action clear. Only start the timer when
        // an alert is visible. All releases remain available in watch history.
        self.list.retain(|alert| {
            alert
                .shown
                .is_none_or(|t| t.elapsed() < Duration::from_secs(10))
        });
        if self.list.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        let mut remove = None;
        let mut origin =
            ctx.content_rect().right_top() + vec2(-334., 104. * scene::screen_scale(ctx));
        let total = self.list.len();
        for (index, alert) in self.list.iter_mut().take(2).enumerate() {
            alert.shown.get_or_insert_with(Instant::now);
            egui::Area::new(egui::Id::new(("mod-availability", index)))
                .order(egui::Order::Foreground)
                .movable(false)
                .fade_in(false)
                .fixed_pos(origin)
                .show(ctx, |ui| {
                    let size = vec2(316., 76.);
                    ui.set_min_size(size);
                    ui.set_max_size(size);
                    let r = Rect::from_min_size(ui.min_rect().min, size);
                    surface(ui, r, 12, PANEL, Stroke::new(1_f32, BORDER));
                    glyph(ui, r.min + vec2(24., 25.), Icon::Bell, 19., GOOD);
                    let title = at(r.left() + 44., r.top() + 10., 220., 26.);
                    let target = at(title.left(), title.bottom() + 1., r.width() - 58., 26.);
                    truncate(ui, title, &alert.label, medium(15.), WHITE, Align::Min);
                    truncate(ui, target, &alert.target, regular(14.), DIM, Align::Min);
                    ui.interact(
                        title.union(target),
                        ui.id().with("release"),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(format!("{}\n{}", alert.label, alert.target));
                    let close = at(r.right() - 42., r.top() + 3., 37., 37.);
                    let b = hit(ui, close, "Dismiss", true).on_hover_text("Dismiss");
                    mid(
                        ui,
                        close.center(),
                        "×",
                        medium(22.),
                        if b.hovered() { WHITE } else { MUTED },
                    );
                    focus(ui, &b);
                    if b.clicked() {
                        remove = Some(index);
                    }
                    if index == 1 && total > 2 {
                        mid(
                            ui,
                            r.left_center() + vec2(24., 13.),
                            format!("+{}", total - 2),
                            medium(13.),
                            LIGHT,
                        );
                    }
                    origin.y += size.y + 8.;
                });
        }
        if let Some(index) = remove {
            self.list.remove(index);
        }
    }
}

impl Desktop {
    pub(in crate::desktop) fn save_watch_preferences(
        &mut self,
        prefs: mods::WatchOptions,
    ) -> Result<()> {
        self.profile.edit(|data| prefs.save(&mut data.settings))?;
        if let Some(worker) = &self.worker {
            worker.change_interval(prefs.hours);
        }
        prefs.save(&mut self.settings)?;
        Ok(())
    }

    pub(in crate::desktop) fn edit_watch_options(
        &mut self,
        ui: &mut Ui,
        state: &mut Option<mods::WatchOptions>,
        enabled: bool,
    ) -> Result<bool> {
        let Some(prefs) = state.as_mut() else {
            return Ok(false);
        };
        let r = row(ui, 61.);
        let y = r.center().y;
        let x = r.left();
        left(ui, pos2(x, y), "Interval", regular(15.), DIM);
        if let Some(i) = select_box(
            ui,
            at(x + 72., y - 19., 132., 38.),
            &format!("{} hours", prefs.hours),
            &["12 hours", "24 hours"],
            enabled,
            15.,
        ) {
            prefs.hours = if i == 0 { 12 } else { 24 };
        }
        if self.updates.enabled {
            check(
                ui,
                at(x + 228., y - 19., 166., 38.),
                &mut prefs.windows,
                "Windows alerts",
                enabled,
                14.5,
            );
        }
        if pack_button(
            ui,
            at(r.right() - 96., y - 19., 96., 38.),
            "Save",
            true,
            enabled,
        ) {
            self.save_watch_preferences(*prefs)?;
            *state = None;
            return Ok(true);
        }
        if pack_button(
            ui,
            at(r.right() - 203., y - 19., 96., 38.),
            "Cancel",
            false,
            enabled,
        ) {
            *state = None;
        }
        Ok(false)
    }

    fn new_watch(&mut self, ui: &mut Ui, enabled: bool) -> Result<()> {
        // Pick the release target only while adding an alert. Opening this editor
        // from a mod's row preselects its project, without subscribing to anything.
        let projects = self.content.project_rows();
        let mut seen = BTreeSet::new();
        let projects = projects
            .iter()
            .filter(|i| seen.insert(&i.project_id))
            .collect::<Vec<_>>();
        let selected = projects
            .iter()
            .position(|v| Some(&v.project_id) == self.content.watch_project.as_ref());
        let labels = projects.iter().map(|i| i.name.as_str()).collect::<Vec<_>>();
        let outer = row(ui, 182.);
        surface(ui, outer, 13, DARK, Stroke::new(1_f32, EDGE));
        let r = outer.shrink(17.);
        let target = &mut self.content;
        let x = r.left();
        let y = r.top();
        let w = r.width();
        let first = (w * 0.36).floor();
        let rest = (w - first - 36.) / 3.;
        let mut next = selected;
        for (label, at) in [
            ("Installed mod", x),
            ("Minecraft", x + first + 12.),
            ("Loader", x + first + rest + 24.),
            ("Loader version", x + first + 2. * rest + 36.),
        ] {
            left(ui, pos2(at, y + 12.), label, medium(14.), DIM);
        }
        let current = selected.map_or("Choose a mod", |i| labels[i]);
        let slot = |i: f32| at(x + first + 12. + i * (rest + 12.), y + 34., rest, 39.);
        if let Some(i) = select_box(
            ui,
            at(x, y + 34., first, 39.),
            current,
            &labels,
            enabled,
            15.,
        ) {
            target.watch_project = Some(projects[i].project_id.clone());
            next = Some(i);
        }
        let input = Entry {
            enabled,
            px: 15.,
            fill: BACK,
            border: EDGE,
            ..Default::default()
        };
        input.text(ui, slot(0.), &mut target.target_mc, "1.21.1");
        let old_loader = target.target_loader.clone();
        input.text(ui, slot(1.), &mut target.target_loader, "Any loader");
        if old_loader != target.target_loader {
            target.target_version.clear();
        }
        let has_loader = !matches!(target.target_loader.trim(), "" | "vanilla");
        Entry {
            enabled: enabled && has_loader,
            ..input
        }
        .text(ui, slot(2.), &mut target.target_version, "Any version");
        let watch = next.and_then(|i| {
            let item = projects[i];
            Watch::new(
                &item.project_id,
                &item.name,
                target.target_mc.trim(),
                target.target_loader.trim(),
                if has_loader {
                    target.target_version.trim()
                } else {
                    ""
                },
            )
            .ok()
        });
        let duplicate = watch
            .as_ref()
            .is_some_and(|w| target.data.watches.iter().any(|v| v.key() == w.key()));
        let y = r.bottom() - 41.;
        if duplicate || (next.is_some() && watch.is_none()) {
            let note = if duplicate {
                "Already on your watchlist"
            } else {
                "Check the version and loader"
            };
            left(ui, pos2(x, y + 20.), note, regular(14.5), WARN);
        }
        if ActionStyle::Primary.button(
            ui,
            at(r.right() - 166., y, 166., 41.),
            Some(Icon::Bell),
            "Start watching",
            enabled && !duplicate && watch.is_some(),
            15.,
        ) && let Some(watch) = watch
        {
            let root = self.root()?;
            mods::watch(&root, &watch, true)?;
            self.content.data.watches = mods::watches(&root)?;
            self.content.watch_picker = false;
        }
        if pack_button(
            ui,
            at(r.right() - 287., y, 108., 41.),
            "Cancel",
            false,
            true,
        ) {
            self.content.watch_picker = false;
        }
        row(ui, 10.);
        Ok(())
    }

    pub(super) fn watches_ui(&mut self, ui: &mut Ui, enabled: bool) -> Result<()> {
        let watches = self.content.data.watches.len();
        let can_watch = self.content.has_projects();
        let title = row(ui, 61.);
        let y = title.center().y;
        let controls = title.right();
        left(
            ui,
            title.left_center(),
            "Mod availability",
            bold(21.),
            WHITE,
        );
        let edit = at(controls - 142., y - 20., 142., 40.);
        if ActionStyle::Secondary.button(
            ui,
            edit,
            Some(Icon::SlidersHorizontal),
            "Alert settings",
            enabled,
            15.,
        ) {
            self.content.watch_options = if self.content.watch_options.is_some() {
                None
            } else {
                Some(mods::WatchOptions::read(self.settings()))
            };
            self.content.watch_picker = false;
        }
        let mut edge = edit.left() - 10.;
        let check_now = if watches > 0 {
            let b = at(edge - 132., y - 20., 132., 40.);
            edge = b.left() - 10.;
            ActionStyle::Secondary.button(ui, b, Some(Icon::RefreshCw), "Check now", enabled, 15.)
        } else {
            false
        };
        if can_watch
            && !self.content.watch_picker
            && ActionStyle::Primary.button(
                ui,
                at(edge - 136., y - 20., 136., 40.),
                Some(Icon::Plus),
                "Add mod",
                enabled,
                15.,
            )
        {
            self.content.begin_watch(None);
        }
        let mut prefs = self.content.watch_options.take();
        if self.edit_watch_options(ui, &mut prefs, enabled)? {
            self.notify("Alert settings saved.");
        }
        self.content.watch_options = prefs;
        if self.content.watch_picker && can_watch {
            self.new_watch(ui, enabled)?;
        } else if watches == 0 {
            let empty = row(ui, 70.);
            surface(ui, empty, 10, PANEL, Stroke::new(1_f32, EDGE));
            glyph(
                ui,
                empty.left_center() + vec2(28., 0.),
                Icon::Bell,
                22.,
                LIGHT,
            );
            let managed = self.content.data.managed
                || (!self.content.data.items.is_empty()
                    && self.content.data.items.iter().all(|item| item.managed));
            let note = if can_watch {
                "Get notified when a mod supports another Minecraft version."
            } else if managed {
                "Only individually installed mods can be watched."
            } else if self.content.data.items.is_empty() {
                "Install a mod from Modrinth to watch for releases."
            } else {
                "Match a mod to Modrinth to watch for releases."
            };
            left(
                ui,
                empty.left_center() + vec2(53., 0.),
                note,
                regular(16.),
                DIM,
            );
            if !can_watch && !managed {
                self.content.project_shortcut(ui, empty, !self.busy());
            }
        }
        if watches > 1 {
            let r = row(ui, 48.);
            left(
                ui,
                r.left_center(),
                format!("{watches} watched mods"),
                medium(15.),
                DIM,
            );
            if ActionStyle::Quiet.button(
                ui,
                at(r.right() - 140., r.top() + 5., 140., 38.),
                None,
                "Clear watches",
                enabled,
                15.,
            ) {
                let root = self.root()?;
                self.confirm(
                    crate::desktop::Confirmation::Destructive,
                    "Clear watches",
                    "Stop watching all mods in this instance?",
                    "Clear",
                    move |app| {
                        mods::clear_watches(&root)?;
                        app.content.data.watches.clear();
                        Ok(())
                    },
                );
            }
        }
        if check_now {
            let root = self.root()?;
            let hours = mods::WatchOptions::read(self.settings()).hours;
            let id = self.id();
            self.run(
                "Checking availability",
                move |hub, job| mods::check_watches(&root, &hub.web, hours, &job),
                move |app, list| app.mod_availability(&id, &list),
            );
        }
        let mut stop = None;
        for watch in &self.content.data.watches {
            let r = row(ui, 70.);
            rule(ui, r.left(), r.top(), r.width(), EDGE);
            let label = at(r.left() + 4., r.top() + 12., r.width() - 166., 23.);
            truncate(ui, label, &watch.mod_name, medium(16.), INK, Align::Min);
            let target = &watch.target;
            let target = format!(
                "{}  ·  {} {}",
                target.mc,
                target.loader.as_deref().unwrap_or("Any loader"),
                target.loader_version.as_deref().unwrap_or("")
            );
            truncate(
                ui,
                label.translate(vec2(0., 25.)),
                &target,
                regular(14.),
                STEEL,
                Align::Min,
            );
            if ActionStyle::Stop.button(
                ui,
                at(r.right() - 145., r.top() + 16., 145., 38.),
                None,
                "Stop watching",
                enabled,
                13.,
            ) {
                stop = Some(watch.clone());
            }
        }
        if let Some(watch) = stop {
            mods::watch(&self.root()?, &watch, false)?;
            self.content.data.watches = mods::watches(&self.root()?)?;
        }
        if self.content.data.history.is_empty() {
            self.content.show_history = false;
            return Ok(());
        }
        let header = row(ui, 58.);
        rule(ui, header.left(), header.top(), header.width(), EDGE);
        if ActionStyle::Secondary.button(
            ui,
            at(header.left(), header.top() + 10., 183., 38.),
            None,
            "Notification history",
            true,
            13.,
        ) {
            self.content.show_history ^= true;
        }
        if self.content.show_history {
            if ActionStyle::Stop.button(
                ui,
                at(header.right() - 123., header.top() + 10., 123., 38.),
                None,
                "Clear history",
                enabled,
                13.,
            ) {
                self.confirm(
                    crate::desktop::Confirmation::Destructive,
                    "Clear notification history",
                    "Clear past notifications for this instance?",
                    "Clear",
                    |app| {
                        mods::clear_watch_history(&app.root()?)?;
                        app.content.data.history.clear();
                        Ok(())
                    },
                );
            }
            for entry in &self.content.data.history {
                let at = entry["foundAt"]
                    .as_str()
                    .or_else(|| entry["timestamp"].as_str())
                    .unwrap_or("");
                let line = format!(
                    "{}  ·  {}  ·  {}",
                    entry["modName"].as_str().unwrap_or(""),
                    entry["versionFound"].as_str().unwrap_or(""),
                    chrono::DateTime::parse_from_rfc3339(at)
                        .map(|v| v
                            .with_timezone(&chrono::Local)
                            .format("%b %-d, %Y at %H:%M")
                            .to_string())
                        .unwrap_or_else(|_| at.to_owned())
                );
                let r = row(ui, 30.);
                truncate(ui, r, &line, regular(13.), INK, Align::Min);
            }
        }
        Ok(())
    }
}
