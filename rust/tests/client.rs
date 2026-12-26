use anyhow::Result;
use minecraft_core::{
    auth::Login,
    client::{self, Target},
    job::Job,
    net::Web,
    runtime::Runtime,
    storage::{Root, write_json},
};
use serde_json::json;
use std::{collections::HashMap, fs, path::Path};
use tempfile::tempdir;

#[test]
fn windows_rules_obey_order_architecture_and_quick_play_features() {
    assert!(client::allowed(&json!({}), false));
    assert!(!client::allowed(
        &json!({"rules":[{"action":"allow","os":{"name":"osx"}}]}),
        false
    ));
    assert!(!client::allowed(
        &json!({"rules":[{"action":"allow","os":{"arch":"x86"}}]}),
        false
    ));
    let rules = json!({"rules":[{"action":"allow"},{"action":"disallow","os":{"name":"windows"}}]});
    assert!(!client::allowed(&rules, false));
    let quick = json!({"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}]});
    assert!(!client::allowed(&quick, false));
    assert!(client::allowed(&quick, true));
}

#[test]
fn child_overrides_matching_maven_module_without_dropping_parent_arguments_or_natives() -> Result<()>
{
    let parent = json!({"libraries":[{"name":"a:b:1"},{"name":"a:b:1:natives-windows"},{"name":"c:d:1"}],"arguments":{"jvm":["base"],"game":["--one"]},"mainClass":"base","assets":"17"});
    let child = json!({"libraries":[{"name":"a:b:2"}],"arguments":{"jvm":["loader"],"game":["--two"]},"mainClass":"child"});
    let v = client::merge(&parent, &child)?;
    assert_eq!(v["mainClass"], "child");
    assert_eq!(v["assets"], "17");
    assert_eq!(v["arguments"]["jvm"], json!(["base", "loader"]));
    assert_eq!(v["arguments"]["game"], json!(["--one", "--two"]));
    assert_eq!(v["libraries"].as_array().unwrap().len(), 3);
    assert!(
        v["libraries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "a:b:1:natives-windows")
    );
    assert!(
        !v["libraries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "a:b:1")
    );
    Ok(())
}

fn player() -> Login {
    Login {
        name: "Guest".into(),
        uuid: uuid::Uuid::new_v4(),
        access_token: "test-session".into(),
        xuid: "12345".into(),
    }
}

fn addr() -> Target {
    Target {
        host: "::1".into(),
        port: 25577,
        name: "Local".into(),
    }
}

#[test]
fn launch_has_single_classpath_validated_local_files_and_one_connection_target() -> Result<()> {
    let temp = tempdir()?;
    let r = Root::open(temp.path())?;
    r.dir("versions/1.21.1")?;
    let base = json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","type":"release","assetIndex":{"id":"17"},
        "libraries":[],"arguments":{"jvm":["-cp","\u{24}{classpath}"],"game":["--username","\u{24}{auth_player_name}","--userType","\u{24}{user_type}","--accessToken","\u{24}{auth_access_token}",
            {"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","\u{24}{quickPlayMultiplayer}"]}]}});
    write_json(&r.child("versions/1.21.1/1.21.1.json")?, &base)?;
    let v = client::resolved(&r, "1.21.1")?;
    let login = player();
    assert!(client::args(&r, &v, &login, 2, Some(&addr())).is_err());
    fs::write(r.child("versions/1.21.1/1.21.1.jar")?, b"client")?;
    for invalid in ["0", "", "  "] {
        let missing = Login {
            access_token: invalid.into(),
            ..player()
        };
        assert!(client::args(&r, &v, &missing, 2, Some(&addr())).is_err());
        assert!(client::args(&r, &v, &missing, 2, None).is_err());
    }
    let args = client::args(&r, &v, &login, 2, Some(&addr()))?;
    assert_eq!(args.iter().filter(|s| *s == "-cp").count(), 1);
    for (gb, maximum, minimum) in [
        (0.5, 512, 512),
        (1.5, 1536, 1024),
        (2., 2048, 1024),
        (64., 65536, 1024),
    ] {
        let flags = client::args(&r, &v, &login, gb, None)?;
        assert!(flags.contains(&format!("-Xmx{maximum}M")));
        assert!(flags.contains(&format!("-Xms{minimum}M")));
    }
    for gb in [0., 0.25, 0.75, 65., f64::INFINITY] {
        assert!(client::args(&r, &v, &login, gb, None).is_err());
    }
    for (key, value) in [
        ("--username", "Guest"),
        ("--userType", "msa"),
        ("--accessToken", "test-session"),
        ("--quickPlayMultiplayer", "[::1]:25577"),
    ] {
        assert!(
            args.windows(2).any(|a| a[0] == key && a[1] == value),
            "{args:?}"
        );
    }
    assert!(!args.contains(&"--server".into()));
    let no_server = client::args(&r, &v, &login, 2, None)?;
    assert!(!no_server.contains(&"--quickPlayMultiplayer".into()));
    let mut old = v.clone();
    old["arguments"]["game"] = json!(["--username", "\\test"]);
    let legacy = client::args(&r, &old, &login, 3, Some(&addr()))?;
    assert!(legacy.ends_with(&[
        "--server".into(),
        "::1".into(),
        "--port".into(),
        "25577".into()
    ]));
    let mut forge = v.clone();
    forge["arguments"]["jvm"] = json!(["-DignoreList=bootstrap.jar,\u{24}{version_name}.jar"]);
    forge["id"] = json!("neoforge-21.1.268");
    let forged = client::args(&r, &forge, &login, 3, None)?;
    assert!(
        forged.contains(&"-DignoreList=bootstrap.jar,neoforge-21.1.268.jar,1.21.1.jar".to_owned())
    );
    forge["arguments"]["jvm"] = json!(["-DignoreList=1.21.1.jar"]);
    let dedup = client::args(&r, &forge, &login, 3, None)?;
    assert!(dedup.contains(&"-DignoreList=1.21.1.jar".to_owned()));
    let mut recursive = base;
    recursive["inheritsFrom"] = json!("1.21.1");
    write_json(&r.child("versions/1.21.1/1.21.1.json")?, &recursive)?;
    assert!(client::resolved(&r, "1.21.1").is_err());
    Ok(())
}

#[test]
fn positional_login_uses_verified_account_and_index_resource_mapping() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::create(&tmp.path().join("profile with spaces"))?;
    fs::write(root.dir("versions/early")?.child("early.jar")?, b"client")?;
    let index = root.dir("assets/indexes")?.child("classic.json")?;
    write_json(&index, &json!({"map_to_resources":true}))?;
    let player = player();
    let mut manifest = json!({
        "id":"early","mainClass":"net.minecraft.launchwrapper.Launch",
        "assetIndex":{"id":"classic"},"libraries":[],
        "minecraftArguments":"${auth_player_name} ${auth_session} --gameDir ${game_directory} --assetsDir ${game_assets}"
    });
    let args = client::args(&root, &manifest, &player, 1, None)?;
    let main = args
        .iter()
        .position(|a| a == "net.minecraft.launchwrapper.Launch")
        .unwrap();
    assert_eq!(args[main + 1], player.name);
    assert_eq!(
        args[main + 2],
        format!("token:test-session:{}", player.uuid.simple())
    );
    assert_eq!(Path::new(&args[main + 4]), root.path());
    assert_eq!(Path::new(&args[main + 6]), root.child("resources")?);
    assert!(!args.iter().any(|a| a == "--server"));
    assert_eq!(
        minecraft_core::diagnostics::scrub(&args[main + 2]),
        "[Private sign-in data omitted]"
    );
    let mut missing = player.clone();
    missing.access_token.clear();
    assert!(client::args(&root, &manifest, &missing, 1, None).is_err());
    for bad in [
        "${auth_player_name}",
        "${auth_player_name} literal",
        "literal ${auth_session}",
        "--username",
        "--gameDir ${game_directory}",
    ] {
        manifest["minecraftArguments"] = json!(bad);
        assert!(client::args(&root, &manifest, &player, 1, None).is_err());
    }
    write_json(&index, &json!({"virtual":true}))?;
    manifest["minecraftArguments"] = json!(
        "--username ${auth_player_name} --session ${auth_session} --assetsDir ${game_assets}"
    );
    let virtual_args = client::args(&root, &manifest, &player, 1, None)?;
    assert_eq!(
        Path::new(virtual_args.last().unwrap()),
        root.child("assets/virtual/classic")?
    );
    Ok(())
}

