//! Move a whole client, including inactive versions. File work is done on
//! a worker. Only the final directory rename and settings swap need the same
//! short service lock as launch and version selection.
use super::{ownership::FolderId, *};
use crate::{
    control::Hub,
    job::Job,
    storage::{optional_meta, overlaps, same_path, simple_name},
};

mod transfer;
pub(crate) use transfer::Cleanup;
use transfer::Staged;
#[cfg(test)]
mod tests;

const PENDING: &str = "pendingClientMove";
const CHANGED: &str = "This folder or profile changed. Choose the location again.";
const IN_USE: &str = "Close Minecraft and other programs using this folder, then try again.";

pub(crate) struct Review {
    item: Instance,
    folder: FolderId,
    parent: FolderId,
    target: PathBuf,
}

pub(crate) struct Prepared {
    plan: Review,
    leases: Vec<File>,
    stage: Option<Staged>,
    job: Job,
}

/// On one volume the directory identity follows the rename. If power is
/// lost in the narrow gap before settings are saved, either location can
/// be recognized without deleting or replacing anything on startup.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    folder: FolderId,
    target: PathBuf,
}

fn safe_locations(
    launcher: &Root,
    items: &[Instance],
    item: &Instance,
    target: &Path,
) -> Result<()> {
    ensure!(
        item.kind == Kind::Client && !item.blocked,
        "Open a client profile first."
    );
    let source = &item.path;
    ensure!(
        source.is_absolute()
            && target.is_absolute()
            && source.parent().is_some()
            && target.parent().is_some()
            && target.file_name() == source.file_name(),
        "Choose a dedicated game folder."
    );
    simple_name(
        source
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid folder name")?,
    )?;
    ensure!(
        !overlaps(source, target),
        "Choose a location outside the current game folder."
    );
    ensure!(
        !overlaps(source, launcher.path()) && !overlaps(target, launcher.path()),
        "Choose a location outside the launcher settings folder."
    );
    check_dedicated_folder(source)?;
    check_dedicated_folder(target)?;
    for other in items.iter().filter(|other| other.id != item.id) {
        ensure!(
            !overlaps(source, &other.path) && !overlaps(target, &other.path),
            "This location overlaps {}. Choose a separate folder.",
            other.name
        );
    }
    Ok(())
}

impl Review {
    pub(crate) fn inspect(hub: &Hub, id: &str, parent: &Path) -> Result<Self> {
        let item = hub.find(id)?;
        let folder = FolderId::read(&item.path)?;
        let parent_id = FolderId::read_parent(parent)?;
        let target = dunce::canonicalize(parent)?.join(item.path.file_name().context(CHANGED)?);
        let review = Self {
            item,
            folder,
            parent: parent_id,
            target,
        };
        review.check(hub)?;
        Ok(review)
    }

    pub(crate) fn destination(&self) -> &Path {
        &self.target
    }
    pub(crate) fn source(&self) -> &Path {
        &self.item.path
    }
    pub(crate) fn across_drives(&self) -> bool {
        !self.folder.same_drive(&self.parent)
    }
    fn validate(&self, launcher: &Root, items: &[Instance]) -> Result<()> {
        let item = &self.item;
        ensure!(
            items.iter().any(|current| {
                current.id == item.id
                    && current.path == item.path
                    && current.kind == item.kind
                    && current.extra == item.extra
                    && current.name == item.name
                    && !current.blocked
            }),
            "{CHANGED}"
        );
        safe_locations(launcher, items, item, &self.target)?;
        ensure!(
            FolderId::read(&item.path)? == self.folder
                && FolderId::read_parent(self.target.parent().context(CHANGED)?)? == self.parent,
            "{CHANGED}"
        );
        ensure!(
            optional_meta(&self.target)?.is_none(),
            "{} already exists. Choose a different parent folder.",
            self.target.display()
        );
        let base = item.base_root()?;
        ensure!(
            same_path(base.path(), &item.path)
                && base.child(CLIENT_CONFIG)?.is_file()
                && !base.child(SERVER_CONFIG)?.try_exists()?,
            "Choose a dedicated Minecraft client folder."
        );
        if item.has_receipt() {
            ensure!(item.created_folder()? == self.folder, "{CHANGED}");
        }
        if crate::packs::state::active(&base, Kind::Client)? {
            crate::packs::plan::validate_location(&self.target)
                .context("Choose a folder inside a local drive so this pack can still be updated and repaired.")?;
        }
        item.root()?;
        Ok(())
    }
    fn check(&self, hub: &Hub) -> Result<()> {
        ensure!(
            !hub.active(&self.item.id) && !hub.hosting(&self.item.id),
            "{IN_USE}"
        );
        self.validate(&hub.profile, &hub.instances())
    }
    pub(crate) fn prepare(self, hub: &Hub, job: &Job) -> Result<Prepared> {
        let copy = self.across_drives();
        self.prepare_for(hub, job, copy)
    }
    fn prepare_for(self, hub: &Hub, job: &Job, copy: bool) -> Result<Prepared> {
        job.check()?;
        self.check(hub)?;
        let leases = removal_guards(std::slice::from_ref(&self.item)).context(IN_USE)?;
        for game in self.item.installation_roots()? {
            recovery::check_journals(&game)?;
        }
        job.report("Checking game files", 0, 0);
        let stage = if copy {
            Some(Staged::copy(&self, job)?)
        } else {
            transfer::check_tree(self.source(), job)?;
            None
        };
        self.check(hub)?;
        job.check()?;
        Ok(Prepared {
            plan: self,
            leases,
            stage,
            job: job.clone(),
        })
    }
}

