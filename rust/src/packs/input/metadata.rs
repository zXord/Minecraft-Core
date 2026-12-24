//! A modpack can provide enough information to recognize an installed mod
//! later. Only ask about public version IDs already named in its CDN links.
//! Local files, hashes, and the player's folder never leave the computer.
use super::{Bundle, Payload, comparison::jar, server::modrinth_ids};
use crate::{
    catalog::{self, PROJECT_BATCH_SIZE, Release},
    job::{Job, files::parallel},
    net::{Artifact, Web},
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashSet},
    sync::Mutex,
};

struct Candidate<'a> {
    name: &'a str,
    project: &'a str,
    version: &'a str,
    artifact: &'a Artifact,
}

impl Bundle {
    pub(in crate::packs) fn personal_matches(
        &self,
        web: &Web,
        choices: &[String],
        job: &Job,
    ) -> Result<Vec<(String, Release)>> {
        let selection = self.selection(choices)?;
        let candidates = self.entries.iter().filter_map(|(key, entry)| {
            if !jar(key) || !selection.includes(entry) {
                return None;
            }
            let Payload::Remote(artifact) = &entry.payload else {
                return None;
            };
            let (project, version) = modrinth_ids(&artifact.urls)?;
            let (_, name) = entry.path.split_once('/')?;
            Some(Candidate {
                name,
                project,
                version,
                artifact,
            })
        });
        matches(candidates, job, |ids| catalog::pack_versions(web, ids, job))
    }
}

fn matches<'a>(
    candidates: impl Iterator<Item = Candidate<'a>>,
    job: &Job,
    lookup: impl Fn(&[&str]) -> Result<Vec<Release>> + Sync,
) -> Result<Vec<(String, Release)>> {
    // A project bundled twice is ambiguous. Never guess which file to
    // replace during a later update. Keep catalog traffic to one wave.
    let mut unique = BTreeMap::new();
    for item in candidates {
        job.check()?;
        unique
            .entry(item.project)
            .and_modify(|v| *v = None)
            .or_insert(Some(item));
    }
    let files = unique
        .into_values()
        .flatten()
        .take(8 * PROJECT_BATCH_SIZE)
        .collect::<Vec<_>>();
    let results = Mutex::new(Vec::new());
    parallel(0..files.len().div_ceil(PROJECT_BATCH_SIZE), job, |index| {
        let start = index * PROJECT_BATCH_SIZE;
        let batch = &files[start..(start + PROJECT_BATCH_SIZE).min(files.len())];
        let ids = batch.iter().map(|item| item.version).collect::<Vec<_>>();
        let Ok(releases) = lookup(&ids) else {
            // A temporary catalog outage must not prevent an installation.
            return job.check();
        };
        let mut seen = HashSet::new();
        let mut found = results.lock().unwrap_or_else(|e| e.into_inner());
        for release in releases {
            if let Some(item) = batch.iter().find(|item| {
                item.project == release.project
                    && item.version == release.id
                    && item.artifact.same_content(&release.artifact)
            }) && seen.insert(item.name)
            {
                found.push((item.name.to_owned(), release));
            }
        }
        Ok(())
    })?;
    Ok(results.into_inner().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verified_unambiguous_matches_are_registered() -> Result<()> {
        let archive = Artifact {
            sha1: Some("a".repeat(40)),
            sha512: Some("b".repeat(128)),
            size: Some(42),
            ..Default::default()
        };
        let make = |name, project, version| Candidate {
            name,
            project,
            version,
            artifact: &archive,
        };
        let items = [
            make("one.jar", "p1", "v1"),
            make("two.jar", "p2", "v2"),
            make("three.jar", "p2", "v3"),
            make("four.jar", "p4", "v4"),
            make("five.jar", "p5", "v5"),
            make("six.jar", "p6", "v6"),
        ];
        let release = |id: &str, project: &str| Release {
            id: id.into(),
            project: project.into(),
            artifact: archive.clone(),
            ..Default::default()
        };
        let found = matches(items.into_iter(), &Job::default(), |ids| {
            assert_eq!(ids, ["v1", "v4", "v5", "v6"]);
            let mut wrong = release("v4", "p4");
            wrong.artifact.sha512 = Some("c".repeat(128));
            Ok(vec![
                wrong,
                release("v5", "p1"),
                release("v3", "p2"),
                release("unknown", "p6"),
                release("v1", "p1"),
                release("v1", "p1"),
            ])
        })?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "one.jar");
        assert_eq!(found[0].1.id, "v1");
        Ok(())
    }

    #[test]
    fn four_hundred_mods_have_bounded_lookups_and_allow_catalog_outages() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let ids = (0..400).map(|i| format!("mod{i:05}")).collect::<Vec<_>>();
        let artifact = Artifact::default();
        let files = ids.iter().map(|s| Candidate {
            name: s,
            project: s,
            version: s,
            artifact: &artifact,
        });
        let calls = AtomicUsize::new(0);
        let job = Job::default();
        let found = matches(files.clone(), &job, |batch| {
            assert!(batch.len() <= 80);
            calls.fetch_add(1, Ordering::Relaxed);
            anyhow::bail!("Catalog unavailable")
        })?;
        assert!(found.is_empty());
        assert_eq!(calls.load(Ordering::Relaxed), 5);
        assert!(
            matches(files, &job, |_| {
                job.cancel();
                anyhow::bail!("Cancelled")
            })
            .is_err()
        );
        Ok(())
    }
}
