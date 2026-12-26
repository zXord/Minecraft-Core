//! The runtime and new archive members use distinct destinations. Stage
//! them concurrently under one exclusive lease. Join every writer and
//! verify the original review before publication or world validation.
use super::*;
use crate::transaction::RuntimeLease;

#[derive(Default)]
pub(super) struct Setup {
    pub(super) server: Option<install::Prepared>,
    pub(super) java: Option<std::path::PathBuf>,
}

/// Fresh client packs can have both remote mods and thousands of overrides.
/// Once the mods are verified, start staging the whole set immediately.
/// Only the main thread writes the journal. Both workers must finish before
/// its destinations can be rechecked or published.
fn stage_client(
    batch: &mut Batch,
    job: &Job,
    runtime: impl Fn(&RuntimeLease, &Job) -> Result<Setup> + Sync,
    files: impl FnOnce(&mut Batch, &Job) -> Result<()>,
) -> Result<Setup> {
    let lease = batch.runtime_lease()?;
    let prepared = std::sync::OnceLock::new();
    job.prepare_files(
        "Preparing Minecraft",
        1,
        |task, _| {
            prepared
                .set(runtime(&lease, task)?)
                .map_err(|_| anyhow::anyhow!("Repeated runtime setup"))
        },
        |task| files(batch, task),
    )?;
    prepared.into_inner().context("Incomplete runtime setup")
}

impl Review {
    fn prepare_runtime(&self, lease: &RuntimeLease, web: &Web, job: &Job) -> Result<Setup> {
        let mut setup = Setup::default();
        if self.stage.is_none() {
            return Ok(setup);
        }
        let Content::Pack(installed) = &self.content else {
            return Ok(setup);
        };
        let root = lease.root();
        if self.kind == Kind::Client {
            let id = match self.action {
                Action::Repair => None,
                _ => client::installed(root, &installed.runtime)?,
            };
            let id = match id {
                Some(id) if install::java_path(root, installed.runtime.java_major)?.is_some() => id,
                _ => {
                    let (id, java) = client::install_in_batch(lease, &installed.runtime, web, job)?;
                    setup.java = Some(java);
                    id
                }
            };
            if let Some(version) = &installed.lwjgl {
                let data = client::resolved(root, &id)?;
                client::check_lwjgl(&data, version)?;
            }
        } else {
            if self.action == Action::Repair
                || install::verify_runtime(root, job).ok().flatten().as_ref()
                    != Some(&installed.runtime)
            {
                job.check()?;
                let prepared = install::prepare(root, web, &installed.runtime, job)?;
                ensure!(
                    prepared.runtime == installed.runtime,
                    "The pack specifies a different Java version"
                );
                setup.server = Some(prepared);
            }
            setup.java = Some(install::ensure_java(
                root,
                installed.runtime.java_major,
                web,
                job,
            )?);
        }
        Ok(setup)
    }

    /// Resolve only the fresh client additions left pending at review. Keep
    /// them out of the installed manifest until their exact bytes are known.
    fn fetch_client_files(
        stage: &Stage,
        content: &mut Content,
        web: &Web,
        job: &Job,
    ) -> Result<()> {
        let downloads = &stage.inputs.downloads;
        stage.inputs.fetch(web, &stage.root, job)?;
        // Fetch verifies each published checksum. Record SHA-256 for
        // the transaction, which rechecks it while copying.
        let entries = job.map_files(downloads.len(), "Checking downloaded files", |i| {
            let (path, file) = &downloads[i];
            let key = input::check_path(Kind::Client, path)?;
            let item = Owned {
                path: path.clone(),
                hash: storage::sha256(&stage.root.child(path)?)?,
                bytes: file.size.context("Missing download size")?,
                preserve: false,
                kept_pack_hash: None,
                seed: input::seed(Kind::Client, &key),
            };
            Ok((key, item))
        })?;
        for (key, item) in entries {
            ensure!(
                content.entries_mut().insert(key, item).is_none(),
                "Duplicate pack path"
            );
        }
        Ok(())
    }

