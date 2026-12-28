//! Client-only updates. The host's shared files and the player's own
//! Modrinth releases have separate sources of truth and one file transaction.
use super::*;
use crate::runtime::Runtime;

#[derive(Clone)]
pub struct Review {
    pub target: Runtime,
    pub updates: Vec<(Item, Release)>,
    pub incompatible: Vec<Item>,
    pub compatible: Vec<Item>,
    pub unknown: Vec<Item>,
    pub errors: Vec<(Item, String)>,
    folder: PathBuf,
}

fn reserved(offer: &[Value]) -> std::collections::HashSet<String> {
    offer
        .iter()
        .filter_map(|v| v["fileName"].as_str().map(str::to_lowercase))
        .collect()
}

impl Review {
    #[cfg(feature = "desktop")]
    pub(crate) fn personal_files(root: &Root, offered: &[Value], job: &Job) -> Result<Vec<Item>> {
        // Play verifies shared files separately. Apply the same eligibility
        // rules as build() before opening another JAR or reading its manifest.
        let store = Store::new(root, Kind::Client);
        let claimed = reserved(offered);
        store.list_matching(
            Location::Mods,
            job,
            |_, path| sha256(path),
            store.client_pack()?.as_ref(),
            |file, managed| {
                !managed && !file.ends_with(".disabled") && !claimed.contains(&file.to_lowercase())
            },
        )
    }
    pub fn check(
        root: &Root,
        target: &Runtime,
        items: &[Item],
        offered: &[Value],
        web: &Web,
        job: &Job,
    ) -> Result<Self> {
        let web = &web.for_job(job);
        Self::build(root, target, items, offered, job, |id| {
            pins::versions(
                web,
                items,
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
        items: &[Item],
        offered: &[Value],
        job: &Job,
        mut lookup: impl FnMut(&str) -> Result<Vec<Release>>,
    ) -> Result<Self> {
        target.validate()?;
        ensure!(
            !crate::packs::state::active(root, Kind::Client)?,
            "Use the matching client pack"
        );
        let offered = reserved(offered);
        let duplicates = duplicates(items);
        let ignored = ignored(root)?;
        let eligible = |item: &Item| {
            item.location == Location::Mods
                && !item.managed
                && item.enabled
                && !offered.contains(&item.file.to_lowercase())
        };
        let count = items
            .iter()
            .filter(|item| eligible(item) && !item.project_id.is_empty())
            .map(|item| &item.project_id)
            .collect::<std::collections::HashSet<_>>()
            .len() as u64;
        let mut checked = BTreeMap::new();
        let mut pins = pins::Pins::default();
        let mut offers = vec![None; items.len()];
        let mut result = Self {
            target: target.clone(),
            folder: root.path().to_owned(),
            updates: vec![],
            incompatible: vec![],
            compatible: vec![],
            unknown: vec![],
            errors: vec![],
        };
        for (index, item) in items.iter().enumerate() {
            job.check()?;
            if !eligible(item) {
                continue;
            }
            if duplicates.contains_key(&index) {
                result.errors.push((
                    item.clone(),
                    "Choose one copy in Content before updating.".into(),
                ));
                continue;
            }
            let id = &item.project_id;
            if id.is_empty() {
                result.unknown.push(item.clone());
                continue;
            }
            let done = checked.len() as u64;
            let choices = checked.entry(id).or_insert_with(|| {
                job.catalog_step(format!("Checking {}", item.name), done, count);
                lookup(id).and_then(|mut files| {
                    for release in &files {
                        release.validate()?;
                        ensure!(
                            release.project == *id
                                && release.kind == "mod"
                                && release
                                    .supports(&target.minecraft_version, &target.loader_family),
                            "Catalog returned a different mod or target"
                        );
                    }
                    files.retain(|file| file.supports_runtime(target));
                    Ok(files)
                })
            });
            job.check()?;
            let files = match choices {
                Ok(files) => files,
                Err(error) => {
                    // An unavailable catalog is not evidence of incompatibility.
                    result
                        .errors
                        .push((item.clone(), crate::diagnostics::scrub(&error.to_string())));
                    continue;
                }
            };
            let Some(newest) = files.first() else {
                result.incompatible.push(item.clone());
                continue;
            };
            let exact = files.iter().find(|v| {
                v.id == item.version_id
                    || item.version_id.is_empty()
                        && v.number == item.version
                        && v.file.eq_ignore_ascii_case(&item.file)
            });
            pins.history(id, files);
            let keep = exact.is_some_and(|v| {
                v.id == newest.id || !v.published.is_empty() && v.published >= newest.published
            }) || ignored_update(&ignored, &item.file, &newest.id, &newest.number);
            pins.observe(item, files, exact, !keep, &ignored);
            if keep {
                result.compatible.push(item.clone());
            } else {
                offers[index] = Some(newest.clone());
            }
        }
        let pending = offers.iter().map(Option::is_some).collect::<Vec<_>>();
        pins.finish(items, &mut offers, job)?;
        job.catalog_step("Checked for updates".into(), count, count);
        for ((item, offer), candidate) in items.iter().zip(offers).zip(pending) {
            if let Some(file) = offer.filter(|v| pins.allows(item.location, v)) {
                result.updates.push((item.clone(), file));
            } else if candidate {
                result.compatible.push(item.clone());
            }
        }
        Ok(result)
    }

    fn verify<'a>(
        &self,
        root: &Root,
        target: &Runtime,
        offered: &[Value],
        items: impl Iterator<Item = &'a Item>,
        job: &Job,
    ) -> Result<()> {
        ensure!(
            self.folder == root.path()
                && self.target == *target
                && !crate::packs::state::active(root, Kind::Client)?,
            "The host requirement changed. Refresh first."
        );
        let claimed = reserved(offered);
        let now = Store::new(root, Kind::Client).list(Location::Mods, job)?;
        for original in items {
            ensure!(
                !claimed.contains(&original.file.to_lowercase())
                    && now.iter().any(|v| v.file == original.file
                        && v.sha256 == original.sha256
                        && v.enabled
                        && !v.managed
                        && v.project_id == original.project_id
                        && v.version_id == original.version_id),
                "{} changed. Refresh the mod list first.",
                original.file
            );
        }
        Ok(())
    }

    pub fn propose(
        &self,
        root: &Root,
        target: &Runtime,
        offered: &[Value],
        web: &Web,
        job: &Job,
    ) -> Result<Proposal> {
        self.verify(
            root,
            target,
            offered,
            self.updates.iter().map(|(item, _)| item),
            job,
        )?;
        let requests = self
            .updates
            .iter()
            .map(|(_, release)| Request {
                release: release.clone(),
                mc: target.minecraft_version.clone(),
                loader: target.loader_family.clone(),
                target: vec![Location::Mods],
                optional: vec![],
            })
            .collect::<Vec<_>>();
        let plan = Store::new(root, Kind::Client).propose_updates(web, &requests, job)?;
        ensure!(
            plan.dependency_replacements.is_empty(),
            "Review the dependency changes in Content before updating."
        );
        let names = reserved(offered);
        for group in &plan.groups {
            let old = group
                .replace
                .as_ref()
                .context("The installed mod changed. Review the updates again.")?;
            ensure!(
                self.updates.iter().any(|(item, to)| item.file == old.file
                    && item.sha256 == old.sha256
                    && old.enabled
                    && old.version_id == item.version_id
                    && group
                        .files
                        .first()
                        .is_some_and(|new| to.id == new.id && to.project == new.project)),
                "The installed mod changed. Review the updates again."
            );
            for file in &group.files {
                ensure!(
                    !names.contains(&file.file.to_lowercase()),
                    "{} is provided by the host. Refresh the mod list first.",
                    file.file
                );
            }
        }
        Ok(plan)
    }

    pub fn disable(
        &self,
        root: &Root,
        target: &Runtime,
        offered: &[Value],
        job: &Job,
    ) -> Result<()> {
        self.verify(root, target, offered, self.incompatible.iter(), job)?;
        Store::new(root, Kind::Client).edit_many(&self.incompatible, Edit::Toggle, job)
    }
}

#[cfg(all(test, feature = "desktop"))]
impl Review {
    pub(crate) fn example(root: &Root, target: Runtime) -> Self {
        let item = |name: &str| Item {
            installation: Default::default(),
            matched: false,
            name: name.into(),
            file: format!("{name}.jar"),
            project_id: String::new(),
            version: "1.0".into(),
            version_id: String::new(),
            enabled: true,
            location: Location::Mods,
            info: Metadata::default(),
            managed: false,
            sha256: "a".repeat(64),
            bytes: 1,
        };
        Self {
            target,
            updates: vec![(
                item("Blue Skies"),
                Release {
                    number: "2.0".into(),
                    ..Default::default()
                },
            )],
            incompatible: vec![item("Iron Tools")],
            compatible: vec![item("Core Library")],
            unknown: vec![item("My Mod")],
            errors: vec![],
            folder: root.path().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{cached, seed};
    use super::*;

    #[cfg(feature = "desktop")]
    #[test]
    fn personal_update_check_never_reopens_host_or_disabled_manifests() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let job = Job::default();
        seed(&root, "mine.jar", "mine")?;
        let host = [json!({"fileName":"HOST.jar"})];
        for filename in ["host.jar", "off.jar.disabled", "retired.jar"] {
            seed(&root, filename, "irrelevant")?;
            let name = filename.trim_end_matches(".disabled");
            // Fail if a scan attempts to read any excluded manifest.
            fs::write(
                root.child(&format!("minecraft-core-manifests/{name}.json"))?,
                b"{",
            )?;
        }
        crate::storage::write_json(
            &root.child(".minecraft-core-synced-mods.json")?,
            &json!({"retired.jar":sha256(&root.child("mods/retired.jar")?)?}),
        )?;
        let entries = Review::personal_files(&root, &host, &job)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file, "mine.jar");
        assert_eq!(entries[0].sha256, sha256(&root.child("mods/mine.jar")?)?);
        assert!(Review::personal_files(&root, &[], &job).is_err());
        assert!(
            Store::new(&root, Kind::Client)
                .list(Location::Mods, &job)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn a_local_mod_can_hold_its_library_back_without_adding_a_second_offer() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let job = Job::default();
        let target = Runtime::new("1.21.1", "fabric", "0.16.14")?;
        seed(&root, "core.jar", "library")?;
        seed(&root, "world.jar", "world")?;
        let mut items = Store::new(&root, Kind::Client).list(Location::Mods, &job)?;
        let base = cached(&root)?;
        for fresh in [false, true] {
            if fresh {
                for item in &mut items {
                    item.version_id = format!("{}2", item.project_id);
                }
                items.reverse();
            }
            let review = Review::build(&root, &target, &items, &[], &job, |id| {
                let pinned = catalog::Dependency {
                    project_id: Some("library".into()),
                    version_id: Some("library2".into()),
                    dependency_type: "required".into(),
                    ..Default::default()
                };
                Ok(vec![Release {
                    project: id.into(),
                    id: if id == "world" { "world2" } else { "library3" }.into(),
                    dependencies: if id == "world" { vec![pinned] } else { vec![] },
                    ..base.clone()
                }])
            })?;
            assert!(review.errors.is_empty());
            assert_eq!(review.updates.len(), usize::from(!fresh));
            assert!(review.updates.iter().all(|(_, v)| v.project == "world"));
            assert_eq!(review.updates.len() + review.compatible.len(), 2);
        }
        Ok(())
    }

    #[test]
    fn pinned_host_and_local_mod_updates_revalidate_the_same_changes_before_commit() -> Result<()> {
        use crate::management::{Management, Session, changes, offered_mods, required_runtime};
        let temp = tempfile::tempdir()?;
        let base = Root::open(temp.path())?;
        let host_dir = base.dir("host")?;
        let root = base.dir("client")?;
        crate::profile::Server {
            version: Some("1.21.1".into()),
            loader: Some("fabric".into()),
            loader_version: Some("0.16.14".into()),
            ..Default::default()
        }
        .save(&host_dir)?;
        let shared = host_dir.dir("client/mods")?.child("library.jar")?;
        fs::write(&shared, b"original")?;
        let server = Management::start(
            &base.dir("profile")?,
            &host_dir,
            "server",
            "127.0.0.1:0".parse()?,
        )?;
        let client = Session::register(&server.invite("127.0.0.1")?, "guest", "Test Client")?;
        seed(&root, "old.jar", "update")?;
        let web = Web::new(&base)?;
        use crate::job::downloads::{Origin, Tracker};
        let activity = Tracker::default();
        let mut job = Job::observed();
        job.watch_downloads(activity.clone());
        let info = client.info()?;
        let target = required_runtime(&info)?;
        let offer = offered_mods(&info)?;
        let diff = changes(&root, "mods", offer, &[], &job)?;
        assert_eq!(diff.missing, ["library.jar"]);
        let items = Store::new(&root, Kind::Client).list(Location::Mods, &job)?;
        let review = Review::build(&root, &target, &items, offer, &job, |_| {
            Ok(vec![cached(&base)?])
        })?;
        assert_eq!(review.updates.len(), 1);
        fs::write(&shared, b"updated version")?;
        assert!(
            client
                .sync_with_updates(&root, offer, &diff, None, Some((&web, &review)), &job)
                .is_err()
        );
        assert!(root.child("mods/old.jar")?.is_file());
        assert!(!root.child("mods/new.jar")?.exists() && !root.child("mods/library.jar")?.exists());
        let refreshed = client.info()?;
        let offer = offered_mods(&refreshed)?;
        client.sync_with_updates(&root, offer, &diff, None, Some((&web, &review)), &job)?;
        let downloads = activity.entries();
        assert_eq!(downloads.len(), 2);
        assert_eq!(downloads[0].name.as_ref(), "library.jar");
        assert_eq!(downloads[0].origin, Origin::Server);
        assert_eq!(downloads[0].bytes, b"updated version".len() as u64);
        assert_eq!(downloads[1].name.as_ref(), "new.jar");
        assert_eq!(downloads[1].origin, Origin::Cache);
        assert!(!root.child("mods/old.jar")?.exists());
        assert!(root.child("mods/new.jar")?.is_file());
        assert_eq!(
            fs::read(root.child("mods/library.jar")?)?,
            b"updated version"
        );
        let ownership: Value =
            crate::storage::read_json(&root.child(".minecraft-core-synced-mods.json")?)?;
        assert_eq!(ownership.as_object().unwrap().len(), 1);
        assert!(ownership["library.jar"].is_string());
        assert!(changes(&root, "mods", offer, &[], &job)?.ready());
        Ok(())
    }

    #[test]
    fn sync_and_client_updates_share_a_commit_and_never_adopt_a_host_file() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = Root::open(temp.path())?;
        let root = base.dir("game")?;
        let web = Web::new(&base)?;
        let rt = Runtime::new("1.21.1", "fabric", "0.16.14")?;
        let job = Job::default();
        let store = Store::new(&root, Kind::Client);
        for (file, id) in [
            ("old.jar", "update"),
            ("broken.jar", "missing"),
            ("personal.jar", ""),
            ("offline.jar", "offline"),
            ("host.jar", "host"),
            ("claimed.jar", "claimed"),
            ("disabled.jar.disabled", "off"),
        ] {
            seed(&root, file, id)?;
        }
        crate::storage::write_json(
            &root.child(".minecraft-core-synced-mods.json")?,
            &json!({"claimed.jar":"6".repeat(64)}),
        )?;
        let offer = vec![json!({"fileName":"HOST.jar"})];
        let items = store.list(Location::Mods, &job)?;
        let mut asked = Vec::new();
        let review = Review::build(&root, &rt, &items, &offer, &job, |id| {
            asked.push(id.to_string());
            match id {
                "update" => Ok(vec![cached(&base)?]),
                "missing" => Ok(vec![]),
                _ => anyhow::bail!("Offline"),
            }
        })?;
        asked.sort();
        assert_eq!(asked, ["missing", "offline", "update"]);
        assert_eq!(review.updates.len(), 1);
        assert_eq!(review.incompatible.len(), 1);
        assert_eq!(review.unknown.len(), 1);
        assert_eq!(review.errors.len(), 1);
        let another = Runtime::new("1.21.2", "fabric", "0.16.14")?;
        assert!(review.propose(&root, &another, &offer, &web, &job).is_err());
        assert!(
            review
                .propose(&root, &rt, &[json!({"fileName":"new.jar"})], &web, &job)
                .is_err()
        );
        let proposal = review.propose(&root, &rt, &offer, &web, &job)?;
        {
            let mut batch = Batch::start(&root)?;
            batch.put("mods/host-new.jar", b"host")?;
            store.stage(&web, &proposal, &mut batch, &job)?;
            assert!(!root.child("mods/new.jar")?.exists());
            let cancelled = Job::default();
            cancelled.cancel();
            assert!(batch.commit(&cancelled).is_err());
        }
        assert!(root.child("mods/old.jar")?.is_file());
        assert!(!root.child("mods/host-new.jar")?.exists());
        assert!(!root.child("mods/new.jar")?.exists());
        let mut batch = Batch::start(&root)?;
        batch.put("mods/host-new.jar", b"host")?;
        store.stage(&web, &proposal, &mut batch, &job)?;
        batch.commit(&job)?;
        assert!(!root.child("mods/old.jar")?.exists());
        assert!(
            root.child("mods/new.jar")?.is_file() && root.child("mods/host-new.jar")?.is_file()
        );
        assert!(review.propose(&root, &rt, &offer, &web, &job).is_err());
        review.disable(&root, &rt, &offer, &job)?;
        assert!(root.child("mods/broken.jar.disabled")?.is_file());
        for file in [
            "claimed.jar",
            "personal.jar",
            "offline.jar",
            "host.jar",
            "disabled.jar.disabled",
        ] {
            assert!(root.child(&format!("mods/{file}"))?.is_file());
        }
        Ok(())
    }
}
