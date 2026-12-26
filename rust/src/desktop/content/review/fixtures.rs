//! Deterministic UI examples. Only the opt-in live view contacts Modrinth.
use super::*;

fn project(id: &str, title: &str, client: &str, server: &str) -> (String, Project) {
    (
        id.into(),
        Project::from_hit(&catalog::Hit {
            project_id: id.into(),
            title: title.into(),
            client_side: client.into(),
            server_side: server.into(),
            ..Default::default()
        }),
    )
}

impl Guide {
    pub(in crate::desktop::content) fn sample(plan: &Proposal, request: &Request) -> Self {
        let projects = [
            project("blue1234", "Blue Skies", "required", "unsupported"),
            project("library1", "Cloud Library", "optional", "optional"),
        ]
        .into();
        Self::build(plan, request, Kind::Server, projects)
    }
}

impl Content {
    pub(in crate::desktop) fn fixture_dependency_target(&mut self, name: &str) {
        let review = self.proposal.as_mut().unwrap();
        let plan = &mut review.plan;
        let mut projects = review.guide.projects.clone();
        match name {
            "mods-dependencies-both" => {
                projects.extend([project("blue1234", "Blue Skies", "required", "required")]);
                plan.groups.push(mods::Group {
                    location: Location::Mods,
                    ..plan.groups[0].clone()
                });
            }
            "mods-dependencies-mismatch" => {
                projects.extend([
                    project("blue1234", "Blue Skies", "optional", "optional"),
                    project("library1", "Cloud Library", "unsupported", "required"),
                ]);
            }
            "mods-dependencies-missing" => {
                projects.remove("library1");
            }
            "mods-dependencies-disabled" => {
                let mut main = self.data.items[0].clone();
                main.location = Location::Shared;
                main.enabled = true;
                plan.groups[0].replace = Some(main.clone());
                review.selected = Some(main.clone());
                main.enabled = false;
                main.name = "Cloud Library".into();
                main.project_id = "library1".into();
                main.file = "Library.jar".into();
                main.version = "1.0".into();
                plan.dependency_replacements.push(main);
                plan.optional[0].file_name = None;
                projects.extend([project(
                    "cloud123",
                    "Cloud Textures",
                    "optional",
                    "unsupported",
                )]);
            }
            _ => unreachable!(),
        }
        review.request.target = plan.groups.iter().map(|g| g.location).rev().collect();
        review.guide = Guide::build(plan, &review.request, Kind::Server, projects);
    }
}

impl Desktop {
    pub(in crate::desktop) fn fixture_linked_review(&mut self, name: &str) -> Result<()> {
        let root = self.root()?;
        let linked = name.starts_with("mods-linked");
        let offers = if linked {
            mods::fixtures::seed_linked_updates(&root, &self.hub.web)?
                .into_iter()
                .map(|(_, r)| r)
                .collect()
        } else {
            vec![mods::fixtures::seed_two_sided_review(
                &root,
                &self.hub.web,
                name == "mods-copy-live",
            )?]
        };
        let store = Store::new(&root, Kind::Server);
        let job = Job::default();
        self.content.data.rt = Some(Runtime::new("26.1.2", "fabric", "0.19.3")?);
        let mut items = store.list(Location::Shared, &job)?;
        items.extend(store.list(Location::Mods, &job)?);
        items.retain(|item| !item.project_id.is_empty());
        items.sort_by_cached_key(|item| item.name.to_lowercase());
        self.content.data.items = items;
        self.content.data.index.take();
        self.fixture_host_releases(offers)?;
        self.content.filter.clear();
        if name == "mods-linked-library-live" {
            return Ok(());
        }
        let (old, file) = self.content.updates.as_ref().unwrap()[0].clone();
        self.review_update(old, file)?;
        let start = Instant::now();
        while self.busy() && start.elapsed() < Duration::from_secs(60) {
            self.dispatch();
            std::thread::sleep(Duration::from_millis(5));
        }
        ensure!(
            self.content
                .proposal
                .as_ref()
                .is_some_and(|review| review.plan.conflicts.is_empty()),
            "No usable review"
        );
        self.content.extra_open = name == "mods-extras-live";
        Ok(())
    }

    pub(in crate::desktop) fn fixture_live_pinned_update(&mut self, open: bool) -> Result<()> {
        let root = self.root()?;
        let request = mods::fixtures::seed_pinned_pair(&root, &self.hub.web)?;
        self.content.data.rt = Some(Runtime::new("26.1.2", "fabric", "0.19.3")?);
        self.content.data.items =
            Store::new(&root, Kind::Server).list(Location::Shared, &Job::default())?;
        self.content
            .data
            .items
            .retain(|item| !item.project_id.is_empty());
        self.content.data.index.take();
        self.fixture_host_releases(vec![request.release.clone()])?;
        self.content.filter.clear();
        if !open {
            return Ok(());
        }
        let old = self
            .content
            .data
            .items
            .iter()
            .find(|m| m.project_id == request.release.project)
            .context("Missing test mod")?
            .clone();
        self.propose_for(request, Some(old))?;
        let start = Instant::now();
        while self.busy() && start.elapsed() < Duration::from_secs(60) {
            self.dispatch();
            std::thread::sleep(Duration::from_millis(5));
        }
        ensure!(
            self.content
                .proposal
                .as_ref()
                .is_some_and(|p| p.plan.conflicts.is_empty() && p.guide.required == 1),
            "Missing pinned update"
        );
        Ok(())
    }

    pub(in crate::desktop) fn fixture_live_dependencies(&mut self, split: bool) -> Result<()> {
        let runtime = Runtime::new("26.4.1", "fabric", "0.20.1")?;
        let picker = &mut self.content.picker;
        picker.filter = catalog::Filter {
            search: "Mod Menu".into(),
            mc: runtime.minecraft_version.clone(),
            loader: runtime.loader_family.clone(),
            ..Default::default()
        };
        picker.result = Some(catalog::search(&self.hub.web, &picker.filter)?);
        self.content.data.rt = Some(runtime);
        self.content.destination = 1;
        let release = catalog::by_id(&self.hub.web, "YGfRZrvk", "mod")?;
        self.release_selected(release)?;
        let wait = |app: &mut Self| {
            let start = Instant::now();
            while app.busy() && start.elapsed() < Duration::from_secs(60) {
                app.dispatch();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(self);
        ensure!(
            self.content
                .proposal
                .as_ref()
                .is_some_and(|p| p.guide.required == 2),
            "Missing live review"
        );
        if split {
            let version = self
                .content
                .proposal
                .as_ref()
                .and_then(|p| p.guide.rows.iter().find(|row| row.project == "P7dR8mSH"))
                .context("Fabric API is missing")?
                .version
                .clone();
            self.change_dependency(version, true)?;
            wait(self);
            ensure!(
                self.content
                    .proposal
                    .as_ref()
                    .and_then(|p| p.copies.group.as_ref())
                    .is_some_and(|g| g.location == Location::Mods
                        && g.files.len() == 1
                        && g.files[0].project == "P7dR8mSH"),
                "Missing server copy of Fabric API"
            );
        }
        Ok(())
    }
}
