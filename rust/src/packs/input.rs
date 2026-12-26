use crate::{
    job::Job,
    net::{Artifact, Web},
    profile::Kind,
    runtime::Runtime,
    storage::Root,
};
use anyhow::Result;
use std::{collections::BTreeMap, path::Path, sync::Arc};
mod comparison;
mod metadata;
pub use comparison::ModComparison;
mod server;
pub use server::ServerAdvice;
mod roots;
mod source;
use source::Source;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Mrpack,
    MultiMc,
    Server,
}
#[derive(Clone, Debug)]
pub struct Choice {
    pub id: String,
    pub path: String,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct FileTotals {
    pub files: usize,
    pub mods: usize,
    /// Declared remote bytes, excluding the archive and game runtime.
    pub download_bytes: Option<u64>,
}
#[derive(Clone, Debug)]
pub(crate) enum Payload {
    File(String),
    Remote(Artifact),
}
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub path: String,
    pub payload: Payload,
    pub optional: Option<String>,
    shared_required: bool,
}
#[derive(Debug)]
pub struct Bundle {
    source: Arc<Source>,
    pub(crate) delivery: Option<Arc<crate::management::PackDelivery>>,
    #[cfg(feature = "desktop")]
    pub(super) download: Option<Arc<tempfile::TempDir>>,
    pub roots: Vec<String>,
    pub selected_root: Option<String>,
    pub archive_type: &'static str,
    pub expanded: u64,
    pub count: usize,
    paths: Arc<Vec<String>>,
    layout: Vec<String>,
    require_index: bool,
    pub side: Kind,
    pub format: Format,
    pub title: String,
    pub version: String,
    pub runtime: Option<Runtime>,
    pub lwjgl: Option<String>,
    pub optional: Vec<Choice>,
    pub server_advice: ServerAdvice,
    pub skipped: Vec<String>,
    pub sha256: String,
    pub(super) parts: Arc<Vec<super::volumes::Part>>,
    entries: BTreeMap<String, Entry>,
}

