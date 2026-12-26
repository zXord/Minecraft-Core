use crate::{
    archive, backup,
    net::{Artifact, segment},
    properties::Properties,
    runtime::{java_for, maven, server_args},
    storage::{atomic, bytes, read_json, write_bytes, write_json},
    transaction::Batch,
};
use crate::{job::Job, net::Web, profile::Server, runtime::Runtime, storage::Root};
use anyhow::{Context, ensure};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use std::path::PathBuf;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    process::Command,
};
use tempfile::{Builder, TempDir};
use zip::{ZipWriter, write::SimpleFileOptions};

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const RECORD: &str = ".minecraft-core-state/runtime.json";
pub const MANAGED: &str = ".minecraft-core-state/modpack.json";

mod fabric;
mod java;
pub(crate) mod loader;
pub(crate) use java::finish_java;
pub use java::{available_java, ensure_java, java_path};

fn version_list(web: &Web) -> Result<Vec<Value>> {
    web.json(MANIFEST)?["versions"]
        .as_array()
        .cloned()
        .context("Invalid Minecraft version manifest")
}
pub fn versions(web: &Web, snapshots: bool) -> Result<Vec<String>> {
    Ok(version_list(web)?
        .iter()
        .filter(|v| v["type"] == "release" || (snapshots && v["type"] == "snapshot"))
        .filter_map(|v| v["id"].as_str().map(String::from))
        .collect())
}

pub fn version_data(web: &Web, mc: &str) -> Result<Value> {
    segment(mc)?;
    let row = version_list(web)?
        .into_iter()
        .find(|v| v["id"] == mc)
        .context("Minecraft version not available")?;
    let metadata = Artifact::mojang(&row)?;
    ensure!(metadata.sha1.is_some(), "Missing version checksum");
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("version.json");
    web.fetch(&metadata, &path, &Job::default())?;
    let value: Value = read_json(&path)?;
    ensure!(value["id"] == mc, "Wrong Minecraft release");
    Ok(value)
}
pub fn major_version(manifest: &Value, mc: &str) -> u8 {
    manifest["javaVersion"]["majorVersion"]
        .as_u64()
        .filter(|n| (8..=99).contains(n))
        .map(|n| n as u8)
        .unwrap_or_else(|| java_for(mc))
}

pub fn parse_forge_versions(xml: &str, loader: &str, mc: &str) -> Result<Vec<String>> {
    segment(mc)?;
    let prefix = match loader {
        "forge" => format!("{mc}-"),
        "neoforge" => {
            let parts = mc
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .context("Invalid release for NeoForge")?;
            ensure!(
                (2..=3).contains(&parts.len()),
                "Invalid release for NeoForge"
            );
            let patch = parts.get(2).copied().unwrap_or(0);
            match parts[0] {
                1 => format!("{}.{patch}.", parts[1]),
                26.. => format!("{}.{}.{patch}.", parts[0], parts[1]),
                _ => bail!("Invalid release for NeoForge"),
            }
        }
        _ => bail!("Invalid loader"),
    };
    let re = regex::Regex::new(r"<version>\s*([a-zA-Z0-9+_.-]+)\s*</version>")?;
    let mut results = vec![];
    for row in re.captures_iter(xml) {
        let version = &row[1];
        if let Some(suffix) = version.strip_prefix(&prefix)
            && !suffix.is_empty()
        {
            let selected = if loader == "forge" { suffix } else { version };
            results.push(segment(selected)?.to_string());
        }
    }
    let numbers = |s: &str| {
        s.split(['.', '-'])
            .map(|n| n.parse::<u32>().unwrap_or_default())
            .collect::<Vec<_>>()
    };
    results.sort_by_cached_key(|s| std::cmp::Reverse((numbers(s), s.clone())));
    results.dedup();
    Ok(results)
}

