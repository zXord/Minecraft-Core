use minecraft_core::{
    profile::{Instance, Kind, Profile, Server},
    properties::Properties,
    storage::{Root, read_json, write_json},
};
use serde_json::{Value, json};
use std::fs;
use tempfile::tempdir;

#[test]
fn load_existing_store_select_server_rename_reorder_and_keep_unknown_fields() -> anyhow::Result<()>
{
    let dir = tempdir()?;
    let file = dir.path().join("config/minecraft-core-config.json");
    fs::create_dir(file.parent().unwrap())?;
    let server = dir.path().join("server");
    let other = dir.path().join("client");
    fs::create_dir(&server)?;
    fs::create_dir(&other)?;
    let original = json!({"lastServerPath":server,"appSettings":{"future":42,"minimizeToTray":true},"extra":{"a":1},"instances":[
        {"id":"b","type":"client","name":"Friends","path":other,"inviteSecret":"enc:opaque"},
        {"id":"a","type":"server","name":"My Server","path":server,"custom":true}
    ]});
    fs::write(&file, original.to_string())?;
    let mut profile = Profile::open(dir.path())?;
    assert_eq!(profile.data.selected().unwrap().name, "My Server");
    assert!(profile.data.settings.minimize_to_tray);
    assert!(Profile::open(dir.path()).is_err());
    profile.edit(|d| {
        d.rename("a", "New Name")?;
        d.reorder("a", 0)
    })?;
    let updated: Value = read_json(&file)?;
    assert_eq!(updated["instances"][0]["custom"], true);
    assert_eq!(updated["instances"][0]["name"], "New Name");
    assert_eq!(updated["instances"][1]["inviteSecret"], "enc:opaque");
    assert_eq!(updated["extra"], json!({"a":1}));
    assert_eq!(updated["appSettings"]["future"], 42);
    drop(profile);
    let mut profile = Profile::open(dir.path())?;
    profile.edit(|data| data.forget("a"))?;
    assert_eq!(profile.data.selected().unwrap().id, "b");
    assert!(server.is_dir());
    Ok(())
}

#[test]
fn stale_profile_is_not_published_and_bad_inputs_are_never_reset() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let mut p = Profile::open(dir.path())?;
    let file = dir.path().join("config/minecraft-core-config.json");
    let folder = dir.path().join("Minecraft");
    fs::create_dir(&folder)?;
    p.edit(|d| d.register(Instance::new(Kind::Server, "Game", &folder)?))?;
    let id = p.data.instances[0].id.clone();
    assert!(p.edit(|d| d.rename(&id, " \t")).is_err());
    fs::write(&file, b"{")?;
    assert!(p.edit(|d| d.rename(&id, "NO")).is_err());
    assert_eq!(p.data.instances[0].name, "Game");
    drop(p);
    assert!(Profile::open(dir.path()).is_err());
    assert_eq!(fs::read(&file)?, b"{");
    Ok(())
}

#[test]
fn server_changes_merge_unknown_fields_preserve_hidden_tls_and_check_revision() -> anyhow::Result<()>
{
    let temp = tempdir()?;
    let root = Root::open(temp.path())?;
    let file = temp.path().join(".minecraft-core.json");
    let legacy = json!({"version":"1.21.1","loader":"neo-forge","maxRam":6,"port":25577,"managementTls":{"cert":"private"},"contentRevision":15,"custom":true,"autoRestart":{"enabled":true,"test":1}});
    write_json(&file, &legacy)?;
    let mut server = Server::load(&root)?;
    assert_eq!(server.loader_name(), "neoforge");
    assert_eq!(server.management_port, 8080);
    assert_eq!(server.max_ram, 6);
    assert!(server.auto_restart.enabled);
    let mut stale = server.clone();
    server.max_ram = 8;
    server.save(&root)?;
    assert!(stale.save(&root).is_err());
    let saved: Value = read_json(&file)?;
    assert_eq!(saved["contentRevision"], 16);
    assert_eq!(saved["maxRam"], 8);
    assert_eq!(saved["managementTls"], legacy["managementTls"]);
    assert_eq!(saved["autoRestart"]["test"], 1);
    assert_eq!(saved["custom"], true);
    server.port = server.management_port;
    assert!(server.save(&root).is_err());
    Ok(())
}

