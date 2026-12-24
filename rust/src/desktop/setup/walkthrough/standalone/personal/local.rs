use super::*;
use crate::{
    mods::Edit,
    packs::{personal::Personal, remote},
};
use sha2::Digest;
use zip::{ZipWriter, write::SimpleFileOptions};

#[test]
fn personal_multimc_keeps_content_but_ignores_other_launcher_commands() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    let path = base.child("import.zip")?;
    let mut zip = ZipWriter::new(fs::File::create(&path)?);
    let o = SimpleFileOptions::default();
    zip.start_file("mmc-pack.json", o)?;
    serde_json::to_writer(
        &mut zip,
        &json!({"formatVersion":1,"components":[
            {"uid":"net.minecraft","version":"1.20.1"},
            {"uid":"net.minecraftforge","version":"47.4.0"},
            {"uid":"org.lwjgl3","version":"3.3.1","dependencyOnly":true}
        ]}),
    )?;
    zip.start_file("instance.cfg", o)?;
    zip.write_all(b"name=Sky Islands\r\nOverrideCommands=true\r\nPreLaunchCommand=ignored-command\r\nMaxMemAlloc=99999")?;
    zip.start_file(".minecraft/mods/sky.jar", o)?;
    zip.write_all(&density::jar(1)?)?;
    zip.start_file(".minecraft/servers.dat", o)?;
    zip.write_all(b"do not install")?;
    let mut texture = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    texture.start_file("pack.mcmeta", o)?;
    texture.write_all(br#"{"pack":{"pack_format":15,"description":"Sky"}}"#)?;
    let data = texture.finish()?.into_inner();
    for folder in ["resourcepacks", "shaderpacks"] {
        zip.start_file(format!(".minecraft/{folder}/sky.zip"), o)?;
        zip.write_all(&data)?;
    }
    drop(zip.finish()?);
    w.drop_file(path);
    w.expect("Sky Islands");
    w.click("Install modpack");
    no_host(&w);
    let root = w.app.root()?;
    let cfg = crate::control::Client::load(&root)?;
    let rt = cfg.local_runtime(w.app.selected()?)?;
    assert_eq!(rt.loader_family, "forge");
    assert_eq!(rt.loader_version, "47.4.0");
    assert_eq!(cfg.personal_pack.unwrap().lwjgl.as_deref(), Some("3.3.1"));
    assert_eq!(cfg.max_memory, crate::control::Client::default().max_memory);
    assert!(!fs::read_to_string(root.child(CLIENT_CONFIG)?)?.contains("ignored-command"));
    for skip in ["mmc-pack.json", "instance.cfg", "servers.dat"] {
        assert!(!root.child(skip)?.exists());
    }
    let job = Job::default();
    let store = Store::new(&root, Kind::Client);
    let replacement = base.child("new.zip")?;
    fs::write(&replacement, data)?;
    for loc in [Location::Resources, Location::Shaders] {
        let installed = store.list(loc, &job)?;
        assert_eq!(installed.len(), 1);
        assert!(!installed[0].managed);
        store.edit(&installed[0], Edit::Delete, &job)?;
        store.import_files(&[loc], std::slice::from_ref(&replacement), &job)?;
        let after = store.list(loc, &job)?;
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].file, "new.zip");
    }
    assert_eq!(store.list(Location::Mods, &job)?.len(), 1);
    Ok(())
}