fn loader_builds(data: &Value) -> Result<(Vec<String>, Option<String>)> {
    let builds = data.as_array().context("Invalid loader metadata")?;
    // Quilt can return a shuffled list without any stability information.
    // Only infer a recommendation when the entire catalog has no flags.
    let unmarked = builds.iter().all(|v| v["loader"].get("stable").is_none());
    let mut rows = builds
        .iter()
        .filter_map(|v| {
            let loader = &v["loader"];
            let name = segment(loader["version"].as_str()?).ok()?;
            let version = if unmarked {
                semver::Version::parse(name).ok()
            } else {
                None
            };
            let stable = if unmarked {
                version
                    .as_ref()
                    .is_some_and(|v| v.pre.is_empty() && v.build.is_empty())
            } else {
                loader["stable"] == true
            };
            Some((!stable, std::cmp::Reverse(version), name))
        })
        .collect::<Vec<_>>();
    // All explicitly labeled rows have the same sort key within each
    // stability group, so their provider's ordering is preserved.
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let stable = rows
        .first()
        .filter(|(preview, ..)| !*preview)
        .map(|(_, _, name)| (*name).to_owned());
    let mut seen = std::collections::HashSet::new();
    let options = rows
        .into_iter()
        .map(|(_, _, name)| name)
        .filter(|name| seen.insert(*name))
        .map(str::to_owned)
        .collect();
    Ok((options, stable))
}

#[test]
fn loader_picker_prefers_stable_and_keeps_other_builds_selectable() -> Result<()> {
    let rows = json!([
        {"loader":{"version":"2.0-beta", "stable":false}},
        {"loader":{"version":"1.4", "stable":true}},
        {"loader":{"version":"../invalid", "stable":true}},
        {"loader":{"version":"1.3", "stable":true}},
        {"loader":{"version":"1.0"}}
    ]);
    let (options, recommended) = loader_builds(&rows)?;
    assert_eq!(options, ["1.4", "1.3", "2.0-beta", "1.0"]);
    assert_eq!(recommended.as_deref(), Some("1.4"));
    assert!(
        loader_builds(&json!([{"loader":{"version":"3.0","stable":false}}]))?
            .1
            .is_none()
    );
    Ok(())
}

#[test]
fn unordered_loader_builds_with_no_stability_flags_prefer_the_newest_plain_release() -> Result<()> {
    let rows = json!([
        {"loader":{"version":"0.20.0-beta.9"}},
        {"loader":{"version":"0.9.9"}},
        {"loader":{"version":"0.31.0-beta.9"}},
        {"loader":{"version":"0.30.2"}},
        {"loader":{"version":"0.24.0"}},
        {"loader":{"version":"0.30.2"}},
        {"loader":{"version":"../invalid"}}
    ]);
    let (options, recommended) = loader_builds(&rows)?;
    assert_eq!(recommended.as_deref(), Some("0.30.2"));
    assert_eq!(
        options,
        [
            "0.30.2",
            "0.24.0",
            "0.9.9",
            "0.31.0-beta.9",
            "0.20.0-beta.9"
        ]
    );
    let (_, recommended) = loader_builds(&json!([
        {"loader":{"version":"1.0.0-beta.1"}},
        {"loader":{"version":"unrecognized"}}
    ]))?;
    assert_eq!(recommended, None);
    let (_, recommended) = loader_builds(&json!([
        {"loader":{"version":"1.0.0", "stable":false}},
        {"loader":{"version":"2.0.0"}}
    ]))?;
    assert_eq!(recommended, None);
    Ok(())
}

pub fn loaders(web: &Web, loader: &str, mc: &str) -> Result<Vec<String>> {
    Ok(loader_catalog(web, loader, mc)?.0)
}

