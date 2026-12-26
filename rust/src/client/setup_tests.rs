//! A cold client folder with runtime downloads available in the verified cache.
//! After any failed group, the same client must still be able to retry.
use super::*;
use sha1::{Digest, Sha1};

fn cached(cache: &Root, bytes: &[u8]) -> Result<String> {
    let digest = hex::encode(Sha1::digest(bytes));
    fs::write(cache.child(&digest)?, bytes)?;
    Ok(digest)
}

#[test]
fn imported_loader_needs_its_own_libraries_before_play() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let rt = Runtime::new("26.1.2", "fabric", "0.19.3")?;
    let base = root.dir("versions/26.1.2")?;
    fs::write(base.child("26.1.2.jar")?, b"game")?;
    let cache = root.dir("profile/cache/objects")?;
    let index = br#"{"objects":{}}"#;
    fs::write(root.dir("assets/indexes")?.child("30.json")?, index)?;
    write_json(
        &base.child("26.1.2.json")?,
        &json!({
            "id":"26.1.2",
            "downloads":{"client":{"url":"https://piston-data.mojang.com/game.jar","sha1":cached(&cache,b"game")?,"size":4}},
            "assetIndex":{"id":"30","url":"https://piston-meta.mojang.com/30.json","sha1":cached(&cache,index)?},
            "libraries":[
                {"name":"org.ow2.asm:asm:9.9"},
                {"name":"test:mac-only:1","rules":[{"action":"allow","os":{"name":"osx"}}]}
            ]
        }),
    )?;
    let id = "26.1.2-fabric0.19.3";
    write_json(
        &root
            .dir(&format!("versions/{id}"))?
            .child(&format!("{id}.json"))?,
        &json!({
            "id":id,"inheritsFrom":"26.1.2","libraries":[
                {"name":"org.ow2.asm:asm:9.10.1","url":"https://maven.fabricmc.net/","size":3,"sha1":cached(&cache,b"asm")?},
                {"name":"net.fabricmc:fabric-loader:0.19.3","url":"https://maven.fabricmc.net/"}
            ]
        }),
    )?;
    let old = root
        .dir("libraries/org/ow2/asm/asm/9.9")?
        .child("asm-9.9.jar")?;
    fs::write(&old, b"old")?;
    let version = resolved(&root, id)?;
    let job = Job::observed();
    let err = args(&root, &version, &crate::auth::test_account().login, 2, None).unwrap_err();
    assert!(err.to_string().contains("asm-9.10.1.jar"));
    assert!(
        installed(&root, &rt)?.is_none(),
        "a missing classpath entry must prevent Ready"
    );
    let report = check_files(&root, &rt, &job)?;
    assert!(
        !report.incomplete && report.missing.len() == 2,
        "{report:?}"
    );
    assert!(report.missing[0].ends_with("asm-9.10.1.jar"));
    let loader = root
        .dir("libraries/net/fabricmc/fabric-loader/0.19.3")?
        .child("fabric-loader-0.19.3.jar")?;
    fs::write(&loader, b"loader")?;
    let web = Web::new(&root.dir("profile")?)?;
    download_libraries(&root, &version, &web, &job)?;
    assert_eq!(installed(&root, &rt)?.as_deref(), Some(id));
    assert!(check_files(&root, &rt, &job)?.ready());
    assert_eq!(fs::read(&old)?, b"old");
    assert_eq!(job.traffic().received, 0);
    fs::remove_file(old)?;
    assert!(
        installed(&root, &rt)?.is_some(),
        "the child overrides the old module"
    );
    fs::write(root.child(&report.missing[0])?, b"x")?;
    assert!(installed(&root, &rt)?.is_none(), "truncated library");
    download_libraries(&root, &version, &web, &job)?;
    fs::write(&loader, b"")?;
    assert!(
        installed(&root, &rt)?.is_none(),
        "empty file without an expected size"
    );
    fs::write(loader, b"loader")?;
    fs::remove_file(root.child("assets/indexes/30.json")?)?;
    assert!(installed(&root, &rt)?.is_none(), "missing asset index");
    fs::write(root.child("assets/indexes/30.json")?, index)?;
    fs::remove_file(base.child("26.1.2.jar")?)?;
    assert_eq!(inspect_installation(&root, &rt)?.0, GameFiles::Repair);
    assert_eq!(
        check_files(&root, &rt, &job)?.missing,
        ["versions/26.1.2/26.1.2.jar"]
    );
    Ok(())
}

