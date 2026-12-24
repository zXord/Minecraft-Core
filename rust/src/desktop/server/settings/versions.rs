use super::*;
use crate::{mods, runtime::Runtime};
#[cfg(test)]
mod fixtures;
mod progress;
mod receipt;
mod results;
mod watches;
mod workflow;
use watches::Watches;
use workflow::Review;

pub(in crate::desktop) struct VersionChoices {
    mc: String,
    releases: Vec<String>,
    loaders: Result<Vec<String>>,
}

#[derive(Default)]
pub(in crate::desktop::server) struct Versions {
    opened: bool,
    loading: bool,
    failed: Option<String>,
    watches: Option<Watches>,
    plan: Option<Review>,
    receipt: Option<receipt::Completion>,
    check_error: Option<String>,
    failure: Option<String>,
}

impl Versions {
    fn reset_report(&mut self) {
        self.plan = None;
        self.receipt = None;
        self.check_error = None;
        self.failure = None;
    }
}
impl ServerView {
    pub(in crate::desktop) fn version_choices(
        &mut self,
        result: Result<VersionChoices>,
        setup: &mut setup::Wizard,
    ) {
        let state = &mut self.versions;
        state.loading = false;
        match result {
            Ok(list) => {
                setup.releases = list.releases;
                if list.mc == setup.mc {
                    match list.loaders {
                        Ok(choices) => setup.loaders = choices,
                        Err(e) => state.failed = Some(e.to_string()),
                    }
                }
            }
            Err(e) => state.failed = Some(e.to_string()),
        }
    }
}

fn choice_label(current: Option<&str>, target: &str) -> String {
    if let Some(current) = current
        && !current.is_empty()
        && current != target
        && !target.is_empty()
    {
        return format!("{current} → {target}");
    }
    target.to_string()
}

impl Desktop {
    pub(in crate::desktop) fn reset_server_versions(&mut self) {
        self.server.versions = Versions::default();
    }
    fn request_server_versions(&mut self) {
        if std::mem::replace(&mut self.server.versions.opened, true)
            || self.server.managed
            || self.worker.is_none()
        {
            return;
        }
        self.fetch_versions();
    }
    fn fetch_versions(&mut self) {
        if self.server.versions.loading {
            return;
        }
        self.server.versions.loading = true;
        self.server.versions.failed = None;
        let epoch = self.epoch;
        let (tx, ctx, web) = (
            self.sender.clone(),
            self.repaint.clone(),
            self.hub.web.clone(),
        );
        let (mc, loader) = (self.setup.mc.clone(), self.setup.loader.clone());
        std::thread::spawn(move || {
            let result = install::versions(&web, false).map(|releases| {
                let loaders = if mc.is_empty() || loader == "vanilla" {
                    Ok(vec![])
                } else {
                    install::loaders(&web, &loader, &mc)
                };
                VersionChoices {
                    mc,
                    releases,
                    loaders,
                }
            });
            let _ = tx.send(Event::MinecraftVersions(epoch, result));
            ctx.request_repaint();
        });
    }
    pub(super) fn version_settings(&mut self, ui: &mut Ui, active: bool) -> Result<()> {
        self.request_server_versions();
        let enabled = !self.busy();
        let header = row(ui, 62.);
        glyph(
            ui,
            header.left_center() + vec2(15., 0.),
            Icon::Box,
            24.,
            DIM,
        );
        left(
            ui,
            header.left_center() + vec2(42., 0.),
            "Minecraft version",
            bold(22.),
            WHITE,
        );
        let watch = at(header.right() - 201., header.center().y - 20., 201., 40.);
        if self.server.managed {
            let panel = row(ui, 92.);
            surface(ui, panel, 10, PANEL, Stroke::new(1_f32, BORDER));
            left(
                ui,
                panel.left_center() + vec2(18., 0.),
                "Your modpack controls this server version.",
                medium(16.),
                DIM,
            );
            if pack_button(
                ui,
                at(panel.right() - 174., panel.center().y - 22., 156., 44.),
                "Open modpack",
                true,
                enabled,
            ) {
                self.go(Page::Modpack);
            }
            return Ok(());
        }
        if let Some(receipt) = &self.server.versions.receipt {
            if receipt.show(ui) {
                self.server.versions.receipt = None;
            }
            return Ok(());
        }
        let progress = self.version_task();
        if progress == Some(true)
            && let Some(task) = &self.task
        {
            let r = row(ui, 130.);
            progress::updating(ui, r, task);
            return Ok(());
        }
        let watching = self.server.versions.watches.is_some();
        if ActionStyle::Secondary.button(
            ui,
            watch,
            Some(Icon::Bell),
            if watching {
                "Hide watched mods"
            } else {
                "Watched mods"
            },
            enabled,
            16.,
        ) {
            self.server.versions.watches = if watching {
                None
            } else {
                Some(Watches::load(self)?)
            };
        }
        if let Some(mut list) = self.server.versions.watches.take() {
            let outcome = list.show(self, ui, enabled);
            self.server.versions.watches = Some(list);
            outcome?;
            row(ui, 14.);
        }
        let changed = self.version_picker(ui, enabled);
        let ready = !changed && self.setup.runtime().is_ok();
        let checked = ready
            && self
                .server
                .versions
                .plan
                .as_ref()
                .is_some_and(|p| self.setup.runtime().ok().as_ref() == Some(&p.runtime));
        if let Some(message) = &self.server.versions.failed {
            let r = row(ui, 52.);
            let err = at(r.left(), r.top(), r.width() - 142., r.height());
            truncate(ui, err, message, regular(15.), ERROR, Align::Min);
            ui.interact(err, ui.id().with("list-error"), egui::Sense::hover())
                .on_hover_text(message);
            if pack_button(
                ui,
                at(r.right() - 120., r.top() + 6., 120., 40.),
                "Retry",
                false,
                enabled,
            ) {
                self.fetch_versions();
            }
        }
        let actions = row(ui, 68.);
        let button = at(actions.right() - 209., actions.center().y - 22., 209., 44.);
        if !self.setup.mc.is_empty() {
            let java = crate::runtime::java_for(&self.setup.mc);
            let installed = self
                .server
                .java
                .as_ref()
                .is_some_and(|(n, p)| *n == java && p.is_some());
            let note = if installed {
                format!("Java {java} ready")
            } else {
                format!("Java {java} will be installed")
            };
            glyph(
                ui,
                actions.left_center() + vec2(13., 0.),
                Icon::Coffee,
                19.,
                if installed { GOOD } else { WARN },
            );
            left(
                ui,
                actions.left_center() + vec2(33., 0.),
                note,
                regular(15.),
                DIM,
            );
        }
        if !self.setup.mc.is_empty()
            && progress != Some(false)
            && pack_button(
                ui,
                button,
                "Check compatibility",
                !checked,
                enabled && ready,
            )
        {
            self.check_version()?;
        }
        if checked {
            let plan = self.server.versions.plan.as_mut().expect("checked plan");
            plan.changes.refresh();
            let area = row(ui, plan.changes.height(ui, ui.available_width()));
            if let Some((watch, active)) =
                plan.changes
                    .show(ui, area, &self.hub, &self.repaint, &plan.runtime, enabled)?
            {
                mods::watch(&self.root()?, &watch, active)?;
                self.refresh_watches()?;
            }
            let next = row(ui, 57.);
            if active {
                left(
                    ui,
                    next.left_center(),
                    "Stop the server before updating.",
                    medium(16.),
                    WARN,
                );
            }
            if pack_button(
                ui,
                at(next.right() - 225., next.center().y - 23., 225., 46.),
                "Update server",
                true,
                enabled && !active,
            ) {
                self.confirm_version()?;
            }
        } else if let Some(task) = self.task.as_ref().filter(|_| progress == Some(false)) {
            let r = row(ui, 78.);
            progress::checking(ui, r, task);
        } else if let Some(message) = self.server.versions.check_error.as_deref() {
            let r = row(
                ui,
                progress::failure_height(ui, ui.available_width(), Some(message)),
            );
            progress::failure(ui, r, "Compatibility check failed", message);
        }
        if let Some(message) = self.server.versions.failure.as_deref() {
            let r = row(
                ui,
                progress::failure_height(ui, ui.available_width(), Some(message)),
            );
            progress::failure(ui, r, "Update did not finish", message);
        }
        Ok(())
    }

