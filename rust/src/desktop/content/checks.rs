use super::*;

pub(super) const INTERVAL: Duration = Duration::from_secs(30 * 60);
const AUTO: &str = "autoUpdateChecksEnabled";

pub(super) struct Scan<T = mods::UpdateCheck> {
    pub(super) job: Job,
    pub(super) result: Receiver<Result<T>>,
}
impl<T> Drop for Scan<T> {
    fn drop(&mut self) {
        self.job.cancel();
    }
}

impl Content {
    pub(super) fn current_target(&self) -> (String, String) {
        self.data
            .rt
            .as_ref()
            .map(|rt| {
                (
                    rt.minecraft_version.clone(),
                    if self.location.kind() == "mod" {
                        rt.loader_family.clone()
                    } else {
                        String::new()
                    },
                )
            })
            .unwrap_or_default()
    }
    pub(super) fn has_projects(&self) -> bool {
        self.data
            .items
            .iter()
            .any(|item| !item.managed && !item.project_id.is_empty())
    }
    pub(super) fn project_rows(&self) -> Vec<Item> {
        mods::rows::project_rows(&self.data.items)
    }
    pub(super) fn locations_for(&self, row: &Item) -> Vec<Location> {
        self.data
            .items
            .iter()
            .filter(|item| same_entry(item, row))
            .map(|v| v.location)
            .collect()
    }
}

impl Desktop {
    pub(in crate::desktop) fn content_progress(&self) -> Option<crate::job::Progress> {
        if let Some(task) = self
            .task
            .as_ref()
            .filter(|task| task.label == "Checking for updates")
        {
            return Some(task.job.progress());
        }
        if self.kind() == Some(Kind::Server) {
            return self.server.pending.progress();
        }
        if self.page == Page::Mods
            && let Some(scan) = &self.content.update_scan
        {
            return Some(scan.job.progress());
        }
        self.client_check_progress()
    }
    pub(in crate::desktop) fn client_update_count(&self) -> usize {
        [Location::Mods, Location::Shaders, Location::Resources]
            .into_iter()
            .map(|loc| self.tab_update_count(Some(loc)))
            .sum()
    }
    pub(in crate::desktop) fn tab_update_count(&self, location: Option<Location>) -> usize {
        let Some(loc) = location else {
            if self.kind() != Some(Kind::Server) {
                return 0;
            }
            let Some(watch) = &self.server.pack_watch else {
                return 0;
            };
            return self.inbox.as_ref().map_or(0, |inbox| {
                inbox.unread_matching(&watch.server, Some(&watch.identity))
            });
        };
        if self.kind() == Some(Kind::Server) {
            return self.server.pending.count_for(loc);
        }
        if self.vanilla_profile() && loc != Location::Resources {
            return 0;
        }
        if self.content.location == loc
            && let Some(offers) = &self.content.updates
        {
            return offers.len();
        }
        if loc == Location::Mods && !self.friend.managed {
            return self
                .client_mod_check()
                .map_or(0, |check| check.updates.len());
        }
        self.friend.asset_updates.count_for(loc)
    }
    pub(super) fn short_check_label(&self) -> String {
        self.content_progress()
            .and_then(|p| p.catalog_percent())
            .map_or_else(|| "Checking…".into(), |p| format!("Checking  ·  {p}%"))
    }
    pub(super) fn checking_label(&self) -> String {
        self.content_progress()
            .and_then(|p| p.catalog_percent())
            .map_or_else(
                || "Checking for updates…".into(),
                |p| format!("Checking for updates  ·  {p}%"),
            )
    }
    pub(in crate::desktop) fn auto_updates(&self) -> bool {
        self.instance
            .as_ref()
            .is_none_or(|instance| instance.extra.get(AUTO) != Some(&Value::Bool(false)))
    }
    pub(super) fn save_auto_updates(&mut self, enabled: bool) -> Result<()> {
        let id = self.id();
        self.profile.edit(|p| {
            let item = p
                .instances
                .iter_mut()
                .find(|i| i.id == id)
                .context("Instance no longer registered")?;
            item.extra.insert(AUTO.into(), enabled.into());
            Ok(())
        })?;
        if let Some(item) = &mut self.instance {
            item.extra.insert(AUTO.into(), enabled.into());
        }
        if !enabled {
            self.content.update_scan = None;
        }
        self.content.checked_at = None;
        self.server.pending.reset_timer();
        Ok(())
    }
    /// Client resources and shaders are checked on their own tab.
    /// A new list owns a new receiver, so late results cannot cross instances.
    pub(super) fn update_check_tick(&mut self, ui: &Ui) -> Result<()> {
        if self.worker.is_none()
            || !self.auto_updates()
            || !self.content.checked
            || self.kind() == Some(Kind::Server)
                && self.content.data.managed
                && self.content.location == Location::Mods
        {
            return Ok(());
        }
        if let Some(scan) = &self.content.update_scan {
            match scan.result.try_recv() {
                Ok(Ok(list)) => {
                    self.content.updates = Some(list.offers);
                    self.content.unavailable = list.unavailable;
                    self.remember_updates()?;
                }
                Ok(Err(error)) => self.record(&error.to_string(), crate::diagnostics::Level::Debug),
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
            self.content.update_scan = None;
        }
        if let Some(last) = self.content.checked_at
            && last.elapsed() < INTERVAL
        {
            ui.ctx()
                .request_repaint_after(INTERVAL.saturating_sub(last.elapsed()));
            return Ok(());
        }
        if !self.content.has_projects() || self.busy() {
            return Ok(());
        }
        let list = self.content.data.items.clone();
        let instance = self.selected()?.clone();
        let (mc, loader) = self.content.current_target();
        let runtime = self.content.data.rt.clone();
        let job = Job::default();
        let hub = self.hub.for_job(&job);
        let (tx, rx) = mpsc::channel();
        self.content.update_scan = Some(Scan {
            job: job.clone(),
            result: rx,
        });
        self.content.checked_at = Some(Instant::now());
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let result = instance.root().and_then(|root| {
                mods::updates_for(&root, &hub.web, &list, &mc, &loader, runtime.as_ref(), &job)
            });
            if tx.send(result).is_ok() {
                repaint.request_repaint();
            }
        });
        Ok(())
    }
}

