use super::*;
use guide::{Projects, Side};

pub(in crate::desktop::content) struct Placement {
    projects: Projects,
    choices: BTreeSet<String>,
    inventory: mods::Inventory,
}

const CHECK_LOCATIONS: &str = "Checking mod locations";

impl Content {
    /// Keep a failed edit visible inside the open dialog. The previous
    /// proposal remains untouched until a replacement has been resolved.
    pub(in crate::desktop) fn review_error(&mut self, label: &str, message: &str) -> bool {
        if matches!(label, CHECK_LOCATIONS | "Checking dependencies")
            && let Some(review) = &mut self.proposal
        {
            review.guide.problem = Some(format!("No change. {message}"));
            self.allow_incompatible = false;
            return true;
        }
        false
    }

    /// Only keep explicit choices while reviewing the same main release on
    /// the same side. Switching the parent to Unassigned clears all copies.
    pub(in crate::desktop::content) fn placement(&self, request: &Request) -> Placement {
        let choices = self
            .proposal
            .as_ref()
            .filter(|old| {
                old.request.release.id == request.release.id
                    && old.request.release.project == request.release.project
                    && old.request.target == request.target
            })
            .map(|old| old.copies.choices.clone())
            .unwrap_or_default();
        Placement {
            projects: self.review_projects(&request.release.project),
            inventory: if choices.is_empty() {
                Default::default()
            } else {
                mods::Inventory::for_other_side(&self.data.items, request)
            },
            choices,
        }
    }

    pub(in crate::desktop::content) fn show_review(&mut self, mut review: InstallReview) {
        for row in &mut review.guide.rows {
            let (other, side) = match row.choice {
                Some(Side::Client) => (Location::Mods, "server"),
                Some(Side::Server) => (Location::Shared, "client"),
                _ => continue,
            };
            if let Some(item) = self.data.items.iter().find(|m| {
                m.location == other
                    && (m.project_id == row.project || m.file.eq_ignore_ascii_case(&row.file))
            }) {
                row.choice = None;
                row.detail = if !item.enabled {
                    format!("Disabled copy on the {side}")
                } else if item.project_id == row.project && item.version_id == row.version {
                    format!("Already on the {side}  ·  {}", item.version)
                } else {
                    format!("Different copy on the {side}")
                };
            }
        }
        self.allow_incompatible = false;
        self.proposal = Some(review);
    }
}

impl Placement {
    pub(in crate::desktop::content) fn review(
        self,
        request: Request,
        plan: Proposal,
        kind: Kind,
        selected: Option<Item>,
        hub: &Hub,
        job: &Job,
    ) -> Result<InstallReview> {
        let mut choices = self.choices;
        // Deselecting an optional library also removes its extra copy.
        choices.retain(|id| {
            plan.groups
                .iter()
                .any(|g| g.files.iter().skip(1).any(|f| &f.id == id))
        });
        if !choices.is_empty() {
            ensure!(
                kind == Kind::Server
                    && selected.is_none()
                    && plan
                        .groups
                        .iter()
                        .flat_map(|g| &g.files)
                        .filter(|f| choices.contains(&f.id))
                        .all(|f| self.projects.get(&f.project).and_then(Project::support)
                            == Some(Side::Both)),
                "That dependency cannot be installed on both sides."
            );
        }
        let copies =
            mods::Copies::resolve(&hub.web, &request, &plan, choices, self.inventory, job)?;
        let guide = Guide::load(&copies, &plan, &request, kind, self.projects, &hub.web, job)?;
        if let Some(group) = &copies.group {
            for file in &group.files {
                if let Some(row) = guide
                    .rows
                    .iter()
                    .find(|r| r.version == file.id && r.mismatch())
                {
                    anyhow::bail!("{} cannot run in the other location.", row.title);
                }
            }
        }
        Ok(InstallReview {
            request,
            plan,
            guide,
            copies,
            selected,
        })
    }
}

impl Desktop {
    pub(super) fn change_dependency(&mut self, version: String, both: bool) -> Result<()> {
        let kind = self.selected()?.kind;
        let review = self
            .content
            .proposal
            .as_ref()
            .context("Missing release review")?;
        ensure!(
            kind == Kind::Server
                && review.selected.is_none()
                && review
                    .guide
                    .rows
                    .iter()
                    .any(|row| row.version == version && row.choice.is_some()),
            "Choose an available dependency."
        );
        let request = review.request.clone();
        let plan = review.plan.clone();
        let mut placement = self.content.placement(&request);
        if both {
            if placement.choices.is_empty() {
                placement.inventory =
                    mods::Inventory::for_other_side(&self.content.data.items, &request);
            }
            placement.choices.insert(version);
        } else {
            placement.choices.remove(&version);
        }
        self.run(
            CHECK_LOCATIONS,
            move |hub, job| {
                request.trace(&job, "dependency-location");
                placement.review(request, plan, kind, None, &hub, &job)
            },
            |app, review| {
                app.content.show_review(review);
                Ok(())
            },
        );
        Ok(())
    }
}
