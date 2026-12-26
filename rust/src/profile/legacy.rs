//! Read only the original launcher's registration list. Game folders stay
//! in place. Accounts, invite keys, tokens and deletion rights stay separate.
use super::{ownership::FolderId, *};
use crate::{
    control::Client,
    job::Job,
    storage::{overlaps, same_path},
};

pub(crate) const FILE: &str = "config/minecraft-core-config.json";

#[derive(Default, Deserialize)]
struct List {
    #[serde(default)]
    instances: Vec<serde_json::Value>,
}

#[derive(Deserialize, Clone)]
struct Row {
    id: String,
    name: String,
    path: PathBuf,
    #[serde(rename = "type")]
    kind: Kind,
}

impl Row {
    // One obsolete entry should not hide other profiles in the same list.
    fn parse(raw: Value) -> Option<Self> {
        let row: Self = serde_json::from_value(raw).ok()?;
        (valid_name(&row.name).is_ok() && local(&row.path)).then_some(row)
    }
}

/// Check the old list only. Opening game folders, including any on disconnected
/// drives, waits until the user explicitly asks to review them.
pub(crate) fn has_unlisted(source: &Root, existing: &[Instance]) -> Result<bool> {
    let list: List = SettingsFile::open(&source.child(FILE)?)?.read()?;
    let key = |p: &Path| {
        if cfg!(windows) {
            PathBuf::from(p.to_string_lossy().to_lowercase())
        } else {
            p.to_owned()
        }
    };
    let known: Vec<_> = existing.iter().map(|item| key(&item.path)).collect();
    Ok(list
        .instances
        .into_iter()
        .filter_map(Row::parse)
        .any(|row| {
            let path = key(&row.path);
            !known
                .iter()
                .any(|p| path.starts_with(p) || p.starts_with(&path))
        }))
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Status {
    Ready,
    Setup,
    Added,
    Missing,
    Unavailable,
}

#[derive(Clone, PartialEq, Eq)]
struct Checked {
    identity: FolderId,
    stamp: String,
    starts: bool,
    shares: bool,
    backups: bool,
    setup: bool,
}

#[derive(Clone)]
pub(crate) struct Candidate {
    row: Row,
    source: Root,
    revision: String,
    checked: Option<Checked>,
    pub status: Status,
}

impl Candidate {
    pub fn name(&self) -> &str {
        &self.row.name
    }
    pub fn path(&self) -> &Path {
        &self.row.path
    }
    pub fn kind(&self) -> Kind {
        self.row.kind
    }
    pub fn note(&self) -> String {
        if self.status == Status::Setup {
            return "This server hasn't finished installing. Review its settings before installation.".into();
        }
        if self.kind() == Kind::Client {
            return "Sign in and use a fresh invite to reconnect. The old login stays separate."
                .into();
        }
        let mut text = "Use this folder in place. Share a new invite with players.".to_string();
        if let Some(check) = &self.checked {
            if check.starts {
                text.push_str(" Minecraft starts automatically on the next launch.");
            }
            if check.shares {
                text.push_str(" Server sharing starts on the next launch.");
            }
            if check.backups {
                text.push_str(" Scheduled backups will resume.");
            }
        }
        text
    }

    fn examine(&self, profile: &Root, gate: &recovery::Gate) -> Result<Checked> {
        let row = &self.row;
        let path = &row.path;
        let root = Root::open(path)?;
        ensure!(
            same_path(path, root.path())
                && !overlaps(path, profile.path())
                && !overlaps(path, self.source.path()),
            "Choose a separate game folder."
        );
        ensure!(
            !gate.blocked(path, row.kind, Some(&row.id))
                && !crate::transaction::needs_recovery(&root)?
                && !root.child(crate::client::PENDING)?.try_exists()?,
            "{}",
            recovery::BLOCK
        );
        recovery::check_journals(&root)?;
        let config = match row.kind {
            Kind::Client => CLIENT_CONFIG,
            Kind::Server => SERVER_CONFIG,
        };
        let config = root.child(config)?;
        let settings = SettingsFile::open(&config)?;
        let stamp = settings.stamp().context("Missing game configuration.")?;
        let identity = FolderId::read(path)?;
        let mut info = Checked {
            identity,
            stamp,
            starts: false,
            shares: false,
            backups: false,
            setup: false,
        };
        match row.kind {
            Kind::Client => {
                let cfg = Client::from_settings(&settings)?;
                ensure!(
                    cfg.standalone_runtime.is_none() && cfg.extra.contains_key("clientId"),
                    "Choose a previous client."
                );
            }
            Kind::Server => {
                let cfg: Server = settings.read()?;
                cfg.validate()?;
                info.starts = cfg.auto_start_minecraft;
                info.shares = cfg.auto_start_management;
                info.backups = cfg
                    .extra
                    .get("backupAutomation")
                    .is_some_and(|v| v["enabled"] == true);
                info.setup = cfg.version.is_none()
                    && crate::runtime::plain_jar(&root)?.is_none()
                    && !root.child(crate::install::MANAGED)?.is_file();
            }
        }
        Ok(info)
    }

    pub fn verify(&self, profile: &Profile) -> Result<Instance> {
        let check = self
            .checked
            .as_ref()
            .context("This entry isn't available.")?;
        ensure!(
            matches!(self.status, Status::Ready | Status::Setup)
                && !profile
                    .data
                    .instances
                    .iter()
                    .any(|i| overlaps(&i.path, self.path()))
                && fingerprint(&self.source.child(FILE)?)?.as_ref() == Some(&self.revision)
                && self.examine(&profile.root, &recovery::Gate::inspect(&self.source))? == *check,
            "The old profile changed. Review the list again."
        );
        let item = Instance::new(self.kind(), self.name(), self.path())?;
        profile.check_folder(&item.root()?, item.kind)?;
        Ok(item)
    }
}

fn local(path: &Path) -> bool {
    if !path.is_absolute() || path.parent().is_none() {
        return false;
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(),std::path::Prefix::Disk(_)))
    {
        return false;
    }
    true
}

pub(crate) fn scan(
    source: &Root,
    current: &Root,
    existing: &[Instance],
    job: &Job,
) -> Result<Vec<Candidate>> {
    let path = source.child(FILE)?;
    let file = SettingsFile::open(&path)?;
    let revision = file
        .stamp()
        .context("The previous launcher list is missing.")?;
    let list: List = file
        .read()
        .map_err(|_| anyhow::anyhow!("Couldn't read the Minecraft Core profile list."))?;
    let gate = recovery::Gate::inspect(source);
    let mut rows = Vec::new();
    for raw in list.instances {
        job.check()?;
        let Some(row) = Row::parse(raw) else {
            continue;
        };
        let mut entry = Candidate {
            row,
            source: source.clone(),
            revision: revision.clone(),
            checked: None,
            status: Status::Unavailable,
        };
        if existing.iter().any(|i| overlaps(&i.path, entry.path())) {
            entry.status = Status::Added;
        } else if matches!(entry.path().try_exists(), Ok(false)) {
            entry.status = Status::Missing;
        } else if let Ok(verified) = entry.examine(current, &gate) {
            entry.status = if verified.setup {
                Status::Setup
            } else {
                Status::Ready
            };
            entry.checked = Some(verified);
        }
        rows.push(entry);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests;
