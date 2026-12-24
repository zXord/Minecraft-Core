//! A game directory holds its own mods and options, but a personal profile
//! has one physical saves directory. Move it by rename, never by copying the
//! worlds. The old profile plus the move intent can undo an interrupted switch.
use super::*;
use crate::{profile::ownership::FolderId, storage::optional_meta};

pub(super) fn has_saves(root: &Root) -> Result<bool> {
    let folder = root.child("saves")?;
    Ok(folder.try_exists()? && fs::read_dir(folder)?.next().transpose()?.is_some())
}

pub(crate) struct WorldSource {
    pub game: Root,
    pub previous: Option<Version>,
}

impl Instance {
    // Early previews could leave all the saves in an inactive installation.
    // Consult those folders only when the active installation is empty.
    pub(super) fn previous_worlds(&self, saved: &[Version]) -> Result<Option<(usize, Root)>> {
        let mut found = None;
        for (i, version) in saved.iter().enumerate() {
            if let Some(id) = version.folder
                && !self.base_root()?.child(&relative(id))?.try_exists()?
            {
                continue;
            }
            let game = self.version_root(version.folder)?;
            if has_saves(&game)? {
                ensure!(
                    found.is_none(),
                    "Multiple saved versions have worlds. Move each set to a separate profile before switching."
                );
                found = Some((i, game));
            }
        }
        Ok(found)
    }

    pub(crate) fn worlds(&self) -> Result<Option<WorldSource>> {
        let game = self.root()?;
        if has_saves(&game)? {
            return Ok(Some(WorldSource {
                game,
                previous: None,
            }));
        }
        let mut saved = self.saved_versions()?;
        Ok(self.previous_worlds(&saved)?.map(|(i, game)| WorldSource {
            game,
            previous: Some(saved.swap_remove(i)),
        }))
    }
}

/// A second launcher can have a world open without holding our runtime lock.
/// Probe existing locks only. Never create or truncate a world's session.lock.
fn check_idle(folder: &Path) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if !optional_meta(&path)?.is_some_and(|m| m.is_dir()) {
            continue;
        }
        let lock = Root::open(&path)?.child("session.lock")?;
        if lock.try_exists()? {
            let file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(lock)
                .context("Close Minecraft before switching versions.")?;
            file.try_lock()
                .map_err(|_| anyhow::anyhow!("Close Minecraft before switching versions."))?;
        }
    }
    Ok(())
}

const CHANGED: &str = "The saves folder changed. Check both game folders before trying again.";

/// Paths come exclusively from the registered profile and a validated UUID.
/// Folder IDs also prevent recovery from adopting replacement folders.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldMove {
    from: Option<Uuid>,
    to: Option<Uuid>,
    source: FolderId,
    destination: FolderId,
    saves: FolderId,
}

impl WorldMove {
    fn prepare(
        source: &Root,
        destination: &Root,
        from: Option<Uuid>,
        to: Option<Uuid>,
    ) -> Result<Self> {
        ensure!(
            !has_saves(destination)?,
            "Both versions have saves. Move one set to a separate profile first. Neither set was changed."
        );
        let saves = source.child("saves")?;
        check_idle(&saves)?;
        Ok(Self {
            from,
            to,
            source: FolderId::read(source.path())?,
            destination: FolderId::read(destination.path())?,
            saves: FolderId::read(&saves)?,
        })
    }

    fn transfer(&self, source: &Root, destination: &Root) -> Result<()> {
        let from = source.child("saves")?;
        let to = destination.child("saves")?;
        ensure!(
            FolderId::read(source.path())? == self.source
                && FolderId::read(destination.path())? == self.destination
                && FolderId::read(&from)? == self.saves,
            "{CHANGED}"
        );
        // Only an empty folder can be removed, even if another writer races us.
        if to.try_exists()? {
            fs::remove_dir(&to).context(CHANGED)?;
        }
        fs::rename(from, &to)
            .context("Could not move the saves folder. Close Minecraft and try again.")?;
        ensure!(FolderId::read(&to)? == self.saves, "{CHANGED}");
        Ok(())
    }

    fn at_source(&self, source: &Root) -> Result<bool> {
        ensure!(FolderId::read(source.path())? == self.source, "{CHANGED}");
        let folder = source.child("saves")?;
        if !folder.try_exists()? {
            return Ok(false);
        }
        ensure!(FolderId::read(&folder)? == self.saves, "{CHANGED}");
        Ok(true)
    }

