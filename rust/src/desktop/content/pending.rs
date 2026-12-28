//! The server's Mods badge stays visible on every tab. Give each selected
//! server its own results and cancel its reader when the selection changes.
use super::{
    checks::{INTERVAL, Scan},
    *,
};
use std::collections::HashMap;

const LOCATIONS: [Location; 3] = [Location::Mods, Location::Shaders, Location::Resources];

#[derive(PartialEq)]
struct Input {
    runtime: Option<Runtime>,
    managed: bool,
    ignored: BTreeMap<String, Value>,
    rows: Vec<String>,
}

struct Report {
    input: Input,
    offers: Vec<(Item, Release)>,
    unavailable: BTreeSet<String>,
}

type CatalogScan = (Vec<Location>, Scan<(Location, Result<Report>)>);

#[derive(Default)]
pub(in crate::desktop) struct Pending {
    scan: Option<CatalogScan>,
    checked: HashMap<Location, Instant>,
    reports: HashMap<Location, Report>,
}

// Several profiles may point to the same Minecraft version. A report
// still belongs to one exact instance and folder, including its loader.
#[derive(PartialEq, Eq)]
struct Key {
    instance: String,
    path: PathBuf,
    managed: bool,
    minecraft: Option<String>,
    loader: Option<String>,
    build: Option<String>,
}

impl Key {
    fn for_server(item: &Instance, view: &server::ServerView) -> Self {
        Self {
            instance: item.id.clone(),
            path: item.path.clone(),
            managed: view.managed,
            minecraft: view.config.version.clone(),
            loader: view.config.loader.clone(),
            build: view.config.loader_version.clone(),
        }
    }
}

#[derive(Default)]
pub(in crate::desktop) struct Recent(std::collections::VecDeque<(Key, Pending)>);

impl Desktop {
    pub(in crate::desktop) fn park_server_checks(&mut self) {
        let Some(old) = self.instance.as_ref().filter(|v| v.kind == Kind::Server) else {
            return;
        };
        let key = Key::for_server(old, &self.server);
        let mut pending = std::mem::take(&mut self.server.pending);
        let next = self.profile.data.selected();
        // A reader may continue only if the user reselected the same server.
        if !next.is_some_and(|v| v.id == old.id && v.path == old.path && v.kind == Kind::Server) {
            pending.scan = None;
        }
        let recent = &mut self.recent_checks.0;
        recent.retain(|(k, _)| {
            k.instance != old.id
                && self
                    .profile
                    .data
                    .instances
                    .iter()
                    .any(|item| item.id == k.instance)
        });
        if !pending.checked.is_empty() || pending.scan.is_some() {
            recent.push_front((key, pending));
            recent.truncate(4);
        }
    }

    pub(in crate::desktop) fn restore_server_checks(&mut self) {
        let Some(item) = self.instance.as_ref().filter(|v| v.kind == Kind::Server) else {
            return;
        };
        let key = Key::for_server(item, &self.server);
        let recent = &mut self.recent_checks.0;
        if let Some(index) = recent.iter().position(|(k, _)| k.instance == key.instance)
            && let Some((old, mut pending)) = recent.remove(index)
            && old == key
            && self.recovery.is_none()
            && !item.blocked
            && self.auto_updates()
        {
            pending.checked.retain(|_, t| t.elapsed() < INTERVAL);
            pending
                .reports
                .retain(|loc, _| pending.checked.contains_key(loc));
            self.server.pending = pending;
        }
    }
}

impl Listing {
    pub(super) fn same_update_input(&self, incoming: &Self) -> bool {
        matches!((self.input(), incoming.input()), (Ok(before), Ok(after)) if before == after)
    }
    pub(super) fn server(root: &Root, location: Location, job: &Job) -> Result<Self> {
        let mut data = Self::local(root, Kind::Server, location, job)?;
        if location == Location::Mods {
            let store = Store::new(root, Kind::Server);
            for other in [Location::Shared, Location::Unassigned] {
                data.items.extend(store.list(other, job)?);
            }
            data.items.sort_by_cached_key(|v| v.name.to_lowercase());
        }
        let server = Server::load(root)?;
        data.rt = control::runtime(root, &server).ok();
        if !server.allow_server_downloads && !data.managed {
            data.unmatched = mods::unmatched_shared_file_indices(&data.items).collect();
        }
        Ok(data)
    }