#[test]
fn windows_paths_cannot_escape_or_alias_the_root() -> anyhow::Result<()> {
    let temp = tempdir()?;
    let root = Root::open(temp.path())?;
    for bad in [
        "",
        "/a",
        "..",
        "a/../b",
        "a/./b",
        "a//b",
        r"..\outside",
        r"Z:\evil",
        "C:abs",
        "x:y",
        "a.",
        "b /c",
        "/",
        "nul.txt",
        "con",
        "LPT1",
        "a/<b>",
        "x\nb",
    ] {
        assert!(root.child(bad).is_err(), "{bad:?}");
    }
    assert_eq!(
        root.child("config/Example Pack.toml")?,
        temp.path().join("config/Example Pack.toml")
    );
    let unrelated = tempdir()?;
    let src = unrelated.path().join("data");
    fs::write(&src, "preserve")?;
    fs::hard_link(&src, temp.path().join("evil"))?;
    assert!(root.child("evil").is_err());
    assert_eq!(fs::read_to_string(src)?, "preserve");
    Ok(())
}

#[test]
fn properties_overlay_preserves_latin1_crlf_and_replaces_duplicate_escaped_keys()
-> anyhow::Result<()> {
    let mut props=Properties::parse(b"# header\r\nmotd=Caf\xe9\r\nserver\\-port : 3\\\r\n 4\r\nserver-port=9\r\nworld\\u002dname=hello\r\n")?;
    assert_eq!(props.get("world-name"), Some("hello"));
    assert_eq!(props.get("server-port"), Some("9"));
    assert_eq!(props.get("motd"), Some("Café"));
    props.set("server-port", "25582")?;
    props.set("server-ip", "127.0.0.1")?;
    assert_eq!(props.bytes(),b"# header\r\nmotd=Caf\xe9\r\nserver-port=25582\r\nworld\\u002dname=hello\r\nserver-ip=127.0.0.1\r\n");
    assert!(props.set("motd", "line\nport=3").is_err());
    props.set("motd", "اهلا")?;
    assert_eq!(Properties::parse(&props.bytes())?.get("motd"), Some("اهلا"));
    Ok(())
}

#[test]
fn removing_files_requires_a_recognized_separate_instance_and_is_recoverable() -> anyhow::Result<()>
{
    let temp = tempdir()?;
    let base = Root::open(temp.path())?;
    let mut profile = Profile::open(base.dir("profile")?.path())?;
    let game = base.dir("game")?;
    let parent = Instance::new(Kind::Server, "Parent", game.path())?;
    profile.edit(|d| d.register(parent.clone()))?;
    assert!(profile.remove_with_files(&parent.id).is_err());
    Server::default().save(&game)?;
    let child = Instance::new(Kind::Client, "Child", game.dir("client")?.path())?;
    profile.edit(|d| d.register(child.clone()))?;
    assert!(profile.remove_with_files(&parent.id).is_err());
    profile.edit(|d| d.forget(&child.id))?;
    fs::write(game.child("keep.dat")?, b"recover")?;
    let path = profile.remove_with_files(&parent.id)?;
    assert!(profile.data.instances.is_empty());
    assert!(!game.path().try_exists()?);
    assert_eq!(fs::read(path.join("keep.dat"))?, b"recover");
    Ok(())
}

#[test]
fn diagnostic_logs_mask_secret_material_and_survive_reopen() -> anyhow::Result<()> {
    use minecraft_core::diagnostics::{Log, scrub};
    let tmp = tempdir()?;
    let profile = Root::open(tmp.path())?;
    for s in [
        "--accessToken SECRET",
        "authorization: SECRET",
        "https://host/#secret=SECRET",
        "sessionToken=SECRET",
        "access_token=SECRET",
        "dpapi:1:SECRET",
        "rcon.password=SECRET",
    ] {
        assert!(!scrub(s).contains("SECRET"));
    }
    let mut log = Log::open(&profile)?;
    log.push("Application ready", false)?;
    log.push("x-session-token: SECRET", true)?;
    drop(log);
    let log = Log::open(&profile)?;
    assert_eq!(log.entries().len(), 2);
    let path = tmp.path().join("diagnostics.log");
    log.export(&path)?;
    let text = fs::read_to_string(path)?;
    assert!(text.contains("Application ready") && !text.contains("SECRET"));
    Ok(())
}

