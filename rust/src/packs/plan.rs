mod alternatives;
mod content;
mod space;
mod staging;
pub use space::Space;
pub(crate) mod health;
use super::{
    companion::Descriptor,
    remote::Selected,
    state::{Installed, Owned},
};
use crate::{
    backup::Backup,
    job::Job,
    net::Web,
    profile::{Kind, Server},
    runtime::Runtime,
    storage::Root,
};
use anyhow::Result;
use content::Content;
pub use health::{Installation, Start};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    FilesOnly,
    Install,
    Update,
    Downgrade,
    Switch,
    Repair,
    Detach,
    Uninstall,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    KeepMine,
    UsePack,
    KeepBoth,
}
#[derive(Default, Clone, Debug)]
pub struct Changes {
    pub additions: Vec<String>,
    pub removals: Vec<String>,
    pub replacements: Vec<String>,
    pub preserved: Vec<String>,
    pub conflicts: Vec<String>,
}
pub type Decisions = BTreeMap<String, Decision>;
#[derive(Clone)]
pub struct ServerOptions {
    pub config: Server,
    pub runtime: Runtime,
    pub accept: bool,
    pub repair: bool,
    pub choices: Vec<String>,
}
use super::{
    input::{self, Format},
    state,
};
use crate::{
    archive,
    backup::{self, Scope},
    client, install,
    profile::SERVER_CONFIG,
    properties::Properties,
    storage::{self, bytes, fingerprint},
    transaction::{self, Batch},
};
use anyhow::{Context, ensure};
use chrono::Utc;
use std::{collections::BTreeSet, fs};

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::FilesOnly => "Import files only",
            Self::Install => "Install",
            Self::Update => "Update",
            Self::Switch => "Switch",
            Self::Downgrade => "Downgrade",
            Self::Repair => "Repair",
            Self::Detach => "Detach",
            Self::Uninstall => "Uninstall",
        }
    }
}

struct Stage {
    _dir: tempfile::TempDir,
    root: Root,
    inputs: input::StagedInputs,
}

impl Stage {
    fn bytes(&self, name: &str, limit: u64) -> Result<Vec<u8>> {
        match self.inputs.members.get(name) {
            Some(member) => member.bytes(limit),
            None => bytes(&self.root.child(name)?, limit),
        }
    }
    fn copy(
        &self,
        batch: &mut Batch,
        file: &Owned,
        dest: &str,
        before: Option<&str>,
        job: &Job,
    ) -> Result<()> {
        match self.inputs.members.get(&file.path) {
            Some(member) => batch.stage_member(dest, member, before, &file.hash, job),
            None => batch.copy_checked(dest, &self.root.child(&file.path)?, before, &file.hash),
        }
    }
}

const ROOT_SELECTION: &str = ".minecraft-core-state/rust-archive-root.json";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    fingerprint: String,
    folder: String,
}
fn read_selection(root: &Root, installed: &Installed) -> Result<Option<String>> {
    let path = root.child(ROOT_SELECTION)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let selection: Selection = storage::read_json(&path)?;
    if selection.fingerprint == installed.fingerprint()? {
        storage::relative(&selection.folder)?;
        return Ok(Some(selection.folder));
    }
    Ok(None)
}

pub fn repair_selection(
    root: &Root,
    web: &Web,
    file: Option<&std::path::Path>,
    job: &Job,
) -> Result<Selected> {
    let current = state::read(root, Kind::Server)?.context("No installed pack")?;
    let source = current.source.as_ref().context("Missing original source")?;
    let mut selected = source.reopen(web, file, Some(&current.optional), job)?;
    if let Some(folder) = read_selection(root, &current)?
        && selected.bundle.selected_root.as_ref() != Some(&folder)
    {
        selected = selected.choose_root(&folder, job)?.with_server_options(
            web,
            Some(&current.optional),
            job,
        )?;
        selected.source = source.clone();
    }
    selected.bundle.check_saved_choices(&current.optional)?;
    Ok(selected)
}

