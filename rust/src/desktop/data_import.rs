//! Keep a requested import with its profile until the user imports or declines.
//! Never persist source paths, selections or permission to replace game files.
use super::*;
use crate::{
    folder_import::{Group, Receipt, Review, Section, Totals},
    runtime::Runtime,
};
use egui::{Rect, Stroke};
use std::path::PathBuf;

mod view;

const SCAN: &str = "Reviewing previous data";
const APPLY: &str = "Importing game data";
const PENDING: &str = "importAfterSetup";

pub(super) fn operation(label: &str) -> bool {
    matches!(label, SCAN | APPLY)
}

pub(super) enum Dialog {
    Waiting {
        notified: bool,
    },
    Choose(Option<String>),
    Review {
        plan: Box<Review>,
        detail: Option<usize>,
        confirmed: bool,
    },
    Saved(Receipt),
}

enum Event {
    Close,
    Choose,
    Open(PathBuf),
    Accept,
}

impl setup::Wizard {
    pub(super) fn remember_import(&self, item: &mut Instance) {
        if self.import_after && !self.existing {
            item.extra.insert(PENDING.into(), true.into());
        }
    }
    pub(super) fn import_check(&mut self, ui: &mut Ui, area: Rect, enabled: bool) {
        let tip = "Review your old game folder before playing. The original stays in place.";
        check(
            ui,
            area,
            &mut self.import_after,
            "Import data after setup",
            enabled,
            15.,
        )
        .on_hover_text(tip);
    }
}

impl Desktop {
    fn requested_import(&self) -> bool {
        self.instance
            .as_ref()
            .is_some_and(|i| i.extra.get(PENDING).and_then(|v| v.as_bool()) == Some(true))
    }
    pub(super) fn restore_data_import(&mut self) {
        self.offer_data_import(self.requested_import());
    }
    fn dismiss_import_request(&mut self) {
        if !self.requested_import() {
            return;
        }
        let id = self.id();
        let result = self.profile.edit(|data| {
            let index = data.index(&id)?;
            data.instances[index].extra.remove(PENDING);
            Ok(())
        });
        if result.is_ok()
            && let Some(item) = &mut self.instance
        {
            item.extra.remove(PENDING);
        }
        self.handle(
            result.context("Couldn’t save the dismissal. The import prompt may appear again."),
        );
    }
    pub(super) fn offer_data_import(&mut self, requested: bool) {
        if requested {
            self.data_import = Some(Dialog::Waiting { notified: false });
        }
    }
    pub(super) fn import_visible(&self) -> bool {
        !matches!(self.data_import, None | Some(Dialog::Waiting { .. }))
    }
    pub(super) fn show_import_error(&mut self, label: &str, message: &str) -> bool {
        if !operation(label) {
            return false;
        }
        self.check_interrupted();
        if self.recovery.is_some() {
            self.data_import = None;
            return false;
        }
        self.data_import = Some(Dialog::Choose(Some(message.to_owned())));
        true
    }
    fn import_runtime(&self) -> Result<Option<Runtime>> {
        let item = self.selected()?;
        ensure!(
            !self.busy() && !self.hub.active(&item.id) && !self.hub.hosting(&item.id),
            "Stop the game and server sharing before importing."
        );
        if item.kind == Kind::Server || item.is_standalone() {
            return Ok(None);
        }
        ensure!(
            self.friend.name().is_some() && self.friend.session.is_some(),
            "Connect to the host before importing."
        );
        ensure!(
            self.client_content_ready(),
            "Finish syncing the server’s files first."
        );
        Ok(Some(crate::management::required_runtime(
            &self.friend.info,
        )?))
    }
    pub(super) fn open_data_import(&mut self) {
        match self.import_runtime() {
            Ok(_) => {
                self.friend.stop_poll();
                self.data_import = Some(Dialog::Choose(None));
            }
            Err(error) => self.notify(error.to_string()),
        }
    }
    pub(super) fn review_data_folder(&mut self, path: PathBuf) -> Result<()> {
        let remote = self.import_runtime()?;
        let id = self.id();
        self.data_import = None;
        self.run(
            SCAN,
            move |hub, job| {
                let review = Review::inspect(&hub, &id, remote.as_ref(), &path, &job)?;
                job.annotate(serde_json::json!({
                    "matchingFiles": review.matching,
                    "importGroups": review.groups.len(),
                    "proposedBytes": review.totals().bytes,
                }));
                Ok(review)
            },
            |app, plan| {
                ensure!(
                    app.id() == plan.profile_id(),
                    "Select the same profile and review again."
                );
                app.data_import = Some(Dialog::Review {
                    plan: Box::new(plan),
                    detail: None,
                    confirmed: false,
                });
                Ok(())
            },
        );
        Ok(())
    }
    fn accept_data_import(&mut self) -> Result<()> {
        let remote = self.import_runtime()?;
        let Some(Dialog::Review {
            plan,
            detail: None,
            confirmed,
        }) = self.data_import.take()
        else {
            anyhow::bail!("Review the previous files first.");
        };
        ensure!(
            plan.profile_id() == self.id(),
            "Review the selected profile again."
        );
        ensure!(
            confirmed || view::risk(&plan).is_none(),
            "Confirm the reviewed changes first."
        );
        self.server.pending.stop();
        self.run(
            APPLY,
            move |hub, job| {
                let receipt = plan.apply(&hub, remote.as_ref(), &job)?;
                job.annotate(serde_json::json!({
                    "importedFiles": receipt.totals.files,
                    "importedBytes": receipt.totals.bytes,
                    "savedOriginals": receipt.totals.originals,
                }));
                Ok(receipt)
            },
            |app, receipt| {
                app.dismiss_import_request();
                app.preferences.size = None;
                app.server.pending = Default::default();
                app.content = Default::default();
                app.copies.stop_reading();
                app.copies = Default::default();
                app.pack = Default::default();
                app.verifications = Default::default();
                app.refresh();
                if app.recovery.is_none() {
                    app.data_import = Some(Dialog::Saved(receipt));
                }
                Ok(())
            },
        );
        Ok(())
    }