impl Desktop {
    pub(super) fn review_updates(&mut self) -> Result<()> {
        self.review_set(self.content.updates.clone().unwrap_or_default(), false)
    }

    fn review_set(&mut self, updates: Vec<(Item, Release)>, linked: bool) -> Result<()> {
        let instance = self.selected()?.clone();
        let (mc, loader) = self.content.current_target();
        let requests =
            mods::rows::update_requests(&self.content.data.items, &updates, &mc, &loader);
        let Some(first) = requests.first().cloned() else {
            return Ok(());
        };
        if requests.len() == 1 {
            return self.propose_for(first, updates.into_iter().next().map(|(item, _)| item));
        }
        let jars = mods::ReviewJars::from_listing(&self.content.data.items);
        self.content.allow_incompatible = false;
        self.run(
            "Checking dependencies",
            move |hub, job| {
                let root = instance.root()?;
                let store = Store::new(&root, instance.kind).for_review(&jars);
                let combined = store.propose_updates(&hub.web, &requests, &job)?;
                ensure!(
                    !combined.conflicts.is_empty()
                        || updates
                            .iter()
                            .zip(&requests)
                            .all(|((item, _), request)| combined.covers_update(item, request)),
                    "The mod list changed. Check updates again."
                );
                let mut guide = job.measure_max("reviewDetailsMs", || {
                    review::Guide::load(
                        &mods::Copies::default(),
                        &combined,
                        &first,
                        instance.kind,
                        Default::default(),
                        &hub.web,
                        &job,
                    )
                })?;
                if linked && guide.linked.is_none() {
                    guide.linked = Some(
                        "These mods need compatible versions of their shared libraries.".into(),
                    );
                }
                Ok(InstallReview {
                    copies: Default::default(),
                    request: first,
                    plan: combined,
                    guide,
                    selected: None,
                })
            },
            |app, review| {
                app.content.show_review(review);
                Ok(())
            },
        );
        Ok(())
    }
}