use crate::{
    archive,
    net::{provider_url, segment},
    storage::{self, relative},
};
use anyhow::{Context, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, io::Read};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Index {
    format_version: u64,
    game: String,
    version_id: String,
    name: String,
    summary: Option<String>,
    files: Vec<Download>,
    dependencies: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Download {
    path: String,
    file_size: u64,
    hashes: BTreeMap<String, String>,
    env: Option<Environment>,
    downloads: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Environment {
    client: Requirement,
    server: Requirement,
}
#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Requirement {
    Required,
    Optional,
    Unsupported,
}

fn allowed_text(s: &str, limit: usize) -> bool {
    !s.is_empty() && s.chars().count() <= limit && !s.chars().any(char::is_control)
}
fn reserved(key: &str) -> bool {
    let first = key.split('/').next().unwrap_or_default();
    let ext = key.rsplit('.').next().unwrap_or_default();
    matches!(
        first,
        "saves"
            | "screenshots"
            | "logs"
            | "crash-reports"
            | "versions"
            | "libraries"
            | "assets"
            | "runtime"
            | "runtimes"
            | "java"
            | "jre"
            | "jdk"
            | "natives"
            | "auth"
            | "credentials"
            | ".minecraft"
            | "backups"
            | "client"
            | ".git"
            | "cache"
            | "identities"
    ) || key.split('/').any(|s| {
        s.starts_with(".minecraft-core")
            || s.starts_with("minecraft-core-")
            || matches!(
                s,
                "client-config.json"
                    | "xmcl-auth.json"
                    | "auth.json"
                    | "accounts.json"
                    | "credentials.json"
                    | "launcher_accounts.json"
                    | "launcher_profiles.json"
                    | "usercache.json"
                    | "banned-ips.json"
                    | "banned-players.json"
                    | "ops.json"
                    | "whitelist.json"
                    | "session.lock"
                    | "eula.txt"
                    | "user_jvm_args.txt"
                    | "win_args.txt"
                    | "unix_args.txt"
                    | "fabric-server-launcher.properties"
                    | "server-icon.lock"
            )
    }) || matches!(
        ext,
        "bat"
            | "cmd"
            | "com"
            | "exe"
            | "msi"
            | "ps1"
            | "psm1"
            | "psd1"
            | "sh"
            | "bash"
            | "vbs"
            | "vbe"
            | "wsf"
            | "wsh"
            | "scr"
            | "dll"
            | "so"
            | "dylib"
            | "lnk"
            | "url"
            | "hta"
            | "cpl"
            | "reg"
            | "pif"
            | "sys"
    ) || !key.contains('/') && key.ends_with(".jar")
}

pub(crate) fn check_path(side: Kind, name: &str) -> Result<String> {
    let key = relative(name)?.to_lowercase();
    ensure!(!reserved(&key), "Protected pack path: {name}");
    if side == Kind::Client {
        ensure!(
            key != "server.properties",
            "A client pack cannot supply server settings"
        );
    }
    Ok(key)
}

pub(super) fn prepared_path(key: &str) -> bool {
    matches!(key, "server.properties" | "server-icon.png")
        || key.split_once('/').is_some_and(|(first, _)| {
            matches!(
                first,
                "config"
                    | "defaultconfigs"
                    | "discordintegration-data"
                    | "kubejs"
                    | "mods"
                    | "resourcepacks"
                    | "resources"
                    | "scripts"
                    | "shaderpacks"
                    | "tacz"
                    | "world"
                    | "world_nether"
                    | "world_the_end"
            )
        })
}
pub(crate) fn seed(side: Kind, key: &str) -> bool {
    match side {
        Kind::Client => matches!(key, "options.txt" | "optionsof.txt" | "servers.dat"),
        Kind::Server => {
            key == "server.properties"
                || key == "server-icon.png"
                || matches!(
                    key.split('/').next(),
                    Some("world" | "world_nether" | "world_the_end")
                )
        }
    }
}

pub fn inspect(path: &Path, side: Kind, job: &Job) -> Result<Bundle> {
    inspect_root(path, side, None, job)
}

pub fn inspect_root(path: &Path, side: Kind, folder: Option<&str>, job: &Job) -> Result<Bundle> {
    let bundle = guided(path, side, folder, job)?;
    ensure!(
        !bundle.needs_root(),
        "Choose a single supported server pack root"
    );
    Ok(bundle)
}

pub(super) fn guided(path: &Path, side: Kind, folder: Option<&str>, job: &Job) -> Result<Bundle> {
    job.check()?;
    use crate::job::PackStep;
    job.pack_step(PackStep::Workspace);
    ensure!(
        path.is_file() && path.metadata()?.len() <= 16 << 30,
        "Invalid archive file"
    );
    let (source, files, parts) = Source::open(path, job)?;
    job.pack_step(PackStep::Safety);
    let hash = parts
        .first()
        .context("Missing primary volume")?
        .sha256
        .clone();
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Local archive")
        .to_owned();
    let roots = if side == Kind::Server {
        roots::candidates(&files)?
    } else {
        Vec::new()
    };
    let mut expanded = 0u64;
    for name in &files {
        job.check()?;
        expanded = expanded
            .checked_add(source.size(name)?)
            .context("Archive size overflow")?;
    }
    let mut result = Bundle {
        archive_type: source.kind(),
        delivery: None,
        source: Arc::new(source),
        #[cfg(feature = "desktop")]
        download: None,
        roots,
        expanded,
        count: files.len(),
        selected_root: None,
        paths: Arc::default(),
        layout: vec![],
        require_index: path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("mrpack")),
        side,
        format: Format::Server,
        title,
        version: "local".into(),
        runtime: None,
        lwjgl: None,
        optional: vec![],
        server_advice: ServerAdvice::default(),
        skipped: vec![],
        sha256: hash,
        parts: Arc::new(parts),
        entries: BTreeMap::new(),
    };
    if folder.is_none() && result.roots.len() > 1 {
        result.paths = Arc::new(files);
        return Ok(result);
    }
    let proposed = folder
        .map(str::to_string)
        .or_else(|| result.roots.first().cloned());
    job.pack_step(PackStep::Classify);
    result.classify(&files, proposed.as_deref())?;
    if result.roots.len() > 1 {
        result.paths = Arc::new(files);
    }
    Ok(result)
}
impl Bundle {
    /// Only an embedded, unconditional override is independent of downloads
    /// and saved choices. The key is the installed path, after root mapping.
    pub(super) fn embedded_default(&self, key: &str) -> Option<&str> {
        let entry = self.entries.get(key)?;
        match (&entry.payload, self.source.as_ref(), &entry.optional) {
            (Payload::File(name), Source::Zip(files), None) => Some(&files.get(name)?.hash),
            _ => None,
        }
    }