fn rename(source: &Path, destination: &Path) -> Result<()> {
    ensure!(optional_meta(destination)?.is_none(), "{CHANGED}");
    #[cfg(windows)]
    crate::transaction::move_new(source, destination).context(IN_USE)?;
    #[cfg(not(windows))]
    fs::rename(source, destination).context(IN_USE)?;
    Ok(())
}

impl Prepared {
    pub(crate) fn publish(self, hub: &Hub, profile: &mut Profile) -> Result<Option<Cleanup>> {
        let id = self.plan.item.id.clone();
        hub.change_client(profile, &id, |profile| {
            self.job.check()?;
            self.plan.validate(&profile.root, &profile.data.instances)?;
            let index = profile.data.index(&id)?;
            let plan = self.plan;
            self.job.begin_commit()?;
            if let Some(stage) = self.stage {
                return stage.publish(plan, profile, index, self.leases).map(Some);
            }
            let intent = Intent {
                target: plan.target.clone(),
                folder: plan.folder.clone(),
            };
            profile.edit(|data| {
                data.instances[index]
                    .extra
                    .insert(PENDING.into(), serde_json::to_value(&intent)?);
                Ok(())
            })?;
            // The service registry is still locked. Windows requires child
            // handles to be closed while the parent directory changes name.
            drop(self.leases);
            let moved = rename(plan.source(), &plan.target);
            let result = moved.and_then(|()| {
                let next =
                    plan.item
                        .at_new_location(plan.target.clone(), &plan.folder, &plan.folder)?;
                profile.edit(|data| {
                    data.instances[index] = next;
                    Ok(())
                })
            });
            if let Err(error) = result {
                if optional_meta(plan.source())?.is_none()
                    && FolderId::read(&plan.target)? == plan.folder
                {
                    rename(&plan.target, plan.source())
                        .context("Reopen this profile to finish the move.")?;
                }
                profile.recover_client_move()?;
                return Err(error);
            }
            Ok(None)
        })
    }
}

impl Profile {
    pub(crate) fn recover_client_move(&mut self) -> Result<()> {
        let Some(item) = self.data.selected() else {
            return Ok(());
        };
        let Some(record) = item.extra.get(PENDING) else {
            return Ok(());
        };
        let intent = Intent::deserialize(record).context(CHANGED)?;
        let index = self.data.index(&item.id)?;
        safe_locations(&self.root, &self.data.instances, item, &intent.target)?;
        let mut next = if optional_meta(&item.path)?.is_some() {
            ensure!(FolderId::read(&item.path)? == intent.folder, "{CHANGED}");
            item.clone()
        } else {
            item.at_new_location(intent.target, &intent.folder, &intent.folder)
                .context("Reconnect the drive containing your moved profile and try again.")?
        };
        next.extra.remove(PENDING);
        ensure!(
            next.base_root()?.child(CLIENT_CONFIG)?.is_file(),
            "{CHANGED}"
        );
        self.edit(|data| {
            data.instances[index] = next;
            Ok(())
        })
    }
}