pub(crate) fn loader_catalog(
    web: &Web,
    loader: &str,
    mc: &str,
) -> Result<(Vec<String>, Option<String>)> {
    segment(mc)?;
    let releases = match loader {
        "vanilla" => return Ok((vec![mc.into()], None)),
        "fabric" | "quilt" => {
            let meta = if loader == "fabric" {
                "https://meta.fabricmc.net/v2"
            } else {
                "https://meta.quiltmc.org/v3"
            };
            let data = web.json(&format!("{meta}/versions/loader/{mc}"))?;
            return loader_builds(&data);
        }
        "forge" => parse_forge_versions(
            &web.text(
                "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
            )?,
            loader,
            mc,
        ),
        "neoforge" => parse_forge_versions(
            &web.text(
                "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml",
            )?,
            loader,
            mc,
        ),
        _ => bail!("Unknown loader"),
    }?;
    let stable = releases
        .iter()
        .find(|v| v.split('.').all(|n| n.parse::<u32>().is_ok()))
        .cloned();
    Ok((releases, stable))
}

mod metadata;
pub use metadata::{server_java, server_version};

/// Infer an unmanaged installation without writing to it or invoking a
/// script. A saved Core Launcher configuration takes precedence.
pub(crate) fn discover(root: &Root, server: &mut Server) -> Result<()> {
    let props = Properties::load(root)?;
    if let Some(port) = props
        .get("server-port")
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|v| *v != 0)
    {
        server.port = port;
        if port == server.management_port {
            server.management_port += 1;
        }
    }
    if props
        .get("server-ip")
        .is_some_and(|v| matches!(v.trim(), "127.0.0.1" | "localhost" | "::1"))
    {
        server.network_access = "loopback".into();
    }
    if root.child(RECORD)?.is_file() {
        let record: Value = read_json(&root.child(RECORD)?)?;
        let runtime: Runtime = serde_json::from_value(record["runtime"].clone())?;
        runtime.validate()?;
        runtime.server_config(server);
        return Ok(());
    }
    if let Ok(Some(version)) = metadata::jar_version(root)
        && segment(&version).is_ok()
    {
        server.version = Some(version);
    }
    if root.child("fabric-server-launch.jar")?.is_file() {
        server.loader = Some("fabric".into());
        return Ok(());
    }
    if root.child("quilt-server-launch.jar")?.is_file() {
        server.loader = Some("quilt".into());
        return Ok(());
    }
    let mut candidates = vec![];
    for (family, dir) in [
        ("forge", "libraries/net/minecraftforge/forge"),
        ("neoforge", "libraries/net/neoforged/neoforge"),
    ] {
        let directory = root.child(dir)?;
        if !directory.is_dir() {
            continue;
        }
        for entry in fs::read_dir(directory)? {
            let Ok(name) = entry?.file_name().into_string() else {
                continue;
            };
            if segment(&name).is_err()
                || !root.child(&format!("{dir}/{name}/win_args.txt"))?.is_file()
            {
                continue;
            }
            let (mc, version) = if family == "forge" {
                let Some((mc, build)) = name.split_once('-') else {
                    continue;
                };
                (mc.to_owned(), build.to_owned())
            } else {
                let numbers = name
                    .split(['.', '-'])
                    .take(3)
                    .map(str::parse::<u32>)
                    .collect::<Result<Vec<_>, _>>();
                let Ok(parts) = numbers else { continue };
                if parts.len() < 3 {
                    continue;
                }
                let (major, minor, patch) = if parts[0] >= 26 {
                    (parts[0], parts[1], parts[2])
                } else {
                    (1, parts[0], parts[1])
                };
                let mc = if patch == 0 {
                    format!("{major}.{minor}")
                } else {
                    format!("{major}.{minor}.{patch}")
                };
                (mc, name)
            };
            if server.version.as_ref().is_some_and(|v| v != &mc) {
                continue;
            }
            candidates.push(Runtime::new(&mc, family, &version)?);
        }
    }
    ensure!(
        candidates.len() < 2,
        "Found several loader installations. Select the intended runtime in server settings."
    );
    if let Some(rt) = candidates.pop() {
        rt.server_config(server);
    }
    Ok(())
}