    /// Only remote entries retained by the client-side manifest parser.
    /// Server-only files, overrides and arbitrary cache keys never qualify.
    pub(crate) fn remote_files(&self) -> impl Iterator<Item = (&str, u64)> {
        self.entries
            .values()
            .filter_map(|entry| match &entry.payload {
                Payload::Remote(file) => Some((file.sha512.as_deref()?, file.size?)),
                Payload::File(_) => None,
            })
    }

    fn classify(&mut self, files: &[String], folder: Option<&str>) -> Result<()> {
        let side = self.side;
        let entries = select_root(files, folder)?;
        self.selected_root = folder.map(str::to_string);
        self.layout = roots::features(&entries);
        if let Some(manifest) = entries.get("modrinth.index.json") {
            ensure!(
                !entries.contains_key("mmc-pack.json") && !entries.contains_key("instance.cfg"),
                "Ambiguous pack format"
            );
            self.mrpack(manifest, &entries)?;
        } else if entries.contains_key("mmc-pack.json") || entries.contains_key("instance.cfg") {
            ensure!(
                side == Kind::Client,
                "MultiMC archives can only be used for a client"
            );
            self.multimc(&entries)?;
        } else {
            ensure!(
                side == Kind::Server,
                "Expected a Modrinth or MultiMC client pack"
            );
            ensure!(!self.require_index, "Modrinth index missing");
            self.server(&entries)?;
        }
        validate_entries(&self.entries)?;
        Ok(())
    }
}

fn select_root<'a>(files: &'a [String], folder: Option<&str>) -> Result<BTreeMap<String, &'a str>> {
    let first = files.first().context("Empty pack archive")?;
    let prefix = if let Some(folder) = folder {
        format!("{}/", storage::relative(folder)?)
    } else if let Some((parent, _)) = first.split_once('/')
        && !matches!(
            parent.to_lowercase().as_str(),
            "mods"
                | "config"
                | "kubejs"
                | "world"
                | "defaultconfigs"
                | "libraries"
                | "plugins"
                | "scripts"
                | "overrides"
                | "client-overrides"
                | "server-overrides"
                | ".minecraft"
                | "resourcepacks"
                | "shaderpacks"
        )
        && files
            .iter()
            .all(|s| s.split_once('/').is_some_and(|(d, _)| d == parent))
    {
        format!("{parent}/")
    } else {
        String::new()
    };
    let mut result = BTreeMap::new();
    for name in files {
        if let Some(relative) = name.strip_prefix(&prefix) {
            ensure!(
                result
                    .insert(relative.to_lowercase(), name.as_str())
                    .is_none(),
                "Duplicate archive entry"
            );
        }
    }
    ensure!(!result.is_empty(), "No entries in selected archive folder");
    Ok(result)
}

