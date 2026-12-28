//! Local instance content and mod availability.
use crate::{catalog::Release, job::Job, net::Web, profile::Kind, storage::Root};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Location {
    #[default]
    Mods,
    Shared,
    Shaders,
    Resources,
    Unassigned,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edit {
    Toggle,
    Delete,
}
#[derive(Default, Clone, Debug)]
pub struct Metadata {
    #[cfg(feature = "desktop")]
    pub icon: Option<String>,
    pub provides: Vec<String>,
    pub suggested_location: Option<&'static str>,
    pub loader: String,
    pub name: String,
    pub version: String,
    pub id: String,
    pub required: Vec<String>,
    pub optional: Vec<String>,
    /// Retain Fabric's version constraints for dependencies supplied by the loader.
    pub fabric_rules: Option<Box<Value>>,
}
#[derive(Clone, Debug, Default)]
pub struct Installation {
    pub installed_at: Option<String>,
    pub last_updated: Option<String>,
    /// A host can require the shared file without forcing a graphics setting.
    pub required_asset: bool,
    // Only server mods can come from the legacy disabled folder.
    legacy_file: Option<String>,
    #[cfg(feature = "desktop")]
    icon: Option<std::sync::Arc<icons::Source>>,
}

impl Installation {
    fn read(data: &Value) -> Self {
        let stamp = |name: &str| {
            data[name]
                .as_str()
                .filter(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
                .map(str::to_owned)
        };
        let installed_at = stamp("installedAt").or_else(|| stamp("installationDate"));
        let last_updated = stamp("lastUpdated").or_else(|| installed_at.clone());
        Self {
            installed_at,
            last_updated,
            required_asset: data["required"] == true,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub installation: Installation,
    pub location: Location,
    pub file: String,
    pub sha256: String,
    pub enabled: bool,
    pub name: String,
    pub version: String,
    pub project_id: String,
    pub version_id: String,
    pub info: Metadata,
    pub managed: bool,
    pub matched: bool,
    pub bytes: u64,
}

impl Item {
    pub(crate) fn matches_dependency(&self, dep: &catalog::Dependency) -> bool {
        !self.project_id.is_empty() && dep.project_id.as_ref() == Some(&self.project_id)
            || dep.pin() == Some(self.version_id.as_str())
    }

    fn from_manifest(
        location: Location,
        name: &str,
        digest: String,
        info: Metadata,
        bytes: u64,
        data: &Value,
    ) -> Self {
        let value = |k: &str| data[k].as_str().filter(|s| !s.is_empty());
        let stored = if location.kind() == "mod" {
            value("name").filter(|label| {
                // Imported Modrinth records sometimes used the local filename as
                // the title. Prefer the author's name only for those placeholders.
                let placeholder = data["source"] == "modrinth"
                    && data["releaseName"].is_null()
                    && (*label == name || name.strip_suffix(".jar") == Some(*label))
                    && mod_title(&info).is_some();
                !(release_as_name(data) || placeholder)
            })
        } else {
            version::asset_name(data, name)
        };
        let title = stored.or_else(|| mod_title(&info)).unwrap_or(name).into();
        let version = version::recorded(data).unwrap_or(&info.version).into();
        Self {
            location,
            file: name.into(),
            sha256: digest,
            matched: data["beforeManualMatch"].is_object(),
            enabled: true,
            installation: Installation::read(data),
            name: title,
            version,
            managed: false,
            project_id: value("projectId").unwrap_or_default().into(),
            version_id: value("versionId").unwrap_or_default().into(),
            info,
            bytes,
        }
    }
}

/// The exact items from a successful batch, in the same form as a fresh listing.
#[cfg(any(feature = "desktop", test))]
pub(crate) struct FileChange {
    pub previous: Option<Item>,
    pub installed: Item,
}

/// Only the enabled player copy matters. A "both" mod has a separate
/// server copy and should be counted once, even if the two versions differ.
pub(crate) fn unmatched_shared_file_indices(items: &[Item]) -> impl Iterator<Item = usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            item.enabled
                && matches!(
                    item.location,
                    Location::Shared | Location::Resources | Location::Shaders
                )
                && (segment(&item.project_id).is_err() || segment(&item.version_id).is_err())
        })
        .map(|(index, _)| index)
}

pub(crate) fn shared_file_warning(count: usize) -> String {
    if count == 1 {
        "1 shared file has no Modrinth match".into()
    } else {
        format!("{count} shared files have no Modrinth match")
    }
}

pub struct Store<'a> {
    root: &'a Root,
    kind: Kind,
    #[cfg(feature = "desktop")]
    reviewed: Option<&'a ReviewJars>,
}

