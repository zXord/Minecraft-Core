//! Local game-data import. The installed runtime, accounts, pack records and
//! server connection remain authoritative. Reviews never modify either tree.
use crate::{
    archive, backup,
    control::{self, Client, Hub},
    job::Job,
    packs::{plan::Space, state},
    profile::{Kind, Server, ownership::FolderId},
    runtime::Runtime,
    storage::{self, Root, fingerprint, optional_meta},
    transaction::{self, Addition, Batch},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

mod compare;
mod layout;
mod scan;
#[cfg(test)]
mod tests;

const CHANGED: &str = "The folders changed. Review them again before importing.";
const STOP: &str = "Stop Minecraft and server sharing before importing.";
const SEPARATE: &str = "Choose a previous game folder separate from this profile.";

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Debug)]
pub(crate) enum Group {
    Worlds,
    Player,
    Maps,
    Packs,
    Screenshots,
    Config,
    Mods,
    Scripts,
    Replacements,
    ReplaceWorlds,
    Skipped,
}
impl Group {
    pub fn name(self) -> &'static str {
        match self {
            Self::Worlds => "Worlds & player progress",
            Self::Player => "Game settings",
            Self::Maps => "Maps & waypoints",
            Self::Packs => "Resource & shader packs",
            Self::Screenshots => "Screenshots",
            Self::Config => "Mod settings",
            Self::Mods => "Additional mods",
            Self::Scripts => "Pack scripts",
            Self::Replacements => "Replace changed files",
            Self::ReplaceWorlds => "Replace existing worlds",
            Self::Skipped => "Skipped files",
        }
    }
    fn default_on(self) -> bool {
        !matches!(
            self,
            Self::Mods | Self::Scripts | Self::Replacements | Self::ReplaceWorlds | Self::Skipped
        )
    }
    pub fn code(self) -> bool {
        matches!(self, Self::Mods | Self::Scripts)
    }
    pub fn replaces(self) -> bool {
        matches!(self, Self::Replacements | Self::ReplaceWorlds)
    }
}

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Totals {
    pub files: usize,
    pub bytes: u64,
    pub saved: u64,
    pub originals: usize,
}
impl Totals {
    fn add(&mut self, other: Self) {
        self.files += other.files;
        self.bytes += other.bytes;
        self.saved += other.saved;
        self.originals += other.originals;
    }
    fn required(self) -> u64 {
        let staging = self.bytes.saturating_add(self.saved);
        // Journal, cluster rounding and a little room for normal game startup.
        staging
            .saturating_add(64 << 20)
            .saturating_add(((self.files + self.originals) as u64) * 8192)
    }
    pub fn fits(self, free: Option<u64>) -> bool {
        free.is_none_or(|n| n >= self.required())
    }
}

pub(crate) struct Row {
    pub name: String,
    pub detail: String,
    pub selected: bool,
    pub totals: Totals,
    parts: Vec<Change>,
}

