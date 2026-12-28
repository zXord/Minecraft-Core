//! Keep the results of client-only version checks across tab changes. A scan
//! belongs to one instance, one target runtime and one set of host file names.
use super::*;
use crate::mods::{Item, Store, compatibility::Review};
mod dialog;

struct Scan {
    job: Job,
    result: Receiver<Result<Review>>,
    interactive: bool,
}
impl Drop for Scan {
    fn drop(&mut self) {
        self.job.cancel();
    }
}

#[derive(Default)]
pub(super) struct Compatibility {
    current: Option<Runtime>,
    pub(super) previous: Option<String>,
    claimed: Vec<String>,
    scan: Option<Scan>,
    report: Option<Review>,
    visible: bool,
    details: bool,
    continued: bool,
}

impl Compatibility {
    pub(super) fn remember(&mut self, root: &Root) {
        self.current = client::last_runtime(root);
    }
    pub(super) fn cancel(&self) {
        if let Some(scan) = &self.scan {
            scan.job.cancel();
        }
    }
    pub(super) fn clear(&mut self) {
        self.scan = None;
        self.report = None;
        self.visible = false;
        self.details = false;
        self.continued = false;
    }
    pub(super) fn track(&mut self, target: &Runtime, offers: &[Value]) -> bool {
        let mut names = offers
            .iter()
            .filter_map(|v| v["fileName"].as_str().map(str::to_lowercase))
            .collect::<Vec<_>>();
        names.sort_unstable();
        let changed = self.current.as_ref().is_some_and(|v| v != target);
        if changed {
            self.previous = self.current.as_ref().map(|v| v.minecraft_version.clone());
        }
        if changed || self.claimed != names {
            self.clear();
        }
        self.claimed = names;
        self.current = Some(target.clone());
        changed
    }
    pub(super) fn pending(&self) -> Option<&Review> {
        self.report.as_ref().filter(|_| !self.continued)
    }
    pub(super) fn show(&mut self) {
        self.visible = self.report.is_some();
        self.details = false;
    }
}

