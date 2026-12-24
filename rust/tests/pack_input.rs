use anyhow::Result;
use minecraft_core::{
    job::Job,
    net::Web,
    packs::input::{self, Format},
    profile::Kind,
    runtime::Runtime,
    storage::Root,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

fn zip(path: &Path, files: &[(&str, &str)]) -> Result<()> {
    let mut z = zip::ZipWriter::new(File::create(path)?);
    for (name, body) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default())?;
        z.write_all(body.as_bytes())?;
    }
    z.finish()?;
    Ok(())
}
fn index() -> Value {
    let file = json!({"path":"mods/optional.jar","fileSize":8,"env":{"client":"unsupported","server":"optional"},
        "hashes":{"sha1":"ab".repeat(20),"sha512":"cd".repeat(64)},"downloads":["https://cdn.modrinth.com/example.jar"]});
    json!({"formatVersion":1,"game":"minecraft","name":"Example","versionId":"1.0",
        "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.5"},"files":[file]})
}
#[test]
fn mrpack_applies_side_and_layer_rules_without_downloading_unselected_entries() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let p = tmp.path().join("example.mrpack");
    zip(
        &p,
        &[
            ("modrinth.index.json", &index().to_string()),
            ("overrides/config/mod.json", "base"),
            ("server-overrides/config/mod.json", "host"),
            ("client-overrides/config/mod.json", "client"),
            ("client-overrides/options.txt", "user"),
        ],
    )?;
    let job = Job::default();
    let profile = Root::create(&tmp.path().join("profile"))?;
    let web = Web::new(&profile)?;
    let server = input::inspect(&p, Kind::Server, &job)?;
    assert_eq!(server.format, Format::Mrpack);
    assert_eq!(server.runtime.as_ref().unwrap().loader_family, "fabric");
    assert_eq!(server.optional.len(), 1);
    assert_eq!(server.optional[0].id.len(), 57);
    let out = Root::create(&tmp.path().join("out"))?;
    assert!(
        server
            .materialize(&web, &out, &["not-a-choice".into()], &job)
            .is_err()
    );
    server.materialize(&web, &out, &[], &job)?;
    assert_eq!(fs::read(out.child("config/mod.json")?)?, b"host");
    assert!(!out.child("options.txt")?.exists() && !out.child("mods/optional.jar")?.exists());
    let client = input::inspect(&p, Kind::Client, &job)?;
    assert!(client.optional.is_empty());
    let game = Root::create(&tmp.path().join("game"))?;
    client.materialize(&web, &game, &[], &job)?;
    assert_eq!(fs::read(game.child("config/mod.json")?)?, b"client");
    assert!(game.child("options.txt")?.is_file());
    Ok(())
}
#[test]
fn bundled_tutorial_world_keeps_its_contents_without_installing_a_session_lock() -> Result<()> {
    for template in [
        "config/yosbr/saves/Tutorial World v4 (1.8)",
        "config/example-mod/saves/My bundled world",
    ] {
        check_tutorial_save(template)?;
    }
    Ok(())
}

