use super::*;
use crate::update::{self, Release};
use egui::{Rect, Stroke};
mod notification;
const CHECK: &str = "Checking for updates";
const DOWNLOAD: &str = "Downloading update";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
struct Notice {
    // Start the timeout on the first frame that can actually show it.
    shown: Option<Instant>,
}

struct Guidance {
    text: String,
    // Suppress automatic installation when this change could cut off a player.
    confirm: bool,
}

#[derive(Default)]
pub(super) struct Updates {
    pub enabled: bool,
    available: Option<Release>,
    ready: bool,
    target: String,
    message: String,
    checked: Option<String>,
    choose: bool,
    pub(super) popup: bool,
    toast: Option<Notice>,
    auto_install: bool,
    reminded: bool,
}

impl Desktop {
    pub(super) fn open_update(&mut self) {
        self.updates.toast = None;
        self.updates.popup = true;
    }

    fn ignored_update(&self, version: &str) -> bool {
        self.profile
            .data
            .extra
            .get("update")
            .and_then(|v| v.get("ignoredVersion"))
            .and_then(|v| v.as_str())
            == Some(version)
    }

    pub(super) fn has_app_update(&self) -> bool {
        self.updates.enabled
            && self.updates.available.as_ref().is_some_and(|r| {
                let version = r.version();
                update::compare_versions(CURRENT, &version) == Some(std::cmp::Ordering::Less)
                    && !self.ignored_update(&version)
            })
    }

    fn update_guidance(&self, version: &str) -> Option<Guidance> {
        let profiles = &self.profile.data.instances;
        if self.kind() == Some(Kind::Client)
            && !self.standalone()
            && self.friend.session.is_some()
            && let Some(host) = self.friend.info["appVersion"].as_str()
            && host.len() <= 24
            && let Some(order) = update::compare_versions(host, version)
        {
            if !order.is_eq() {
                return Some(Guidance {
                    text: format!(
                        "This server uses Core {host}. You can rejoin when both versions match."
                    ),
                    confirm: true,
                });
            }
            return Some(Guidance {
                text: "This update matches your server’s launcher version.".into(),
                confirm: false,
            });
        }
        if profiles.iter().any(|p| p.kind == Kind::Server) {
            return Some(Guidance {
                text: "Players will need this launcher version to join your server.".into(),
                confirm: false,
            });
        }
        profiles
            .iter()
            .any(|p| p.kind == Kind::Client && !p.is_standalone())
            .then(|| Guidance {
                text: "Core servers require matching launcher versions.".into(),
                confirm: true,
            })
    }

    pub(super) fn startup_update_text(&self) -> (String, String) {
        if self.checking_update() {
            return ("Check for updates".into(), "Checking for updates…".into());
        }
        if let Some(release) = &self.updates.available
            && self.updates.enabled
            && !release.is_older_than(CURRENT)
        {
            let action = if self.updates.ready {
                "Install"
            } else {
                "Download and install"
            };
            return (
                format!("{action} v{}", release.version()),
                self.updates.message.clone(),
            );
        }
        ("Check for updates".into(), self.updates.message.clone())
    }
    pub(super) fn startup_update(&mut self) {
        if let Some(release) = self
            .updates
            .available
            .clone()
            .filter(|r| !r.is_older_than(CURRENT))
        {
            if self.updates.ready {
                self.confirm_install(release);
            } else {
                self.download_update(release, true);
            }
        } else {
            self.query_update(None);
        }
    }
    pub(super) fn update_available(&mut self, result: Result<Option<Release>>, automatic: bool) {
        if !self.updates.enabled {
            return;
        }
        if result.is_ok() {
            self.updates.checked = Some(
                chrono::Local::now()
                    .format("%-m/%-d/%Y, %-I:%M:%S %p")
                    .to_string(),
            );
        }
        if automatic
            && (self.updates.ready
                || self.checking_update()
                || self.downloading_update()
                || self.updates.choose)
        {
            return;
        }
        match result {
            Ok(Some(release)) => {
                let version = release.version();
                let same = self
                    .updates
                    .available
                    .as_ref()
                    .is_some_and(|v| v.version() == version);
                if automatic && same && !self.updates.reminded {
                    return;
                }
                self.updates.message.clear();
                if !same {
                    self.updates.auto_install = false;
                }
                self.updates.available = Some(release);
                self.updates.ready = false;
                self.updates.reminded = false;
                self.updates.popup = false;
                self.updates.toast = (automatic && self.has_app_update()).then(Notice::default);
            }
            Ok(None) => {
                self.updates.available = None;
                self.updates.ready = false;
                self.updates.popup = false;
                self.updates.toast = None;
                self.updates.message = if automatic {
                    ""
                } else if self.updates.target.is_empty() {
                    "No updates available."
                } else {
                    "No matching installer available."
                }
                .into();
            }
            Err(e) if automatic => self.log(format!("Update check failed. {e}"), true),
            Err(e) => self.error(e),
        }
    }

