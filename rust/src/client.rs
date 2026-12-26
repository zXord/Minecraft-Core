use crate::{auth::Login, job::Job, net::Web, runtime::Runtime, storage::Root};
use anyhow::{Result, bail};
use serde_json::Value;

#[derive(Clone)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub name: String,
}

use crate::{
    archive, install,
    net::{Artifact, segment},
    runtime::maven,
    storage::{bytes, read_json, relative, simple_name, write_bytes, write_json},
};
use anyhow::{Context, ensure};
use fastnbt::Value as Tag;
use flate2::read::GzDecoder;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::PathBuf,
};

impl Target {
    pub fn address(&self) -> Result<String> {
        let host = self.host.trim_matches(['[', ']']);
        ensure!(
            self.port > 0 && !host.is_empty() && host.len() < 256,
            "Invalid game endpoint"
        );
        if host.contains(':') {
            Ok(format!(
                "[{}]:{}",
                host.parse::<std::net::Ipv6Addr>()?,
                self.port
            ))
        } else {
            ensure!(
                host.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)),
                "Invalid server host"
            );
            Ok(format!("{host}:{}", self.port))
        }
    }
}

/// Minecraft 1.21 writes uncompressed NBT. Read either form and retain every
/// unrelated tag (including hidden server entries).
pub fn add_server(root: &Root, target: &Target) -> Result<()> {
    let address = target.address()?;
    let path = root.child("servers.dat")?;
    let mut data: HashMap<String, Tag> = if path.try_exists()? {
        let raw = bytes(&path, 16 << 20)?;
        let unpacked = if raw.starts_with(&[31, 139]) {
            let mut buf = vec![];
            GzDecoder::new(&raw[..])
                .take((16 << 20) + 1)
                .read_to_end(&mut buf)?;
            ensure!(buf.len() <= 16 << 20, "Server list too large");
            buf
        } else {
            raw
        };
        fastnbt::from_bytes(&unpacked).context("Cannot read the existing multiplayer list")?
    } else {
        HashMap::new()
    };
    let Tag::List(rows) = data
        .entry("servers".into())
        .or_insert_with(|| Tag::List(vec![]))
    else {
        bail!("Invalid multiplayer list")
    };
    if rows.iter().any(|v|matches!(v,Tag::Compound(map) if matches!(map.get("ip"),Some(Tag::String(addr)) if addr.eq_ignore_ascii_case(&address)))){return Ok(());}
    rows.push(Tag::Compound(HashMap::from([
        ("name".into(), Tag::String(target.name.clone())),
        ("ip".into(), Tag::String(address)),
    ])));
    write_bytes(&path, &fastnbt::to_bytes(&data)?)
}

pub fn allowed(item: &Value, connect: bool) -> bool {
    let Some(rules) = item.get("rules") else {
        return true;
    };
    let Some(rules) = rules.as_array() else {
        return false;
    };
    let mut allow = false;
    for rule in rules {
        let os = &rule["os"];
        if os["name"].as_str().is_some_and(|n| n != "windows") {
            continue;
        }
        if os["arch"]
            .as_str()
            .is_some_and(|n| !matches!(n, "amd64" | "x86_64" | "x64"))
        {
            continue;
        }
        if let Some(re) = os["version"].as_str()
            && !regex::Regex::new(re).is_ok_and(|r| r.is_match("10.0"))
        {
            continue;
        }
        if let Some(features) = rule["features"].as_object()
            && features.iter().any(|(k, v)| {
                let state = k == "is_quick_play_multiplayer" && connect;
                v.as_bool() != Some(state)
            })
        {
            continue;
        }
        allow = rule["action"] == "allow";
    }
    allow
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], |v| v.as_slice())
}
fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key} in Minecraft metadata"))
}
fn key(lib: &Value) -> Result<String> {
    let name = field(lib, "name")?;
    let mut parts = name.split(':');
    let group = parts.next().context("No library group")?;
    let artifact = parts.next().context("No artifact name")?;
    parts.next().context("No library version")?;
    Ok(format!(
        "{group}:{artifact}:{}",
        parts.next().unwrap_or_default()
    ))
}