    fn input(&self) -> Result<Input> {
        let mut rows = self
            .index()
            .rows
            .iter()
            .map(|r| r.review(&self.items))
            .collect::<Result<Vec<_>>>()?;
        rows.sort_unstable();
        Ok(Input {
            runtime: self.rt.clone(),
            managed: self.managed,
            ignored: self.ignored.clone(),
            rows,
        })
    }

    fn scan(&self, location: Location, root: &Root, hub: &Hub, job: &Job) -> Result<Report> {
        let input = self.input()?;
        let mut check = mods::UpdateCheck::default();
        if let Some(rt) = &self.rt
            && !(self.managed && location == Location::Mods)
        {
            let loader = if location == Location::Mods {
                rt.loader_family.as_str()
            } else {
                ""
            };
            if !self.items.is_empty() {
                check = mods::updates_for(
                    root,
                    &hub.web,
                    &self.items,
                    &rt.minecraft_version,
                    loader,
                    Some(rt),
                    job,
                )?;
            }
        }
        Ok(Report {
            input,
            offers: check.offers,
            unavailable: check.unavailable,
        })
    }
}

impl Pending {
    pub(in crate::desktop) fn count(&self) -> usize {
        self.reports
            .values()
            .map(|report| report.offers.len())
            .sum()
    }
    // Catalog offers already group identical copies on both sides. A
    // resource pack and shader may legitimately share the same file name.
    pub(super) fn count_for(&self, loc: Location) -> usize {
        self.reports.get(&loc).map_or(0, |r| r.offers.len())
    }
    pub(in crate::desktop) fn stop(&self) {
        if let Some((_, scan)) = &self.scan {
            scan.job.cancel();
        }
    }
    pub(super) fn reset_timer(&mut self) {
        self.scan = None;
        self.checked.clear();
    }
    pub(super) fn progress(&self) -> Option<crate::job::Progress> {
        self.scan.as_ref().map(|(_, scan)| scan.job.progress())
    }
    pub(super) fn checking(&self, location: Location) -> bool {
        self.scan
            .as_ref()
            .is_some_and(|(locations, _)| locations.contains(&location))
    }
    pub(super) fn cancel(&mut self, location: Location) {
        if self.checking(location) {
            self.scan = None;
        }
    }
    pub(super) fn forget(&mut self, location: Location) {
        self.cancel(location);
        self.reports.remove(&location);
        self.checked.remove(&location);
    }
    fn put(&mut self, location: Location, report: Report) {
        self.cancel(location);
        self.checked.insert(location, Instant::now());
        self.reports.insert(location, report);
    }
    fn due(&self, location: Location, managed: bool) -> bool {
        !(managed && location == Location::Mods)
            && self
                .checked
                .get(&location)
                .is_none_or(|at| at.elapsed() >= INTERVAL)
    }
    fn next(&self, preferred: Option<Location>, managed: bool) -> Option<Location> {
        preferred
            .into_iter()
            .chain(LOCATIONS)
            .find(|&loc| self.due(loc, managed))
    }
}

