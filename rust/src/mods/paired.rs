//! A paired client shares a game directory with the player's own additions.
//! Read the actual pack receipt under the transaction lock once per write.
//! Never grant write permission on the strength of a UI row or file digest.
use super::*;
use crate::packs::state::{self, Installed};
use std::{cell::OnceCell, ops::Deref};

pub(super) fn owns(pack: &Installed, location: Location, name: &str) -> bool {
    let key = format!("{}/{}", location.folder(), name.to_lowercase());
    pack.entries.contains_key(&key) || pack.entries.contains_key(&format!("{key}.disabled"))
}

pub(super) struct Writer<'a> {
    store: &'a Store<'a>,
    pub(super) pack: Option<Installed>,
    ids: OnceCell<BTreeMap<String, String>>,
    job: &'a Job,
}

impl<'a> Deref for Writer<'a> {
    type Target = Store<'a>;
    fn deref(&self) -> &Self::Target {
        self.store
    }
}

impl Store<'_> {
    /// Match the verified Modrinth artifact, independent of the name a pack
    /// author gave it. File size is just a shortcut to avoid hashing all JARs.
    pub(super) fn included_artifact<'a>(
        &self,
        items: &'a [Item],
        release: &Release,
        job: &Job,
    ) -> Result<Option<&'a Item>> {
        if self.kind != Kind::Client || release.artifact.sha512.is_none() {
            return Ok(None);
        }
        for item in items.iter().filter(|item| {
            item.managed
                && item.enabled
                && item.location.kind() == release.kind
                && Some(item.bytes) == release.artifact.size
        }) {
            job.check()?;
            if release.artifact.matches_with_job(&self.path(item)?, job)? {
                return Ok(Some(item));
            }
        }
        Ok(None)
    }

    pub(super) fn writer<'a>(&'a self, job: &'a Job) -> Result<Writer<'a>> {
        Ok(Writer {
            store: self,
            pack: self.client_pack()?,
            ids: OnceCell::new(),
            job,
        })
    }

    pub(super) fn client_pack(&self) -> Result<Option<Installed>> {
        if self.kind != Kind::Client {
            return Ok(None);
        }
        state::read(self.root, Kind::Client)
    }
}

impl Writer<'_> {
    /// A different filename is still a duplicate if the loader sees the same
    /// primary mod ID. Nested or bundled libraries can safely be shared.
    pub(super) fn check_identity(&self, info: &Metadata) -> Result<()> {
        let Some(pack) = &self.pack else {
            return Ok(());
        };
        if info.id.is_empty() {
            return Ok(());
        }
        if self.ids.get().is_none() {
            let mods = pack
                .entries
                .iter()
                .filter_map(|(key, entry)| {
                    let name = key.strip_prefix("mods/")?;
                    (!name.contains('/') && name.ends_with(".jar")).then_some(&entry.path)
                })
                .collect::<Vec<_>>();
            let root = self.root;
            let found = self
                .job
                .map_files(mods.len(), "Checking modpack files", |i| {
                    let path = root.child(mods[i])?;
                    Ok(primary(&path)
                        .ok()
                        .filter(|item| !item.id.is_empty())
                        .map(|item| (item.id.to_lowercase(), mods[i].clone())))
                })?;
            let _ = self.ids.set(found.into_iter().flatten().collect());
        }
        if let Some(path) = self
            .ids
            .get()
            .and_then(|ids| ids.get(&info.id.to_lowercase()))
        {
            anyhow::bail!("{} is already included in your modpack ({path}).", info.id);
        }
        Ok(())
    }
}