pub(crate) struct Section {
    pub kind: Group,
    pub rows: Vec<Row>,
    pub totals: Totals,
    pub chosen: Totals,
    pub checked: usize,
}
impl Section {
    fn from_rows(kind: Group, rows: Vec<Row>) -> Self {
        let mut section = Self {
            kind,
            rows,
            totals: Totals::default(),
            chosen: Totals::default(),
            checked: 0,
        };
        for row in &section.rows {
            section.totals.add(row.totals);
        }
        section.select_all(kind.default_on());
        section
    }
    pub fn select_all(&mut self, value: bool) {
        let value = value && self.kind != Group::Skipped;
        for row in &mut self.rows {
            row.selected = value;
        }
        self.checked = if value { self.rows.len() } else { 0 };
        self.chosen = if value {
            self.totals
        } else {
            Totals::default()
        };
    }
    pub fn toggle(&mut self, index: usize) {
        if self.kind == Group::Skipped {
            return;
        }
        let row = &mut self.rows[index];
        row.selected = !row.selected;
        if row.selected {
            self.checked += 1;
            self.chosen.add(row.totals);
        } else {
            self.checked -= 1;
            self.chosen.files -= row.totals.files;
            self.chosen.bytes -= row.totals.bytes;
            self.chosen.saved -= row.totals.saved;
            self.chosen.originals -= row.totals.originals;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Target {
    id: String,
    root: Root,
    identity: FolderId,
    kind: Kind,
    paired: bool,
    runtime: Runtime,
    pack: Option<String>,
    manifest: Option<String>,
    pack_fingerprint: Option<String>,
    entries: BTreeMap<String, state::Owned>,
    revision: u64,
    stamp: Option<String>,
    properties: Option<String>,
}
impl Target {
    fn owns(&self, key: &str) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| !entry.seed && !entry.preserve)
    }

    fn read(hub: &Hub, id: &str, remote: Option<&Runtime>) -> Result<Self> {
        let item = hub.find(id)?;
        ensure!(!item.blocked, "Reopen the profile before importing.");
        ensure!(!hub.active(id) && !hub.hosting(id), "{STOP}");
        let root = item.root()?;
        transaction::ensure_ready(&root)?;
        ensure!(
            item.game_path()? == root.path() && !storage::overlaps(root.path(), hub.profile.path()),
            "Choose an independent game folder."
        );
        for other in hub.instances().iter().filter(|other| other.id != id) {
            ensure!(
                !storage::overlaps(&other.path, root.path()),
                "This folder is shared with another profile."
            );
        }
        let managed = state::read(&root, item.kind)?;
        let paired = item.kind == Kind::Client && !item.is_standalone();
        let mut pack = managed.as_ref().map(|p| p.version().to_owned());
        let (runtime, stamp, properties) = match item.kind {
            Kind::Server => {
                let config = Server::load(&root)?;
                let runtime = if let Some(m) = &managed {
                    m.runtime.clone()
                } else {
                    control::runtime(&root, &config)?
                };
                (
                    runtime,
                    config.stamp,
                    fingerprint(&root.child("server.properties")?)?,
                )
            }
            Kind::Client => {
                let config = Client::load(&root)?;
                let runtime = if paired {
                    let expected =
                        remote.context("Connect and finish syncing the client first.")?;
                    ensure!(
                        managed.as_ref().is_none_or(|p| &p.runtime == expected),
                        "Finish installing the matching pack first."
                    );
                    expected.clone()
                } else {
                    pack = config
                        .personal_pack
                        .as_ref()
                        .map(|origin| origin.version.clone());
                    config.local_runtime(&item)?
                };
                (runtime, config.stamp, None)
            }
        };
        runtime.validate()?;
        let target = Self {
            id: item.id,
            identity: FolderId::read(root.path())?,
            root,
            kind: item.kind,
            paired,
            runtime,
            pack,
            manifest: managed.as_ref().and_then(|p| p.manifest.clone()),
            pack_fingerprint: managed
                .as_ref()
                .map(state::Installed::fingerprint)
                .transpose()?,
            revision: managed.as_ref().map_or(0, |p| p.revision),
            entries: managed.map(|p| p.entries).unwrap_or_default(),
            stamp,
            properties,
        };
        Ok(target)
    }
}

struct Checked {
    name: String,
    size: u64,
    hash: String,
}
impl Checked {
    fn source<'a>(&'a self, root: &'a Root) -> Addition<'a> {
        Addition::Download {
            root,
            name: &self.name,
            bytes: self.size,
            hash: &self.hash,
        }
    }
}
struct Change {
    path: String,
    before: Option<Checked>,
    after: Option<Checked>,
}
impl Change {
    fn changed(&self) -> bool {
        self.after.as_ref().map(|f| &f.hash) != self.before.as_ref().map(|f| &f.hash)
    }
    fn totals(&self) -> Totals {
        let mut count = Totals::default();
        if let Some(v) = &self.after
            && self.changed()
        {
            count.files = 1;
            count.bytes = v.size;
        }
        if let Some(v) = &self.before {
            count.saved = v.size;
            count.originals = 1;
        }
        count
    }
}

pub(crate) struct Review {
    target: Target,
    layout: layout::Layout,
    inventory: scan::Inventory,
    pub groups: Vec<Section>,
    pub matching: usize,
    pub free: Option<u64>,
    pub version_note: Option<String>,
}
pub(crate) struct Receipt {
    pub totals: Totals,
    pub recovery: Option<PathBuf>,
}
impl Review {
    pub fn inspect(
        hub: &Hub,
        id: &str,
        remote: Option<&Runtime>,
        path: &Path,
        job: &Job,
    ) -> Result<Self> {
        job.check()?;
        job.report("Finding game folders", 0, 0);
        let target = Target::read(hub, id, remote)?;
        let layout = layout::Layout::open(hub, &target, path)?;
        let version_note = layout.version_note(&target)?;
        let _locks = layout.hold(&target)?;
        let inventory = scan::Inventory::read(&layout, &target, job)?;
        let (groups, matching) = compare::review(&layout, &target, &inventory, job)?;
        ensure!(
            !groups.is_empty() || matching > 0,
            "No supported game data here. Choose the folder containing the world, saves, mods or settings."
        );
        let free = Space::free_at(&target.root)?;
        job.check()?;
        Ok(Self {
            target,
            layout,
            inventory,
            groups,
            matching,
            free,
            version_note,
        })
    }
    pub fn source(&self) -> &Path {
        self.layout.root.path()
    }
    pub fn profile_id(&self) -> &str {
        &self.target.id
    }
    pub fn totals(&self) -> Totals {
        let mut total = Totals::default();
        for group in &self.groups {
            total.add(group.chosen);
        }
        total
    }
    fn verify_target(&self, hub: &Hub, remote: Option<&Runtime>) -> Result<()> {
        let current = Target::read(hub, self.profile_id(), remote)?;
        ensure!(
            current == self.target,
            "The destination changed. Review this import again."
        );
        Ok(())
    }

