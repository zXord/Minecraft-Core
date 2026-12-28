//! A library update must work on every side where the row would be applied.
//! Use the histories already fetched for the scan, including for edges that
//! name only a version. The reviewed parent can still bring its exact build.
use super::*;
use std::collections::{HashMap, HashSet};
mod linked;

#[derive(Default)]
pub(super) struct Pins {
    choices: linked::Choices,
    required: HashMap<Location, Vec<catalog::Dependency>>,
    versions: HashMap<String, HashSet<String>>,
}

impl Pins {
    pub(super) fn history(&mut self, project: &str, releases: &[Release]) {
        self.versions
            .entry(project.to_owned())
            .or_insert_with(|| releases.iter().map(|r| r.id.clone()).collect());
    }

    pub(super) fn observe(
        &mut self,
        item: &Item,
        history: &[Release],
        current: Option<&Release>,
        updating: bool,
        ignored: &BTreeMap<String, Value>,
    ) {
        if let Some(release) = current {
            self.record(item, release);
        }
        self.choices
            .watch(item, history, current, updating, ignored);
    }

    pub(super) fn finish(
        &mut self,
        items: &[Item],
        offers: &mut [Option<Release>],
        job: &Job,
    ) -> Result<()> {
        let choices = std::mem::take(&mut self.choices).select(&self.versions, job)?;
        for (item, offer) in items.iter().zip(offers) {
            if offer.is_some()
                && !choices.is_empty()
                && let Some(choice) = choices.get(&rows::key(item))
            {
                offer.clone_from(choice);
            }
            if let Some(file) = offer {
                self.record(item, file);
            }
        }
        Ok(())
    }

    fn record(&mut self, item: &Item, release: &Release) {
        if item.enabled && item.location.kind() == "mod" {
            self.required.entry(item.location).or_default().extend(
                release
                    .dependencies
                    .iter()
                    .filter(|dep| dep.dependency_type == "required" && dep.pin().is_some())
                    .cloned(),
            );
        }
    }

    pub(super) fn allows(&self, side: Location, candidate: &Release) -> bool {
        if candidate.kind != "mod" {
            return true;
        }
        self.required.get(&side).into_iter().flatten().all(|dep| {
            let Some(id) = dep.pin() else { return true };
            if id == candidate.id {
                return true;
            }
            if let Some(project) = dep.project_id.as_deref().filter(|p| !p.is_empty()) {
                return project != candidate.project;
            }
            !self
                .versions
                .get(&candidate.project)
                .is_some_and(|history| history.contains(id))
        })
    }
}

/// Keep exact declarations for installed versions. Drop unrelated releases
/// as soon as their project has been scanned.
pub(super) fn versions(
    web: &Web,
    items: &[Item],
    project: &str,
    kind: &str,
    mc: &str,
    loader: &str,
) -> Result<Vec<Release>> {
    let history = catalog::versions(web, project, kind, mc, loader)?;
    if kind == "mod" {
        for item in items
            .iter()
            .filter(|m| m.enabled && m.project_id == project)
        {
            if let Some(version) = history
                .iter()
                .find(|v| v.id == item.version_id && v.project == project)
            {
                web.requirements.remember(version);
            }
        }
    }
    Ok(history)
}

struct Change<'a> {
    to: &'a Release,
    from: Option<&'a Item>,
}

impl Change<'_> {
    fn name(&self) -> &str {
        self.from
            .map_or_else(|| catalog::release_label(self.to), |item| &item.name)
    }

    fn conflict(&self, parent: &str, rule: &catalog::Dependency) -> Option<String> {
        let pin = rule.pin();
        let applies = match rule.project_id.as_deref().filter(|p| !p.is_empty()) {
            Some(project) => project == self.to.project,
            None => pin.is_some_and(|id| {
                id == self.to.id || self.from.is_some_and(|old| old.version_id == id)
            }),
        };
        if !applies {
            return None;
        }
        match rule.dependency_type.as_str() {
            "required" if pin.is_some_and(|id| id != self.to.id) => Some(format!(
                "{parent} needs a different version of {}. Keep the current files until both mods support the same version.",
                self.name()
            )),
            "incompatible" if pin.is_none_or(|id| id == self.to.id) => Some(format!(
                "{parent} is incompatible with {} {}.",
                self.name(),
                self.to.number
            )),
            _ => None,
        }
    }
}

// A direct review can precede the first scan. Only look up older dependents
// that actually name a changed library in their JAR. Advisory metadata can
// block a known conflict but must never authorize a download.
fn remember_dependents(
    web: &Web,
    active: &[&Item],
    changes: &[Change<'_>],
    job: &Job,
) -> Result<()> {
    let libraries = changes
        .iter()
        .filter_map(|change| change.from)
        .flat_map(|m| m.info.ids())
        .collect::<HashSet<_>>();
    let unknown = active
        .iter()
        .filter(|m| {
            m.info.required.iter().any(|id| libraries.contains(id))
                && web
                    .requirements
                    .known(&m.project_id, &m.version_id)
                    .is_none()
                && crate::net::segment(&m.version_id).is_ok()
        })
        .map(|m| m.version_id.as_str())
        .collect::<Vec<_>>();
    for chunk in unknown.chunks(32) {
        job.check()?;
        if let Ok(versions) = catalog::pack_versions(web, chunk, job) {
            for version in versions {
                if chunk.contains(&version.id.as_str()) {
                    web.requirements.remember(&version);
                }
            }
        }
        job.check()?;
    }
    Ok(())
}

impl Proposal {
    /// A mod already on disk, or an earlier group in a bulk update, can still
    /// need a file that was present when an individual group was resolved.
    pub(super) fn check_constraints(
        &mut self,
        web: &Web,
        installed: &HashMap<Location, Vec<Item>>,
        job: &Job,
    ) -> Result<()> {
        if !self.conflicts.is_empty() {
            return Ok(());
        }
        for (side, items) in installed {
            job.check()?;
            if side.kind() != "mod" {
                continue;
            }
            let changes = self
                .groups
                .iter()
                .filter(|g| g.location == *side)
                .flat_map(|g| &g.files)
                .map(|to| Change {
                    to,
                    from: items.iter().find(|m| m.project_id == to.project),
                })
                .collect::<Vec<_>>();
            let active = items
                .iter()
                .filter(|m| {
                    m.enabled
                        && !m.version_id.is_empty()
                        && !m.project_id.is_empty()
                        && !changes.iter().any(|c| c.to.project == m.project_id)
                })
                .collect::<Vec<_>>();
            job.measure_max("longestDependentCheckMs", || {
                remember_dependents(web, &active, &changes, job)
            })?;
            let mut validate = |parent: &str, rules: &[catalog::Dependency]| {
                for rule in rules {
                    for change in &changes {
                        if let Some(message) = change.conflict(parent, rule)
                            && !self.conflicts.contains(&message)
                        {
                            self.conflicts.push(message);
                        }
                    }
                }
            };
            for change in &changes {
                validate(change.name(), &change.to.dependencies);
            }
            for item in active {
                if let Some(rules) = web.requirements.known(&item.project_id, &item.version_id) {
                    validate(&item.name, &rules);
                }
            }
        }
        Ok(())
    }
}
