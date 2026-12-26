//! Summarize the resolved files once, before painting the review. Catalog
//! hints describe supported sides. Only the install plan decides where bytes go.
use super::*;
use crate::net::Web;
use std::{collections::HashMap, sync::Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Client,
    Server,
    Both,
    Unassigned,
}

impl Side {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Client => "Client only",
            Self::Server => "Server only",
            Self::Both => "Both",
            Self::Unassigned => "Unassigned",
        }
    }

    pub(super) fn target(location: Location, kind: Kind) -> Self {
        match location {
            Location::Unassigned => Self::Unassigned,
            Location::Mods if kind == Kind::Server => Self::Server,
            _ => Self::Client,
        }
    }

    pub(super) fn index(self) -> usize {
        match self {
            Self::Server => 0,
            Self::Client => 1,
            Self::Both => 2,
            Self::Unassigned => 3,
        }
    }

    pub(super) fn accepts(self, actual: Self) -> bool {
        actual == Self::Unassigned || self == Self::Both || self == actual
    }
}

#[derive(Clone, Default, serde::Deserialize)]
#[serde(default)]
pub(in crate::desktop::content) struct Project {
    id: String,
    project_type: String,
    title: String,
    client_side: String,
    server_side: String,
}

impl Project {
    pub(in crate::desktop::content) fn from_hit(hit: &catalog::Hit) -> Self {
        Self {
            id: hit.project_id.clone(),
            project_type: "mod".into(),
            title: hit.title.clone(),
            client_side: hit.client_side.clone(),
            server_side: hit.server_side.clone(),
        }
    }

    pub(super) fn support(&self) -> Option<Side> {
        use Side::*;
        match (self.client_side.as_str(), self.server_side.as_str()) {
            ("required" | "optional", "required" | "optional") => Some(Both),
            ("required" | "optional", "unsupported") => Some(Client),
            ("unsupported", "required" | "optional") => Some(Server),
            _ => None,
        }
    }

    fn suggested(&self) -> Option<Side> {
        match (self.client_side.as_str(), self.server_side.as_str()) {
            ("required", "optional") => Some(Side::Client),
            ("optional", "required") => Some(Side::Server),
            ("optional", "optional") => None,
            _ => self.support(),
        }
    }
}

pub(in crate::desktop::content) type Projects = BTreeMap<String, Project>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Requested,
    Required,
    Optional,
}

pub(super) struct FileRow {
    pub project: String,
    pub version: String,
    // Required side plus the option to add the other side.
    pub choice: Option<Side>,
    pub title: String,
    pub detail: String,
    pub file: String,
    pub role: Role,
    pub support: Option<Side>,
    pub target: Side,
    pub changes: Vec<String>,
    pub installed: Option<usize>,
    pub replaces: Vec<String>,
}

impl FileRow {
    pub(super) fn inline_change(&self) -> bool {
        self.choice.is_none() && self.changes.len() == 1
    }
    pub(super) fn mismatch(&self) -> bool {
        self.support.is_some_and(|side| !side.accepts(self.target))
    }
}

#[derive(Default)]
pub(in crate::desktop::content) struct Guide {
    pub(in crate::desktop::content) projects: Projects,
    pub(super) rows: Vec<FileRow>,
    pub(super) required: usize,
    pub(in crate::desktop::content) linked: Option<String>,
    pub(super) missing_copy: Option<String>,
    pub(super) suggestion: Option<Side>,
    pub(super) warning: Option<String>,
    pub(super) problem: Option<String>,
}

impl Guide {
    pub(super) fn optional_side(
        &self,
        dep: &catalog::Dependency,
        target: &[Location],
        kind: Kind,
    ) -> Option<Side> {
        let support = dep
            .project_id
            .as_ref()
            .and_then(|id| self.projects.get(id))
            .and_then(Project::support);
        target
            .iter()
            .map(|&location| Side::target(location, kind))
            .filter(|&side| support.is_none_or(|s| s.accepts(side)))
            .reduce(|a, b| if a == b { a } else { Side::Both })
    }

    pub(super) fn optional_label<'a>(&'a self, dep: &'a catalog::Dependency) -> Option<&'a str> {
        dep.project_id
            .as_ref()
            .and_then(|id| self.projects.get(id))
            .map(|p| p.title.trim())
            .filter(|s| !s.is_empty())
            .or_else(|| dep.file_name.as_deref().filter(|s| !s.trim().is_empty()))
    }

    pub(in crate::desktop::content) fn load(
        copies: &mods::Copies,
        plan: &Proposal,
        request: &Request,
        kind: Kind,
        projects: Projects,
        web: &Web,
        job: &Job,
    ) -> Result<Self> {
        Self::with_metadata(copies, plan, request, kind, projects, job, |ids| {
            catalog::project_batch(web, ids, job)
        })
    }