enum Execution<'a> {
    Apply,
    Install,
    NewServer(&'a super::operations::Ticket),
    ClientMemory { gb: f64, stamp: Option<&'a str> },
}

pub struct Review {
    archive_root: Option<String>,
    pub space: Option<Space>,
    pub changes: Changes,
    pub action: Action,
    pub kind: Kind,
    pub title: String,
    pub version: String,
    pub retained_world_risk: bool,
    root: Root,
    stage: Option<Stage>,
    config: Option<Server>,
    accept: bool,
    content: Content,
    multimc: bool,
    expected: BTreeMap<String, Option<String>>,
    alternates: BTreeMap<String, String>,
    previous: Option<Installed>,
}

fn validate_folder(root: &Root) -> Result<()> {
    validate_location(root.path())?;
    transaction::ensure_ready(root)
}
pub(crate) fn validate_location(path: &std::path::Path) -> Result<()> {
    ensure!(
        path.parent().and_then(|p| p.parent()).is_some(),
        "Choose a folder inside another folder"
    );
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, QueryDosDeviceW};
        let raw = path.to_string_lossy();
        ensure!(
            raw.as_bytes().get(1) == Some(&b':'),
            "Use a local drive for modpacks"
        );
        let drive = path.ancestors().last().context("No drive root")?;
        let name = drive
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        let device = [name[0], name[1], 0];
        let mut target = [0u16; 1024];
        // SAFETY: root and drive are NUL-terminated, target is writable for the given length.
        let (drive_type, len) = unsafe {
            (
                GetDriveTypeW(name.as_ptr()),
                QueryDosDeviceW(device.as_ptr(), target.as_mut_ptr(), target.len() as u32),
            )
        };
        ensure!(
            matches!(drive_type, 2 | 3 | 6)
                && len != 0
                && !String::from_utf16_lossy(&target[..len as usize]).starts_with(r"\??\"),
            "Use a normal local drive for modpacks"
        );
    }
    Ok(())
}
/// New installations accept only empty folders, apart from the transaction's
/// own work files. Recheck the same condition once both leases are held.
pub(crate) fn check_destination(root: &Root) -> Result<()> {
    for item in fs::read_dir(root.path())? {
        ensure!(
            transaction::internal(&item?.file_name().to_string_lossy()),
            "The destination is no longer empty. Choose an empty server folder."
        );
    }
    Ok(())
}

pub fn check_layout(
    instance: &crate::profile::Instance,
    all: &[crate::profile::Instance],
) -> Result<()> {
    check_recovery_location(instance, all)?;
    transaction::ensure_ready(&instance.root()?)
}

pub fn check_recovery_location(
    instance: &crate::profile::Instance,
    all: &[crate::profile::Instance],
) -> Result<()> {
    let root = instance.root()?;
    validate_location(root.path())?;
    ensure!(
        root.path() == instance.path,
        "Use a regular instance folder, without links"
    );
    for other in all {
        if other.id == instance.id {
            continue;
        }
        let resolved = other.root().ok();
        let path = resolved.as_ref().map_or(other.path.as_path(), Root::path);
        ensure!(
            !storage::overlaps(root.path(), path),
            "The folder overlaps {}. Choose separate folders for modpacks.",
            other.name
        );
    }
    Ok(())
}

impl Review {
    pub fn server(
        root: &Root,
        pack: impl std::borrow::Borrow<Selected>,
        options: ServerOptions,
        web: &Web,
        job: &Job,
    ) -> Result<Self> {
        let pack = pack.borrow();
        ensure!(pack.bundle.side == Kind::Server, "Select a server archive");
        options.config.validate()?;
        options.config.next(root)?;
        options.runtime.validate()?;
        if let Some(rt) = &pack.bundle.runtime {
            ensure!(
                rt == &options.runtime,
                "The selected runtime does not match the pack"
            );
        }
        let next = Installed {
            source: Some(pack.source.clone()),
            runtime: options.runtime,
            descriptor: None,
            optional: options.choices,
            installed_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            revision: options.config.content_revision,
            manifest: None,
            lwjgl: None,
            entries: BTreeMap::new(),
        };
        let mut review = Self::prepare(root, &pack.bundle, next.into(), web, job)?;
        if options.repair {
            let previous = review.previous.as_ref().context("Nothing to repair")?;
            ensure!(
                previous.fingerprint()? == review.content.pack()?.fingerprint()?,
                "This is a different pack version"
            );
            if let Some(folder) = read_selection(root, previous)? {
                ensure!(
                    pack.bundle.selected_root.as_ref() == Some(&folder),
                    "Repair must use the originally selected archive folder"
                );
            } else {
                ensure!(
                    pack.bundle.roots.len() <= 1,
                    "The original server folder is unknown. Review this archive as a new selection."
                );
            }
            review.action = Action::Repair;
        }
        review.config = Some(options.config);
        review.accept = options.accept;
        Ok(review)
    }

