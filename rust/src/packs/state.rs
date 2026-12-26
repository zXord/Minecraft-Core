use super::{companion::Descriptor, remote::Source};
use crate::{profile::Kind, runtime::Runtime, storage::Root};
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;

pub const CLIENT: &str = ".minecraft-core-client-pack.json";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owned {
    pub path: String,
    pub hash: String,
    pub bytes: u64,
    pub preserve: bool,
    // Only present when an originally managed file was kept by the user.
    // A local collision has no pack baseline and must never acquire one.
    pub kept_pack_hash: Option<String>,
    pub seed: bool,
}
impl Owned {
    pub(super) fn pack_hash(&self) -> Option<&str> {
        if self.seed {
            None
        } else if self.preserve {
            self.kept_pack_hash.as_deref()
        } else {
            Some(&self.hash)
        }
    }
}
#[derive(Clone, Debug)]
pub struct Installed {
    pub source: Option<Source>,
    pub runtime: Runtime,
    pub descriptor: Option<Descriptor>,
    pub optional: Vec<String>,
    pub entries: BTreeMap<String, Owned>,
    pub installed_at: String,
    pub revision: u64,
    pub manifest: Option<String>,
    pub lwjgl: Option<String>,
}
mod verification;
use super::{
    companion,
    input::{check_path, seed},
    remote::{digest, identifier},
};
use crate::{
    install,
    storage::{read_json, read_or_default, simple_name},
    transaction::Batch,
};
use anyhow::{Context, ensure};
use chrono::Utc;
use serde_json::json;
use std::collections::HashSet;
use uuid::Uuid;
#[cfg(feature = "desktop")]
pub(crate) use verification::ClientProblem;
#[cfg(feature = "desktop")]
pub(crate) use verification::accepts_setting;
pub(super) use verification::unchanged_text;
pub use verification::{Verification, verify};
pub(crate) use verification::{client_problems, verify_mods};

pub(crate) const HISTORY: &str = ".minecraft-core-state/rust-history.json";

pub fn active(root: &Root, kind: Kind) -> Result<bool> {
    if kind == Kind::Client {
        return Ok(root.child(CLIENT)?.try_exists()?);
    }
    Ok(active_server_header(root)?.is_some())
}

/// The dashboard can display the pack from this same ownership check.
/// Keep incomplete headers managed until a full inspection or recovery.
pub(crate) fn active_server_header(root: &Root) -> Result<Option<Value>> {
    let path = root.child(install::MANAGED)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let value: Value = read_json(&path)?;
    if value["schemaVersion"] != 1 || value["modpackManaged"] != false {
        return Ok(Some(value));
    }
    if matches!(
        value["lifecycleMode"].as_str(),
        Some("files-only" | "uninstalled")
    ) && value["manifestId"].is_null()
    {
        return Ok(None);
    }
    // The original app retains the prior ownership manifest on detach,
    // with no lifecycleMode field. Incomplete records stay blocked.
    if value.get("lifecycleMode").is_none()
        && let Some(id) = value["manifestId"].as_str()
    {
        let document: Value = read_json(&root.child(&manifest(id)?)?)?;
        ensure!(
            document["installationId"] == id
                && document["schemaVersion"] == 1
                && document["entries"].is_array(),
            "Mismatched detached server manifest"
        );
        return Ok(None);
    }
    Ok(Some(value))
}
fn string(value: &Value, key: &str) -> Result<String> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .with_context(|| format!("Invalid pack ownership field {key}"))
}
pub(crate) fn manifest(id: &str) -> Result<String> {
    identifier(id)?;
    Ok(format!(
        ".minecraft-core-state/manifests/{}.json",
        simple_name(id)?
    ))
}