    fn with_metadata(
        copies: &mods::Copies,
        plan: &Proposal,
        request: &Request,
        kind: Kind,
        mut projects: Projects,
        job: &Job,
        fetch: impl Fn(&[&str]) -> Result<Vec<Project>> + Sync,
    ) -> Result<Self> {
        job.check()?;
        let show_table = plan.groups.iter().any(|g| g.files.len() > 1);
        if !show_table && plan.optional.is_empty() {
            return Ok(Self {
                projects,
                ..Self::default()
            });
        }
        // Most installs never need this. Reuse search hits and the previous
        // review when changing location. Never make one call per dependency.
        let ids = plan
            .groups
            .iter()
            .chain(copies.group.iter())
            .filter(|_| show_table)
            .flat_map(|g| &g.files)
            .map(|r| r.project.as_str())
            .chain(plan.optional.iter().filter_map(|d| d.project_id.as_deref()))
            .filter(|id| !projects.contains_key(*id) && crate::net::segment(id).is_ok())
            .collect::<BTreeSet<_>>();
        // Apply the same request budget as modpack advice. Even the largest
        // individual dependency graph fits. Extra bulk updates keep filenames.
        let ids: Vec<_> = ids
            .into_iter()
            .take(8 * catalog::PROJECT_BATCH_SIZE)
            .collect();
        let batches: Vec<_> = ids.chunks(catalog::PROJECT_BATCH_SIZE).collect();
        let cached = Mutex::new(&mut projects);
        crate::job::files::parallel(0..batches.len(), job, |i| {
            let batch = batches[i];
            if let Ok(found) = fetch(batch) {
                let mut cache = cached.lock().unwrap_or_else(|e| e.into_inner());
                for p in found {
                    if p.project_type == "mod" && batch.contains(&p.id.as_str()) {
                        cache.insert(p.id.clone(), p);
                    }
                }
            }
            job.check()
        })?;
        if show_table {
            Ok(Self::build_for(copies, plan, request, kind, projects))
        } else {
            Ok(Self {
                projects,
                ..Self::default()
            })
        }
    }

    #[cfg(test)]
    pub(in crate::desktop::content) fn build(
        plan: &Proposal,
        request: &Request,
        kind: Kind,
        projects: Projects,
    ) -> Self {
        Self::build_for(&mods::Copies::default(), plan, request, kind, projects)
    }