#[test]
fn saved_server_nbt_preserves_unknown_metadata_and_is_idempotent() -> Result<()> {
    use fastnbt::Value;
    let temp = tempdir()?;
    let root = Root::open(temp.path())?;
    let path = root.child("servers.dat")?;
    let old = Value::Compound(HashMap::from([
        ("name".into(), Value::String("Example".into())),
        ("ip".into(), Value::String("example.org".into())),
        ("hidden".into(), Value::Byte(1)),
    ]));
    let tag = Value::Compound(HashMap::from([
        ("servers".into(), Value::List(vec![old.clone()])),
        ("keep".into(), Value::Int(44)),
    ]));
    fs::write(&path, fastnbt::to_bytes(&tag)?)?;
    client::add_server(&root, &addr())?;
    client::add_server(&root, &addr())?;
    let stored: HashMap<String, Value> = fastnbt::from_bytes(&fs::read(&path)?)?;
    assert_eq!(stored["keep"], Value::Int(44));
    let Value::List(rows) = &stored["servers"] else {
        panic!()
    };
    assert_eq!(rows.len(), 2);
    assert!(rows.contains(&old));
    fs::write(&path, b"damaged")?;
    assert!(client::add_server(&root, &addr()).is_err());
    assert_eq!(fs::read(&path)?, b"damaged");
    Ok(())
}