fn record_for(root: &Root, name: &str, job: &Job) -> Result<Value> {
    let mut src = File::open(root.child(name)?)?;
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut buf = vec![0; 128 * 1024];
    let mut size = 0u64;
    loop {
        job.check()?;
        let read = src.read(&mut buf)?;
        if read == 0 {
            break;
        }
        sha256.update(&buf[..read]);
        sha512.update(&buf[..read]);
        size += read as u64;
    }
    Ok(
        json!({"relativePath":name,"size":size,"sha256":hex::encode(sha256.finalize()),"sha512":hex::encode(sha512.finalize())}),
    )
}

pub fn verify_runtime(root: &Root, job: &Job) -> Result<Option<Runtime>> {
    let file = root.child(RECORD)?;
    if !file.try_exists()? {
        return Ok(None);
    }
    let record: Value = read_json(&file)?;
    ensure!(
        record["formatVersion"] == 1,
        "Unknown server runtime format"
    );
    let rt: Runtime = serde_json::from_value(record["runtime"].clone())?;
    rt.validate()?;
    ensure!(
        record["loader"]["family"] == rt.loader_family,
        "Loader mismatch"
    );
    let items = record["artifacts"]
        .as_array()
        .context("Missing runtime files")?;
    ensure!(
        (1..=10_000).contains(&items.len()),
        "Invalid number of runtime files"
    );
    let mut names = std::collections::HashSet::new();
    for (i, item) in items.iter().enumerate() {
        let path = item["relativePath"]
            .as_str()
            .context("Invalid artifact path")?;
        ensure!(
            names.insert(path.to_lowercase()),
            "Duplicate runtime record"
        );
        job.report(format!("Verifying {path}"), i as u64, items.len() as u64);
        if path == "user_jvm_args.txt" {
            ensure!(root.child(path)?.is_file(), "Missing JVM arguments");
            continue;
        }
        ensure!(
            &record_for(root, path, job)? == item,
            "Runtime file changed: {path}"
        );
    }
    let mut config = Server::default();
    rt.server_config(&mut config);
    let launch = server_args(root, &config)?;
    let target = launch
        .iter()
        .rev()
        .nth(1)
        .context("Incomplete launch arguments")?
        .trim_start_matches('@');
    ensure!(
        names.contains(&target.to_lowercase()),
        "Untracked launch target"
    );
    Ok(Some(rt))
}

/// Called by the desktop only after the user has checked the agreement
/// for this instance. Startup, reopening folders and the panel never do so.
#[cfg(feature = "desktop")]
pub(crate) fn accept_eula(root: &Root, stamp: Option<&str>, job: &Job) -> Result<()> {
    let mut batch = Batch::start(root)?;
    let file = root.child("eula.txt")?;
    ensure!(
        crate::storage::fingerprint(&file)?.as_deref() == stamp,
        "The EULA file changed. Reload and review it again."
    );
    let mut doc = if file.try_exists()? {
        Properties::parse(&bytes(&file, 1 << 20)?)?
    } else {
        Properties::default()
    };
    doc.set("eula", "true")?;
    batch.put("eula.txt", &doc.bytes())?;
    batch.commit(job)
}

pub fn eula_accepted(root: &Root) -> Result<bool> {
    let path = root.child("eula.txt")?;
    Ok(path.try_exists()?
        && Properties::parse(&bytes(&path, 1 << 20)?)?.get("eula") == Some("true"))
}
pub struct Prepared {
    _tmp: TempDir,
    pub root: Root,
    pub runtime: Runtime,
    pub files: Vec<String>,
}

impl Prepared {
    pub fn stage(&self, batch: &mut Batch, live: &Root, job: &Job) -> Result<()> {
        for file in &self.files {
            job.check()?;
            if file == "user_jvm_args.txt" && live.child(file)?.try_exists()? {
                continue;
            }
            batch.copy(file, &self.root.child(file)?)?;
        }
        Ok(())
    }
}

