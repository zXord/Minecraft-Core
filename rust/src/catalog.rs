//! Modrinth catalog and version selection.
use crate::net::{Artifact, Web};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use url::Url;

mod fabric;
pub(crate) use fabric::library_matches;
#[cfg(test)]
mod history_tests;
mod requirements;
pub(crate) use requirements::Requirements;
mod versions;
pub(crate) use versions::{pack_versions, shared_files};

pub const SORT_OPTIONS: &[(&str, &str)] = &[
    ("relevance", "Relevance"),
    ("downloads", "Downloads"),
    ("follows", "Follows"),
    ("newest", "Newest"),
    ("updated", "Recently Updated"),
];
pub const ENVIRONMENTS: &[(&str, &str)] = &[
    ("all", "All Mods"),
    ("client", "Client-side"),
    ("server", "Server-side"),
    ("both", "Both"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub kind: String,
    pub mc: String,
    pub loader: String,
    pub side: String,
    pub search: String,
    pub categories: String,
    pub sort: String,
    pub page: usize,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            kind: "mod".into(),
            mc: String::new(),
            loader: String::new(),
            side: "all".into(),
            search: String::new(),
            categories: String::new(),
            sort: "relevance".into(),
            page: 1,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Hit {
    pub project_id: String,
    pub date_modified: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub downloads: u64,
    pub icon_url: Option<String>,
    pub versions: Vec<String>,
    pub follows: u64,
    pub client_side: String,
    pub server_side: String,
    pub categories: Vec<String>,
}
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub total_hits: usize,
}
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Dependency {
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub dependency_type: String,
    pub file_name: Option<String>,
}
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Release {
    pub kind: String,
    pub id: String,
    pub project: String,
    /// Local search result, distinct from a release label such as "v1.7".
    #[serde(skip)]
    pub project_title: String,
    pub number: String,
    pub name: String,
    pub channel: String,
    #[serde(default)]
    pub downloads: u64,
    pub published: String,
    pub file: String,
    pub artifact: Artifact,
    pub mc: Vec<String>,
    /// In-memory evidence from this file's own Fabric manifest. Never trust
    /// a cached or remote JSON record to certify an unlisted game version.
    #[serde(skip)]
    pub patch: Option<Box<fabric::Patch>>,
    pub loaders: Vec<String>,
    pub dependencies: Vec<Dependency>,
    pub changelog: String,
}

use crate::{
    job::Job,
    net::{provider_url, segment},
    storage::simple_name,
};
use anyhow::{Context, bail, ensure};
use serde_json::json;
use sha1::{Digest, Sha1};
use std::{collections::VecDeque, fs::File};

const API: &str = "https://api.modrinth.com/v2";
pub const PAGE_SIZE: usize = 20;

fn extension(kind: &str) -> Result<&'static str> {
    match kind {
        "mod" => Ok(".jar"),
        "resourcepack" | "shader" => Ok(".zip"),
        "modpack" => Ok(".mrpack"),
        _ => bail!("Unknown project type"),
    }
}