    pub(super) fn stage_files(
        &self,
        content: &mut Content,
        batch: &mut Batch,
        resolutions: &Decisions,
        web: &Web,
        job: &Job,
    ) -> Result<Setup> {
        let root = &self.root;
        let mut preserve = self
            .changes
            .preserved
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut put = self
            .changes
            .additions
            .iter()
            .chain(&self.changes.replacements)
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut remove = self.changes.removals.clone();
        let recovery = format!(
            ".minecraft-core-state/previous-settings/{}-{}",
            Utc::now().format("%Y%m%d-%H%M%S"),
            uuid::Uuid::new_v4().simple()
        );
        for (path, decision) in resolutions {
            job.check()?;
            let replacement = content.entries().contains_key(&path.to_lowercase());
            match decision {
                Decision::KeepMine => {
                    preserve.insert(path.clone());
                }
                Decision::UsePack => {
                    // Servers already have a full restore point. On a client
                    // publish the edited originals in the very same transaction
                    // as their replacements, even for manual removal choices.
                    if self.kind == Kind::Client {
                        let before = self
                            .expected
                            .get(path)
                            .and_then(Option::as_deref)
                            .context("Missing original file for recovery")?;
                        batch.copy_checked(
                            &format!("{recovery}/{path}"),
                            &root.child(path)?,
                            None,
                            before,
                        )?;
                    }
                    if replacement {
                        put.insert(path.clone());
                    } else {
                        remove.push(path.clone());
                    }
                }
                Decision::KeepBoth => {
                    ensure!(replacement, "There is no pack copy of {path}");
                    let other = self
                        .alternate(path)
                        .context("No approved alternate for this file")?;
                    let mut entry = content
                        .entries()
                        .get(&path.to_lowercase())
                        .context("Missing file record")?
                        .clone();
                    self.stage
                        .as_ref()
                        .context("Missing staged content")?
                        .copy(batch, &entry, other, None, job)?;
                    entry.path = other.to_owned();
                    ensure!(
                        content
                            .entries_mut()
                            .insert(other.to_lowercase(), entry)
                            .is_none(),
                        "Duplicate pack path"
                    );
                    preserve.insert(path.clone());
                }
            }
        }
        for path in preserve {
            let key = path.to_lowercase();
            if let Some(item) = content.entries_mut().get_mut(&key) {
                if !item.seed
                    && self
                        .previous
                        .as_ref()
                        .and_then(|old| old.entries.get(&key))
                        .and_then(Owned::pack_hash)
                        .is_some()
                {
                    item.kept_pack_hash = Some(item.hash.clone());
                }
                item.preserve = true;
                item.hash = storage::sha256(&root.child(&path)?)?;
                item.bytes = root.child(&path)?.metadata()?.len();
            }
        }
        let removals = remove
            .iter()
            .map(|path| {
                let hash = self
                    .expected
                    .get(path)
                    .and_then(Option::as_deref)
                    .context("Missing removal review")?;
                Ok((path.as_str(), hash, None))
            })
            .collect::<Result<Vec<_>>>()?;
        batch.stage_edits(&removals, job)?;
        if let Some(stage) = self
            .stage
            .as_ref()
            .filter(|s| !s.inputs.downloads.is_empty())
        {
            ensure!(
                self.kind == Kind::Client
                    && self.previous.is_none()
                    && self.action == Action::Install,
                "Review the new client pack again"
            );
            return stage_client(
                batch,
                job,
                |lease, task| self.prepare_runtime(lease, &web.for_job(task), task),
                |batch, task| {
                    Self::fetch_client_files(stage, content, &web.for_job(task), task)?;
                    self.stage_additions(content, batch, &put, task, |_, _| Ok(()))
                },
            );
        }
        self.stage_additions(content, batch, &put, job, |held, task| {
            let lease = held.runtime_lease()?;
            self.prepare_runtime(&lease, &web.for_job(task), task)
        })
    }

    fn stage_additions<T>(
        &self,
        content: &Content,
        batch: &mut Batch,
        put: &BTreeSet<String>,
        job: &Job,
        runtime: impl FnOnce(&Batch, &Job) -> Result<T>,
    ) -> Result<T> {
        let mut additions = Vec::new();
        let mut replacements = Vec::new();
        for path in put {
            job.check()?;
            if self.kind == Kind::Server && path.eq_ignore_ascii_case("server.properties") {
                continue;
            }
            let stage = self.stage.as_ref().context("Missing staged content")?;
            let item = content
                .entries()
                .get(&path.to_lowercase())
                .context("Missing file record")?;
            let before = self
                .expected
                .get(path)
                .context("Missing file review")?
                .as_deref();
            use crate::transaction::Addition;
            let source = if let Some(member) = stage.inputs.members.get(&item.path) {
                ensure!(
                    member.hash == item.hash,
                    "Review no longer matches the archive"
                );
                Addition::Archive(member)
            } else {
                Addition::Download {
                    root: &stage.root,
                    name: &item.path,
                    bytes: item.bytes,
                    hash: &item.hash,
                }
            };
            if let Some(hash) = before {
                replacements.push((path.as_str(), hash, Some(source)));
            } else {
                additions.push((path.as_str(), source));
            }
        }
        batch.stage_edits(&replacements, job)?;
        batch.add_members_with(&additions, job, runtime)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn client_staging_can_finish_while_the_loader_holds_the_exclusive_runtime() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let mut batch = Batch::start(&root)?;
        let (started, wait) = mpsc::channel();
        let (wrote, written) = mpsc::channel();
        let written = std::sync::Mutex::new(written);
        let job = Job::default();
        stage_client(
            &mut batch,
            &job,
            |lease, _| {
                assert_eq!(lease.root().path(), root.path());
                started.send(())?;
                written
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))?;
                assert!(!root.child("override.txt")?.exists());
                Ok(Setup::default())
            },
            |batch, _| {
                wait.recv_timeout(Duration::from_secs(5))?;
                assert!(root.guard(".minecraft-core-runtime.lock").is_err());
                batch.put("override.txt", b"verified")?;
                wrote.send(())?;
                Ok(())
            },
        )?;
        assert!(root.guard(".minecraft-core-runtime.lock").is_err());
        batch.commit(&job)?;
        assert_eq!(fs::read(root.child("override.txt")?)?, b"verified");
        let _free = root.guard(".minecraft-core-runtime.lock")?;
        Ok(())
    }

    #[test]
    fn client_staging_failure_stops_the_loader_without_publishing_overrides() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let job = Job::default();
        let (started, wait) = mpsc::channel();
        let result = stage_client(
            &mut Batch::start(&root)?,
            &job,
            |_, worker| {
                started.send(())?;
                let timeout = std::time::Instant::now() + Duration::from_secs(5);
                while worker.check().is_ok() && std::time::Instant::now() < timeout {
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert!(worker.check().is_err());
                anyhow::bail!("secondary error")
            },
            |batch, _| {
                wait.recv_timeout(Duration::from_secs(5))?;
                batch.put("override.txt", b"unfinished")?;
                anyhow::bail!("download failed")
            },
        );
        assert_eq!(result.err().unwrap().to_string(), "download failed");
        job.check()?;
        assert!(!root.child("override.txt")?.exists());
        assert!(!transaction::needs_recovery(&root)?);
        let _free = Batch::start(&root)?;
        Ok(())
    }
}