fn validate_entries(entries: &BTreeMap<String, Entry>) -> Result<()> {
    ensure!(entries.len() <= 100_000, "Too many pack files");
    for key in entries.keys() {
        for (i, _) in key.match_indices('/') {
            ensure!(
                !entries.contains_key(&key[..i]),
                "Pack path collision: {key}"
            );
        }
    }
    Ok(())
}
fn local_path<'a>(key: &str, original: &'a str) -> &'a str {
    let levels = key.matches('/').count();
    original
        .rmatch_indices('/')
        .nth(levels)
        .map_or(original, |(i, _)| &original[i + 1..])
}
fn parse_runtime(dependencies: BTreeMap<String, String>) -> Result<Runtime> {
    let mc = dependencies
        .get("minecraft")
        .context("Missing Minecraft version")?;
    ensure!(
        dependencies.len() <= 2,
        "The pack declares conflicting loaders"
    );
    let Some((name, v)) = dependencies.iter().find(|(k, _)| *k != "minecraft") else {
        return Runtime::new(mc, "vanilla", mc);
    };
    let loader = match name.as_str() {
        "fabric-loader" => "fabric",
        "quilt-loader" => "quilt",
        "forge" => "forge",
        "neoforge" => "neoforge",
        _ => bail!("Unknown loader"),
    };
    Runtime::new(mc, loader, v)
}

impl Bundle {
    fn mrpack(&mut self, path: &str, entries: &BTreeMap<String, &str>) -> Result<()> {
        let data = self.source.bytes(path, 2 << 20)?;
        let index: Index = serde_json::from_slice(&data).context("Invalid Modrinth pack index")?;
        ensure!(
            index.format_version == 1 && index.game == "minecraft" && index.files.len() <= 100_000,
            "Unsupported Modrinth pack format"
        );
        ensure!(
            allowed_text(&index.version_id, 256)
                && allowed_text(&index.name, 256)
                && index.summary.is_none_or(|s| s.chars().count() <= 4096),
            "Invalid pack name or version"
        );
        self.format = Format::Mrpack;
        self.title = index.name;
        self.version = index.version_id;
        self.runtime = Some(parse_runtime(index.dependencies)?);
        let mut paths = HashSet::new();
        let mut total = 0u64;
        self.server_advice.all_shared = self.side == Kind::Server;
        for file in index.files {
            let key = check_path(self.side, &file.path)?;
            ensure!(paths.insert(key.clone()), "Duplicate Modrinth file");
            for (name, hash) in &file.hashes {
                ensure!(
                    allowed_text(name, 32)
                        && !hash.is_empty()
                        && hash.len() <= 256
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                    "Invalid digest"
                );
            }
            let artifact = Artifact {
                urls: file.downloads,
                size: Some(file.file_size),
                sha1: file.hashes.get("sha1").cloned(),
                sha512: file.hashes.get("sha512").cloned(),
                sha256: None,
            };
            artifact.validate()?;
            ensure!(
                artifact.sha1.is_some() && artifact.sha512.is_some() && !artifact.urls.is_empty(),
                "Missing Modrinth checksums or sources"
            );
            for url in &artifact.urls {
                ensure!(
                    matches!(
                        provider_url(url)?.host_str(),
                        Some(
                            "cdn.modrinth.com"
                                | "github.com"
                                | "raw.githubusercontent.com"
                                | "gitlab.com"
                        )
                    ),
                    "Unexpected pack download host"
                );
            }
            total = total
                .checked_add(file.file_size)
                .context("Pack size overflow")?;
            ensure!(total <= 64 << 30, "Pack downloads exceed 64 GiB");
            let shared_required = file.env.as_ref().is_some_and(|env| {
                env.server == Requirement::Required && env.client == Requirement::Required
            });
            if comparison::jar(&key) && !shared_required {
                self.server_advice.all_shared = false;
            }
            let status = file.env.map_or(Requirement::Required, |env| {
                if self.side == Kind::Server {
                    env.server
                } else {
                    env.client
                }
            });
            let optional = if status == Requirement::Unsupported {
                continue;
            } else if status == Requirement::Optional {
                let hash = hex::encode(Sha256::digest(
                    format!("{key}\0{}", artifact.sha512.as_ref().unwrap()).as_bytes(),
                ));
                let id = format!("optional-{}", &hash[..48]);
                self.optional.push(Choice {
                    id: id.clone(),
                    path: file.path.clone(),
                });
                Some(id)
            } else {
                None
            };
            self.entries.insert(
                key,
                Entry {
                    path: file.path,
                    payload: Payload::Remote(artifact),
                    shared_required,
                    optional,
                },
            );
        }
        let layer = if self.side == Kind::Server {
            "server-overrides/"
        } else {
            "client-overrides/"
        };
        for prefix in ["overrides/", layer] {
            for (key, source) in entries {
                if !key.starts_with(prefix) {
                    continue;
                }
                self.add_override(entries, key, source)?;
            }
        }
        self.optional.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(())
    }