#[test]
#[ignore = "Installs an official Fabric client in a temporary folder, then repairs an imported layout"]
fn repair_imported_fabric_from_official_metadata() -> Result<()> {
    use std::time::Instant;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let game = base.dir("game")?;
    let profile = base.dir("launcher")?;
    let web = Web::new(&profile)?;
    let rt = Runtime::new("26.1.2", "fabric", "0.19.3")?;
    let official = install(&game, &rt, &web, &Job::default())?;
    let path = game.child(&format!("versions/{official}/{official}.json"))?;
    let mut legacy: Value = read_json(&path)?;
    let old = "26.1.2-fabric0.19.3";
    legacy["id"] = json!(old);
    let old_json = game
        .dir(&format!("versions/{old}"))?
        .child(&format!("{old}.json"))?;
    write_json(&old_json, &legacy)?;
    fs::remove_file(path)?;
    fs::remove_file(game.child(COMPLETE)?)?;
    let mods = game.dir("mods")?.child("personal.jar")?;
    let world = game.dir("saves/world")?.child("level.dat")?;
    for f in [&mods, &world] {
        fs::write(f, b"unchanged")?;
    }
    let libs = libraries(&legacy)?;
    for lib in &libs {
        fs::remove_file(game.child(&lib.path)?)?;
        if let Some(digest) = lib.download.as_ref().and_then(Artifact::digest) {
            let from_cache = profile.child(&format!("cache/objects/{digest}"))?;
            if from_cache.is_file() {
                fs::remove_file(from_cache)?;
            }
        }
    }
    assert_eq!(inspect_installation(&game, &rt)?.0, GameFiles::Repair);
    let missing = check_files(&game, &rt, &Job::default())?;
    assert_eq!(missing.missing.len(), libs.len());
    assert!(
        missing
            .missing
            .iter()
            .any(|p| p.ends_with("asm-9.10.1.jar"))
    );
    let job = Job::observed();
    let start = Instant::now();
    assert_eq!(install(&game, &rt, &web, &job)?, official);
    println!(
        "Restored {} libraries in {:?}, received {} bytes",
        libs.len(),
        start.elapsed(),
        job.traffic().received
    );
    let start = Instant::now();
    assert_eq!(installed(&game, &rt)?.as_ref(), Some(&official));
    println!("Ready preflight took {:?}", start.elapsed());
    let verified = check_files(&game, &rt, &job)?;
    assert!(verified.ready(), "{verified:?}");
    let version = resolved(&game, &official)?;
    let argv = args(&game, &version, &crate::auth::test_account().login, 2, None)?;
    assert!(argv.iter().any(|a| a.contains("asm-9.10.1.jar")));
    assert!(argv.iter().any(|a| a.contains("fabric-loader-0.19.3.jar")));
    assert_eq!(read_json::<Value>(&old_json)?, legacy);
    for f in [&mods, &world] {
        assert_eq!(fs::read(f)?, b"unchanged");
    }
    println!(
        "Verified {} files and prepared the launch arguments",
        verified.checked
    );
    Ok(())
}

#[test]
fn an_incomplete_group_never_publishes_a_runtime_and_can_be_retried() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let game = root.dir("game")?;
    let profile = root.dir("profile")?;
    let web = Web::new(&profile)?;
    let cache = profile.dir("cache/objects")?;
    let java = root.dir("shared/java/java-21")?;
    fs::write(java.child("release")?, "JAVA_VERSION=\"21.0.1\"\n")?;
    let exe = java.dir("bin")?.child("java.exe")?;
    fs::write(&exe, b"unused fixture")?;
    let shared = root.dir("shared")?;
    let sound = cached(&cache, b"sound")?;
    let index = cached(
        &cache,
        &serde_json::to_vec(&json!({
            "objects":{"demo.ogg":{"hash":sound,"size":5}}
        }))?,
    )?;
    let client = cached(&cache, b"game")?;
    let library = cached(&cache, b"lib")?;
    let rt = Runtime::new("1.21.1", "vanilla", "1.21.1")?;
    let manifest = json!({
        "id":"1.21.1",
        "downloads":{"client":{"url":"https://piston-data.mojang.com/game.jar","sha1":client,"size":4}},
        "libraries":[{"name":"org.example:demo:1","downloads":{"artifact":{"path":"demo.jar","url":"https://libraries.minecraft.net/demo.jar","sha1":library,"size":3}}}],
        "assetIndex":{"id":"17","url":"https://piston-meta.mojang.com/17.json","sha1":index}
    });
    let job = Job::observed();
    let run = |data: &Value| install_files(&game, &rt, &web, &job, &shared, data);
    let mut broken = manifest.clone();
    broken["assetIndex"]["id"] = json!("../invalid");
    assert!(run(&broken).is_err());
    assert!(!game.child(COMPLETE)?.exists());
    job.check()?;
    broken = manifest.clone();
    broken["libraries"][0]["downloads"]["artifact"]["path"] = json!("../../escape.jar");
    assert!(run(&broken).is_err());
    assert!(!root.child("escape.jar")?.exists());
    assert!(!game.child(COMPLETE)?.exists());
    job.check()?;
    broken = manifest.clone();
    broken["downloads"]["client"]["sha1"] = Value::Null;
    assert!(run(&broken).is_err());
    assert!(!game.child(COMPLETE)?.exists());
    job.check()?;
    let (id, installed_java) = run(&manifest)?;
    assert_eq!(id, "1.21.1");
    assert_eq!(installed_java, exe);
    assert!(game.child(COMPLETE)?.is_file());
    let report = check_files(&game, &rt, &job)?;
    assert!(report.ready());
    assert_eq!(report.checked, 4);
    assert_eq!(job.traffic().received, 0);
    assert_eq!(job.traffic().files, None);
    Ok(())
}