impl Desktop {
    /// An accepted update already has a verified receipt. Patch only that
    /// server's open listing. A changed row loses its offer on both sides,
    /// while unrelated offers keep the original 30-minute check deadline.
    pub(super) fn apply_server_updates(&mut self, changes: Vec<mods::FileChange>) -> Result<bool> {
        if self.kind() != Some(Kind::Server)
            || self.page != Page::Mods
            || !self.content.checked
            || !matches!(self.content.mode, Mode::Installed | Mode::Updates)
            || self.content.updates.is_none()
            || changes.is_empty()
        {
            return Ok(false);
        }
        let loc = self.content.location;
        let Some(report) = self.server.pending.reports.get(&loc) else {
            return Ok(false);
        };
        let Some(checked) = self.server.pending.checked.get(&loc).copied() else {
            return Ok(false);
        };
        let data = &mut self.content.data;
        if report.input != data.input()? {
            return Ok(false);
        }
        let mut remove = BTreeSet::new();
        let mut affected = BTreeSet::new();
        for change in &changes {
            let new = &change.installed;
            if new.location.kind() != loc.kind() {
                return Ok(false);
            }
            if let Some(old) = &change.previous {
                let Some(i) = data.items.iter().position(|item| {
                    old.location == item.location
                        && same_entry(old, item)
                        && old.project_id == item.project_id
                        && old.version_id == item.version_id
                }) else {
                    return Ok(false);
                };
                remove.insert(i);
                affected.insert(mods::rows::key(old));
            }
            affected.insert(mods::rows::key(new));
        }
        for i in remove.into_iter().rev() {
            data.items.swap_remove(i);
        }
        for change in &changes {
            self.content
                .unavailable
                .remove(&change.installed.project_id);
        }
        data.items
            .extend(changes.into_iter().map(|change| change.installed));
        data.items.sort_by_cached_key(|v| v.name.to_lowercase());
        data.index.take();
        data.recheck_dependencies();
        if !self.server.config.allow_server_downloads && !data.managed {
            data.unmatched = mods::unmatched_shared_file_indices(&data.items).collect();
            data.show_unmatched &= !data.unmatched.is_empty();
        }
        self.content.inspection = None;
        self.content.changelog = None;
        self.content.selected.retain(|key| !affected.contains(key));
        self.content.expanded.retain(|key| !affected.contains(key));
        self.content
            .suggestions
            .retain(|key, _| !affected.contains(key));
        if let Some(offers) = &mut self.content.updates {
            offers.retain(|(item, _)| !affected.contains(&mods::rows::key(item)));
        }
        self.remember_updates()?;
        self.server.pending.checked.insert(loc, checked);
        Ok(true)
    }

    pub(super) fn remember_updates(&mut self) -> Result<()> {
        let server = self.kind() == Some(Kind::Server);
        if (server || self.friend.managed || self.content.location != Location::Mods)
            && let Some(offers) = &self.content.updates
        {
            let input = self.content.data.input()?;
            let cache = if server {
                &mut self.server.pending
            } else {
                &mut self.friend.asset_updates
            };
            cache.put(
                self.content.location,
                Report {
                    input,
                    offers: offers.clone(),
                    unavailable: self.content.unavailable.clone(),
                },
            );
        }
        Ok(())
    }

    /// Check the digest, version, disabled state and all destinations again
    /// before offering an update from a different view of the same server.
    pub(super) fn adopt_updates(&mut self) -> Result<()> {
        let loc = self.content.location;
        let server = self.kind() == Some(Kind::Server);
        if !server && !self.friend.managed && loc == Location::Mods {
            return Ok(());
        }
        let cache = if server {
            &mut self.server.pending
        } else {
            &mut self.friend.asset_updates
        };
        if !server
            && cache
                .checked
                .get(&loc)
                .is_some_and(|t| t.elapsed() >= INTERVAL)
        {
            cache.forget(loc);
            self.content.checked_at = None;
            self.content.updates = None;
        }
        if let Some(report) = cache.reports.get(&loc) {
            if report.input == self.content.data.input()? {
                self.content.updates = Some(report.offers.clone());
                self.content.unavailable.clone_from(&report.unavailable);
                self.content.checked_at = cache.checked.get(&loc).copied();
            } else {
                self.content.updates = None;
                self.content.unavailable.clear();
                self.content.checked_at = None;
                self.content.update_scan = None;
                cache.forget(loc);
            }
        }
        Ok(())
    }

