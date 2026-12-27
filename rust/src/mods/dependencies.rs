//! Compatibility results for the server's Installed Mods table. Compare
//! dependencies within each installation location, even if the UI combines
//! the two copies into one row. Never install by guessing a project from a
//! local JAR's name. Only catalog dependencies have download actions.
use super::bundles::Provided;
use super::*;
use crate::{control, profile::Server, runtime::Runtime};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    Missing,
    Disabled,
    Mismatch,
    Update,
    Conflict,
    Unknown,
}

impl Problem {
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => "Missing Dependency",
            Self::Disabled => "Disabled Dependency",
            Self::Mismatch => "Version Mismatch",
            Self::Update => "Update Available",
            Self::Conflict => "Incompatible",
            Self::Unknown => "Unknown Compatibility",
        }
    }
}

#[derive(Clone)]
pub(crate) struct Issue {
    pub problem: Problem,
    pub name: String,
    pub message: String,
    pub versions: String,
    pub affected: Vec<String>,
    pub download: Option<Release>,
    locations: Vec<Location>,
}

#[derive(Clone)]
pub(crate) struct Report {
    pub checked: usize,
    pub affected: usize,
    pub count: usize,
    pub groups: Vec<Issue>,
    installed: Vec<Item>,
    target: Runtime,
}

/// Only warn about newly missing, hard dependencies declared by other
/// enabled JARs. A second provider (including a nested one) can satisfy them.
#[cfg(feature = "desktop")]
pub(crate) fn dependents<'a>(
    items: &'a [Item],
    removed: &Item,
    libraries: &LoaderLibraries,
) -> Vec<&'a str> {
    let mut ids = removed.info.ids().collect::<HashSet<_>>();
    let remaining = items
        .iter()
        .filter(|m| m.enabled && m.location == removed.location && m.file != removed.file);
    for item in remaining.clone() {
        for other in item.info.ids() {
            ids.remove(other);
        }
        if ids.is_empty() {
            return vec![];
        }
    }
    remaining
        .filter(|m| {
            m.info.required.iter().any(|id| {
                ids.contains(id) && !matches!(libraries.provides(m, id), Provided::Satisfied)
            })
        })
        .map(|m| m.name.as_str())
        .collect()
}

fn listing(root: &Root, job: &Job) -> Result<Vec<Item>> {
    let store = Store::new(root, Kind::Server);
    let mut items = store.list(Location::Mods, job)?;
    items.extend(store.list(Location::Shared, job)?);
    items.sort_by_cached_key(|v| {
        (
            v.location.folder().to_owned(),
            v.location == Location::Shared,
            v.file.clone(),
        )
    });
    Ok(items)
}

fn target(root: &Root) -> Result<Runtime> {
    control::runtime(root, &Server::load(root)?)
}

