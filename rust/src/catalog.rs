//! Modrinth catalog and version selection.
use crate::net::{Artifact, Web};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use url::Url;

#[cfg(test)]
mod history_tests;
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
    pub number: String,
    pub name: String,
    pub channel: String,
    #[serde(default)]
    pub downloads: u64,
    pub published: String,
    pub file: String,
    pub artifact: Artifact,
    pub mc: Vec<String>,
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
use std::{
    collections::{HashSet, VecDeque},
    fs::File,
};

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
            facets.push(vec![format!("versions:{}", segment(&self.mc)?)]);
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
            number: field(row, "version_number")?.into(),
            name: field(row, "name")?.into(),
            channel: row["version_type"].as_str().unwrap_or_default().into(),
            downloads: row["downloads"].as_u64().unwrap_or_default(),
            published: row["date_published"].as_str().unwrap_or_default().into(),
            file: field(file, "filename")?.into(),
            artifact,
            mc: serde_json::from_value(row["game_versions"].clone())?,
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
        (mc.is_empty() || self.mc.iter().any(|s| s == mc))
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
    let mut url = Url::parse(&format!("{API}/project/{}/version", segment(id)?))?;
    if !mc.is_empty() {
        url.query_pairs_mut()
            .append_pair("game_versions", &json!([segment(mc)?]).to_string());
    }
    if !loader.is_empty() && loader != "vanilla" && matches!(kind, "mod" | "modpack") {
        url.query_pairs_mut()
            .append_pair("loaders", &json!([segment(loader)?]).to_string());
    }
    let data = web.json(url.as_str())?;
    parse_versions(&data, kind, mc, loader)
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
    dependencies_for(web, &[release], &[], installed, mc, loader, job)
}

/// Resolve all roots for one destination together. Reuse a release from the
/// reviewed side when it satisfies an edge, without assuming it is installed.
pub(crate) fn dependencies_for(
    web: &Web,
    roots: &[&Release],
    reviewed: &[Release],
    installed: &[(String, String)],
    mc: &str,
    loader: &str,
    job: &Job,
) -> Result<Dependencies> {
    let mut result = Dependencies::default();
    let mut queue = VecDeque::new();
    let mut selected = std::collections::HashMap::new();
    for root in roots {
        selected.insert(root.project.clone(), root.id.clone());
        queue.extend(root.dependencies.iter().cloned());
    }
    let mut blocked = HashSet::new();
    let mut blocked_versions = HashSet::new();
    while let Some(dep) = queue.pop_front() {
        job.check()?;
        ensure!(
            selected.len() <= 256 && queue.len() <= 4096,
            "Too many dependencies for this version"
        );
        let project = dep.project_id.as_deref().unwrap_or_default();
        let exact = dep.version_id.as_deref().filter(|v| !v.is_empty());
        match dep.dependency_type.as_str() {
            "optional" => {
                result.optional.push(dep);
                continue;
            }
            "incompatible" => {
                if let Some(id) = exact {
                    blocked_versions.insert(id.to_owned());
                } else if !project.is_empty() {
                    blocked.insert(project.to_owned());
                }
                continue;
            }
            "required" => {}
            _ => continue,
        }
        // Some Modrinth edges only provide a version. Reuse the installed
        // version when possible and check its project after resolution too.
        let version = |project: &str| {
            installed
                .iter()
                .find(|(id, _)| id == project)
                .map(|(_, v)| v)
                .or_else(|| selected.get(project))
        };
        if project.is_empty() {
            let id = exact.context("Missing dependency project or version")?;
            if installed.iter().any(|(_, v)| v == id) || selected.values().any(|v| v == id) {
                continue;
            }
        } else if let Some(id) = version(project) {
            if let Some(required) = exact.filter(|v| *v != id) {
                result
                    .conflicts
                    .push(format!("{project} requires version {required}"));
            }
            continue;
        }
        job.report(
            format!("Checking {project}"),
            result.required.len() as u64,
            0,
        );
        let next = if let Some(known) = reviewed
            .iter()
            .find(|r| exact.map_or(r.project == project, |id| id == r.id))
        {
            known.clone()
        } else if let Some(id) = exact {
            by_id(web, id, "mod")?
        } else {
            versions(web, project, "mod", mc, loader)?
                .into_iter()
                .next()
                .with_context(|| format!("No compatible version of {project}"))?
        };
        ensure!(
            next.supports(mc, loader)
                && (project.is_empty() || project == next.project)
                && exact.is_none_or(|v| v == next.id),
            "Incompatible dependency {}",
            next.name
        );
        if project.is_empty() && version(&next.project).is_some() {
            result
                .conflicts
                .push(format!("{} requires version {}", next.project, next.id));
            continue;
        }
        selected.insert(next.project.clone(), next.id.clone());
        queue.extend(next.dependencies.iter().cloned());
        result.required.push(next);
    }
    for (project, version) in selected.iter().chain(installed.iter().map(|(p, v)| (p, v))) {
        if blocked.contains(project) || blocked_versions.contains(version) {
            result.conflicts.push(project.clone());
        }
    }
    Ok(result)
}
