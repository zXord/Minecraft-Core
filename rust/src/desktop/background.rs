//! Lifecycle work is independent of the animation loop. Windows may deliver
//! no redraw events at all while the window is minimized to the tray.
use super::*;
use crate::{
    mods,
    profile::Server,
    schedule::{Schedule, Timer},
    transaction,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
};

pub(super) struct Worker {
    cancel: Job,
    hours: Arc<AtomicU8>,
    stop: Sender<()>,
    handle: Option<JoinHandle<()>>,
}
impl Worker {
    pub(super) fn upgrading_world(&self) -> Option<Job> {
        self.cancel
            .progress()
            .world_upgrade
            .then(|| self.cancel.clone())
    }
    pub fn stop(&self) {
        self.cancel.cancel();
        let _ = self.stop.send(());
    }
    pub fn change_interval(&self, hours: u8) {
        self.hours.store(hours, Ordering::Release);
    }
    #[cfg(all(test, windows))]
    pub fn simulate_slow_shutdown(&mut self) {
        // Reproduce a schedule check finishing after the last repaint.
        let running = self.handle.take().unwrap();
        self.handle = Some(thread::spawn(move || {
            running.join().unwrap();
            thread::sleep(Duration::from_millis(350));
        }));
    }
    pub fn pending(&self) -> bool {
        self.handle.as_ref().is_some_and(|t| !t.is_finished())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Queue {
    tx: Sender<Event>,
    hub: Hub,
    ctx: Repaint,
    job: Job,
    hours: Arc<AtomicU8>,
    inbox: Option<crate::packs::notices::Inbox>,
    timers: HashMap<String, Timer>,
    errors: HashMap<String, String>,
    watch_check: HashMap<String, Instant>,
    missing_folders: HashSet<String>,
}
impl Queue {
    fn new(app: &Desktop) -> Self {
        let job = Job::default();
        Self {
            hours: Arc::new(AtomicU8::new(
                mods::WatchOptions::read(app.settings()).hours,
            )),
            inbox: app.inbox.clone(),
            tx: app.sender.clone(),
            hub: app.hub.for_job(&job),
            ctx: app.repaint.clone(),
            job,
            timers: HashMap::new(),
            errors: HashMap::new(),
            watch_check: HashMap::new(),
            missing_folders: HashSet::new(),
        }
    }
    fn report(&mut self, item: &Instance, work: &'static str, result: Result<String>) {
        if self.job.check().is_err() {
            return;
        }
        let key = format!("{}:{work}", item.id);
        match &result {
            Ok(text) => {
                self.errors.remove(&key);
                if text.is_empty() {
                    return;
                }
            }
            Err(e) => {
                let message = format!("{e:#}");
                if self.errors.get(&key) == Some(&message) {
                    return;
                }
                self.errors.insert(key, message);
            }
        }
        let _ = self.tx.send(Event::Background {
            work,
            instance: item.name.clone(),
            result,
        });
        self.ctx.request_repaint();
    }
    fn backup(&mut self, item: &Instance, launch: bool) -> Result<String> {
        let root = item.root()?;
        if transaction::needs_recovery(&root)? {
            return Ok(String::new());
        }
        let config = Server::load(&root)?;
        let schedule = Schedule::read(&config)?;
        let timer = self.timers.entry(item.id.clone()).or_default();
        let scope = if launch && schedule.enabled && schedule.run_on_launch {
            Some(schedule.scope)
        } else {
            timer.poll(&schedule, chrono::Local::now())?
        };
        if let Some(scope) = scope {
            self.job.check()?;
            if schedule.only_after_play
                && !schedule.has_player_activity(
                    &root,
                    self.hub.process(&item.id).as_ref(),
                    chrono::Utc::now(),
                    &self.job,
                )?
            {
                // poll has already advanced the deadline. Do not publish,
                // run retention or claim that a backup was completed.
                return Ok(String::new());
            }
            let trigger = if launch && schedule.run_on_launch {
                "app-launch"
            } else {
                "auto"
            };
            let result = self.hub.backup_observed(
                &item.id,
                scope,
                trigger,
                &self.job,
                |previous, saved| {
                    let _ = self.tx.send(Event::AutomaticBackup(
                        item.id.clone(),
                        previous,
                        Box::new(saved),
                    ));
                    self.ctx.request_repaint();
                },
            )?;
            return Ok(format!("{} · Saved {}", item.name, result.name));
        }
        Ok(String::new())
    }
    fn start(&self, item: &Instance) -> Result<String> {
        let root = item.root()?;
        ensure!(
            !transaction::needs_recovery(&root)?,
            "Recover interrupted changes before starting"
        );
        let config = Server::load(&root)?;
        self.job.check()?;
        if config.auto_start_management && !self.hub.hosting(&item.id) {
            self.hub.start_host(&item.id)?;
        }
        self.job.check()?;
        if config.auto_start_minecraft && !self.hub.active(&item.id) {
            self.hub.start_server(&item.id, &self.job)?;
        }
        Ok(String::new())
    }
    fn watches(&mut self, item: &Instance) -> Result<String> {
        let root = item.root()?;
        if item.kind == Kind::Server
            && let Some(inbox) = &self.inbox
        {
            let check = inbox.check(item, &self.hub.web, &self.job).map(|notice| {
                notice
                    .map(|n| {
                        format!(
                            "{} · {} · {}",
                            item.name,
                            n.change.title(),
                            n.release.version
                        )
                    })
                    .unwrap_or_default()
            });
            self.report(item, "Modpack releases", check);
        }
        let hours = self.hours.load(Ordering::Acquire);
        if !mods::watch_due(&root, hours)? || transaction::needs_recovery(&root)? {
            return Ok(String::new());
        }
        let found = mods::check_watches(&root, &self.hub.web, hours, &self.job)?;
        if !found.is_empty() {
            let _ = self.tx.send(Event::Availability(item.id.clone(), found));
            self.ctx.request_repaint();
        }
        Ok(String::new())
    }
    fn tick(&mut self, launch: bool) {
        let mut items = self.hub.instances();
        if let Some(inbox) = &self.inbox
            && let Err(error) = inbox.retain(&items)
        {
            let _ = self.tx.send(Event::Background {
                work: "Modpack notifications",
                instance: String::new(),
                result: Err(error),
            });
        }
        items.retain(|i| !i.blocked);
        self.missing_folders
            .retain(|id| items.iter().any(|i| &i.id == id));
        self.watch_check
            .retain(|id, _| items.iter().any(|i| &i.id == id));
        // Don't turn one disconnected drive into a startup, backup and mod
        // error on every profile. Only suppress genuine absence. Permission
        // errors and malformed configurations still go through normal checks.
        items.retain(|item| {
            if self.job.check().is_err() {
                return false;
            }
            if item.kind == Kind::Client && !self.watch_due(item) {
                return false;
            }
            let missing = item.folder_missing();
            if missing != self.missing_folders.contains(&item.id) {
                if missing {
                    self.missing_folders.insert(item.id.clone());
                    self.watch_check.remove(&item.id);
                } else {
                    self.missing_folders.remove(&item.id);
                }
                let _ = self.tx.send(Event::FolderStatus(item.clone(), missing));
                self.ctx.request_repaint();
            }
            !missing
        });
        self.timers
            .retain(|id, _| items.iter().any(|i| &i.id == id));
        for item in items.iter().filter(|i| i.kind == Kind::Server) {
            if self.job.check().is_err() {
                return;
            }
            let result = self.backup(item, launch);
            self.report(item, "Automatic backup", result);
            if launch {
                self.report(item, "Startup", self.start(item));
            }
        }
        for item in &items {
            if self.job.check().is_err() {
                return;
            }
            // A skipped poll is not a successful check. Keep the previous
            // error until a scheduled check actually succeeds.
            if !self.watch_due(item) {
                continue;
            }
            self.watch_check.insert(item.id.clone(), Instant::now());
            let result = self.watches(item);
            self.report(item, "Mod availability", result);
        }
    }
    fn watch_due(&self, item: &Instance) -> bool {
        self.watch_check
            .get(&item.id)
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(600))
    }
}

impl Desktop {
    pub(super) fn set_folder_status(&mut self, item: &Instance, missing: bool) {
        use crate::diagnostics::{Details, Level};
        if self.missing_folders.contains(&item.id) == missing {
            return;
        }
        let (level, text) = if missing {
            self.missing_folders.insert(item.id.clone());
            (Level::Warn, "Folder unavailable. Background checks paused.")
        } else {
            self.missing_folders.remove(&item.id);
            (
                Level::Info,
                "Folder available again. Background checks resumed.",
            )
        };
        self.record_for(
            text,
            level,
            "Profile folder",
            &item.name,
            Details::default(),
        );
    }