    fn checking_update(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.label == CHECK)
    }
    pub(super) fn downloading_update(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.label == DOWNLOAD)
    }
    fn ignore_version(&mut self, ignore: bool, version: &str) -> Result<()> {
        self.profile.edit(|data| {
            let value = data
                .extra
                .entry("update".to_string())
                .or_insert_with(|| serde_json::json!({}));
            let map = value
                .as_object_mut()
                .context("Cannot store update preferences")?;
            if ignore {
                map.insert("ignoredVersion".into(), version.into());
            } else {
                map.remove("ignoredVersion");
            }
            Ok(())
        })?;
        self.updates.reminded = !ignore;
        self.updates.auto_install = false;
        self.updates.toast = None;
        self.updates.popup = false;
        Ok(())
    }

    pub(super) fn app_updates(&mut self, ui: &mut Ui) {
        let available = self.updates.available.clone();
        let enabled = self.updates.enabled;
        let checking = self.checking_update();
        let downloading = self.downloading_update();
        let header = row(ui, 60.);
        glyph(
            ui,
            header.left_center() + vec2(12., 0.),
            Icon::Box,
            24.,
            LIGHT,
        );
        left(
            ui,
            header.left_center() + vec2(36., 0.),
            format!("Core Launcher {CURRENT}"),
            bold(19.),
            WHITE,
        );
        if !enabled {
            end(
                ui,
                header.right_center(),
                ALPHA.map_or_else(|| "Preview build".to_owned(), |n| format!("Alpha {n}")),
                medium(16.),
                LIGHT,
            );
            let note = row(ui, 47.);
            left(
                ui,
                note.left_center(),
                if ALPHA.is_some() {
                    "Download new alpha builds manually from GitHub."
                } else {
                    "Preview builds do not download app updates."
                },
                regular(16.),
                DIM,
            );
            return;
        }
        self.updates.toast = None;
        let ready = self.updates.ready;
        let state = if checking {
            "Checking…"
        } else if downloading {
            "Downloading…"
        } else if ready {
            "Ready to install"
        } else if available.as_ref().is_some_and(|r| r.is_older_than(CURRENT)) {
            "Older version"
        } else if available.is_some() {
            "Update available"
        } else if self.updates.checked.is_some() && self.updates.target.is_empty() {
            "Up to date"
        } else {
            "Installed"
        };
        end(
            ui,
            header.right_center(),
            state,
            medium(16.),
            if ready || state == "Up to date" {
                GOOD
            } else {
                LIGHT
            },
        );
        if let Some(release) = available.as_ref().filter(|_| !checking) {
            let r = row(ui, 66.);
            surface(ui, r, 9, BUTTON, Stroke::NONE);
            left(
                ui,
                r.left_center() + vec2(15., 0.),
                format!("Version {}", release.version()),
                medium(17.),
                WHITE,
            );
            let notes = at(r.right() - 150., r.center().y - 20., 137., 40.);
            if pack_button(ui, notes, "Release notes", false, true) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(release.notes()));
            }
            if let Some(advice) = self.update_guidance(&release.version()) {
                let box_ = row(ui, 46.);
                paragraph(
                    ui,
                    box_.translate(vec2(0., 7.)),
                    &advice.text,
                    regular(14.),
                    if advice.confirm { WARN } else { DIM },
                    18.,
                    false,
                );
            }
            row(ui, 12.);
        }
        if downloading {
            let r = row(ui, 72.);
            self.download_progress(ui, r);
        } else {
            let r = row(ui, 48.);
            let choice = available.is_some() && !checking;
            let check = at(
                r.left(),
                r.top(),
                if choice { 185. } else { r.width() },
                44.,
            );
            if pack_button(
                ui,
                check,
                if checking {
                    "Checking…"
                } else {
                    "Check for updates"
                },
                !choice,
                !self.busy(),
            ) {
                self.query_update(None);
            }
            if let Some(release) = available.filter(|_| choice) {
                let button = at(
                    check.right() + 12.,
                    r.top(),
                    r.right() - check.right() - 12.,
                    44.,
                );
                if ready {
                    let running = self.running();
                    if pack_button(
                        ui,
                        button,
                        "Install & restart",
                        true,
                        !self.busy() && !running,
                    ) {
                        self.confirm_install(release);
                    }
                    if running {
                        let line = row(ui, 36.);
                        left(
                            ui,
                            line.left_center(),
                            "Stop Minecraft before installing.",
                            regular(15.),
                            WARN,
                        );
                    }
                } else if pack_button(ui, button, "Download update", true, !self.busy()) {
                    self.download_update(release, false);
                }
            }
        }
        let tools = row(ui, 63.);
        let when = self.updates.checked.as_deref().unwrap_or("Never");
        left(
            ui,
            tools.left_center(),
            format!("Last checked  ·  {when}"),
            regular(15.),
            MUTED,
        );
        if pack_button(
            ui,
            at(tools.right() - 153., tools.center().y - 20., 153., 40.),
            if self.updates.choose {
                "Hide version"
            } else {
                "Specific version"
            },
            false,
            !self.busy(),
        ) {
            self.updates.choose = !self.updates.choose;
            self.updates.target.clear();
        }
        if self.updates.choose {
            let r = row(ui, 54.);
            let text = at(r.left(), r.top(), r.width() - 166., 42.);
            let edit = Entry {
                px: 16.,
                padding: 12.,
                enabled: !self.busy(),
                ..Default::default()
            }
            .text(ui, text, &mut self.updates.target, CURRENT);
            self.updates.target.truncate(
                self.updates
                    .target
                    .char_indices()
                    .nth(48)
                    .map_or(self.updates.target.len(), |(i, _)| i),
            );
            let can_check = !self.busy() && !self.updates.target.trim().is_empty();
            if pack_button(
                ui,
                at(r.right() - 154., r.top(), 154., 42.),
                "Check version",
                false,
                can_check,
            ) || (can_check
                && edit.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                self.query_update(Some(self.updates.target.trim().to_owned()));
            }
        }
        if !self.updates.message.is_empty() && self.updates.message != "No updates available." {
            let line = row(ui, 37.);
            truncate(
                ui,
                line,
                &self.updates.message,
                regular(15.),
                DIM,
                Align::Min,
            );
        }
    }
    fn launch_installer(&mut self, release: &Release) -> Result<()> {
        ensure!(
            self.updates.enabled,
            "Updates are disabled for preview builds"
        );
        update::install_ready(
            &self.profile.root,
            &self.profile.data.instances,
            CURRENT,
            &release.version(),
            self.busy(),
            self.running(),
        )?;
        release.start(&self.profile.root)?;
        self.quit = true;
        Ok(())
    }

    pub(in crate::desktop) fn confirm_install(&mut self, release: Release) {
        let action = if release.is_older_than(CURRENT) {
            "Install older version"
        } else {
            "Install"
        };
        let version = release.version();
        let mut message =
            format!("Close the app and replace Core Launcher {CURRENT} with {version}?");
        if let Some(advice) = self.update_guidance(&version) {
            message.push('\n');
            message.push_str(&advice.text);
        }
        self.updates.toast = None;
        self.updates.popup = false;
        self.confirm(
            crate::desktop::Confirmation::Standard,
            "Install Core Launcher",
            message,
            action,
            move |app| app.launch_installer(&release),
        );
    }

    fn download_update(&mut self, release: Release, install_this_download: bool) {
        if self.busy() || !self.updates.enabled {
            return;
        }
        self.updates.toast = None;
        self.run(
            DOWNLOAD,
            move |hub, job| {
                update::check_target(&hub.profile, &hub.instances(), CURRENT, &release.version())?;
                release.download(&hub.profile, &hub.web, &job)?;
                Ok((release, job))
            },
            move |app, (release, job)| app.finish_update(release, &job, install_this_download),
        );
    }
    fn finish_update(
        &mut self,
        release: Release,
        job: &Job,
        install_this_download: bool,
    ) -> Result<()> {
        // Cancellation can arrive after the last byte, before the UI thread
        // handles the result. A one-time request belongs only to this job.
        job.check()?;
        self.updates.message.clear();
        self.updates.ready = true;
        self.updates.toast = Some(Notice::default());
        self.updates.available = Some(release.clone());
        let auto = std::mem::take(&mut self.updates.auto_install);
        if (install_this_download || auto) && !release.is_older_than(CURRENT) && !self.running() {
            if self
                .update_guidance(&release.version())
                .is_some_and(|g| g.confirm || install_this_download)
            {
                self.confirm_install(release);
            } else {
                self.launch_installer(&release)?;
            }
        }
        Ok(())
    }
    pub(super) fn query_update(&mut self, target: Option<String>) {
        if !self.updates.enabled || self.busy() {
            return;
        }
        self.updates.target = target.clone().unwrap_or_default();
        self.run(
            CHECK,
            move |hub, _| {
                if let Some(version) = target.as_deref() {
                    update::check_target(
                        &hub.profile,
                        &hub.instances(),
                        env!("CARGO_PKG_VERSION"),
                        version,
                    )?;
                }
                update::check(&hub.web, target.as_deref())
            },
            |app, release| {
                app.update_available(Ok(release), false);
                Ok(())
            },
        );
    }
}

