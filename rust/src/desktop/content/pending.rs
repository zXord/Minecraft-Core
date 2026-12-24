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
}

#[derive(Default)]
pub(in crate::desktop) struct Pending {
    scan: Option<(Location, Scan<Report>)>,
    checked: HashMap<Location, Instant>,
    reports: HashMap<Location, Report>,
    count: usize,
}

impl Listing {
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
        let mut offers = Vec::new();
        if let Some(rt) = &self.rt
            && !(self.managed && location == Location::Mods)
        {
            let loader = if location == Location::Mods {
                rt.loader_family.as_str()
            } else {
                ""
            };
            let projects = mods::rows::project_rows(&self.items);
            if !projects.is_empty() {
                offers = mods::updates(
                    root,
                    &hub.web,
                    &projects,
                    &rt.minecraft_version,
                    loader,
                    job,
                )?;
            }
        }
        Ok(Report { input, offers })
    }
}

impl Pending {
    pub(in crate::desktop) fn count(&self) -> usize {
        self.count
    }
    fn recount(&mut self) {
        self.count = self
            .reports
            .values()
            .flat_map(|r| &r.offers)
            .map(|(item, _)| item.file.to_lowercase())
            .collect::<BTreeSet<_>>()
            .len();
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
    pub(super) fn checking(&self, location: Location) -> bool {
        self.scan.as_ref().is_some_and(|(loc, _)| *loc == location)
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
        self.recount();
    }
    fn put(&mut self, location: Location, report: Report) {
        self.cancel(location);
        self.checked.insert(location, Instant::now());
        self.reports.insert(location, report);
        self.recount();
    }
    fn next(&self, preferred: Option<Location>, managed: bool) -> Option<Location> {
        preferred.into_iter().chain(LOCATIONS).find(|loc| {
            !(managed && *loc == Location::Mods)
                && self
                    .checked
                    .get(loc)
                    .is_none_or(|at| at.elapsed() >= INTERVAL)
        })
    }
}

impl Desktop {
    pub(super) fn remember_updates(&mut self) -> Result<()> {
        if self.kind() == Some(Kind::Server)
            && let Some(offers) = &self.content.updates
        {
            let input = self.content.data.input()?;
            self.server.pending.put(
                self.content.location,
                Report {
                    input,
                    offers: offers.clone(),
                },
            );
        }
        Ok(())
    }

    /// Check the digest, version, disabled state and all destinations again
    /// before offering an update from a different view of the same server.
    pub(super) fn adopt_updates(&mut self) -> Result<()> {
        let loc = self.content.location;
        if let Some(report) = self.server.pending.reports.get(&loc) {
            if report.input == self.content.data.input()? {
                self.content.updates = Some(report.offers.clone());
            } else {
                self.content.updates = None;
                self.server.pending.forget(loc);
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
        if let Some((location, scan)) = &self.server.pending.scan {
            let location = *location;
            let result = match scan.result.try_recv() {
                Ok(out) => out,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Update check stopped"))
                }
            };
            self.server.pending.scan = None;
            match result {
                Ok(report) => {
                    self.server.pending.put(location, report);
                    if visible == Some(location)
                        && let Err(e) = self.adopt_updates()
                    {
                        self.record(&e.to_string(), crate::diagnostics::Level::Debug);
                    }
                }
                Err(e) => self.record(&e.to_string(), crate::diagnostics::Level::Debug),
            }
        }
        let Some(location) = self.server.pending.next(visible, self.server.managed) else {
            if let Some(time) = self.server.pending.checked.values().min() {
                self.ctx
                    .request_repaint_after(INTERVAL.saturating_sub(time.elapsed()));
            }
            return;
        };
        let Some(instance) = self.instance.clone() else {
            return;
        };
        let job = Job::default();
        let hub = self.hub.for_job(&job);
        let (tx, rx) = mpsc::channel();
        self.server.pending.checked.insert(location, Instant::now());
        self.server.pending.scan = Some((
            location,
            Scan {
                job: job.clone(),
                result: rx,
            },
        ));
        let repaint = self.repaint.clone();
        let current = (visible == Some(location)).then(|| Listing {
            items: self.content.data.items.clone(),
            rt: self.content.data.rt.clone(),
            managed: self.content.data.managed,
            ignored: self.content.data.ignored.clone(),
            ..Default::default()
        });
        std::thread::spawn(move || {
            let result = (|| {
                let root = instance.root()?;
                job.check()?;
                let listing = match current {
                    Some(data) => data,
                    None => Listing::server(&root, location, &job)?,
                };
                listing.scan(location, &root, &hub, &job)
            })();
            if tx.send(result).is_ok() {
                repaint.request_repaint();
            }
        });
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
        app.remember_updates()?;
        assert_eq!(app.server.pending.count(), 1);
        app.content.updates = None;
        app.adopt_updates()?;
        assert_eq!(app.content.updates.as_ref().unwrap().len(), 1);
        fs::copy(&server, &client)?;
        app.content.data = read()?;
        app.adopt_updates()?;
        assert_eq!(app.server.pending.count(), 0);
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