fn check_tutorial_save(template: &str) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let archive = tmp.path().join("tutorial.mrpack");
    let index = index().to_string();
    let job = Job::default();
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let lock = format!("{template}/session.lock");
    let level = format!("{template}/level.dat");
    let snowman = "\u{2603}";
    zip(
        &archive,
        &[
            ("modrinth.index.json", &index),
            (&format!("overrides/{level}"), "tutorial"),
            (&format!("overrides/{lock}"), snowman),
        ],
    )?;
    for side in [Kind::Server, Kind::Client] {
        let pack = input::inspect(&archive, side, &job)?;
        assert_eq!(pack.skipped, [lock.as_str()]);
        let out = root.dir(&format!("{side:?}"))?;
        pack.materialize(&web, &out, &[], &job)?;
        assert_eq!(fs::read(out.child(&level)?)?, b"tutorial");
        assert!(!out.child(&lock)?.exists());
    }
    let multi = tmp.path().join("tutorial.zip");
    let mmc = json!({"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]});
    zip(
        &multi,
        &[
            ("mmc-pack.json", &mmc.to_string()),
            ("instance.cfg", ""),
            (&format!(".minecraft/{level}"), "tutorial"),
            (&format!(".minecraft/{lock}"), snowman),
        ],
    )?;
    let client = input::inspect(&multi, Kind::Client, &job)?;
    assert_eq!(client.skipped, [lock.as_str()]);
    assert_eq!(client.files(), [level.as_str()]);
    // A live save, unrelated lock, unrecognized contents, or missing
    // level.dat must still fail. No lock becomes an owned pack file.
    for (name, body) in [
        ("world/session.lock", snowman),
        ("saves/Example/session.lock", snowman),
        ("config/yosbr/saves/Another/session.lock", snowman),
        ("config/yosbr/saves/Tutorial/subdir/session.lock", snowman),
        ("config/session.lock", snowman),
        (lock.as_str(), "bad"),
        (lock.as_str(), "toolong"),
    ] {
        zip(
            &archive,
            &[
                ("modrinth.index.json", &index),
                (&format!("overrides/{level}"), "tutorial"),
                (&format!("overrides/{name}"), body),
            ],
        )?;
        for side in [Kind::Server, Kind::Client] {
            assert!(input::inspect(&archive, side, &job).is_err(), "{name}");
        }
    }
    Ok(())
}

#[test]
fn refuses_unsafe_pack_targets_conflicting_loaders_and_invalid_sources() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let p = tmp.path().join("example.mrpack");
    let job = Job::default();
    for name in [
        "saves/user/level.dat",
        "versions/game.jar",
        "auth.json",
        "config/../outside",
        "AUX.txt",
        ".minecraft-core-client-pack.json",
        "native/evil.dll",
    ] {
        zip(
            &p,
            &[
                ("modrinth.index.json", &index().to_string()),
                (&format!("overrides/{name}"), "bad"),
            ],
        )?;
        assert!(input::inspect(&p, Kind::Client, &job).is_err(), "{name}");
    }
    for name in [
        "eula.txt",
        "server.jar",
        "libraries/tool.jar",
        "ops.json",
        "auth.json",
        ".minecraft-core.json",
        "../file",
    ] {
        zip(
            &p,
            &[
                ("modrinth.index.json", &index().to_string()),
                (&format!("overrides/{name}"), "bad"),
            ],
        )?;
        assert!(input::inspect(&p, Kind::Server, &job).is_err(), "{name}");
    }
    for (pointer, bad) in [
        ("/dependencies/forge", json!("0.2")),
        ("/files/0/hashes/sha512", json!("invalid")),
        ("/files/0/downloads", json!(["https://localhost/file"])),
        ("/files/0/path", json!("../bad.jar")),
    ] {
        let mut value = index();
        if pointer == "/dependencies/forge" {
            value["dependencies"]["forge"] = bad;
        } else {
            *value.pointer_mut(pointer).unwrap() = bad;
        }
        zip(&p, &[("modrinth.index.json", &value.to_string())])?;
        assert!(input::inspect(&p, Kind::Server, &job).is_err(), "{pointer}");
    }
    Ok(())
}
#[test]
fn multimc_reads_the_runtime_and_only_the_minecraft_payload() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let p = tmp.path().join("client.zip");
    let mmc = json!({"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.20.1"},
        {"uid":"net.minecraftforge","version":"47.4.0"},{"uid":"org.lwjgl3","version":"3.3.1","dependencyOnly":true}]});
    zip(
        &p,
        &[
            ("mmc-pack.json", &mmc.to_string()),
            ("instance.cfg", "OverrideCommands=true"),
            ("flame/manifest.json", "{}"),
            (".minecraft/mods/foo.jar", "mod"),
            (".minecraft/options.txt", "seed"),
        ],
    )?;
    let job = Job::default();
    let client = input::inspect(&p, Kind::Client, &job)?;
    assert_eq!(client.format, Format::MultiMc);
    assert_eq!(
        client.runtime,
        Some(Runtime::new("1.20.1", "forge", "47.4.0")?)
    );
    assert_eq!(client.lwjgl.as_deref(), Some("3.3.1"));
    assert_eq!(client.files(), ["mods/foo.jar", "options.txt"]);
    assert!(input::inspect(&p, Kind::Server, &job).is_err());
    zip(
        &p,
        &[
            ("mmc-pack.json", &mmc.to_string()),
            ("instance.cfg", ""),
            (".minecraft/mods/foo.jar", "mod"),
            ("patches/tool.json", "{}"),
        ],
    )?;
    assert!(input::inspect(&p, Kind::Client, &job).is_err());
    Ok(())
}
#[test]
fn server_archive_strips_one_folder_and_filters_launchers_and_scripts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let p = tmp.path().join("server.zip");
    zip(
        &p,
        &[
            ("Host/start.bat", "never execute"),
            ("Host/forge-1.20.1-47.2.0-installer.jar", "no"),
            ("Host/server.properties", "motd=example"),
            ("Host/mods/content.jar", "mod"),
            ("Host/config/a.yml", ""),
            ("Host/eula.txt", "eula=true"),
        ],
    )?;
    let server = input::inspect(&p, Kind::Server, &Job::default())?;
    assert_eq!(server.format, Format::Server);
    assert_eq!(
        server.files(),
        ["config/a.yml", "mods/content.jar", "server.properties"]
    );
    assert_eq!(
        server.runtime,
        Some(Runtime::new("1.20.1", "forge", "47.2.0")?)
    );
    assert_eq!(server.skipped.len(), 3);
    Ok(())
}

