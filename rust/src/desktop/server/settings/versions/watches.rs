use super::*;

pub(super) struct Watches {
    items: Vec<WatchLine>,
    history: Vec<WatchLine>,
    summary: String,
    preferences: Option<mods::WatchOptions>,
}

struct WatchLine {
    watch: mods::Watch,
    name: String,
    target: String,
    time: String,
    version: Option<String>,
}

impl WatchLine {
    fn new(row: Value, history: bool) -> Result<Self> {
        let (version, time) = if history {
            (
                Some(row["versionFound"].as_str().unwrap_or("-").into()),
                date(row["foundAt"].as_str()),
            )
        } else {
            (None, format!("added {}", date(row["addedAt"].as_str())))
        };
        let watch: mods::Watch = serde_json::from_value(row)?;
        let (id, mc, loader, release) = watch.key();
        let name = if watch.mod_name.is_empty() {
            id.to_owned()
        } else {
            watch.mod_name.clone()
        };
        let loader = format!("{loader} {release}");
        let mc = if mc.is_empty() { "?" } else { mc };
        let target = if loader.trim().is_empty() {
            mc.into()
        } else {
            format!("{mc} / {}", loader.trim())
        };
        Ok(Self {
            watch,
            name,
            target,
            time,
            version,
        })
    }
    fn show(&self, ui: &Ui, r: Rect) {
        if !ui.is_rect_visible(r) {
            return;
        }
        surface(ui, r, 7, DARK, Stroke::NONE);
        let content = r.shrink2(vec2(6., 0.));
        let mono = egui::FontId::monospace(13.);
        let time_width = width(ui, &self.time, regular(13.)).min(content.width() * 0.3);
        let target_width = width(ui, &self.target, mono.clone()).min(content.width() * 0.32);
        let mut gap = 8.;
        let version_width = self.version.as_ref().map_or(0., |s| {
            width(ui, s, mono.clone()).min(content.width() * 0.18)
        });
        let prefix_width = if self.version.is_some() {
            version_width + gap
        } else {
            0.
        };
        let name_width = width(ui, &self.name, medium(15.))
            .min((content.width() - prefix_width - time_width - target_width - 2. * gap).max(1.));
        let mut x = content.left();
        let area = |x, w| at(x, content.top(), w, content.height());
        truncate(
            ui,
            area(x, name_width),
            &self.name,
            medium(15.),
            TEXT,
            Align::Min,
        );
        if let Some(version) = &self.version {
            gap = (content.width() - time_width - target_width - name_width - version_width) / 3.;
            x += name_width + gap;
            truncate(
                ui,
                area(x, version_width),
                version,
                mono.clone(),
                GOOD,
                Align::Min,
            );
            x += version_width + gap;
        } else {
            x += name_width + gap;
        }
        truncate(
            ui,
            area(x, target_width),
            &self.target,
            mono,
            LIGHT,
            Align::Min,
        );
        truncate(
            ui,
            area(x + target_width + gap, time_width),
            &self.time,
            regular(13.),
            MUTED,
            Align::Min,
        );
    }
}

fn date(raw: Option<&str>) -> String {
    raw.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|v| {
            v.with_timezone(&chrono::Local)
                .format("%-m/%-d/%Y, %-I:%M:%S %p")
                .to_string()
        })
        .unwrap_or_else(|| "-".into())
}

impl Watches {
    #[cfg(test)]
    pub(super) fn open_preferences(&mut self) {
        self.preferences = Some(mods::WatchOptions::default());
    }