    pub(in crate::desktop) fn poll_server_updates(&mut self) {
        if self.kind() != Some(Kind::Server)
            || !self.auto_updates()
            || self.recovery.is_some()
            || self.instance.as_ref().is_some_and(|item| item.blocked)
            || self.busy()
            || !HOST_TABS.iter().any(|(page, _)| *page == self.page)
        {
            return;
        }
        let visible =
            (self.page == Page::Mods && self.content.checked).then_some(self.content.location);
        // Publish each category as soon as it is ready, even if the rest of
        // the background scan is still running.
        while let Some((waiting, scan)) = &mut self.server.pending.scan {
            let (location, result) = match scan.result.try_recv() {
                Ok(Ok(row)) => row,
                Err(mpsc::TryRecvError::Empty) => return,
                failed => {
                    for loc in std::mem::take(waiting) {
                        self.server.pending.checked.insert(loc, Instant::now());
                    }
                    self.server.pending.scan = None;
                    let message = match failed {
                        Ok(Err(error)) => error.to_string(),
                        _ => "Update check stopped".into(),
                    };
                    self.record(&message, crate::diagnostics::Level::Debug);
                    break;
                }
            };
            waiting.retain(|loc| *loc != location);
            if waiting.is_empty() {
                self.server.pending.scan = None;
            }
            match result {
                Ok(report) => {
                    self.server.pending.put(location, report);
                    if visible == Some(location)
                        && let Err(e) = self.adopt_updates()
                    {
                        self.record(&e.to_string(), crate::diagnostics::Level::Debug);
                    }
                }
                Err(e) => {
                    self.server.pending.checked.insert(location, Instant::now());
                    self.record(&e.to_string(), crate::diagnostics::Level::Debug);
                }
            }
        }
        let Some(first) = self.server.pending.next(visible, self.server.managed) else {
            if let Some(time) = self
                .server
                .pending
                .checked
                .iter()
                .filter(|(loc, _)| !self.server.managed || **loc != Location::Mods)
                .map(|(_, time)| time)
                .min()
            {
                self.ctx
                    .request_repaint_after(INTERVAL.saturating_sub(time.elapsed()));
            }
            return;
        };
        let Some(instance) = self.instance.clone() else {
            return;
        };
        let mut due = vec![first];
        due.extend(
            LOCATIONS
                .into_iter()
                .filter(|&loc| loc != first && self.server.pending.due(loc, self.server.managed)),
        );
        let job = Job::default();
        let hub = self.hub.for_job(&job);
        let (tx, rx) = mpsc::channel();
        self.server.pending.scan = Some((
            due.clone(),
            Scan {
                job: job.clone(),
                result: rx,
            },
        ));
        let repaint = self.repaint.clone();
        let mut current = (visible == Some(first)).then(|| Listing {
            items: self.content.data.items.clone(),
            rt: self.content.data.rt.clone(),
            managed: self.content.data.managed,
            ignored: self.content.data.ignored.clone(),
            ..Default::default()
        });
        std::thread::spawn(move || {
            // Inventory first, then one meter across all due project lookups.
            // Reuse both the visible inventory and the inventories read here.
            let root = match instance.root() {
                Ok(root) => root,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    repaint.request_repaint();
                    return;
                }
            };
            let mut batches = vec![];
            let mut total = 0;
            for location in due {
                if job.check().is_err() {
                    return;
                }
                let listing = match current.take() {
                    Some(data) => Ok(data),
                    None => Listing::server(&root, location, &job),
                };
                let offset = total;
                if let Ok(data) = &listing
                    && data.rt.is_some()
                    && !(data.managed && location == Location::Mods)
                {
                    total += mods::project_count(&data.items);
                }
                batches.push((location, listing, offset));
            }
            for (location, listing, offset) in batches {
                if job.check().is_err() {
                    return;
                }
                let part = job.catalog_range(offset, total);
                let report = listing.and_then(|data| data.scan(location, &root, &hub, &part));
                if tx.send(Ok((location, report))).is_err() {
                    return;
                }
                repaint.request_repaint();
            }
        });
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_tab_totals(&mut self, resources: usize) -> Result<()> {
        self.fixture_mods("mods-managed")?;
        let example = self
            .content
            .data
            .items
            .first()
            .context("No test content")?
            .clone();
        for (loc, count) in [(Location::Shaders, 2), (Location::Resources, resources)] {
            self.server.pending.put(
                loc,
                Report {
                    input: Listing::default().input()?,
                    offers: vec![(example.clone(), Release::default()); count],
                    unavailable: BTreeSet::new(),
                },
            );
        }
        Ok(())
    }
    pub(in crate::desktop) fn fixture_content_check(&mut self, catalog: bool) {
        let job = Job::default();
        if catalog {
            job.catalog_step("Checking mod updates".into(), 268, 400);
        }
        let (_, rx) = mpsc::channel();
        self.server.pending.scan = Some((LOCATIONS.to_vec(), Scan { job, result: rx }));
    }