#[test]
fn personal_pack_optional_selected_only_and_no_server_payload() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    let path = base.child("optional.mrpack")?;
    let mut zip = ZipWriter::new(fs::File::create(&path)?);
    let o = SimpleFileOptions::default();
    let extra = density::jar(2)?;
    let sha512 = hex::encode(sha2::Sha512::digest(&extra));
    let sha1 = hex::encode(sha1::Sha1::digest(&extra));
    let cached = w.app.profile.root.dir("cache/objects")?;
    fs::write(cached.child(&sha512)?, &extra)?;
    let file = |name: &str, client: &str| {
        json!({
            "path":name, "fileSize":extra.len(), "env":{"client":client, "server":"required"},
            "hashes":{"sha1":sha1,"sha512":sha512},
            "downloads":["https://cdn.modrinth.com/test-fixture.jar"]
        })
    };
    zip.start_file("modrinth.index.json", o)?;
    serde_json::to_writer(
        &mut zip,
        &json!({
            "formatVersion":1,"game":"minecraft","name":"Choices","versionId":"v2",
            "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.5"},
            "files":[file("mods/trails.jar","optional"), file("mods/mountains.jar","optional"),
                file("mods/host.jar","unsupported"),file("servers.dat","optional")]
        }),
    )?;
    drop(zip.finish()?);
    w.drop_file(path);
    w.expect("Choose at least one optional file.");
    w.click("Optional files  ·  0 of 2");
    w.click("mods/trails.jar");
    w.click("Optional files  ·  1 of 2");
    w.click("Install modpack");
    let root = w.app.root()?;
    assert_eq!(fs::read(root.child("mods/trails.jar")?)?, extra);
    for name in ["mods/mountains.jar", "mods/host.jar", "servers.dat"] {
        assert!(!root.child(name)?.exists());
    }
    Ok(())
}

#[test]
fn personal_pack_github_file_without_a_digest_needs_consent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.app.fixture_personal_pack("solo-pack-github")?;
    let mut selected = remote::local_for(&archive(&base)?, Kind::Client, &Job::default())?;
    selected.source.identity = remote::Identity::Github {
        repository_id: "123".into(),
        github_owner: "sample".into(),
        github_repo: "example".into(),
        release_id: "341".into(),
        selected_asset_ids: vec!["51".into()],
        artifact_set_digest: "ab".repeat(32),
    };
    w.app.choose_personal(selected)?;
    w.size = egui::vec2(778., 544.);
    w.settle();
    let trust = "I trust this GitHub file without a published checksum";
    w.expect(trust);
    let target = w.app.setup.destination()?;
    w.click("Install modpack");
    assert!(!target.exists());
    w.click(trust);
    w.click("Install modpack");
    assert_eq!(w.app.selected()?.path, target);
    no_host(&w);
    Ok(())
}

#[test]
fn personal_pack_stop_during_extraction_discards_only_staging() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let web = crate::net::Web::new(&base.dir("launcher")?)?;
    let path = base.child("many.mrpack")?;
    let mut zip = ZipWriter::new(fs::File::create(&path)?);
    let o = SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", o)?;
    serde_json::to_writer(
        &mut zip,
        &json!({
            "formatVersion":1,"game":"minecraft","name":"Large","versionId":"v2",
            "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.5"},"files":[]
        }),
    )?;
    for i in 0..1400 {
        zip.start_file(format!("overrides/config/{i}.txt"), o)?;
        zip.write_all(b"config")?;
    }
    drop(zip.finish()?);
    let job = Job::default();
    let pack = Personal::new(remote::local_for(&path, Kind::Client, &job)?)?;
    let clients = base.dir("clients")?;
    let sibling = clients.child("previous.txt")?;
    fs::write(&sibling, "kept")?;
    let target = clients.child("New profile")?;
    std::thread::scope(|scope| -> Result<()> {
        let install = scope.spawn(|| pack.install(&web, &target, &[], 4., &job));
        while !install.is_finished() {
            let progress = job.progress();
            if progress.label == "Extracting files" && progress.completed > 0 {
                assert!(job.request_cancel());
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(install.join().unwrap().is_err());
        assert!(job.check().is_err());
        Ok(())
    })?;
    assert!(!target.exists());
    assert_eq!(fs::read_dir(clients.path())?.count(), 1);
    assert_eq!(fs::read_to_string(sibling)?, "kept");
    Ok(())
}