/// Build an entire runtime off to the side. Nothing supplied by a pack is
/// used to choose the Java executable, installer binary, or arguments.
pub fn prepare(root: &Root, web: &Web, runtime: &Runtime, job: &Job) -> Result<Prepared> {
    runtime.validate()?;
    let mut runtime = runtime.clone();
    let mc = &runtime.minecraft_version;
    job.report(format!("Resolving Minecraft {mc}"), 0, 1);
    let (manifest, fabric_libraries) = if fabric::direct(root, &runtime)? {
        let (manifest, files) = fabric::resolve(web, &runtime, job)?;
        (manifest, Some(files))
    } else {
        (version_data(web, mc)?, None)
    };
    runtime.java_major = major_version(&manifest, mc);
    let base = Artifact::mojang(&manifest["downloads"]["server"])?;
    ensure!(base.sha1.is_some(), "Missing server checksum");
    let tmp = Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(root.path())?;
    let stage = Root::create(&tmp.path().join("server"))?;
    job.report(format!("Downloading Minecraft server {mc}"), 0, 1);
    let version = &runtime.loader_version;
    let family = runtime.loader_family.as_str();
    let vanilla = format!("libraries/net/minecraft/server/{mc}/server-{mc}.jar");
    if matches!(family, "quilt" | "neoforge") {
        stage.dir(&format!("libraries/net/minecraft/server/{mc}"))?;
        web.fetch(&base, &stage.child(&vanilla)?, job)?;
    } else if fabric_libraries.is_none() {
        web.fetch(&base, &stage.child("server.jar")?, job)?;
    }
    let loader = match (family, fabric_libraries) {
        ("vanilla", _) => json!({"family":"vanilla","serverJar":"server.jar"}),
        ("fabric", Some(files)) => fabric::prepare(web, &stage, base, files, job)?,
        ("fabric", None) => {
            let installers = web.json("https://meta.fabricmc.net/v2/versions/installer")?;
            let installer = installers
                .as_array()
                .and_then(|v| v.iter().find(|row| row["stable"] == true))
                .and_then(|v| v["version"].as_str())
                .context("No Fabric installer")?;
            segment(installer)?;
            let jar = Artifact::new(format!(
                "https://meta.fabricmc.net/v2/versions/loader/{mc}/{version}/{installer}/server/jar"
            ));
            let path = stage.child("fabric-server-launch.jar")?;
            web.fetch(&jar, &path, job)?;
            ensure!(
                archive::member(&path, "META-INF/MANIFEST.MF", 1 << 20)?.is_some(),
                "Missing Fabric launcher"
            );
            json!({"family":"fabric","launcherJar":"fabric-server-launch.jar"})
        }
        ("quilt", _) => quilt_server(web, &stage, &runtime, &vanilla, job)?,
        ("forge" | "neoforge", _) => {
            let java = ensure_java(root, runtime.java_major, web, job)?;
            let installer = Root::open(tmp.path())?.child("installer.jar")?;
            download_installer(web, &runtime, &installer, job)?;
            loader::prepare(&installer, &stage, &runtime, Some(&base), web, job)?;
            job.report(format!("Installing {family} {version}"), 0, 1);
            run_java_tool(
                &java,
                stage.path(),
                &[
                    "-jar".into(),
                    installer.to_string_lossy().into(),
                    "--installServer".into(),
                ],
                job,
            )?;
            let args_file = if family == "neoforge" {
                format!("libraries/net/neoforged/neoforge/{version}/win_args.txt")
            } else {
                format!("libraries/net/minecraftforge/forge/{mc}-{version}/win_args.txt")
            };
            if family == "neoforge" {
                let universal = format!(
                    "libraries/net/neoforged/neoforge/{version}/neoforge-{version}-universal.jar"
                );
                ensure!(
                    stage.child(&universal)?.is_file() && stage.child(&args_file)?.is_file(),
                    "Incomplete NeoForge installation"
                );
                manifest_jar(
                    &stage.child("server.jar")?,
                    "MinecraftCore.UpdateRequired.This_NeoForge_server_needs_a_newer_Minecraft_Core",
                    &[],
                    None,
                )?;
                json!({"family":family,"argsFile":args_file,"universalJar":universal})
            } else if stage.child(&args_file)?.is_file() {
                json!({"family":family,"argsFile":args_file})
            } else {
                let mut config = Server::default();
                runtime.server_config(&mut config);
                let args = server_args(&stage, &config)?;
                let launch = &args[args.len() - 2];
                let libs = archive::files(
                    &stage,
                    |n| n == "libraries" || n.starts_with("libraries/"),
                    job,
                )?
                .into_iter()
                .map(|p| p.0)
                .collect::<Vec<_>>();
                json!({"family":"forge","launchJar":launch,"serverJar":format!("minecraft_server.{mc}.jar"),"libraries":libs})
            }
        }
        _ => bail!("Unsupported loader"),
    };
    let mut files = vec![];
    let mut artifacts = vec![];
    for (name, _) in archive::files(&stage, |n| !n.eq_ignore_ascii_case("logs"), job)? {
        if name.starts_with("libraries/")
            || name.ends_with(".jar")
            || name.ends_with("-launcher.properties")
            || name == "user_jvm_args.txt"
        {
            if name != "user_jvm_args.txt" {
                artifacts.push(record_for(&stage, &name, job)?);
            }
            files.push(name);
        }
    }
    ensure!(artifacts.len() <= 10_000, "Too many runtime files");
    stage.dir(".minecraft-core-state")?;
    write_json(
        &stage.child(RECORD)?,
        &json!({"formatVersion":1,"runtime":runtime,"loader":loader,"artifacts":artifacts}),
    )?;
    files.push(RECORD.into());
    let mut config = Server::default();
    runtime.server_config(&mut config);
    server_args(&stage, &config)?;
    Ok(Prepared {
        _tmp: tmp,
        root: stage,
        runtime,
        files,
    })
}

