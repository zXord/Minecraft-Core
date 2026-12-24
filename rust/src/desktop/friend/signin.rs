use super::*;

pub(super) const SIGN_IN: &str = "Signing in with Microsoft";
pub(super) const CHECK: &str = "Checking saved login";
pub(super) const REUSE: &str = "Using saved account";

impl Desktop {
    pub(in crate::desktop) fn signing_in(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.label == SIGN_IN)
    }
    fn checking_login(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|t| matches!(t.label.as_str(), CHECK | REUSE))
    }
    pub(in crate::desktop) fn showing_signin(&self) -> bool {
        (self.page == Page::ClientSetup
            || self.kind() == Some(Kind::Client)
                && matches!(self.page, Page::Play | Page::Mods | Page::Settings))
            && (self.signing_in() || self.checking_login())
    }
    pub(super) fn refresh_saved_login(&mut self) {
        let id = self.id();
        self.friend.account = None;
        self.friend.session = None;
        self.start_player_login(CHECK, move |hub, job| hub.login(&id, job));
    }

    pub(super) fn start_player_login(
        &mut self,
        action: &'static str,
        get: impl FnOnce(&Hub, &Job) -> Result<Account> + Send + 'static,
    ) {
        let setup = self.page == Page::ClientSetup;
        let id = self.id();
        self.run(
            action,
            move |hub, job| {
                let account = get(&hub, &job)?;
                job.check()?;
                ensure!(
                    !account.due(chrono::Utc::now().timestamp()),
                    "Sign in again with Microsoft."
                );
                // Don't write credentials for a wizard that may be abandoned.
                // The CHECK path refreshes this same client's account in Hub.
                // REUSE is an explicit choice to store it in a second client.
                if !setup && matches!(action, SIGN_IN | REUSE) {
                    job.begin_commit()?;
                    account.save(&hub.profile, &id)?;
                }
                Ok(account)
            },
            move |app, account| {
                if setup {
                    if app.page == Page::ClientSetup {
                        app.setup.player = Some(account);
                    }
                } else {
                    app.friend.set_player(account);
                    if app.page == Page::Mods {
                        app.refresh_content();
                    } else if app.friend.session.is_none() && app.friend.paired() {
                        app.reconnect();
                    }
                }
                Ok(())
            },
        );
    }

    pub(in crate::desktop) fn signin_height(&self, compact: bool) -> Option<f32> {
        if self.checking_login() {
            return Some(83.);
        }
        self.signing_in()
            .then_some(if compact { 135. } else { 159. })
    }
    fn reset_login(&mut self) -> bool {
        if self.signing_in() && self.task.as_ref().is_some_and(|t| t.job.request_cancel()) {
            self.friend.browser = None;
            self.clear_notices();
            return true;
        }
        false
    }
    pub(in crate::desktop) fn browser_prompt(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        compact: bool,
    ) -> bool {
        if self.checking_login() {
            mid(ui, r.center(), "Checking saved login…", medium(18.), DIM);
            return true;
        }
        if !self.signing_in() {
            return false;
        }
        let center = r.center_top() + vec2(0., if compact { 23. } else { 33. });
        mid(ui, center, "Microsoft sign-in", bold(21.), WHITE);
        let url = self.friend.browser.as_ref();
        let note = if url.is_some() {
            "Finish signing in through your browser."
        } else {
            "Opening your browser…"
        };
        mid(ui, center + vec2(0., 31.), note, regular(16.), DIM);
        let enabled = self
            .task
            .as_ref()
            .is_some_and(|t| !t.job.committing() && t.job.check().is_ok());
        let y = r.bottom() - if compact { 49. } else { 61. };
        let open = at(center.x - 165., y, 194., 41.);
        if let Some(url) = url
            && pack_button(ui, open, "Open browser again", false, enabled)
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        let cancel = at(
            if url.is_some() {
                open.right() + 12.
            } else {
                center.x - 62.
            },
            y,
            124.,
            41.,
        );
        if pack_button(ui, cancel, "Cancel", false, enabled) {
            self.reset_login();
        }
        true
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    fn pending(app: &mut Desktop) -> Job {
        let job = Job::observed();
        app.task = Some(Task {
            label: SIGN_IN.into(),
            job: job.clone(),
            started: Instant::now(),
        });
        job
    }
    #[test]
    fn reset_wins_against_a_late_code_and_result_but_never_interrupts_saving() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = Desktop::open(temp.path(), &Context::default())?;
        let job = pending(&mut app);
        let epoch = app.epoch;
        let _ = app.sender.send(Event::Browser(
            epoch,
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize".into(),
        ));
        let _ = app.sender.send(Event::Completed(
            epoch,
            job.clone(),
            Ok(Box::new(|_| panic!("Cancelled sign-in completed"))),
        ));
        assert!(app.reset_login());
        assert!(job.check().is_err());
        app.dispatch();
        assert!(app.friend.browser.is_none() && !app.busy() && app.notice.is_none());
        let job = pending(&mut app);
        job.begin_commit()?;
        assert!(!app.reset_login());
        job.check()?;
        Ok(())
    }

    #[test]
    fn saved_login_is_bound_to_the_client_and_does_not_restore_an_expired_player() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let profile = root.dir("profile")?;
        let client = Instance::new(Kind::Client, "QA client", root.dir("client")?.path())?;
        Profile::open(profile.path())?.edit(|p| p.register(client))?;
        let mut app = Desktop::open(profile.path(), &Context::default())?;
        let mut saved = auth::test_account();
        saved.save(&app.hub.profile, "other")?;
        app.refresh();
        assert!(app.friend.name().is_none());
        saved.save(&app.hub.profile, &app.id())?;
        app.refresh();
        assert_eq!(app.friend.name(), Some("TestPlayer"));
        saved.expires_at = 0;
        saved.save(&app.hub.profile, &app.id())?;
        app.refresh();
        assert!(app.friend.name().is_none());
        assert!(app.friend.host().is_err());
        Ok(())
    }
}