    /// An explicit version change must be anchored to the exact installed
    /// identity, even if the version label and runtime happen to be unchanged.
    pub fn select_change(&mut self, expected: &str, action: Action) -> Result<()> {
        ensure!(
            self.kind == Kind::Server
                && self.action == Action::Update
                && matches!(action, Action::Update | Action::Switch | Action::Downgrade),
            "Review this server's current modpack first"
        );
        ensure!(
            self.previous
                .as_ref()
                .context("No installed pack")?
                .fingerprint()?
                == expected,
            "The installed pack changed. Refresh before reviewing this version."
        );
        if action == Action::Downgrade {
            for name in backup::world_names(&self.root)? {
                self.retained_world_risk |= self.root.child(&name)?.try_exists()?;
            }
        }
        self.action = action;
        Ok(())
    }
    pub fn remember_asset(
        &mut self,
        release: &super::remote::Release,
        selected: &Selected,
    ) -> Result<()> {
        let Content::Pack(pack) = &mut self.content else {
            anyhow::bail!("Remembering patterns requires a managed server runtime");
        };
        let source = pack.source.as_mut().context("No server source")?;
        ensure!(
            source.identity == selected.source.identity,
            "Review this asset again"
        );
        let pattern = release.asset_pattern(selected, &pack.runtime)?;
        source.meta.insert("assetPattern".into(), pattern);
        Ok(())
    }

    pub fn client(
        root: &Root,
        pack: impl std::borrow::Borrow<Selected>,
        descriptor: &Descriptor,
        choices: &[String],
        web: &Web,
        job: &Job,
    ) -> Result<Self> {
        let pack = pack.borrow();
        descriptor.validate()?;
        ensure!(
            pack.bundle.side == Kind::Client
                && descriptor.status == "ready"
                && descriptor
                    .source
                    .as_ref()
                    .is_some_and(|v| pack.source.accepts(v))
                && descriptor.artifact_sha256.as_ref() == Some(&pack.bundle.sha256)
                && descriptor.runtime == pack.bundle.runtime,
            "This client pack does not match the server"
        );
        let next = Installed {
            source: None,
            runtime: descriptor.runtime.clone().context("No client runtime")?,
            descriptor: Some(descriptor.clone()),
            optional: choices.to_vec(),
            entries: BTreeMap::new(),
            installed_at: String::new(),
            revision: 0,
            manifest: None,
            lwjgl: pack.bundle.lwjgl.clone(),
        };
        let mut review = Self::prepare(root, &pack.bundle, next.into(), web, job)?;
        review.recognize_restored_settings(web, job)?;
        Ok(review)
    }