    pub(super) fn load(app: &Desktop) -> Result<Self> {
        let root = app.root()?;
        let mut state = mods::watch_state(&root)?;
        let items = state["watches"]
            .as_array_mut()
            .context("Missing watch list")?
            .drain(..)
            .map(|r| WatchLine::new(r, false))
            .collect::<Result<Vec<_>>>()?;
        let history = mods::history(&root)?
            .into_iter()
            .map(|r| WatchLine::new(r, true))
            .collect::<Result<Vec<_>>>()?;
        let hours = mods::WatchOptions::read(app.settings()).hours;
        let mut summary = format!("Every {hours}h");
        for (key, label) in [("lastCheck", "Last checked"), ("nextCheck", "Next check")] {
            if let Some(text) = state[key].as_str().filter(|v| !v.is_empty()) {
                let time = date(Some(text));
                if time != "-" {
                    summary.push_str(&format!("   ·   {label} {time}"));
                }
            }
        }
        Ok(Self {
            items,
            history,
            summary,
            preferences: None,
        })
    }
    pub(super) fn show(&mut self, app: &mut Desktop, ui: &mut Ui, enabled: bool) -> Result<()> {
        egui::Frame::new()
            .fill(PANEL)
            .corner_radius(11)
            .inner_margin(15)
            .show(ui, |ui| -> Result<()> {
                ui.set_min_width(ui.available_width());
                let header = row(ui, 42.);
                left(
                    ui,
                    header.left_center(),
                    format!("Watched mods ({})", self.items.len()),
                    bold(17.),
                    WHITE,
                );
                let prefs = at(header.right() - 44., header.top(), 42., 39.);
                if scene::icon_control(ui, prefs, Icon::Settings, "Mod watch settings", enabled)
                    .clicked()
                {
                    self.preferences = if self.preferences.is_some() {
                        None
                    } else {
                        Some(mods::WatchOptions::read(app.settings()))
                    };
                }
                if !self.items.is_empty() {
                    let summary = row(ui, 31.);
                    truncate(ui, summary, &self.summary, regular(14.), MUTED, Align::Min);
                }
                if app.edit_watch_options(ui, &mut self.preferences, enabled)? {
                    *self = Self::load(app)?;
                }
                let mut remove = None;
                if self.items.is_empty() {
                    let r = row(ui, 41.);
                    left(
                        ui,
                        r.left_center(),
                        "Use the bell beside a mod to watch for a compatible release.",
                        regular(15.),
                        DIM,
                    );
                } else {
                    for (i, item) in self.items.iter().enumerate() {
                        let r = row(ui, 52.);
                        item.show(ui, at(r.left(), r.top() + 2., r.width() - 122., 48.));
                        if ActionStyle::Quiet.button(
                            ui,
                            at(r.right() - 116., r.top() + 6., 116., 40.),
                            Some(Icon::BellOff),
                            "Unwatch",
                            enabled,
                            15.,
                        ) {
                            remove = Some(i);
                        }
                    }
                    if pack_button(
                        ui,
                        at(header.right() - 209., header.top(), 152., 38.),
                        "Clear watches",
                        false,
                        enabled,
                    ) {
                        let root = app.root()?;
                        app.confirm(
                            crate::desktop::Confirmation::Destructive,
                            "Clear watches",
                            "Stop watching all mods in this instance?",
                            "Clear",
                            move |app| {
                                mods::clear_watches(&root)?;
                                app.refresh_watches()
                            },
                        );
                    }
                }
                if let Some(i) = remove {
                    mods::watch(&app.root()?, &self.items[i].watch, false)?;
                    self.items.remove(i);
                    if let Some(plan) = &mut app.server.versions.plan {
                        plan.changes.watched = self.items.iter().map(|v| v.watch.clone()).collect();
                    }
                }
                if !self.history.is_empty() {
                    let header = row(ui, 52.);
                    left(ui, header.left_center(), "History", medium(17.), DIM);
                    if pack_button(
                        ui,
                        at(header.right() - 153., header.top() + 6., 153., 38.),
                        "Clear history",
                        false,
                        enabled,
                    ) {
                        let root = app.root()?;
                        app.confirm(
                            crate::desktop::Confirmation::Destructive,
                            "Clear history",
                            "Remove the fulfilled watch history for this server?",
                            "Clear",
                            move |app| {
                                mods::clear_watch_history(&root)?;
                                app.refresh_watches()
                            },
                        );
                    }
                    for item in &self.history {
                        let r = row(ui, 46.);
                        item.show(ui, r.shrink2(vec2(0., 2.)));
                    }
                }
                Ok(())
            })
            .inner
    }
}
impl Desktop {
    pub(in crate::desktop) fn refresh_watches(&mut self) -> Result<()> {
        if self.server.versions.plan.is_some() {
            let watched = mods::watches(&self.root()?)?;
            if let Some(plan) = &mut self.server.versions.plan {
                plan.changes.watched = watched;
            }
        }
        if self.server.versions.watches.is_some() {
            let mut current = Watches::load(self)?;
            current.preferences = self
                .server
                .versions
                .watches
                .as_ref()
                .and_then(|v| v.preferences);
            self.server.versions.watches = Some(current);
        }
        Ok(())
    }
}
