//! A shared server/client install is one row only while the enabled state
//! and content match. An unassigned import is still a separate decision.
use super::*;
use sha2::{Digest, Sha256};

pub(crate) struct Row {
    pub index: usize,
    pub category: usize,
    pub key: String,
    pub members: Vec<usize>,
}

pub(crate) fn key(item: &Item) -> String {
    let suffix = if item.location == Location::Unassigned {
        "|unassigned"
    } else {
        ""
    };
    format!(
        "{}|{}|{}{}",
        item.file.to_lowercase(),
        item.sha256,
        item.enabled,
        suffix
    )
}

pub(crate) fn same(a: &Item, b: &Item) -> bool {
    a.file.eq_ignore_ascii_case(&b.file)
        && a.sha256 == b.sha256
        && a.enabled == b.enabled
        && (a.location == b.location
            || matches!(
                (a.location, b.location),
                (Location::Mods, Location::Shared) | (Location::Shared, Location::Mods)
            ))
}

pub(crate) fn group(items: &[Item]) -> Vec<Row> {
    let mut indices = BTreeMap::new();
    let mut rows: Vec<Row> = vec![];
    for (i, item) in items.iter().enumerate() {
        let key = key(item);
        let category = match item.location {
            Location::Mods => 0,
            Location::Shared => 1,
            Location::Unassigned => 3,
            _ => 1,
        };
        if let Some(index) = indices.get(&key).copied() {
            let previous: &mut Row = &mut rows[index];
            if matches!((previous.category, category), (0, 1) | (1, 0))
                && same(&items[previous.index], item)
            {
                previous.category = 2;
                previous.members.push(i);
                continue;
            }
        }
        indices.insert(key.clone(), rows.len());
        rows.push(Row {
            index: i,
            category,
            key,
            members: vec![i],
        });
    }
    rows
}

/// The desktop and browser libraries show active mods first. Keep names in
/// their original order within each section, including grouped copies.
pub(crate) fn library(items: &[Item]) -> Vec<Row> {
    let mut rows = group(items);
    if items.first().is_some_and(|m| m.location.kind() == "mod") {
        rows.sort_by_key(|r| !items[r.index].enabled);
    }
    rows
}

impl Row {
    pub fn review(&self, items: &[Item]) -> Result<String> {
        let mut members = self
            .members
            .iter()
            .map(|&i| {
                let item = &items[i];
                (
                    item.location.title(),
                    &item.file,
                    &item.project_id,
                    &item.version_id,
                    item.managed,
                )
            })
            .collect::<Vec<_>>();
        members.sort_unstable();
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
            &self.key, members,
        ))?)))
    }
}

#[cfg(feature = "desktop")]
pub(crate) fn project_rows(items: &[Item]) -> Vec<Item> {
    group(items)
        .into_iter()
        .filter_map(|row| {
            row.members
                .into_iter()
                .map(|index| &items[index])
                .find(|item| !item.managed && !item.project_id.is_empty())
                .cloned()
        })
        .collect()
}

struct Peer<'a> {
    id: String,
    sides: &'a [Location],
    previous: Vec<catalog::Dependency>,
    pins: Vec<&'a catalog::Dependency>,
}

