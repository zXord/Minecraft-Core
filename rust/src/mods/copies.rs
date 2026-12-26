//! Place selected libraries on the other side of a host. The original plan
//! stays intact, so a required copy can never move away from its parent.
use super::*;
use std::{collections::BTreeSet, sync::Arc};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    project: String,
    version: String,
    file: String,
    sha256: String,
    enabled: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Inventory(Arc<BTreeSet<Entry>>);

impl Inventory {
    pub(crate) fn for_other_side(items: &[Item], request: &Request) -> Self {
        match other_side(request) {
            Some(location) => Self::at(items, location),
            None => Self::default(),
        }
    }

    fn at(items: &[Item], location: Location) -> Self {
        Self(Arc::new(
            items
                .iter()
                .filter(|item| item.location == location)
                .map(|item| Entry {
                    project: item.project_id.clone(),
                    version: item.version_id.clone(),
                    file: item.file.clone(),
                    sha256: item.sha256.clone(),
                    enabled: item.enabled,
                })
                .collect(),
        ))
    }
}

fn other_side(request: &Request) -> Option<Location> {
    match request.target.as_slice() {
        [Location::Mods] => Some(Location::Shared),
        [Location::Shared] => Some(Location::Mods),
        _ => None,
    }
}

#[derive(Clone, Default)]
pub(crate) struct Copies {
    pub choices: BTreeSet<String>,
    pub group: Option<Group>,
    inventory: Inventory,
}

impl Copies {
    /// The caller supplies the host's existing list. Changing a selection
    /// doesn't rescan the folder or re-resolve the original mod.
    pub(crate) fn resolve(
        web: &Web,
        request: &Request,
        plan: &Proposal,
        choices: BTreeSet<String>,
        inventory: Inventory,
        job: &Job,
    ) -> Result<Self> {
        job.check()?;
        if choices.is_empty() {
            return Ok(Self::default());
        }
        let location =
            other_side(request).context("Choose a single location for the main mod first.")?;
        let [base] = plan.groups.as_slice() else {
            anyhow::bail!("Choose one mod at a time.")
        };
        ensure!(
            request.release.kind == "mod"
                && base.location == request.target[0]
                && base.files.first().is_some_and(
                    |f| f.id == request.release.id && f.project == request.release.project
                ),
            "The mod selection changed. Review the files again."
        );
        let libraries = &base.files[1..];
        let roots = libraries
            .iter()
            .filter(|file| choices.contains(&file.id))
            .collect::<Vec<_>>();
        ensure!(
            roots.len() == choices.len()
                && roots
                    .iter()
                    .all(|f| f.kind == "mod" && f.project != request.release.project),
            "The selected dependency changed."
        );
        let installed = inventory
            .0
            .iter()
            .filter(|item| item.enabled && !item.project.is_empty())
            .map(|item| (item.project.clone(), item.version.clone()))
            .collect::<Vec<_>>();
        let deps = catalog::dependencies_for(
            web,
            &roots,
            &base.files,
            catalog::Installed::Fixed(&installed),
            &request.mc,
            &request.loader,
            job,
        )?;
        ensure!(
            deps.conflicts.is_empty(),
            "A dependency conflicts with the other location. Check the installed versions."
        );
        let mut files = roots.into_iter().cloned().collect::<Vec<_>>();
        files.extend(deps.required);
        let mut names = BTreeSet::new();
        let side = if location == Location::Shared {
            "client"
        } else {
            "server"
        };
        for file in &files {
            ensure!(
                file.project != request.release.project,
                "This library would also install the main mod on the {side}."
            );
            ensure!(
                !inventory.0.iter().any(|item| item.project == file.project
                    || item.file.eq_ignore_ascii_case(&file.file)),
                "{} is already on the {side}. Check that copy first.",
                file.file
            );
            ensure!(
                names.insert(file.file.to_ascii_lowercase())
                    && !base
                        .files
                        .iter()
                        .any(|old| old.file.eq_ignore_ascii_case(&file.file) && old.id != file.id),
                "Conflicting files named {}",
                file.file
            );
        }
        Ok(Self {
            choices,
            group: Some(Group {
                location,
                files,
                replace: None,
            }),
            inventory,
        })
    }

    /// Confirm once just before staging. A stale preview must never replace a
    /// different version, bypass a disabled copy, or rely on a deleted file.
    pub(crate) fn confirm(self, store: &Store<'_>, plan: &mut Proposal, job: &Job) -> Result<()> {
        if let Some(extra) = self.group {
            ensure!(
                store.kind == Kind::Server,
                "Only a host can share a mod with the other side."
            );
            ensure!(
                Inventory::at(&store.list(extra.location, job)?, extra.location) == self.inventory,
                "The mods in the other location changed. Refresh and try again."
            );
            plan.groups.push(extra);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
