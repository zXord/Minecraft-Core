//! Host compatibility is separate from the latest release check. A host
//! supplies only a version string, never an installer, URL or checksum.
use super::*;
use crate::update::{self, Release};

const DOWNLOAD_HOST: &str = "Downloading Core Launcher for this host";
type Inspection = Result<Option<Release>>;

#[derive(Default)]
pub(in crate::desktop::friend) struct VersionSwitch {
    target: String,
    inspecting: Option<(Job, Receiver<Inspection>)>,
    refuse: Option<String>,
    error: Option<String>,
    staged: Option<Release>,
}

impl Drop for VersionSwitch {
    fn drop(&mut self) {
        if let Some((job, _)) = &self.inspecting {
            job.cancel();
        }
    }
}

impl Desktop {
    pub(in crate::desktop) fn downloading_host_version(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.label == DOWNLOAD_HOST)
    }

    fn inspect_host_version(&mut self, target: &str) {
        let state = &mut self.friend.version;
        if state.target != target {
            *state = VersionSwitch::default();
            state.target = target.to_owned();
            let target = target.to_owned();
            let job = Job::default();
            let hub = self.hub.for_job(&job);
            let ctx = self.repaint.clone();
            let (tx, rx) = mpsc::channel();
            state.inspecting = Some((job.clone(), rx));
            std::thread::spawn(move || {
                let inspect = || -> Inspection {
                    update::check_target(
                        &hub.profile,
                        &hub.instances(),
                        management::VERSION,
                        &target,
                    )?;
                    job.check()?;
                    // A missing or stale download is not a downgrade refusal.
                    Ok(update::staged(&hub.profile, &hub.web, &target, &job).unwrap_or_default())
                };
                let _ = tx.send(inspect());
                ctx.request_repaint();
            });
        }
        if let Some((_, rx)) = &state.inspecting {
            let result = match rx.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!(
                    "Could not check this version. Refresh and try again."
                )),
            };
            match result {
                Ok(release) => state.staged = release,
                Err(error) => state.refuse = Some(error.to_string()),
            }
            state.inspecting = None;
        }
    }

    // The check uses a real worker. Captures should show the settled decision even
    // when the renderer wins the race against disk I/O on a busy machine.
    #[cfg(test)]
    pub(in crate::desktop) fn await_version_decision(&mut self) -> Result<()> {
        let host = self.friend.info["appVersion"]
            .as_str()
            .context("Missing version")?
            .to_owned();
        let start = std::time::Instant::now();
        loop {
            self.inspect_host_version(&host);
            if self.friend.version.inspecting.is_none() {
                return Ok(());
            }
            ensure!(
                start.elapsed().as_secs() < 10,
                "Host version check timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn get_host_version(&mut self, host: &str) {
        if self.busy() || !self.updates.enabled {
            return;
        }
        let version = host.to_owned();
        self.friend.version.error = None;
        self.run(
            DOWNLOAD_HOST,
            move |hub, job| {
                let work = || -> Result<Release> {
                    update::check_target(
                        &hub.profile,
                        &hub.instances(),
                        management::VERSION,
                        &version,
                    )?;
                    job.check()?;
                    let release = update::check(&hub.web, Some(&version))?.with_context(|| {
                        format!("No Core Launcher installer is available for {version}.")
                    })?;
                    release.download(&hub.profile, &hub.web, &job)?;
                    Ok(release)
                };
                let outcome = work();
                Ok((version, outcome))
            },
            |app, (version, outcome)| {
                ensure!(
                    app.friend.info["appVersion"] == version
                        && app.friend.version.target == version,
                    "The host version changed. Refresh and try again."
                );
                match outcome {
                    Ok(release) => app.friend.version.staged = Some(release),
                    Err(error) => {
                        let (message, _) = app.record_error(&error);
                        app.friend.version.error = Some(message);
                    }
                }
                Ok(())
            },
        );
    }

    pub(super) fn version_conflict(&mut self, ui: &mut Ui, host: &str) {
        use std::cmp::Ordering;
        let local = management::VERSION;
        let order = update::compare_versions(local, host);
        let older = order == Some(Ordering::Greater);
        let newer = order == Some(Ordering::Less);
        let supported = (older || newer) && self.updates.enabled;
        if supported {
            self.inspect_host_version(host);
        }
        let state = &self.friend.version;
        let staged = state.staged.clone().filter(|r| r.version() == host);
        let display = if host.len() > 64 || host.is_empty() || host.chars().any(char::is_control) {
            "unknown"
        } else {
            host
        };
        let (title, note) = if older {
            (
                "The host needs to update",
                "Ask the host to update Core Launcher, then refresh.",
            )
        } else if newer {
            (
                "Update Core Launcher to join",
                "Get the same version of the app as your host.",
            )
        } else {
            (
                "Versions don’t match",
                "Check the host’s version of Core Launcher, then refresh.",
            )
        };
        let enabled = !self.busy();
        let checking = state.inspecting.is_some();
        let refused = state.refuse.clone();
        let error = state.error.clone();
        let downloading = self.downloading_host_version();
        let mut download = false;
        let mut install = None;
        Frame::NONE
            .fill(PANEL)
            .stroke(Stroke::new(1_f32, BORDER))
            .corner_radius(12)
            .inner_margin(20)
            .show(ui, |ui| {
                let header = row(ui, 30.);
                glyph(ui, header.left_center() + vec2(11., 0.), Icon::TriangleAlert, 22., WARN);
                left(ui, header.left_center() + vec2(36., 0.), title, bold(21.), WHITE);
                let line = |ui: &mut Ui, text: &str, color| {
                    row(ui, 9.);
                    let h = lines_height(ui, ui.available_width(), text, regular(16.), 23.);
                    let r = row(ui, h);
                    paragraph(ui, r, text, regular(16.), color, 23., false);
                };
                line(ui, &format!("Host  {display}     ·     This PC  {local}"), DIM);
                if downloading {
                    row(ui, 18.);
                    let area = row(ui, 69.);
                    self.download_progress(ui, area);
                    return;
                }
                if checking && supported {
                    line(ui, "Checking the installer…", DIM);
                    return;
                }
                let can_install = supported && refused.is_none() && staged.is_some();
                if !can_install {
                    line(ui, note, INK);
                }
                if !supported {
                    return;
                }
                if let Some(message) = refused {
                    line(ui, &message, WARN);
                    return;
                }
                if let Some(ref message) = error {
                    line(ui, message, ERROR);
                }
                if older {
                    line(ui, "An older version replaces Core Launcher on this PC. Your servers, clients and settings stay in place.", DIM);
                }
                let (style, icon, label) = if can_install {
                    if self.running() {
                        line(ui, "Stop Minecraft and any running servers before installing.", WARN);
                    }
                    (ActionStyle::Primary, Icon::Download, format!("Install Core Launcher {display}"))
                } else if error.is_some() {
                    (ActionStyle::Secondary, Icon::RefreshCw, "Retry download".into())
                } else if older {
                    (ActionStyle::Secondary, Icon::Download, format!("Download older version {display}"))
                } else {
                    (ActionStyle::Primary, Icon::Download, format!("Download Core Launcher {display}"))
                };
                row(ui, 17.);
                let r = row(ui, 44.);
                let w = (width(ui, &label, bold(16.)) + 70.).min(r.width());
                let button = at(r.left(), r.top(), w, r.height());
                if style.button(ui, button, Some(icon), &label, enabled && (!can_install || !self.running()), 16.) {
                    install = staged;
                    download = !can_install;
                }
            });
        if let Some(release) = install {
            self.confirm_install(release);
        } else if download {
            self.get_host_version(host);
        }
    }
}