impl Desktop {
    /// An installed update always uses the running instance's target. A
    /// different game version entered on the Find tab is a search filter.
    pub(super) fn review_update(&mut self, item: Item, file: Release) -> Result<()> {
        let mut linked = mods::rows::linked_updates(
            &self.hub.web,
            &self.content.data.items,
            self.content.updates.as_deref().unwrap_or_default(),
            (item, file),
        );
        if linked.len() > 1 {
            return self.review_set(linked, true);
        }
        let (item, file) = linked.pop().context("Missing update")?;
        let target = self.content.locations_for(&item);
        ensure!(
            !target.is_empty(),
            "The mod list changed. Check updates again."
        );
        let (mc, loader) = self.content.current_target();
        self.propose_for(
            Request {
                release: file,
                mc,
                loader,
                target,
                optional: vec![],
            },
            Some(item),
        )
    }
    pub(super) fn updates_ui(&mut self, ui: &mut Ui, writable: bool, metadata: bool) -> Result<()> {
        if !self.content.has_projects() {
            let panel = row(ui, 76.);
            surface(ui, panel, 12, PANEL, Stroke::new(1_f32, EDGE));
            let empty = self.content.data.items.is_empty();
            let managed = self.content.data.managed
                && self.content.location == Location::Mods
                && (self.kind() == Some(Kind::Server)
                    || self.content.data.items.iter().all(|i| i.managed));
            let note = if managed {
                "Your modpack manages these updates."
            } else if empty {
                "No installed files to check yet."
            } else if self.content.data.items.iter().all(|item| item.managed) {
                "Your host manages these updates."
            } else {
                "Match your files to Modrinth to check for updates."
            };
            left(
                ui,
                panel.left_center() + vec2(19., 0.),
                note,
                medium(16.),
                DIM,
            );
            if !managed {
                self.content.project_shortcut(ui, panel, !self.busy());
            }
            return Ok(());
        }
        let bar = row(ui, 64.);
        let count = self.content.updates.as_ref().map(Vec::len);
        let scanning = self.content.update_scan.is_some()
            || self.server.pending.checking(self.content.location)
            || self
                .task
                .as_ref()
                .is_some_and(|task| task.label == "Checking for updates");
        let title = if scanning {
            self.checking_label()
        } else {
            match count {
                None => "Modrinth updates".to_owned(),
                Some(0) => "No new updates found".to_owned(),
                Some(1) => "1 update available".to_owned(),
                Some(n) => format!("{n} updates available"),
            }
        };
        left(ui, bar.left_center(), title, bold(20.), WHITE);
        if !scanning
            && ActionStyle::Secondary.button(
                ui,
                at(bar.right() - 187., bar.center().y - 20., 187., 40.),
                Some(Icon::RefreshCw),
                "Check for updates",
                metadata,
                15.,
            )
        {
            self.check_updates()?;
        }
        if count.is_some_and(|n| n > 1)
            && ActionStyle::Primary.button(
                ui,
                at(bar.right() - 343., bar.center().y - 20., 145., 40.),
                Some(Icon::Download),
                "Review all",
                writable && !scanning,
                15.,
            )
        {
            self.review_updates()?;
        }
        let Some(list) = &self.content.updates else {
            return Ok(());
        };
        let mut choose = None;
        let mut ignore = None;
        for (item, file) in list {
            let r = row(ui, 78.);
            surface(ui, r, 11, PANEL, Stroke::new(1_f32, EDGE));
            let mut line = at(r.left() + 18., r.top() + 13., r.width() - 369., 24.);
            if item.location.kind() == "mod" {
                mod_icon(ui, at(line.left(), r.center().y - 18., 36., 36.), item);
                line.min.x += 46.;
            }
            truncate(ui, line, &item.name, medium(16.), WHITE, Align::Min);
            truncate(
                ui,
                line.translate(vec2(0., 22.)),
                &format!("{} → {}", item.version, file.number),
                regular(13.),
                STEEL,
                Align::Min,
            );
            let y = r.center().y - 19.;
            if !file.changelog.is_empty()
                && ActionStyle::Secondary.button(
                    ui,
                    at(r.right() - 340., y, 110., 38.),
                    None,
                    "Changelog",
                    true,
                    14.5,
                )
            {
                let choice = &mut self.content.changelog;
                *choice = (choice.as_deref() != Some(&file.id)).then(|| file.id.clone());
            }
            if ActionStyle::Secondary.button(
                ui,
                at(r.right() - 222., y, 89., 38.),
                None,
                "Ignore",
                metadata,
                14.5,
            ) {
                ignore = Some(RowAction::Ignore(
                    item.file.clone(),
                    file.id.clone(),
                    file.number.clone(),
                ));
            }
            if ActionStyle::Primary.button(
                ui,
                at(r.right() - 125., y, 108., 38.),
                None,
                "Review",
                writable,
                14.5,
            ) {
                choose = Some((item.clone(), file.clone()));
            }
            if self.content.changelog.as_deref() == Some(&file.id) && !file.changelog.is_empty() {
                let h = lines_height(
                    ui,
                    ui.available_width() - 30.,
                    &file.changelog,
                    regular(13.),
                    20.,
                )
                .min(202.);
                let outer = row(ui, h + 20.);
                surface(ui, outer, 4, BACK, Stroke::NONE);
                scroll_box(ui, outer.shrink(10.), ("mod-changelog", &file.id), |ui| {
                    let h =
                        lines_height(ui, ui.available_width(), &file.changelog, regular(13.), 20.);
                    let rect = row(ui, h);
                    paragraph(ui, rect, &file.changelog, regular(13.), INK, 20., false);
                });
            }
            row(ui, 8.);
        }
        if let Some(action) = ignore {
            self.handle_row(action)?;
        }
        if let Some((item, file)) = choose {
            self.review_update(item, file)?;
        }
        Ok(())
    }
}