impl Report {
    pub fn inspect(root: &Root, web: &Web, job: &Job) -> Result<Self> {
        let rt = target(root)?;
        let mut cache = HashMap::new();
        Self::analyze(root, listing(root, job)?, &rt, job, |project, version| {
            let key = (project.to_owned(), version.to_owned());
            if let Some(v) = cache.get(&key) {
                return Ok(Release::clone(v));
            }
            let result = if !version.is_empty() {
                catalog::by_id_for(
                    web,
                    version,
                    "mod",
                    &rt.minecraft_version,
                    &rt.loader_family,
                )?
            } else {
                ensure!(!project.is_empty(), "Missing Modrinth project");
                catalog::versions(
                    web,
                    project,
                    "mod",
                    &rt.minecraft_version,
                    &rt.loader_family,
                )?
                .into_iter()
                .next()
                .context("No version available for this Minecraft version and loader")?
            };
            ensure!(
                project.is_empty() || result.project == project,
                "Unexpected dependency project"
            );
            cache.insert(key, result.clone());
            Ok(result)
        })
    }
    fn analyze(
        root: &Root,
        items: Vec<Item>,
        rt: &Runtime,
        job: &Job,
        mut resolve: impl FnMut(&str, &str) -> Result<Release>,
    ) -> Result<Self> {
        let libraries = LoaderLibraries::read(root, Kind::Server, rt);
        let mut groups: Vec<Issue> = vec![];
        let mut seen = HashSet::new();
        let mut affected = HashSet::new();
        let mut count = 0;
        let total = items.iter().filter(|v| v.enabled).count();
        let mut local = HashMap::new();
        let mut projects = HashMap::new();
        let mut versions = HashMap::new();
        let mut direct = HashSet::new();
        let mut duplicated = HashSet::new();
        for item in &items {
            let insert = |map: &mut HashMap<_, _>, key| {
                if item.enabled {
                    map.insert(key, item);
                } else {
                    map.entry(key).or_insert(item);
                }
            };
            for id in item.info.ids() {
                insert(&mut local, (item.location, id.as_str()));
            }
            if !item.project_id.is_empty() {
                insert(&mut projects, (item.location, item.project_id.as_str()));
            }
            if !item.version_id.is_empty() {
                insert(&mut versions, (item.location, item.version_id.as_str()));
            }
            let key = (item.location, &item.info.id);
            if item.enabled && !item.info.id.is_empty() && !direct.insert(key) {
                duplicated.insert(key);
            }
        }
        for (index, item) in items.iter().filter(|v| v.enabled).enumerate() {
            job.check()?;
            job.report(
                format!("Checking {}", item.name),
                index as u64,
                total as u64,
            );
            let key = (&item.file, &item.sha256);
            seen.insert(key);
            let mut add = |problem: Problem,
                           name: &str,
                           message: String,
                           versions: String,
                           download: Option<Release>| {
                let similar = groups.iter_mut().find(|v| {
                    v.problem == problem
                        && v.name == name
                        && v.message == message
                        && v.versions == versions
                        && v.download.as_ref().map(|r| &r.id) == download.as_ref().map(|r| &r.id)
                });
                let group = match similar {
                    Some(group) => group,
                    None => {
                        groups.push(Issue {
                            problem,
                            name: name.into(),
                            message,
                            versions,
                            download,
                            affected: vec![],
                            locations: vec![],
                        });
                        groups.last_mut().unwrap()
                    }
                };
                if !group.locations.contains(&item.location) {
                    group.locations.push(item.location);
                }
                if !group.affected.contains(&item.name) {
                    group.affected.push(item.name.clone());
                    count += 1;
                }
                affected.insert(key);
            };
            let actual = &item.info.loader;
            if !actual.is_empty()
                && rt.loader_family != *actual
                && !(rt.loader_family == "quilt" && actual == "fabric")
            {
                add(
                    Problem::Conflict,
                    &item.file,
                    format!(
                        "{} is for {actual}. This instance uses {}.",
                        item.file, rt.loader_family
                    ),
                    String::new(),
                    None,
                );
            }
            if duplicated.contains(&(item.location, &item.info.id)) {
                add(
                    Problem::Conflict,
                    &item.info.id,
                    format!("{} appears more than once", item.info.id),
                    String::new(),
                    None,
                );
            }
            let mut catalog_required = false;
            if !item.project_id.is_empty() && !item.version_id.is_empty() {
                match resolve(&item.project_id, &item.version_id) {
                    Ok(release)
                        if release.project == item.project_id && release.id == item.version_id =>
                    {
                        if !release.supports_runtime(rt) {
                            add(
                                Problem::Mismatch,
                                &item.name,
                                format!(
                                    "No support for Minecraft {} with {}",
                                    rt.minecraft_version, rt.loader_family
                                ),
                                item.version.clone(),
                                None,
                            );
                        }
                        for dep in release.dependencies {
                            job.check()?;
                            let kind = dep.dependency_type.as_str();
                            if !matches!(kind, "required" | "incompatible") {
                                continue;
                            }
                            let project = dep.project_id.as_deref().unwrap_or_default();
                            let version = dep.version_id.as_deref().unwrap_or_default();
                            if project.is_empty() && version.is_empty() {
                                continue;
                            }
                            let exact = versions
                                .get(&(item.location, version))
                                .copied()
                                .filter(|v| project.is_empty() || v.project_id == project);
                            let installed = exact
                                .filter(|v| v.enabled)
                                .or_else(|| projects.get(&(item.location, project)).copied())
                                .or(exact);
                            if kind == "incompatible" {
                                if let Some(other) = installed.filter(|v| {
                                    v.enabled && (version.is_empty() || v.version_id == version)
                                }) {
                                    add(
                                        Problem::Conflict,
                                        &other.name,
                                        format!(
                                            "{} is incompatible with {}",
                                            item.name, other.name
                                        ),
                                        String::new(),
                                        None,
                                    );
                                }
                                continue;
                            }
                            catalog_required = true;
                            if let Some(other) = installed {
                                if !other.enabled {
                                    add(
                                        Problem::Disabled,
                                        &other.name,
                                        format!("{} is installed but disabled", other.name),
                                        String::new(),
                                        None,
                                    );
                                } else if !version.is_empty() && other.version_id != version {
                                    let next = resolve(project, version)
                                        .map(|r| r.number)
                                        .unwrap_or_else(|_| version.to_owned());
                                    add(
                                        Problem::Mismatch,
                                        &other.name,
                                        format!(
                                            "Version {} needs to be updated to {next}",
                                            other.version
                                        ),
                                        format!("{} → {next}", other.version),
                                        None,
                                    );
                                } else if version.is_empty()
                                    && let Ok(latest) = resolve(project, "")
                                    && latest.id != other.version_id
                                    && latest.number != other.version
                                    && latest.supports_runtime(rt)
                                {
                                    let versions = format!("{} → {}", other.version, latest.number);
                                    add(
                                        Problem::Update,
                                        &other.name,
                                        format!("Update available: {versions}"),
                                        versions,
                                        None,
                                    );
                                }
                            } else {
                                match resolve(project, version) {
                                    Ok(next)
                                        if next.kind == "mod"
                                            && (project.is_empty() || next.project == project)
                                            && (version.is_empty() || next.id == version)
                                            && next.supports_runtime(rt)
                                            && next.validate().is_ok() =>
                                    {
                                        let name = next.name.clone();
                                        add(
                                            Problem::Missing,
                                            &name,
                                            format!("{name} is required but not installed"),
                                            String::new(),
                                            Some(next),
                                        );
                                    }
                                    _ => {
                                        let name =
                                            if project.is_empty() { version } else { project };
                                        add(
                                            Problem::Missing,
                                            name,
                                            format!(
                                                "Could not find a compatible download for {name}"
                                            ),
                                            String::new(),
                                            None,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    _ => add(
                        Problem::Unknown,
                        &item.name,
                        format!("Unable to verify the installed version of {}", item.name),
                        String::new(),
                        None,
                    ),
                }
            }
            // Built-in JAR metadata supplies a fallback without sending manual
            // files or inferred mod names to a remote provider.
            if !catalog_required {
                for required in &item.info.required {
                    let dependency = local.get(&(item.location, required.as_str()));
                    if dependency.is_some_and(|dep| dep.enabled) {
                        continue;
                    }
                    match libraries.provides(item, required) {
                        Provided::Satisfied => continue,
                        Provided::Mismatch(message) => {
                            add(Problem::Mismatch, required, message, String::new(), None)
                        }
                        Provided::Unknown => add(
                            Problem::Unknown,
                            required,
                            format!(
                                "Could not verify the version of {required} included in Fabric Loader."
                            ),
                            String::new(),
                            None,
                        ),
                        Provided::Absent => match dependency {
                            Some(dep) => add(
                                Problem::Disabled,
                                &dep.name,
                                format!("{} is installed but disabled", dep.name),
                                String::new(),
                                None,
                            ),
                            None => add(
                                Problem::Missing,
                                required,
                                format!("{required} is required but not installed"),
                                String::new(),
                                None,
                            ),
                        },
                    }
                }
            }
        }
        job.check()?;
        Ok(Self {
            checked: seen.len(),
            affected: affected.len(),
            groups,
            count,
            installed: items,
            target: rt.clone(),
        })
    }

    // A browser submits the row number it saw. Bind it to the target, files,
    // ordered results, destinations and artifacts. Ignore volatile provider
    // metadata (e.g. download counts) which does not affect the installation.
    pub fn review(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        let installed = self
            .installed
            .iter()
            .map(|v| {
                (
                    v.location.title(),
                    &v.file,
                    &v.sha256,
                    &v.project_id,
                    &v.version_id,
                    v.enabled,
                )
            })
            .collect::<Vec<_>>();
        let groups = self
            .groups
            .iter()
            .map(|g| {
                let download = g.download.as_ref().map(|r| {
                    (
                        &r.project,
                        &r.id,
                        &r.file,
                        &r.number,
                        &r.artifact,
                        &r.dependencies,
                    )
                });
                let locations = g.locations.iter().map(|v| v.title()).collect::<Vec<_>>();
                (
                    g.problem.label(),
                    &g.name,
                    &g.message,
                    &g.versions,
                    &g.affected,
                    download,
                    locations,
                )
            })
            .collect::<Vec<_>>();
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
            &self.target,
            installed,
            groups,
        ))?)))
    }
    fn validate(&self, root: &Root, job: &Job) -> Result<()> {
        ensure!(
            target(root)? == self.target && !crate::packs::state::active(root, Kind::Server)?,
            "The game or loader changed. Check compatibility again."
        );
        let current = listing(root, job)?;
        ensure!(
            current.len() == self.installed.len()
                && self
                    .installed
                    .iter()
                    .zip(&current)
                    .all(|(a, b)| a.location == b.location
                        && a.file == b.file
                        && a.sha256 == b.sha256
                        && a.enabled == b.enabled
                        && a.project_id == b.project_id
                        && a.version_id == b.version_id),
            "Installed files changed. Check compatibility again."
        );
        Ok(())
    }
    pub fn install(&self, root: &Root, web: &Web, index: Option<usize>, job: &Job) -> Result<()> {
        let mut batch = Batch::start(root)?;
        self.validate(root, job)?;
        let requests = self
            .groups
            .iter()
            .enumerate()
            .filter(|(i, _)| index.is_none_or(|v| v == *i))
            .filter_map(|(_, g)| {
                Some(Request {
                    release: g.download.clone()?,
                    target: g.locations.clone(),
                    mc: self.target.minecraft_version.clone(),
                    loader: self.target.loader_family.clone(),
                    optional: vec![],
                })
            })
            .collect::<Vec<_>>();
        ensure!(!requests.is_empty(), "No missing dependencies selected");
        let store = Store::new(root, Kind::Server);
        let plan = store.propose_updates(web, &requests, job)?;
        ensure!(
            plan.dependency_replacements.is_empty()
                && plan.groups.iter().all(|g| g.replace.is_none()),
            "A dependency is already installed. Check compatibility again."
        );
        store.stage(web, &plan, &mut batch, job)?;
        self.validate(root, job)?;
        batch.commit(job)
    }
}

#[cfg(all(test, feature = "desktop"))]
impl Report {
    pub fn sample(view: &str) -> Result<Self> {
        let mut rows = Vec::new();
        let mut groups =
            |problem: Problem, name: &str, message: &str, versions: &str, affected: &[&str]| {
                rows.push(Issue {
                    problem,
                    name: name.to_owned(),
                    message: message.to_owned(),
                    versions: versions.into(),
                    affected: affected.iter().map(|v| v.to_string()).collect(),
                    download: (problem == Problem::Missing).then(Release::default),
                    locations: vec![Location::Mods],
                });
            };
        let full = view == "mods-issues";
        if view != "mods-valid" {
            groups(
                Problem::Missing,
                "Core Library",
                "Core Library is required but not installed",
                "",
                if full {
                    &["Stone Tools", "Demo content"]
                } else {
                    &["Stone Tools"]
                },
            );
        }
        if full {
            groups(
                Problem::Missing,
                "Blue Skies",
                "Blue Skies is required but not installed",
                "",
                &["Demo content"],
            );
            groups(
                Problem::Disabled,
                "Moss",
                "Moss is installed but disabled",
                "",
                &["Demo content"],
            );
            groups(
                Problem::Mismatch,
                "Lanterns",
                "Version 1.0 needs to be updated to 2.5",
                "1.0 → 2.5",
                &["Other"],
            );
        }
        Ok(Self {
            checked: 4,
            affected: if full { 3 } else { rows.len() },
            count: if full { 5 } else { rows.len() },
            groups: rows,
            installed: vec![],
            target: Runtime::new("1.21.1", "fabric", "0.16.14")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::fixtures::{cached, seed};
    use crate::storage::write_json;

    #[test]
    fn loader_bundles_satisfy_only_compatible_requirements_on_the_selected_runtime() -> Result<()> {
        use std::io::{Cursor, Write};
        fn jar(meta: Value, nested: Option<&[u8]>) -> Result<Vec<u8>> {
            let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            out.start_file("fabric.mod.json", options)?;
            out.write_all(&serde_json::to_vec(&meta)?)?;
            if let Some(bytes) = nested {
                out.start_file("META-INF/jars/library.jar", options)?;
                out.write_all(bytes)?;
            }
            Ok(out.finish()?.into_inner())
        }
        let temp = tempfile::tempdir()?;
        let base = Root::open(temp.path())?;
        let root = base.dir("server")?;
        let web = Web::new(&base)?;
        let job = Job::default();
        let set_loader = |version: &str| {
            let mut server = Server::load(&root)?;
            server.version = Some("1.21.1".into());
            server.loader = Some("fabric".into());
            server.loader_version = Some(version.into());
            server.save(&root)
        };
        let loader = |version: &str, included: &str, side: &str| -> Result<()> {
            let part = jar(
                json!({"schemaVersion":1,"id":"toolkit","version":included,
                "environment":side,"provides":["utility"]}),
                None,
            )?;
            let archive = jar(
                json!({"schemaVersion":1,"id":"fabricloader","version":version,
                "jars":[{"file":"META-INF/jars/library.jar"}]}),
                Some(&part),
            )?;
            let path = root
                .dir(&format!("libraries/net/fabricmc/fabric-loader/{version}"))?
                .child(&format!("fabric-loader-{version}.jar"))?;
            fs::write(path, archive)?;
            Ok(())
        };
        let example = jar(
            json!({"schemaVersion":1,"id":"example","version":"1.0",
            "depends":{"toolkit":">=2.0.1","utility":"*","unrelated":"*"}}),
            None,
        )?;
        for dir in ["mods", "client/mods"] {
            fs::write(root.dir(dir)?.child("example.jar")?, &example)?;
        }
        set_loader("0.16.14")?;
        loader("0.16.14", "2.0.1", "*")?;
        let inspect = || Report::inspect(&root, &web, &job);
        let result = inspect()?;
        assert_eq!(
            result
                .groups
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>(),
            ["unrelated"]
        );
        assert_eq!(result.groups[0].locations.len(), 2);
        assert!(result.groups[0].download.is_none());
        let warnings = |kind| -> Result<_> {
            let rt = target(&root)?;
            let libraries = LoaderLibraries::read(&root, kind, &rt);
            let items = Store::new(&root, kind).list(Location::Mods, &job)?;
            Ok(issues_with_libraries(&items, "fabric", &libraries))
        };
        assert_eq!(warnings(Kind::Server)?.len(), 1);
        assert_eq!(warnings(Kind::Client)?.len(), 1);

        loader("0.16.13", "2.0.0", "*")?;
        set_loader("0.16.13")?;
        let result = inspect()?;
        assert!(
            result
                .groups
                .iter()
                .any(|i| i.name == "toolkit" && i.problem == Problem::Mismatch)
        );
        assert!(!result.groups.iter().any(|i| i.name == "utility"));
        assert_eq!(warnings(Kind::Server)?.len(), 2);

        loader("0.16.13", "2.1.0", "client")?;
        let result = inspect()?;
        let missing = result.groups.iter().find(|i| i.name == "toolkit").unwrap();
        assert_eq!(missing.locations, [Location::Mods]);
        assert_eq!(warnings(Kind::Server)?.len(), 3);
        assert_eq!(warnings(Kind::Client)?.len(), 1);
        set_loader("0.16.12")?;
        let result = inspect()?;
        assert_eq!(result.groups.len(), 3);
        assert!(
            result
                .groups
                .iter()
                .all(|i| i.problem == Problem::Missing && i.locations.len() == 2)
        );
        Ok(())
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn removal_only_warns_for_newly_missing_dependencies_in_this_folder() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        for file in ["a.jar", "b.jar", "c.jar"] {
            seed(&root, file, "")?;
        }
        let mut items = Store::new(&root, Kind::Client).list(Location::Mods, &Job::default())?;
        items[0].info.id = "base".into();
        items[0].info.provides.push("alias".into());
        items[1].info.required.push("alias".into());
        items[2].info.optional.push("base".into());
        let libraries = LoaderLibraries::default();
        assert_eq!(dependents(&items, &items[0], &libraries), ["b.jar"]);
        items[2].info.id = "alias".into();
        assert!(dependents(&items, &items[0], &libraries).is_empty());
        items[2].enabled = false;
        assert_eq!(dependents(&items, &items[0], &libraries), ["b.jar"]);
        items[1].location = Location::Shared;
        assert!(dependents(&items, &items[0], &libraries).is_empty());
        items[1].location = Location::Mods;
        items[1].enabled = false;
        assert!(dependents(&items, &items[0], &libraries).is_empty());
        Ok(())
    }

    fn shared(root: &Root, file: &str, id: &str) -> Result<()> {
        fs::write(root.dir("client/mods")?.child(file)?, file.as_bytes())?;
        write_json(
            &root
                .dir("client/minecraft-core-manifests")?
                .child(&format!("{file}.json"))?,
            &json!({"projectId":id,"versionId":"previous","versionNumber":"1","name":file}),
        )
    }
    #[test]
    fn requirements_are_grouped_by_version_and_apply_only_to_the_missing_side() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = Root::open(temp.path())?;
        let root = base.dir("server")?;
        let web = Web::new(&base)?;
        let job = Job::default();
        Server {
            version: Some("1.21.1".into()),
            loader: Some("fabric".into()),
            loader_version: Some("0.16.14".into()),
            ..Default::default()
        }
        .save(&root)?;
        let rt = target(&root)?;
        seed(&root, "sky.jar", "sky")?;
        seed(&root, "rock.jar", "rock")?;
        shared(&root, "sky.jar", "sky")?;
        shared(&root, "old.jar", "update")?;
        let catalog = |id: &str, version: &str| -> Result<Release> {
            let mut release = cached(&base)?;
            release.project = id.to_string();
            release.id = version.to_string();
            if id != "update" {
                release.dependencies.push(catalog::Dependency {
                    project_id: Some("update".into()),
                    version_id: Some("new".into()),
                    dependency_type: "required".into(),
                    file_name: None,
                });
            }
            Ok(release)
        };
        let report = Report::analyze(&root, listing(&root, &job)?, &rt, &job, catalog)?;
        assert_eq!(report.groups.len(), 2);
        let needed = report
            .groups
            .iter()
            .position(|v| v.problem == Problem::Missing)
            .unwrap();
        assert_eq!(report.groups[needed].locations, [Location::Mods]);
        assert_eq!(report.groups[needed].affected.len(), 2);
        assert!(report.groups.iter().any(|v| v.problem == Problem::Mismatch));
        let review = report.review()?;
        assert_eq!(
            review,
            Report::analyze(&root, listing(&root, &job)?, &rt, &job, catalog)?.review()?
        );
        let mut copy = report.clone();
        copy.installed[0].enabled = !copy.installed[0].enabled;
        assert_ne!(review, copy.review()?);
        let mut copy = report.clone();
        copy.groups[needed].locations = vec![Location::Shared];
        assert_ne!(review, copy.review()?);
        let mut copy = report.clone();
        copy.groups[needed].download.as_mut().unwrap().artifact.size = Some(12345678);
        assert_ne!(review, copy.review()?);
        let changed = root.child("mods/rock.jar")?;
        fs::write(&changed, b"edited")?;
        assert!(report.install(&root, &web, None, &job).is_err());
        assert!(!root.child("mods/new.jar")?.exists());
        fs::write(&changed, b"rock.jar")?;
        report.install(&root, &web, Some(needed), &job)?;
        assert!(root.child("mods/new.jar")?.is_file());
        assert!(!root.child("client/mods/new.jar")?.exists());
        assert!(root.child("client/mods/old.jar")?.is_file());
        assert!(report.install(&root, &web, None, &job).is_err());
        Ok(())
    }

    #[test]
    fn an_enabled_exact_copy_takes_precedence_over_an_earlier_disabled_release() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let job = Job::default();
        seed(&root, "first.jar.disabled", "library")?;
        seed(&root, "second.jar", "library")?;
        seed(&root, "third.jar", "sky")?;
        let mut rows = listing(&root, &job)?;
        rows.iter_mut()
            .find(|v| v.file == "second.jar")
            .unwrap()
            .version_id = "current".into();
        let rt = Runtime::new("1.21.1", "fabric", "0.16.14")?;
        let catalog = |id: &str, version: &str| -> Result<Release> {
            let mut release = cached(&root)?;
            release.project = id.to_string();
            release.id = version.to_string();
            if id == "sky" {
                release.dependencies.push(catalog::Dependency {
                    project_id: Some("library".into()),
                    version_id: Some("current".into()),
                    dependency_type: "required".into(),
                    file_name: None,
                });
            }
            Ok(release)
        };
        let result = Report::analyze(&root, rows, &rt, &job, catalog)?;
        assert_eq!(result.checked, 2);
        assert!(result.groups.is_empty());
        Ok(())
    }
    #[test]
    fn manual_jar_dependencies_do_not_infer_a_download_or_upload_a_file() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = Root::open(temp.path())?;
        let rt = Runtime::new("1.21.1", "fabric", "0.16.14")?;
        let job = Job::default();
        seed(&base, "manual.jar", "")?;
        seed(&base, "off.jar.disabled", "")?;
        let mut files = listing(&base, &job)?;
        for v in &mut files {
            if v.enabled {
                v.info.required = vec!["unknown".into(), "other".into()];
            } else {
                v.info.id = "other".into();
            }
        }
        let report = Report::analyze(&base, files, &rt, &job, |_, _| {
            panic!("a manual mod was submitted to the catalog")
        })?;
        assert_eq!((report.checked, report.count, report.affected), (1, 2, 1));
        assert!(report.groups.iter().all(|g| g.download.is_none()));
        assert!(report.groups.iter().any(|g| g.problem == Problem::Disabled));
        Ok(())
    }
}