    fn undo(&self, source: &Root, destination: &Root) -> Result<()> {
        if !self.at_source(source)? {
            let from = destination.child("saves")?;
            ensure!(
                FolderId::read(destination.path())? == self.destination
                    && FolderId::read(&from)? == self.saves,
                "{CHANGED}"
            );
            check_idle(&from)?;
            let to = source.child("saves")?;
            ensure!(!to.try_exists()?, "{CHANGED}");
            fs::rename(from, to)?;
            ensure!(self.at_source(source)?, "{CHANGED}");
        }
        Ok(())
    }
}

impl Profile {
    pub(super) fn commit_version(
        &mut self,
        index: usize,
        next: Instance,
        source: Option<WorldSource>,
        destination: &Root,
        staged: Option<tempfile::TempDir>,
    ) -> Result<()> {
        let to = next.library()?.key();
        let activate = |data: &mut Data| {
            data.instances[index] = next;
            Ok(())
        };
        let Some(worlds) = source.filter(|s| s.game != *destination) else {
            if has_saves(destination)? {
                check_idle(&destination.child("saves")?)?;
            }
            self.edit(activate)?;
            if let Some(folder) = staged {
                let _ = folder.keep();
            }
            return Ok(());
        };

        let source = &worlds.game;
        let item = &self.data.instances[index];
        let _locks;
        let from = if let Some(saved) = worlds.previous {
            self.check_folder(source, Kind::Client)?;
            _locks = (
                source.guard(".minecraft-core-runtime.lock")?,
                transaction::writer(source)?,
            );
            let config = Client::load(source)?;
            let game = Instance::standalone(&item.name, source.path())?;
            ensure!(
                config.local_runtime(&game)? == saved.runtime
                    && config.personal_pack == saved.pack
                    && saved.folder.is_none_or(|id| config
                        .extra
                        .get(VERSION_ID)
                        .and_then(Value::as_str)
                        == Some(&id.simple().to_string())),
                "The saved version containing your worlds changed. Check its game files first."
            );
            saved.folder
        } else {
            item.library()?.key()
        };
        let intent = WorldMove::prepare(source, destination, from, to)?;
        self.edit(|data| {
            data.instances[index]
                .extra
                .insert(PENDING.into(), serde_json::to_value(&intent)?);
            Ok(())
        })?;
        // A TempDir automatically deletes its contents on Drop. It must give
        // up ownership before a single user file is allowed into the folder.
        if let Some(folder) = staged {
            let _ = folder.keep();
        }
        if let Err(error) = intent
            .transfer(source, destination)
            .and_then(|()| self.edit(activate))
        {
            intent.undo(source, destination).context(CHANGED)?;
            self.clear_world_move(index)?;
            return Err(error);
        }
        Ok(())
    }

    fn clear_world_move(&mut self, index: usize) -> Result<()> {
        self.edit(|data| {
            data.instances[index].extra.remove(PENDING);
            Ok(())
        })
    }

    pub(crate) fn recover_world_move(&mut self) -> Result<()> {
        let Some(item) = self.data.selected() else {
            return Ok(());
        };
        let Some(record) = item.extra.get(PENDING) else {
            return Ok(());
        };
        ensure!(item.is_standalone(), "{CHANGED}");
        let index = self.data.index(&item.id)?;
        let intent = WorldMove::deserialize(record).context(CHANGED)?;
        let book = item.library()?;
        ensure!(
            intent.from != intent.to
                && book.key() != intent.to
                && (book.key() == intent.from
                    || book.saved.iter().any(|v| v.folder == intent.from)),
            "{CHANGED}"
        );
        let source = item.version_root(intent.from)?;
        self.check_folder(&source, Kind::Client)?;
        let _game = source.guard(".minecraft-core-runtime.lock")?;
        let _writer = transaction::writer(&source)?;
        if !intent.at_source(&source)? {
            let target = item.version_root(intent.to)?;
            self.check_folder(&target, Kind::Client)?;
            let _other_game = target.guard(".minecraft-core-runtime.lock")?;
            let _other_writer = transaction::writer(&target)?;
            intent.undo(&source, &target).context(CHANGED)?;
        }
        self.clear_world_move(index)
    }
}