/// A snapshot of successful parses from the open library. An update still
/// enumerates the directory, hashes each file and reads the current manifests.
/// Never reuse ownership, placement, enabled state or catalog information.
#[cfg(feature = "desktop")]
#[derive(Clone, Default)]
pub(crate) struct ReviewJars(std::sync::Arc<std::collections::HashMap<String, Metadata>>);
#[cfg(feature = "desktop")]
impl ReviewJars {
    pub(crate) fn from_listing(items: &[Item]) -> Self {
        let mut known = std::collections::HashMap::new();
        for item in items {
            // Pack-owned rows can carry a display-only receipt until Play
            // verifies the actual bytes. Never cache a parse under that key.
            if !item.managed
                && item.location.kind() == "mod"
                && !item.info.loader.is_empty()
                && item.sha256.len() == 64
            {
                known
                    .entry(item.sha256.clone())
                    .or_insert_with(|| item.parsed_details());
            }
        }
        Self(std::sync::Arc::new(known))
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Watch {
    pub project_id: String,
    pub mod_name: String,
    pub target: Target,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Target {
    pub mc: String,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub fabric: Option<String>,
}

use crate::{
    archive, catalog,
    net::segment,
    storage::{fingerprint, read_or_default, sha256, simple_name},
    transaction::Batch,
};
use anyhow::{Context, ensure};
use chrono::Utc;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};

const WATCHES: &str = "minecraft-core-configs/mod-availability-watches.json";
const HISTORY: &str = "minecraft-core-configs/mod-availability-history.json";
const IGNORED: &str = "minecraft-core-configs/ignored-mod-updates.json";
const CATEGORIES: &str = "config/mod-categories.json";

fn dependency(info: &mut Metadata, id: &str, optional: bool) {
    if id.is_empty()
        || id == info.id
        || matches!(
            id,
            "minecraft"
                | "java"
                | "fabricloader"
                | "quilt_loader"
                | "forge"
                | "neoforge"
                | "javafml"
        )
    {
        return;
    }
    let list = if optional {
        &mut info.optional
    } else {
        &mut info.required
    };
    if !list.iter().any(|s| s == id) {
        list.push(id.to_string());
    }
}

mod bundles;
pub use bundles::LoaderLibraries;
#[cfg(feature = "desktop")]
mod icons;
mod paired;
pub(crate) mod version;
impl Metadata {
    pub(crate) fn ids(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.id)
            .chain(&self.provides)
            .filter(|id| !id.is_empty())
    }
}
pub fn inspect_jar(file: &Path) -> Result<Metadata> {
    jar_metadata(file, true)
}

/// Sync compares primary identities only. A bundled dependency must never
/// make two independent mods look like replacements for one another.
pub(crate) fn primary(file: &Path) -> Result<Metadata> {
    jar_metadata(file, false)
}

fn jar_metadata(file: &Path, include_bundles: bool) -> Result<Metadata> {
    let mut info = Metadata::default();
    let mut providers = bundles::Providers::default();
    let mut jar = archive::Metadata::open(file)?;
    for (member, loader) in [
        ("fabric.mod.json", "fabric"),
        ("quilt.mod.json", "quilt"),
        ("META-INF/neoforge.mods.toml", "neoforge"),
        ("META-INF/mods.toml", "forge"),
        ("mcmod.info", "forge"),
    ] {
        let Some(data) = jar.member(member, 2 << 20)? else {
            continue;
        };
        info.loader = loader.into();
        let s = std::str::from_utf8(&data)?.trim_start_matches('\u{feff}');
        if member.ends_with(".toml") {
            let doc = toml::from_str::<toml::Value>(s)?;
            let first = doc
                .get("mods")
                .and_then(|s| s.get(0))
                .context("Missing mods in metadata")?;
            let get = |key: &str| {
                first
                    .get(key)
                    .and_then(toml::Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            info.id = get("modId");
            if let Some(entries) = doc.get("mods").and_then(toml::Value::as_array) {
                for entry in entries {
                    if let Some(id) = entry.get("modId").and_then(toml::Value::as_str) {
                        providers.add(id);
                    }
                }
            }
            info.name = get("displayName");
            #[cfg(feature = "desktop")]
            {
                info.icon = icons::member(&get("logoFile"));
            }
            info.version = version::forge(get("version"), &mut jar);
            if let Some(deps) = doc
                .get("dependencies")
                .and_then(|s| s.get(&info.id))
                .and_then(toml::Value::as_array)
            {
                for spec in deps {
                    let kind = spec
                        .get("type")
                        .and_then(toml::Value::as_str)
                        .unwrap_or_default();
                    if matches!(kind, "discouraged" | "incompatible") {
                        continue;
                    }
                    let optional = kind == "optional"
                        || spec.get("mandatory").and_then(toml::Value::as_bool) == Some(false);
                    if let Some(id) = spec.get("modId").and_then(toml::Value::as_str) {
                        dependency(&mut info, id, optional);
                    }
                }
            }
        } else {
            let doc: Value = serde_json::from_str(s)?;
            info.suggested_location = match doc["environment"]
                .as_str()
                .or(doc["minecraft"]["environment"].as_str())
            {
                Some("client") => Some("client-only"),
                Some("server") | Some("dedicated_server") => Some("server-only"),
                _ => None,
            };
            let row = match loader {
                "quilt" => &doc["quilt_loader"],
                "forge" if doc.is_array() => &doc[0],
                "forge" if doc["modList"].is_array() => &doc["modList"][0],
                _ => &doc,
            };
            #[cfg(feature = "desktop")]
            {
                info.icon = icons::from_json(row);
            }
            info.id = row["id"]
                .as_str()
                .or(row["modid"].as_str())
                .unwrap_or_default()
                .into();
            info.name = row["name"]
                .as_str()
                .or(row["metadata"]["name"].as_str())
                .unwrap_or_default()
                .into();
            info.version = row["version"].as_str().unwrap_or_default().into();
            if include_bundles && loader != "forge" {
                providers.json(&mut jar, &doc);
            }
            for field in ["depends", "recommends", "suggests"] {
                if let Some(deps) = row[field].as_object() {
                    for k in deps.keys() {
                        dependency(&mut info, k, field != "depends");
                    }
                }
                if let Some(deps) = row[field].as_array() {
                    for spec in deps {
                        if let Some(k) = spec.as_str().or(spec["id"].as_str()) {
                            dependency(
                                &mut info,
                                k,
                                spec["optional"] == true || field != "depends",
                            );
                        }
                    }
                }
            }
            if include_bundles && loader == "fabric" && !info.required.is_empty() {
                info.fabric_rules = Some(Box::new(row["depends"].clone()));
            }
        }
        #[cfg(feature = "desktop")]
        if info.icon.is_none() {
            info.icon = jar
                .names()
                .find(|name| matches!(*name, "icon.png" | "logo.png"))
                .map(str::to_owned);
        }
        if info.name.is_empty() {
            info.name = info.id.clone();
        }
        break;
    }
    providers.finish(&mut info);
    Ok(info)
}

impl Location {
    pub(crate) fn shared_folder(folder: &str) -> Result<Self> {
        match folder {
            "mods" => Ok(Self::Shared),
            "shaderpacks" => Ok(Self::Shaders),
            "resourcepacks" => Ok(Self::Resources),
            _ => anyhow::bail!("Unknown shared folder"),
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Self::Shaders => "shader",
            Self::Resources => "resourcepack",
            _ => "mod",
        }
    }
    pub fn folder(self) -> &'static str {
        match self {
            Self::Mods | Self::Shared => "mods",
            Self::Unassigned => "mods_unassigned",
            Self::Shaders => "shaderpacks",
            Self::Resources => "resourcepacks",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Mods => "Mods",
            Self::Shared => "Client Mods",
            Self::Shaders => "Shaders",
            Self::Resources => "Resource Packs",
            Self::Unassigned => "Unassigned",
        }
    }
    pub(crate) fn extension(self) -> &'static str {
        if self.kind() == "mod" { "jar" } else { "zip" }
    }
    pub(crate) fn validate(self, name: &str) -> Result<()> {
        let suffix = format!(".{}", self.extension());
        ensure!(
            simple_name(name)?.to_lowercase().ends_with(&suffix),
            "Expected a {suffix} file"
        );
        Ok(())
    }
}

impl<'a> Store<'a> {
    pub fn new(root: &'a Root, kind: Kind) -> Self {
        Self {
            root,
            kind,
            #[cfg(feature = "desktop")]
            reviewed: None,
        }
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn for_review(mut self, jars: &'a ReviewJars) -> Self {
        self.reviewed = Some(jars);
        self
    }
    fn jar_details(&self, path: &Path, _digest: &str) -> Metadata {
        #[cfg(feature = "desktop")]
        if let Some(info) = self.reviewed.and_then(|jars| jars.0.get(_digest)) {
            return info.clone();
        }
        inspect_jar(path).unwrap_or_default()
    }
    fn prefix(&self, location: Location) -> Result<&'static str> {
        ensure!(
            self.kind == Kind::Server
                || !matches!(location, Location::Shared | Location::Unassigned),
            "This folder is only available on the host"
        );
        Ok(
            if self.kind == Kind::Server
                && !matches!(location, Location::Mods | Location::Unassigned)
            {
                "client/"
            } else {
                ""
            },
        )
    }
    fn dir(&self, location: Location) -> Result<String> {
        Ok(format!("{}{}", self.prefix(location)?, location.folder()))
    }
    pub fn path(&self, item: &Item) -> Result<PathBuf> {
        self.root.child(&self.rel(item)?)
    }
    fn rel(&self, item: &Item) -> Result<String> {
        item.location.validate(&item.file)?;
        if !item.enabled
            && let Some(name) = &item.installation.legacy_file
        {
            ensure!(
                self.kind == Kind::Server
                    && item.location == Location::Mods
                    && (*name == item.file || *name == format!("{}.disabled", item.file)),
                "Unexpected disabled mod location"
            );
            return Ok(format!("mods_disabled/{name}"));
        }
        Ok(format!(
            "{}/{}{}",
            self.dir(item.location)?,
            item.file,
            if item.enabled { "" } else { ".disabled" }
        ))
    }
    pub(crate) fn manifest(&self, location: Location, name: &str) -> Result<String> {
        location.validate(name)?;
        if location == Location::Unassigned {
            return Ok(format!("minecraft-core-manifests-unassigned/{name}.json"));
        }
        let prefix = if location.kind() == "mod" {
            ""
        } else {
            location.folder()
        };
        let separator = if prefix.is_empty() { "" } else { "-" };
        Ok(format!(
            "{}minecraft-core-manifests/{prefix}{separator}{name}.json",
            self.prefix(location)?
        ))
    }
    /// Record a verified catalog association in a private, staged client.
    /// The JAR stays editable. A manual replacement invalidates the match.
    pub(crate) fn record_bundled_mod(&self, file: &str, release: &Release) -> Result<()> {
        let manifest = self.manifest(Location::Mods, file)?;
        let path = self.root.child(&format!("mods/{file}"))?;
        let mut data = json!({"fileName":file,"sha256":sha256(&path)?});
        // The JAR title will be read with the rest of its metadata.
        apply_match(&mut data, release, None);
        crate::storage::write_json(&self.root.child(&manifest)?, &data)
    }