#[test]
fn malformed_legacy_settings_are_only_replaced_on_save_with_a_byte_exact_copy() -> anyhow::Result<()>
{
    use minecraft_core::{mods, storage::sha256};
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let path = root.child(".minecraft-core.json")?;
    let invalid = b"{\"version\": \"1.21.1\", \"managedBy\":\xff";
    fs::write(&path, invalid)?;
    fs::write(root.child("server.properties")?, b"server-port=25595\n")?;
    let backup = root.child(&format!(
        ".minecraft-core.json.unreadable-{}",
        &sha256(&path)?[..12]
    ))?;
    let mut server = Server::load(&root)?;
    assert_eq!(server.port, 25595);
    assert_eq!(fs::read(&path)?, invalid);
    assert!(!backup.exists());
    fs::write(&backup, b"unrelated")?;
    assert!(server.save(&root).is_err());
    assert_eq!(fs::read(&path)?, invalid);
    assert_eq!(fs::read(&backup)?, b"unrelated");
    fs::remove_file(&backup)?;
    server.save(&root)?;
    assert_eq!(fs::read(&backup)?, invalid);
    assert_eq!(Server::load(&root)?.port, 25595);
    let dir = root.dir("minecraft-core-configs")?;
    let ignored = dir.child("ignored-mod-updates.json")?;
    fs::write(&ignored, b"broken")?;
    let suffix = sha256(&ignored)?;
    assert!(mods::ignored(&root)?.is_empty());
    mods::ignore(&root, "demo", Some(("release", "1.0")))?;
    assert_eq!(mods::ignored(&root)?["demo"]["ids"][0], "release");
    assert_eq!(
        fs::read(dir.child(&format!(
            "ignored-mod-updates.json.unreadable-{}",
            &suffix[..12]
        ))?)?,
        b"broken"
    );
    Ok(())
}

#[test]
fn malformed_managed_settings_fail_closed_and_valid_unsupported_fields_are_not_discarded()
-> anyhow::Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let path = root.child(".minecraft-core.json")?;
    fs::write(&path, br#"{"version":"1.21.1","port":{"invalid":true}}"#)?;
    assert!(Server::load(&root).is_err());
    fs::write(
        root.dir(".minecraft-core-state")?.child("modpack.json")?,
        b"{}",
    )?;
    fs::write(&path, b"damaged")?;
    assert!(Server::load(&root).is_err());
    assert_eq!(fs::read(&path)?, b"damaged");
    Ok(())
}

#[test]
fn a_brand_new_property_file_separates_every_setting_without_an_existing_line_ending()
-> anyhow::Result<()> {
    let mut doc = Properties::default();
    doc.network(25589, true)?;
    doc.set("online-mode", "true")?;
    let data = doc.bytes();
    assert_eq!(
        data,
        b"online-mode=true\nserver-ip=127.0.0.1\nserver-port=25589\n"
    );
    assert_eq!(Properties::parse(&data)?.get("server-port"), Some("25589"));
    Ok(())
}