    // Never hide control of a live game or management server.
    pub(super) fn folder_unavailable(&self) -> bool {
        self.instance.as_ref().is_some_and(|item| {
            self.missing_folders.contains(&item.id)
                && !self.busy()
                && !self.hub.active(&item.id)
                && !self.hub.hosting(&item.id)
        })
    }

    // Scheduled work may concern a different profile than the visible page.
    pub(super) fn background_notice(&mut self, work: &str, instance: &str, result: Result<String>) {
        use crate::diagnostics::{Details, Level, scrub};
        match result {
            Ok(message) => {
                if !message.is_empty() {
                    self.record_for(&message, Level::Info, work, instance, Details::default());
                    self.enqueue_notice(message, None);
                }
            }
            Err(error) => {
                let summary = if instance.is_empty() {
                    format!("{work} failed")
                } else {
                    format!("{work} failed for {instance}")
                };
                let error = error.context(summary.clone());
                self.record_for(
                    &format!("{error:#}"),
                    Level::Error,
                    work,
                    instance,
                    Details::from_error(&error),
                );
                self.enqueue_notice(scrub(&summary), Some(self.logs.latest_id()));
            }
        }
    }
    pub(super) fn startup(&mut self) {
        self.start_panel_on_launch();
        let (stop, rx) = mpsc::channel();
        let mut queue = Queue::new(self);
        let cancel = queue.job.clone();
        let hours = queue.hours.clone();
        let updates = self.updates.enabled;
        let handle = thread::spawn(move || {
            queue.tick(true);
            let mut next = Instant::now();
            let mut expire = Instant::now();
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                rx.recv_timeout(Duration::from_secs(10))
            {
                queue.tick(false);
                if Instant::now() >= expire && queue.job.check().is_ok() {
                    let _ = crate::packs::retained::expire(
                        &queue.hub.profile,
                        chrono::Utc::now(),
                        &queue.job,
                    );
                    expire = Instant::now() + Duration::from_secs(24 * 60 * 60);
                }
                if updates && Instant::now() >= next && queue.job.check().is_ok() {
                    let result = crate::update::check(&queue.hub.web, None);
                    let _ = queue.tx.send(Event::Release(result));
                    queue.ctx.request_repaint();
                    next = Instant::now() + Duration::from_secs(12 * 60 * 60);
                }
            }
        });
        self.worker = Some(Worker {
            stop,
            cancel,
            hours,
            handle: Some(handle),
        });
    }
    pub(super) fn draining(&self) -> bool {
        self.worker.as_ref().is_some_and(Worker::pending)
    }
}

#[cfg(test)]
mod tests;