    fn synced(&self, location: Location) -> Result<BTreeMap<String, String>> {
        if self.kind == Kind::Server {
            return Ok(BTreeMap::new());
        }
        read_or_default(&self.root.child(&format!(
            ".minecraft-core-synced-{}.json",
            location.folder()
        ))?)
    }
}
impl paired::Writer<'_> {
    fn check_writable(&self, location: Location, name: &str) -> Result<()> {
        location.validate(name)?;
        if self.kind == Kind::Server && crate::packs::state::active(self.root, self.kind)? {
            // A server pack owns JARs, never the separate client/ asset folders.
            ensure!(location.kind() != "mod", "Manage this file in Modpack");
        }
        if let Some(pack) = &self.pack {
            ensure!(
                !paired::owns(pack, location, name),
                "{name} belongs to the client pack. Manage it in Modpack."
            );
        }
        self.check_owned(location, name)
    }
}
impl Store<'_> {
    fn check_owned(&self, location: Location, name: &str) -> Result<()> {
        ensure!(
            !self
                .synced(location)?
                .keys()
                .any(|s| s.eq_ignore_ascii_case(name))
                && (self.kind != Kind::Client
                    || location != Location::Mods
                    || !crate::management::legacy::owns(self.root, name)?),
            "This file is managed by your host"
        );
        Ok(())
    }
    fn batch(&self) -> Result<Batch> {
        if self.kind == Kind::Server {
            Batch::live(self.root)
        } else {
            Batch::start(self.root)
        }
    }
    pub fn list(&self, location: Location, job: &Job) -> Result<Vec<Item>> {
        self.list_with(location, job, |_, path| sha256(path))
    }
    pub(crate) fn list_with(
        &self,
        location: Location,
        job: &Job,
        digest: impl Fn(&str, &Path) -> Result<String> + Sync,
    ) -> Result<Vec<Item>> {
        let pack = self.client_pack()?;
        self.list_for_pack(location, job, digest, pack.as_ref())
    }
    pub(crate) fn list_for_pack(
        &self,
        location: Location,
        job: &Job,
        digest: impl Fn(&str, &Path) -> Result<String> + Sync,
        pack: Option<&crate::packs::state::Installed>,
    ) -> Result<Vec<Item>> {
        self.list_matching(location, job, digest, pack, |_, _| true)
    }
    fn list_matching(
        &self,
        location: Location,
        job: &Job,
        digest: impl Fn(&str, &Path) -> Result<String> + Sync,
        pack: Option<&crate::packs::state::Installed>,
        include: impl Fn(&str, bool) -> bool + Sync,
    ) -> Result<Vec<Item>> {
        let dir = self.dir(location)?;
        let mut names = vec![];
        let legacy = self.kind == Kind::Server && location == Location::Mods;
        for folder in std::iter::once(dir.as_str()).chain(legacy.then_some("mods_disabled")) {
            let path = self.root.child(folder)?;
            if path.try_exists()? {
                for entry in self.visible_entries(folder)? {
                    names.push((folder, entry));
                }
            }
        }
        let ledger = self.synced(location)?;
        let imported = if self.kind == Kind::Client && location == Location::Mods {
            crate::management::legacy::imports(self.root, &ledger, job)?
        } else {
            BTreeMap::new()
        };
        let ownership = ledger
            .keys()
            .chain(imported.keys())
            .map(|v| v.to_ascii_lowercase())
            .collect::<std::collections::HashSet<_>>();
        let rows = job.map_files(names.len(), "Reading installed content", |i| {
            let (folder, entry) = &names[i];
            let file = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid filename"))?;
            let name = file.strip_suffix(".disabled").unwrap_or(&file);
            if location.validate(name).is_err() {
                return Ok(None);
            }
            let managed = (!ownership.is_empty() && ownership.contains(&name.to_ascii_lowercase()))
                || pack.is_some_and(|p| paired::owns(p, location, name));
            if !include(&file, managed) {
                return Ok(None);
            }
            let path = self.root.child(&format!("{folder}/{file}"))?;
            if !path.is_file() {
                return Ok(None);
            }
            let data: Value = read_or_default(&self.root.child(&self.manifest(location, name)?)?)?;
            let required_asset = data["required"] == true;
            let digest = match imported.get(&file) {
                Some(receipt) => receipt.digest.clone(),
                None => digest(&file, &path)?,
            };
            // A manual replacement can reuse a file name, but must not
            // inherit the previous binary's project or version.
            let data = if data["sha256"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&digest))
            {
                Value::Null
            } else {
                data
            };
            let info = if location.kind() == "mod" {
                self.jar_details(&path, &digest)
            } else {
                Metadata::default()
            };
            let mut item =
                Item::from_manifest(location, name, digest, info, path.metadata()?.len(), &data);
            item.installation.required_asset = required_asset;
            item.managed = managed;
            item.enabled = *folder != "mods_disabled" && file == name;
            item.installation.legacy_file = (*folder == "mods_disabled").then(|| file.clone());
            #[cfg(feature = "desktop")]
            item.locate_icon(self.root, || format!("{folder}/{file}"));
            Ok(Some(item))
        })?;
        let mut items: Vec<_> = rows.into_iter().flatten().collect();
        items.sort_by_cached_key(|r| r.name.to_lowercase());
        Ok(items)
    }
}
impl paired::Writer<'_> {
    // A restored copy should disappear with the disabled file on an explicit
    // delete or replacement. Never touch a different file or a stale selection.
    fn restored_sibling(&self, item: &Item) -> Result<Option<String>> {
        if self.kind != Kind::Server || item.location != Location::Shared {
            return Ok(None);
        }
        let sibling = format!(
            "{}/{}{}",
            self.dir(item.location)?,
            item.file,
            if item.enabled { ".disabled" } else { "" }
        );
        let path = self.root.child(&sibling)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(
            !item.enabled && sha256(&path)? == item.sha256,
            "Multiple copies of {} need attention. Refresh the mod list.",
            item.file
        );
        Ok(Some(sibling))
    }

    fn verify(&self, item: &Item) -> Result<String> {
        self.check_writable(item.location, &item.file)?;
        let old = self.verify_bytes(item)?;
        if self.kind == Kind::Server && item.location == Location::Mods {
            for directory in ["mods", "mods_disabled"] {
                for suffix in ["", ".disabled"] {
                    let other = format!("{directory}/{}{suffix}", item.file);
                    ensure!(
                        other == old || !self.root.child(&other)?.try_exists()?,
                        "Multiple copies of {} need attention",
                        item.file
                    );
                }
            }
        }
        Ok(old)
    }
}
impl Store<'_> {
    fn verify_bytes(&self, item: &Item) -> Result<String> {
        let name = self.rel(item)?;
        ensure!(
            fingerprint(&self.root.child(&name)?)?.as_deref() == Some(&item.sha256),
            "{} changed. Refresh the list.",
            item.file
        );
        Ok(name)
    }
    /// Requirements belong to this server and this kind of pack. Keep
    /// catalog metadata intact, including a manually selected release.
    pub fn set_asset_required(&self, item: &Item, required: bool, job: &Job) -> Result<()> {
        ensure!(
            self.kind == Kind::Server
                && item.enabled
                && matches!(item.location, Location::Resources | Location::Shaders),
            "Choose an enabled shader or resource pack on the server"
        );
        let mut batch = self.batch()?;
        ensure!(
            !crate::packs::state::active(self.root, Kind::Server)?,
            "The paired pack manages client files"
        );
        self.writer(job)?.verify(item)?;
        let path = self.manifest(item.location, &item.file)?;
        let mut data: Value = read_or_default(&self.root.child(&path)?)?;
        ensure!(
            data.is_null() || data.is_object(),
            "Check the file's metadata"
        );
        ensure!(
            item.installation.required_asset == (data["required"] == true),
            "This requirement changed. Refresh first."
        );
        data["required"] = json!(required);
        batch.json(&path, &data)?;
        batch.commit(job)
    }

    pub fn edit(&self, item: &Item, action: Edit, job: &Job) -> Result<()> {
        self.edit_many(std::slice::from_ref(item), action, job)
    }
    /// Both sides of a shared install and its disabled list change together.
    /// Any stale selection rejects the full edit before it reaches disk.
    pub fn edit_many(&self, items: &[Item], action: Edit, job: &Job) -> Result<()> {
        ensure!(!items.is_empty(), "Select at least one file");
        let mut batch = self.batch()?;
        let writer = self.writer(job)?;
        for item in items {
            job.check()?;
            let old = writer.verify(item)?;
            let restored = writer.restored_sibling(item)?;
            if action == Edit::Toggle {
                if !item.enabled && item.location == Location::Mods && writer.pack.is_some() {
                    writer.check_identity(&primary(&self.root.child(&old)?)?)?;
                }
                let mut toggled = item.clone();
                toggled.enabled = !toggled.enabled;
                let new = self.rel(&toggled)?;
                let before = restored.as_ref().map(|_| item.sha256.as_str());
                batch.copy_checked(&new, &self.root.child(&old)?, before, &item.sha256)?;
            } else {
                if let Some(restored) = restored {
                    batch.remove_checked(&restored, &item.sha256)?;
                }
                batch.remove(&self.manifest(item.location, &item.file)?)?;
            }
            batch.remove_checked(&old, &item.sha256)?;
        }
        if self.kind == Kind::Server {
            self.stage_disabled(&mut batch, items, action)?;
        }
        batch.commit(job)
    }
}
impl paired::Writer<'_> {
    fn add(
        &self,
        batch: &mut Batch,
        location: Location,
        path: &Path,
        release: Option<&Release>,
        replace: Option<&Item>,
        enable: bool,
    ) -> Result<Item> {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid filename")?;
        self.check_writable(location, name)?;
        let bytes = path.metadata()?.len();
        ensure!(bytes <= 2 << 30, "File is too large");
        if let Some(ver) = release {
            ver.validate()?;
            ensure!(
                ver.kind == location.kind() && ver.file == name && ver.artifact.matches(path)?,
                "The file does not match the selected release"
            );
        }
        let enabled = enable || replace.is_none_or(|item| item.enabled);
        let dest = format!("{}/{}", self.dir(location)?, name);
        let target = if enabled {
            dest.clone()
        } else {
            format!("{dest}.disabled")
        };
        let old = replace.map(|item| self.verify(item)).transpose()?;
        let restored = replace
            .map(|item| self.restored_sibling(item))
            .transpose()?
            .flatten();
        let digest = sha256(path)?;
        let manifest = self.manifest(location, name)?;
        let renamed = replace.is_some_and(|item| item.file != name);
        let returned = self.kind == Kind::Server
            && renamed
            && location != Location::Mods
            && (self.root.child(&dest)?.try_exists()?
                || self.root.child(&manifest)?.try_exists()?);
        let (prior_file, prior_receipt) = if returned {
            let stamp = replacements::rollback(
                self.root,
                replace.context("Select a copy to replace")?,
                release.context("Select a release to restore")?,
                &digest,
                &manifest,
            )?;
            let file = fingerprint(&self.root.child(&dest)?)?;
            ensure!(
                file.as_ref().is_none_or(|v| v == &digest),
                "{name} changed. Review it in Content."
            );
            (file, stamp)
        } else {
            (None, None)
        };
        let mut candidates = vec![dest.clone(), format!("{dest}.disabled")];
        if location == Location::Mods && self.kind == Kind::Server {
            candidates.push(format!("mods_disabled/{name}"));
            candidates.push(format!("mods_disabled/{name}.disabled"));
        }
        for file in &candidates {
            ensure!(
                old.as_ref() == Some(file)
                    || restored.as_ref() == Some(file)
                    || (file == &dest && prior_file.is_some())
                    || !self.root.child(file)?.try_exists()?,
                "{name} is already installed"
            );
        }
        let before = if let Some(hash) = prior_file.as_deref() {
            if target == dest {
                Some(hash)
            } else {
                batch.remove_checked(&dest, hash)?;
                None
            }
        } else {
            replace
                .filter(|_| old.as_ref() == Some(&target) || restored.as_ref() == Some(&target))
                .map(|item| item.sha256.as_str())
        };
        if let (Some(old), Some(item)) = (old, replace) {
            ensure!(item.location == location, "Mismatched location");
            if let Some(copy) = &restored
                && *copy != target
            {
                batch.remove_checked(copy, &item.sha256)?;
            }
            if old != target {
                batch.remove_checked(&old, &item.sha256)?;
            }
            if item.file != name {
                batch.remove(&self.manifest(location, &item.file)?)?;
            }
        }
        let info = if location.kind() == "mod" {
            let info = inspect_jar(path)?;
            self.check_identity(&info)?;
            info
        } else {
            archive::inspect(path, &Job::default())?;
            Metadata::default()
        };
        let now = Utc::now().to_rfc3339();
        let installed = replace
            .and_then(|old| old.installation.installed_at.as_deref())
            .unwrap_or(&now);
        let mut meta = json!({"fileName":name,"name":info.name,"versionNumber":info.version,"source":"manual","sha256":digest,
            "installedAt":installed, "lastUpdated":now});
        if let Some(version) = release {
            let title = mod_title(&info).or_else(|| {
                replace
                    .filter(|item| item.project_id == version.project && item.name != item.file)
                    .map(|item| item.name.as_str())
            });
            apply_match(&mut meta, version, title.or(Some(name)));
        }
        if self.kind == Kind::Server
            && matches!(location, Location::Resources | Location::Shaders)
            && let Some(old) = replace
        {
            let previous: Value =
                read_or_default(&self.root.child(&self.manifest(location, &old.file)?)?)?;
            if previous["required"] == true {
                meta["required"] = json!(true);
            }
        }
        batch.copy_checked(&target, path, before, &digest)?;
        if replace.is_none() || renamed {
            batch.json_checked(&manifest, &meta, prior_receipt.as_deref())?;
        } else {
            batch.json(&manifest, &meta)?;
        }
        let mut item = Item::from_manifest(location, name, digest, info, bytes, &meta);
        item.enabled = enabled;
        #[cfg(feature = "desktop")]
        item.locate_icon(self.root, || target);
        Ok(item)
    }
}
impl Store<'_> {
    pub fn import(
        &self,
        target: &[Location],
        path: &Path,
        release: Option<&Release>,
        job: &Job,
    ) -> Result<()> {
        ensure!(!target.is_empty(), "Select a location");
        let mut batch = self.batch()?;
        let writer = self.writer(job)?;
        for location in target {
            job.check()?;
            writer.add(&mut batch, *location, path, release, None, false)?;
        }
        batch.commit(job)
    }
    pub fn install(
        &self,
        target: &[Location],
        web: &Web,
        release: &Release,
        replace: Option<&Item>,
        job: &Job,
    ) -> Result<()> {
        self.install_group(target, web, std::slice::from_ref(release), replace, job)
    }
    pub fn install_group(
        &self,
        target: &[Location],
        web: &Web,
        releases: &[Release],
        replace: Option<&Item>,
        job: &Job,
    ) -> Result<()> {
        ensure!(
            !releases.is_empty() && !target.is_empty() && (replace.is_none() || target.len() == 1),
            "Select one or more files"
        );
        let groups = target
            .iter()
            .map(|&location| Group {
                location,
                files: releases.to_vec(),
                replace: replace.cloned(),
            })
            .collect();
        self.apply(
            web,
            &Proposal {
                groups,
                ..Default::default()
            },
            job,
        )
    }
    pub fn associate(&self, item: &Item, release: &Release, job: &Job) -> Result<()> {
        self.associate_many(std::slice::from_ref(item), release, job)
    }
    pub fn associate_many(&self, items: &[Item], release: &Release, job: &Job) -> Result<()> {
        ensure!(!items.is_empty(), "Select a file to match");
        let mut batch = self.batch()?;
        let writer = self.writer(job)?;
        release.validate()?;
        for item in items {
            job.check()?;
            if self.kind == Kind::Server {
                // A match changes our manifest only. Never copy a replacement JAR.
                self.verify_bytes(item)?;
            } else {
                writer.verify(item)?;
            }
            ensure!(
                release.kind == item.location.kind(),
                "Wrong type of content"
            );
            let name = self.manifest(item.location, &item.file)?;
            let mut meta: Value = read_or_default(&self.root.child(&name)?)?;
            ensure!(
                meta.is_null() || meta.is_object(),
                "Invalid content metadata"
            );
            let unchanged = meta["sha256"]
                .as_str()
                .is_none_or(|v| v.is_empty() || v.eq_ignore_ascii_case(&item.sha256));
            if !unchanged {
                if let Some(record) = meta.as_object_mut() {
                    for key in MATCH_FIELDS.into_iter().chain(["beforeManualMatch"]) {
                        record.remove(key);
                    }
                }
            } else {
                ensure!(
                    meta["projectId"].as_str().unwrap_or_default() == item.project_id
                        && meta["versionId"].as_str().unwrap_or_default() == item.version_id,
                    "The match has changed. Refresh the list."
                );
            }
            if !meta["beforeManualMatch"].is_object() {
                let before = MATCH_FIELDS
                    .into_iter()
                    .filter_map(|k| Some((k.to_owned(), meta.get(k)?.clone())))
                    .collect();
                meta["beforeManualMatch"] = Value::Object(before);
            }
            apply_match(&mut meta, release, Some(&item.name));
            meta["fileName"] = json!(item.file);
            meta["sha256"] = json!(item.sha256);
            batch.json(&name, &meta)?;
        }
        batch.commit(job)
    }

    /// Undo a user association without removing its JAR, native installation
    /// metadata, or any unrelated fields written by a previous application.
    pub fn reset_matches(&self, items: &[Item], job: &Job) -> Result<()> {
        ensure!(!items.is_empty(), "Select a file to reset");
        let mut batch = self.batch()?;
        let writer = self.writer(job)?;
        for item in items {
            job.check()?;
            if self.kind == Kind::Server {
                self.verify_bytes(item)?;
            } else {
                writer.verify(item)?;
            }
            let name = self.manifest(item.location, &item.file)?;
            let mut data: Value = crate::storage::read_json(&self.root.child(&name)?)?;
            ensure!(
                item.matched
                    && data["sha256"] == item.sha256
                    && data["projectId"] == item.project_id
                    && data["versionId"] == item.version_id,
                "The mod match changed. Refresh the list."
            );
            let before = data["beforeManualMatch"]
                .as_object()
                .context("No manual match for this file")?
                .clone();
            let record = data.as_object_mut().context("Invalid content metadata")?;
            record.remove("beforeManualMatch");
            for key in MATCH_FIELDS {
                if let Some(value) = before.get(key) {
                    record.insert(key.into(), value.clone());
                } else {
                    record.remove(key);
                }
            }
            batch.json(&name, &data)?;
        }
        batch.commit(job)
    }
}

