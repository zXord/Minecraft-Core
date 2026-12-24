use super::*;
use crate::packs::{
    operations::{self, Outcome, Ticket},
    plan,
};
use egui::Rect;

#[derive(Clone)]
pub(super) enum Entry {
    Setup(Ticket),
    Registered(Instance),
}
impl Entry {
    fn label(&self) -> String {
        match self {
            Self::Setup(ticket) => {
                let status = match ticket.outcome {
                    Outcome::Pending => "pending",
                    Outcome::Completed => "installed",
                    Outcome::Failed => "failed",
                    Outcome::Cancelled => "cancelled",
                    Outcome::Recovery => "needs recovery",
                    Outcome::RolledBack => "restored",
                };
                format!(
                    "{} · {status} · {}",
                    ticket.name,
                    ticket
                        .started
                        .with_timezone(&chrono::Local)
                        .format("%e %b %Y, %H:%M")
                )
            }
            Self::Registered(item) => item.name.clone(),
        }
    }
}

impl Desktop {
    pub(in crate::desktop) fn check_for_setups(&mut self) {
        self.setup.has_history = operations::has_history(&self.profile.root)
            || self
                .profile
                .data
                .instances
                .iter()
                .any(|item| item.kind == Kind::Server);
    }
    pub(super) fn previous_height(&self) -> f32 {
        if !self.setup.show_previous && !self.setup.has_history {
            return 0.;
        }
        if !self.setup.show_previous {
            return 50.;
        }
        let len = self.setup.previous.as_ref().map_or(0, Vec::len);
        let page = self.setup.previous_visible;
        let rows = (len.min(page) + usize::from(len > page)).max(1);
        65. + 57. * rows as f32
    }
    fn read_previous(&mut self) {
        let profile = self.profile.root.clone();
        let instances = self.profile.data.instances.clone();
        self.setup.discovery_failed = false;
        self.setup.previous = None;
        self.run(
            "Finding previous servers",
            move |_, job| {
                let Ok(records) = operations::previous(&profile) else {
                    return Ok(None);
                };
                let captured: std::collections::HashSet<_> =
                    records.iter().map(|v| v.server_id.clone()).collect();
                let mut list = records.into_iter().map(Entry::Setup).collect::<Vec<_>>();
                // Include servers imported before the native job ledger existed.
                for item in instances {
                    job.check()?;
                    if item.kind == Kind::Server && !captured.contains(&item.id) {
                        list.push(Entry::Registered(item));
                    }
                }
                Ok(Some(list))
            },
            |app, entries| {
                app.setup.discovery_failed = entries.is_none();
                app.setup.previous = entries;
                app.setup.previous_visible = 50;
                Ok(())
            },
        );
    }

    pub(in crate::desktop) fn reopen_setup(&mut self, ticket: &Ticket) -> Result<()> {
        ensure!(
            ticket.purpose.new_server() && !self.busy(),
            "Select a previous server setup"
        );
        ticket.check(&self.profile.root)?;
        if matches!(ticket.outcome, Outcome::Cancelled | Outcome::Failed) {
            return self.show_previous_operation(ticket);
        }
        let item = ticket.target()?;
        if let Some(current) = self.profile.data.instances.iter().find(|i| i.id == item.id) {
            ensure!(
                current.kind == item.kind && current.path == item.path,
                "This server moved after setup"
            );
            return self.select(&item.id);
        }
        plan::check_recovery_location(&item, &self.profile.data.instances)?;
        let root = item.root()?;
        ensure!(
            root != self.profile.root && !self.profile.root.path().starts_with(root.path()),
            "Choose a separate server folder"
        );
        self.profile.check_folder(&root, Kind::Server)?;
        if crate::transaction::needs_recovery(&root)? {
            self.setup.folder = Some(item.path);
            self.setup.name = item.name;
            self.setup.recovering = Some(ticket.clone());
            self.recovery = Some(recovery::Pending::new(root, Some(Kind::Server), None));
            return Ok(());
        }
        let recovered=ticket.recover_target(&self.profile.root)
            .context("This exact setup could not be confirmed. Refresh previous setups or start a fresh review.")?;
        if ticket.outcome == Outcome::Pending {
            ticket.finish(&self.profile.root, Outcome::Completed)?;
        }
        self.register(recovered)
    }

    fn inspect_selected_setup(&mut self, ticket: Ticket) {
        let result = (|| -> Result<()> {
            let current = Ticket::read(&self.profile.root, ticket.id)?;
            // A captured pending job can finish, but the plan, instance,
            // name and destination must still describe the same setup.
            let mut expected = ticket.clone();
            if expected.outcome == Outcome::Pending {
                expected.outcome = current.outcome;
            }
            ensure!(
                current == expected,
                "This setup changed. Refresh previous setups."
            );
            self.reopen_setup(&current)
        })();
        if let Err(e) = result {
            self.log(
                format!("Could not confirm the selected server setup. {e:#}"),
                true,
            );
            self.setup.unconfirmed = Some(ticket);
        } else {
            self.setup.unconfirmed = None;
        }
    }