pub fn download_installer(web: &Web, rt: &Runtime, path: &Path, job: &Job) -> Result<()> {
    rt.validate()?;
    let (mc, v) = (&rt.minecraft_version, &rt.loader_version);
    let base = match rt.loader_family.as_str() {
        "forge" => {
            let version = if v.starts_with(&format!("{mc}-")) {
                v.clone()
            } else {
                format!("{mc}-{v}")
            };
            format!(
                "https://maven.minecraftforge.net/net/minecraftforge/forge/{version}/forge-{version}-installer.jar"
            )
        }
        "neoforge" => format!(
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/{v}/neoforge-{v}-installer.jar"
        ),
        _ => bail!("Expected a Forge or NeoForge installer"),
    };
    let expected = web.text(&format!("{base}.sha1"))?;
    let sha1 = expected
        .split_whitespace()
        .next()
        .context("Missing installer checksum")?;
    let mut item = Artifact::new(base);
    item.sha1 = Some(sha1.into());
    web.fetch(&item, path, job)?;
    ensure!(
        path.metadata()?.len() <= 128 << 20
            && archive::member(path, "install_profile.json", 16 << 20)?.is_some(),
        "Invalid loader installer"
    );
    Ok(())
}

pub fn run_java_tool(java: &Path, dir: &Path, args: &[String], job: &Job) -> Result<()> {
    // Some loader processors leave compressed patch files in Java's temp
    // directory. Scope those files to this tool and its child processes.
    // The managed process is stopped before the directory is dropped.
    job.check()?;
    let scratch = Builder::new().prefix("core-loader-").tempdir()?;
    let mut temp = std::ffi::OsString::from("-Djava.io.tmpdir=");
    temp.push(scratch.path());
    crate::process::run_installer(
        Command::new(java)
            .current_dir(dir)
            .env("TMP", scratch.path())
            .env("TEMP", scratch.path())
            .env("TMPDIR", scratch.path())
            .arg(temp)
            .args(args),
        job,
    )
}

