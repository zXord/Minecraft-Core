//! Session-local declarations for installed Modrinth versions. The update
//! scan already has these; reviewing one row must not fetch every mod again.
//! Never use this cache to select artifacts or authorize a replacement.
use super::{Dependency, Release};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

type Entry = (String, String);

#[derive(Clone, Default)]
pub(crate) struct Requirements {
    versions: Arc<Mutex<BTreeMap<Entry, Vec<Dependency>>>>,
}

impl Requirements {
    pub(crate) fn remember(&self, release: &Release) {
        if release.kind != "mod" || release.project.is_empty() || release.id.is_empty() {
            return;
        }
        let mut versions = self.versions.lock().unwrap_or_else(|e| e.into_inner());
        if versions.len() >= 2048 {
            versions.clear();
        }
        let rules = release
            .dependencies
            .iter()
            .filter(|d| {
                d.dependency_type == "incompatible"
                    || d.dependency_type == "required" && d.pin().is_some()
            })
            .cloned()
            .collect();
        versions.insert((release.project.clone(), release.id.clone()), rules);
    }

    pub(crate) fn known(&self, project: &str, version: &str) -> Option<Vec<Dependency>> {
        self.versions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(project.to_owned(), version.to_owned()))
            .cloned()
    }
}
