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
