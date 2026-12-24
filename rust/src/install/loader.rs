//! Seed the official installer with the files it would otherwise fetch in
//! sequence. The installer still runs its processors and verifies its inputs.
use super::*;
use crate::net::{ProviderStatus, provider_url, transfer};
use std::collections::HashSet;

const SERVER_JAR: &str =
    "{LIBRARY_DIR}/net/minecraft/server/{MINECRAFT_VERSION}/server-{MINECRAFT_VERSION}.jar";

fn library_download(row: &Value, embedded: &HashSet<String>) -> Option<(String, Artifact)> {
    let file = &row["downloads"]["artifact"];
    let path = crate::storage::relative(file["path"].as_str()?).ok()?;
    if !path.contains('/')
        || !row["rules"].is_null()
        || !row["natives"].is_null()
        || embedded.contains(path)
    {
        return None;
    }
    let source = provider_url(file["url"].as_str()?).ok()?;
    // Forge ships mappings as a versioned ZIP. Leave unpacking to Forge.
    let mappings = source.host_str() == Some("maven.minecraftforge.net")
        && path
            .strip_prefix("de/oceanlabs/mcp/mcp_config/")
            .and_then(|name| name.split_once('/'))
            .is_some_and(|(version, file)| {
                segment(version).is_ok() && file == format!("mcp_config-{version}.zip")
            });
    if !(path.ends_with(".jar") || mappings)
        || source.query().is_some()
        || source.path().strip_prefix('/') != Some(path)
        || !matches!(
            source.host_str()?,
            "libraries.minecraft.net" | "maven.minecraftforge.net" | "maven.neoforged.net"
        )
    {
        return None;
    }
    let item = Artifact::mojang(file).ok()?;
    if item.sha1.is_none() || !(1..=128 << 20).contains(&item.size?) {
        return None;
    }
    Some((format!("libraries/{path}"), item))
}

pub(crate) struct Profile {
    pub manifest: Value,
    pub inherits_assets: bool,
}

fn inherits_assets(profile: &Value, version: &Value) -> bool {
    profile["spec"] == 1
        && profile["json"] == "/version.json"
        && version["inheritsFrom"].is_string()
        && version["inheritsFrom"] == profile["minecraft"]
        && version["id"].is_string()
        && version["id"] == profile["version"]
        && version["assetIndex"].is_null()
        && version["assets"].is_null()
}

