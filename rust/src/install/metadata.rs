//! Recognize existing vanilla and loader installations without extracting or
//! launching their JARs. Keep all metadata scoped to the requested game version.
use super::{
    Properties, RECORD, Result, Root, Runtime, Server, Value, archive, bytes, java_for, read_json,
    segment,
};
use crate::profile::SERVER_CONFIG;
use std::path::Path;

pub fn server_version(root: &Root) -> Result<Option<String>> {
    if let Some(version) = jar_version(root)? {
        return Ok(Some(version));
    }
    Ok(Server::load(root)?.version)
}

fn major(value: &Value) -> Option<u8> {
    value
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n| (8..=99).contains(n))
}

/// Snapshots don't encode their Java level in their names. The installed
/// runtime, bundled metadata and legacy settings take priority in that order.
pub fn server_java(root: &Root, mc: &str) -> Result<u8> {
    let path = root.child(RECORD)?;
    if path.is_file() {
        let record: Value = read_json(&path)?;
        if record["formatVersion"] == 1 && record["runtime"]["minecraftVersion"] == mc {
            let runtime: Runtime = serde_json::from_value(record["runtime"].clone())?;
            runtime.validate()?;
            return Ok(runtime.java_major);
        }
    }
    if let Ok(Some((version, Some(major)))) = jar_details(root)
        && version == mc
    {
        return Ok(major);
    }
    let path = root.child(SERVER_CONFIG)?;
    if path.is_file()
        && let Ok(config) = read_json::<Value>(&path)
        && config["version"] == mc
        && let Some(value) = major(&config["javaMajor"]).or_else(|| major(&config["javaVersion"]))
    {
        return Ok(value);
    }
    Ok(java_for(mc))
}

pub(super) fn jar_version(root: &Root) -> Result<Option<String>> {
    Ok(jar_details(root)?.map(|(id, _)| id))
}

fn jar_details(root: &Root) -> Result<Option<(String, Option<u8>)>> {
    let mut paths = Vec::new();
    let properties = root.child("fabric-server-launcher.properties")?;
    if properties.is_file()
        && let Ok(props) = bytes(&properties, 1 << 20).and_then(|raw| Properties::parse(&raw))
        && let Some(file) = props.get("serverJar").map(str::trim)
        && file.to_ascii_lowercase().ends_with(".jar")
        && let Ok(path) = root.child(file.trim_start_matches("./"))
    {
        paths.push(path);
    }
    for name in ["server.jar", "minecraft_server.jar"] {
        let path = root.child(name)?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    if !paths.iter().any(|path| path.is_file())
        && let Some(custom) = crate::runtime::plain_jar(root)?
    {
        paths.push(root.child(&custom)?);
    }
    for path in paths {
        if path.is_file()
            && let Some(result) = bundled(&path)?
        {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

fn bundled(path: &Path) -> Result<Option<(String, Option<u8>)>> {
    let mut jar = archive::Metadata::open(path)?;
    let mut version = None;
    let mut java = None;
    if let Some(raw) = jar.member("version.json", 1 << 20)?
        && let Ok(data) = serde_json::from_slice::<Value>(&raw)
    {
        version = [&data["id"], &data["name"]]
            .into_iter()
            .find_map(|v| segment(v.as_str()?).ok())
            .map(String::from);
        java = major(&data["java_version"]).or_else(|| major(&data["javaVersion"]["majorVersion"]));
    }
    if version.is_none()
        && let Some(raw) = jar.member("META-INF/versions.list", 1 << 20)?
    {
        let list = std::str::from_utf8(&raw)?;
        version = list.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            let first = fields.next()?;
            let id = fields.next().unwrap_or(first);
            segment(id).ok().map(String::from)
        });
    }
    if version.is_none() {
        version = jar.names().find_map(|name| {
            let (id, jar) = name.strip_prefix("META-INF/versions/")?.split_once('/')?;
            if jar != format!("server-{id}.jar") {
                return None;
            }
            segment(id).ok().map(String::from)
        });
    }
    if java.is_none()
        && let Some(raw) = jar.member("net/minecraft/bundler/Main.class", 1 << 20)?
        && let [0xca, 0xfe, 0xba, 0xbe, _, _, high, low, ..] = raw.as_slice()
    {
        let class = u16::from_be_bytes([*high, *low]);
        java = class
            .checked_sub(44)
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (8..=99).contains(n));
    }
    Ok(version.map(|version| (version, java)))
}