#[test]
#[ignore = "Reads the retained 1.21.1 QA client without launching a game"]
fn existing_client_can_resolve_all_classpath_entries() -> Result<()> {
    let qa = Root::open(Path::new(&std::env::var("MC_QA_CLIENT")?))?;
    check_vanilla_classpath(&qa)
}

fn check_vanilla_classpath(qa: &Root) -> Result<()> {
    let v = client::resolved(qa, "1.21.1")?;
    let auth = player();
    let args = client::args(qa, &v, &auth, 2, Some(&addr()))?;
    assert!(args.contains(&"net.minecraft.client.main.Main".into()));
    assert!(!args.iter().any(|a| a.contains("\u{24}{")));
    let cp = args.iter().position(|s| s == "-cp").unwrap() + 1;
    assert!(args[cp].split(';').count() > 50);
    Ok(())
}

#[test]
#[ignore = "Downloads official Minecraft 1.0 and Java 8 into a temporary profile"]
fn fresh_legacy_install_verifies_named_resources_and_launch_arguments() -> Result<()> {
    let tmp = tempdir()?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let game = Root::create(&tmp.path().join("personal game"))?;
    let rt = Runtime::new("1.0", "vanilla", "")?;
    let web = Web::new(&profile)?;
    let job = Job::default();
    let id = client::install(&game, &rt, &web, &job)?;
    assert_eq!(id, "1.0");
    let report = client::check_files(&game, &rt, &job)?;
    assert!(report.ready(), "{report:?}");
    let icon = "92750c5f93c312ba9ab413d546f32190c56d6f1f";
    let cached = fs::read(profile.child(&format!("cache/objects/{icon}"))?)?;
    assert_eq!(
        fs::read(game.child("resources/icons/icon_32x32.png")?)?,
        cached
    );
    assert_eq!(
        fs::read(game.child(&format!("assets/objects/92/{icon}"))?)?,
        cached
    );
    println!("Verified {} files on a clean installation", report.checked);
    let version = client::resolved(&game, &id)?;
    let args = client::args(&game, &version, &player(), 2, None)?;
    assert!(args.contains(&"net.minecraft.launchwrapper.Launch".into()));
    let assets = args.iter().position(|a| a == "--assetsDir").unwrap();
    assert_eq!(Path::new(&args[assets + 1]), game.child("resources")?);
    assert!(args.iter().all(|a| !a.contains("\u{24}{")));
    // An interrupted install can leave the verified download in the shared
    // cache while one local copy is missing and the other is incomplete.
    write_json(&game.child(client::PENDING)?, &rt)?;
    fs::remove_file(game.child("resources/icons/icon_32x32.png")?)?;
    fs::write(
        game.child(&format!("assets/objects/92/{icon}"))?,
        b"partial",
    )?;
    assert!(client::installed(&game, &rt)?.is_none());
    assert_eq!(client::install(&game, &rt, &web, &job)?, id);
    assert_eq!(client::installed(&game, &rt)?.as_ref(), Some(&id));
    assert!(client::check_files(&game, &rt, &job)?.ready());
    println!("Verified recovery of both icon copies in the interrupted profile");
    Ok(())
}