/// Connected offers on the same side share an ID. Build the index once for
/// the entire library, without making a catalog request for each button.
pub(crate) fn linked_groups(
    web: &Web,
    items: &[Item],
    updates: &[(Item, Release)],
) -> BTreeMap<String, usize> {
    use std::collections::{HashMap, HashSet};
    let mut groups = BTreeMap::new();
    if updates.len() < 2
        || !updates.iter().any(|(m, r)| {
            m.enabled
                && r.kind == "mod"
                && r.dependencies
                    .iter()
                    .any(|d| d.dependency_type == "required" && d.pin().is_some())
        })
    {
        return groups;
    }
    let mut sides = HashMap::<String, Vec<Location>>::new();
    let mut installed = HashSet::new();
    for item in items.iter().filter(|m| m.enabled) {
        installed.insert((item.location, item.version_id.as_str()));
        if !item.managed {
            sides.entry(key(item)).or_default().push(item.location);
        }
    }
    let candidates = updates
        .iter()
        .filter(|(m, r)| m.enabled && !m.managed && r.kind == "mod")
        .filter_map(|(item, release)| {
            let id = key(item);
            let locations = sides.get(&id)?;
            let before = web
                .requirements
                .known(&item.project_id, &item.version_id)
                .unwrap_or_default();
            let pins = release
                .dependencies
                .iter()
                .filter(|d| d.dependency_type == "required" && d.pin().is_some())
                .collect::<Vec<_>>();
            if pins.is_empty()
                && !before.iter().any(|rule| {
                    rule.dependency_type == "incompatible"
                        || rule.dependency_type == "required" && rule.pin().is_some()
                })
            {
                return None;
            }
            Some(Peer {
                id,
                sides: locations,
                previous: before,
                pins,
            })
        })
        .collect::<Vec<_>>();
    let related = |a: usize, b: usize| {
        let parent = &candidates[a];
        let peer = &candidates[b];
        parent.pins.iter().any(|dep| {
            let Some(pin) = dep.pin() else { return false };
            if !parent
                .sides
                .iter()
                .any(|loc| peer.sides.contains(loc) && !installed.contains(&(*loc, pin)))
            {
                return false;
            }
            // An updated peer can either require the same version, or
            // remove a declaration that prevents upgrading the library.
            peer.pins.iter().any(|rule| rule.pin() == Some(pin))
                || peer.previous.iter().any(|rule| {
                    let same_project = dep
                        .project_id
                        .as_deref()
                        .is_some_and(|p| !p.is_empty() && rule.project_id.as_deref() == Some(p));
                    match rule.dependency_type.as_str() {
                        "required" => same_project && rule.pin().is_some_and(|v| v != pin),
                        "incompatible" => rule.pin().map_or(same_project, |v| v == pin),
                        _ => false,
                    }
                })
        })
    };
    let mut visited = vec![false; candidates.len()];
    for start in 0..candidates.len() {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut group = vec![start];
        let mut next = 0;
        while next < group.len() {
            let a = group[next];
            for (b, seen) in visited.iter_mut().enumerate().skip(start + 1) {
                if !*seen && (related(a, b) || related(b, a)) {
                    *seen = true;
                    group.push(b);
                }
            }
            next += 1;
        }
        if group.len() > 1 {
            for i in group {
                groups.insert(candidates[i].id.clone(), start);
            }
        }
    }
    groups
}

/// Keep the chosen mod first. Pull in only peers whose library must move.
pub(crate) fn linked_updates(
    web: &Web,
    items: &[Item],
    updates: &[(Item, Release)],
    first: (Item, Release),
) -> Vec<(Item, Release)> {
    if !first.0.enabled
        || first.1.kind != "mod"
        || !updates
            .iter()
            .any(|(m, r)| same(m, &first.0) && r.id == first.1.id)
    {
        return vec![first];
    }
    let groups = linked_groups(web, items, updates);
    let Some(group) = groups.get(&key(&first.0)) else {
        return vec![first];
    };
    let mut result = vec![first];
    for (item, release) in updates {
        if !same(item, &result[0].0) && groups.get(&key(item)) == Some(group) {
            result.push((item.clone(), release.clone()));
        }
    }
    result
}

/// Verify the browser's starting row against a fresh inventory. Neither a
/// stale row nor a missing peer may turn a linked review into Update All.
pub(crate) fn review_linked(
    web: &Web,
    items: &[Item],
    updates: &[(Item, Release)],
    token: &str,
    version: &str,
) -> Result<Vec<(Item, Release)>> {
    const CHANGED: &str = "Linked updates changed. Check for updates again.";
    for row in group(items) {
        if row.review(items)? == token {
            let first = updates
                .iter()
                .find(|(m, r)| same(m, &items[row.index]) && r.id == version)
                .context(CHANGED)?;
            let linked = linked_updates(web, items, updates, first.clone());
            ensure!(linked.len() > 1, CHANGED);
            return Ok(linked);
        }
    }
    anyhow::bail!(CHANGED)
}

pub(crate) fn update_requests(
    items: &[Item],
    updates: &[(Item, Release)],
    mc: &str,
    loader: &str,
) -> Vec<Request> {
    updates
        .iter()
        .map(|(row, release)| Request {
            release: release.clone(),
            mc: mc.to_owned(),
            loader: loader.to_owned(),
            target: items
                .iter()
                .filter(|item| same(item, row))
                .map(|v| v.location)
                .collect(),
            optional: vec![],
        })
        .collect()
}