    pub fn apply(self, hub: &Hub, remote: Option<&Runtime>, job: &Job) -> Result<Receipt> {
        job.check()?;
        let totals = self.totals();
        ensure!(
            totals.files > 0 || totals.originals > 0,
            "Select something to import."
        );
        let root = &self.target.root;
        self.verify_target(hub, remote)?;
        let mut batch = Batch::start(root)?;
        let _settings = root.guard(".minecraft-core-settings.lock")?;
        self.verify_target(hub, remote)?;
        let _backup = root.guard(".minecraft-core-backup.lock")?;
        let _locks = self.layout.hold(&self.target)?;
        ensure!(
            totals.fits(Space::free_at(root)?),
            "Free up at least {} MiB for the import and recovery files.",
            totals.required().div_ceil(1 << 20)
        );
        let recovery = format!(
            "backups/Before import {}-{}",
            chrono::Local::now().format("%Y-%m-%d %H-%M-%S"),
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
        let recovery_path = (totals.originals > 0)
            .then(|| root.child(&recovery))
            .transpose()?;
        if let Some(p) = &recovery_path {
            ensure!(!p.try_exists()?, "Choose a new recovery location.");
        }
        let mut backups = Vec::with_capacity(totals.originals);
        let mut edits = Vec::new();
        let mut additions = Vec::with_capacity(totals.files + totals.originals);
        for group in &self.groups {
            if group.checked == 0 || group.kind == Group::Skipped {
                continue;
            }
            for part in group
                .rows
                .iter()
                .filter(|r| r.selected)
                .flat_map(|r| &r.parts)
            {
                job.check()?;
                let source = part.after.as_ref().map(|f| f.source(&self.layout.root));
                if let Some(old) = &part.before {
                    ensure!(
                        group.kind.replaces(),
                        "Existing file requires explicit approval."
                    );
                    backups.push((format!("{recovery}/{}", part.path), old.source(root)));
                    if part.changed() {
                        edits.push((part.path.as_str(), old.hash.as_str(), source));
                    } else {
                        // Staging verifies the recovery copy while reading it.
                        // Commit independently checks that the live file stayed put.
                        batch.expect_unchanged(part.path.clone(), old.hash.clone())?;
                    }
                } else if let Some(input) = source {
                    additions.push((part.path.as_str(), input));
                }
            }
        }
        additions.extend(backups.iter().map(|(p, input)| (p.as_str(), *input)));
        ensure!(
            additions.len() + edits.len() <= archive::MAX_FILES * 2,
            "Import fewer groups at once."
        );
        batch.import_files(&additions, &edits, job)?;
        // Catch changed or newly added members of complete worlds and renamed
        // mods, even if every file we copied still has the expected hash.
        job.report("Checking for changes", 0, 0);
        self.verify_target(hub, remote)?;
        let now = layout::Layout::open(hub, &self.target, self.layout.picked.path())?;
        ensure!(
            now == self.layout && self.inventory == scan::Inventory::read(&now, &self.target, job)?,
            "{CHANGED}"
        );
        // A previously idle world may have acquired its first session.lock
        // while the transfer was running. Check again at the commit boundary.
        let _new_locks = now.hold(&self.target)?;
        batch.commit_final(job, "Finishing import")?;
        Ok(Receipt {
            totals,
            recovery: recovery_path,
        })
    }
}