impl Filter {
    pub fn url(&self) -> Result<Url> {
        extension(&self.kind)?;
        ensure!(
            self.search.chars().count() <= 512 && (1..=10_000).contains(&self.page),
            "Invalid search query"
        );
        ensure!(
            SORT_OPTIONS.iter().any(|(name, _)| *name == self.sort),
            "Invalid sort order"
        );
        let mut facets = vec![vec![format!("project_type:{}", self.kind)]];
        if !self.categories.trim().is_empty() {
            let group = self
                .categories
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|name| Ok(format!("categories:{}", segment(name)?)))
                .collect::<Result<Vec<_>>>()?;
            ensure!(group.len() <= 32, "Choose fewer categories");
            if !group.is_empty() {
                facets.push(group);
            }
        }
        if !self.mc.is_empty() {
            let mut games = vec![format!("versions:{}", segment(&self.mc)?)];
            if let Some(base) = fabric::base(&self.kind, &self.mc, &self.loader) {
                games.push(format!("versions:{base}"));
            }
            facets.push(games);
        }
        if !self.loader.is_empty()
            && (self.loader != "vanilla" || self.kind == "modpack")
            && matches!(self.kind.as_str(), "mod" | "modpack")
        {
            facets.push(vec![format!("categories:{}", segment(&self.loader)?)]);
        }
        ensure!(
            ENVIRONMENTS.iter().any(|(name, _)| *name == self.side)
                || self.kind == "modpack"
                    && matches!(self.side.as_str(), "required" | "optional" | "unknown"),
            "Invalid environment"
        );
        if self.kind == "modpack"
            && matches!(self.side.as_str(), "required" | "optional" | "unknown")
        {
            facets.push(vec![format!("server_side:{}", self.side)]);
        }
        for side in ["client", "server"] {
            if self.side == side || self.side == "both" {
                facets.push(vec![
                    format!("{side}_side:required"),
                    format!("{side}_side:optional"),
                ]);
            }
        }
        let mut url = Url::parse(&format!("{API}/search"))?;
        url.query_pairs_mut()
            .append_pair("query", self.search.trim())
            .append_pair("index", &self.sort)
            .append_pair("facets", &serde_json::to_string(&facets)?)
            .append_pair("limit", &PAGE_SIZE.to_string())
            .append_pair("offset", &((self.page - 1) * PAGE_SIZE).to_string());
        Ok(url)
    }
}

fn field<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key} in Modrinth response"))
}

