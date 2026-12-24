//! The runtime and new archive members use distinct destinations. Stage
//! them concurrently under one exclusive lease. Join every writer and
//! verify the original review before publication or world validation.
use super::*;

#[derive(Default)]
pub(super) struct Setup {
    pub(super) server: Option<install::Prepared>,
    pub(super) java: Option<std::path::PathBuf>,
}

impl Review {
    fn prepare_runtime(&self, batch: &Batch, web: &Web, job: &Job) -> Result<Setup> {
        let mut setup = Setup::default();
        if self.stage.is_none() {
            return Ok(setup);
        }
        let Content::Pack(installed) = &self.content else {
            return Ok(setup);
        };
        let root = batch.runtime_root()?;
        if self.kind == Kind::Client {
            let id = match self.action {
                Action::Repair => None,
                _ => client::installed(root, &installed.runtime)?,
            };
            let id = match id {
                Some(id) if install::java_path(root, installed.runtime.java_major)?.is_some() => id,
                _ => {
                    let (id, java) = client::install_in_batch(batch, &installed.runtime, web, job)?;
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
        &self,
        content: &mut Content,
        batch: &Batch,
        web: &Web,
        job: &Job,
    ) -> Result<Option<Setup>> {
        let Some(stage) = self
            .stage
            .as_ref()
            .filter(|s| !s.inputs.downloads.is_empty())
        else {
            return Ok(None);
        };
        ensure!(
            self.kind == Kind::Client && self.previous.is_none() && self.action == Action::Install,
            "Review the new client pack again"
        );
        let downloads = &stage.inputs.downloads;
        let records = std::sync::OnceLock::new();
        let setup = job.prepare_files(
            "Preparing pack files",
            1,
            |task, _| {
                stage.inputs.fetch(web, &stage.root, task)?;
                // Fetch verifies each published checksum. Record SHA-256
                // for the transaction, which rechecks it while copying.
                let entries =
                    task.map_files(downloads.len(), "Checking downloaded files", |i| {
                        let (path, file) = &downloads[i];
                        let key = input::check_path(Kind::Client, path)?;
                        let item = Owned {
                            path: path.clone(),
                            hash: storage::sha256(&stage.root.child(path)?)?,
                            bytes: file.size.context("Missing download size")?,
                            preserve: false,
                            seed: input::seed(Kind::Client, &key),
                        };
                        Ok((key, item))
                    })?;
                records
                    .set(entries)
                    .map_err(|_| anyhow::anyhow!("Repeated client downloads"))
            },
            |task| self.prepare_runtime(batch, &web.for_job(task), task),
        )?;
        for (key, item) in records
            .into_inner()
            .context("Incomplete client downloads")?
        {
            ensure!(
                content.entries_mut().insert(key, item).is_none(),
                "Duplicate pack path"
            );
        }
        Ok(Some(setup))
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
        for (path, decision) in resolutions {
            let replacement = content.entries().contains_key(&path.to_lowercase());
            match decision {
                Decision::KeepMine => {
                    preserve.insert(path.clone());
                }
                Decision::UsePack => {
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
            if let Some(item) = content.entries_mut().get_mut(&path.to_lowercase()) {
                item.preserve = true;
                item.hash = storage::sha256(&root.child(&path)?)?;
                item.bytes = root.child(&path)?.metadata()?.len();
            }
        }
        for path in remove {
            job.check()?;
            batch.remove(&path)?;
        }
        let prepared = self.fetch_client_files(content, batch, web, job)?;
        let mut additions = Vec::new();
        for path in &put {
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
            if before.is_some() {
                stage.copy(batch, item, path, before, job)?;
                continue;
            }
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
            additions.push((path.as_str(), source));
        }
        batch.add_members_with(&additions, job, |held, job| match prepared {
            Some(setup) => Ok(setup),
            None => self.prepare_runtime(held, web, job),
        })
    }
}
