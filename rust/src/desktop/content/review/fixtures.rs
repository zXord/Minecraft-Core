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
            _ => unreachable!(),
        }
        review.request.target = plan.groups.iter().map(|g| g.location).rev().collect();
        review.guide = Guide::build(plan, &review.request, Kind::Server, projects);
    }
}

impl Desktop {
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