pub fn merge(parent: &Value, child: &Value) -> Result<Value> {
    let mut result = parent.clone();
    let obj = result.as_object_mut().context("Invalid parent manifest")?;
    for (k, v) in child.as_object().context("Invalid child manifest")? {
        if !matches!(k.as_str(), "libraries" | "arguments") && !v.is_null() {
            obj.insert(k.clone(), v.clone());
        }
    }
    let mut libs = vec![];
    let mut child_modules = HashSet::new();
    for lib in array(&child["libraries"]) {
        libs.push(lib.clone());
        child_modules.insert(key(lib)?);
    }
    for lib in array(&parent["libraries"]) {
        if !child_modules.contains(&key(lib)?) {
            libs.push(lib.clone());
        }
    }
    result["libraries"] = Value::Array(libs);
    for kind in ["game", "jvm"] {
        let mut args = array(&parent["arguments"][kind]).to_vec();
        args.extend_from_slice(array(&child["arguments"][kind]));
        result["arguments"][kind] = Value::Array(args);
    }
    Ok(result)
}

fn read_version(root: &Root, id: &str, visited: &mut HashSet<String>) -> Result<Value> {
    segment(id)?;
    ensure!(
        visited.len() < 8 && visited.insert(id.into()),
        "Circular version inheritance"
    );
    let path = root.child(&format!("versions/{id}/{id}.json"))?;
    let mut data: Value = read_json(&path)?;
    ensure!(data["id"] == id, "Version metadata does not match {id}");
    if let Some(parent) = data["inheritsFrom"].as_str() {
        data = merge(&read_version(root, parent, visited)?, &data)?;
    } else if !data["jar"].is_string() {
        data["jar"] = json!(id);
    }
    Ok(data)
}
pub fn resolved(root: &Root, id: &str) -> Result<Value> {
    read_version(root, id, &mut HashSet::new())
}

struct Library {
    path: String,
    download: Option<Artifact>,
    extract: bool,
}
fn library(lib: &Value, download: &Value, coordinate: &str, extract: bool) -> Result<Library> {
    let path = match download["path"].as_str() {
        Some(p) => relative(p)?.to_owned(),
        None => maven(coordinate)?,
    };
    let url = if let Some(s) = download["url"].as_str() {
        if s.is_empty() {
            None
        } else {
            Some(s.to_owned())
        }
    } else {
        let base = lib["url"]
            .as_str()
            .unwrap_or("https://libraries.minecraft.net/");
        Some(format!("{}/{path}", base.trim_end_matches('/')))
    };
    let download = url.map(|u| Artifact {
        urls: vec![u],
        size: download["size"].as_u64().or_else(|| lib["size"].as_u64()),
        sha1: download["sha1"]
            .as_str()
            .or(lib["sha1"].as_str())
            .map(String::from),
        ..Default::default()
    });
    Ok(Library {
        path: format!("libraries/{path}"),
        download,
        extract,
    })
}

fn libraries(version: &Value) -> Result<Vec<Library>> {
    let mut values = vec![];
    for lib in array(&version["libraries"]) {
        if !allowed(lib, false) {
            continue;
        }
        let coordinate = field(lib, "name")?;
        if !lib["downloads"]["artifact"].is_null() || lib["natives"].is_null() {
            values.push(library(
                lib,
                &lib["downloads"]["artifact"],
                coordinate,
                false,
            )?);
        }
        if let Some(template) = lib["natives"]["windows"].as_str() {
            let classifier = template.replace("${arch}", "64");
            let download = &lib["downloads"]["classifiers"][&classifier];
            values.push(library(
                lib,
                download,
                &format!("{coordinate}:{classifier}"),
                true,
            )?);
        }
        ensure!(values.len() <= 10_000, "Too many libraries");
    }
    Ok(values)
}

