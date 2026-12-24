//! A personal pack seeds a new standalone game directory exactly once.
//! It has no server descriptor, managed-file manifest or automatic resync.
use super::{
    plan::Space,
    remote::{Identity, Selected},
};
use crate::{
    control::Client,
    job::{Job, PackStep},
    net::Web,
    profile::{Instance, valid_name},
    storage::{Root, optional_meta, simple_name},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

/// Informational origin only. No archive path, invite or download URL is saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Origin {
    pub title: String,
    pub version: String,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lwjgl: Option<String>,
    // Early personal profiles have only a human-readable provider and label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
}

impl Origin {
    #[cfg(feature = "desktop")]
    pub(crate) fn source(&self) -> Option<super::remote::Source> {
        Some(super::remote::Source {
            title: self.title.clone(),
            version: self.version.clone(),
            identity: self.identity.clone()?,
            meta: Default::default(),
        })
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn accepts(&self, next: &Self) -> bool {
        match (&self.identity, &next.identity) {
            (
                Some(Identity::Modrinth { project_id: a, .. }),
                Some(Identity::Modrinth { project_id: b, .. }),
            ) => a == b,
            (
                Some(Identity::Github {
                    repository_id: a, ..
                }),
                Some(Identity::Github {
                    repository_id: b, ..
                }),
            ) => a == b,
            (Some(Identity::Local { .. }), Some(Identity::Local { .. })) => true,
            (None, _) | (_, None) => self.provider == next.provider,
            _ => false,
        }
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn same_release(&self, next: &Self) -> bool {
        self.accepts(next)
            && match (&self.identity, &next.identity) {
                (
                    Some(Identity::Modrinth { version_id: a, .. }),
                    Some(Identity::Modrinth { version_id: b, .. }),
                ) => a == b,
                (
                    Some(Identity::Github { release_id: a, .. }),
                    Some(Identity::Github { release_id: b, .. }),
                ) => a == b,
                (
                    Some(Identity::Local {
                        artifact_sha256: a, ..
                    }),
                    Some(Identity::Local {
                        artifact_sha256: b, ..
                    }),
                ) => a == b,
                // Old labels aren't unique. Never reuse a folder based on a name.
                _ => false,
            }
    }

    pub fn release_label(&self) -> String {
        if self.version == "local" {
            self.provider.clone()
        } else {
            format!("{}  ·  {}", self.provider, self.version)
        }
    }

    pub fn label(&self) -> String {
        if self.version == "local" || self.title.ends_with(&self.version) {
            format!("{}  ·  {}", self.title, self.provider)
        } else {
            format!("{} {}  ·  {}", self.title, self.version, self.provider)
        }
    }
}

pub struct Personal {
    selected: Selected,
}

impl Personal {
    pub fn new(mut selected: Selected) -> Result<Self> {
        selected.bundle.personal_files()?;
        Ok(Self { selected })
    }

    pub fn selected(&self) -> &Selected {
        &self.selected
    }

    pub fn origin(&self) -> Origin {
        let source = &self.selected.source;
        let provider = match source.identity {
            Identity::Github { .. } => "GitHub",
            Identity::Modrinth { .. } => "Modrinth",
            Identity::Local { .. } => "Local archive",
        };
        Origin {
            title: source.title.clone(),
            version: source.version.clone(),
            provider: provider.into(),
            identity: Some(source.identity.clone()),
            lwjgl: self.selected.bundle.lwjgl.clone(),
        }
    }

    /// Materialize only in a fresh private folder owned by the caller.
    pub(crate) fn write_game(
        &self,
        web: &Web,
        staged: &Root,
        mut config: Client,
        choices: &[String],
        job: &Job,
    ) -> Result<()> {
        job.check()?;
        let bundle = &self.selected.bundle;
        ensure!(
            config.standalone_runtime.is_some() && config.standalone_runtime == bundle.runtime,
            "The modpack requires another Minecraft version."
        );
        config.personal_pack = Some(self.origin());
        crate::client::memory_mb(config.max_memory)?;
        job.pack_step(PackStep::Capacity);
        ensure!(
            bundle.totals(choices)?.files > 0,
            "Choose at least one file."
        );
        let size = bundle.installed_size(choices, job)?;
        Space::estimate(staged, size, false, job)?.check()?;
        let matched = std::thread::scope(|scope| -> Result<_> {
            let hints = std::thread::Builder::new()
                .spawn_scoped(scope, || bundle.personal_matches(web, choices, job))?;
            bundle.materialize(web, staged, choices, job)?;
            hints
                .join()
                .map_err(|_| anyhow::anyhow!("Mod lookup interrupted"))?
        })?;
        if !matched.is_empty() {
            job.pack_step(PackStep::Hash);
            staged.dir("minecraft-core-manifests")?;
            let store = crate::mods::Store::new(staged, crate::profile::Kind::Client);
            job.map_files(matched.len(), "Indexing mods", |i| {
                let (name, release) = &matched[i];
                store.record_bundled_mod(name, release)
            })?;
        }
        job.check()?;
        job.pack_step(PackStep::Destination);
        config.save(staged)?;
        Ok(())
    }

    /// Stage on the destination volume. Cancellation or an invalid download
    /// drops only our private directory. Never merge with an existing game.
    pub fn install(
        &self,
        web: &Web,
        destination: &Path,
        choices: &[String],
        memory: f64,
        job: &Job,
    ) -> Result<Instance> {
        job.check()?;
        let bundle = &self.selected.bundle;
        let rt = bundle
            .runtime
            .as_ref()
            .context("Missing Minecraft version")?;
        rt.validate()?;
        let name = valid_name(
            destination
                .file_name()
                .and_then(|s| s.to_str())
                .context("Choose a profile name.")?,
        )?;
        simple_name(&name)?;
        let parent = destination.parent().context("Choose a game location.")?;
        let validate = || -> Result<()> {
            ensure!(
                dunce::canonicalize(parent)?.join(&name) == destination,
                "The location changed. Choose it again."
            );
            ensure!(
                optional_meta(destination)?.is_none(),
                "That folder already exists. Change the name or location."
            );
            Ok(())
        };
        validate()?;
        let mut config = Client::standalone(&name, rt.clone());
        config.max_memory = memory;
        crate::client::memory_mb(memory)?;
        let temp = tempfile::Builder::new()
            .prefix(".core-pack-")
            .tempdir_in(parent)
            .context("Could not create a temporary game folder.")?;
        let staged = Root::open(temp.path())?;
        self.write_game(web, &staged, config, choices, job)?;
        validate()?;
        job.begin_commit()?;
        #[cfg(feature = "desktop")]
        let created = crate::profile::ownership::FolderId::read(staged.path()).ok();
        fs::rename(temp.path(), destination).context("Could not finish creating the profile.")?;
        let _ = temp.keep();
        let item = Instance::standalone(&name, destination)?;
        #[cfg(feature = "desktop")]
        let item = {
            let mut item = item;
            item.record_creation(created.as_ref());
            item
        };
        Ok(item)
    }
}