    fn prepare(
        root: &Root,
        bundle: &input::Bundle,
        mut next: Content,
        web: &Web,
        job: &Job,
    ) -> Result<Self> {
        job.pack_step(crate::job::PackStep::Destination);
        validate_folder(root)?;
        let kind = bundle.side;
        let previous = state::read(root, kind)?;
        if kind == Kind::Client
            && let Some(old) = &previous
            && old
                .descriptor
                .as_ref()
                .and_then(|d| d.artifact_sha256.as_ref())
                == Some(&bundle.sha256)
        {
            bundle.check_saved_choices(&old.optional)?;
        }
        let files_only = matches!(next, Content::Files { .. });
        ensure!(
            !files_only || previous.is_none(),
            "Detach the managed modpack before importing separate files"
        );
        let dir = tempfile::tempdir()?;
        let staged = Root::open(dir.path())?;
        let mut inputs = bundle.stage(&staged, next.choices(), job)?;
        // A clean client needs no comparison bytes for absent remote files.
        // Keep server, upgrade, repair and conflict review fully materialized.
        if kind != Kind::Client || previous.is_some() || !inputs.all_new(root, job)? {
            inputs.fetch(web, &staged, job)?;
            inputs.downloads.clear();
        }
        let worlds = if kind == Kind::Server {
            Some(backup::world_names(root)?)
        } else {
            None
        };
        let files = archive::files(&staged, |_| true, job)?;
        if !files.is_empty() {
            job.pack_step(crate::job::PackStep::Hash);
        }
        let count = files.len() as u64;
        let disk = files
            .into_iter()
            .enumerate()
            .map(|(index, (name, path))| -> Result<_> {
                job.check()?;
                job.report("Checking downloaded files", index as u64, count);
                Ok((name, storage::sha256(&path)?, path.metadata()?.len()))
            });
        let snapshot = inputs
            .members
            .iter()
            .map(|(name, member)| Ok((name.clone(), member.hash.clone(), member.size)));
        for candidate in snapshot.chain(disk) {
            job.check()?;
            let (name, hash, bytes) = candidate?;
            let key = input::check_path(kind, &name)?;
            if files_only && (!input::prepared_path(&key) || key == "server.properties") {
                continue;
            }
            let seed = input::seed(kind, &key)
                || worlds.as_ref().is_some_and(|names| {
                    names.iter().any(|w| {
                        key.split('/')
                            .next()
                            .is_some_and(|p| p.eq_ignore_ascii_case(w))
                    })
                });
            let entry = Owned {
                path: name,
                hash,
                bytes,
                preserve: false,
                kept_pack_hash: None,
                seed,
            };
            ensure!(
                next.entries_mut().insert(key, entry).is_none(),
                "Duplicate pack path"
            );
        }
        ensure!(
            kind == Kind::Client || next.entries().len() <= 10_000,
            "Too many server pack files"
        );
        let action = if files_only {
            Action::FilesOnly
        } else if previous.is_some() {
            Action::Update
        } else {
            Action::Install
        };
        let mut review = Self {
            space: None,
            archive_root: bundle.selected_root.clone(),
            root: root.clone(),
            stage: Some(Stage {
                _dir: dir,
                root: staged,
                inputs,
            }),
            kind,
            action,
            changes: Changes::default(),
            title: bundle.title.clone(),
            version: next.version().into(),
            retained_world_risk: false,
            config: None,
            accept: false,
            content: next,
            multimc: bundle.format == Format::MultiMc,
            expected: BTreeMap::new(),
            alternates: BTreeMap::new(),
            previous,
        };
        if let (Some(old), Some(worlds)) = (&review.previous, worlds)
            && Some(&old.runtime) != review.runtime()
        {
            for world in worlds {
                review.retained_world_risk |= root.child(&world)?.try_exists()?;
            }
        }
        review.compare(job)?;
        if kind == Kind::Server {
            job.pack_step(crate::job::PackStep::Capacity);
            review.space = Some(review.estimate(job)?);
        }
        Ok(review)
    }

    pub fn remove(root: &Root, kind: Kind, uninstall: bool, job: &Job) -> Result<Self> {
        validate_folder(root)?;
        let current = state::read(root, kind)?.context("No managed pack")?;
        let mut review = Self {
            space: None,
            archive_root: None,
            root: root.clone(),
            kind,
            action: if uninstall {
                Action::Uninstall
            } else {
                Action::Detach
            },
            changes: Changes::default(),
            title: current.title().into(),
            version: current.version().into(),
            retained_world_risk: false,
            accept: false,
            config: if kind == Kind::Server {
                Some(Server::load(root)?)
            } else {
                None
            },
            stage: None,
            content: Installed {
                entries: Default::default(),
                ..current.clone()
            }
            .into(),
            previous: Some(current),
            expected: BTreeMap::new(),
            alternates: BTreeMap::new(),
            multimc: false,
        };
        review.compare(job)?;
        if kind == Kind::Server {
            job.pack_step(crate::job::PackStep::Capacity);
            review.space = Some(review.estimate(job)?);
        }
        Ok(review)
    }