const MATCH_FIELDS: [&str; 7] = [
    "source",
    "projectId",
    "versionId",
    "versionNumber",
    "name",
    "releaseName",
    "datePublished",
];

pub(crate) fn mod_title(info: &Metadata) -> Option<&str> {
    let name = info.name.trim();
    (!name.is_empty() && !name.chars().any(char::is_control)).then_some(name)
}

// Older native installs copied the Modrinth release label into "name".
// Identify those records by their provenance, not by guessing which digits
// belong to a title. Preserve names imported from the original launcher.
fn release_as_name(data: &Value) -> bool {
    data["source"] == "modrinth"
        && data["name"].is_string()
        && data["releaseName"].is_null()
        && (data["name"] == data["versionNumber"]
            || (data["datePublished"].is_string() && data["sha256"].is_string()))
}

pub(crate) fn shared_title(data: &Value, title: &str, file: &str) -> Value {
    if !release_as_name(data) {
        return data["name"].clone();
    }
    json!(if title.is_empty() { file } else { title })
}

fn apply_match(data: &mut Value, version: &Release, local_name: Option<&str>) {
    data["source"] = json!("modrinth");
    data["projectId"] = json!(version.project);
    data["versionId"] = json!(version.id);
    data["versionNumber"] = json!(version.number);
    data["releaseName"] = json!(version.name);
    let project_title = version.project_title.trim();
    if version.kind != "mod" && !project_title.is_empty() {
        data["name"] = json!(project_title);
    } else if let Some(name) = local_name {
        let title = if version.kind == "mod" || data["beforeManualMatch"].is_object() {
            name
        } else {
            version::archive_title(name, &version.file, &version.number)
        };
        data["name"] = json!(title);
    } else if version.kind != "mod" {
        data["name"] = json!(version.name);
    }
    data["datePublished"] = json!(version.published);
}
mod availability;
pub use availability::*;
pub fn set_required(profile: &Root, file: &str, enabled: bool) -> Result<()> {
    Location::Shared.validate(file)?;
    let mut batch = Batch::live(profile)?;
    let mut list: Vec<Value> = read_or_default(&profile.child(CATEGORIES)?)?;
    if let Some(row) = list.iter_mut().find(|r| r["modId"] == file) {
        row["required"] = json!(enabled);
    } else {
        list.push(json!({"modId":file,"required":enabled}));
    }
    batch.json(CATEGORIES, &list)?;
    batch.commit(&Job::default())
}
pub fn required(profile: &Root, file: &str) -> Result<bool> {
    Location::Shared.validate(file)?;
    let list: Vec<Value> = read_or_default(&profile.child(CATEGORIES)?)?;
    Ok(list
        .iter()
        .find(|row| row["modId"] == file)
        .is_none_or(|row| row["required"] != false))
}