#[test]
fn extracts_reviewed_rar4_rar5_and_multipart_fixtures_with_missing_volume_rejection() -> Result<()>
{
    use minecraft_core::packs::rar;
    let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("tests/fixtures/archives");
    for names in [
        vec!["rar4.rar"],
        vec!["rar5.rar"],
        vec![
            "multipart.part0001.rar",
            "multipart.part0002.rar",
            "multipart.part0003.rar",
        ],
        vec![
            "rar5-multipart.part01.rar",
            "rar5-multipart.part02.rar",
            "rar5-multipart.part03.rar",
            "rar5-multipart.part04.rar",
        ],
    ] {
        let tmp = tempfile::tempdir()?;
        let first = tmp.path().join(names[0]);
        fs::copy(examples.join(names[0]), &first)?;
        if names.len() > 1 {
            let bad = Root::create(&tmp.path().join("incomplete"))?;
            assert!(rar::extract(&first, &bad, &Job::default()).is_err());
            assert!(!bad.path().read_dir()?.any(|r| r.is_ok()));
        }
        for name in names.iter().skip(1) {
            fs::copy(examples.join(name), tmp.path().join(name))?;
        }
        let target = Root::create(&tmp.path().join("out"))?;
        let files = rar::extract(&first, &target, &Job::default())?;
        assert!(!files.is_empty());
        for file in files {
            assert!(target.child(&file)?.is_file());
        }
        assert!(rar::extract(&first, &target, &Job::default()).is_err());
    }
    Ok(())
}

#[test]
fn guided_archive_review_reuses_the_inspected_bytes_and_never_merges_server_roots() -> Result<()> {
    use minecraft_core::packs::remote;
    let tmp = tempfile::tempdir()?;
    let zipfile = tmp.path().join("servers.zip");
    zip(
        &zipfile,
        &[
            ("Readme.md", "info"),
            ("Demo/Server A/mods/a.jar", "first"),
            ("Demo/Server B/config/b.txt", "second"),
        ],
    )?;
    let job = Job::default();
    let selected = remote::local(&zipfile, &job)?;
    assert!(selected.bundle.needs_root());
    assert_eq!(selected.bundle.roots, ["Demo/Server A", "Demo/Server B"]);
    assert!(input::inspect(&zipfile, Kind::Server, &job).is_err());
    assert!(selected.choose_root("Demo/Server C", &job).is_err());
    assert!(selected.choose_root("Demo/../Server A", &job).is_err());
    let dest = Root::create(&tmp.path().join("out"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    assert!(selected.bundle.materialize(&web, &dest, &[], &job).is_err());
    std::fs::write(&zipfile, "file changed after inspection")?;
    let root = selected.choose_root("Demo/Server A", &job)?;
    assert!(!root.bundle.needs_root());
    assert_eq!(root.bundle.files(), ["mods/a.jar"]);
    root.bundle.materialize(&web, &dest, &[], &job)?;
    assert_eq!(std::fs::read_to_string(dest.child("mods/a.jar")?)?, "first");
    assert!(!dest.child("config/b.txt")?.exists());
    assert_eq!(
        selected.choose_root("Demo/Server B", &job)?.bundle.files(),
        ["config/b.txt"]
    );
    Ok(())
}
