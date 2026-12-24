//! Build recent Fabric servers directly from their official server profiles.
use super::*;

const MAVEN: &str = "https://maven.fabricmc.net/";
const KNOT: &str = "net.fabricmc.loader.impl.launch.knot.KnotServer";
const LAUNCHER: &str = "net.fabricmc.loader.impl.launch.server.FabricServerLauncher";

// Older releases use a shaded JAR or incomplete library metadata. Keep
// Fabric's bootstrap for those releases and for user-managed launch settings.
const SETTINGS: &str = "fabric-server-launcher.properties";
const SERVER: &[u8] = b"serverJar=server.jar\n";
pub(super) fn direct(root: &Root, rt: &Runtime) -> Result<bool> {
    if rt.loader_family != "fabric"
        || !semver::Version::parse(&rt.loader_version)
            .is_ok_and(|v| v.pre.is_empty() && v >= semver::Version::new(0, 15, 0))
    {
        return Ok(false);
    }
    let file = root.child(SETTINGS)?;
    Ok(!file.try_exists()? || bytes(&file, 1 << 20)? == SERVER)
}

type Files = Vec<(String, Artifact)>;

fn libraries(
    rt: &Runtime,
    data: &Value,
    mut sidecar: impl FnMut(&str) -> Result<String>,
) -> Result<Files> {
    let mc = &rt.minecraft_version;
    let loader = &rt.loader_version;
    ensure!(
        data["id"] == format!("fabric-loader-{loader}-{mc}")
            && data["inheritsFrom"] == *mc
            && data["mainClass"] == KNOT,
        "Unexpected Fabric server profile"
    );
    let rows = data["libraries"]
        .as_array()
        .context("Missing Fabric libraries")?;
    ensure!(
        (1..=128).contains(&rows.len()),
        "Invalid Fabric library count"
    );
    let mut files = Vec::with_capacity(rows.len());
    let mut paths = std::collections::HashSet::new();
    let mut found = false;
    for row in rows {
        let name = row["name"]
            .as_str()
            .context("Missing Fabric library name")?;
        ensure!(
            row["url"] == MAVEN && !name.contains('@'),
            "Unexpected Fabric repository or artifact type"
        );
        if name.starts_with("net.fabricmc:fabric-loader:") {
            ensure!(
                name == format!("net.fabricmc:fabric-loader:{loader}"),
                "Wrong Fabric loader"
            );
            found = true;
        }
        if name.starts_with("net.fabricmc:intermediary:") {
            ensure!(
                name == format!("net.fabricmc:intermediary:{mc}"),
                "Wrong Fabric mappings"
            );
        }
        let path = maven(name)?;
        ensure!(
            paths.insert(path.to_ascii_lowercase()),
            "Duplicate Fabric library"
        );
        let mut file = Artifact::new(format!("{MAVEN}{path}"));
        if !row["size"].is_null() {
            file.size = Some(
                row["size"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .context("Invalid Fabric library size")?,
            );
        }
        if !row["sha256"].is_null() {
            file.sha256 = Some(
                row["sha256"]
                    .as_str()
                    .context("Invalid Fabric checksum")?
                    .to_owned(),
            );
        }
        if !row["sha512"].is_null() {
            file.sha512 = Some(
                row["sha512"]
                    .as_str()
                    .context("Invalid Fabric checksum")?
                    .to_owned(),
            );
        }
        file.validate()?;
        files.push((format!("libraries/{path}"), file));
    }
    ensure!(found, "Missing Fabric loader");
    // Fabric omits hashes for the loader and mappings. Pin those artifacts
    // using the matching checksum from its Maven repository before download.
    for (_, file) in &mut files {
        if file.digest().is_none() {
            file.sha256 = Some(
                sidecar(&format!("{}.sha256", file.urls[0]))?
                    .trim()
                    .to_owned(),
            );
            file.validate()?;
        }
    }
    Ok(files)
}

// Mojang and Fabric metadata are independent. Keep all of the actual files
// in one bounded, cancellable download queue with one progress display.
pub(super) fn resolve(web: &Web, rt: &Runtime, job: &Job) -> Result<(Value, Files)> {
    let web = &web.for_job(job);
    let mc = &rt.minecraft_version;
    let loader = &rt.loader_version;
    std::thread::scope(|scope| {
        let version = std::thread::Builder::new().spawn_scoped(scope, || version_data(web, mc))?;
        let profile = web.json(&format!(
            "https://meta.fabricmc.net/v2/versions/loader/{mc}/{loader}/server/json"
        ))?;
        let files = libraries(rt, &profile, |url| {
            Ok(String::from_utf8(web.get(url, 256)?)?)
        })?;
        let data = version
            .join()
            .map_err(|_| anyhow::anyhow!("Minecraft metadata worker stopped"))??;
        job.check()?;
        Ok((data, files))
    })
}

fn launcher(root: &Root, paths: &[String]) -> Result<()> {
    write_bytes(&root.child(SETTINGS)?, SERVER)?;
    manifest_jar(
        &root.child("fabric-server-launch.jar")?,
        LAUNCHER,
        paths,
        Some((
            "fabric-server-launch.properties",
            &format!("launch.mainClass={KNOT}\n"),
        )),
    )
}

pub(super) fn prepare(
    web: &Web,
    root: &Root,
    base: Artifact,
    mut files: Files,
    job: &Job,
) -> Result<Value> {
    let paths = files
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    files.insert(0, ("server.jar".into(), base));
    web.download_many(root, &files, job)?;
    launcher(root, &paths)?;
    Ok(
        json!({"family":"fabric","launcherJar":"fabric-server-launch.jar","properties":SETTINGS,"libraries":paths}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> (Runtime, Value) {
        let rt = Runtime::new("1.21.1", "fabric", "0.20.1").unwrap();
        let row = json!({
            "id":"fabric-loader-0.20.1-1.21.1", "inheritsFrom":"1.21.1", "mainClass":KNOT,
            "libraries":[
                {"name":"org.ow2.asm:asm:9.10.1","url":MAVEN,"sha256":"1".repeat(64),"size":126151},
                {"name":"net.fabricmc:intermediary:1.21.1","url":MAVEN},
                {"name":"net.fabricmc:fabric-loader:0.20.1","url":MAVEN}
            ]
        });
        (rt, row)
    }

    #[test]
    fn plan_preserves_classpath_order_and_pins_each_requested_version() -> Result<()> {
        let (rt, row) = example();
        let mut lookups = vec![];
        let files = libraries(&rt, &row, |url| {
            lookups.push(url.to_owned());
            Ok("2".repeat(64))
        })?;
        assert_eq!(files.len(), 3);
        assert_eq!(
            files[0].0,
            "libraries/org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"
        );
        assert_eq!(files[0].1.size, Some(126151));
        assert_eq!(files[0].1.sha256, Some("1".repeat(64)));
        assert_eq!(lookups.len(), 2);
        assert!(lookups[0].ends_with("/intermediary/1.21.1/intermediary-1.21.1.jar.sha256"));
        assert!(lookups[1].ends_with("/fabric-loader/0.20.1/fabric-loader-0.20.1.jar.sha256"));
        assert!(files.iter().all(|(_, a)| a.digest().is_some()));
        Ok(())
    }

    #[test]
    fn no_intermediary_is_needed_when_the_profile_omits_mappings() -> Result<()> {
        let (mut rt, mut row) = example();
        rt.minecraft_version = "26.1.2".into();
        row["inheritsFrom"] = json!("26.1.2");
        row["id"] = json!("fabric-loader-0.20.1-26.1.2");
        row["libraries"].as_array_mut().unwrap().remove(1);
        assert_eq!(libraries(&rt, &row, |_| Ok("a".repeat(64)))?.len(), 2);
        Ok(())
    }

    #[test]
    fn unexpected_profile_data_or_bad_checksum_stops_the_install() {
        let (rt, row) = example();
        for (key, value) in [
            ("/id", "other"),
            ("/inheritsFrom", "1.20.4"),
            ("/mainClass", "other.Main"),
            ("/libraries/0/url", "https://github.com/"),
            ("/libraries/0/name", "org.asm:asm:9.4@zip"),
            ("/libraries/0/name", "net.fabricmc:intermediary:1.21.1"),
            ("/libraries/0/sha256", "invalid"),
            ("/libraries/1/name", "net.fabricmc:intermediary:1.20.4"),
            ("/libraries/2/name", "net.fabricmc:fabric-loader:0.17.0"),
            ("/libraries/2/name", "other:lib:1"),
        ] {
            let mut bad = row.clone();
            *bad.pointer_mut(key).unwrap() = json!(value);
            assert!(
                libraries(&rt, &bad, |_| Ok("a".repeat(64))).is_err(),
                "{key}: {value}"
            );
        }
        assert!(libraries(&rt, &row, |_| Ok("invalid".into())).is_err());
    }

    #[test]
    fn launch_jar_uses_the_managed_server_without_a_bootstrap_download() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = Root::open(sandbox.path())?;
        let paths = vec!["libraries/org/example/loader/0.20.1/fabric-loader-0.20.1.jar".to_owned()];
        launcher(&root, &paths)?;
        let jar = root.child("fabric-server-launch.jar")?;
        let manifest =
            String::from_utf8(archive::member(&jar, "META-INF/MANIFEST.MF", 4096)?.unwrap())?
                .replace("\r\n ", "");
        assert!(manifest.contains(&format!("Main-Class: {LAUNCHER}\r\n")));
        assert!(manifest.contains(&format!("Class-Path: {}\r\n", paths[0])));
        assert_eq!(
            archive::member(&jar, "fabric-server-launch.properties", 4096)?.unwrap(),
            format!("launch.mainClass={KNOT}\n").as_bytes()
        );
        assert_eq!(
            fs::read(root.child("fabric-server-launcher.properties")?)?,
            b"serverJar=server.jar\n"
        );
        Ok(())
    }
}