    fn compare(&mut self, job: &Job) -> Result<()> {
        job.pack_step(crate::job::PackStep::Scan);
        for file in if self.kind == Kind::Server {
            vec![
                install::MANAGED,
                ROOT_SELECTION,
                SERVER_CONFIG,
                "server.properties",
                "eula.txt",
                install::RECORD,
            ]
        } else {
            vec![state::CLIENT]
        } {
            self.expected
                .insert(file.into(), fingerprint(&self.root.child(file)?)?);
        }
        let old = self.previous.as_ref();
        // Leaving a client pack only removes its manifest. No game files are
        // changed or backed up. A concurrent settings save is harmless.
        if self.kind == Kind::Client && self.action == Action::Detach {
            let previous = old.context("Missing installed client pack")?;
            for file in previous.entries.values() {
                job.check()?;
                self.changes.preserved.push(file.path.clone());
            }
            return Ok(());
        }
        if let Some(id) = old.and_then(|s| s.manifest.as_deref()) {
            let file = state::manifest(id)?;
            self.expected
                .insert(file.clone(), fingerprint(&self.root.child(&file)?)?);
        }
        let all = self
            .content
            .entries()
            .keys()
            .chain(old.into_iter().flat_map(|o| o.entries.keys()))
            .collect::<BTreeSet<_>>();
        job.pack_step(crate::job::PackStep::Changes);
        let rows: Vec<_> = all
            .into_iter()
            .map(|key| {
                let previous = old.and_then(|s| s.entries.get(key));
                let new = self.content.entries().get(key);
                let name = &new.or(previous).unwrap().path;
                (previous, new, name)
            })
            .collect();
        let root = &self.root;
        let observed = job.map_files(rows.len(), "Reviewing pack files", |i| {
            fingerprint(&root.child(rows[i].2)?)
        })?;
        for ((previous, new, name), current) in rows.into_iter().zip(observed) {
            job.check()?;
            self.expected.insert(name.clone(), current.clone());
            if self.action == Action::Detach {
                self.changes.preserved.push(name.clone());
                continue;
            }
            let Some(hash) = current else {
                if new.is_some() {
                    self.changes.additions.push(name.clone());
                }
                continue;
            };
            if previous.is_some_and(|p| p.seed) || new.is_some_and(|p| p.seed) {
                self.changes.preserved.push(name.clone());
                continue;
            }
            if new.is_some_and(|n| n.hash == hash) {
                if previous.is_some_and(|p| p.preserve) {
                    self.changes.preserved.push(name.clone());
                }
                continue;
            }
            // A Windows mod may rewrite every line ending on first launch.
            // Recognize that exact transformation only on tracked updates.
            // Keep the raw digest above for the transaction's stale-file check.
            let unchanged = match previous {
                Some(p) if !p.preserve && p.hash == hash => true,
                Some(p) if !p.preserve && self.action == Action::Update => {
                    let path = root.child(name)?;
                    state::unchanged_text(&path, &hash, p, job)?
                        || new
                            .map(|n| state::unchanged_text(&path, &hash, n, job))
                            .transpose()?
                            .unwrap_or(false)
                }
                _ => false,
            };
            if unchanged {
                if new.is_some() {
                    self.changes.replacements.push(name.clone());
                } else {
                    self.changes.removals.push(name.clone());
                }
            } else if new.is_none()
                && (previous.is_some_and(|p| p.preserve)
                    || (self.kind == Kind::Server && self.action == Action::Uninstall))
            {
                self.changes.preserved.push(name.clone());
            } else {
                self.changes.conflicts.push(name.clone());
            }
        }
        if let Some(stage) = &self.stage
            && !stage.inputs.downloads.is_empty()
        {
            // all_new checked these paths. Recheck the absence under the
            // transaction lock and at publication, just like ZIP members.
            for (path, _) in &stage.inputs.downloads {
                job.check()?;
                ensure!(
                    self.expected.insert(path.clone(), None).is_none(),
                    "Duplicate pack path"
                );
                self.changes.additions.push(path.clone());
            }
            self.changes
                .additions
                .sort_by_cached_key(|name| name.to_lowercase());
        }
        self.approve_alternates(job)
    }
    pub fn root(&self) -> &Root {
        &self.root
    }
    pub fn replaces(&self, path: &str) -> bool {
        let key = path.to_lowercase();
        self.content.entries().contains_key(&key)
            || self.stage.as_ref().is_some_and(|stage| {
                stage
                    .inputs
                    .downloads
                    .iter()
                    .any(|(name, _)| name.to_lowercase() == key)
            })
    }
    pub fn descriptor(&self) -> Option<&Descriptor> {
        self.content.pack().ok()?.descriptor.as_ref()
    }
    fn estimate(&self, job: &Job) -> Result<Space> {
        let staged = self
            .changes
            .additions
            .iter()
            .chain(&self.changes.replacements)
            .chain(&self.changes.conflicts)
            .filter_map(|path| self.content.entries().get(&path.to_lowercase()))
            .map(|v| v.bytes)
            .sum();
        Space::estimate(
            &self.root,
            staged,
            self.stage.is_some() && self.action != Action::FilesOnly,
            job,
        )
    }