    fn build_for(
        copies: &mods::Copies,
        plan: &Proposal,
        request: &Request,
        kind: Kind,
        projects: Projects,
    ) -> Self {
        let mut rows = Vec::<FileRow>::new();
        let mut seen = HashMap::new();
        // A selected optional mod is included in the install plan too. Only
        // count it as required if another release actually depends on it.
        let mut required_projects = BTreeSet::new();
        let mut required_versions = BTreeSet::new();
        for dep in plan
            .groups
            .iter()
            .chain(copies.group.iter())
            .flat_map(|g| &g.files)
            .flat_map(|f| &f.dependencies)
            .filter(|d| d.dependency_type == "required")
        {
            if let Some(id) = &dep.project_id {
                required_projects.insert(id);
            }
            if let Some(id) = &dep.version_id {
                required_versions.insert(id);
            }
        }
        let editable = kind == Kind::Server
            && request.release.kind == "mod"
            && plan.groups.len() == 1
            && matches!(
                request.target.as_slice(),
                [Location::Mods] | [Location::Shared]
            );
        for (group_index, group) in plan.groups.iter().chain(copies.group.iter()).enumerate() {
            let original = group_index < plan.groups.len();
            let target = Side::target(group.location, kind);
            for (index, release) in group.files.iter().enumerate() {
                // Stored copies are separate from playable client/server copies.
                let key = (&release.project, &release.id, target == Side::Unassigned);
                let primary = original && index == 0;
                let role = if primary {
                    Role::Requested
                } else if !required_projects.contains(&release.project)
                    && !required_versions.contains(&release.id)
                    && request.optional.iter().any(|d| {
                        d.project_id.as_ref() == Some(&release.project)
                            || d.version_id.as_ref() == Some(&release.id)
                    })
                {
                    Role::Optional
                } else {
                    Role::Required
                };
                let row = *seen.entry(key).or_insert_with(|| {
                    let info = projects.get(&release.project);
                    let title = info
                        .map(|p| p.title.trim())
                        .filter(|t| !t.is_empty())
                        .unwrap_or(&release.file);
                    let mut details = Vec::new();
                    if !release.number.trim().is_empty() {
                        details.push(release.number.clone());
                    }
                    if let Some(size) = release.artifact.size {
                        details.push(human_bytes(size));
                    }
                    match role {
                        Role::Optional => details.insert(0, "Optional".into()),
                        Role::Required => details.insert(0, "Required".into()),
                        Role::Requested => {}
                    }
                    let support = info.and_then(Project::support);
                    let choice = (editable && original && !primary && support == Some(Side::Both))
                        .then_some(target);
                    rows.push(FileRow {
                        project: release.project.clone(),
                        version: release.id.clone(),
                        choice,
                        title: title.into(),
                        detail: details.join("  ·  "),
                        file: release.file.clone(),
                        role,
                        support,
                        target,
                        changes: Vec::new(),
                        installed: None,
                        replaces: Vec::new(),
                    });
                    rows.len() - 1
                });
                let line = &mut rows[row];
                if line.target != target {
                    line.target = Side::Both;
                    // A transitively required second copy follows its parent.
                    if !copies.choices.contains(&release.id) {
                        line.choice = None;
                    }
                }
                if primary {
                    line.role = Role::Requested;
                }
                let dependency = plan.dependency_replacement(group.location, &release.project);
                let previous = dependency.or_else(|| group.replace.as_ref().filter(|_| primary));
                if let Some(old) = previous {
                    if line.title.eq_ignore_ascii_case(&old.name)
                        && line.title.chars().all(|c| !c.is_uppercase())
                    {
                        line.title.clone_from(&old.name);
                    }
                    let from = if old.version.is_empty() {
                        &old.file
                    } else {
                        &old.version
                    };
                    let note = match (
                        dependency.filter(|item| !item.enabled),
                        old.version_id == release.id,
                    ) {
                        (Some(_), true) => format!("Enable {from}"),
                        (Some(_), false) => {
                            format!("Update & enable  ·  {from} → {}", release.number)
                        }
                        _ => format!("{from} → {}", release.number),
                    };
                    if !line.changes.contains(&note) {
                        line.changes.push(note);
                    }
                    if !line.replaces.contains(&old.file) {
                        line.replaces.push(old.file.clone());
                    }
                }
            }
        }
        let required = seen
            .into_iter()
            .filter(|(_, i)| rows[*i].role == Role::Required)
            .map(|((project, version, _), _)| (project, version))
            .collect::<BTreeSet<_>>()
            .len();
        let parent = projects.get(&request.release.project);
        let suggestion = parent.and_then(|parent| {
            // A missing listing is not evidence for either side. Never suggest
            // dropping a side the requested project explicitly needs.
            let supports = |side| {
                rows.iter()
                    .all(|row| row.support.is_some_and(|s| s.accepts(side)))
            };
            match (supports(Side::Client), supports(Side::Server)) {
                (true, true) => parent.suggested(),
                (true, false) if parent.server_side != "required" => Some(Side::Client),
                (false, true) if parent.client_side != "required" => Some(Side::Server),
                _ => None,
            }
        });
        let mut conflicts = rows.iter().filter(|row| row.mismatch());
        let warning = conflicts.next().map(|row| {
            let count = 1 + conflicts.count();
            if count > 1 {
                format!("{count} mods don't support the highlighted locations.")
            } else if row.support == Some(Side::Server) {
                format!("{} only runs on the server.", row.title)
            } else {
                format!("{} only runs on the client.", row.title)
            }
        });
        let linked = rows
            .iter()
            .filter(|row| row.role == Role::Required)
            .find_map(|lib| {
                let parents = plan
                    .groups
                    .iter()
                    .filter_map(|group| group.files.first())
                    .filter(|parent| {
                        parent.dependencies.iter().any(|dep| {
                            dep.dependency_type == "required"
                                && dep.pin() == Some(lib.version.as_str())
                        })
                    })
                    .map(|parent| parent.project.as_str())
                    .collect::<BTreeSet<_>>();
                let names = rows
                    .iter()
                    .filter(|r| r.role == Role::Requested && parents.contains(r.project.as_str()))
                    .map(|r| r.title.as_str())
                    .collect::<Vec<_>>();
                if names.len()
                    != rows
                        .iter()
                        .filter(|row| row.role == Role::Requested)
                        .count()
                {
                    return None;
                }
                match names.as_slice() {
                    [a, b] => Some(format!(
                        "{a} and {b} need the same version of {}.",
                        lib.title
                    )),
                    names if names.len() > 2 => Some(format!(
                        "{} mods need the same version of {}.",
                        names.len(),
                        lib.title
                    )),
                    _ => None,
                }
            });
        if linked.is_some() {
            rows.sort_by_key(|r| r.role != Role::Requested);
        }
        Self {
            rows,
            warning,
            linked,
            missing_copy: None,
            problem: None,
            required,
            suggestion,
            projects,
        }
    }
}

#[cfg(test)]
mod tests;
