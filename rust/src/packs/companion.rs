use super::remote::Companion;
use crate::{runtime::Runtime, storage::Root};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Descriptor {
    pub schema_version: u8,
    pub status: String,
    pub server_fingerprint: String,
    pub server_version: String,
    pub source: Option<Companion>,
    pub runtime: Option<Runtime>,
    pub artifact_sha256: Option<String>,
}
use super::remote::{Selected, Source, digest, identifier};
use crate::{
    job::Job,
    net::Web,
    storage::{read_json, write_json},
};
use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
const REGISTRY: &str = "client-packs/companions.json";
const TYPE: &str = "minecraft-core-client-companions";

// A Modrinth archive uses SHA-512 as its cache key. Pairings from all
// providers identify the exact archive by SHA-256. Keep a tiny lookup hint
// instead of duplicating the archive or scanning the cache at every poll.
pub(crate) fn remember_archive(profile: &Root, hash: &str, key: &str) -> Result<()> {
    digest(hash)?;
    ensure!(
        key.len() == 128
            && key
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid cache key"
    );
    let path = profile.dir("cache/paired-archives")?.child(hash)?;
    crate::storage::write_bytes(&path, key.as_bytes())
}

pub(crate) fn archive_path(profile: &Root, hash: &str) -> Result<std::path::PathBuf> {
    digest(hash)?;
    let path = profile.child(&format!("cache/objects/{hash}"))?;
    if path.try_exists()? {
        return Ok(path);
    }
    let hint = profile.child(&format!("cache/paired-archives/{hash}"))?;
    let raw = crate::storage::bytes(&hint, 128)?;
    let key = std::str::from_utf8(&raw)?;
    ensure!(
        key.len() == 128
            && key
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid cache reference"
    );
    profile.child(&format!("cache/objects/{key}"))
}

#[derive(Clone, Debug)]
pub struct Inspection {
    pub descriptor: Descriptor,
    pub title: String,
    pub extra_bytes: u64,
    pub mods: super::input::ModComparison,
}

impl Descriptor {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1 && matches!(self.status.as_str(), "unpaired" | "ready"),
            "Unknown client pack descriptor"
        );
        ensure!(
            !self.server_version.is_empty()
                && self.server_version.len() <= 128
                && !self.server_version.contains(['/', '\\'])
                && !self.server_version.chars().any(char::is_control),
            "Invalid host version"
        );
        digest(&self.server_fingerprint)?;
        if self.status == "unpaired" {
            ensure!(
                self.source.is_none() && self.artifact_sha256.is_none() && self.runtime.is_none(),
                "Invalid unpaired client"
            );
        } else {
            self.source
                .as_ref()
                .context("Missing client release")?
                .validate()?;
            digest(
                self.artifact_sha256
                    .as_deref()
                    .context("Missing client checksum")?,
            )?;
            self.runtime
                .as_ref()
                .context("Missing client runtime")?
                .validate()?;
        }
        Ok(())
    }
    pub fn unpaired(source: &Source, rt: &Runtime, choices: &[String]) -> Result<Self> {
        let server_fingerprint = source.fingerprint(rt, choices)?;
        let descriptor = Self {
            schema_version: 1,
            status: "unpaired".into(),
            server_fingerprint,
            server_version: source.version.clone(),
            source: None,
            artifact_sha256: None,
            runtime: None,
        };
        descriptor.validate()?;
        Ok(descriptor)
    }
    pub fn pair(
        source: &Source,
        rt: &Runtime,
        choices: &[String],
        client: Companion,
        web: &Web,
        job: &Job,
    ) -> Result<Self> {
        Ok(Self::inspect(source, rt, choices, client, web, job)?.0)
    }
    pub fn inspect(
        source: &Source,
        rt: &Runtime,
        choices: &[String],
        client: Companion,
        web: &Web,
        job: &Job,
    ) -> Result<(Self, String, u64)> {
        let (descriptor, bundle) = Self::inspect_bundle(source, rt, choices, client, web, job)?;
        let bytes = bundle
            .download_bytes(&[])
            .context("Unknown client archive download sizes")?;
        Ok((descriptor, bundle.title, bytes))
    }

    pub fn inspect_for(
        host: &super::state::Installed,
        client: Companion,
        web: &Web,
        job: &Job,
    ) -> Result<Inspection> {
        let source = host.source.as_ref().context("Missing server pack source")?;
        let (descriptor, bundle) =
            Self::inspect_bundle(source, &host.runtime, &host.optional, client, web, job)?;
        let extra_bytes = bundle
            .download_bytes(&[])
            .context("Unknown client archive download sizes")?;
        let mods = bundle.compare_mods(host, job)?;
        Ok(Inspection {
            descriptor,
            title: bundle.title,
            extra_bytes,
            mods,
        })
    }

    fn inspect_bundle(
        source: &Source,
        rt: &Runtime,
        choices: &[String],
        client: Companion,
        web: &Web,
        job: &Job,
    ) -> Result<(Self, super::input::Bundle)> {
        let mut result = Self::unpaired(source, rt, choices)?;
        ensure!(
            source.accepts(&client),
            "Choose a matching asset in the same release"
        );
        let selected = client.resolve(web, job)?;
        ensure!(
            selected.bundle.runtime.as_ref() == Some(rt),
            "The server and client require different runtimes"
        );
        result.source = Some(client);
        result.artifact_sha256 = Some(selected.bundle.sha256.clone());
        result.runtime = Some(rt.clone());
        result.status = "ready".into();
        result.validate()?;
        Ok((result, selected.bundle))
    }
    pub fn resolve(&self, web: &Web, job: &Job) -> Result<Selected> {
        self.validate()?;
        let next = self
            .source
            .as_ref()
            .context("The server has no paired client pack")?
            .resolve(web, job)?;
        ensure!(
            self.runtime == next.bundle.runtime
                && self.artifact_sha256.as_ref() == Some(&next.bundle.sha256),
            "The client archive has changed. Ask the host to pair it again."
        );
        Ok(next)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    server_id: String,
    descriptor: Descriptor,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    r#type: String,
    schema_version: u8,
    sequence: u64,
    records: Vec<Record>,
}
#[derive(Serialize, Deserialize)]
struct Registry {
    #[serde(flatten)]
    data: Payload,
    checksum: String,
}
fn checksum(data: &Payload) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(data)?)))
}