    /// Re-check the inputs before stopping an active server, and once more
    /// after stopping it and taking the write lock.
    pub fn verify_inputs(&self, job: &Job) -> Result<()> {
        self.verify_for(Start::default(), job)
    }
    pub fn verify_for(&self, options: Start, job: &Job) -> Result<()> {
        job.check()?;
        validate_folder(&self.root)?;
        if self.kind == Kind::Server {
            self.estimate(job)?.for_start(options).check()?;
        }
        self.verify_files(job)
    }
    fn verify_files(&self, job: &Job) -> Result<()> {
        let rows = self.expected.iter().collect::<Vec<_>>();
        let root = &self.root;
        job.map_files(rows.len(), "Verifying reviewed files", |i| {
            let (name, expected) = rows[i];
            ensure!(
                fingerprint(&root.child(name)?)? == *expected,
                "{name} changed after review. Review again."
            );
            Ok(())
        })?;
        Ok(())
    }
    fn recheck(&self, job: &Job) -> Result<()> {
        self.verify_files(job)?;
        if self.kind == Kind::Server {
            backup::assert_world_idle(&self.root)?;
        }
        Ok(())
    }
    pub fn apply(
        &self,
        web: &Web,
        resolutions: &Decisions,
        allow_world: bool,
        job: &Job,
    ) -> Result<Option<Backup>> {
        Ok(self
            .execute(
                web,
                resolutions,
                Start {
                    allow_world,
                    ..Default::default()
                },
                Execution::Apply,
                job,
            )?
            .backup
            .take())
    }
    /// Desktop installation owns the boot process until it is registered.
    pub fn install(
        &self,
        web: &Web,
        resolutions: &Decisions,
        options: Start,
        job: &Job,
    ) -> Result<Installation> {
        self.execute(web, resolutions, options, Execution::Install, job)
    }
    /// Commit the memory choice shown in a first-install review with the
    /// player files. Do not change a single preference if installation fails.
    pub fn install_client(
        &self,
        web: &Web,
        resolutions: &Decisions,
        gb: f64,
        stamp: Option<&str>,
        job: &Job,
    ) -> Result<Installation> {
        ensure!(
            self.kind == Kind::Client && self.action == Action::Install,
            "Review a new client pack first"
        );
        self.execute(
            web,
            resolutions,
            Start::default(),
            Execution::ClientMemory { gb, stamp },
            job,
        )
    }
    pub fn install_new(
        &self,
        web: &Web,
        resolutions: &Decisions,
        options: Start,
        record: &super::operations::Ticket,
        job: &Job,
    ) -> Result<Installation> {
        ensure!(
            self.kind == Kind::Server
                && options.new_server
                && record.purpose.new_server()
                && (self.action == Action::FilesOnly)
                    == (record.purpose == super::operations::Purpose::Import),
            "Wrong setup operation"
        );
        self.execute(web, resolutions, options, Execution::NewServer(record), job)
    }
    fn execute(
        &self,
        web: &Web,
        resolutions: &Decisions,
        options: Start,
        execution: Execution<'_>,
        job: &Job,
    ) -> Result<Installation> {
        job.check()?;
        let validate = !matches!(execution, Execution::Apply);
        if options.import_before_start {
            ensure!(
                matches!(execution, Execution::NewServer(_))
                    && self.kind == Kind::Server
                    && self.action == Action::Install
                    && options.new_server
                    && !options.running
                    && !options.test_before_update,
                "Import before startup requires a new, stopped server."
            );
        }
        if self.kind == Kind::Server && self.stage.is_some() && self.action != Action::FilesOnly {
            ensure!(
                options.accept || self.accept || install::eula_accepted(&self.root)?,
                "Accept the Minecraft EULA first"
            );
        }
        ensure!(
            !self.retained_world_risk || options.allow_world,
            "Confirm the risk to existing worlds before changing runtime"
        );
        self.validate_choices(resolutions)?;
        let root = &self.root;
        validate_folder(root)?;
        if validate && self.kind == Kind::Server {
            if options.new_server {
                check_destination(root)?;
            }
            self.estimate(job)?.for_start(options).check()?;
        }
        let mut content = self.content.clone();
        let mut batch = Batch::start(root)?;
        let _settings = root.guard(".minecraft-core-settings.lock")?;
        if options.new_server {
            // Recheck after taking both leases. Another profile might have
            // installed into this destination since the review.
            check_destination(root)?;
        }
        self.recheck(job)?;
        if let Execution::ClientMemory { gb, stamp } = execution {
            let mut prefs = crate::control::Client::load(root)?;
            ensure!(
                prefs.stamp.as_deref() == stamp,
                "Client settings changed. Review the pack again."
            );
            prefs.max_memory = gb;
            let bytes = serde_json::to_vec_pretty(&prefs.revised(root)?)?;
            batch.put_checked(crate::profile::CLIENT_CONFIG, &bytes, stamp)?;
        }
        let mut backup = None;
        let mut revision = 0;
        if self.kind == Kind::Server {
            if fs::read_dir(root.path())?.any(|entry| {
                entry.is_ok_and(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    !transaction::internal(&n) && !n.eq_ignore_ascii_case("backups")
                })
            }) {
                backup = Some(backup::create(root, Scope::Full, "pre-update", job)?);
            }
            let mut next = self
                .config
                .as_ref()
                .context("Missing server configuration")?
                .next(root)?;
            if let (Some(stage), Content::Pack(installed)) = (&self.stage, &content) {
                installed.runtime.server_config(&mut next);
                if !install::eula_accepted(root)? {
                    ensure!(
                        options.accept || self.accept,
                        "Accept the Minecraft EULA first"
                    );
                    batch.put("eula.txt", b"eula=true\n")?;
                }
                let mut props = if root.child("server.properties")?.try_exists()? {
                    Properties::load(root)?
                } else if let Some(item) = installed.entries.get("server.properties") {
                    let mut props = Properties::parse(&stage.bytes(&item.path, 1 << 20)?)?;
                    // Archives cannot enable remote control, supply passwords,
                    // or opt the host into unauthenticated multiplayer.
                    for (key, value) in [
                        ("enable-rcon", "false"),
                        ("rcon.password", ""),
                        ("enable-query", "false"),
                        ("online-mode", "true"),
                    ] {
                        if props.get(key).is_some() {
                            props.set(key, value)?;
                        }
                    }
                    if let Some(level) = props.get("level-name") {
                        storage::simple_name(level)?;
                    }
                    props
                } else {
                    Properties::default()
                };
                props.network(next.port, next.network_access == "loopback")?;
                batch.put("server.properties", &props.bytes())?;
            }
            revision = next.content_revision;
            if let Content::Pack(installed) = &mut content {
                installed.revision = revision;
            }
            content.summary(&mut next, self.action)?;
            next.stage(root, &mut batch)?;
        }
        let setup = self.stage_files(&mut content, &mut batch, resolutions, web, job)?;
        if let Some(prepared) = setup.server {
            prepared.stage(&mut batch, root, job)?;
        }
        let prepared_java = setup.java;
        ensure!(
            !options.import_before_start || prepared_java.is_some(),
            "Prepare Java before importing a world."
        );
        if self.kind == Kind::Server {
            if let Some(folder) = &self.archive_root
                && let Content::Pack(pack) = &content
            {
                batch.json(
                    ROOT_SELECTION,
                    &Selection {
                        fingerprint: pack.fingerprint()?,
                        folder: folder.clone(),
                    },
                )?;
            } else if root.child(ROOT_SELECTION)?.try_exists()? {
                batch.remove(ROOT_SELECTION)?;
            }
            content.save(
                &mut batch,
                root,
                self.action,
                revision,
                backup.as_ref().map(|b| b.name.as_str()),
            )?;
            if let Execution::NewServer(ticket) = execution {
                ticket.receipt(root, &mut batch)?;
            }
        } else if self.stage.is_some() {
            state::save_client(&mut batch, content.pack()?, self.multimc)?;
        } else {
            batch.remove(state::CLIENT)?;
        }
        self.recheck(job)?;
        let mut result = if validate
            && self.kind == Kind::Server
            && let Some(java) = &prepared_java
        {
            let rt = &content.pack()?.runtime;
            let _backups = root.guard(".minecraft-core-backup.lock")?;
            if !options.running && !options.test_before_update {
                // Nothing can mutate the world here. Keep the journal and
                // both leases until file validation succeeds, without
                // copying the entire world just to change a few pack files.
                batch.commit_checked(job, |dir| health::check_files(dir, rt, job).map(drop))?;
                Installation::default()
            } else {
                batch.publish_prepared(
                    job,
                    options.test_before_update,
                    |dir| health::prepare_world(dir, java, rt, job),
                    |dir, lease| {
                        if lease.is_some() && !options.running {
                            health::check_files(dir, rt, job)
                        } else {
                            health::validate(dir, java, rt, lease, options.running, job)
                        }
                    },
                )?
            }
        } else {
            if self.kind == Kind::Server {
                job.begin_commit()?;
            }
            batch.commit(job)?;
            Installation::default()
        };
        if let Some(java) = prepared_java {
            install::finish_java(root, &java, job);
        }
        result.backup = backup;
        Ok(result)
    }
}
mod restore;
pub use restore::{RestorePoint, rollback, rollback_verified};