#[cfg(test)]
pub(super) fn future_version(patches_ahead: u64) -> String {
    let mut version = semver::Version::parse(CURRENT).expect("valid Cargo version");
    version.patch += patches_ahead;
    version.to_string()
}

#[cfg(test)]
pub(super) fn simulated_release(patches_ahead: u64) -> Result<Release> {
    let version = future_version(patches_ahead);
    let name = format!("Core-Launcher-Setup-{version}.exe");
    update::select(&serde_json::json!([{
        "tag_name":format!("v{version}"),"draft":false,"prerelease":false,"assets":[{
            "name":name,"state":"uploaded","size":100,
            "digest":format!("sha256:{}","00".repeat(32)),
            "browser_download_url":format!("https://github.com/zXord/Minecraft-Core/releases/download/v{version}/{name}")
        }]
    }]), CURRENT, None)?.context("Expected a native installer")
}
#[cfg(test)]
impl Desktop {
    pub(super) fn fixture_update(&mut self, name: &str) -> Result<()> {
        self.updates.enabled = true;
        let popup = matches!(name, "update-notification" | "update-dialog");
        self.update_available(Ok(Some(simulated_release(1)?)), popup);
        self.updates.checked = None;
        if name == "update-dialog" {
            self.updates.popup = true;
            self.updates.toast = None;
        }
        if !popup {
            self.go(Page::Settings);
            self.open_settings();
            self.preferences.tab = preferences::SettingsTab::Updates;
            if name == "update-downloaded" {
                self.updates.ready = true;
                self.updates.toast = Some(Notice::default());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_compatibility_is_rechecked_before_install_and_generic_updates_can_wait() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let ctx = Context::default();
        let mut app = Desktop::open(root.dir("profile")?.path(), &ctx)?;
        let host = root.dir("host")?;
        crate::profile::Server {
            version: Some("1.21.1".into()),
            ..Default::default()
        }
        .save(&host)?;
        let listener = crate::management::Management::start(
            &root.dir("keys")?,
            &host,
            "qa",
            "127.0.0.1:0".parse()?,
        )?;
        let session =
            crate::management::Session::register(&listener.invite("127.0.0.1")?, "guest", "Guest")?;
        app.register(crate::profile::Instance::new(
            Kind::Client,
            "Guest",
            root.dir("game")?.path(),
        )?)?;
        let info = session.info()?;
        app.friend.connected(session, info);
        app.updates.enabled = true;
        let next = simulated_release(1)?;
        let new_version = next.version();
        app.preferences.open = true;
        app.update_available(Ok(Some(next.clone())), true);
        app.update_dialog(&ctx);
        assert!(app.updates.toast.as_ref().unwrap().shown.is_none());
        app.preferences.open = false;
        app.friend.info["appVersion"] = new_version.clone().into();
        let agrees = app.update_guidance(&new_version).unwrap();
        assert!(!agrees.confirm && agrees.text.contains("matches your server"));
        app.friend.info["appVersion"] = "invalid host text".into();
        let invalid = app.update_guidance(&new_version).unwrap();
        assert!(invalid.confirm && !invalid.text.contains("invalid host text"));
        app.friend.info["appVersion"] = CURRENT.into();
        app.updates.auto_install = true;
        app.finish_update(next, &Job::default(), false)?;
        let prompt = app.confirm.as_ref().unwrap();
        assert!(prompt.body.contains("rejoin when both versions match"));
        assert!(!app.quit && !app.updates.auto_install && app.updates.ready);
        Ok(())
    }

    #[test]
    fn one_install_request_never_sets_the_session_auto_install_option() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = Desktop::open(tmp.path(), &Context::default())?;
        app.fixture_update("update-notification")?;
        app.task = Some(Task {
            label: "Other operation".into(),
            job: Job::default(),
            started: Instant::now(),
        });
        app.startup_update();
        assert!(!app.updates.auto_install);
        assert!(!app.downloading_update());
        app.updates.auto_install = true;
        app.startup_update();
        assert!(app.updates.auto_install);
        app.task = None;
        let job = Job::default();
        job.cancel();
        assert!(
            app.finish_update(simulated_release(1)?, &job, true)
                .is_err()
        );
        assert!(!app.updates.ready);
        app.updates.auto_install = false;
        app.finish_update(simulated_release(1)?, &Job::default(), false)?;
        assert!(app.updates.ready);
        assert!(!app.quit);
        Ok(())
    }
}