fn read(profile: &Root) -> Result<Payload> {
    let file = profile.child(REGISTRY)?;
    if !file.try_exists()? {
        return Ok(Payload {
            r#type: TYPE.into(),
            schema_version: 1,
            sequence: 0,
            records: vec![],
        });
    }
    let registry: Registry = read_json(&file)?;
    let data = registry.data;
    ensure!(
        data.r#type == TYPE
            && data.schema_version == 1
            && data.records.len() <= 1000
            && registry.checksum == checksum(&data)?,
        "Client registry checksum mismatch"
    );
    let mut seen = HashSet::new();
    for record in &data.records {
        identifier(&record.server_id)?;
        record.descriptor.validate()?;
        ensure!(
            record.descriptor.status == "ready"
                && seen.insert((&record.server_id, &record.descriptor.server_fingerprint)),
            "Invalid client registry record"
        );
    }
    Ok(data)
}
pub fn remember(profile: &Root, server_id: &str, descriptor: &Descriptor) -> Result<()> {
    identifier(server_id)?;
    descriptor.validate()?;
    ensure!(descriptor.status == "ready", "No client pack selected");
    let dir = profile.dir("client-packs")?;
    let _lock = dir.guard("companions.lock")?;
    let mut data = read(profile)?;
    data.records.retain(|r| {
        r.server_id != server_id || r.descriptor.server_fingerprint != descriptor.server_fingerprint
    });
    ensure!(data.records.len() < 1000, "The registry is full");
    data.records.push(Record {
        server_id: server_id.into(),
        descriptor: descriptor.clone(),
    });
    data.sequence = data.sequence.checked_add(1).context("Registry overflow")?;
    let registry = Registry {
        checksum: checksum(&data)?,
        data,
    };
    write_json(&profile.child(REGISTRY)?, &registry)
}
pub fn lookup(profile: &Root, server_id: &str, fingerprint: &str) -> Result<Option<Descriptor>> {
    Ok(read(profile)?
        .records
        .into_iter()
        .find(|r| r.server_id == server_id && r.descriptor.server_fingerprint == fingerprint)
        .map(|r| r.descriptor))
}
