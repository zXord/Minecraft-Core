//! A loader can provide several mod IDs from one file. Inspect only explicitly
//! declared nested JARs, in memory, with one budget shared by the whole tree.
use super::*;
use std::{
    collections::BTreeSet,
    io::{Cursor, Read, Seek},
};

#[derive(Default)]
pub(super) struct Providers {
    ids: BTreeSet<String>,
    entries: usize,
    bytes: u64,
}
impl Providers {
    pub(super) fn add(&mut self, id: &str) {
        if !id.is_empty() && id.len() <= 256 && self.ids.len() < 4096 {
            self.ids.insert(id.into());
        }
    }
    pub(super) fn json<R: Read + Seek>(
        &mut self,
        archive: &mut archive::Metadata<R>,
        doc: &Value,
        depth: usize,
    ) {
        let row = doc.get("quilt_loader").unwrap_or(doc);
        if let Some(id) = row["id"].as_str() {
            self.add(id);
        }
        for alias in row["provides"].as_array().into_iter().flatten() {
            if let Some(id) = alias.as_str().or_else(|| alias["id"].as_str()) {
                self.add(id);
            }
        }
        if depth >= 3 {
            return;
        }
        let mut visited = BTreeSet::new();
        for declaration in row["jars"].as_array().into_iter().flatten() {
            if self.entries >= 256 || self.bytes >= 48 << 20 {
                break;
            }
            let Some(name) = declaration
                .as_str()
                .or_else(|| declaration["file"].as_str())
            else {
                continue;
            };
            if !name.ends_with(".jar")
                || crate::storage::relative(name).is_err()
                || !visited.insert(name)
            {
                continue;
            }
            self.entries += 1;
            let limit = ((48 << 20) - self.bytes).min(16 << 20);
            let Ok(Some(bytes)) = archive.member(name, limit) else {
                continue;
            };
            self.bytes += bytes.len() as u64;
            let Ok(mut nested) = archive::Metadata::read(Cursor::new(bytes)) else {
                continue;
            };
            for file in ["fabric.mod.json", "quilt.mod.json"] {
                let limit = ((48 << 20) - self.bytes).min(1 << 20);
                let Ok(Some(bytes)) = nested.member(file, limit) else {
                    continue;
                };
                self.bytes += bytes.len() as u64;
                if let Ok(meta) = serde_json::from_slice::<Value>(&bytes) {
                    self.json(&mut nested, &meta, depth + 1);
                    break;
                }
            }
        }
    }
    pub(super) fn finish(mut self, info: &mut Metadata) {
        self.ids.remove(&info.id);
        info.provides = self.ids.into_iter().collect();
    }
}