fn manifest_jar(
    dest: &Path,
    main: &str,
    libraries: &[String],
    properties: Option<(&str, &str)>,
) -> Result<()> {
    let mut manifest = format!("Manifest-Version: 1.0\r\nMain-Class: {main}\r\n");
    if !libraries.is_empty() {
        let path = format!("Class-Path: {}", libraries.join(" "));
        ensure!(path.is_ascii(), "Non-ASCII Maven path");
        for (i, chunk) in path.as_bytes().chunks(69).enumerate() {
            if i > 0 {
                manifest.push(' ');
            }
            manifest.push_str(std::str::from_utf8(chunk)?);
            manifest.push_str("\r\n");
        }
    }
    manifest.push_str("\r\n");
    atomic(dest, |out| {
        let mut zip = ZipWriter::new(out);
        zip.start_file("META-INF/MANIFEST.MF", SimpleFileOptions::default())?;
        zip.write_all(manifest.as_bytes())?;
        if let Some((name, contents)) = properties {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(contents.as_bytes())?;
        }
        zip.finish()?;
        Ok(())
    })
}

fn quilt_server(web: &Web, root: &Root, rt: &Runtime, vanilla: &str, job: &Job) -> Result<Value> {
    let mc = &rt.minecraft_version;
    let loader = &rt.loader_version;
    let url = format!("https://meta.quiltmc.org/v3/versions/loader/{mc}/{loader}");
    let metadata = web.json(&url)?;
    let data = web.json(&format!("{url}/server/json"))?;
    let main = "org.quiltmc.loader.impl.launch.server.QuiltServerLauncher";
    ensure!(
        data["inheritsFrom"] == *mc
            && data["launcherMainClass"] == main
            && data["id"] == format!("quilt-loader-{loader}-{mc}"),
        "Unexpected Quilt release"
    );
    let mut files = vec![];
    let mut libraries = vec![];
    for entry in data["libraries"]
        .as_array()
        .context("Missing Quilt libraries")?
    {
        let coordinate = entry["name"]
            .as_str()
            .context("Missing library coordinate")?;
        let repo = entry["url"].as_str().context("Missing Quilt repository")?;
        ensure!(
            matches!(
                repo,
                "https://maven.quiltmc.org/repository/release/" | "https://maven.fabricmc.net/"
            ),
            "Invalid Quilt repository"
        );
        let path = maven(coordinate)?;
        let mut file = Artifact::new(format!("{repo}{path}"));
        if let Some(known) = ["loader", "hashed", "intermediary"]
            .iter()
            .map(|k| &metadata[k])
            .find(|v| v["maven"] == coordinate)
        {
            file.size = known["file_size"].as_u64();
            file.sha512 = known["hashes"]["sha512"].as_str().map(String::from);
            file.sha1 = known["hashes"]["sha1"].as_str().map(String::from);
        }
        let relative = format!("libraries/{path}");
        libraries.push(json!({"coordinate":coordinate,"repository":repo,"relativePath":relative}));
        files.push((relative, file));
    }
    ensure!(
        (1..=4096).contains(&files.len()),
        "Invalid Quilt library count"
    );
    files.sort_by(|a, b| a.0.cmp(&b.0));
    libraries.sort_by_key(|v| v["relativePath"].as_str().unwrap_or_default().to_owned());
    web.download_many(root, &files, job)?;
    let paths: Vec<_> = files.into_iter().map(|v| v.0).collect();
    let launch = root.child("quilt-server-launch.jar")?;
    manifest_jar(&launch, main, &paths, None)?;
    fs::copy(&launch, root.child("server.jar")?)?;
    write_bytes(
        &root.child("quilt-server-launcher.properties")?,
        format!("serverJar={vanilla}\n").as_bytes(),
    )?;
    Ok(
        json!({"family":"quilt","launcherJar":"quilt-server-launch.jar","properties":"quilt-server-launcher.properties","libraries":libraries}),
    )
}