    // Modrinth and MultiMC both put the game directory under one prefix.
    fn add_override(
        &mut self,
        entries: &BTreeMap<String, &str>,
        key: &str,
        source: &str,
    ) -> Result<()> {
        let name = local_path(key, source)
            .split_once('/')
            .context("Invalid override")?
            .1;
        // A bundled world template may contain Minecraft's transient lock.
        // Ignore only the standard three-byte marker beside a level.dat in
        // config/<namespace>/saves/<template>. Never touch a live save.
        if let Some(world) = key.strip_suffix("/session.lock")
            && matches!(
                world.split('/').collect::<Vec<_>>().as_slice(),
                [_, "config", _, "saves", _]
            )
            && entries.contains_key(&format!("{world}/level.dat"))
            && self.source.bytes(source, 3)? == "\u{2603}".as_bytes()
        {
            self.skipped.push(name.into());
            return Ok(());
        }
        let dest = check_path(self.side, name)?;
        self.entries.insert(
            dest,
            Entry {
                path: name.into(),
                payload: Payload::File(source.to_string()),
                shared_required: false,
                optional: None,
            },
        );
        Ok(())
    }

    fn multimc(&mut self, entries: &BTreeMap<String, &str>) -> Result<()> {
        ensure!(
            entries.contains_key("instance.cfg"),
            "Missing MultiMC instance marker"
        );
        let path = entries
            .get("mmc-pack.json")
            .context("Missing MultiMC manifest")?;
        let data: Value = serde_json::from_slice(&self.source.bytes(path, 256 << 10)?)?;
        let list = data["components"]
            .as_array()
            .context("Invalid MultiMC components")?;
        ensure!(
            data["formatVersion"] == 1
                && data.as_object().is_some_and(|o| o.len() == 2)
                && list.len() <= 32,
            "Unsupported MultiMC manifest"
        );
        let mut components = BTreeMap::new();
        for spec in list {
            let uid = spec["uid"].as_str().context("Missing component name")?;
            let version = segment(
                spec["version"]
                    .as_str()
                    .context("Missing component version")?,
            )?;
            ensure!(
                spec["disabled"] != true
                    && !matches!(
                        version.to_ascii_lowercase().as_str(),
                        "latest" | "snapshot" | "release"
                    ),
                "MultiMC requires exact component versions"
            );
            ensure!(
                matches!(
                    uid,
                    "net.minecraft"
                        | "net.minecraftforge"
                        | "net.fabricmc.fabric-loader"
                        | "net.fabricmc.intermediary"
                        | "org.lwjgl3"
                ),
                "Custom MultiMC components are unsupported"
            );
            if matches!(uid, "org.lwjgl3" | "net.fabricmc.intermediary") {
                ensure!(spec["dependencyOnly"] == true, "Unsupported custom runtime");
            }
            ensure!(
                components.insert(uid, version).is_none(),
                "Duplicate MultiMC component"
            );
        }
        let version = *components
            .get("net.minecraft")
            .context("Missing Minecraft version")?;
        let forge = components.get("net.minecraftforge");
        let fabric = components.get("net.fabricmc.fabric-loader");
        ensure!(forge.is_none() || fabric.is_none(), "Conflicting loaders");
        if let Some(v) = components.get("net.fabricmc.intermediary") {
            ensure!(
                fabric.is_some() && *v == version,
                "Invalid Fabric dependencies"
            );
        }
        // Only the name is useful to a launcher importing this instance.
        // Never apply JVM arguments, commands or paths from instance.cfg.
        if let Ok(bytes) = self.source.bytes(entries["instance.cfg"], 256 << 10)
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Some(name) = text
                .lines()
                .find_map(|line| line.trim().strip_prefix("name="))
            && allowed_text(name.trim(), 128)
            && !name.contains(['/', '\\'])
        {
            self.title = name.trim().to_owned();
        }
        self.format = Format::MultiMc;
        self.runtime = Some(Runtime::new(
            version,
            if forge.is_some() {
                "forge"
            } else if fabric.is_some() {
                "fabric"
            } else {
                "vanilla"
            },
            forge.or(fabric).copied().unwrap_or(version),
        )?);
        self.lwjgl = components.get("org.lwjgl3").map(|s| s.to_string());
        for (key, source) in entries {
            if key.starts_with(".minecraft/") {
                self.add_override(entries, key, source)?;
            } else if key != "flame/manifest.json" {
                ensure!(
                    !key.split('/').any(|s| matches!(
                        s,
                        "libraries"
                            | "patches"
                            | "jarmods"
                            | "manifest.json"
                            | "modrinth.index.json"
                            | "pack.toml"
                    )),
                    "Unexpected MultiMC runtime or second pack"
                );
            }
        }
        ensure!(!self.entries.is_empty(), "Empty MultiMC game folder");
        Ok(())
    }
    fn server(&mut self, entries: &BTreeMap<String, &str>) -> Result<()> {
        if entries.contains_key(crate::profile::SERVER_CONFIG)
            && (entries.contains_key("server.properties")
                || entries.keys().any(|name| name.starts_with("world/")))
        {
            bail!("Open Core Launcher backups through the restore workflow");
        }
        let forge = regex::Regex::new(
            r"^forge-([0-9]+(?:\.\d+){1,2})-([0-9][0-9a-z.+_]*)(?:-installer|-universal)?\.jar$",
        )?;
        let neo = regex::Regex::new(
            r"^neoforge-(\d+)\.(\d+)\.([0-9][0-9a-z.+_-]*?)(?:-installer|-universal)?\.jar$",
        )?;
        let mut runtime = None;
        let mut record = |rt: Runtime| -> Result<()> {
            ensure!(
                runtime.as_ref().is_none_or(|r| r == &rt),
                "Conflicting runtimes in server pack"
            );
            runtime = Some(rt);
            Ok(())
        };
        if let Some(config) = entries.get("forge-auto-install.txt") {
            let props =
                crate::properties::Properties::parse(&self.source.bytes(config, 16 << 10)?)?;
            let loader = props
                .get("loaderType")
                .context("Missing loader type")?
                .to_lowercase();
            ensure!(
                matches!(loader.as_str(), "forge" | "neoforge") && props.entries().len() == 3,
                "Unsupported installer configuration"
            );
            record(Runtime::new(
                props
                    .get("minecraftVersion")
                    .context("Missing game version")?,
                &loader,
                props
                    .get("loaderVersion")
                    .context("Missing loader version")?,
            )?)?;
        }
        for (key, original) in entries {
            if let Some(parts) = forge.captures(key) {
                record(Runtime::new(&parts[1], "forge", &parts[2])?)?;
            }
            if let Some(parts) = neo.captures(key) {
                let mc = if &parts[2] == "0" {
                    format!("1.{}", &parts[1])
                } else {
                    format!("1.{}.{}", &parts[1], &parts[2])
                };
                record(Runtime::new(
                    &mc,
                    "neoforge",
                    &format!("{}.{}.{}", &parts[1], &parts[2], &parts[3]),
                )?)?;
            }
            if key == "manifest.json"
                || key == "pack.toml"
                || key.ends_with("/modrinth.index.json")
                || key.ends_with("/mmc-pack.json")
            {
                bail!("Choose a single supported server pack root");
            }
            let path = local_path(key, original);
            if reserved(key)
                || matches!(
                    key.as_str(),
                    "forge-auto-install.txt" | "run.txt" | "install_profile.json"
                )
                || key.starts_with("versions/")
                || key.starts_with("runtime/")
            {
                self.skipped.push(path.into());
                continue;
            }
            let name = check_path(Kind::Server, path)?;
            self.entries.insert(
                name,
                Entry {
                    path: path.into(),
                    payload: Payload::File(original.to_string()),
                    shared_required: false,
                    optional: None,
                },
            );
        }
        if runtime.is_none()
            && let Some(jar) = entries.get("server.jar")
            && let Ok(Some(data)) = self.source.version(jar)
            && let Ok(data) = serde_json::from_slice::<Value>(&data)
            && let Some(mc) = data["id"].as_str()
        {
            let find = |prefix: &str| {
                entries
                    .keys()
                    .find_map(|key| key.strip_prefix(prefix)?.split_once('/').map(|(v, _)| v))
            };
            if let Some(v) = find("libraries/net/fabricmc/fabric-loader/") {
                runtime = Some(Runtime::new(mc, "fabric", v)?);
            } else if let Some(v) = find("libraries/org/quiltmc/quilt-loader/") {
                runtime = Some(Runtime::new(mc, "quilt", v)?);
            } else if !entries.contains_key("fabric-server-launch.jar")
                && !entries.contains_key("quilt-server-launch.jar")
            {
                runtime = Some(Runtime::new(mc, "vanilla", mc)?);
            }
        }
        ensure!(
            runtime.is_some()
                || entries.contains_key("server.jar")
                || self.entries.keys().any(|k| matches!(
                    k.split('/').next(),
                    Some("mods" | "config" | "server.properties" | "plugins" | "world" | "kubejs")
                )),
            "No recognizable server content. Choose its folder in the archive."
        );
        self.runtime = runtime;
        Ok(())
    }
    // A previous installation can contain choices this version no longer
    // offers. Never turn a repair into a different file set by dropping them.
    pub(super) fn check_saved_choices(&self, choices: &[String]) -> Result<()> {
        if !choices.is_empty() {
            self.selection(choices).context(
                "Core can’t repeat the saved file choices. Your files are unchanged. Choose another release or manage the files separately.",
            )?;
        }
        Ok(())
    }
    /// The review count and the installer must use the same files.
    pub fn totals(&self, choices: &[String]) -> Result<FileTotals> {
        let selection = self.selection(choices)?;
        let mut totals = FileTotals {
            files: 0,
            mods: 0,
            download_bytes: Some(0),
        };
        for (key, entry) in &self.entries {
            if !selection.includes(entry) {
                continue;
            }
            totals.files += 1;
            totals.mods += usize::from(comparison::jar(key));
            if let Payload::Remote(artifact) = &entry.payload {
                totals.download_bytes = totals
                    .download_bytes
                    .and_then(|sum| sum.checked_add(artifact.size?));
            }
        }
        Ok(totals)
    }
    /// In a personal profile, the player owns the multiplayer list. Strip
    /// seeds from both the review and the installation, including downloads.
    pub(super) fn personal_files(&mut self) -> Result<()> {
        ensure!(
            self.side == Kind::Client && self.runtime.is_some(),
            "Choose a client modpack."
        );
        for key in ["servers.dat", "servers.dat_old", "servers.dat.old"] {
            if let Some(entry) = self.entries.remove(key) {
                self.skipped.push(entry.path);
            }
        }
        self.optional.retain(|c| {
            self.entries
                .get(&c.path.to_lowercase())
                .is_some_and(|e| e.optional.as_ref() == Some(&c.id))
        });
        ensure!(
            !self.entries.is_empty(),
            "This pack has no files for a player."
        );
        Ok(())
    }

