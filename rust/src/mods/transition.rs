//! A version change reviews both the server's own mods and the files shared
//! with players. The reviewed changes enter the same journal as the runtime.
use super::*;
use crate::runtime::Runtime;

enum Decision {
    Keep,
    Manual,
    Disable,
    Update(Box<Release>),
}
struct Row {
    item: Item,
    decision: Decision,
}
#[derive(PartialEq, Eq)]
struct Snapshot {
    root: PathBuf,
    config: Option<String>,
    files: BTreeMap<String, (String, Option<String>)>,
}

impl Snapshot {
    fn capture(store: &Store<'_>, job: &Job) -> Result<(Self, Vec<Item>)> {
        ensure!(
            !crate::packs::state::active(store.root, Kind::Server)?,
            "Use Modpack for this server"
        );
        let mut items = vec![];
        let mut files = BTreeMap::new();
        for side in [Location::Mods, Location::Shared] {
            for item in store.list(side, job)? {
                let manifest = store.root.child(&store.manifest(side, &item.file)?)?;
                let key = store.rel(&item)?.to_lowercase();
                ensure!(
                    files
                        .insert(key, (item.sha256.clone(), fingerprint(&manifest)?))
                        .is_none(),
                    "Duplicate mod filename"
                );
                if item.enabled {
                    items.push(item);
                }
            }
        }
        Ok((
            Self {
                root: store.root.path().to_owned(),
                config: fingerprint(&store.root.child(crate::profile::SERVER_CONFIG)?)?,
                files,
            },
            items,
        ))
    }
}

#[cfg(feature = "desktop")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    Keep,
    Manual,
    Disable,
    Update,
    Add,
}

#[cfg(feature = "desktop")]
pub(crate) struct Change {
    pub name: String,
    pub file: String,
    pub version: String,
    pub project: Option<String>,
    pub location: Location,
    pub effect: Effect,
    pub target: Option<(String, String)>,
}

