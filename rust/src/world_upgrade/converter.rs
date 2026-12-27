//! Use the game's own layout conversion without starting another server.
//! No class files from the game are distributed with Core. Only the small
//! reflection adapter is embedded. All other code comes from the installed
//! vanilla server bundle for the profile's exact Minecraft version.
use crate::{
    archive, install,
    job::Job,
    process,
    storage::{Root, bytes, read_json, relative},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, io::Cursor, path::Path, process::Command, time::Duration};

const BRIDGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/CoreWorldUpgrade.class"));
const MAX_BUNDLE: u64 = 256 << 20;

pub(super) struct Bundle {
    pub(super) name: String,
    pub(super) target: i32,
}

// Read only the central directory and version metadata on normal starts.
// No full JAR hashing, temp folder, world walk or JVM when already current.
pub(super) fn candidate(root: &Root, game: &str, original: i32) -> Result<Option<Bundle>> {
    crate::storage::simple_name(game)?;
    for name in [
        "server.jar".to_owned(),
        format!("libraries/net/minecraft/server/{game}/server-{game}.jar"),
        "minecraft_server.jar".to_owned(),
    ] {
        let path = root.child(&name)?;
        if !path.is_file() {
            continue;
        }
        let Ok(mut jar) = archive::Metadata::open(&path) else {
            continue;
        };
        if !jar.names().any(|n| n == "META-INF/versions.list") {
            continue;
        }
        let Some(version) = jar.member("version.json", 1 << 20)? else {
            continue;
        };
        if let Some(target) = target(&version, game, original)? {
            return Ok(Some(Bundle { name, target }));
        }
    }
    Ok(None)
}

fn target(version: &[u8], game: &str, original: i32) -> Result<Option<i32>> {
    let version: Value = serde_json::from_slice(version)?;
    if version["id"] != game {
        return Ok(None);
    }
    Ok(version["world_version"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .filter(|&v| v > original))
}

impl Bundle {
    pub(super) fn prepare(
        &self,
        root: &Root,
        temp: &Root,
        game: &str,
        original: i32,
        job: &Job,
    ) -> Result<bool> {
        job.check()?;
        let content = bytes(&root.child(&self.name)?, MAX_BUNDLE)?;
        let mut jar = archive::Metadata::read(Cursor::new(&content))?;
        let version = jar
            .member("version.json", 1 << 20)?
            .context("Missing Minecraft version")?;
        ensure!(
            target(&version, game, original)? == Some(self.target),
            "Server version changed"
        );
        let runtime = temp.dir("runtime")?;
        let mut id = 0;
        let mut budget = 512 << 20;
        for group in ["versions", "libraries"] {
            let manifest = jar
                .member(&format!("META-INF/{group}.list"), 1 << 20)?
                .context("Missing server bundle index")?;
            let rows = std::str::from_utf8(&manifest)?;
            if group == "versions" {
                ensure!(rows.lines().count() == 1, "Ambiguous server bundle");
            }
            for row in rows.lines() {
                job.check()?;
                let (digest, name) = member(row)?;
                let blob = jar
                    .member(&format!("META-INF/{group}/{name}"), budget.min(MAX_BUNDLE))?
                    .context("Missing server bundle file")?;
                budget -= blob.len() as u64;
                ensure!(
                    id < 512 && hex::encode(Sha256::digest(&blob)) == digest,
                    "Damaged server bundle"
                );
                if id == 0 {
                    let inner = archive::Metadata::read(Cursor::new(&blob))?;
                    if !inner
                        .names()
                        .any(|s| s == "net/minecraft/util/filefix/FileFixerUpper.class")
                    {
                        // Older Minecraft versions do not use this conversion.
                        return Ok(false);
                    }
                    // Pin the entire bundle before any class is run. A changed
                    // outer JAR could supply its own internally consistent list.
                    self.verify(root, game, &content).context(
                        "Repair the server files to verify Minecraft before upgrading the world",
                    )?;
                }
                fs::write(runtime.child(&format!("part{id:03}.jar"))?, blob)?;
                id += 1;
            }
        }
        fs::write(runtime.child("CoreWorldUpgrade.class")?, BRIDGE)?;
        Ok(true)
    }

    fn verify(&self, root: &Root, game: &str, content: &[u8]) -> Result<()> {
        let data: Value = read_json(&root.child(install::RECORD)?)?;
        ensure!(
            data["formatVersion"] == 1 && data["runtime"]["minecraftVersion"] == game,
            "Server record does not match this version"
        );
        let mut matches = data["artifacts"]
            .as_array()
            .context("Missing runtime receipt")?
            .iter()
            .filter(|item| item["relativePath"] == self.name);
        let item = matches.next().context("Missing server bundle receipt")?;
        ensure!(
            matches.next().is_none()
                && item["size"] == content.len() as u64
                && item["sha256"] == hex::encode(Sha256::digest(content)),
            "Server bundle has changed"
        );
        Ok(())
    }
}

fn member(line: &str) -> Result<(&str, &str)> {
    let mut pieces = line.split('\t');
    let digest = pieces.next().context("Missing bundle digest")?;
    let file = pieces.nth(1).context("Missing bundle member")?;
    relative(file)?;
    ensure!(
        pieces.next().is_none()
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit())
            && file.ends_with(".jar"),
        "Invalid server bundle index"
    );
    Ok((digest, file))
}

// A quick query avoids copying entire worlds for point releases that only
// increase DataVersion. The conversion call receives only the copy's name.
pub(super) fn run(
    java: &Path,
    temp: &Root,
    original: i32,
    level: Option<&str>,
    job: &Job,
) -> Result<String> {
    job.check()?;
    let scratch = temp.dir("tmp")?;
    let mut vm = Command::new(java);
    vm.current_dir(temp.path())
        .env_remove("CLASSPATH")
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .env("TMP", scratch.path())
        .env("TEMP", scratch.path())
        .args([
            "-XX:-UsePerfData",
            "-Djava.awt.headless=true",
            "-Djava.io.tmpdir=tmp",
            "-Xmx1G",
            "-cp",
            "runtime;runtime/*",
            "CoreWorldUpgrade",
        ])
        .arg(original.to_string());
    let (marker, timeout) = if let Some(level) = level {
        vm.arg(level);
        ("converted", Duration::from_secs(7200))
    } else {
        ("plan", Duration::from_secs(120))
    };
    process::run_tool(&mut vm, job, "Minecraft world conversion", timeout)?;
    Ok(String::from_utf8(bytes(&temp.child(marker)?, 32)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_are_selected_by_game_and_world_metadata() -> Result<()> {
        let version = br#"{"id":"test","world_version":12}"#;
        assert_eq!(target(version, "test", 9)?, Some(12));
        for (game, id) in [("other", 9), ("test", 12), ("test", 15)] {
            assert_eq!(target(version, game, id)?, None);
        }
        assert_eq!(target(br#"{"id":"test"}"#, "test", 9)?, None);
        Ok(())
    }

    #[test]
    fn reject_ambiguous_or_traversing_bundle_entries() {
        let prefix = format!("{}\tgame\t", "a".repeat(64));
        assert!(member(&format!("{prefix}foo/game.jar")).is_ok());
        for bad in [
            "../game.jar",
            "/game.jar",
            "foo.jar\tother.jar",
            "foo.dat",
            "C:/x.jar",
        ] {
            assert!(member(&format!("{prefix}{bad}")).is_err(), "{bad}");
        }
        assert!(member("bad\tgame\tgame.jar").is_err());
    }
}
