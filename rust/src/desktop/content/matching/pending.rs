//! Only new, user-imported JARs are searched. Suggestions belong to the
//! instance and file digest, never just a filename shared by several servers.
use super::*;
use crate::storage;
use sha2::{Digest, Sha256};

fn path(profile: &Root, id: &str, location: Location) -> Result<PathBuf> {
    let id = hex::encode(Sha256::digest(id.as_bytes()));
    profile.child(&format!("config/pending-{id}-{}.json", location.kind()))
}

pub(in crate::desktop::content) fn read_pending(
    profile: &Root,
    id: &str,
    location: Location,
    items: &[Item],
) -> Result<BTreeMap<String, Candidate>> {
    let mut stored: BTreeMap<String, Candidate> =
        storage::read_or_default(&path(profile, id, location)?)?;
    let eligible = items
        .iter()
        .filter(|v| !v.managed && v.project_id.is_empty())
        .map(item_key)
        .collect::<BTreeSet<_>>();
    stored.retain(|key, choice| {
        eligible.contains(key)
            && choice.releases.len() <= 10
            && choice.selected.is_none_or(|i| i < choice.releases.len())
            && choice.releases.iter().all(|r| {
                r.kind == location.kind()
                    && r.project == choice.hit.project_id
                    && r.validate().is_ok()
            })
    });
    Ok(stored)
}

#[derive(Default)]
pub(in crate::desktop::content) struct ImportMatches {
    queue: BTreeMap<String, Item>,
    active: Option<(String, Lookup<Option<Candidate>>)>,
}
impl ImportMatches {
    pub(super) fn contains(&self, key: &str) -> bool {
        self.searching(key) || self.queue.contains_key(key)
    }

    pub(super) fn skip(&mut self, key: &str) {
        self.queue.remove(key);
        if self.active.as_ref().is_some_and(|(k, _)| k == key) {
            self.active = None;
        }
    }
    pub(in crate::desktop::content) fn searching(&self, key: &str) -> bool {
        self.active.as_ref().is_some_and(|(k, _)| k == key)
    }
    pub(in crate::desktop::content) fn queue(&mut self, files: &BTreeSet<String>, items: &[Item]) {
        if files.is_empty() {
            return;
        }
        for item in items {
            if !item.managed
                && item.enabled
                && item.project_id.is_empty()
                && files.contains(&item.file.to_lowercase())
            {
                self.queue
                    .entry(item_key(item))
                    .or_insert_with(|| item.clone());
            }
        }
    }
}

impl Desktop {
    pub(in crate::desktop::content::matching) fn persist_matches(&mut self) -> Result<()> {
        let path = path(&self.profile.root, &self.id(), self.content.location)?;
        if self.content.suggestions.is_empty() && !path.try_exists()? {
            return Ok(());
        }
        for choice in self.content.suggestions.values_mut() {
            for version in &mut choice.releases {
                version.changelog.clear();
                version.dependencies.clear();
                version.mc.clear();
                version.loaders.clear();
            }
        }
        storage::write_json(&path, &self.content.suggestions)
    }

    pub(in crate::desktop::content) fn imported_matches(&mut self) -> Result<()> {
        if !self.content.checked
            || self.content.data.managed
            || self.content.location != Location::Mods
        {
            return Ok(());
        }
        if let Some((key, worker)) = self.content.import_matches.active.take() {
            let mut worker = Some(worker);
            let Some(result) = Lookup::poll(&mut worker) else {
                self.content.import_matches.active = Some((key, worker.expect("pending lookup")));
                return Ok(());
            };
            match result {
                Ok(Some(choice)) => {
                    self.content.suggestions.insert(key, choice);
                    self.persist_matches()?;
                }
                Ok(None) => {}
                Err(e) => self.log(format!("Modrinth matching failed. {e}"), true),
            }
        }
        if let Some((key, item)) = self.content.import_matches.queue.pop_first() {
            let instance = self.selected()?.clone();
            let (_, loader) = self.content.current_target();
            let lookup = Lookup::with_job(self, move |web, job| {
                let root = instance.root()?;
                let path = Store::new(&root, instance.kind).path(&item)?;
                ensure!(
                    storage::sha256(&path)? == item.sha256,
                    "The imported file changed"
                );
                let candidate = suggest(web, &path, &item, &loader, job)?;
                job.check()?;
                ensure!(
                    storage::sha256(&path)? == item.sha256,
                    "The imported file changed"
                );
                Ok(candidate)
            });
            self.content.import_matches.active = Some((key, lookup));
        }
        Ok(())
    }
}