#[test]
#[ignore = "Installs two official clients sharing a virtual asset index in an isolated profile"]
fn virtual_assets_survive_the_change_from_session_to_access_token() -> Result<()> {
    let tmp = tempdir()?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let game = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&profile)?;
    let login = player();
    for (mc, credential) in [("1.6.4", "--session"), ("1.7.2", "--accessToken")] {
        let rt = Runtime::new(mc, "vanilla", "")?;
        let job = Job::observed();
        let id = client::install(&game, &rt, &web, &job)?;
        let report = client::check_files(&game, &rt, &job)?;
        assert!(report.ready(), "{report:?}");
        let manifest = client::resolved(&game, &id)?;
        let args = client::args(&game, &manifest, &login, 2, None)?;
        assert!(args.iter().any(|arg| arg == credential));
        let assets = args.iter().position(|arg| arg == "--assetsDir").unwrap();
        let dir = Path::new(&args[assets + 1]);
        assert_eq!(dir, game.child("assets/virtual/legacy")?);
        assert!(dir.join("icons/icon_32x32.png").is_file());
        println!(
            "{mc} verified {} files after receiving {} bytes",
            report.checked,
            job.traffic().received
        );
    }
    Ok(())
}

#[test]
#[ignore = "Downloads official Minecraft 1.21.1 to an isolated folder"]
fn fresh_vanilla_install_and_a_second_validated_run() -> Result<()> {
    let tmp = tempdir()?;
    let p = Root::create(&tmp.path().join("profile"))?;
    let client = Root::create(&tmp.path().join("client"))?;
    let rt = Runtime::new("1.21.1", "vanilla", "")?;
    let web = Web::new(&p)?;
    let job = Job::default();
    let id = client::install(&client, &rt, &web, &job)?;
    assert_eq!(id, "1.21.1");
    let version = client::resolved(&client, &id)?;
    let args = client::args(&client, &version, &player(), 2, None)?;
    assert!(args.contains(&"net.minecraft.client.main.Main".into()));
    let files = walkdir::WalkDir::new(client.child("assets/objects")?)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .count();
    assert!(files > 3000);
    let before = client
        .child("versions/1.21.1/1.21.1.jar")?
        .metadata()?
        .modified()?;
    assert_eq!(client::install(&client, &rt, &web, &job)?, id);
    assert_eq!(
        client
            .child("versions/1.21.1/1.21.1.jar")?
            .metadata()?
            .modified()?,
        before
    );
    let verified = client::check_files(&client, &rt, &job)?;
    assert!(verified.ready(), "{verified:?}");
    // Check Quick Play arguments for the same fresh instance. A retained copy of
    // the full client is unnecessary for the combined QA run.
    check_vanilla_classpath(&client)?;
    println!("Checked {} installed files", verified.checked);
    let settings = client.child("options.txt")?;
    fs::write(&settings, b"test setting")?;
    let stray = client.child("libraries/unwanted.jar")?;
    fs::write(&stray, b"old")?;
    let unrelated = client.dir("versions/other")?.child("other.jar")?;
    fs::write(&unrelated, b"keep")?;
    let jar = client.child("versions/1.21.1/1.21.1.jar")?;
    fs::write(&jar, b"broken")?;
    assert!(!client::check_files(&client, &rt, &job)?.ready());
    write_json(
        &client.child(client::PENDING)?,
        &Runtime::new("1.20.1", "vanilla", "")?,
    )?;
    assert_eq!(client::install(&client, &rt, &web, &job)?, id);
    assert!(stray.is_file());
    assert!(client::check_files(&client, &rt, &job)?.ready());
    assert_eq!(client::redownload(&client, &rt, &web, &job)?, id);
    assert!(client::check_files(&client, &rt, &job)?.ready());
    assert!(!stray.exists());
    assert_eq!(fs::read(&settings)?, b"test setting");
    assert_eq!(fs::read(&unrelated)?, b"keep");
    Ok(())
}