pub fn ignored(root: &Root) -> Result<BTreeMap<String, Value>> {
    Ok(crate::storage::legacy_settings(&root.child(IGNORED)?)?.0)
}
fn normalized_version(number: &str) -> String {
    let lower = number.trim().to_lowercase();
    lower.strip_prefix('v').unwrap_or(&lower).to_owned()
}

/// The renderer stores sets of release IDs and display versions by file name.
/// Multiple locations may have the same Minecraft project at distinct versions.
pub fn ignored_update(map: &BTreeMap<String, Value>, file: &str, id: &str, number: &str) -> bool {
    let Some(row) = map.get(file) else {
        return false;
    };
    let has = |key: &str, value: &str| {
        !value.is_empty()
            && row[key]
                .as_array()
                .is_some_and(|entries| entries.iter().any(|entry| entry == value))
    };
    has("ids", id) || has("vers", number) || has("vers", &normalized_version(number))
}
pub fn ignore(root: &Root, file: &str, version: Option<(&str, &str)>) -> Result<()> {
    set_ignored(root, file, version, &Job::default()).map(drop)
}

pub(crate) fn set_ignored(
    root: &Root,
    file: &str,
    version: Option<(&str, &str)>,
    job: &Job,
) -> Result<BTreeMap<String, Value>> {
    job.check()?;
    simple_name(file)?;
    let mut batch = Batch::live(root)?;
    let path = root.child(IGNORED)?;
    let prior = crate::storage::fingerprint(&path)?;
    let (mut map, damaged) = crate::storage::legacy_settings::<BTreeMap<String, Value>>(&path)?;
    if damaged {
        crate::storage::preserve_unreadable(root, IGNORED, prior.as_deref())?;
    }
    if let Some((id, number)) = version {
        segment(id)?;
        let record = map.entry(file.into()).or_insert_with(|| json!({}));
        let object = record
            .as_object_mut()
            .context("Invalid ignored release entry")?;
        let normalized = normalized_version(number);
        for (kind, value) in [("ids", id), ("vers", number), ("vers", &normalized)] {
            let array = object
                .entry(kind)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .context("Invalid ignored version list")?;
            if !value.is_empty() && !array.iter().any(|v| v == value) {
                array.push(json!(value));
            }
        }
    } else {
        map.remove(file);
    }
    batch.json(IGNORED, &map)?;
    batch.commit(job)?;
    Ok(map)
}