impl Release {
    pub fn parse(row: &Value, kind: &str) -> Result<Self> {
        let suffix = extension(kind)?;
        let files = row["files"].as_array().context("No project files")?;
        let mut choices = files.iter().filter(|file| {
            file["filename"]
                .as_str()
                .is_some_and(|s| s.to_lowercase().ends_with(suffix))
        });
        let file = choices
            .clone()
            .find(|f| f["primary"] == true)
            .or_else(|| choices.next())
            .context("Missing compatible project download")?;
        let mut artifact = Artifact::new(field(file, "url")?);
        artifact.size = file["size"].as_u64();
        artifact.sha512 = file["hashes"]["sha512"].as_str().map(String::from);
        artifact.sha1 = file["hashes"]["sha1"].as_str().map(String::from);
        let release = Self {
            kind: kind.into(),
            id: field(row, "id")?.into(),
            project: field(row, "project_id")?.into(),
            project_title: String::new(),
            number: field(row, "version_number")?.into(),
            name: field(row, "name")?.into(),
            channel: row["version_type"].as_str().unwrap_or_default().into(),
            downloads: row["downloads"].as_u64().unwrap_or_default(),
            published: row["date_published"].as_str().unwrap_or_default().into(),
            file: field(file, "filename")?.into(),
            artifact,
            mc: serde_json::from_value(row["game_versions"].clone())?,
            patch: None,
            loaders: serde_json::from_value(row["loaders"].clone())?,
            dependencies: if row["dependencies"].is_null() {
                vec![]
            } else {
                serde_json::from_value(row["dependencies"].clone())?
            },
            changelog: row["changelog"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(65536)
                .collect(),
        };
        release.validate()?;
        Ok(release)
    }
    pub fn validate(&self) -> Result<()> {
        segment(&self.project)?;
        segment(&self.id)?;
        ensure!(
            simple_name(&self.file)?
                .to_lowercase()
                .ends_with(extension(&self.kind)?),
            "Incompatible project file"
        );
        self.artifact.validate()?;
        ensure!(
            self.artifact.sha512.is_some()
                && self.artifact.size.is_some_and(|s| s > 0)
                && self.artifact.urls.len() == 1,
            "Missing Modrinth file integrity metadata"
        );
        ensure!(
            provider_url(&self.artifact.urls[0])?.host_str() == Some("cdn.modrinth.com"),
            "Invalid Modrinth download host"
        );
        Ok(())
    }
    pub fn supports(&self, mc: &str, loader: &str) -> bool {
        (mc.is_empty()
            || self.mc.iter().any(|s| s == mc)
            || self
                .patch
                .as_ref()
                .is_some_and(|p| p.covers(self, mc, loader)))
            && (loader.is_empty()
                || loader == "vanilla"
                || !matches!(self.kind.as_str(), "mod" | "modpack")
                || self.loaders.iter().any(|s| s == loader))
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct PackDetails {
    pub title: String,
    pub description: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub gallery: Vec<Value>,
    pub server_side: String,
    pub source_url: Option<String>,
}
pub fn pack_details(web: &Web, id: &str) -> Result<PackDetails> {
    let data = web.json(&format!("{API}/project/{}", segment(id)?))?;
    ensure!(
        data["id"] == id && data["project_type"] == "modpack",
        "Unexpected Modrinth project"
    );
    Ok(serde_json::from_value(data)?)
}

pub(crate) const PROJECT_BATCH_SIZE: usize = 80;

/// Supplemental project information, separate from the verified release files.
/// Fetch a batch with the short advisory timeout and no retries.
pub(crate) fn project_batch<T: serde::de::DeserializeOwned>(
    web: &Web,
    ids: &[&str],
    job: &Job,
) -> Result<Vec<T>> {
    let mut url = Url::parse(&format!("{API}/projects"))?;
    url.query_pairs_mut()
        .append_pair("ids", &serde_json::to_string(ids)?);
    Ok(serde_json::from_slice(&web.advisory(url.as_str(), job)?)?)
}

pub fn search(web: &Web, f: &Filter) -> Result<Page> {
    let result: Page = serde_json::from_value(web.json(f.url()?.as_str())?)?;
    ensure!(result.hits.len() <= PAGE_SIZE, "Unexpected project count");
    for item in &result.hits {
        segment(&item.project_id)?;
    }
    Ok(result)
}

/// The provider can publish one file for multiple Minecraft versions.
/// Keep it in each relevant group, with the current game first.
pub fn release_groups<'a>(versions: &'a [Release], mc: &str) -> Vec<(&'a str, Vec<&'a Release>)> {
    let mut map = std::collections::BTreeMap::<&str, Vec<&Release>>::new();
    for release in versions {
        for name in &release.mc {
            map.entry(name).or_default().push(release);
        }
        if let Some(patch) = &release.patch
            && release.supports(&patch.mc, "fabric")
        {
            map.entry(&patch.mc).or_default().push(release);
        }
    }
    let mut groups = map.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(name, releases)| (*name != mc, std::cmp::Reverse(&releases[0].published)));
    groups
}

pub fn versions(web: &Web, id: &str, kind: &str, mc: &str, loader: &str) -> Result<Vec<Release>> {
    Ok(history(web, id, kind, mc, loader)?.releases)
}

#[derive(Default)]
pub(crate) struct History {
    pub releases: Vec<Release>,
    pub rejected: usize,
    pub first_rejected: Option<String>,
}

pub(crate) fn history(web: &Web, id: &str, kind: &str, mc: &str, loader: &str) -> Result<History> {
    let url = history_url(id, kind, mc, loader)?;
    let data = web.json(url.as_str())?;
    target_history(web, &data, kind, mc, loader)
}

fn history_url(id: &str, kind: &str, mc: &str, loader: &str) -> Result<Url> {
    let mut url = Url::parse(&format!("{API}/project/{}/version", segment(id)?))?;
    if !mc.is_empty() {
        let mut versions = vec![segment(mc)?];
        if let Some(base) = fabric::base(kind, mc, loader) {
            versions.push(base);
        }
        url.query_pairs_mut()
            .append_pair("game_versions", &json!(versions).to_string());
    }
    if !loader.is_empty() && loader != "vanilla" && matches!(kind, "mod" | "modpack") {
        url.query_pairs_mut()
            .append_pair("loaders", &json!([segment(loader)?]).to_string());
    }
    Ok(url)
}

fn target_history(web: &Web, data: &Value, kind: &str, mc: &str, loader: &str) -> Result<History> {
    if fabric::base(kind, mc, loader).is_none() {
        return parse_versions(data, kind, mc, loader);
    }
    let mut history = parse_versions(data, kind, "", loader)?;
    history.check_patches(web, kind, mc, loader)?;
    history.releases.retain(|r| r.supports(mc, loader));
    ensure!(
        history.rejected == 0 || !history.releases.is_empty(),
        "Modrinth provided no verifiable files for this selection. Try a different version."
    );
    Ok(history)
}

fn parse_versions(data: &Value, kind: &str, mc: &str, loader: &str) -> Result<History> {
    let rows = data.as_array().context("Invalid project history")?;
    ensure!(
        rows.len() <= 5000,
        "Project history is too large. Use a local archive."
    );
    let suffix = extension(kind)?;
    let mut history = History::default();
    for row in rows {
        // Other formats are common on multi-loader projects. They are not
        // corrupt downloads. A missing list of files, however, is invalid.
        if row["files"].as_array().is_some_and(|fs| {
            !fs.is_empty()
                && fs.iter().all(|file| {
                    file["filename"]
                        .as_str()
                        .is_some_and(|s| !s.to_lowercase().ends_with(suffix))
                })
        }) {
            continue;
        }
        // An unverified entry must never become a candidate, but an incomplete
        // historical entry also must not block unrelated, verified releases.
        // Exact version lookups still fail directly in Release::parse.
        match Release::parse(row, kind) {
            Ok(release) if release.supports(mc, loader) => history.releases.push(release),
            Ok(_) => {}
            Err(_) => {
                history.rejected += 1;
                if history.first_rejected.is_none() {
                    history.first_rejected = row["id"]
                        .as_str()
                        .filter(|id| {
                            id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
                        })
                        .map(String::from);
                }
            }
        }
    }
    ensure!(
        history.rejected == 0 || !history.releases.is_empty(),
        "Modrinth provided no verifiable files for this selection. Try a different version."
    );
    history
        .releases
        .sort_by(|a, b| b.published.cmp(&a.published));
    Ok(history)
}

pub(crate) fn version_details(web: &Web, id: &str) -> Result<Value> {
    let row = web.json(&format!("{API}/version/{}", segment(id)?))?;
    ensure!(row["id"] == id, "Unexpected project version");
    Ok(row)
}

pub fn by_id(web: &Web, id: &str, kind: &str) -> Result<Release> {
    Release::parse(&version_details(web, id)?, kind)
}

pub(crate) fn by_id_for(
    web: &Web,
    id: &str,
    kind: &str,
    mc: &str,
    loader: &str,
) -> Result<Release> {
    let mut release = by_id(web, id, kind)?;
    release.check_patch(web, mc, loader)?;
    Ok(release)
}

pub fn identify(web: &Web, file: &Path, kind: &str) -> Result<Release> {
    let mut hash = Sha1::new();
    std::io::copy(&mut File::open(file)?, &mut hash)?;
    let hash = hex::encode(hash.finalize());
    let mut data = web.json(&format!("{API}/version_file/{hash}?algorithm=sha1"))?;
    let files = data["files"]
        .as_array_mut()
        .context("Missing Modrinth file")?;
    files.retain(|f| f["hashes"]["sha1"] == hash);
    let release = Release::parse(&data, kind)?;
    ensure!(
        release.artifact.matches(file)?,
        "This file differs from the catalog version"
    );
    Ok(release)
}

#[derive(Clone, Default, Debug)]
pub struct Dependencies {
    pub required: Vec<Release>,
    pub optional: Vec<Dependency>,
    pub conflicts: Vec<String>,
}
/// Resolve a dependency tree for review. Do not silently install optional or
/// incompatible entries. An exact version from the catalog takes precedence.
pub fn dependencies(
    web: &Web,
    release: &Release,
    installed: &[(String, String)],
    mc: &str,
    loader: &str,
    job: &Job,
) -> Result<Dependencies> {
    dependencies_for(
        web,
        &[release],
        &[],
        Installed::Fixed(installed),
        mc,
        loader,
        job,
    )
}

/// Version switches and extra copies cannot change an existing dependency.
/// An interactive file review may propose its exact replacement on that side.
pub(crate) enum Installed<'a> {
    Fixed(&'a [(String, String)]),
    Review(&'a [(String, String)]),
    WithPack(
        &'a [(String, String)],
        &'a mut dyn FnMut(&Release) -> Result<bool>,
    ),
}

impl Installed<'_> {
    /// A pack may contain a verified compatible release with no Modrinth
    /// project record. Prefer it over the newest unpinned release. Exact
    /// dependencies are checked against their one allowed candidate only.
    fn select(&mut self, mut candidates: Vec<Release>) -> Result<Option<(Release, bool)>> {
        if let Self::WithPack(_, included) = self {
            for (i, release) in candidates.iter().enumerate() {
                if included(release)? {
                    return Ok(Some((candidates.swap_remove(i), true)));
                }
            }
        }
        Ok(candidates
            .into_iter()
            .next()
            .map(|release| (release, false)))
    }
}

impl Dependency {
    /// Ignore absent and empty IDs. A version-only edge is valid, but it must
    /// never authorize a replacement for a different project.
    pub(crate) fn pin(&self) -> Option<&str> {
        self.version_id.as_deref().filter(|id| !id.is_empty())
    }
    pub(crate) fn requires(&self, release: &Release) -> bool {
        self.dependency_type == "required"
            && self.pin() == Some(release.id.as_str())
            && self
                .project_id
                .as_deref()
                .is_none_or(|id| id.is_empty() || id == release.project)
    }
}

pub(crate) fn release_label(release: &Release) -> &str {
    if release.name.trim().is_empty() || release.name == release.number {
        &release.file
    } else {
        &release.name
    }
}

/// Resolve all roots for one destination together. Reuse a release from the
/// reviewed side when it satisfies an edge, without assuming it is installed.
pub(crate) fn dependencies_for(
    web: &Web,
    roots: &[&Release],
    reviewed: &[Release],
    mut existing: Installed<'_>,
    mc: &str,
    loader: &str,
    job: &Job,
) -> Result<Dependencies> {
    let (installed, may_replace) = match &existing {
        Installed::Fixed(items) => (*items, false),
        Installed::Review(items) | Installed::WithPack(items, _) => (*items, true),
    };
    let mut result = Dependencies::default();
    let mut queue = VecDeque::new();
    let mut selected = std::collections::HashMap::new();
    let enqueue = |queue: &mut VecDeque<_>, file: &Release| {
        let parent = std::sync::Arc::<str>::from(release_label(file));
        for edge in &file.dependencies {
            let entry = (parent.clone(), edge.clone());
            if edge.dependency_type == "required" && edge.pin().is_some() {
                queue.push_front(entry);
            } else {
                queue.push_back(entry);
            }
        }
    };
    for root in roots {
        selected.insert(
            root.project.clone(),
            (root.id.clone(), release_label(root).to_owned()),
        );
        enqueue(&mut queue, root);
    }
    // A requirement can be satisfied by an existing file early in the
    // traversal. Keep it binding if a later branch asks to replace that file.
    let mut pinned = std::collections::HashMap::new();
    let mut blocked = std::collections::HashMap::new();
    let mut blocked_versions = std::collections::HashMap::new();
    while let Some((parent, dep)) = queue.pop_front() {
        job.check()?;
        ensure!(
            selected.len() <= 256 && queue.len() <= 4096,
            "Too many dependencies for this version"
        );
        let project = dep.project_id.as_deref().unwrap_or_default();
        let exact = dep.pin();
        match dep.dependency_type.as_str() {
            "optional" => {
                result.optional.push(dep);
                continue;
            }
            "incompatible" => {
                if let Some(id) = exact {
                    blocked_versions.insert(id.to_owned(), parent);
                } else if !project.is_empty() {
                    blocked.insert(project.to_owned(), parent);
                }
                continue;
            }
            "required" => {}
            _ => continue,
        }
        // Already planned releases take precedence over the old inventory.
        // Two incompatible requests must never silently override each other.
        let mut satisfied = |project: &str, conflicts: &mut Vec<String>| {
            if let Some(required) = exact {
                let (id, owner) = pinned
                    .entry(project.to_owned())
                    .or_insert_with(|| (required.to_owned(), parent.clone()));
                if id != required {
                    conflicts.push(format!("{parent} and {owner} need different versions of the same dependency. Choose compatible releases."));
                    return true;
                }
            }
            if let Some((id, title)) = selected.get(project) {
                if exact.is_some_and(|required| required != id) {
                    conflicts.push(format!("{parent} needs a different version of {title}. Review these mods separately."));
                }
                return true;
            }
            if let Some((_, id)) = installed.iter().find(|(p, _)| p == project) {
                if exact.is_none_or(|required| required == id) {
                    return true;
                }
                if !may_replace {
                    conflicts.push(format!(
                        "{parent} needs a different dependency version. Review it in Mods first."
                    ));
                    return true;
                }
            }
            false
        };
        if project.is_empty() {
            let id = exact.context("Missing dependency project or version")?;
            if selected.values().any(|(v, _)| v == id) {
                continue;
            }
            if let Some((project, _)) = installed.iter().find(|(_, v)| v == id)
                && satisfied(project, &mut result.conflicts)
            {
                continue;
            }
        } else if satisfied(project, &mut result.conflicts) {
            continue;
        }
        job.report(
            format!("Checking requirements for {parent}"),
            result.required.len() as u64,
            0,
        );
        let choices = if let Some(known) = reviewed
            .iter()
            .find(|r| exact.map_or(!may_replace && r.project == project, |id| id == r.id))
        {
            vec![known.clone()]
        } else if let Some(id) = exact {
            vec![by_id_for(web, id, "mod", mc, loader)?]
        } else {
            versions(web, project, "mod", mc, loader)?
        };
        let (next, included) = existing.select(choices)?.with_context(|| {
            format!("A dependency of {parent} has no compatible version for {mc} {loader}.")
        })?;
        ensure!(
            next.supports(mc, loader)
                && (project.is_empty() || project == next.project)
                && exact.is_none_or(|v| v == next.id),
            "Incompatible dependency {}",
            next.name
        );
        if project.is_empty() && satisfied(&next.project, &mut result.conflicts) {
            continue;
        }
        selected.insert(
            next.project.clone(),
            (next.id.clone(), release_label(&next).to_owned()),
        );
        if !included {
            enqueue(&mut queue, &next);
            result.required.push(next);
        }
    }
    // A version being replaced is no longer part of the final selection.
    for (project, version, name) in selected.iter().map(|(p, (v, n))| (p, v, n.as_str())).chain(
        installed
            .iter()
            .filter(|(p, _)| !selected.contains_key(p))
            .map(|(p, v)| (p, v, "an installed mod")),
    ) {
        if let Some(parent) = blocked
            .get(project)
            .or_else(|| blocked_versions.get(version))
        {
            result.conflicts.push(format!(
                "{parent} is incompatible with {name}. Choose a different version."
            ));
        }
    }
    Ok(result)
}
