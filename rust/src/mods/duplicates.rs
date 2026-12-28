//! Explicitly resolve active duplicates that predate replacement records.
//! A duplicate is scoped to one physical folder. Never combine a mod with
//! another mod that merely bundles it, or a server file with its player copy.
use super::*;
use std::{collections::HashMap, sync::Arc};

pub(crate) type Duplicates = HashMap<usize, Arc<[usize]>>;

#[cfg(test)]
mod tests;

pub(crate) fn duplicates(items: &[Item]) -> Duplicates {
    let mut candidates = HashMap::<_, Vec<_>>::new();
    for (i, item) in items.iter().enumerate() {
        if !item.enabled || item.managed || item.location == Location::Unassigned {
            continue;
        }
        // The loader's primary id is authoritative for JARs. A ZIP has no
        // such id, so require explicit catalog matches for both releases.
        let id = match item.location {
            Location::Mods | Location::Shared => &item.info.id,
            _ if !item.version_id.is_empty() => &item.project_id,
            _ => continue,
        };
        if !id.is_empty() {
            candidates.entry((item.location, id)).or_default().push(i);
        }
    }
    let mut found = Duplicates::new();
    for group in candidates.into_values().filter(|g| g.len() > 1) {
        let members: Arc<[usize]> = group.into();
        for &i in members.iter() {
            found.insert(i, members.clone());
        }
    }
    found
}

/// The exact keep button pressed by the owner, plus the other filenames
/// shown in the confirmation. Never pick a winner by sort order.
#[derive(Clone)]
pub struct KeepCopy {
    pub keep: Item,
    pub others: Vec<Item>,
}

fn same_file(a: &Item, b: &Item) -> bool {
    a.location == b.location
        && rows::same(a, b)
        && a.version_id == b.version_id
        && a.project_id == b.project_id
        && a.version == b.version
        && a.name == b.name
        && a.installation.last_updated == b.installation.last_updated
        && a.info.id == b.info.id
        && a.matched == b.matched
        && a.installation.required_asset == b.installation.required_asset
        && a.managed == b.managed
}

impl Store<'_> {
    /// Re-read the inventory under the write lock. A change to either file,
    /// a newly added third copy or a host ownership change cancels the edit.
    pub fn keep_copies(&self, choices: &[KeepCopy], job: &Job) -> Result<usize> {
        ensure!(!choices.is_empty(), "Choose a file to keep.");
        let mut batch = if choices.iter().any(|c| c.keep.location == Location::Mods) {
            Batch::start(self.root)?
        } else {
            self.batch()?
        };
        let writer = self.writer(job)?;
        let mut retired = replacements::Replacements::default();
        let mut checked = HashMap::new();
        let mut decided = std::collections::HashSet::new();
        let mut count = 0;
        for choice in choices {
            job.check()?;
            let keep = &choice.keep;
            let location = keep.location;
            let (items, groups) = match checked.entry(location) {
                std::collections::hash_map::Entry::Occupied(v) => v.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => {
                    let items = self.list(location, job)?;
                    let groups = duplicates(&items);
                    v.insert((items, groups))
                }
            };
            const CHANGED: &str = "These copies changed. Refresh Content before choosing again.";
            let index = items
                .iter()
                .position(|v| same_file(v, keep))
                .context(CHANGED)?;
            let group = groups.get(&index).context(CHANGED)?;
            ensure!(
                decided.insert((location, group[0])),
                "Choose just one copy in each folder."
            );
            ensure!(
                group.len() == choice.others.len() + 1
                    && group
                        .iter()
                        .all(|&i| i == index
                            || choice.others.iter().any(|v| same_file(&items[i], v))),
                CHANGED
            );
            for &i in group.iter() {
                job.check()?;
                let item = &items[i];
                let active = writer.verify(item)?;
                // Both names would share a receipt. Never remove a receipt
                // that also describes a disabled or manually restored file.
                ensure!(
                    !self
                        .root
                        .child(&format!("{active}.disabled"))?
                        .try_exists()?,
                    CHANGED
                );
                let receipt = self.manifest(location, &item.file)?;
                let path = self.root.child(&receipt)?;
                let stamp = fingerprint(&path)?;
                if let Some(hash) = &stamp {
                    let meta: Value = crate::storage::read_json(&path)?;
                    ensure!(
                        meta["sha256"]
                            .as_str()
                            .is_none_or(|s| s.is_empty() || s.eq_ignore_ascii_case(&item.sha256))
                            && meta["projectId"].as_str().unwrap_or_default() == item.project_id
                            && meta["versionId"].as_str().unwrap_or_default() == item.version_id,
                        CHANGED
                    );
                    batch.verified_input(&receipt, hash)?;
                }
                if i == index {
                    batch.verified_input(&active, &item.sha256)?;
                    continue;
                }
                let archive = format!(
                    "minecraft-core-state/replaced-content/{}/{}/{}",
                    self.dir(location)?,
                    item.sha256,
                    item.file
                );
                batch.preserve_checked(&active, &item.sha256, &archive)?;
                if let Some(hash) = stamp {
                    batch.preserve_checked(&receipt, &hash, &format!("{archive}.json"))?;
                }
                if self.kind == Kind::Server {
                    retired.record(item, keep);
                }
                count += 1;
            }
        }
        retired.stage(self.root, &mut batch)?;
        batch.commit(job)?;
        Ok(count)
    }
}
