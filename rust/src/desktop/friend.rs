use super::*;
use crate::{
    auth::{self, Account},
    client::{self, GameFiles},
    control::{Client, Source},
    management::{self, Changes, Invite, Session},
    packs::state,
    runtime::Runtime,
};
use serde_json::Value;
mod compatibility;
mod play;
mod profile;
mod settings;
mod sharing;
mod signin;
use egui::{Rect, Stroke, pos2};
pub(super) use sharing::{Files, alternative, has_catalog_ids, request_source, switch_label};
const STRIP: Color32 = DARK;
const CLIENT_GREEN: Color32 = GOOD;
const CLIENT_RED: Color32 = ERROR;
const CLIENT_AMBER: Color32 = WARN;

/// Both join forms use the same validation. Never echo a private link
/// or a parser diagnostic into a label, a notification or the app log.
pub(super) fn parse_player_invite(text: &str) -> Result<Invite, &'static str> {
    if text.trim().is_empty() {
        return Err("Invite link is required.");
    }
    Invite::parse(text).map_err(|problem| {
        let issue = problem.to_string();
        if issue.contains("secret") {
            "Missing key. Ask the host to use Copy invite."
        } else if issue.contains("fingerprint") {
            "Ask your host for a new invite link."
        } else if issue.contains("port") {
            "Invalid port. Ask your host for a new link."
        } else if issue.contains("host") {
            "Invalid address. Ask your host for a new link."
        } else {
            "Paste the complete invite link from your host."
        }
    })
}

#[derive(Default)]
pub(super) struct Friend {
    pub config: Client,
    inherited_source: Option<Source>,
    version: play::VersionSwitch,
    compatibility: compatibility::Compatibility,
    pub session: Option<Session>,
    pub info: Value,
    pub browser: Option<String>,
    pub managed: bool,
    pub files: GameFiles,
    launch_failure: Option<(String, u64)>,
    dismissed_exit: bool,
    pub changes: Changes,
    pub assets: [Changes; 2],
    pub asset_updates: content::Pending,
    required_assets: [Changes; 2],
    asset_offers: [Vec<Value>; 2],
    pub verified: bool,
    pub pack_problems: Vec<state::ClientProblem>,
    pub checked: Option<String>,
    loaded: bool,
    profile_pairing: bool,
    standalone: bool,
    last_status: Option<Instant>,
    last_inspection: Option<Instant>,
    pub(super) returning_to_play: bool,
    polling: Option<(Instant, Job)>,
    invite: String,
    pub(super) editing_invite: bool,
    account: Option<String>,
    avatar: Option<(uuid::Uuid, Option<String>)>,
    retry_saved: bool,
    expires_at: i64,
    accounts: Vec<(String, String, String)>,
    problem: Option<String>,
    fallback: Option<Source>,
}
// The original client uses instance.path as the key of instanceConfigs.
// Compare strings only. Never follow an unrelated path from an older store.
pub(super) fn saved_source(data: &crate::profile::Data, item: &Instance) -> Option<Source> {
    let configs = data.extra.get("instanceConfigs")?.as_object()?;
    let path = item.path.to_str()?;
    let normalized = |path: &str| {
        path.trim_end_matches(['/', '\\'])
            .replace('\\', "/")
            .to_lowercase()
    };
    let config = configs
        .get(path)
        .or_else(|| {
            let key = normalized(path);
            configs
                .iter()
                .find_map(|(p, value)| (normalized(p) == key).then_some(value))
        })
        .or_else(|| configs.get(&item.id))?;
    serde_json::from_value(config["downloadPreferences"]["primarySource"].clone()).ok()
}
impl Friend {
    fn asset_group(&self, required: bool) -> &[Changes; 2] {
        if required {
            &self.required_assets
        } else {
            &self.assets
        }
    }
    fn required_assets_ready(&self) -> bool {
        self.required_assets.iter().all(Changes::ready)
    }
    pub(super) fn ready(&self) -> bool {
        self.files == GameFiles::Ready
    }

    pub(super) fn forget_account(&mut self, id: &str) {
        self.accounts.retain(|(other, _, _)| other != id);
    }