    fn version_picker(&mut self, ui: &mut Ui, enabled: bool) -> bool {
        let loader = self.setup.loader != "vanilla" && !self.setup.mc.is_empty();
        let r = row(ui, 84.);
        let w = if loader {
            (r.width() - 14.) * 0.5
        } else {
            r.width()
        };
        let mc = at(r.left(), r.top() + 32., w, 44.);
        let loading = self.server.versions.loading;
        let from = self.server.config.version.as_deref();
        let text = if self.setup.mc.is_empty() {
            "Choose a version".into()
        } else {
            choice_label(from, &self.setup.mc)
        };
        let labels = self
            .setup
            .releases
            .iter()
            .map(|v| choice_label(from, v))
            .collect::<Vec<_>>();
        left(ui, r.min + vec2(0., 14.), "Minecraft", medium(15.), DIM);
        if !labels.is_empty() {
            if let Some(i) = select_box(ui, mc, &text, &labels, enabled && !loading, 16.)
                && self.setup.mc != self.setup.releases[i]
            {
                self.setup.mc = self.setup.releases[i].clone();
                self.server.versions.reset_report();
                self.get_loaders();
                return true;
            }
        } else if pack_button(
            ui,
            mc,
            if loading {
                "Loading versions…"
            } else {
                &text
            },
            false,
            enabled && !loading,
        ) {
            self.fetch_versions();
        }
        if loader {
            let from = self.server.config.loader_version.as_deref();
            let list = self
                .setup
                .loaders
                .iter()
                .map(|v| choice_label(from, v))
                .collect::<Vec<_>>();
            let label = loader_title(&self.setup.loader);
            left(ui, r.min + vec2(w + 14., 14.), label, medium(15.), DIM);
            let current = if self.setup.version.is_empty() {
                format!("Choose {label}")
            } else {
                choice_label(from, &self.setup.version)
            };
            let area = mc.translate(vec2(w + 14., 0.));
            if list.is_empty() {
                if pack_button(ui, area, &current, false, enabled && !loading) {
                    self.get_loaders();
                }
            } else if let Some(i) = select_box(ui, area, &current, &list, enabled && !loading, 16.)
                && self.setup.loaders[i] != self.setup.version
            {
                self.setup.version = self.setup.loaders[i].clone();
                self.server.versions.reset_report();
                return true;
            }
        }
        false
    }
}
fn version_badge(ui: &Ui, area: Rect, label: &str) -> Rect {
    let font = egui::FontId::monospace(14.4);
    let size = (width(ui, label, font.clone()) + 14.).min(area.width() * 0.6);
    let r = at(area.right() - size, area.top(), size, area.height());
    surface(
        ui,
        r,
        3,
        Color32::from_rgba_unmultiplied(79, 195, 247, 26),
        Stroke::NONE,
    );
    truncate(
        ui,
        r.shrink2(vec2(6., 0.)),
        label,
        font,
        LIGHT,
        Align::Center,
    );
    r
}