#[cfg(test)]
mod streaming {
    use super::*;
    use std::io::Write;

    #[test]
    fn zip_review_keeps_one_snapshot_without_loose_candidates() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::create(&temp.path().join("server"))?;
        let web = Web::new(&Root::create(&temp.path().join("profile"))?)?;
        let job = Job::observed();
        let path = temp.path().join("server.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path)?);
        for n in 0..32 {
            zip.start_file(
                format!("Pack/config/Mod-{n}.toml"),
                zip::write::SimpleFileOptions::default(),
            )?;
            writeln!(zip, "size = {n}")?;
        }
        drop(zip.finish()?);
        let pack = super::super::remote::local(&path, &job)?;
        fs::write(&path, b"the original was replaced")?;
        let review = Review::files_only(&root, &pack, &web, &job)?;
        drop(pack);
        assert_eq!(review.changes.additions.len(), 32);
        assert!(
            fs::read_dir(review.stage.as_ref().unwrap().root.path())?
                .next()
                .is_none(),
            "ZIP review expanded the approved files into a second folder"
        );
        review.apply(&web, &Decisions::new(), false, &job)?;
        let steps = job.take_steps();
        assert!(
            steps.iter().any(|s| s == "Preparing pack files"),
            "A large install showed no progress while writing the pack files"
        );
        for n in 0..32 {
            assert_eq!(
                fs::read_to_string(root.child(&format!("config/Mod-{n}.toml"))?)?,
                format!("size = {n}\n")
            );
        }
        Ok(())
    }
}