    pub(super) fn set_config(&mut self, mut config: Client) {
        config.download_preferences.inherit(self.inherited_source);
        self.config = config;
    }
    pub fn load(&mut self, item: &Instance, hub: &Hub, data: &crate::profile::Data) -> Result<()> {
        self.standalone = item.is_standalone();
        let root = item.root()?;
        self.inherited_source = saved_source(data, item);
        self.set_config(Client::load(&root)?);
        let local = if self.standalone {
            self.files = GameFiles::Missing;
            Some(self.config.local_runtime(item)?)
        } else {
            ensure!(
                self.config.standalone_runtime.is_none(),
                "Reopen this folder as a Minecraft profile."
            );
            None
        };
        self.profile_pairing = Session::has_pairing(item)
            && self.config.extra.get("clientId").and_then(Value::as_str) == Some(item.id.as_str())
            && self
                .config
                .extra
                .get("serverProtocol")
                .and_then(Value::as_str)
                == Some("https");
        self.managed = state::active(&root, Kind::Client)?;
        let saved = Account::load(&hub.profile, &item.id)?;
        self.avatar = saved.as_ref().map(|a| (a.login.uuid, a.skin.clone()));
        self.expires_at = saved.as_ref().map_or(0, |a| a.expires_at);
        self.account = saved.map(|a| a.login.name);
        self.retry_saved &= self.account.is_some() && self.name().is_none();
        self.accounts = hub
            .instances()
            .into_iter()
            .filter(|i| i.kind == Kind::Client && i.id != item.id)
            .filter_map(|i| {
                let name = Account::load(&hub.profile, &i.id).ok()??.login.name;
                Some((i.id, i.name, name))
            })
            .collect();
        // Keep the saved account available for repair even if Minecraft's
        // version files cannot be read.
        if let Some(rt) = local {
            self.files = client::game_files(&root, &rt).context(
                "Can’t read the installation. Open Settings → Game files to restore Minecraft.",
            )?;
        } else if !self.loaded {
            self.compatibility.remember(&root);
            self.loaded = true;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn fixture_name(&mut self) {
        self.set_player(crate::auth::test_account());
    }
    #[cfg(test)]
    pub(super) fn fixture_incomplete_invite(&mut self) {
        self.invite = "https://new-host.example:8080/".into();
    }
    pub fn paired(&self) -> bool {
        if self.standalone || self.config.standalone_runtime.is_some() {
            return false;
        }
        self.profile_pairing
            || self
                .config
                .extra
                .get("inviteSecret")
                .and_then(Value::as_str)
                .is_some_and(|s| s.starts_with("dpapi:1:"))
    }
    pub fn connected(&mut self, session: Session, info: Value) {
        if self.info["appVersion"] != info["appVersion"] {
            self.version = Default::default();
        }
        self.session = Some(session);
        self.info = info;
        self.last_status = Some(Instant::now());
        self.last_inspection = self.last_status;
        self.checked = Some(chrono::Local::now().format("%-I:%M:%S %p").to_string());
        self.stop_poll();
        self.invite.clear();
        self.editing_invite = false;
        self.fallback = None;
    }
    pub(super) fn recently_inspected(&self) -> bool {
        self.returning_to_play
            && self.session.is_some()
            && self
                .last_inspection
                .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
    }
    pub fn matching(&self) -> bool {
        self.managed
            || !self.info["clientModpack"].is_null()
            || !self.info["clientModpackError"].is_null()
    }
    pub fn host(&self) -> Result<Session> {
        ensure!(!self.standalone, "This profile opens the Minecraft menu.");
        self.require_player()?;
        self.session
            .clone()
            .context("Connect to the management server first")
    }
    fn require_player(&self) -> Result<()> {
        ensure!(self.name().is_some(), "Sign in with Microsoft to connect.");
        Ok(())
    }
    pub(super) fn name(&self) -> Option<&str> {
        self.account
            .as_deref()
            .filter(|_| self.expires_at > chrono::Utc::now().timestamp().saturating_add(120))
    }
    pub(super) fn avatar(&self) -> Option<(uuid::Uuid, Option<&str>)> {
        self.name()?;
        self.avatar
            .as_ref()
            .map(|(id, skin)| (*id, skin.as_deref()))
    }
    fn set_player(&mut self, account: Account) {
        self.retry_saved = false;
        self.avatar = Some((account.login.uuid, account.skin));
        self.expires_at = account.expires_at;
        self.account = Some(account.login.name);
    }
    pub(super) fn stop_poll(&mut self) {
        if let Some((_, job)) = self.polling.take() {
            job.cancel();
        }
    }
    pub(super) fn cancel(&self) {
        self.compatibility.cancel();
        if let Some((_, job)) = &self.polling {
            job.cancel();
        }
    }
}
pub(super) enum Check {
    Status(Value),
    Full(Box<Connection>),
    Listing(Box<content::Snapshot>),
}
pub(super) struct Connection {
    session: Session,
    info: Value,
    managed: bool,
    files: GameFiles,
    changes: Changes,
    assets: [Changes; 2],
    required_assets: [Changes; 2],
    asset_offers: [Vec<Value>; 2],
    verified: bool,
    pack_problems: Vec<state::ClientProblem>,
    problem: Option<String>,
}
impl Connection {
    fn read(root: &Root, session: Session, job: &Job) -> Result<Self> {
        job.check()?;
        let info = session.info_with(job)?;
        let current = state::read(root, Kind::Client)?;
        let mut result = Self {
            session,
            info,
            managed: current.is_some(),
            files: GameFiles::Missing,
            changes: Changes::default(),
            assets: Default::default(),
            required_assets: Default::default(),
            asset_offers: Default::default(),
            verified: false,
            pack_problems: Vec::new(),
            problem: None,
        };
        let inspect = || -> Result<Changes> {
            let rt = management::reported_runtime(&result.info)?;
            result.files = client::game_files(root, &rt)?;
            if result.info["appVersion"] != management::VERSION {
                // Status is read-only. Any launch or sync still requires the
                // current application version via required_runtime.
                management::required_runtime(&result.info)?;
            }
            if let Some(pack) = current {
                ensure!(
                    serde_json::to_value(&pack.descriptor)? == result.info["clientModpack"]
                        && rt == pack.runtime,
                    "Update the matching client pack first."
                );
                result.pack_problems = state::client_problems(root, &pack, job)?;
                result.verified =
                    result.files == GameFiles::Ready && result.pack_problems.is_empty();
                Ok(Changes::default())
            } else {
                ensure!(
                    result.info["clientModpack"].is_null(),
                    "Install the matching client pack first."
                );
                let config = Client::load(root)?;
                let selected = config.selection("mods")?;
                let changes = management::changes(
                    root,
                    "mods",
                    management::offered_mods(&result.info)?,
                    &selected,
                    job,
                )?;
                for (i, kind) in ["shaderpacks", "resourcepacks"].into_iter().enumerate() {
                    job.check()?;
                    let offered = result
                        .session
                        .assets_with(kind, job)
                        .context("Could not check the host's required files. Refresh to retry.")?;
                    let selected = offered
                        .iter()
                        .filter_map(|v| v["fileName"].as_str().map(str::to_owned))
                        .collect::<Vec<_>>();
                    let required = offered
                        .iter()
                        .filter(|v| management::required_download(v, false))
                        .filter_map(|v| v["fileName"].as_str())
                        .collect::<std::collections::HashSet<_>>();
                    let mut changes = management::changes(root, kind, &offered, &selected, job)?;
                    let must = &mut result.required_assets[i];
                    (must.missing, changes.missing) = changes
                        .missing
                        .into_iter()
                        .partition(|name| required.contains(name.as_str()));
                    (must.changed, changes.changed) = changes
                        .changed
                        .into_iter()
                        .partition(|name| required.contains(name.as_str()));
                    result.assets[i] = changes;
                    result.asset_offers[i] = offered;
                }
                Ok(changes)
            }
        };
        match inspect() {
            Ok(changes) => result.changes = changes,
            Err(e) => result.problem = Some(format!("{e:#}")),
        }
        job.check()?;
        Ok(result)
    }
}
impl Desktop {
    // Start one read-only check at a time. The previous client retries a
    // disconnected target once a minute and rechecks content every five.
    // A status request also keeps the two-minute host presence entry fresh.
    pub(super) fn poll_client(&mut self) {
        if self.hidden
            || self.quit
            || self.busy()
            || self.recovery.is_some()
            || self.confirm.is_some()
            || !matches!(self.page, Page::Play | Page::Mods | Page::Settings)
            || self.kind() != Some(Kind::Client)
            || self.friend.polling.is_some()
        {
            return;
        }
        if self.friend.name().is_none() {
            if self.friend.account.is_some()
                && !self.friend.retry_saved
                // The launch/error card and launch options take precedence
                // over the account card. Do not start a hidden blocking check.
                && ((self.page == Page::Play
                    && self.play_panel != PlayPanel::Launch
                    && self.launch_card(&self.id()).is_none())
                    || (self.page == Page::Settings
                        && self.profile_tab == ProfileTab::Connection
                        && !self.hub.active(&self.id())))
            {
                self.refresh_saved_login();
            }
            return;
        }
        if !self.friend.paired() {
            return;
        }
        // A pending retry must retain its exact reviewed inventory, but the
        // owner's current permission can still invalidate the retry.
        let retry = self.page == Page::Mods && self.content.has_download_retry();
        let location = if self.page == Page::Mods && !retry {
            let Some(location) = self.content.sync_location() else {
                return;
            };
            Some(location)
        } else {
            None
        };
        let settings = self.page == Page::Settings;
        if settings && (self.profile_tab != ProfileTab::Files || self.friend.session.is_none()) {
            return;
        }
        if retry && self.friend.session.is_none() {
            return;
        }
        let span = Duration::from_secs(if settings || retry { 15 } else { 60 });
        let elapsed = self.friend.last_status.map_or(span, |t| t.elapsed());
        if elapsed < span {
            self.ctx.request_repaint_after(span - elapsed);
            return;
        }
        let Some(item) = self.instance.clone() else {
            return;
        };
        let now = Instant::now();
        let job = Job::default();
        let inspect = !settings
            && !retry
            && self
                .friend
                .last_inspection
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(300));
        let session = self.friend.session.clone();
        self.friend.last_status = Some(now);
        self.friend.polling = Some((now, job.clone()));
        let (tx, epoch, ctx) = (self.sender.clone(), self.epoch, self.repaint.clone());
        std::thread::spawn(move || {
            let check = || -> Result<Check> {
                if !inspect && let Some(session) = &session {
                    return Ok(Check::Status(session.status_with(&job)?));
                }
                let root = item.root()?;
                if let Some(location) = location {
                    return Ok(Check::Listing(Box::new(content::Snapshot::read(
                        &root,
                        location,
                        session,
                        Some(&item),
                        &job,
                    )?)));
                }
                let session = match session {
                    Some(s) => s,
                    None => Session::reconnect_from(&root, Some(&item), &job)?,
                };
                Ok(Check::Full(Box::new(Connection::read(
                    &root, session, &job,
                )?)))
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Server check was interrupted")));
            let _ = tx.send(Event::Peer(epoch, now, result));
            ctx.request_repaint();
        });
    }
    pub(super) fn peer_status(&mut self, at: Instant, result: Result<Check>) {
        if self
            .friend
            .polling
            .as_ref()
            .is_none_or(|(time, _)| *time != at)
        {
            return;
        }
        self.friend.polling = None;
        if self.quit
            || !matches!(self.page, Page::Play | Page::Mods | Page::Settings)
            || self.busy()
        {
            return;
        }
        match result {
            Ok(Check::Status(status)) => {
                if status.get("allowServerDownloads").is_some() {
                    self.update_download_access(management::server_downloads_allowed(&status));
                }
                self.friend.info["minecraftServerStatus"] = status;
            }
            Ok(Check::Full(connection)) => {
                self.apply_connection(*connection, false);
            }
            Ok(Check::Listing(snapshot)) => self.apply_sync(*snapshot, true),
            Err(_) => self.client_disconnected(),
        }
    }
    pub(in crate::desktop) fn client_disconnected(&mut self) {
        self.downloads.forget_server_retry();
        self.friend.fallback = None;
        self.reset_client_checks();
        self.content.clear_offers();
        self.friend.session = None;
        self.friend.info = Value::Null;
        self.friend.files = GameFiles::Missing;
        self.friend.problem = None;
        self.friend.changes = Changes::default();
        self.friend.assets = Default::default();
        self.friend.required_assets = Default::default();
        self.friend.asset_offers = Default::default();
        self.friend.verified = false;
        self.friend.pack_problems.clear();
        self.friend.last_status = Some(Instant::now());
        self.friend.last_inspection = None;
    }
    fn apply_connection(&mut self, c: Connection, manual: bool) {
        let load_pack = manual
            || self.friend.info["clientModpack"] != c.info["clientModpack"]
            || self.friend.managed != c.managed;
        if load_pack {
            self.discard_client_review();
        }
        self.connect_peer(c.session, c.info);
        self.friend.managed = c.managed;
        self.friend.files = c.files;
        self.friend.problem = c.problem;
        self.friend.changes = c.changes;
        self.friend.assets = c.assets;
        self.friend.required_assets = c.required_assets;
        self.friend.asset_offers = c.asset_offers;
        if self.play_panel == PlayPanel::Extras && self.optional_files() == 0 {
            self.play_panel = PlayPanel::Home;
        }
        self.friend.verified = c.verified;
        self.friend.pack_problems = c.pack_problems;
        self.track_client_target(false);
        if load_pack {
            if self.friend.matching() {
                self.refresh_pack();
            } else {
                self.pack = Default::default();
            }
        }
    }
    fn accept_connection(&mut self, c: Connection) -> Result<()> {
        self.apply_connection(c, true);
        if self.page == Page::Mods && !self.client_content_blocked() {
            self.refresh_content();
        }
        Ok(())
    }
    pub(in crate::desktop) fn verify_requirement(&mut self, verify: bool) -> Result<()> {
        let instance = self.selected()?.clone();
        let session = self.friend.host()?;
        self.discard_client_review();
        self.friend.verified = false;
        self.run(
            if verify {
                "Verifying installed client pack"
            } else {
                "Checking matching pack requirement"
            },
            move |_, job| Connection::read(&instance.root()?, session, &job),
            Self::accept_connection,
        );
        Ok(())
    }
    pub(super) fn reconnect(&mut self) {
        if self.standalone()
            || self.recovery.is_some()
            || self.busy()
            || self.friend.name().is_none()
        {
            return;
        }
        let Some(item) = self.instance.clone() else {
            return;
        };
        self.discard_client_review();
        self.friend.version = Default::default();
        let existing = self.friend.session.take();
        self.friend.info = Value::Null;
        self.friend.verified = false;
        self.friend.problem = None;
        self.friend.last_status = Some(Instant::now());
        self.run(
            "Connecting to server",
            move |_, job| {
                let root = item.root()?;
                if let Some(session) = existing
                    && let Ok(c) = Connection::read(&root, session, &job)
                {
                    return Ok(c);
                }
                job.check()?;
                Connection::read(
                    &root,
                    Session::reconnect_from(&root, Some(&item), &job)?,
                    &job,
                )
            },
            Self::accept_connection,
        );
    }
    pub(in crate::desktop) fn connection_settings(&mut self) {
        self.go(Page::Settings);
        self.profile_tab = ProfileTab::Connection;
    }
    fn change_invite(&mut self, invite: Invite) -> Result<()> {
        self.friend.require_player()?;
        let mut instance = self.selected()?.clone();
        let expected = self.friend.config.stamp.clone();
        ensure!(
            !self.hub.active(&instance.id),
            "Stop the client before changing hosts"
        );
        self.run(
            "Testing connection",
            move |_, job| {
                let root = instance.root()?;
                let session = Session::register_with(&invite, &instance.id, &instance.name, &job)?;
                let mut result = Connection::read(&root, session, &job)?;
                if let Err(error) = job
                    .check()
                    .and_then(|_| result.session.remember_pairing(&root, &mut instance))
                    .and_then(|_| result.session.save_setup(&root, &expected))
                {
                    let _ = result.session.disconnect();
                    return Err(error);
                }
                Ok((result, instance))
            },
            |app, (data, instance)| {
                app.profile.edit(move |d| {
                    let index = d.index(&instance.id)?;
                    ensure!(
                        d.instances[index].path == instance.path,
                        "Client folder changed"
                    );
                    d.instances[index] = instance;
                    Ok(())
                })?;
                app.hub.update(&app.profile.data.instances);
                app.instance = app.profile.data.selected().cloned();
                app.refresh();
                app.reset_client_checks();
                app.accept_connection(data)?;
                if app.page == Page::Settings {
                    app.page = Page::Play;
                    app.play_panel = PlayPanel::Home;
                }
                app.notify("Connection saved.");
                Ok(())
            },
        );
        Ok(())
    }
    pub(in crate::desktop) fn sign_in(&mut self) {
        let (tx, epoch, ctx) = (self.sender.clone(), self.epoch, self.repaint.clone());
        self.friend.browser = None;
        self.start_player_login(signin::SIGN_IN, move |_, job| {
            auth::sign_in(job, move |url| {
                let _ = tx.send(Event::Browser(epoch, url));
                ctx.request_repaint();
            })
        });
    }

    pub(in crate::desktop) fn reusable(&mut self, id: String, name: String) {
        self.confirm(
            crate::desktop::Confirmation::Standard,
            "Use existing account",
            format!("Use {name} in this client?"),
            "Use account",
            move |app| {
                app.start_player_login(signin::REUSE, move |hub, job| {
                    let account = hub.login(&id, job)?;
                    ensure!(
                        account.login.name == name,
                        "The saved login changed. Refresh the client."
                    );
                    Ok(account)
                });
                Ok(())
            },
        );
    }

    fn inspect_client(&mut self, rt: Runtime) -> Result<()> {
        let instance = self.selected()?.clone();
        self.run(
            "Checking client files",
            move |_, job| client::check_files(&instance.root()?, &rt, &job),
            |app, report| {
                if report.incomplete {
                    app.friend.files = GameFiles::Missing;
                    app.notify("Client installation incomplete.");
                } else if !report.ready() {
                    app.friend.files = GameFiles::Repair;
                    let sample = report
                        .missing
                        .iter()
                        .chain(&report.damaged)
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    app.error(anyhow::anyhow!(
                        "{} missing, {} damaged. Choose Repair files. {}",
                        report.missing.len(),
                        report.damaged.len(),
                        sample
                    ));
                } else {
                    app.friend.files = GameFiles::Ready;
                    app.notify(format!("{} client files checked.", report.checked));
                }
                Ok(())
            },
        );
        Ok(())
    }
    fn download_game(&mut self, rt: Runtime, full: bool) -> Result<()> {
        let item = self.selected()?.clone();
        let session = if item.is_standalone() {
            None
        } else {
            Some(self.friend.host()?)
        };
        let settings = self.friend.config.clone();
        ensure!(!self.friend.matching(), "Use Matching client pack");
        let repair = !full && self.friend.files == GameFiles::Repair;
        self.run(
            if repair {
                "Repairing Minecraft files"
            } else {
                "Downloading Minecraft Client"
            },
            move |hub, job| {
                let root = item.root()?;
                if let Some(session) = &session {
                    let info = session.info_with(&job)?;
                    ensure!(
                        management::required_runtime(&info)? == rt
                            && info["clientModpack"].is_null()
                            && !state::active(&root, Kind::Client)?,
                        "The host requirement changed. Refresh first."
                    );
                } else {
                    ensure!(settings.local_runtime(&item)? == rt, "Reopen this profile.");
                    hub.login(&item.id, &job)?;
                }
                if full {
                    client::redownload(&root, &rt, &hub.web, &job)?;
                } else {
                    client::install(&root, &rt, &hub.web, &job)?;
                }
                session
                    .map(|s| Connection::read(&root, s, &job))
                    .transpose()
            },
            |app, c| {
                if let Some(c) = c {
                    app.accept_connection(c)?;
                    app.track_client_target(true);
                } else {
                    app.refresh();
                }
                if app.friend.ready() {
                    app.notify("Client files ready.");
                }
                Ok(())
            },
        );
        Ok(())
    }

    fn sync_play_mods(&mut self, source: Source) -> Result<()> {
        let offered = management::offered_mods(&self.friend.info)?.to_vec();
        let changes = self.friend.changes.clone();
        let files = Files::changes(&offered, &changes);
        self.friend.require_allowed(source, files)?;
        let from_server = files.needs_consent(source);
        let retiring = changes.withdrawn.len();
        let only_disable = retiring > 0
            && changes.count() == retiring + changes.keep.len() + changes.previous.len()
            && !self.has_client_updates();
        if (retiring == 0 || only_disable) && !from_server {
            return self.apply_reviewed_mods(source, false);
        }
        let id = self.id();
        let apply = move |app: &mut Desktop| {
            ensure!(
                app.id() == id
                    && app.friend.changes == changes
                    && management::offered_mods(&app.friend.info)? == offered,
                "The server files changed. Review the list again."
            );
            app.apply_reviewed_mods(source, from_server)
        };
        if retiring == 0 {
            self.offer_server_copy(files, apply);
        } else {
            let mut note = if from_server {
                format!("{}\n\n", files.note())
            } else {
                String::new()
            };
            note.push_str("These mods will be disabled. Their files stay on this PC.\n\n");
            note.push_str(&self.friend.changes.withdrawn.join("\n"));
            self.confirm(
                crate::desktop::Confirmation::Destructive,
                "Review mod changes",
                note,
                "Update and disable",
                apply,
            );
        }
        Ok(())
    }

    fn apply_reviewed_mods(&mut self, source: Source, approved: bool) -> Result<()> {
        let instance = self.selected()?.clone();
        let offered = management::offered_mods(&self.friend.info)?.to_vec();
        ensure!(
            !self.hub.active(&self.id()),
            "Stop the client before changing mods"
        );
        let changes = self.friend.changes.clone();
        let files = Files::changes(&offered, &changes);
        self.friend.require_allowed(source, files)?;
        let server_files = files.total() > 0;
        ensure!(
            !files.needs_consent(source) || approved,
            "Review the files that need a server copy."
        );
        let updates = self
            .friend
            .compatibility
            .pending()
            .filter(|v| !v.updates.is_empty())
            .cloned();
        let session = self.friend.host()?;
        self.friend.fallback = None;
        let repairing =
            changes.repairs() > 0 && changes.repairs() == changes.count() && updates.is_none();
        self.run_download(
            if repairing {
                "Repairing duplicate mods"
            } else if server_files || updates.is_some() {
                "Downloading Mods"
            } else {
                "Updating mods"
            },
            move |hub, job| {
                let root = instance.root()?;
                let sync = session.sync_selection(
                    &root,
                    &offered,
                    &changes,
                    request_source(source, approved, &hub.web),
                    updates.as_ref().map(|v| (&hub.web, v)),
                    &job,
                );
                job.check()?;
                Ok(match sync {
                    Ok(_) => Ok(job.measure_max("refreshClientMs", || {
                        Connection::read(&root, session, &job)
                    })?),
                    Err(e) => Err(e),
                })
            },
            move |app, result| match result {
                Ok(c) => {
                    app.reset_client_checks();
                    app.accept_connection(c)?;
                    app.track_client_target(true);
                    app.notify(if repairing {
                        "Older copies saved outside the mods folder."
                    } else {
                        "Mods updated."
                    });
                    Ok(())
                }
                Err(e) => {
                    app.friend.fallback =
                        alternative(&e, files.direct > 0, app.friend.direct_allowed());
                    Err(e)
                }
            },
        );
        Ok(())
    }
    fn apply_assets(&mut self, index: usize, required: bool, approved: bool) -> Result<()> {
        let instance = self.selected()?.clone();
        let session = self.friend.host()?;
        ensure!(
            !self.hub.active(&self.id()),
            "Stop Minecraft before changing files."
        );
        let kind = ["shaderpacks", "resourcepacks"][index];
        let offers = self.friend.asset_offers[index].clone();
        let changes = self.friend.asset_group(required)[index].clone();
        let source = self.friend.source();
        let files = Files::changes(&offers, &changes);
        self.friend.require_allowed(source, files)?;
        if files.needs_consent(source) && !approved {
            self.offer_server_copy(files, move |app| {
                ensure!(
                    app.friend.asset_group(required)[index] == changes
                        && app.friend.asset_offers[index] == offers,
                    "Review these files again."
                );
                app.apply_assets(index, required, true)
            });
            return Ok(());
        }
        self.run_download(
            "Updating assets",
            move |hub, job| {
                let root = instance.root()?;
                session.apply_asset_downloads(
                    &root,
                    kind,
                    &changes,
                    &offers,
                    request_source(source, approved, &hub.web),
                    &job,
                )?;
                let config = Client::load(&root)?;
                Ok((config, Connection::read(&root, session, &job)?))
            },
            |app, (config, connection)| {
                app.friend.set_config(config);
                app.accept_connection(connection)
            },
        );
        Ok(())
    }

    fn play_changes(
        &mut self,
        label: &'static str,
        kind: &'static str,
        action: management::SharedAction,
        names: Vec<String>,
        offered: Vec<Value>,
    ) -> Result<()> {
        let instance = self.selected()?.clone();
        let session = self.friend.host()?;
        self.run_download(
            label,
            move |_, job| {
                let root = instance.root()?;
                session.apply_shared(
                    &root,
                    management::SharedRequest {
                        kind,
                        action,
                        names: &names,
                        offered: &offered,
                    },
                    None,
                    &job,
                )?;
                let config = Client::load(&root)?;
                Ok((config, Connection::read(&root, session, &job)?))
            },
            |app, (config, connection)| {
                app.friend.set_config(config);
                app.accept_connection(connection)
            },
        );
        Ok(())
    }
    fn play(&mut self) -> Result<()> {
        let id = self.id();
        let settings = self.friend.config.clone();
        self.friend.require_player()?;
        let session = if self.standalone() {
            None
        } else {
            Some(self.friend.host()?)
        };
        let debug = settings.show_console;
        let version = self.friend.game_version().to_owned();
        self.friend.launch_failure = None;
        self.run(
            play::LAUNCH,
            move |hub, job| {
                job.report("Preparing Minecraft…", 0, 0);
                let outcome = match session {
                    Some(connection) => hub.start_client(&id, &connection, &settings, &job),
                    None => hub.start_standalone(&id, &settings, &job),
                };
                let verified = if outcome.is_ok() {
                    Account::load(&hub.profile, &id).ok().flatten()
                } else {
                    None
                };
                Ok((id, job, outcome, verified))
            },
            move |app, (id, job, outcome, verified)| {
                // A cancel received at process handoff still owns this child.
                // Never leave it running after the user cancelled a launch.
                if job.check().is_err() {
                    if let Ok(process) = outcome
                        && process.active()
                    {
                        process.stop()?;
                    }
                    app.log("Launch cancelled.".into(), false);
                    return Ok(());
                }
                // Let the task recorder attach the failure to this launch. An
                // inline error must not also produce a successful completion.
                let process = outcome?;
                if app.id() == id
                    && let Some(account) = verified
                {
                    app.friend.set_player(account);
                }
                if app.standalone() && app.id() == id {
                    app.friend.files = GameFiles::Ready;
                }
                app.friend.dismissed_exit = false;
                if debug {
                    app.open_terminal(id, version, process);
                }
                app.log("Minecraft launched.".into(), false);
                Ok(())
            },
        );
        Ok(())
    }
    pub(super) fn show_launch_failure(&mut self, label: &str, message: &str, id: u64) -> bool {
        if label != play::LAUNCH {
            return false;
        }
        self.friend.launch_failure = Some((message.into(), id));
        self.page == Page::Play
    }
    #[cfg(test)]
    pub(super) fn fixture_launch_error(&mut self) {
        self.friend.launch_failure =
            Some(self.record_error(&anyhow::anyhow!("Check your Microsoft sign-in.")));
    }
    pub(super) fn friend_ui(&mut self, ui: &mut Ui) -> Result<()> {
        self.tick_client_check();
        let item = self.selected()?.clone();
        let page = self.page;
        let mut files = false;
        if page == Page::Mods
            && !item.is_standalone()
            && (self.friend.name().is_none() || self.signin_height(false).is_some())
        {
            return self.profile_prompt(ui, &item);
        }
        if page == Page::Play {
            match self.play_view() {
                play::PlayView::Home => return self.play_home(ui, &item),
                play::PlayView::Profile => return self.profile_prompt(ui, &item),
                play::PlayView::Launch(card) => return self.launch_state(ui, &item, card),
                play::PlayView::Files => files = true,
                play::PlayView::Options => {}
            }
        }
        // The client fills the window below its 800 px content width.
        // Keep the last controls reachable even when the scrollbar is visible.
        section(ui, content_width(ui), 0., |ui| -> Result<()> {
            if files && self.play_panel != PlayPanel::Home {
                let top = row(ui, 49.);
                if scene::back(ui, top, "Back", !self.busy()) {
                    self.play_panel = PlayPanel::Home;
                    return Ok(());
                }
            }
            if files
                || (page == Page::Mods
                    && !item.is_standalone()
                    && (self.client_content_blocked()
                        || self.friend.managed && self.content.pack_tab))
            {
                return section(ui, f32::MAX, 16., |ui| self.client_pack_panel(ui));
            }
            let outcome = section(ui, f32::MAX, 16., |ui| {
                if page != Page::Settings {
                    row(ui, 16.);
                }
                let result = match page {
                    Page::Settings => self.friend_settings(ui, &item),
                    Page::Mods => self.content_ui(ui),
                    _ => self.play_options(ui),
                };
                row(ui, 16.);
                result
            });
            if page == Page::Mods {
                row(ui, 32.);
            }
            outcome
        })
    }
}
#[cfg(all(test, windows))]
mod tests;