#[test]
fn check_files_reports_missing_damaged_and_interrupted_files_without_changing_them() -> Result<()> {
    use sha1::{Digest, Sha1};
    let tmp = tempdir()?;
    let client = Root::open(tmp.path())?;
    let runtime = Runtime::new("1.21.1", "vanilla", "")?;
    let job = Job::default();
    let base = client.dir("versions/1.21.1")?;
    let asset = hex::encode(Sha1::digest(b"sound"));
    let object = client
        .dir(&format!("assets/objects/{}", &asset[..2]))?
        .child(&asset)?;
    let index = client.dir("assets/indexes")?.child("17.json")?;
    write_json(
        &index,
        &json!({"objects":{"example.ogg":{"hash":asset,"size":5}}}),
    )?;
    let manifest = json!({
        "id":"1.21.1","mainClass":"net.minecraft.client.main.Main",
        "downloads":{"client":{"url":"https://piston-data.mojang.com/test/client.jar","sha1":hex::encode(Sha1::digest(b"valid")),"size":5}},
        "libraries":[{"name":"org.example:example:1","downloads":{"artifact":{"path":"example.jar","url":"https://libraries.minecraft.net/example.jar","sha1":hex::encode(Sha1::digest(b"library")),"size":7}}}],
        "assetIndex":{"id":"17","url":"https://piston-meta.mojang.com/17.json","sha1":hex::encode(Sha1::digest(fs::read(&index)?))}
    });
    write_json(&base.child("1.21.1.json")?, &manifest)?;
    let core = base.child("1.21.1.jar")?;
    fs::write(&core, b"wrong")?;
    let report = client::check_files(&client, &runtime, &job)?;
    assert_eq!(report.damaged, ["versions/1.21.1/1.21.1.jar"]);
    assert_eq!(report.missing.len(), 2);
    assert!(
        report
            .missing
            .contains(&"libraries/example.jar".to_string())
    );
    assert_eq!(fs::read(&core)?, b"wrong");
    fs::write(&core, b"valid")?;
    fs::write(&object, b"sound")?;
    fs::write(client.dir("libraries")?.child("example.jar")?, b"library")?;
    let report = client::check_files(&client, &runtime, &job)?;
    assert!(report.ready());
    assert_eq!(report.checked, 4);
    write_json(&client.child(client::PENDING)?, &runtime)?;
    assert!(!client::check_files(&client, &runtime, &job)?.ready());
    job.cancel();
    assert!(client::check_files(&client, &runtime, &job).is_err());
    Ok(())
}

#[test]
fn clear_and_redownload_is_blocked_for_managed_or_running_clients_before_network_access()
-> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let client = root.dir("client")?;
    let web = Web::new(&root.dir("profile")?)?;
    let rt = Runtime::new("1.21.1", "vanilla", "")?;
    let lock = client.guard(".minecraft-core-runtime.lock")?;
    let control = client.dir("saves")?.child("my-world")?;
    fs::write(&control, b"keep")?;
    assert!(client::redownload(&client, &rt, &web, &Job::default()).is_err());
    drop(lock);
    fs::write(client.child(".minecraft-core-client-pack.json")?, b"{}")?;
    let error = client::redownload(&client, &rt, &web, &Job::default()).unwrap_err();
    assert!(
        error.to_string().contains("Matching client pack"),
        "{error:#}"
    );
    assert_eq!(fs::read(control)?, b"keep");
    Ok(())
}