fn ownership(data: &Value, kind: Kind) -> Result<BTreeMap<String, Owned>> {
    let entries = data["entries"]
        .as_array()
        .context("Missing ownership records")?;
    ensure!(
        entries.len()
            <= if kind == Kind::Server {
                10_000
            } else {
                100_000
            },
        "Too many ownership records"
    );
    let mut result = BTreeMap::new();
    let mut seen = HashSet::new();
    for row in entries {
        let path = string(row, "path")?;
        crate::storage::relative(&path)?;
        let key = path.to_lowercase();
        ensure!(
            row["pathKey"] == key && seen.insert(key.clone()),
            "Invalid or duplicate ownership key for {path}"
        );
        let bytes = string(row, "size")?.parse::<u64>()?;
        let always_seed = seed(kind, &key);
        let (hash, preserve, seeded) = if kind == Kind::Client {
            ensure!(
                row["policy"]
                    == if always_seed {
                        "preserve-after-seed"
                    } else {
                        "managed"
                    },
                "Invalid client policy"
            );
            ensure!(
                row.get("preserved").is_none_or(Value::is_boolean),
                "Invalid preserved flag"
            );
            (
                string(row, "sha256")?,
                row["preserved"] == true,
                always_seed,
            )
        } else {
            let hash = string(row, "installedHash")?;
            digest(&hash)?;
            let origin = string(row, "origin")?;
            let policy = string(row, "managementPolicy")?;
            ensure!(
                matches!(origin.as_str(), "pack" | "runtime" | "user" | "application")
                    && matches!(
                        policy.as_str(),
                        "replaceable-managed"
                            | "preserve-after-seed"
                            | "protected"
                            | "ignored-rejected"
                    ),
                "Invalid server ownership"
            );
            // Old manifests may list loader files, application data and user
            // files. They are never a source of authority for arbitrary writes.
            if matches!(origin.as_str(), "runtime" | "application") || policy == "ignored-rejected"
            {
                continue;
            }
            if origin == "user" && check_path(kind, &path).is_err() {
                continue;
            }
            (
                hash,
                origin == "user" || policy == "protected",
                always_seed || policy == "preserve-after-seed",
            )
        };
        check_path(kind, &path)?;
        digest(&hash)?;
        let kept_pack_hash = if preserve && !seeded && !row["keptPackSha256"].is_null() {
            let original = string(row, "keptPackSha256")?;
            digest(&original)?;
            Some(original)
        } else {
            None
        };
        result.insert(
            key,
            Owned {
                path,
                hash,
                bytes,
                preserve,
                kept_pack_hash,
                seed: seeded,
            },
        );
    }
    for key in result.keys() {
        for (i, _) in key.match_indices('/') {
            ensure!(
                !result.contains_key(&key[..i]),
                "Overlapping ownership paths"
            );
        }
    }
    Ok(result)
}
pub fn read(root: &Root, kind: Kind) -> Result<Option<Installed>> {
    if !active(root, kind)? {
        return Ok(None);
    }
    let mut entries;
    let installed = match kind {
        Kind::Server => {
            let data: Value = read_json(&root.child(install::MANAGED)?)?;
            ensure!(
                data["schemaVersion"] == 1 && data["modpackManaged"] == true,
                "The server pack needs recovery"
            );
            let id = string(&data, "manifestId")?;
            let value: Value = read_json(&root.child(&manifest(&id)?)?)?;
            ensure!(
                value["schemaVersion"] == 1 && value["installationId"] == id,
                "Mismatched server manifest"
            );
            let source: Source = serde_json::from_value(data["source"].clone())?;
            let runtime = serde_json::from_value(data["runtime"].clone())?;
            let optional: Vec<String> =
                serde_json::from_value(data["selectedOptionalFiles"].clone())?;
            source.fingerprint(&runtime, &optional)?;
            entries = ownership(&value, kind)?;
            let worlds = crate::backup::world_names(root)?;
            for (key, item) in &mut entries {
                if worlds.iter().any(|s| {
                    key.split('/')
                        .next()
                        .is_some_and(|p| s.eq_ignore_ascii_case(p))
                }) {
                    item.seed = true;
                }
            }
            Installed {
                source: Some(source),
                runtime,
                descriptor: None,
                optional,
                entries,
                installed_at: string(&data, "installedAt")?,
                revision: data["contentRevision"]
                    .as_u64()
                    .context("Missing pack revision")?,
                manifest: Some(id),
                lwjgl: None,
            }
        }
        Kind::Client => {
            let data: Value = read_json(&root.child(CLIENT)?)?;
            let is_mmc = data["schemaVersion"] == 2;
            ensure!(
                data["schemaVersion"] == 1 || is_mmc && data["contentFormat"] == "multimc",
                "Unsupported client manifest"
            );
            let descriptor: Descriptor = serde_json::from_value(data["descriptor"].clone())?;
            descriptor.validate()?;
            let runtime = descriptor
                .runtime
                .clone()
                .context("Unpaired client manifest")?;
            let optional: Vec<String> = serde_json::from_value(data["optionalFileIds"].clone())?;
            ensure!(
                optional.len() <= 10000 && (!is_mmc || optional.is_empty()),
                "Invalid client options"
            );
            let mut seen = HashSet::new();
            for option in &optional {
                identifier(option)?;
                ensure!(seen.insert(option), "Duplicate pack option");
            }
            let lwjgl = data["runtimeConstraints"]["lwjglVersion"]
                .as_str()
                .map(String::from);
            if let Some(version) = &lwjgl {
                crate::net::segment(version)?;
            }
            Installed {
                source: None,
                runtime,
                descriptor: Some(descriptor),
                optional,
                entries: ownership(&data, kind)?,
                installed_at: String::new(),
                revision: 0,
                manifest: None,
                lwjgl,
            }
        }
    };
    Ok(Some(installed))
}

