use super::*;
use crate::{
    catalog,
    packs::notices::{Change, Notice},
};
use egui::{Id, Stroke};

fn message(note: &Notice, pack: &str, server: &str) -> String {
    let version = &note.release.version;
    match note.change {
        Change::Changed => format!(
            "The published files for {pack} {version} have changed. Review the release before updating {server}."
        ),
        Change::SelectAsset => {
            format!("Choose a server file for {pack} {version} on {server}.")
        }
        Change::Update | Change::Prerelease => {
            format!("{pack} {version} is available for {server}.")
        }
    }
}

impl Desktop {
    pub(super) fn check_pack_updates(&mut self) -> Result<()> {
        let inbox = self
            .inbox
            .clone()
            .context("Notification history is unavailable")?;
        let item = self.selected()?.clone();
        self.run(
            "Checking for updates…",
            move |hub, job| inbox.check_now(&item, &hub.web, &job),
            |app, found| {
                if found.is_some() {
                    app.notifications_open = true;
                } else {
                    app.notify("No newer matching version found.");
                }
                Ok(())
            },
        );
        Ok(())
    }
    pub(in crate::desktop) fn release_notifications(&mut self, ctx: &Context) {
        if !self.notifications_open {
            return;
        }
        let id = Id::new("app-notifications");
        let (Some(inbox), Some(item), Some(response), Some(installed)) = (
            self.inbox.clone(),
            self.instance.clone(),
            ctx.read_response(id),
            self.pack.current.clone(),
        ) else {
            self.notifications_open = false;
            return;
        };
        if self.page != Page::Modpack || self.preferences.open || self.sidebar || self.pack.sourcing
        {
            self.notifications_open = false;
            return;
        }
        let mut notes = inbox.list_for(&item.id);
        // Keep the server's history, but only count and highlight notices
        // for the current installation. open_release rechecks it on disk.
        let current = |n: &Notice| {
            self.server
                .pack_watch
                .as_ref()
                .is_some_and(|watch| n.identity == watch.identity)
        };
        notes.sort_by_key(|n| !current(n));
        let provider = installed
            .source
            .as_ref()
            .map(lifecycle::provider)
            .unwrap_or("local");
        let screen = ctx.content_rect();
        let w = (screen.width() - 24.).min(464.);
        let x = (response.rect.right() - w).max(screen.left() + 6.);
        let y = (response.rect.top() + 50.)
            .clamp(screen.top(), (screen.bottom() - 166.).max(screen.top()));
        let id = Id::new("modpack-notification-list");
        let mut selected = None;
        let mut closed = false;
        let modal = egui::Modal::new(id)
            .area(
                egui::Area::new(id)
                    .order(egui::Order::Foreground)
                    .movable(false)
                    .fade_in(false)
                    .fixed_pos(egui::pos2(x, y)),
            )
            .backdrop_color(Color32::TRANSPARENT)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let items = notes
                    .iter()
                    .map(|note| {
                        let title_h =
                            lines_height(ui, w - 178., note.change.title(), bold(16.), 24.);
                        let copy = if current(note) {
                            message(note, installed.title(), &item.name)
                        } else {
                            "This notice belongs to a previous installation.".into()
                        };
                        let h = lines_height(ui, w - 34., &copy, regular(16.), 23.2);
                        (note, copy, title_h, 60.3 + title_h + h)
                    })
                    .collect::<Vec<_>>();
                let list_h = if items.is_empty() {
                    68.8
                } else {
                    items.iter().map(|v| v.3).sum::<f32>()
                };
                let h = (64. + list_h).min(682.).min(screen.bottom() - y - 8.);
                ui.set_width(w);
                let r = row(ui, h);
                let shadow = egui::Shadow {
                    offset: [0, 18],
                    blur: 45,
                    spread: 0,
                    color: Color32::from_black_alpha(115),
                };
                ui.painter().add(shadow.as_shape(r, 12));
                surface(ui, r, 12, DARK, Stroke::new(1_f32, BORDER));
                let p = r.min + vec2(20., 31.);
                glyph(ui, p + vec2(8., 0.), Icon::Bell, 20., LIGHT);
                left(
                    ui,
                    p + vec2(31., 0.),
                    "Modpack notifications",
                    bold(18.),
                    WHITE,
                );
                closed = close_button(ui, at(r.right() - 48., r.top() + 13., 36., 36.), true);
                rule(ui, r.left() + 1., r.top() + 62., w - 2., BORDER);
                if items.is_empty() {
                    left(
                        ui,
                        p + vec2(0., 63.),
                        "No notifications yet",
                        regular(16.),
                        DIM,
                    );
                    return;
                }
                let content = at(r.left() + 1., r.top() + 63., w - 2., h - 64.);
                let render = |ui: &mut Ui| {
                    for (note, copy, title_h, height) in items {
                        let r = row(ui, height);
                        let button = hit_id(
                            ui,
                            ui.id().with(("release-notice", &note.id)),
                            r,
                            "Review details",
                            !self.busy(),
                        );
                        let unread = !note.read && current(note);
                        let bg = if unread { PANEL } else { DARK };
                        surface(ui, r, 0, tint(bg, &button), Stroke::NONE);
                        if unread {
                            surface(
                                ui,
                                at(r.left(), r.top(), 3., height),
                                1,
                                LIGHT,
                                Stroke::NONE,
                            );
                        }
                        let p = r.min + vec2(16., 13.6);
                        paragraph(
                            ui,
                            at(p.x, p.y, r.width() - 176., title_h),
                            note.change.title(),
                            bold(16.),
                            WHITE,
                            24.,
                            false,
                        );
                        let time = chrono::DateTime::from_timestamp(note.time, 0)
                            .map(|v| lifecycle::date(&v.to_rfc3339()))
                            .unwrap_or_default();
                        end(
                            ui,
                            egui::pos2(r.right() - 16., p.y + 9.),
                            time,
                            regular(13.),
                            MUTED,
                        );
                        paragraph(
                            ui,
                            at(p.x, p.y + title_h + 7.2, r.width() - 32., height),
                            &copy,
                            regular(16.),
                            DIM,
                            23.2,
                            false,
                        );
                        let footer = r.bottom() - 23.5;
                        truncate(
                            ui,
                            at(p.x, footer - 11., r.width() - 166., 22.),
                            &format!(
                                "{} · {}",
                                if current(note) { provider } else { "History" },
                                note.release.version
                            ),
                            regular(13.),
                            MUTED,
                            Align::Min,
                        );
                        end(
                            ui,
                            egui::pos2(r.right() - 16., footer),
                            if current(note) && note.change == Change::SelectAsset {
                                "Choose file"
                            } else {
                                "Review details"
                            },
                            medium(14.5),
                            LIGHT,
                        );
                        rule(ui, r.left(), r.bottom() - 1., r.width(), BUTTON);
                        focus(ui, &button);
                        if button.clicked() {
                            selected = Some(note.clone());
                        }
                    }
                };
                if list_h <= content.height() + 0.1 {
                    child(ui, content, "notes", render);
                } else {
                    scroll_box(ui, content, "notes", render);
                }
            });
        if modal.should_close() || closed || selected.is_some() {
            self.notifications_open = false;
        }
        if let Some(note) = selected {
            let result = inbox.read(&note.id).and_then(|_| self.open_release(note));
            self.handle(result);
        }
    }

    fn open_release(&mut self, note: Notice) -> Result<()> {
        let root = self.root()?;
        let pack = state::read(&root, Kind::Server)?;
        ensure!(
            self.id() == note.server
                && pack.as_ref().map(|p| p.fingerprint()).transpose()?.as_ref()
                    == Some(&note.identity),
            "The installed pack has changed. Open Modpack to review the current version."
        );
        let source = pack
            .and_then(|p| p.source)
            .context("Missing release information")?;
        let release = note.release;
        match &source.identity {
            Identity::Github {
                repository_id,
                github_owner,
                github_repo,
                ..
            } => {
                let gh = Github {
                    owner: github_owner.clone(),
                    repo: github_repo.clone(),
                    tag: None,
                };
                let repo = repository_id.clone();
                self.run(
                    "Opening release",
                    move |hub, job| {
                        let next = gh.exact(&hub.web, &repo, &release.id)?;
                        ensure!(
                            next.tag == release.version,
                            "The published release changed. Check for updates again."
                        );
                        let previous = source.github_release(&hub.web)?;
                        job.check()?;
                        ensure!(
                            state::read(&root, Kind::Server)?
                                .context("Missing pack")?
                                .fingerprint()?
                                == note.identity,
                            "The installed pack changed"
                        );
                        let action = if previous.id == next.id {
                            Action::Switch
                        } else {
                            github::change(&previous.published, &next.published)?
                        };
                        Ok((next, action))
                    },
                    |app, (next, change)| {
                        app.available_versions()?;
                        app.pack.include_prerelease = next.prerelease;
                        app.pack
                            .github
                            .open(&next, app.pack.current.as_deref(), Kind::Server);
                        app.pack.change = Some(change);
                        Ok(())
                    },
                );
            }
            Identity::Modrinth { project_id, .. } => {
                let project = project_id.clone();
                self.run(
                    "Opening release",
                    move |hub, job| {
                        let versions = catalog::versions(&hub.web, &project, "modpack", "", "")?;
                        ensure!(
                            versions.iter().any(|v| v.project == project
                                && v.id == release.id
                                && v.number == release.version),
                            "The notified version changed. Check for updates again."
                        );
                        let details = catalog::pack_details(&hub.web, &project);
                        job.check()?;
                        ensure!(
                            state::read(&root, Kind::Server)?
                                .context("Missing pack")?
                                .fingerprint()?
                                == note.identity,
                            "The installed pack changed"
                        );
                        Ok((
                            catalog::Hit {
                                title: source.title,
                                project_id: project,
                                ..Default::default()
                            },
                            versions,
                            details,
                            release,
                        ))
                    },
                    |app, (hit, versions, details, release)| {
                        app.cancel_source();
                        app.pack.tab = 1;
                        app.pack.sourcing = true;
                        app.pack.choosing = true;
                        app.pack.mode = 0;
                        app.pack.versions = true;
                        app.pack.include_prerelease = release.preview;
                        app.pack.picker.project = Some((hit, versions));
                        app.pack.picker.details = Some(details);
                        app.pack.requested_version = Some(release.id);
                        Ok(())
                    },
                );
            }
            Identity::Local { .. } => anyhow::bail!("Local archives have no release history"),
        }
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::desktop) fn fixture_overview_update(&mut self) -> Result<()> {
        self.fixture_lifecycle("pack-notes")?;
        let mut batch = crate::transaction::Batch::start(&self.root()?)?;
        state::save_server(&mut batch, self.pack.current()?.as_ref(), None)?;
        batch.commit(&Job::default())?;
        self.notifications_open = false;
        self.go(Page::Dashboard);
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn fixture_notice(&mut self, name: &str) -> Result<()> {
        use crate::packs::notices::{Release, Watch};
        if name == "pack-notes" {
            let installed = Release {
                id: "1".into(),
                version: "1.0.0".into(),
                published: 20,
                preview: false,
                assets: None,
                complete: true,
            };
            let update = Release {
                id: "2".into(),
                version: "1.2.3".into(),
                published: 100,
                ..installed.clone()
            };
            let watch = Watch {
                identity: self.pack.current()?.fingerprint()?,
                server: self.id(),
                installed,
            };
            self.server.pack_watch = Some(watch.clone());
            self.inbox
                .as_ref()
                .unwrap()
                .record(&watch, Some(update), 1_797_597_000)?;
        }
        self.notifications_open = true;
        Ok(())
    }
}