    pub(super) fn installed_size(&self, choices: &[String], job: &Job) -> Result<u64> {
        let selection = self.selection(choices)?;
        let mut bytes = 0u64;
        for entry in self.entries.values() {
            job.check()?;
            if selection.includes(entry) {
                let size = match &entry.payload {
                    Payload::File(path) => self.source.size(path)?,
                    Payload::Remote(file) => file.size.context("Missing pack file size")?,
                };
                bytes = bytes.checked_add(size).context("Pack size overflow")?;
            }
        }
        Ok(bytes)
    }

    pub fn download_bytes(&self, choices: &[String]) -> Option<u64> {
        self.totals(choices).ok()?.download_bytes
    }
    pub fn files(&self) -> Vec<String> {
        self.entries.values().map(|e| e.path.clone()).collect()
    }
    pub fn materialize(
        &self,
        web: &Web,
        target: &Root,
        choices: &[String],
        job: &Job,
    ) -> Result<()> {
        let inputs = self.stage(target, choices, job)?;
        // Entry validation guarantees disjoint, case-insensitive paths. Prepare
        // parent directories once, then extract independently of remote files.
        let mut created = HashSet::new();
        let members = inputs.members.iter().collect::<Vec<_>>();
        for (name, _) in &members {
            job.check()?;
            if let Some((parent, _)) = name.rsplit_once('/')
                && created.insert(parent)
            {
                target.dir(parent)?;
            }
        }
        job.prepare_files(
            "Extracting files",
            members.len(),
            |task, i| {
                let (name, member) = members[i];
                // This entire directory is private staging. Publish it once
                // after every member checks out, avoiding a second rename
                // for each of the thousands of small files in some packs.
                let mut out = fs::File::create_new(target.child(name)?)?;
                member.copy(&mut out, task)?;
                out.sync_all()?;
                Ok(())
            },
            |task| {
                inputs.fetch(web, target, task)?;
                task.pack_step(crate::job::PackStep::Assemble);
                Ok(())
            },
        )
    }