    pub(super) fn show_import(&mut self, ctx: &Context) {
        if self.data_import.is_none()
            || self.busy()
            || self.confirm.is_some()
            || self.preferences.open
            || self.sidebar
            || self.recovery.is_some()
            || self.notifications_open
            || self.updates.popup
            || self.downloads.visible()
            || self.pack.operation_active()
        {
            return;
        }
        if let Some(Dialog::Waiting { notified }) = &self.data_import {
            if !matches!(self.page, Page::Play | Page::Settings | Page::Dashboard) {
                return;
            }
            if self.import_runtime().is_err() {
                if !*notified {
                    self.data_import = Some(Dialog::Waiting { notified: true });
                    self.notify("Import will open after you sync the server’s files.");
                }
                return;
            }
            self.open_data_import();
        }
        let Some(item) = self.instance.as_ref() else {
            self.data_import = None;
            return;
        };
        let action = match self.data_import.as_mut() {
            Some(Dialog::Choose(message)) => view::choose(ctx, item, message.as_deref()),
            Some(Dialog::Review {
                plan,
                detail,
                confirmed,
            }) => view::review(ctx, item, plan, detail, confirmed),
            Some(Dialog::Saved(receipt)) => view::complete(ctx, item, receipt),
            _ => None,
        };
        match action {
            None => {}
            Some(Event::Close) => {
                let refresh =
                    matches!(self.data_import, Some(Dialog::Saved(_))) && self.friend.paired();
                self.dismiss_import_request();
                self.data_import = None;
                if refresh {
                    self.reconnect();
                }
            }
            Some(Event::Open(path)) => self.handle(preferences::open_folder(&path)),
            Some(Event::Choose) => self.choose_directory(picker::Purpose::Import),
            Some(Event::Accept) => {
                let result = self.accept_data_import();
                self.handle(result);
            }
        }
    }
}