pub struct Transition {
    target: Runtime,
    snapshot: Snapshot,
    rows: Vec<Row>,
    required: Vec<(Location, Release)>,
}
// A local JAR can have an in-game ID in a legacy manifest. Only offer project
// links, watches and a version lookup for a catalog identity.
fn catalog_identity(item: &Item) -> bool {
    let id = &item.project_id;
    !id.is_empty()
        && (!item.version_id.is_empty()
            || ((8..=9).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric())))
}
impl Transition {
    pub fn review(root: &Root, target: &Runtime, web: &Web, job: &Job) -> Result<Self> {
        let web = &web.for_job(job);
        Self::build(root, target, web, job, |id| {
            catalog::versions(
                web,
                id,
                "mod",
                &target.minecraft_version,
                &target.loader_family,
            )
        })
    }
    fn build(
        root: &Root,
        target: &Runtime,
        web: &Web,
        job: &Job,
        mut lookup: impl FnMut(&str) -> Result<Vec<Release>>,
    ) -> Result<Self> {
        target.validate()?;
        job.check()?;
        let store = Store::new(root, Kind::Server);
        let (snapshot, items) = Snapshot::capture(&store, job)?;
        let mut rows = vec![];
        let mut catalog = BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        let mc = &target.minecraft_version;
        let loader = &target.loader_family;
        // The mod catalog targets a game version and loader family. A change
        // to just the loader build must not silently upgrade either mod set.
        // Keep the full snapshot so external edits still invalidate the review.
        let installed = crate::profile::Server::load(root)?;
        let loader_only = loader != "vanilla"
            && installed.version.as_ref() == Some(mc)
            && installed.loader_name() == loader
            && installed
                .loader_version
                .as_ref()
                .is_some_and(|old| !old.is_empty() && old != &target.loader_version);
        let total = items.len() as u64;
        for (index, item) in items.into_iter().enumerate() {
            job.check()?;
            job.report(format!("Checking {}", item.name), index as u64, total);
            let id = &item.project_id;
            let manual = !catalog_identity(&item);
            let decision = if loader_only {
                Decision::Keep
            } else if loader == "vanilla" {
                Decision::Disable
            } else if manual {
                Decision::Manual
            } else {
                ensure!(
                    seen.insert((item.location, id.clone())),
                    "Two copies of {} are enabled in {}",
                    item.name,
                    item.location.title()
                );
                if !catalog.contains_key(id) {
                    let choices =
                        lookup(id).with_context(|| format!("Could not check {}", item.name))?;
                    for choice in &choices {
                        choice.validate()?;
                        ensure!(
                            choice.kind == "mod"
                                && choice.project == *id
                                && choice.supports(mc, loader),
                            "Unexpected catalog result for {}",
                            item.name
                        );
                    }
                    let selected = choices
                        .iter()
                        .filter(|v| v.supports_runtime(target))
                        .min_by_key(|v| v.channel != "release")
                        .cloned();
                    catalog.insert(id.clone(), selected);
                }
                match &catalog[id] {
                    Some(version)
                        if version.id == item.version_id
                            || (item.version_id.is_empty()
                                && item.version == version.number
                                && item.file.eq_ignore_ascii_case(&version.file)) =>
                    {
                        Decision::Keep
                    }
                    Some(version) => Decision::Update(Box::new(version.clone())),
                    None => Decision::Disable,
                }
            };
            rows.push(Row { item, decision });
        }
        let mut result = Self {
            target: target.clone(),
            snapshot,
            rows,
            required: vec![],
        };
        for side in [Location::Mods, Location::Shared] {
            result.resolve(&store, side, web, job)?;
        }
        Ok(result)
    }
    fn resolve(&mut self, store: &Store<'_>, side: Location, web: &Web, job: &Job) -> Result<()> {
        let mut planned = vec![];
        let mut names = std::collections::HashSet::new();
        let mut updates = vec![];
        for row in self.rows.iter().filter(|row| row.item.location == side) {
            let item = &row.item;
            let version = match &row.decision {
                Decision::Disable => continue,
                Decision::Update(v) => {
                    if item.file != v.file {
                        self.unused(store, side, &v.file)?;
                    }
                    updates.push(v);
                    (v.file.clone(), v.id.clone())
                }
                _ => (item.file.clone(), item.version_id.clone()),
            };
            ensure!(
                names.insert(version.0.to_lowercase()),
                "Two mods would use {}",
                version.0
            );
            if !item.project_id.is_empty() {
                planned.push((item.project_id.clone(), version.1));
            }
        }
        for release in updates {
            let deps = catalog::dependencies(
                web,
                release,
                &planned,
                &self.target.minecraft_version,
                &self.target.loader_family,
                job,
            )?;
            ensure!(
                deps.conflicts.is_empty(),
                "{} has conflicts with {}",
                release.name,
                deps.conflicts.join(", ")
            );
            for dependency in deps.required {
                ensure!(
                    dependency.supports_runtime(&self.target),
                    "{} requires a different version of Fabric Loader or Java",
                    dependency.name
                );
                ensure!(
                    !self.rows.iter().any(|r| r.item.location == side
                        && r.item.project_id == dependency.project
                        && matches!(r.decision, Decision::Disable)),
                    "{} needs a mod that would be disabled",
                    release.name
                );
                self.unused(store, side, &dependency.file)?;
                ensure!(
                    names.insert(dependency.file.to_lowercase()),
                    "Two mods would use {}",
                    dependency.file
                );
                planned.push((dependency.project.clone(), dependency.id.clone()));
                self.required.push((side, dependency));
            }
        }
        Ok(())
    }
    fn unused(&self, store: &Store<'_>, side: Location, file: &str) -> Result<()> {
        let dest = format!("{}/{}", store.dir(side)?, file);
        ensure!(
            !self.snapshot.files.contains_key(&dest.to_lowercase())
                && !self
                    .snapshot
                    .files
                    .contains_key(&format!("{}.disabled", dest.to_lowercase())),
            "{file} is already installed in {}",
            side.title()
        );
        Ok(())
    }
    pub fn summary(&self) -> String {
        let mut lines = vec![];
        let mut kept = 0;
        for Row { item, decision } in &self.rows {
            let message = match decision {
                Decision::Keep => {
                    kept += 1;
                    continue;
                }
                Decision::Manual => format!("Check manually · {}", item.file),
                Decision::Disable => format!("Disable · {}", item.file),
                Decision::Update(v) => format!("{} → {}", item.file, v.file),
            };
            lines.push(format!("{} · {message}", item.location.title()));
        }
        for (side, release) in &self.required {
            lines.push(format!("{} · Add {}", side.title(), release.file));
        }
        if kept != 0 {
            lines.push(format!("{kept} files unchanged"));
        }
        lines.join("\n")
    }
    /// Keep the exact reviewed decisions for the native results and the
    /// completion receipt, including shared files and new dependencies.
    #[cfg(feature = "desktop")]
    pub(crate) fn changes(&self) -> Vec<Change> {
        let mut result = Vec::with_capacity(self.rows.len() + self.required.len());
        for Row { item, decision } in &self.rows {
            let (effect, target) = match decision {
                Decision::Keep => (Effect::Keep, None),
                Decision::Disable => (Effect::Disable, None),
                Decision::Manual => (Effect::Manual, None),
                Decision::Update(new) => {
                    (Effect::Update, Some((new.number.clone(), new.file.clone())))
                }
            };
            result.push(Change {
                name: if item.name.is_empty() {
                    item.file.clone()
                } else {
                    item.name.clone()
                },
                file: item.file.clone(),
                version: item.version.clone(),
                project: (catalog_identity(item) && crate::net::segment(&item.project_id).is_ok())
                    .then(|| item.project_id.clone()),
                location: item.location,
                effect,
                target,
            });
        }
        for (location, dependency) in &self.required {
            result.push(Change {
                name: dependency.name.clone(),
                file: dependency.file.clone(),
                version: String::new(),
                project: Some(dependency.project.clone()),
                location: *location,
                effect: Effect::Add,
                target: Some((dependency.number.clone(), dependency.file.clone())),
            });
        }
        result
    }
    pub fn results(&self) -> Vec<Value> {
        self.rows.iter().map(|Row{item,decision}|{
            let latest=match decision{
                Decision::Update(release)=>Some(release.number.as_str()),
                Decision::Keep=>Some(item.version.as_str()),
                _=>None
            };
            json!({"fileName":item.file,"displayName":item.name,"currentVersion":item.version,"projectId":item.project_id,
                "compatible":!matches!(decision,Decision::Disable),"latestVersion":latest,"manual":matches!(decision,Decision::Manual),
                "location":if item.location==Location::Mods{"server"}else{"client"}})
        }).collect()
    }
    pub(crate) fn validate(&self, root: &Root, target: &Runtime, job: &Job) -> Result<()> {
        job.check()?;
        ensure!(
            &self.target == target,
            "The selected runtime changed. Check compatibility again."
        );
        let store = Store::new(root, Kind::Server);
        ensure!(
            Snapshot::capture(&store, job)?.0 == self.snapshot,
            "The server or its mods changed. Check compatibility again."
        );
        Ok(())
    }
    pub(crate) fn stage(
        &self,
        batch: &mut Batch,
        root: &Root,
        target: &Runtime,
        web: &Web,
        job: &Job,
    ) -> Result<()> {
        job.check()?;
        ensure!(
            target == &self.target && root.path() == self.snapshot.root,
            "Review the selected server version again"
        );
        let temp = tempfile::tempdir()?;
        let stage = Root::open(temp.path())?;
        let updates = self
            .rows
            .iter()
            .filter_map(|r| match &r.decision {
                Decision::Update(v) => Some((r.item.location, v.as_ref(), Some(&r.item))),
                _ => None,
            })
            .chain(self.required.iter().map(|(side, v)| (*side, v, None)))
            .collect::<Vec<_>>();
        let downloads = updates
            .iter()
            .map(|(_, v, _)| (v.file.clone(), v.artifact.clone()))
            .collect::<Vec<_>>();
        web.download_many(&stage, &downloads, job)?;
        self.validate(root, target, job)?;
        let store = Store::new(root, Kind::Server);
        let writer = store.writer(job)?;
        let mut disabled = vec![];
        for Row { item, decision } in &self.rows {
            job.check()?;
            if matches!(decision, Decision::Disable) {
                let old = writer.verify(item)?;
                let new = format!("{old}.disabled");
                ensure!(
                    !root.child(&new)?.try_exists()?,
                    "{} already has a disabled copy",
                    item.file
                );
                batch.copy(&new, &root.child(&old)?)?;
                batch.remove(&old)?;
                disabled.push(item.file.clone());
            }
        }
        store.extend_disabled(batch, &disabled)?;
        let mut retired = replacements::Replacements::default();
        for (side, version, item) in updates {
            job.check()?;
            let installed = writer.add(
                batch,
                side,
                &stage.child(&version.file)?,
                Some(version),
                item,
                false,
            )?;
            if let Some(old) = item {
                retired.record(old, &installed);
            }
        }
        retired.stage(root, batch)
    }
}

#[cfg(test)]
mod tests;