pub fn updates(
    root: &Root,
    web: &Web,
    items: &[Item],
    mc: &str,
    loader: &str,
    job: &Job,
) -> Result<Vec<(Item, Release)>> {
    Ok(updates_for(root, web, items, mc, loader, None, job)?.offers)
}

#[derive(Default)]
pub(crate) struct UpdateCheck {
    pub offers: Vec<(Item, Release)>,
    /// A successful lookup with no compatible files is different from a
    /// successful lookup that returned the installed version.
    #[cfg(any(feature = "desktop", test))]
    pub unavailable: std::collections::BTreeSet<String>,
}

pub(crate) fn updates_for(
    root: &Root,
    web: &Web,
    items: &[Item],
    mc: &str,
    loader: &str,
    runtime: Option<&crate::runtime::Runtime>,
    job: &Job,
) -> Result<UpdateCheck> {
    let web = &web.for_job(job);
    check_catalog(root, items, job, |project, kind| {
        let mut files = pins::versions(web, items, project, kind, mc, loader)?;
        if let Some(rt) = runtime {
            files.retain(|release| release.patch.is_none() || release.supports_runtime(rt));
        }
        Ok(files)
    })
}

fn check_catalog(
    root: &Root,
    items: &[Item],
    job: &Job,
    mut lookup: impl FnMut(&str, &str) -> Result<Vec<Release>>,
) -> Result<UpdateCheck> {
    let mut check = UpdateCheck::default();
    let offers = updates_with(root, items, job, |project, kind| {
        let files = lookup(project, kind)?;
        // Only the desktop library shows a per-project availability badge.
        #[cfg(any(feature = "desktop", test))]
        if files.is_empty() {
            check.unavailable.insert(project.to_owned());
        }
        Ok(files)
    })?;
    check.offers = offers;
    Ok(check)
}

fn scan_projects(items: &[Item]) -> BTreeMap<(&str, &str), Vec<usize>> {
    let mut projects = BTreeMap::<_, Vec<usize>>::new();
    for (i, item) in items.iter().enumerate() {
        if !item.managed && !item.project_id.is_empty() {
            projects
                .entry((item.project_id.as_str(), item.location.kind()))
                .or_default()
                .push(i);
        }
    }
    projects
}

#[cfg(feature = "desktop")]
pub(crate) fn project_count(items: &[Item]) -> u64 {
    scan_projects(items).len() as u64
}

fn updates_with(
    root: &Root,
    items: &[Item],
    job: &Job,
    mut versions_for: impl FnMut(&str, &str) -> Result<Vec<Release>>,
) -> Result<Vec<(Item, Release)>> {
    let ignored = ignored(root)?;
    let projects = scan_projects(items);
    // Check both sides before grouping identical files into one visible row.
    // Keep only version IDs and proposed releases, not entire changelogs.
    let count = projects.len() as u64;
    let mut offers = vec![None; items.len()];
    let duplicates = duplicates(items);
    let mut pins = pins::Pins::default();
    for (i, ((project, kind), indices)) in projects.into_iter().enumerate() {
        job.check()?;
        job.catalog_step(
            format!("Checking {}", items[indices[0]].name),
            i as u64,
            count,
        );
        let versions = versions_for(project, kind)?;
        job.check()?;
        let Some(first) = versions.first() else {
            continue;
        };
        if kind == "mod" {
            pins.history(project, &versions);
        }
        for index in indices {
            let item = &items[index];
            let current = versions.iter().find(|v| v.id == item.version_id);
            let updating = !duplicates.contains_key(&index)
                && first.id != item.version_id
                && !ignored_update(&ignored, &item.file, &first.id, &first.number);
            pins.observe(item, &versions, current, updating, &ignored);
            if updating {
                offers[index] = Some(first.clone());
            }
        }
    }
    pins.finish(items, &mut offers, job)?;
    job.catalog_step("Checked for updates".into(), count, count);
    Ok(rows::group(items)
        .into_iter()
        .filter(|row| !row.members.iter().any(|i| duplicates.contains_key(i)))
        .filter_map(|row| {
            let i = *row.members.iter().find(|&&i| offers[i].is_some())?;
            let release = offers[i].take()?;
            row.members
                .iter()
                .all(|&j| pins.allows(items[j].location, &release))
                .then(|| (items[i].clone(), release))
        })
        .collect())
}

pub fn issues(items: &[Item], loader: &str) -> Vec<String> {
    issues_with_libraries(items, loader, &LoaderLibraries::default())
}

pub fn issues_with_libraries(
    items: &[Item],
    loader: &str,
    libraries: &LoaderLibraries,
) -> Vec<String> {
    let mut result = Vec::new();
    visit_issues(items, loader, libraries, |_, text| result.push(text));
    result
}

/// Keep inventory indices through the scan. Display names can overlap or
/// repeat, and the library can group two distinct installations into one row.
pub(crate) fn visit_issues(
    items: &[Item],
    loader: &str,
    libraries: &LoaderLibraries,
    mut warn: impl FnMut(usize, String),
) {
    use bundles::Provided;
    let mut ids = std::collections::HashSet::new();
    let mut direct = std::collections::HashMap::new();
    let active = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.enabled && item.location != Location::Unassigned);
    for (_, item) in active.clone() {
        ids.extend(item.info.ids().map(|id| (item.location, id)));
        if !item.info.id.is_empty() {
            *direct
                .entry((item.location, &item.info.id))
                .or_insert(0usize) += 1;
        }
    }
    for (index, item) in active {
        if direct
            .get(&(item.location, &item.info.id))
            .is_some_and(|&n| n > 1)
        {
            warn(index, format!("{} appears more than once", item.info.id));
        }
        let actual = item.info.loader.as_str();
        if !loader.is_empty()
            && !actual.is_empty()
            && loader != actual
            && !(loader == "quilt" && actual == "fabric")
        {
            warn(
                index,
                format!(
                    "{} is for {actual}. This instance uses {loader}.",
                    item.file
                ),
            );
        }
        for required in &item.info.required {
            if ids.contains(&(item.location, required)) {
                continue;
            }
            let text = match libraries.provides(item, required) {
                Provided::Satisfied => continue,
                Provided::Absent => format!("{} needs {required}", item.name),
                Provided::Mismatch(message) => format!(
                    "{} needs a different version of {required}. {message}",
                    item.name
                ),
                Provided::Unknown => format!(
                    "{} needs {required}. Could not verify the version included in Fabric Loader.",
                    item.name
                ),
            };
            warn(index, text);
        }
    }
}

