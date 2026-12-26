use super::*;

pub(super) const SIGN_IN: &str = "Signing in with Microsoft";
pub(super) const CHECK: &str = "Checking saved login";
pub(super) const REUSE: &str = "Using saved account";

impl Desktop {
    pub(in crate::desktop) fn signing_in(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.label == SIGN_IN)
    }
    pub(in crate::desktop) fn checking_login(&self) -> bool {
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
        self.friend.avatar = None;
        self.friend.retry_saved = true;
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
        if (self.signing_in() || self.checking_login())
            && self.task.as_ref().is_some_and(|t| t.job.request_cancel())
        {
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
        if self.checking_login()
            && let Some(task) = &self.task
        {
            let age = task.started.elapsed().as_secs();
            let stopping = task.job.check().is_err();
            let facts = task.job.facts();
            let phase = match facts.get("step").and_then(|step| step.as_str()) {
                Some("refresh") => "Renewing Microsoft session",
                Some("sign-in")
                    if facts.get("provider").and_then(|v| v.as_str()) == Some("Xbox") =>
                {
                    "Signing in to Xbox"
                }
                Some("authorization") => "Checking Xbox access",
                Some("sign-in") => "Connecting to Minecraft",
                Some("ownership") => "Verifying Java Edition",
                Some("profile") => "Loading Minecraft profile",
                _ => "Preparing account",
            };
            let body = r.shrink2(vec2(16., 0.));
            let cancel = at(body.right() - 107., body.center().y - 20., 107., 40.);
            let label = at(body.left(), body.center().y - 24., body.width() - 119., 24.);
            truncate(
                ui,
                label,
                "Checking saved login…",
                medium(17.),
                WHITE,
                Align::Min,
            );
            truncate(
                ui,
                label.translate(vec2(0., 25.)),
                &format!("{phase}  ·  {age}s"),
                regular(14.),
                DIM,
                Align::Min,
            );
            if pack_button(
                ui,
                cancel,
                if stopping { "Stopping…" } else { "Cancel" },
                false,
                !stopping && !task.job.committing(),
            ) {
                self.reset_login();
            }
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
    use crate::desktop::test_surface::{Surface, click, label};

    #[test]
    #[ignore = "Paint and cancel a 31-second stalled account check in an optimized build"]
    fn the_player_can_cancel_a_slow_login_after_thirty_one_seconds() -> Result<()> {
        use crate::net::transfer;
        use egui::Event::PointerMoved;
        use std::{net::TcpListener, thread};
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let profile = root.dir("profile")?;
        let item = Instance::new(Kind::Client, "Slow login", root.dir("test")?.path())?;
        Profile::open(profile.path())?.edit(|p| p.register(item))?;
        let mut app = Desktop::open(profile.path(), &Context::default())?;
        let mut surface = Surface::new(800, 600);
        for _ in 0..4 {
            surface.frame(&mut app, vec![]);
        }
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/simulated", listener.local_addr()?);
        app.friend.retry_saved = true;
        app.start_player_login(CHECK, move |_, job| {
            let web = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(60))
                .build()?;
            job.annotate(serde_json::json!({"provider":"Minecraft","step":"profile"}));
            transfer::send(web.get(url), job)?;
            anyhow::bail!("The simulated service should never reply")
        });
        let start = Instant::now();
        let mut samples = vec![];
        let mut seconds = std::collections::HashSet::new();
        let mut events = vec![];
        let target = loop {
            let (shapes, times) = surface.frame(&mut app, events);
            let target = label(&shapes, "Cancel");
            samples.push(times[2]);
            for shape in &shapes {
                if let egui::epaint::Shape::Text(text) = &shape.shape
                    && text.galley.text().starts_with("Loading Minecraft profile")
                {
                    seconds.insert(text.galley.text().to_string());
                }
            }
            if start.elapsed() >= Duration::from_secs(31) {
                break target;
            }
            events = vec![PointerMoved(if samples.len() % 2 == 1 {
                target
            } else {
                egui::Pos2::ZERO
            })];
            thread::sleep(Duration::from_millis(75));
        };
        let cancel_at = Instant::now();
        for pressed in [true, false] {
            surface.frame(&mut app, vec![PointerMoved(target), click(target, pressed)]);
        }
        super::super::tests::settle(&mut app, |app| !app.busy());
        let (shapes, _) = surface.frame(&mut app, vec![]);
        let elapsed = cancel_at.elapsed();
        label(&shapes, "Retry saved login");
        assert!(app.friend.name().is_none());
        assert!(seconds.len() >= 28);
        assert!(elapsed < Duration::from_secs(2));
        samples.sort_unstable();
        println!(
            "LOGIN seconds={} frames={} p50_us={} p95_us={} max_us={} cancel_to_retry_ms={}",
            seconds.len(),
            samples.len(),
            samples[samples.len() / 2],
            samples[samples.len() * 95 / 100],
            samples.last().unwrap(),
            elapsed.as_millis()
        );
        Ok(())
    }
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
    fn dismissing_a_slow_saved_check_ignores_late_success_without_retrying() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = Desktop::open(temp.path(), &Context::default())?;
        for action in [CHECK, REUSE] {
            let job = pending(&mut app);
            app.task.as_mut().unwrap().label = action.into();
            let _ = app.sender.send(Event::Completed(
                app.epoch,
                job.clone(),
                Ok(Box::new(|_| {
                    panic!("Late response restored the cancelled player")
                })),
            ));
            assert!(app.reset_login(), "a saved login cannot be cancelled");
            assert!(job.check().is_err());
            app.dispatch();
            app.poll_client();
            assert!(!app.busy() && app.friend.name().is_none());
        }
        Ok(())
    }

    #[test]
    fn automatic_login_never_hides_behind_the_previous_launch_error() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let profile = root.dir("profile")?;
        let client = Instance::new(Kind::Client, "QA client", root.dir("client")?.path())?;
        Profile::open(profile.path())?.edit(|p| p.register(client))?;
        let mut app = Desktop::open(profile.path(), &Context::default())?;
        app.friend.account = Some("TestPlayer".into());
        app.friend.expires_at = 0;
        app.fixture_launch_error();
        app.poll_client();
        assert!(!app.busy(), "A login started behind the error screen");
        app.friend.launch_failure = None;
        app.poll_client();
        assert!(app.checking_login());
        app.reset_login();
        super::super::tests::settle(&mut app, |app| !app.busy());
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