pub(crate) fn prepare(
    installer: &Path,
    stage: &Root,
    rt: &Runtime,
    server: Option<&Artifact>,
    web: &Web,
    job: &Job,
) -> Result<Profile> {
    job.check()?;
    let mut jar = archive::Metadata::open(installer)?;
    let profile: Value = serde_json::from_slice(
        &jar.member("install_profile.json", 16 << 20)?
            .context("Missing installer profile")?,
    )?;
    let mc = &rt.minecraft_version;
    // Leave custom layouts and legacy installer profiles to the original tool.
    if profile["spec"] != 1 || profile["minecraft"] != *mc {
        return Ok(Profile {
            manifest: profile,
            inherits_assets: false,
        });
    }
    if let Some(game) = server
        && rt.loader_family == "forge"
        && profile["serverJarPath"] == SERVER_JAR
    {
        let dest = stage.dir(&format!("libraries/net/minecraft/server/{}", segment(mc)?))?;
        game.store(
            File::open(stage.child("server.jar")?)?,
            &dest.child(&format!("server-{mc}.jar"))?,
            job,
        )?;
    }
    let version: Value = if profile["json"] == "/version.json" {
        jar.member("version.json", 16 << 20)?
            .map(|v| serde_json::from_slice(&v))
            .transpose()?
            .unwrap_or_default()
    } else {
        Value::Null
    };
    let embedded = jar
        .names()
        .filter_map(|n| n.strip_prefix("maven/").map(str::to_owned))
        .collect();
    let mut queue = vec![];
    let mut bytes = 0u64;
    for record in [&profile, &version] {
        for row in record["libraries"].as_array().into_iter().flatten() {
            job.check()?;
            if let Some((path, artifact)) = library_download(row, &embedded) {
                bytes += artifact.size.unwrap_or_default();
                ensure!(
                    bytes <= 512 << 20 && queue.len() < 1024,
                    "Invalid installer library list"
                );
                queue.push((path, artifact));
            }
        }
    }
    if !queue.is_empty() {
        job.report("Downloading loader libraries", 0, queue.len() as u64);
        if let Err(e) = web.download_many(stage, &queue, job) {
            job.check()?;
            // The official installer can use its own mirrors if the primary
            // server is unreachable. Never ignore an integrity or disk error.
            if !transfer::request_error(&e) && !e.is::<ProviderStatus>() {
                return Err(e);
            }
        }
    }
    Ok(Profile {
        inherits_assets: inherits_assets(&profile, &version),
        manifest: profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_embedded_unknown_conditional_and_unverified_sources() {
        let mut candidates = HashSet::new();
        let row = library("test/file.jar");
        assert!(library_download(&row, &candidates).is_some());
        for name in [
            "test/../secret.jar",
            "a.jar",
            "test/bad.zip",
            "test/a.jar?test",
        ] {
            assert!(library_download(&library(name), &candidates).is_none());
        }
        for (key, value) in [
            ("sha1", Value::Null),
            ("size", json!(0)),
            ("size", json!(999999999)),
            (
                "url",
                json!("https://libraries.minecraft.net/other/file.jar"),
            ),
            ("url", json!("https://example.com/test/file.jar")),
        ] {
            let mut copy = row.clone();
            copy["downloads"]["artifact"][key] = value;
            assert!(library_download(&copy, &candidates).is_none());
        }
        let mut conditional = row.clone();
        conditional["rules"] = json!([]);
        assert!(library_download(&conditional, &candidates).is_none());
        candidates.insert("test/file.jar".into());
        assert!(library_download(&row, &candidates).is_none());
    }

    #[test]
    fn recognizes_forges_versioned_mapping_archive_only_at_its_maven_path() {
        let embedded = HashSet::new();
        let path = "de/oceanlabs/mcp/mcp_config/1.20.1-20230612.114412/mcp_config-1.20.1-20230612.114412.zip";
        let mut row = library(path);
        assert!(library_download(&row, &embedded).is_none());
        row["downloads"]["artifact"]["url"] =
            json!(format!("https://maven.minecraftforge.net/{path}"));
        assert!(library_download(&row, &embedded).is_some());
        let wrong = path.replace("mcp_config-1.", "other-1.");
        row["downloads"]["artifact"]["url"] =
            json!(format!("https://maven.minecraftforge.net/{wrong}"));
        row["downloads"]["artifact"]["path"] = json!(wrong);
        assert!(library_download(&row, &embedded).is_none());
    }
    #[test]
    fn overlap_only_when_the_loader_declares_mojangs_original_assets() {
        let profile =
            json!({"minecraft":"1.20.1","version":"1.20.1-forge","spec":1,"json":"/version.json"});
        let inherits = json!({"inheritsFrom":"1.20.1","id":"1.20.1-forge"});
        assert!(inherits_assets(&profile, &inherits));
        assert!(!inherits_assets(&profile, &Value::Null));
        for (key, value) in [
            ("inheritsFrom", json!("other")),
            ("assetIndex", json!({"id":"override"})),
            ("assets", json!("legacy")),
            ("id", json!("other")),
        ] {
            let mut child = inherits.clone();
            child[key] = value;
            assert!(!inherits_assets(&profile, &child));
        }
        assert!(!inherits_assets(&Value::Null, &Value::Null));
    }

    fn library(path: &str) -> Value {
        use sha1::Sha1;
        json!({"downloads":{"artifact":{
            "path":path, "url":format!("https://libraries.minecraft.net/{path}"),
            "sha1":hex::encode(Sha1::digest(b"library")), "size":7
        }}})
    }

    #[test]
    fn keeps_verified_libraries_in_the_paths_forge_checks_without_a_second_download() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let profile = Root::open(temp.path())?;
        let stage = profile.dir("staging")?;
        let web = Web::new(&profile)?;
        let jar = profile.child("installer.jar")?;
        let lib = library("test/one.jar");
        let cache = profile.dir("cache/objects")?;
        fs::write(
            cache.child(lib["downloads"]["artifact"]["sha1"].as_str().unwrap())?,
            b"library",
        )?;
        let mut zip = ZipWriter::new(File::create(&jar)?);
        let options = SimpleFileOptions::default();
        zip.start_file("install_profile.json", options)?;
        zip.write_all(&serde_json::to_vec(&json!({
            "spec":1, "minecraft":"1.20.1","json":"/version.json",
            "serverJarPath":"{LIBRARY_DIR}/net/minecraft/server/{MINECRAFT_VERSION}/server-{MINECRAFT_VERSION}.jar",
            "libraries":[lib,library("test/embedded.jar")]
        }))?)?;
        zip.start_file("version.json", options)?;
        zip.write_all(&serde_json::to_vec(
            &json!({"libraries":[lib, library("test/two.jar")]}),
        )?)?;
        zip.start_file("maven/test/embedded.jar", options)?;
        zip.write_all(b"library")?;
        drop(zip.finish()?);
        let job = Job::observed();
        let rt = Runtime::new("1.20.1", "forge", "47.4.13")?;
        fs::write(stage.child("server.jar")?, b"game")?;
        let game = Artifact {
            size: Some(4),
            sha256: Some(hex::encode(Sha256::digest(b"game"))),
            ..Default::default()
        };
        prepare(&jar, &stage, &rt, Some(&game), &web, &job)?;
        let server = "libraries/net/minecraft/server/1.20.1/server-1.20.1.jar";
        assert!(
            stage.child(server)?.is_file(),
            "Forge will download server.jar again"
        );
        assert_eq!(fs::read(stage.child(server)?)?, b"game");
        for name in ["one", "two"] {
            assert_eq!(
                fs::read(stage.child(&format!("libraries/test/{name}.jar"))?)?,
                b"library"
            );
        }
        assert!(!stage.child("libraries/test/embedded.jar")?.exists());
        assert_eq!(job.traffic().received, 0);
        fs::write(stage.child("server.jar")?, b"edit")?;
        assert!(prepare(&jar, &stage, &rt, Some(&game), &web, &job).is_err());
        assert_eq!(fs::read(stage.child(server)?)?, b"game");
        Ok(())
    }
}
