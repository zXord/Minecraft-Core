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
