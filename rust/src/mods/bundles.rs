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
}
impl Providers {
    pub(super) fn add(&mut self, id: &str) {
        if !id.is_empty() && id.len() <= 256 && self.ids.len() < 4096 {
            self.ids.insert(id.into());
        }
    }
    pub(super) fn json<R: Read + Seek>(&mut self, archive: &mut archive::Metadata<R>, doc: &Value) {
        Tree::default().visit(archive, doc, 0, Source::Mod, &mut |id, _, _| self.add(id));
    }
    pub(super) fn finish(mut self, info: &mut Metadata) {
        self.ids.remove(&info.id);
        info.provides = self.ids.into_iter().collect();
    }
}

#[derive(Default)]
struct Tree {
    entries: usize,
    bytes: u64,
}

#[derive(Clone, Copy)]
enum Source {
    Mod,
    // None means both environments. A child can narrow its parent's scope.
    Loader(Option<Kind>),
}

impl Tree {
    fn visit<R: Read + Seek>(
        &mut self,
        archive: &mut archive::Metadata<R>,
        doc: &Value,
        depth: usize,
        source: Source,
        record: &mut impl FnMut(&str, &str, Option<Kind>),
    ) {
        let (row, side) = match source {
            Source::Mod => (doc.get("quilt_loader").unwrap_or(doc), None),
            Source::Loader(parent) => {
                if doc["schemaVersion"] != 1
                    || doc["version"].as_str().is_none_or(str::is_empty)
                    || doc["id"].as_str().is_none_or(str::is_empty)
                {
                    return;
                }
                let side = match doc.get("environment") {
                    None => parent,
                    Some(v) if v == "*" => parent,
                    Some(v) if v == "client" && parent != Some(Kind::Server) => Some(Kind::Client),
                    Some(v) if v == "server" && parent != Some(Kind::Client) => Some(Kind::Server),
                    _ => return,
                };
                (doc, side)
            }
        };
        let version = row["version"].as_str().unwrap_or_default();
        if let Some(id) = row["id"].as_str() {
            record(id, version, side);
        }
        for alias in row["provides"].as_array().into_iter().flatten() {
            if let Some(id) = alias.as_str().or_else(|| match source {
                Source::Mod => alias["id"].as_str(),
                Source::Loader(_) => None,
            }) {
                record(id, version, side);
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
            let Some(name) = declaration["file"].as_str().or_else(|| match source {
                Source::Mod => declaration.as_str(),
                Source::Loader(_) => None,
            }) else {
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
                if matches!(source, Source::Loader(_)) && file != "fabric.mod.json" {
                    break;
                }
                let limit = ((48 << 20) - self.bytes).min(1 << 20);
                let Ok(Some(bytes)) = nested.member(file, limit) else {
                    continue;
                };
                self.bytes += bytes.len() as u64;
                let data = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
                if let Ok(meta) = serde_json::from_slice::<Value>(data) {
                    let child = match source {
                        Source::Mod => Source::Mod,
                        Source::Loader(_) => Source::Loader(side),
                    };
                    self.visit(&mut nested, &meta, depth + 1, child, record);
                    break;
                }
            }
        }
    }
}

/// A snapshot of the selected loader only. Never use the newest JAR on disk,
/// give bundled files their own library rows, or assume a missing JAR is usable.
#[derive(Default)]
pub struct LoaderLibraries {
    client: bool,
    versions: BTreeMap<String, Vec<(String, Option<Kind>)>>,
}

pub(super) enum Provided {
    Absent,
    Satisfied,
    Mismatch(String),
    Unknown,
}

impl LoaderLibraries {
    pub fn read(root: &Root, kind: Kind, rt: &crate::runtime::Runtime) -> Self {
        if rt.loader_family != "fabric" || rt.validate().is_err() {
            return Self::default();
        }
        Self::fabric(root, kind, &rt.loader_version).unwrap_or_default()
    }

    fn fabric(root: &Root, kind: Kind, version: &str) -> Result<Self> {
        let path = crate::runtime::maven(&format!("net.fabricmc:fabric-loader:{version}"))?;
        let mut archive = archive::Metadata::open(&root.child(&format!("libraries/{path}"))?)?;
        let bytes = archive
            .member("fabric.mod.json", 1 << 20)?
            .context("Missing loader metadata")?;
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let meta: Value = serde_json::from_slice(bytes)?;
        ensure!(
            meta["id"] == "fabricloader" && meta["version"] == version,
            "Unexpected Fabric Loader"
        );
        let mut libraries = Self {
            client: kind == Kind::Client,
            ..Self::default()
        };
        let mut count = 0;
        Tree::default().visit(
            &mut archive,
            &meta,
            0,
            Source::Loader(None),
            &mut |id, version, side| {
                if !id.is_empty() && id.len() <= 256 && version.len() <= 256 && count < 4096 {
                    libraries
                        .versions
                        .entry(id.to_string())
                        .or_default()
                        .push((version.to_string(), side));
                    count += 1;
                }
            },
        );
        Ok(libraries)
    }

    pub(super) fn provides(&self, item: &Item, id: &str) -> Provided {
        if item.info.loader != "fabric"
            || !matches!(item.location, Location::Mods | Location::Shared)
        {
            return Provided::Absent;
        }
        let side = if self.client || item.location == Location::Shared {
            Kind::Client
        } else {
            Kind::Server
        };
        let Some(versions) = self.versions.get(id) else {
            return Provided::Absent;
        };
        let rule = item.info.fabric_rules.as_deref().and_then(|r| r.get(id));
        let mut result = Provided::Absent;
        for (version, env) in versions {
            if env.is_some_and(|e| e != side) {
                continue;
            }
            match rule.and_then(|r| catalog::library_matches(version, r)) {
                Some(true) => return Provided::Satisfied,
                Some(false) if !matches!(result, Provided::Unknown) => {
                    result = Provided::Mismatch(format!(
                        "Fabric Loader includes {id} {version}. Check for a compatible loader or mod update."
                    ));
                }
                Some(false) => {}
                None => result = Provided::Unknown,
            }
        }
        result
    }
}