    /// Collect exactly the selected payloads. ZIP members already have a
    /// verified snapshot. The caller controls when to fetch the remote files.
    pub(super) fn stage(
        &self,
        target: &Root,
        choices: &[String],
        job: &Job,
    ) -> Result<StagedInputs> {
        ensure!(
            !self.needs_root(),
            "Choose one inspected server folder first"
        );
        ensure!(
            fs::read_dir(target.path())?.next().is_none(),
            "Select an empty staging folder"
        );
        let selected = self.selection(choices)?;
        job.pack_step(crate::job::PackStep::Assemble);
        let mut downloads = vec![];
        let mut members = BTreeMap::new();
        for (i, entry) in self.entries.values().enumerate() {
            job.check()?;
            if !selected.includes(entry) {
                continue;
            }
            match &entry.payload {
                Payload::File(path) => {
                    let root = match self.source.as_ref() {
                        Source::Zip(files) => {
                            let member = files.get(path).context("Missing archive member")?;
                            members.insert(entry.path.clone(), member.clone());
                            continue;
                        }
                        Source::Loose { root, .. } => root,
                    };
                    job.report(
                        format!("Preparing {}", entry.path),
                        i as u64,
                        self.entries.len() as u64,
                    );
                    if let Some((parent, _)) = entry.path.rsplit_once('/') {
                        target.dir(parent)?;
                    }
                    let src = root.child(path)?;
                    let limit = src.metadata()?.len();
                    storage::atomic(&target.child(&entry.path)?, |out| {
                        ensure!(
                            archive::copy_bounded(fs::File::open(&src)?, out, limit, job)? == limit,
                            "File changed during extraction"
                        );
                        Ok(())
                    })?;
                }
                Payload::Remote(file) => downloads.push((entry.path.clone(), file.clone())),
            }
        }
        Ok(StagedInputs {
            members,
            downloads,
            delivery: self.delivery.clone(),
        })
    }
}

pub(super) struct StagedInputs {
    delivery: Option<Arc<crate::management::PackDelivery>>,
    pub members: BTreeMap<String, archive::Member>,
    pub downloads: Vec<(String, Artifact)>,
}

impl StagedInputs {
    pub fn fetch(&self, web: &Web, target: &Root, job: &Job) -> Result<()> {
        if self.downloads.is_empty() {
            return job.check();
        }
        job.pack_step(crate::job::PackStep::Downloads);
        job.report("Downloading pack files", 0, self.downloads.len() as u64);
        web.download_from(target, &self.downloads, job, self.delivery.as_deref())
    }

    // An absent file can be reviewed from its path and pinned manifest.
    // If any destination exists, fetch first to compare the actual contents.
    pub fn all_new(&self, root: &Root, job: &Job) -> Result<bool> {
        for (path, artifact) in &self.downloads {
            job.check()?;
            if artifact.sha512.is_none()
                || artifact.size.is_none()
                || root.child(path)?.try_exists()?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