    pub(in crate::desktop) fn launch_notice_height(&self) -> f32 {
        if self.setup.unconfirmed.is_some() {
            158.
        } else {
            0.
        }
    }
    pub(in crate::desktop) fn launch_notice(&mut self, ui: &mut Ui, area: Rect) {
        let Some(ticket) = self.setup.unconfirmed.clone() else {
            return;
        };
        let box_rect = at(area.left(), area.top() + 81.6, area.width(), 142.);
        surface(ui, box_rect, 8, rgb(0x282622), egui::Stroke::NONE);
        surface(
            ui,
            at(box_rect.left(), box_rect.top(), 4., box_rect.height()),
            2,
            WARN,
            egui::Stroke::NONE,
        );
        let inner = box_rect.shrink(16.);
        paragraph(
            ui,
            at(inner.left(), inner.top(), inner.width(), 48.),
            "Check whether the server started before trying again.",
            regular(16.),
            WHITE,
            24.,
            false,
        );
        let check = at(inner.left(), inner.bottom() - 45.81, inner.width(), 45.81);
        if pack_button(ui, check, "Check exact launch status", false, !self.busy()) {
            self.inspect_selected_setup(ticket);
        }
    }

    pub(in crate::desktop) fn previous_setups(&mut self, ui: &mut Ui, r: Rect) {
        let top = at(
            r.left(),
            r.top(),
            r.width() - if self.setup.show_previous { 133. } else { 0. },
            50.,
        );
        let clicked = hit(ui, top, "Previous server setups", true);
        scene::glass(ui, r, 14);
        glyph(
            ui,
            top.left_center() + vec2(18., 0.),
            if self.setup.show_previous {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            },
            17.,
            DIM,
        );
        left(
            ui,
            top.left_center() + vec2(33., 0.),
            "Previous server setups",
            medium(16.),
            WHITE,
        );
        focus(ui, &clicked);
        if clicked.clicked() {
            self.setup.show_previous = !self.setup.show_previous;
            if self.setup.show_previous && self.setup.previous.is_none() && !self.busy() {
                self.read_previous();
            }
            return;
        }
        if !self.setup.show_previous {
            return;
        }
        let x = r.left() + 17.;
        let w = r.width() - 34.;
        if ActionStyle::Quiet.button(
            ui,
            at(r.right() - 130., r.top() + 4., 118., 42.),
            Some(Icon::RefreshCw),
            "Refresh",
            !self.busy(),
            16.,
        ) {
            self.read_previous();
        }
        rule(ui, x, r.top() + 51., w, BORDER);
        let button = |i: usize| at(x, r.top() + 60. + i as f32 * 57., w, 47.);
        if self.setup.previous.as_ref().is_none_or(Vec::is_empty) {
            let message = if self.setup.discovery_failed {
                "Couldn’t read setup history. Try refreshing."
            } else if self.busy() {
                "Finding servers…"
            } else {
                "No saved setups in this profile."
            };
            left(ui, button(0).left_center(), message, regular(16.), DIM);
        }
        let mut choice = None;
        if let Some(entries) = &self.setup.previous {
            let maximum = self.setup.previous_visible;
            for (i, entry) in entries.iter().take(maximum).enumerate() {
                let label = entry.label();
                let rect = button(i);
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let resp = hit_id(
                    ui,
                    egui::Id::new(("setup-selection", i)),
                    rect,
                    &label,
                    !self.busy(),
                );
                surface(
                    ui,
                    rect,
                    8,
                    tint(PANEL, &resp),
                    egui::Stroke::new(1_f32, LINE),
                );
                truncate(
                    ui,
                    rect.shrink2(vec2(39., 4.)),
                    &label,
                    medium(16.),
                    WHITE,
                    egui::Align::Min,
                );
                glyph(
                    ui,
                    rect.left_center() + vec2(19., 0.),
                    Icon::History,
                    18.,
                    DIM,
                );
                glyph(
                    ui,
                    rect.right_center() - vec2(18., 0.),
                    Icon::ChevronRight,
                    18.,
                    DIM,
                );
                focus(ui, &resp);
                let path = match entry {
                    Entry::Setup(t) => &t.path,
                    Entry::Registered(i) => &i.path,
                };
                resp.clone()
                    .on_hover_text(format!("{label}\n{}", path.display()));
                if resp.clicked() && !self.busy() {
                    choice = Some(entry.clone());
                }
            }
            if entries.len() > maximum
                && pack_button(ui, button(maximum), "Show more", false, !self.busy())
            {
                self.setup.previous_visible += 50;
            }
        }
        if let Some(choice) = choice {
            match choice {
                Entry::Setup(ticket) => self.inspect_selected_setup(ticket),
                Entry::Registered(item) => {
                    let result = self.select(&item.id);
                    self.handle(result);
                }
            }
        }
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_previous(
        &mut self,
        name: &str,
        path: &std::path::Path,
    ) -> Result<()> {
        self.go(Page::Method);
        self.setup.show_previous = true;
        self.setup.previous = Some(Vec::new());
        if name == "previous-loaded" {
            let item = Instance::new(Kind::Server, "Test Server", path)?;
            let mut record = Ticket::begin(&self.profile.root, &item, operations::Purpose::Setup)?;
            record.id = "bb27c233-3501-4d41-ae8e-b8b222afa3dc".parse()?;
            self.setup.previous = Some(vec![Entry::Setup(record)]);
        }
        Ok(())
    }
}