    pub(in crate::desktop) fn fixture_server_updates(&mut self) -> Result<()> {
        let update = mods::fixtures::cached(&self.hub.profile)?;
        self.content.updates = Some(
            self.content
                .project_rows()
                .into_iter()
                .map(|row| {
                    let mut next = update.clone();
                    next.project = row.project_id.clone();
                    next.file = format!("{}-2.jar", row.project_id);
                    (row, next)
                })
                .collect(),
        );
        self.content.filter = "jar".into();
        self.remember_updates()
    }
    pub(in crate::desktop) fn assert_remaining_server_updates(&self, n: usize) {
        assert_eq!(self.server.pending.count(), n);
        assert_eq!(self.content.updates.as_ref().map(Vec::len), Some(n));
        assert!(self.content.checked);
        assert_eq!(self.content.filter, "jar");
        assert_ne!(
            self.server.pending.next(Some(Location::Mods), false),
            Some(Location::Mods)
        );
        assert!(!self.server.pending.checking(Location::Mods));
    }
    pub(in crate::desktop) fn fixture_host_releases(
        &mut self,
        releases: Vec<Release>,
    ) -> Result<()> {
        let rows = self.content.project_rows();
        let mut updates = vec![];
        for file in releases {
            let row = rows
                .iter()
                .find(|v| v.project_id == file.project)
                .context("Missing temporary mod")?;
            updates.push((row.clone(), file));
        }
        self.content.filter = "jar".into();
        self.content.updates = Some(updates);
        self.remember_updates()
    }
    pub(in crate::desktop) fn verify_host_receipt(&self) -> Result<()> {
        let listed = Listing::server(&self.root()?, Location::Mods, &Job::default())?;
        ensure!(
            listed.input()? == self.content.data.input()?,
            "Fresh scan disagrees with the update"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn app(root: &Root) -> Result<Desktop> {
        let profile = root.dir("profile")?;
        let mut p = Profile::open(profile.path())?;
        for name in ["Second", "First"] {
            let host = root.dir(name)?;
            Server {
                version: Some("1.21.1".into()),
                ..Default::default()
            }
            .save(&host)?;
            let instance = Instance::new(Kind::Server, name, host.path())?;
            p.edit(|data| data.register(instance))?;
        }
        Desktop::with_profile(p, &Context::default())
    }

    #[test]
    fn identically_named_shader_and_resource_are_two_independent_updates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let mut app = app(&root)?;
        let host = app.root()?;
        for loc in [Location::Shaders, Location::Resources] {
            let folder = Store::new(&host, Kind::Server);
            fs::write(
                host.dir(&format!("client/{}", loc.folder()))?
                    .child("extra.zip")?,
                b"pack",
            )?;
            let installed = folder
                .list(loc, &Job::default())?
                .pop()
                .context("Missing test pack")?;
            app.content.location = loc;
            app.content.data = Listing::server(&host, loc, &Job::default())?;
            app.content.updates = Some(vec![(installed, Release::default())]);
            app.remember_updates()?;
        }
        assert_eq!(app.server.pending.count(), 2);
        app.server.pending.forget(Location::Shaders);
        assert_eq!(app.server.pending.count(), 1);
        Ok(())
    }

    #[test]
    fn client_pack_badges_survive_navigation_but_revalidate_changed_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let game = base.dir("game")?;
        let mut app = app(&base)?;
        app.register(Instance::new(Kind::Client, "Client", game.path())?)?;
        let loc = Location::Shaders;
        let path = game.dir(loc.folder())?.child("sample.zip")?;
        fs::write(&path, b"first")?;
        app.content.location = loc;
        app.content.data = Listing::local(&game, Kind::Client, loc, &Job::default())?;
        let sample = app
            .content
            .data
            .items
            .first()
            .context("Missing test shader")?
            .clone();
        app.content.updates = Some(vec![(sample, Release::default())]);
        app.remember_updates()?;
        app.content = Default::default();
        assert_eq!(app.client_update_count(), 1);
        app.content.location = loc;
        app.content.data = Listing::local(&game, Kind::Client, loc, &Job::default())?;
        app.adopt_updates()?;
        assert_eq!(app.content.updates.as_deref().map(<[_]>::len), Some(1));
        fs::write(path, b"new shader")?;
        app.content.data = Listing::local(&game, Kind::Client, loc, &Job::default())?;
        app.adopt_updates()?;
        assert_eq!(app.client_update_count(), 0);
        Ok(())
    }