#[derive(Clone)]
pub struct Group {
    pub location: Location,
    pub files: Vec<Release>,
    pub replace: Option<Item>,
}
#[derive(Clone, Default)]
pub struct Proposal {
    pub groups: Vec<Group>,
    pub optional: Vec<catalog::Dependency>,
    pub conflicts: Vec<String>,
    /// Current copies explicitly reviewed for replacement. Only disabled
    /// copies will be re-enabled.
    pub(crate) dependency_replacements: Vec<Item>,
    /// Recheck the bundled files which satisfied this plan before staging.
    pub(crate) included_dependencies: Vec<Item>,
}
mod duplicates;
mod pins;
#[cfg(feature = "desktop")]
pub(crate) use duplicates::Duplicates;
pub use duplicates::KeepCopy;
pub(crate) use duplicates::duplicates;
mod replacements;
mod review;
impl Store<'_> {
    pub fn import_files(&self, target: &[Location], paths: &[PathBuf], job: &Job) -> Result<()> {
        ensure!(
            !target.is_empty() && (1..=1000).contains(&paths.len()),
            "Choose files and an installation folder"
        );
        let mut batch = self.batch()?;
        let writer = self.writer(job)?;
        for (index, file) in paths.iter().enumerate() {
            job.check()?;
            job.report(
                format!(
                    "Importing {}",
                    file.file_name().unwrap_or_default().to_string_lossy()
                ),
                index as u64,
                paths.len() as u64,
            );
            for &location in target {
                writer.add(&mut batch, location, file, None, None, false)?;
            }
        }
        batch.commit(job)
    }
    pub fn propose(&self, web: &Web, request: &Request, job: &Job) -> Result<Proposal> {
        self.propose_scoped(web, request, job, |_, _| true)
    }
    pub(crate) fn propose_scoped(
        &self,
        web: &Web,
        request: &Request,
        job: &Job,
        include: impl Fn(Location, &catalog::Dependency) -> bool,
    ) -> Result<Proposal> {
        let mut installed = std::collections::HashMap::new();
        let mut plan = self.propose_from(web, request, job, &mut installed, &[], include)?;
        plan.check_constraints(web, &installed, job)?;
        Ok(plan)
    }
    fn propose_from(
        &self,
        web: &Web,
        request: &Request,
        job: &Job,
        installed: &mut std::collections::HashMap<Location, Vec<Item>>,
        reviewed: &[Release],
        include: impl Fn(Location, &catalog::Dependency) -> bool,
    ) -> Result<Proposal> {
        let mut result = Proposal::default();
        for &location in &request.target {
            let mut release = std::borrow::Cow::Borrowed(&request.release);
            for selected in &request.optional {
                if include(location, selected) {
                    let mut choice = selected.clone();
                    choice.dependency_type = "required".into();
                    release.to_mut().dependencies.push(choice);
                }
            }
            let items = match installed.entry(location) {
                std::collections::hash_map::Entry::Occupied(v) => v.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(job.measure_max("longestInventoryMs", || self.list(location, job))?)
                }
            };
            if let Some(item) = self.included_artifact(items, &release, job)? {
                anyhow::bail!("{} is already included by your host.", item.name);
            }
            if !release.project.is_empty()
                && items
                    .iter()
                    .filter(|item| item.project_id == release.project && item.enabled)
                    .nth(1)
                    .is_some()
            {
                anyhow::bail!(
                    "Multiple files match {} in {}. Keep one copy or correct the match in Content.",
                    release.name,
                    location.title()
                );
            }
            let replace = items
                .iter()
                .find(|item| item.project_id == release.project)
                .cloned();
            if let Some(item) = &replace {
                ensure!(!item.managed, "{} is managed by the host", item.file);
                if item.version_id == release.id {
                    continue;
                }
            }
            let present = items
                .iter()
                .filter(|item| {
                    item.enabled
                        && !item.project_id.is_empty()
                        && item.project_id != release.project
                })
                .map(|item| (item.project_id.clone(), item.version_id.clone()))
                .collect::<Vec<_>>();
            let deps = if release.kind == "mod" {
                let mut included = |release: &Release| {
                    let Some(item) = self.included_artifact(items, release, job)? else {
                        return Ok(false);
                    };
                    result.included_dependencies.push(item.clone());
                    Ok(true)
                };
                let existing = if self.kind == Kind::Client && items.iter().any(|i| i.managed) {
                    catalog::Installed::WithPack(&present, &mut included)
                } else {
                    catalog::Installed::Review(&present)
                };
                job.measure_max("longestDependencyLookupMs", || {
                    catalog::dependencies_for(
                        web,
                        &[&release],
                        reviewed,
                        existing,
                        &request.mc,
                        &request.loader,
                        job,
                    )
                })?
            } else {
                catalog::Dependencies::default()
            };
            result.conflicts.extend(deps.conflicts);
            for dep in deps.optional {
                if present.iter().any(|(project, version)| {
                    dep.project_id.as_ref() == Some(project)
                        || (!version.is_empty() && dep.version_id.as_ref() == Some(version))
                }) {
                    continue;
                }
                if !result.optional.iter().any(|existing| {
                    existing.project_id == dep.project_id && existing.version_id == dep.version_id
                }) {
                    result.optional.push(dep);
                }
            }
            let mut files = vec![request.release.clone()];
            files.extend(deps.required);
            result.review_group(
                Group {
                    location,
                    files,
                    replace,
                },
                items,
            );
        }
        ensure!(
            !result.groups.is_empty(),
            "This release is already installed"
        );
        // Optional projects are suggestions, not instructions to mirror the
        // other side. A later group must not add back an installed suggestion.
        result.optional.retain(|dep| {
            !request
                .target
                .iter()
                .filter_map(|side| installed.get(side))
                .flatten()
                .any(|item| item.matches_dependency(dep))
                && (request.optional.iter().any(|selected| {
                    selected.project_id == dep.project_id && selected.version_id == dep.version_id
                }) || !result.groups.iter().flat_map(|g| &g.files).any(|file| {
                    dep.project_id.as_ref() == Some(&file.project)
                        || dep.pin() == Some(file.id.as_str())
                }))
        });
        Ok(result)
    }
    /// Plan all updates against the same directory snapshots. Identical
    /// dependencies are staged once per location, even across projects.
    pub fn propose_updates(&self, web: &Web, requests: &[Request], job: &Job) -> Result<Proposal> {
        let mut installed = std::collections::HashMap::new();
        let mut combined = Proposal::default();
        let mut projects = std::collections::HashMap::new();
        let mut reviewed = requests
            .iter()
            .map(|r| r.release.clone())
            .collect::<Vec<_>>();
        for request in requests {
            job.check()?;
            let plan =
                self.propose_from(web, request, job, &mut installed, &reviewed, |_, _| true)?;
            combined.conflicts.extend(plan.conflicts);
            combined
                .included_dependencies
                .extend(plan.included_dependencies);
            for item in plan.dependency_replacements {
                combined.include_replacement(item);
            }
            for mut group in plan.groups {
                let primary = &group.files[0];
                let key = (group.location, primary.project.clone());
                if let Some(existing) = projects.get(&key) {
                    if existing != &primary.id {
                        combined
                            .conflicts
                            .push(format!("Different versions requested for {}", primary.name));
                    }
                    continue;
                }
                group.files.retain(|release| {
                    let key = (group.location, release.project.clone());
                    if let Some(existing) = projects.get(&key) {
                        if existing != &release.id {
                            combined
                                .conflicts
                                .push(format!("Different versions requested for {}", release.name));
                        }
                        false
                    } else {
                        projects.insert(key, release.id.clone());
                        true
                    }
                });
                reviewed.extend(group.files.iter().skip(1).cloned());
                combined.groups.push(group);
            }
        }
        ensure!(!combined.groups.is_empty(), "No files to update");
        combined.check_constraints(web, &installed, job)?;
        Ok(combined)
    }
    pub fn apply(&self, web: &Web, proposal: &Proposal, job: &Job) -> Result<()> {
        self.apply_with(web, proposal, job, false, |_, _| {})
    }

    pub(crate) fn stage(
        &self,
        web: &Web,
        proposal: &Proposal,
        batch: &mut Batch,
        job: &Job,
    ) -> Result<()> {
        self.stage_plan(web, proposal, batch, job, false, |_, _| {})
    }

    pub(crate) fn enable_and_update(
        &self,
        web: &Web,
        proposal: &Proposal,
        job: &Job,
    ) -> Result<()> {
        self.apply_with(web, proposal, job, true, |_, _| {})
    }

    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn apply_review(
        &self,
        web: &Web,
        proposal: &Proposal,
        job: &Job,
        enable: bool,
    ) -> Result<Vec<FileChange>> {
        let mut changes = Vec::new();
        self.apply_with(web, proposal, job, enable, |old, installed| {
            changes.push(FileChange {
                previous: old.cloned(),
                installed,
            });
        })?;
        Ok(changes)
    }

    fn apply_with(
        &self,
        web: &Web,
        proposal: &Proposal,
        job: &Job,
        enable: bool,
        record: impl FnMut(Option<&Item>, Item),
    ) -> Result<()> {
        ensure!(
            !enable
                || self.kind == Kind::Server
                    && proposal.groups.iter().all(|g| g
                        .replace
                        .as_ref()
                        .is_some_and(|item| !item.enabled)
                        && g.location.kind() == "mod"),
            "Disabled mod changed. Refresh and try again."
        );
        let mut batch = self.batch()?;
        job.measure_max("prepareInstallMs", || {
            self.stage_plan(web, proposal, &mut batch, job, enable, record)
        })?;
        job.measure_max("installCommitMs", || batch.commit(job))?;
        for file in proposal.groups.iter().flat_map(|g| &g.files) {
            web.requirements.remember(file);
        }
        Ok(())
    }

    fn stage_plan(
        &self,
        web: &Web,
        proposal: &Proposal,
        batch: &mut Batch,
        job: &Job,
        enable: bool,
        mut record: impl FnMut(Option<&Item>, Item),
    ) -> Result<()> {
        ensure!(
            proposal.conflicts.is_empty() && !proposal.groups.is_empty(),
            "Resolve mod conflicts before installing"
        );
        let temp = tempfile::tempdir()?;
        let stage = Root::open(temp.path())?;
        let writer = self.writer(job)?;
        for item in &proposal.included_dependencies {
            job.check()?;
            self.verify_bytes(item)?;
        }
        let mut files = vec![];
        for group in &proposal.groups {
            ensure!(!group.files.is_empty(), "Empty installation plan");
            for version in &group.files {
                version.validate()?;
                writer.check_writable(group.location, &version.file)?;
                files.push((version.file.clone(), version.artifact.clone()));
            }
        }
        job.measure_max("prepareDownloadsMs", || {
            web.download_many(&stage, &files, job)
        })?;
        let mut changes = Vec::new();
        let mut retired = replacements::Replacements::default();
        for group in &proposal.groups {
            for (i, version) in group.files.iter().enumerate() {
                job.check()?;
                let dep = proposal.dependency_replacement(group.location, &version.project);
                let old = if i == 0 { group.replace.as_ref() } else { dep };
                if let Some(item) = old {
                    self.confirm_replacement(item)?;
                }
                let activate = enable || dep.is_some_and(|old| !old.enabled);
                let installed = writer.add(
                    batch,
                    group.location,
                    &stage.child(&version.file)?,
                    Some(version),
                    old,
                    activate,
                )?;
                if self.kind == Kind::Server
                    && let Some(old) = old
                {
                    retired.record(old, &installed);
                }
                record(old, installed);
                if let Some(old) = old.filter(|item| !item.enabled) {
                    changes.push((group.location, old.file.as_str(), false));
                    changes.push((group.location, version.file.as_str(), !activate));
                }
            }
        }
        if self.kind == Kind::Server {
            self.stage_disabled_changes(batch, changes)?;
            retired.stage(self.root, batch)?;
        }
        Ok(())
    }
}
#[derive(Clone)]
pub struct Request {
    pub release: Release,
    pub mc: String,
    pub loader: String,
    pub target: Vec<Location>,
    pub optional: Vec<catalog::Dependency>,
}
#[cfg(feature = "desktop")]
mod copies;
#[cfg(feature = "desktop")]
pub(crate) use copies::{Copies, Inventory};
pub mod compatibility;
pub(crate) mod dependencies;
#[cfg(test)]
pub(crate) mod fixtures;
pub(crate) mod rows;