impl Desktop {
    pub(in crate::desktop) fn reset_client_checks(&mut self) {
        self.friend.compatibility.clear();
    }
    pub(in crate::desktop) fn client_check_progress(&self) -> Option<crate::job::Progress> {
        self.friend
            .compatibility
            .scan
            .as_ref()
            .map(|scan| scan.job.progress())
    }
    pub(in crate::desktop) fn checking_client_mods(&self) -> bool {
        self.friend.compatibility.scan.is_some()
    }
    pub(in crate::desktop) fn client_mod_check(&self) -> Option<&Review> {
        self.friend.compatibility.report.as_ref()
    }
    pub(in crate::desktop) fn review_client_mods(&mut self) {
        self.friend.compatibility.show();
    }
    pub(super) fn has_client_updates(&self) -> bool {
        self.friend
            .compatibility
            .pending()
            .is_some_and(|v| !v.updates.is_empty() || !v.incompatible.is_empty())
    }
    // Trigger a check after changing the game version, and after a download.
    // Ordinary presence checks do not poll Modrinth.
    pub(super) fn track_client_target(&mut self, after_download: bool) {
        let info = &self.friend.info;
        let (Ok(rt), Ok(offered)) = (
            management::required_runtime(info),
            management::offered_mods(info),
        ) else {
            self.reset_client_checks();
            return;
        };
        if self.friend.matching() {
            self.reset_client_checks();
            return;
        }
        let changed = self.friend.compatibility.track(&rt, offered);
        if (changed || after_download)
            && self.worker.is_some()
            && self.page == Page::Play
            && let Err(e) = self.start_client_check(rt, offered.to_vec(), None, false)
        {
            self.log(e.to_string(), true);
        }
    }
    pub(in crate::desktop) fn start_client_check(
        &mut self,
        rt: Runtime,
        offered: Vec<Value>,
        items: Option<Vec<Item>>,
        interactive: bool,
    ) -> Result<()> {
        ensure!(!self.friend.matching(), "Use the matching client pack");
        let instance = self.selected()?.clone();
        let check = &mut self.friend.compatibility;
        check.track(&rt, &offered);
        check.clear();
        let job = Job::default();
        let hub = self.hub.for_job(&job);
        let repaint = self.repaint.clone();
        let (tx, rx) = mpsc::channel();
        check.scan = Some(Scan {
            job: job.clone(),
            result: rx,
            interactive,
        });
        std::thread::spawn(move || {
            let read = || -> Result<Review> {
                let root = instance.root()?;
                let list = match items {
                    Some(v) => v,
                    None => Review::personal_files(&root, &offered, &job)?,
                };
                Review::check(&root, &rt, &list, &offered, &hub.web, &job)
            };
            if tx.send(read()).is_ok() {
                repaint.request_repaint();
            }
        });
        Ok(())
    }
    pub(super) fn tick_client_check(&mut self) {
        let check = &mut self.friend.compatibility;
        let Some(scan) = &check.scan else {
            return;
        };
        let result = match scan.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Client mod check interrupted"))
            }
        };
        let interactive = scan.interactive && matches!(self.page, Page::Mods | Page::Play);
        check.scan = None;
        match result {
            Ok(report) => {
                let issues = !report.updates.is_empty() || !report.incompatible.is_empty();
                let unknown = report.unknown.len() + report.errors.len();
                check.visible = interactive && issues;
                if self.page == Page::Mods {
                    self.content.set_client_updates(&report);
                }
                check.report = Some(report);
                if interactive && !issues {
                    if unknown == 0 {
                        self.notify("All client mods are up to date.");
                    } else {
                        self.notify(format!(
                            "Could not verify {unknown} client mod{}.",
                            if unknown == 1 { "" } else { "s" }
                        ));
                    }
                }
            }
            Err(error) if interactive => self.error(error),
            Err(error) => self.record(&error.to_string(), crate::diagnostics::Level::Debug),
        }
    }
    fn change_personal_mods(&mut self, disable: bool) -> Result<()> {
        let item = self.selected()?.clone();
        let session = if item.is_standalone() {
            None
        } else {
            Some(self.friend.host()?)
        };
        let config = self.friend.config.clone();
        let report = self
            .friend
            .compatibility
            .report
            .clone()
            .context("Refresh the mod list first.")?;
        ensure!(
            !self.hub.active(&self.id()),
            "Stop the client before changing mods"
        );
        self.run_download(
            if disable {
                "Disabling incompatible mods"
            } else {
                "Updating client mods"
            },
            move |hub, job| {
                let root = item.root()?;
                let info;
                let (rt, offered) = if let Some(session) = &session {
                    info = session.info_with(&job)?;
                    ensure!(
                        info["clientModpack"].is_null(),
                        "Use the matching client pack"
                    );
                    (
                        management::required_runtime(&info)?,
                        management::offered_mods(&info)?,
                    )
                } else {
                    (config.local_runtime(&item)?, &[][..])
                };
                if disable {
                    report.disable(&root, &rt, offered, &job)?;
                } else {
                    let plan = report.propose(&root, &rt, offered, &hub.web, &job)?;
                    Store::new(&root, Kind::Client).apply(&hub.web, &plan, &job)?;
                }
                session
                    .map(|s| Connection::read(&root, s, &job))
                    .transpose()
            },
            move |app, c| {
                app.reset_client_checks();
                if let Some(connection) = c {
                    app.accept_connection(connection)?;
                }
                if app.page == Page::Mods {
                    app.refresh_content();
                } else {
                    app.track_client_target(true);
                }
                app.notify(if disable {
                    "Incompatible client mods disabled successfully"
                } else {
                    "Client mods updated successfully"
                });
                Ok(())
            },
        );
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_compatibility(&mut self, name: &str) -> Result<()> {
        let rt = management::required_runtime(&self.friend.info)?;
        let report = Review::example(&self.root()?, rt);
        let check = &mut self.friend.compatibility;
        check.report = Some(report);
        check.previous = Some("1.20.1".into());
        check.visible = name != "client-updates";
        check.details = name == "client-compat-details";
        Ok(())
    }
}
