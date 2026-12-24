//! A few exports mark every mod as required on both sides. Offer the host
//! reversible server-only exceptions before downloading any of the JARs.
//! Exact choices are part of the installed fingerprint, never the client archive.
use super::{Bundle, Choice, Entry, Payload};
use crate::{job::Job, net::Web, profile::Kind};
use anyhow::{Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Debug, Default)]
pub struct ServerAdvice {
    pub(super) all_shared: bool,
    pub player_only: Vec<Choice>,
    pub unavailable: bool,
}

impl ServerAdvice {
    pub fn recommended(&self) -> Vec<String> {
        self.player_only
            .iter()
            .map(|item| item.id.clone())
            .collect()
    }
}

#[derive(Deserialize)]
struct Project {
    id: String,
    project_type: String,
    client_side: String,
    server_side: String,
    versions: Vec<String>,
}

pub(super) fn omission(key: &str, sha512: &str) -> String {
    let digest = Sha256::digest(format!("{key}\0{sha512}").as_bytes());
    format!("omit-{}", hex::encode(&digest[..24]))
}

pub(super) struct Selection<'a> {
    selected: HashSet<&'a str>,
    skipped: HashSet<&'a str>,
}

impl Selection<'_> {
    pub(super) fn includes(&self, entry: &Entry) -> bool {
        !self.skipped.contains(entry.path.as_str())
            && entry
                .optional
                .as_deref()
                .is_none_or(|id| self.selected.contains(id))
    }
}

impl Bundle {
    pub(super) fn selection<'a>(&'a self, choices: &'a [String]) -> Result<Selection<'a>> {
        let selected: HashSet<_> = choices.iter().map(String::as_str).collect();
        let known: HashSet<_> = self
            .optional
            .iter()
            .chain(self.server_advice.player_only.iter())
            .map(|item| item.id.as_str())
            .collect();
        ensure!(
            selected.len() == choices.len() && selected.is_subset(&known),
            "Invalid optional file selection"
        );
        let skipped = self
            .server_advice
            .player_only
            .iter()
            .filter(|c| selected.contains(c.id.as_str()))
            .map(|c| c.path.as_str())
            .collect();
        Ok(Selection { selected, skipped })
    }

    pub(crate) fn server_options(
        &mut self,
        web: &Web,
        saved: Option<&[String]>,
        job: &Job,
    ) -> Result<()> {
        self.advise(saved, job, |ids| {
            crate::catalog::project_batch(web, ids, job)
        })
    }

    fn advise(
        &mut self,
        saved: Option<&[String]>,
        job: &Job,
        fetch: impl Fn(&[&str]) -> Result<Vec<Project>> + Sync,
    ) -> Result<()> {
        job.check()?;
        if self.side != Kind::Server || self.format != super::Format::Mrpack {
            return Ok(());
        }
        let mut advice = ServerAdvice {
            all_shared: self.server_advice.all_shared,
            ..Default::default()
        };
        let mut candidates = Vec::new();
        let previous = saved.map(|ids| ids.iter().collect::<HashSet<_>>());
        for (key, entry) in &self.entries {
            if !entry.shared_required || !super::comparison::jar(key) {
                continue;
            }
            let Payload::Remote(file) = &entry.payload else {
                continue;
            };
            let Some(hash) = &file.sha512 else { continue };
            let choice = Choice {
                id: omission(key, hash),
                path: entry.path.clone(),
            };
            if previous
                .as_ref()
                .is_some_and(|old| !old.contains(&choice.id))
            {
                continue;
            }
            if advice.all_shared
                && let Some((project, version)) = modrinth_ids(&file.urls)
            {
                if previous.is_some() {
                    advice.player_only.push(choice);
                } else {
                    candidates.push((project, version, choice));
                }
            }
        }
        if !candidates.is_empty() {
            let projects = candidates.iter().map(|(id, _, _)| *id).collect();
            match client_versions(projects, job, fetch) {
                Ok(versions) => {
                    for (project, version, choice) in candidates {
                        if versions
                            .get(project)
                            .is_some_and(|v| v.iter().any(|id| id == version))
                        {
                            advice.player_only.push(choice);
                        }
                    }
                }
                Err(_) => {
                    // A catalog outage cannot make a valid pack uninstallable.
                    // Cancellation still aborts the entire operation.
                    job.check()?;
                    advice.unavailable = true;
                }
            }
        }
        job.check()?;
        self.server_advice = advice;
        Ok(())
    }
}

pub(super) fn modrinth_ids(urls: &[String]) -> Option<(&str, &str)> {
    let [url] = urls else { return None };
    let path = url.strip_prefix("https://cdn.modrinth.com/data/")?;
    let (project, tail) = path.split_once("/versions/")?;
    let (version, file) = tail.split_once('/')?;
    let id = |s: &str| s.len() == 8 && s.bytes().all(|b| b.is_ascii_alphanumeric());
    (id(project) && id(version) && !file.contains(['/', '?', '#']) && file.ends_with(".jar"))
        .then_some((project, version))
}

// Never query arbitrary hosts, one project at a time, or an unbounded number
// of catalog pages. Unknown projects and older releases keep the pack rules.
fn client_versions(
    projects: std::collections::BTreeSet<&str>,
    job: &Job,
    fetch: impl Fn(&[&str]) -> Result<Vec<Project>> + Sync,
) -> Result<std::collections::HashMap<String, Vec<String>>> {
    use crate::catalog::PROJECT_BATCH_SIZE as PER_BATCH;
    use std::{collections::HashMap, sync::Mutex};
    ensure!(
        projects.len() <= 8 * PER_BATCH,
        "Too many projects for a compatibility check"
    );
    let ids: Vec<_> = projects.into_iter().collect();
    let versions = Mutex::new(HashMap::new());
    crate::job::files::parallel(0..ids.len().div_ceil(PER_BATCH), job, |index| {
        let start = index * PER_BATCH;
        let batch = &ids[start..(start + PER_BATCH).min(ids.len())];
        let items = fetch(batch)?;
        ensure!(items.len() <= batch.len(), "Unexpected number of projects");
        let mut known = HashSet::new();
        let mut map = versions.lock().unwrap_or_else(|e| e.into_inner());
        for item in items {
            ensure!(
                batch.contains(&item.id.as_str()) && known.insert(item.id.clone()),
                "Unexpected project"
            );
            if item.project_type == "mod"
                && item.client_side == "required"
                && item.server_side == "unsupported"
            {
                map.insert(item.id, item.versions);
            }
        }
        Ok(())
    })?;
    Ok(versions.into_inner().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests;
