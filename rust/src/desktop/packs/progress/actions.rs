use super::*;

impl Packs {
    pub(super) fn removing(&self) -> Option<bool> {
        match self.review.as_ref()?.action {
            Action::Detach => Some(false),
            Action::Uninstall => Some(true),
            _ => None,
        }
    }
}

impl Desktop {
    pub(in crate::desktop) fn show_previous_operation(&mut self, ticket: &Ticket) -> Result<()> {
        ensure!(
            ticket.purpose.new_server()
                && matches!(ticket.outcome, Outcome::Cancelled | Outcome::Failed)
                && !self.busy(),
            "Choose a finished setup"
        );
        ticket.check(&self.profile.root)?;
        let mut view = Operation::new(ticket.clone());
        view.retained = Download::load(&self.profile.root, ticket)?;
        view.before_commit = ticket.outcome == Outcome::Cancelled || view.retained.is_some();
        self.cancel_source();
        self.setup = Default::default();
        self.go(Page::PackSetup);
        self.pack.operation = Some(view);
        Ok(())
    }

    // A retry always builds a fresh plan, even when the same archive is
    // still available. Never replay decisions or install without review.
    fn review_again(&mut self, view: &Operation) -> Result<()> {
        ensure!(
            view.retry && !self.busy(),
            "Review the current selection first"
        );
        view.ticket.check(&self.profile.root)?;
        if view.ticket.purpose.new_server() {
            ensure!(
                self.page == Page::PackSetup
                    && self.setup.folder.as_ref() == Some(&view.ticket.path),
                "The destination changed"
            );
        } else {
            let selected = self.selected()?;
            ensure!(
                self.page == Page::Modpack
                    && selected.id == view.ticket.server_id
                    && selected.path == view.ticket.path,
                "The selected instance changed"
            );
        }
        if view.ticket.purpose == Purpose::Verify {
            return self.verify_pack();
        }
        let removing = self.pack.removing();
        self.pack.review = None;
        self.pack.target = None;
        self.pack.decisions.clear();
        self.pack.resolved = false;
        self.pack.eula = false;
        self.pack.acknowledge_digest = false;
        self.pack.acknowledge_downgrade = false;
        if let Some(uninstall) = removing {
            self.review_removal(uninstall)
        } else {
            self.review_pack()
        }
    }

    pub(super) fn operation_action(&mut self, mut view: Operation, choice: Option<Request>) {
        match choice.filter(|_| !self.busy() && !self.quit) {
            Some(Request::Mods)
                if view.outcome == Outcome::Completed && view.action == Some(Action::Detach) =>
            {
                self.cancel_source();
                self.open_installed(crate::mods::Location::Mods);
                return;
            }
            Some(Request::Return) => {
                if self.page == Page::PackSetup {
                    if view.outcome == Outcome::Completed {
                        if let Err(e) = self.reopen_setup(&view.ticket) {
                            view.issue(&format!("{e:#}"));
                            self.pack.operation = Some(view);
                        }
                    } else {
                        self.cancel_source();
                        self.setup = Default::default();
                    }
                } else {
                    self.cancel_source();
                    self.refresh_pack();
                }
                return;
            }
            Some(Request::Restore) => {
                self.cancel_source();
                self.open_restore_choices();
                return;
            }
            Some(Request::Change) => {
                self.another_asset();
                if self.page == Page::PackSetup && !self.pack.choosing {
                    self.setup = Default::default();
                }
                return;
            }
            Some(Request::Retry) => match self.review_again(&view) {
                Ok(()) => return,
                Err(e) => view.issue(&format!("{e:#}")),
            },
            Some(Request::Recover) => self.check_interrupted(),
            Some(Request::Repair) => {
                // Loading the original release only opens a fresh review.
                // Keep the report if the local archive picker is dismissed.
                match self.repair_pack() {
                    Ok(()) if self.busy() => return,
                    Ok(()) => {}
                    Err(e) => view.issue(&format!("{e:#}")),
                }
            }
            Some(action @ (Request::Open | Request::Remove)) => {
                if let Some(saved) = view.retained.clone() {
                    let ticket = view.ticket.clone();
                    let id = ticket.id;
                    if action == Request::Open {
                        self.run(
                            "Checking retained download",
                            move |hub, job| saved.open(&hub.profile, &ticket, &job),
                            |_, folder| preferences::open_folder(&folder),
                        );
                    } else {
                        self.run(
                            "Removing retained download",
                            move |hub, job| saved.remove(&hub.profile, &ticket, &job),
                            move |app, ()| {
                                if let Some(view) = &mut app.pack.operation
                                    && view.ticket.id == id
                                {
                                    view.retained = None;
                                    view.removed = true;
                                }
                                Ok(())
                            },
                        );
                    }
                }
            }
            Some(Request::Mods) | None => {}
        }
        self.pack.operation = Some(view);
    }
}
