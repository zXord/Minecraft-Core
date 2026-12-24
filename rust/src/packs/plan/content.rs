use super::*;
use crate::packs::remote::Source;
use serde_json::json;

/// An unmanaged import has no game version or launcher to install. It shares
/// staging, conflict resolution and transaction recovery with managed packs.
#[derive(Clone)]
pub(super) enum Content {
    Pack(Box<Installed>),
    Files {
        source: Box<Source>,
        digest: String,
        entries: BTreeMap<String, Owned>,
    },
}
impl From<Installed> for Content {
    fn from(value: Installed) -> Self {
        Self::Pack(Box::new(value))
    }
}
impl Content {
    pub(super) fn entries(&self) -> &BTreeMap<String, Owned> {
        match self {
            Self::Pack(pack) => &pack.entries,
            Self::Files { entries, .. } => entries,
        }
    }
    pub(super) fn entries_mut(&mut self) -> &mut BTreeMap<String, Owned> {
        match self {
            Self::Pack(pack) => &mut pack.entries,
            Self::Files { entries, .. } => entries,
        }
    }
    pub(super) fn pack(&self) -> Result<&Installed> {
        match self {
            Self::Pack(pack) => Ok(pack),
            Self::Files { .. } => anyhow::bail!("This import has no managed runtime"),
        }
    }
    pub(super) fn choices(&self) -> &[String] {
        match self {
            Self::Pack(pack) => &pack.optional,
            Self::Files { .. } => &[],
        }
    }
    pub(super) fn version(&self) -> &str {
        match self {
            Self::Pack(pack) => pack.version(),
            Self::Files { source, .. } => &source.version,
        }
    }
    pub(super) fn summary(&self, config: &mut Server, action: Action) -> Result<()> {
        let map = &mut config.extra;
        for key in [
            "modpackProvider",
            "modpackVersion",
            "modpackRepositoryId",
            "modpackReleaseId",
            "modpackProjectId",
            "modpackVersionId",
            "modpackImportId",
            "modpackLifecycleMode",
            "runtime",
        ] {
            map.remove(key);
        }
        let managed = !matches!(
            action,
            Action::FilesOnly | Action::Uninstall | Action::Detach
        );
        map.insert("modpackManaged".into(), managed.into());
        if matches!(action, Action::FilesOnly | Action::Uninstall) {
            map.insert(
                "modpackLifecycleMode".into(),
                if action == Action::FilesOnly {
                    "files-only"
                } else {
                    "uninstalled"
                }
                .into(),
            );
            return Ok(());
        }
        let pack = self.pack()?;
        let source = serde_json::to_value(pack.source.as_ref().context("Missing server source")?)?;
        for (name, field) in [
            ("provider", "modpackProvider"),
            ("version", "modpackVersion"),
            ("repositoryId", "modpackRepositoryId"),
            ("releaseId", "modpackReleaseId"),
            ("projectId", "modpackProjectId"),
            ("versionId", "modpackVersionId"),
            ("importId", "modpackImportId"),
        ] {
            if let Some(value) = source.get(name) {
                map.insert(field.into(), value.clone());
            }
        }
        map.insert("runtime".into(), json!(pack.runtime));
        Ok(())
    }

    pub(super) fn save(
        &self,
        batch: &mut Batch,
        root: &Root,
        action: Action,
        revision: u64,
        point: Option<&str>,
    ) -> Result<()> {
        match self {
            Self::Pack(installed) => {
                let mode = match action {
                    Action::Detach => Some("detached"),
                    Action::Uninstall => Some("uninstalled"),
                    _ => None,
                };
                state::save_server(batch, installed, mode)?;
                state::Audit {
                    action: action.label(),
                    title: installed.title(),
                    version: installed.version(),
                    point,
                    safety: point,
                    revision,
                    runtime: (action != Action::Uninstall).then_some(&installed.runtime),
                }
                .append(batch, root)
            }
            Self::Files { source, digest, .. } => {
                batch.json(install::MANAGED,&json!({
                    "schemaVersion":1,"modpackManaged":false,"lifecycleMode":"files-only",
                    "source":source,"runtime":null,"contentRevision":revision,"manifestId":null,
                    "installedAt":Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true),
                    "selectedOptionalFiles":[],
                    "provenance":{"classification":"files-only","inspectionFingerprint":digest}
                }))?;
                state::Audit {
                    action: action.label(),
                    title: &source.title,
                    version: &source.version,
                    point,
                    safety: point,
                    revision,
                    runtime: None,
                }
                .append(batch, root)
            }
        }
    }
}

impl Review {
    pub fn files_only(root: &Root, pack: &Selected, web: &Web, job: &Job) -> Result<Self> {
        let bundle = &pack.bundle;
        ensure!(
            bundle.side == Kind::Server
                && bundle.format == Format::Server
                && bundle.runtime.is_none(),
            "Choose a server archive without a managed runtime for a files-only import"
        );
        let config = Server::load(root)?;
        config.next(root)?;
        let mut plan = Self::prepare(
            root,
            bundle,
            Content::Files {
                source: Box::new(pack.source.clone()),
                digest: bundle.sha256.clone(),
                entries: BTreeMap::new(),
            },
            web,
            job,
        )?;
        ensure!(
            !plan.content.entries().is_empty(),
            "No supported server files in this archive"
        );
        plan.config = Some(config);
        Ok(plan)
    }
    pub fn runtime(&self) -> Option<&Runtime> {
        self.content.pack().ok().map(|pack| &pack.runtime)
    }
}