fn expand(spec: &Value, vars: &HashMap<&str, String>, connect: bool) -> Result<Vec<String>> {
    let mut output = vec![];
    for row in array(spec) {
        if !allowed(row, connect) {
            continue;
        }
        let item = if row.is_object() { &row["value"] } else { row };
        let parts = if item.is_array() {
            array(item)
        } else {
            std::slice::from_ref(item)
        };
        for part in parts {
            let mut arg = part
                .as_str()
                .context("Invalid version argument")?
                .to_owned();
            for (k, v) in vars {
                arg = arg.replace(&format!("${{{k}}}"), v);
            }
            ensure!(
                !arg.contains("${") && !arg.contains(['\n', '\r', '\0']),
                "Invalid or unresolved launch option"
            );
            output.push(arg);
        }
    }
    Ok(output)
}

pub(crate) fn memory_mb(gb: f64) -> Result<u32> {
    ensure!(
        (0.5..=64.).contains(&gb) && (gb * 2.).fract() == 0.,
        "Choose 0.5 to 64 GB of client memory in steps of 0.5 GB"
    );
    Ok((gb * 1024.) as u32)
}
pub fn args(
    root: &Root,
    v: &Value,
    user: &Login,
    ram: impl Into<f64>,
    target: Option<&Target>,
) -> Result<Vec<String>> {
    user.require_online()?;
    let memory = memory_mb(ram.into())?;
    let id = segment(field(v, "id")?)?;
    let base = segment(v["jar"].as_str().unwrap_or(id))?;
    let assets = v["assetIndex"]["id"]
        .as_str()
        .or(v["assets"].as_str())
        .unwrap_or("legacy");
    segment(assets)?;
    let address = target.map(Target::address).transpose()?.unwrap_or_default();
    let native = root.child(&format!("versions/{id}/natives"))?;
    let mut cp = vec![];
    let mut seen = HashSet::new();
    for lib in libraries(v)? {
        if !lib.extract && seen.insert(lib.path.to_lowercase()) {
            cp.push(root.child(&lib.path)?);
        }
    }
    cp.push(root.child(&format!("versions/{base}/{base}.jar"))?);
    for file in &cp {
        ensure!(
            file.is_file(),
            "Missing client library {}",
            file.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    let display = |p: PathBuf| p.to_string_lossy().to_string();
    let classpath = std::env::join_paths(cp)?
        .into_string()
        .map_err(|_| anyhow::anyhow!("Invalid class path"))?;
    // LaunchWrapper reads the named files from the directory specified by
    // the asset index. Only older manifests use this extra substitution.
    let legacy_args = v["minecraftArguments"].as_str();
    let mut game_assets = root.child(&format!("assets/virtual/{assets}"))?;
    if legacy_args.is_some_and(|args| args.contains("${game_assets}")) {
        let index: Value = read_json(&root.child(&format!("assets/indexes/{assets}.json"))?)?;
        if index["map_to_resources"] == true && index["virtual"] != true {
            game_assets = root.child("resources")?;
        }
    }
    let user_type = "msa";
    let vars: HashMap<&str, String> = HashMap::from([
        ("auth_player_name", user.name.clone()),
        ("auth_playerName", user.name.clone()),
        ("auth_access_token", user.access_token.clone()),
        ("auth_accessToken", user.access_token.clone()),
        (
            "auth_session",
            format!("token:{}:{}", user.access_token, user.uuid.simple()),
        ),
        ("auth_uuid", user.uuid.to_string()),
        ("auth_xuid", user.xuid.clone()),
        ("clientid", crate::auth::CLIENT_ID.to_owned()),
        ("user_type", user_type.into()),
        ("auth_userType", user_type.into()),
        ("auth_user_type", user_type.into()),
        ("user_properties", "{}".into()),
        ("version_name", id.into()),
        (
            "version_type",
            v["type"].as_str().unwrap_or("release").into(),
        ),
        ("game_directory", display(root.path().to_owned())),
        ("assets_root", display(root.child("assets")?)),
        ("assets_index_name", assets.into()),
        ("game_assets", display(game_assets)),
        ("launcher_name", "minecraft-core".into()),
        ("launcher_version", env!("CARGO_PKG_VERSION").into()),
        ("natives_directory", display(native.clone())),
        ("library_directory", display(root.child("libraries")?)),
        (
            "classpath_separator",
            if cfg!(windows) {
                ";".into()
            } else {
                ":".into()
            },
        ),
        ("classpath", classpath.clone()),
        ("quickPlayMultiplayer", address),
        ("quickPlayPath", String::new()),
        ("quickPlaySingleplayer", String::new()),
        ("quickPlayRealms", String::new()),
        ("resolution_width", String::new()),
        ("resolution_height", String::new()),
    ]);
    let connect = target.is_some();
    let mut jvm = vec![
        format!("-Xmx{memory}M"),
        format!("-Xms{}M", memory.min(1024)),
        "-XX:+UseG1GC".into(),
    ];
    jvm.extend(expand(&v["arguments"]["jvm"], &vars, connect)?);
    // ModLauncher loads its patched module separately. The manifest may name the
    // loader profile here, while the inherited jar uses the vanilla version.
    for arg in &mut jvm {
        if let Some(value) = arg.strip_prefix("-DignoreList=") {
            let jar = format!("{base}.jar");
            let mut entries: Vec<_> = value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if !entries.contains(&jar.as_str()) {
                entries.push(&jar);
            }
            *arg = format!("-DignoreList={}", entries.join(","));
        }
    }
    if !jvm.iter().any(|v| v.starts_with("-Djava.library.path=")) {
        jvm.push(format!("-Djava.library.path={}", native.display()));
    }
    if !jvm.iter().any(|s| s == "-cp" || s == "-classpath") {
        jvm.extend(["-cp".into(), classpath]);
    }
    if let Some(logging) = v["logging"]["client"]["argument"].as_str() {
        let file = simple_name(field(&v["logging"]["client"]["file"], "id")?)?;
        let path = root.child(&format!("assets/log_configs/{file}"))?;
        if path.is_file() {
            jvm.push(logging.replace("${path}", &display(path)));
        }
    }
    let main = field(v, "mainClass")?;
    ensure!(
        main.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._$".contains(&b)),
        "Invalid client main class"
    );
    jvm.push(main.into());
    let mut game = expand(&v["arguments"]["game"], &vars, connect)?;
    let mut positional_login = false;
    if game.is_empty()
        && let Some(raw) = legacy_args
    {
        let parts = raw.split_whitespace().collect::<Vec<_>>();
        // The original clients take the verified name and session as their
        // first two arguments. Check the manifest before substituting secrets.
        positional_login = parts.starts_with(&["${auth_player_name}", "${auth_session}"]);
        game = expand(&json!(parts), &vars, connect)?;
    }
    ensure!(
        positional_login
            || game
                .windows(2)
                .any(|pair| pair[0] == "--username" && !pair[1].is_empty()),
        "Missing client launch arguments"
    );
    if let Some(target) = target
        && !game
            .iter()
            .any(|v| v == "--quickPlayMultiplayer" || v == "--server")
    {
        game.extend([
            "--server".into(),
            target.host.trim_matches(['[', ']']).into(),
            "--port".into(),
            target.port.to_string(),
        ]);
    }
    jvm.extend(game);
    Ok(jvm)
}

mod maintenance;
pub use maintenance::{FileCheck, check_files, redownload};

pub const PENDING: &str = ".minecraft-core-client-runtime.pending.json";
const COMPLETE: &str = ".minecraft-core-client-runtime.json";

#[cfg(feature = "desktop")]
pub(crate) fn last_runtime(root: &Root) -> Option<Runtime> {
    let data: Value = read_json(&root.child(COMPLETE).ok()?).ok()?;
    let target: Runtime = serde_json::from_value(data.get("runtime")?.clone()).ok()?;
    target.validate().ok()?;
    Some(target)
}

pub(crate) fn check_lwjgl(data: &Value, version: &str) -> Result<()> {
    let expected = format!("org.lwjgl:lwjgl:{version}");
    ensure!(
        data["libraries"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["name"] == expected)),
        "The client requires LWJGL {version}"
    );
    Ok(())
}

// Finding an imported version manifest is not evidence that its classpath
// exists. Keep discovery separate so Check files can still list every gap.
fn detected_version(root: &Root, rt: &Runtime) -> Result<Option<(String, Value)>> {
    rt.validate()?;
    if root.child(PENDING)?.try_exists()? || crate::transaction::needs_recovery(root)? {
        return Ok(None);
    }
    let (mc, loader) = (&rt.minecraft_version, &rt.loader_version);
    let mut options = match rt.loader_family.as_str() {
        "vanilla" => vec![mc.clone()],
        "forge" => vec![
            format!("{mc}-forge-{loader}"),
            format!("forge-{mc}-{loader}"),
        ],
        "neoforge" => vec![
            format!("neoforge-{loader}"),
            format!("{mc}-neoforge-{loader}"),
        ],
        family => vec![
            format!("{family}-loader-{loader}-{mc}"),
            format!("{mc}-{family}-{loader}"),
            format!("{mc}-{family}{loader}"),
        ],
    };
    if root.child(COMPLETE)?.try_exists()? {
        let data: Value = read_json(&root.child(COMPLETE)?)?;
        if data["runtime"] == json!(rt) {
            options.insert(0, segment(field(&data, "id")?)?.into());
        }
    }
    for id in options {
        if root.child(&format!("versions/{id}/{id}.json"))?.is_file() {
            let data = resolved(root, &id)?;
            ensure!(
                data["jar"] == *mc,
                "Installed client is for another Minecraft version"
            );
            return Ok(Some((id, data)));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum GameFiles {
    #[default]
    Missing,
    Repair,
    Ready,
}

fn file_present(path: &std::path::Path, size: Option<u64>) -> Result<bool> {
    Ok(crate::storage::optional_meta(path)?
        .is_some_and(|m| m.is_file() && m.len() > 0 && size.is_none_or(|n| n == m.len())))
}

// A fast preflight for Play. Use the same inheritance, Windows rules and
// coordinates as the installer. Hashing and individual assets belong to the
// explicit Check files action, never to a profile switch or status poll.
fn game_files_present(root: &Root, version: &Value) -> Result<bool> {
    let mc = segment(field(version, "jar")?)?;
    let jar = root.child(&format!("versions/{mc}/{mc}.jar"))?;
    if !file_present(&jar, version["downloads"]["client"]["size"].as_u64())? {
        return Ok(false);
    }
    for lib in libraries(version)? {
        let size = lib.download.as_ref().and_then(|file| file.size);
        if !file_present(&root.child(&lib.path)?, size)? {
            return Ok(false);
        }
    }
    let log = &version["logging"]["client"]["file"];
    if !log.is_null() {
        let name = simple_name(field(log, "id")?)?;
        if !file_present(
            &root.child(&format!("assets/log_configs/{name}"))?,
            log["size"].as_u64(),
        )? {
            return Ok(false);
        }
    }
    let index = &version["assetIndex"];
    if !index.is_null() {
        let id = segment(field(index, "id")?)?;
        if !file_present(
            &root.child(&format!("assets/indexes/{id}.json"))?,
            index["size"].as_u64(),
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn inspect_installation(root: &Root, rt: &Runtime) -> Result<(GameFiles, Option<String>)> {
    let Some((id, data)) = detected_version(root, rt)? else {
        return Ok((GameFiles::Missing, None));
    };
    if !game_files_present(root, &data)? {
        return Ok((GameFiles::Repair, None));
    }
    Ok((GameFiles::Ready, Some(id)))
}

#[cfg(feature = "desktop")]
pub(crate) fn game_files(root: &Root, rt: &Runtime) -> Result<GameFiles> {
    Ok(inspect_installation(root, rt)?.0)
}

pub fn installed(root: &Root, rt: &Runtime) -> Result<Option<String>> {
    Ok(inspect_installation(root, rt)?.1)
}

fn download_libraries(root: &Root, version: &Value, web: &Web, job: &Job) -> Result<()> {
    let mut queue = vec![];
    let id = segment(field(version, "id")?)?;
    let native = root.dir(&format!("versions/{id}/natives"))?;
    let mut jars = vec![];
    for lib in libraries(version)? {
        let path = root.child(&lib.path)?;
        if lib.extract {
            jars.push(path.clone());
        }
        if let Some(artifact) = lib.download {
            if artifact.digest().is_some() || !file_present(&path, artifact.size)? {
                queue.push((lib.path, artifact));
            }
        } else {
            ensure!(
                file_present(&path, None)?,
                "Missing generated library {}",
                lib.path
            );
        }
    }
    web.download_many(root, &queue, job)?;
    for path in jars {
        let tmp = tempfile::tempdir()?;
        let stage = Root::open(tmp.path())?;
        for name in archive::extract(&path, &stage, job)? {
            if !name.starts_with("META-INF/") && name.to_lowercase().ends_with(".dll") {
                let file = simple_name(name.rsplit('/').next().unwrap_or_default())?;
                let from = stage.child(&name)?;
                crate::storage::atomic(&native.child(file)?, |f| {
                    std::io::copy(&mut fs::File::open(&from)?, f)?;
                    Ok(())
                })?;
            }
        }
    }
    Ok(())
}

fn install_assets(root: &Root, v: &Value, web: &Web, job: &Job) -> Result<()> {
    let asset = &v["assetIndex"];
    let id = segment(field(asset, "id")?)?;
    let index = root.dir("assets/indexes")?.child(&format!("{id}.json"))?;
    web.fetch(&Artifact::mojang(asset)?, &index, job)?;
    let files = asset_downloads(&index, id, job)?;
    web.download_many(root, &files, job)
}

fn asset_downloads(
    index: &std::path::Path,
    id: &str,
    job: &Job,
) -> Result<Vec<(String, Artifact)>> {
    let data: Value = read_json(index)?;
    let objects = data["objects"]
        .as_object()
        .context("Asset index is missing objects")?;
    ensure!(objects.len() <= 250_000, "Asset list is too large");
    let mut files = vec![];
    for (name, item) in objects {
        job.check()?;
        let hash = field(item, "hash")?;
        ensure!(
            hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid asset hash"
        );
        let suffix = format!("{}/{hash}", &hash[..2]);
        let artifact = Artifact {
            urls: vec![format!("https://resources.download.minecraft.net/{suffix}")],
            size: item["size"].as_u64(),
            sha1: Some(hash.into()),
            ..Default::default()
        };
        files.push((format!("assets/objects/{suffix}"), artifact.clone()));
        if data["virtual"] == true {
            files.push((
                format!("assets/virtual/{id}/{}", relative(name)?),
                artifact.clone(),
            ));
        }
        if data["map_to_resources"] == true {
            files.push((format!("resources/{}", relative(name)?), artifact));
        }
    }
    Ok(files)
}

fn direct_profile(root: &Root, rt: &Runtime, web: &Web) -> Result<String> {
    let (mc, loader) = (&rt.minecraft_version, &rt.loader_version);
    match rt.loader_family.as_str() {
        "vanilla" => Ok(mc.clone()),
        family @ ("fabric" | "quilt") => {
            let api = if family == "fabric" {
                "https://meta.fabricmc.net/v2"
            } else {
                "https://meta.quiltmc.org/v3"
            };
            let v = web.json(&format!("{api}/versions/loader/{mc}/{loader}/profile/json"))?;
            let id = segment(field(&v, "id")?)?;
            ensure!(
                id == format!("{family}-loader-{loader}-{mc}") && v["inheritsFrom"] == *mc,
                "Wrong {family} client release"
            );
            write_json(
                &root
                    .dir(&format!("versions/{id}"))?
                    .child(&format!("{id}.json"))?,
                &v,
            )?;
            Ok(id.into())
        }
        _ => bail!("No client loader found"),
    }
}

fn forge_profile(
    root: &Root,
    rt: &Runtime,
    java: &std::path::Path,
    web: &Web,
    job: &Job,
    version: &Value,
) -> Result<(String, bool)> {
    let (mc, loader) = (&rt.minecraft_version, &rt.loader_version);
    let tmp = tempfile::Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(root.path())?;
    let setup = Root::open(tmp.path())?;
    let jar = setup.child("installer.jar")?;
    install::download_installer(web, rt, &jar, job)?;
    let stage = setup.dir("client")?;
    let prepared = install::loader::prepare(&jar, &stage, rt, None, web, job)?;
    let inherits_assets = prepared.inherits_assets;
    let profile = prepared.manifest;
    let id = segment(
        profile["version"]
            .as_str()
            .or(profile["versionInfo"]["id"].as_str())
            .context("Missing loader profile")?,
    )?;
    ensure!(id.contains(loader), "Unexpected loader version");
    stage.dir(&format!("versions/{mc}"))?;
    for ext in ["json", "jar"] {
        let rel = format!("versions/{mc}/{mc}.{ext}");
        fs::copy(root.child(&rel)?, stage.child(&rel)?)?;
    }
    write_json(
        &stage.child("launcher_profiles.json")?,
        &json!({"profiles":{}}),
    )?;
    let label = format!("Installing {} {loader}", rt.loader_family);
    let args = [
        "-jar".into(),
        jar.to_string_lossy().into(),
        "--installClient".into(),
        stage.path().to_string_lossy().into(),
    ];
    let run = |job: &Job| install::run_java_tool(java, stage.path(), &args, job);
    job.report(&label, 0, 1);
    if inherits_assets {
        // Forge works in an isolated folder. Download the base game's
        // asset index and objects to the instance while it processes.
        job.prepare_files(
            &label,
            1,
            |job, _| run(job),
            |job| install_assets(root, version, web, job),
        )?;
    } else {
        run(job)?;
    }
    let path = format!("versions/{id}/{id}.json");
    let v: Value = read_json(&stage.child(&path)?)?;
    ensure!(
        v["id"] == id && v["inheritsFrom"] == *mc,
        "Incomplete loader profile"
    );
    for (relative, source) in archive::files(
        &stage,
        |p| {
            p == "versions"
                || p == "libraries"
                || p.starts_with("libraries/")
                || p.starts_with("versions/")
        },
        job,
    )? {
        if !relative.starts_with("libraries/") && !relative.starts_with(&format!("versions/{id}/"))
        {
            continue;
        }
        if let Some((parent, _)) = relative.rsplit_once('/') {
            root.dir(parent)?;
        }
        crate::storage::atomic(&root.child(&relative)?, |f| {
            std::io::copy(&mut fs::File::open(source)?, f)?;
            Ok(())
        })?;
    }
    Ok((id.into(), inherits_assets))
}

pub fn install(root: &Root, rt: &Runtime, web: &Web, job: &Job) -> Result<String> {
    rt.validate()?;
    let guard = root.guard(".minecraft-core-runtime.lock")?;
    let (id, java) = install_locked(root, rt, web, job)?;
    drop(guard);
    install::finish_java(root, &java, job);
    Ok(id)
}

/// The pack transaction already holds the runtime lease until publication.
pub(crate) fn install_in_batch(
    lease: &crate::transaction::RuntimeLease,
    rt: &Runtime,
    web: &Web,
    job: &Job,
) -> Result<(String, std::path::PathBuf)> {
    rt.validate()?;
    install_locked(lease.root(), rt, web, job)
}
fn install_locked(
    root: &Root,
    rt: &Runtime,
    web: &Web,
    job: &Job,
) -> Result<(String, std::path::PathBuf)> {
    ensure!(
        !crate::transaction::needs_recovery(root)?,
        "Finish recovery before installing the client"
    );
    let pending = root.child(PENDING)?;
    // The pending record only marks an incomplete cache. Versions live side
    // by side, so changing hosts after cancellation must not trap the client.
    job.check()?;
    let mc = &rt.minecraft_version;
    let version = install::version_data(web, mc)?;
    write_json(&pending, rt)?;
    let result = install_files(root, rt, web, job, root, &version)?;
    fs::remove_file(pending)?;
    Ok(result)
}

fn download_game(
    root: &Root,
    base: &Root,
    mc: &str,
    web: &Web,
    job: &Job,
    version: &Value,
) -> Result<()> {
    let client = Artifact::mojang(&version["downloads"]["client"])?;
    ensure!(client.sha1.is_some(), "Client JAR has no checksum");
    job.report(format!("Downloading Minecraft {mc}"), 0, 1);
    web.fetch(&client, &base.child(&format!("{mc}.jar"))?, job)?;
    let log = &version["logging"]["client"]["file"];
    if !log.is_null() {
        let name = simple_name(field(log, "id")?)?;
        web.fetch(
            &Artifact::mojang(log)?,
            &root.dir("assets/log_configs")?.child(name)?,
            job,
        )?;
    }
    Ok(())
}

fn install_files(
    root: &Root,
    rt: &Runtime,
    web: &Web,
    job: &Job,
    java_root: &Root,
    version: &Value,
) -> Result<(String, PathBuf)> {
    let mc = &rt.minecraft_version;
    let java_major = install::major_version(version, mc);
    let base = root.dir(&format!("versions/{mc}"))?;
    write_json(&base.child(&format!("{mc}.json"))?, version)?;

    let (id, java) = if matches!(rt.loader_family.as_str(), "forge" | "neoforge") {
        // The installer runs Java against a staged client JAR and can write
        // libraries of its own. Resolve its output before fetching the rest.
        let java = install::ensure_java(java_root, java_major, web, job)?;
        download_game(root, &base, mc, web, job, version)?;
        let (id, assets_ready) = forge_profile(root, rt, &java, web, job, version)?;
        let full = resolved(root, &id)?;
        download_libraries(root, &full, web, job)?;
        if !assets_ready || version["assetIndex"] != full["assetIndex"] {
            install_assets(root, &full, web, job)?;
        }
        (id, java)
    } else {
        // Vanilla, Fabric and Quilt need only their manifests to determine
        // the final files. Each group writes to distinct paths. All workers
        // must finish before the complete marker can be published.
        let id = direct_profile(root, rt, web)?;
        let full = resolved(root, &id)?;
        let java = job.prepare_files(
            "Preparing game files",
            3,
            |worker, group| match group {
                0 => download_game(root, &base, mc, web, worker, version),
                1 => download_libraries(root, &full, web, worker),
                _ => install_assets(root, &full, web, worker),
            },
            |worker| install::ensure_java(java_root, java_major, &web.for_job(worker), worker),
        )?;
        (id, java)
    };
    job.check()?;
    write_json(
        &root.child(COMPLETE)?,
        &json!({"runtime":rt,"id":id,"javaMajor":java_major}),
    )?;
    Ok((id, java))
}

#[cfg(test)]
mod setup_tests;