    #[test]
    fn checking_badge_follows_catalog_ranges_and_never_counts_local_reads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let mut app = app(&root)?;
        let job = Job::default();
        let (_tx, rx) = mpsc::channel();
        app.server.pending.scan = Some((
            LOCATIONS.to_vec(),
            Scan {
                job: job.clone(),
                result: rx,
            },
        ));
        let value = |app: &Desktop| app.content_progress().unwrap().catalog_percent();
        job.report("Reading files", 6, 10);
        assert_eq!(value(&app), None);
        let mods = job.catalog_range(0, 10);
        mods.catalog_step("Reading".into(), 0, 7);
        assert_eq!(value(&app), Some(0));
        mods.catalog_step("Done".into(), 7, 7);
        assert_eq!(value(&app), Some(70));
        let packs = job.catalog_range(7, 10);
        packs.catalog_step("Checking packs".into(), 2, 3);
        assert_eq!(value(&app), Some(90));
        packs.catalog_step("Done".into(), 3, 3);
        assert_eq!(value(&app), Some(100));
        app.save_auto_updates(false)?;
        assert!(app.content_progress().is_none());
        assert!(packs.check().is_err());
        Ok(())
    }

    #[test]
    fn dashboard_checks_all_three_kinds_once_and_respects_cancel_and_switch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let mut app = app(&root)?;
        assert!(app.page == Page::Dashboard);
        app.poll_server_updates();
        let active = app.server.pending.scan.as_ref().unwrap().1.job.clone();
        app.save_auto_updates(false)?;
        assert!(active.check().is_err());
        app.poll_server_updates();
        assert!(app.server.pending.scan.is_none());
        app.save_auto_updates(true)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.poll_server_updates();
            if app.server.pending.reports.len() == 3 {
                break;
            }
            assert!(Instant::now() < deadline, "Dashboard checks did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.server.pending.scan.is_none());
        let pending = &mut app.server.pending;
        let earlier = Instant::now() - INTERVAL;
        pending.checked.insert(Location::Mods, earlier);
        assert_eq!(pending.next(None, true), None);
        assert_eq!(pending.next(None, false), Some(Location::Mods));
        app.poll_server_updates();
        let active = app.server.pending.scan.as_ref().unwrap().1.job.clone();
        let other = app
            .profile
            .data
            .instances
            .iter()
            .find(|i| i.id != app.id())
            .unwrap()
            .id
            .clone();
        app.profile.edit(|d| d.select(&other))?;
        app.reload();
        assert!(active.check().is_err());
        assert!(app.server.pending.reports.is_empty());
        assert!(app.server.pending.scan.is_none());
        Ok(())
    }

    #[test]
    fn dashboard_returns_reuse_recent_results_until_content_or_target_changes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut app = app(&base)?;
        let first = app.id();
        let other = app
            .profile
            .data
            .instances
            .iter()
            .find(|i| i.id != first)
            .unwrap()
            .id
            .clone();
        let now = Instant::now();
        for loc in LOCATIONS {
            let input = Listing::server(&app.root()?, loc, &Job::default())?.input()?;
            app.server.pending.put(
                loc,
                Report {
                    input,
                    offers: Vec::new(),
                    unavailable: BTreeSet::new(),
                },
            );
            app.server.pending.checked.insert(loc, now);
        }
        for _ in 0..8 {
            app.go(Page::Settings);
            app.go(Page::Dashboard);
            app.poll_server_updates();
            ensure!(app.server.pending.scan.is_none());
            ensure!(app.server.pending.checked.get(&Location::Mods) == Some(&now));
        }
        let root = app.root()?;
        let mut config = Server::load(&root)?;
        config.port = 25578;
        config.save(&root)?;
        app.go(Page::Dashboard);
        ensure!(
            app.server.pending.checked.get(&Location::Mods) == Some(&now),
            "A port change discarded the catalog"
        );
        app.select(&first)?;
        ensure!(
            app.server.pending.checked.get(&Location::Mods) == Some(&now),
            "Reselecting the same server restarted the check"
        );
        app.select(&other)?;
        ensure!(app.server.pending.checked.is_empty());
        app.select(&first)?;
        app.poll_server_updates();
        ensure!(
            app.server.pending.scan.is_none()
                && app.server.pending.checked.get(&Location::Mods) == Some(&now)
        );
        fs::write(root.dir("mods")?.child("added.jar")?, b"custom")?;
        app.content.location = Location::Mods;
        app.content.data = Listing::server(&root, Location::Mods, &Job::default())?;
        app.adopt_updates()?;
        ensure!(!app.server.pending.checked.contains_key(&Location::Mods));
        ensure!(app.server.pending.checked.get(&Location::Shaders) == Some(&now));
        let mut config = Server::load(&root)?;
        config.version = Some("1.21.2".into());
        config.save(&root)?;
        app.go(Page::Dashboard);
        ensure!(app.server.pending.checked.is_empty());
        Ok(())
    }

    #[test]
    fn redraw_reuses_the_grouping_until_the_listing_is_replaced() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let mut app = app(&root)?;
        let host = app.root()?;
        let server = host.dir("mods")?.child("Alpine.jar")?;
        let client = host.dir("client/mods")?.child("Alpine.jar")?;
        fs::write(&server, b"same")?;
        fs::write(&client, b"same")?;
        let job = Job::default();
        app.content.data = Listing::server(&host, Location::Mods, &job)?;
        let first = app.content.rows();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].category, 2);
        let again = app.content.rows();
        assert_eq!(
            again.as_ptr(),
            first.as_ptr(),
            "regrouped an unchanged listing"
        );
        let original = first[0].key.clone();
        fs::write(&server, b"edit")?;
        app.content.data = Listing::server(&host, Location::Mods, &job)?;
        let changed = app.content.rows();
        assert_eq!(changed.len(), 2);
        assert!(changed.iter().any(|r| r.key == original && r.category == 1));
        assert!(changed.iter().any(|r| r.key != original && r.category == 0));
        Ok(())
    }

    #[test]
    fn ignoring_and_restoring_an_update_wait_for_the_worker_before_changing_badges() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let mut app = app(&root)?;
        let host = app.root()?;
        mods::fixtures::seed(&host, "demo.jar", "demo")?;
        app.page = Page::Mods;
        app.content.location = Location::Mods;
        app.content.mode = Mode::Updates;
        app.content.checked = true;
        app.content.data = Listing::server(&host, Location::Mods, &Job::default())?;
        app.fixture_server_updates()?;
        assert_eq!(app.server.pending.count(), 1);
        let finish = |app: &mut Desktop| {
            assert!(app.busy(), "the event handler ran filesystem work inline");
            let start = Instant::now();
            while app.busy() {
                assert!(start.elapsed() < Duration::from_secs(8));
                app.dispatch();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        app.handle_row(RowAction::Ignore(
            "demo.jar".into(),
            "next".into(),
            "2.0".into(),
        ))?;
        assert_eq!(app.server.pending.count(), 1);
        finish(&mut app);
        assert_eq!(app.server.pending.count(), 0);
        assert_eq!(app.content.data.ignored, mods::ignored(&host)?);
        assert!(app.content.data.ignored.contains_key("demo.jar"));
        app.handle_row(RowAction::Unignore("demo.jar".into()))?;
        assert!(app.content.data.ignored.contains_key("demo.jar"));
        finish(&mut app);
        assert!(app.content.updates.is_none());
        assert!(app.content.data.ignored.is_empty());
        assert!(mods::ignored(&host)?.is_empty());
        Ok(())
    }

    #[test]
    fn single_update_in_a_library_of_400_preserves_the_other_399_and_the_scan_deadline()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let mut app = app(&root)?;
        let host = app.root()?;
        mods::fixtures::seed(&host, "sample.jar", "sample")?;
        app.page = Page::Mods;
        app.content.location = Location::Mods;
        app.content.mode = Mode::Updates;
        app.content.checked = true;
        app.content.data = Listing::server(&host, Location::Mods, &Job::default())?;
        let sample = app.content.data.items.pop().unwrap();
        app.content.data.items = (0..400)
            .map(|n| Item {
                file: format!("sample-{n}.jar"),
                project_id: format!("example-{n}"),
                ..sample.clone()
            })
            .collect();
        app.fixture_server_updates()?;
        let then = Instant::now() - Duration::from_secs(450);
        app.server.pending.checked.insert(Location::Mods, then);
        let old = app.content.data.items[341].clone();
        let new = Item {
            version_id: "new".into(),
            file: "updated.jar".into(),
            ..old.clone()
        };
        let start = Instant::now();
        assert!(app.apply_server_updates(vec![mods::FileChange {
            previous: Some(old),
            installed: new
        }])?);
        eprintln!("Apply one of 400 offers in memory: {:?}", start.elapsed());
        app.assert_remaining_server_updates(399);
        assert_eq!(app.server.pending.checked[&Location::Mods], then);
        assert_eq!(app.content.rows().len(), 400);
        app.content.updates = None;
        app.adopt_updates()?;
        app.assert_remaining_server_updates(399);
        assert!(
            app.content
                .updates
                .unwrap()
                .iter()
                .all(|(item, _)| item.project_id != "example-341")
        );
        Ok(())
    }

    #[test]
    fn stale_update_rows_cannot_cross_a_change_in_file_version_or_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let mut app = app(&root)?;
        let host = app.root()?;
        let server = host.dir("mods")?.child("one.jar")?;
        let client = host.dir("client/mods")?.child("one.jar")?;
        fs::write(&server, b"before")?;
        let job = Job::default();
        let read = || Listing::server(&host, Location::Mods, &job);
        app.content.data = read()?;
        let item = app.content.data.items[0].clone();
        app.content.updates = Some(vec![(item, Release::default())]);
        app.content.unavailable.insert("unavailable".into());
        app.remember_updates()?;
        assert_eq!(app.server.pending.count(), 1);
        app.content.updates = None;
        app.content.unavailable.clear();
        app.adopt_updates()?;
        assert!(app.content.unavailable.contains("unavailable"));
        assert_eq!(app.content.updates.as_ref().unwrap().len(), 1);
        fs::copy(&server, &client)?;
        app.content.data = read()?;
        app.adopt_updates()?;
        assert_eq!(app.server.pending.count(), 0);
        assert!(app.content.unavailable.is_empty());
        assert!(app.content.updates.is_none());
        app.content.updates = Some(vec![(
            app.content.data.items[0].clone(),
            Release::default(),
        )]);
        app.remember_updates()?;
        fs::write(&client, b"after")?;
        app.content.data = read()?;
        app.adopt_updates()?;
        assert!(app.content.updates.is_none());
        assert_eq!(app.server.pending.count(), 0);
        Ok(())
    }
}
