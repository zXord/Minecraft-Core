use super::*;

pub fn rollback(root: &Root, name: &str, job: &Job) -> Result<Option<Backup>> {
    Ok(restore(root, name, None, false, None, job)?.backup.take())
}

pub fn rollback_verified(
    root: &Root,
    name: &str,
    web: &Web,
    running: bool,
    job: &Job,
) -> Result<Installation> {
    restore(root, name, Some(web), running, None, job)
}

fn restore(
    root: &Root,
    name: &str,
    web: Option<&Web>,
    running: bool,
    expected: Option<&str>,
    job: &Job,
) -> Result<Installation> {
    validate_folder(root)?;
    let point = backup::list(root)?
        .into_iter()
        .find(|b| b.name == name && b.trigger == "pre-update")
        .context("Missing restore point")?;
    if web.is_some() {
        Space::estimate(root, point.size, true, job)?.check()?;
    }
    backup::restore_with(
        root,
        &point.name,
        Scope::Full,
        job,
        backup::Review::Rollback(expected),
        |mut batch, staging, previous| {
            let extracted = &Root::open(staging.path())?;
            let _settings = root.guard(".minecraft-core-settings.lock")?;
            let current = Server::load(root)?;
            let mut settings = Server::load(extracted)?;
            settings.validate()?;
            let prior = state::read(extracted, Kind::Server)?;
            let revision = current
                .content_revision
                .max(settings.content_revision)
                .max(prior.as_ref().map_or(0, |pack| pack.revision))
                .checked_add(1)
                .context("Revision overflow")?;
            settings.content_revision = revision;
            // A restore point can restrict sharing, never grant it on the owner's behalf.
            settings.allow_server_downloads &=
                current.stamp.is_some() && current.allow_server_downloads;
            batch.json(SERVER_CONFIG, &settings)?;
            let managed = extracted.child(install::MANAGED)?;
            if managed.try_exists()? {
                let mut restored: serde_json::Value = storage::read_json(&managed)?;
                ensure!(
                    restored.is_object(),
                    "Invalid server metadata in the restore point"
                );
                restored["contentRevision"] = revision.into();
                batch.json(install::MANAGED, &restored)?;
            } else {
                batch.remove(install::MANAGED)?;
            }
            let (title, version) = prior
                .as_ref()
                .map_or(("Unmanaged server", ""), |installed| {
                    (installed.title(), installed.version())
                });
            state::Audit {
                action: "Rollback",
                title,
                version,
                point: Some(&point.name),
                safety: previous.as_ref().map(|v| v.name.as_str()),
                revision,
                runtime: prior.as_ref().map(|pack| &pack.runtime),
            }
            .append(&mut batch, root)?;
            let runtime = if web.is_some() {
                let runtime = install::verify_runtime(extracted, job)?;
                if let Some(pack) = &prior {
                    ensure!(
                        runtime.as_ref() == Some(&pack.runtime),
                        "The restore point is missing the exact server runtime"
                    );
                }
                if runtime.is_some() {
                    ensure!(
                        install::eula_accepted(extracted)?,
                        "The saved server has no accepted Minecraft EULA"
                    );
                }
                runtime
            } else {
                None
            };
            backup::release_extraction(root, staging, job)?;
            let mut result = if let (Some(web), Some(rt)) = (web, runtime) {
                let java = install::ensure_java(root, rt.java_major, web, job)?;
                let result = batch.publish_prepared(
                    job,
                    true,
                    |dir| health::prepare_world(dir, &java, &rt, job),
                    |dir, lease| health::validate(dir, &java, &rt, lease, running, job),
                )?;
                install::finish_java(root, &java, job);
                job.report(backup::FINISHING_RESTORE, 0, 0);
                result
            } else {
                // A restore point from before the first managed install may
                // contain only files. Never guess a runtime or launch a JAR.
                batch.commit_final(job, backup::FINISHING_RESTORE)?;
                Installation::default()
            };
            result.backup = previous;
            Ok(result)
        },
    )
}

pub struct RestorePoint {
    pub name: String,
    pub world: bool,
    pub revision: Option<u64>,
    pub runtime: Option<Runtime>,
    root: Root,
    hash: String,
    settings: Option<String>,
    managed: Option<String>,
}
impl RestorePoint {
    pub fn inspect(root: &Root, name: &str, job: &Job) -> Result<Self> {
        validate_folder(root)?;
        job.pack_step(crate::job::PackStep::Restore);
        let (path, hash) = backup::point(root, name)?;
        job.check()?;
        ensure!(
            backup::archive_digest(&mut fs::File::open(&path)?, job)? == hash,
            "Restore point checksum mismatch"
        );
        backup::verify_snapshot(root, name, &path, job)?;
        let files = archive::inspect(&path, job)?;
        let mut bytes = 0_u64;
        let mut world = false;
        for entry in files {
            job.check()?;
            world |= entry.path.ends_with("/level.dat");
            bytes = bytes.saturating_add(entry.size);
        }
        // One extraction plus a staged replacement before publishing.
        Space::estimate(root, bytes.saturating_mul(2), true, job)?.check()?;
        let data: serde_json::Value = archive::member(&path, install::MANAGED, 8 << 20)?
            .map(|v| serde_json::from_slice(&v))
            .transpose()?
            .unwrap_or_default();
        let runtime = data
            .get("runtime")
            .filter(|v| !v.is_null())
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?;
        let revision = data["contentRevision"].as_u64();
        Ok(Self {
            name: name.into(),
            world,
            revision,
            runtime,
            root: root.clone(),
            hash,
            settings: fingerprint(&root.child(SERVER_CONFIG)?)?,
            managed: fingerprint(&root.child(install::MANAGED)?)?,
        })
    }
    pub fn verify(&self, root: &Root) -> Result<()> {
        let (_, hash) = backup::point(root, &self.name)?;
        ensure!(
            root == &self.root
                && hash == self.hash
                && self.settings == fingerprint(&root.child(SERVER_CONFIG)?)?
                && self.managed == fingerprint(&root.child(install::MANAGED)?)?,
            "The server or its restore point changed. Review again."
        );
        Ok(())
    }
    pub fn install(&self, web: &Web, running: bool, job: &Job) -> Result<Installation> {
        self.verify(&self.root)?;
        restore(
            &self.root,
            &self.name,
            Some(web),
            running,
            Some(&self.hash),
            job,
        )
    }
}