pub fn install_server(
    root: &Root,
    web: &Web,
    server: &Server,
    runtime: &Runtime,
    accept: bool,
    job: &Job,
) -> Result<Server> {
    apply_server(root, web, server, runtime, accept, None, job)
}

pub fn change_server_version(
    root: &Root,
    web: &Web,
    server: &Server,
    runtime: &Runtime,
    review: Option<&crate::mods::transition::Transition>,
    job: &Job,
) -> Result<Server> {
    change_version(root, web, server, runtime, review, true, job)
}

/// The Settings dialog can explicitly opt out of a full restore point. The
/// reviewed transition and the transactional runtime installation still apply.
pub fn update_reviewed_server(
    root: &Root,
    web: &Web,
    server: &Server,
    runtime: &Runtime,
    review: &crate::mods::transition::Transition,
    create_restore_point: bool,
    job: &Job,
) -> Result<Server> {
    change_version(
        root,
        web,
        server,
        runtime,
        Some(review),
        create_restore_point,
        job,
    )
}

fn change_version(
    root: &Root,
    web: &Web,
    server: &Server,
    runtime: &Runtime,
    review: Option<&crate::mods::transition::Transition>,
    create_restore_point: bool,
    job: &Job,
) -> Result<Server> {
    ensure!(eula_accepted(root)?, "Accept the Minecraft EULA first");
    ensure!(
        !crate::packs::state::active(root, crate::profile::Kind::Server)?,
        "Use Modpack to change a managed server"
    );
    if let Some(plan) = review {
        plan.validate(root, runtime, job)?;
    } else {
        ensure!(
            crate::control::runtime(root, server)? == *runtime,
            "Check compatibility before changing versions"
        );
    }
    backup::assert_world_idle(root)?;
    if create_restore_point {
        backup::create(root, backup::Scope::Full, "before-version-change", job)?;
    }
    job.check()?;
    job.report("Preparing server runtime", 0, 0);
    apply_server(root, web, server, runtime, false, review, job)
}

fn apply_server(
    root: &Root,
    web: &Web,
    server: &Server,
    runtime: &Runtime,
    accept: bool,
    review: Option<&crate::mods::transition::Transition>,
    job: &Job,
) -> Result<Server> {
    let accepted = eula_accepted(root)?;
    ensure!(accept || accepted, "Accept the Minecraft EULA first");
    ensure!(
        !crate::packs::state::active(root, crate::profile::Kind::Server)?,
        "Use Modpack to change a managed server"
    );
    server.validate()?;
    backup::assert_world_idle(root)?;
    let mut batch = Batch::start(root)?;
    let prepared = prepare(root, web, runtime, job)?;
    let java = ensure_java(root, prepared.runtime.java_major, web, job)?;
    if let Some(plan) = review {
        plan.stage(&mut batch, root, runtime, web, job)?;
    }
    let _settings = root.guard(".minecraft-core-settings.lock")?;
    let mut next = server.next(root)?;
    prepared.runtime.server_config(&mut next);
    let mut props = Properties::load(root)?;
    props.network(next.port, next.network_access == "loopback")?;
    if !accepted {
        batch.put("eula.txt", b"eula=true\n")?;
    }
    batch.put("server.properties", &props.bytes())?;
    prepared.stage(&mut batch, root, job)?;
    next.stage(root, &mut batch)?;
    backup::assert_world_idle(root)?;
    if review.is_some() {
        // The Settings update can be cancelled until its reviewed changes
        // are ready to publish. Forced shutdown still uses journal recovery.
        job.begin_commit()?;
    }
    batch.commit(job)?;
    finish_java(root, &java, job);
    Server::load(root)
}