pub fn categories(profile: &Root) -> Result<BTreeMap<String, bool>> {
    let data: Vec<Value> = read_or_default(&profile.child(CATEGORIES)?)?;
    Ok(data
        .iter()
        .filter_map(|row| Some((row["modId"].as_str()?.to_owned(), row["required"] != false)))
        .collect())
}

impl Store<'_> {
    /// Move enabled, disabled and unassigned variants as a single transaction.
    /// Two different jars with the same file name require an explicit choice.
    pub fn assign(&self, file: &str, category: &str, job: &Job) -> Result<()> {
        self.assign_many(&[(file.to_owned(), category.to_owned())], job)
    }
    pub fn assign_many(&self, changes: &[(String, String)], job: &Job) -> Result<()> {
        ensure!(self.kind == Kind::Server, "Choose a server instance");
        ensure!(!changes.is_empty(), "Select at least one location");
        let mut batch = self.batch()?;
        for (file, category) in changes {
            self.stage_assignment(&mut batch, file, category, job)?;
        }
        self.assigned_disabled(&mut batch, changes)?;
        batch.commit(job)
    }
    fn stage_assignment(
        &self,
        batch: &mut Batch,
        file: &str,
        category: &str,
        job: &Job,
    ) -> Result<()> {
        self.writer(job)?.check_writable(Location::Mods, file)?;
        let targets = match category {
            "server-only" => vec![(Location::Mods, true)],
            "client-only" => vec![(Location::Shared, true)],
            "both" => vec![(Location::Mods, true), (Location::Shared, true)],
            "unassigned" => vec![(Location::Unassigned, true)],
            "disabled" => vec![(Location::Mods, false)],
            _ => anyhow::bail!("Invalid mod category"),
        };
        let mut source = None;
        let mut metadata = None;
        let mut remove = Vec::new();
        let mut copy = Vec::new();
        let mut manifests = Vec::new();
        for location in [Location::Mods, Location::Shared, Location::Unassigned] {
            let mut any = false;
            let dir = self.dir(location)?;
            let mut candidates = vec![
                (format!("{dir}/{file}"), targets.contains(&(location, true))),
                (
                    format!("{dir}/{file}.disabled"),
                    targets.contains(&(location, false)),
                ),
            ];
            if location == Location::Mods {
                candidates.push((format!("mods_disabled/{file}"), false));
                candidates.push((format!("mods_disabled/{file}.disabled"), false));
            }
            for (relative, needed) in candidates {
                job.check()?;
                let path = self.root.child(&relative)?;
                if path.try_exists()? {
                    any = true;
                    let hash = sha256(&path)?;
                    if let Some((_, expected)) = &source {
                        ensure!(
                            expected == &hash,
                            "Conflicting copies of {file}. Keep the version you want before moving it."
                        );
                    } else {
                        source = Some((path, hash));
                    }
                    if !needed {
                        remove.push(relative);
                    }
                } else if needed {
                    copy.push(relative);
                }
            }
            let manifest = self.manifest(location, file)?;
            let path = self.root.child(&manifest)?;
            let needed = targets.iter().any(|(loc, _)| loc == &location);
            if path.try_exists()? {
                if !any {
                    ensure!(!needed, "An old manifest exists for {file}");
                    continue;
                }
                if metadata.is_none() {
                    metadata = Some(path);
                }
                if !needed {
                    remove.push(manifest);
                }
            } else if needed {
                manifests.push(manifest);
            }
        }
        let (source, hash) = source.context("Mod not found")?;
        for path in copy {
            batch.copy(&path, &source)?;
        }
        if let Some(meta) = metadata {
            for path in manifests {
                batch.copy(&path, &meta)?;
            }
        }
        for path in remove {
            batch.remove(&path)?;
        }
        ensure!(sha256(&source)? == hash, "The source file changed");
        Ok(())
    }
}

mod disabled;
pub mod transition;