impl Installed {
    pub fn title(&self) -> &str {
        self.source
            .as_ref()
            .map(|s| s.title.as_str())
            .unwrap_or("Matching Client Pack")
    }
    pub fn version(&self) -> &str {
        self.source
            .as_ref()
            .map(|s| s.version.as_str())
            .or_else(|| self.descriptor.as_ref().map(|d| d.server_version.as_str()))
            .unwrap_or_default()
    }
    pub fn fingerprint(&self) -> Result<String> {
        if let Some(source) = &self.source {
            return source.fingerprint(&self.runtime, &self.optional);
        }
        Ok(self
            .descriptor
            .as_ref()
            .context("Missing descriptor")?
            .server_fingerprint
            .clone())
    }
    pub fn advertised(&self, profile: &Root, id: &str) -> Result<Descriptor> {
        let source = self.source.as_ref().context("No host pack")?;
        let unpaired = Descriptor::unpaired(source, &self.runtime, &self.optional)?;
        let Some(registered) = companion::lookup(profile, id, &unpaired.server_fingerprint)? else {
            return Ok(unpaired);
        };
        ensure!(
            registered.runtime.as_ref() == Some(&self.runtime)
                && registered
                    .source
                    .as_ref()
                    .is_some_and(|s| source.accepts(s)),
            "Client pack no longer matches"
        );
        Ok(registered)
    }
}

#[cfg(feature = "desktop")]
pub(crate) fn managed_role(path: &str) -> &'static str {
    role(&path.to_lowercase(), false)
}

fn role(key: &str, seed: bool) -> &'static str {
    match key.split('/').next().unwrap_or_default() {
        "mods" => "mod",
        "config" | "defaultconfigs" | "server.properties" => "configuration",
        "resourcepacks" => "resource",
        "shaderpacks" => "shader",
        _ if seed && key.contains('/') => "world",
        _ => "other",
    }
}

pub(crate) fn save_server(
    batch: &mut Batch,
    installed: &Installed,
    mode: Option<&str>,
) -> Result<()> {
    let source = installed.source.as_ref().context("Missing pack source")?;
    let id = Uuid::new_v4().to_string();
    let mut data = json!({"schemaVersion":1,"modpackManaged":mode.is_none(),"source":source,"runtime":installed.runtime,
        "selectedOptionalFiles":installed.optional,"installedAt":installed.installed_at,"contentRevision":installed.revision,"manifestId":id});
    if mode == Some("detached") {
        // The reviewed manifest stays byte-for-byte intact. Its contents
        // and the previous ownership header are part of Review::recheck.
        data["manifestId"] = json!(
            installed
                .manifest
                .as_ref()
                .context("Missing detached manifest")?
        );
    } else if let Some(mode) = mode {
        ensure!(
            matches!(mode, "files-only" | "uninstalled"),
            "Unknown pack action"
        );
        data["manifestId"] = Value::Null;
        data["lifecycleMode"] = json!(mode);
        data["provenance"] =
            json!({"classification":mode,"inspectionFingerprint":installed.fingerprint()?});
    } else {
        let entries=installed.entries.iter().map(|(key,item)|{
            let mut row = json!({"path":item.path,"pathKey":key,"origin":if item.preserve{"user"}else{"pack"},
                "managementPolicy":if item.preserve{"protected"}else if item.seed{"preserve-after-seed"}else{"replaceable-managed"},
                "role":role(key,item.seed),"installedHash":item.hash,"size":item.bytes.to_string(),"priorBaseline":null});
            if let Some(hash) = &item.kept_pack_hash {
                row["keptPackSha256"] = json!(hash);
            }
            row
        }).collect::<Vec<_>>();
        ensure!(
            entries.len() <= 10_000,
            "Server manifest exceeds 10,000 files"
        );
        let content = json!({"schemaVersion":1,"installationId":id,"entries":entries});
        ensure!(
            serde_json::to_vec_pretty(&content)?.len() <= 8 << 20,
            "Server manifest is too large"
        );
        batch.json(&manifest(&id)?, &content)?;
    }
    batch.json(install::MANAGED, &data)
}

pub(crate) fn save_client(batch: &mut Batch, installed: &Installed, multimc: bool) -> Result<()> {
    let descriptor = installed
        .descriptor
        .as_ref()
        .context("Missing client pack descriptor")?;
    let entries=installed.entries.iter().map(|(key,item)|{
        let mut row=json!({"path":item.path,"pathKey":key,"sha256":item.hash,"size":item.bytes.to_string(),"policy":if item.seed{"preserve-after-seed"}else{"managed"}});
        if item.preserve{row["preserved"]=json!(true);}
        if let Some(hash) = &item.kept_pack_hash {
            row["keptPackSha256"] = json!(hash);
        }
        row
    }).collect::<Vec<_>>();
    let mut data = json!({"schemaVersion":1,"descriptor":descriptor,"entries":entries,"optionalFileIds":installed.optional});
    if multimc {
        data["schemaVersion"] = json!(2);
        data["contentFormat"] = json!("multimc");
        data["runtimeConstraints"] = json!({"lwjglVersion":installed.lwjgl});
    }
    batch.json(CLIENT, &data)
}

mod history;
pub(crate) use history::AUDIT_DIRECTORY;
pub(super) use history::Audit;
pub use history::history;