#[test]
fn ignored_releases_round_trip_with_the_reference_file_name_and_version_sets() -> anyhow::Result<()>
{
    use minecraft_core::mods;
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let dir = root.dir("minecraft-core-configs")?;
    let path = dir.child("ignored-mod-updates.json")?;
    let file = "My mod 1.0.0.jar";
    fs::write(&path,br#"{"My mod 1.0.0.jar":{"ids":["v1"],"vers":["1.1.0"],"future":7},"other.jar":{"ids":["x"],"vers":[]}}"#)?;
    let initial = mods::ignored(&root)?;
    assert!(mods::ignored_update(&initial, file, "v1", "2.3.4"));
    assert!(mods::ignored_update(&initial, file, "v2", " V1.1.0 "));
    assert!(!mods::ignored_update(&initial, file, "v2", "1.2.0"));
    assert!(!mods::ignored_update(&initial, "other.jar", "v1", "1.1.0"));
    for _ in 0..2 {
        mods::ignore(&root, file, Some(("v2", "V1.2.0")))?;
    }
    let updated = mods::ignored(&root)?;
    assert_eq!(
        updated[file],
        serde_json::json!({"ids":["v1","v2"],"vers":["1.1.0","V1.2.0","1.2.0"],"future":7})
    );
    assert!(mods::ignored_update(&updated, file, "v3", "1.2.0"));
    mods::ignore(&root, file, None)?;
    let cleared = mods::ignored(&root)?;
    assert!(!cleared.contains_key(file));
    assert_eq!(cleared["other.jar"], initial["other.jar"]);
    Ok(())
}

#[test]
fn failed_client_rename_leaves_both_records_unchanged() -> anyhow::Result<()> {
    let tmp = tempdir()?;
    let client = Root::create(&tmp.path().join("client"))?;
    let mut profile = Profile::open(&tmp.path().join("profile"))?;
    let instance = Instance::new(Kind::Client, "Original", client.path())?;
    let id = instance.id.clone();
    profile.edit(|data| data.register(instance))?;
    let path = client.child("client-config.json")?;
    let file = profile.root.child("config/minecraft-core-config.json")?;
    let before = fs::read(&file)?;
    fs::write(&path, "bad data")?;
    assert!(profile.rename_instance(&id, "New").is_err());
    assert_eq!(fs::read(&file)?, before);
    assert_eq!(fs::read(&path)?, b"bad data");
    write_json(&path, &json!({"clientName":"Original","custom":true}))?;
    let other = fs::read(&path)?;
    fs::write(&file, b"{}")?;
    assert!(profile.rename_instance(&id, "New").is_err());
    assert_eq!(fs::read(&path)?, other);
    assert_eq!(fs::read(&file)?, b"{}");
    assert_eq!(profile.data.instances[0].name, "Original");
    Ok(())
}

#[test]
fn ignored_updates_survive_empty_truncated_and_bom_prefixed_settings() -> anyhow::Result<()> {
    use minecraft_core::mods;
    for bytes in [
        b"".as_slice(),
        br#"{"old.jar":{"ids":["abc"]"#,
        b"\xef\xbb\xbf{\"old.jar\":{\"ids\":[\"abc\"],\"vers\":[]}}",
    ] {
        let tmp = tempdir()?;
        let root = Root::open(tmp.path())?;
        let settings = root.dir("minecraft-core-configs")?;
        let path = settings.child("ignored-mod-updates.json")?;
        fs::write(&path, bytes)?;
        let bom = bytes.starts_with(b"\xef\xbb\xbf");
        assert_eq!(mods::ignored(&root)?.contains_key("old.jar"), bom);
        assert_eq!(fs::read(&path)?, bytes, "A normal read changed settings");
        mods::ignore(&root, "new.jar", Some(("v2", "2.0")))?;
        let other = Root::open(tmp.path())?;
        let restored = mods::ignored(&other)?;
        assert!(mods::ignored_update(&restored, "new.jar", "v2", "2.0"));
        assert_eq!(
            mods::ignored_update(&restored, "old.jar", "abc", "1.0"),
            bom
        );
        let mut recovered = Vec::new();
        for entry in fs::read_dir(settings.path())? {
            let entry = entry?;
            if entry.path() != path {
                assert!(
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("ignored-mod-updates.json.unreadable-")
                );
                recovered.push(fs::read(entry.path())?);
            }
        }
        if !bytes.is_empty() && !bom {
            assert_eq!(recovered, vec![bytes.to_vec()]);
        } else {
            assert!(recovered.is_empty());
        }
    }
    Ok(())
}
