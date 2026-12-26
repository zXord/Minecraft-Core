use super::*;
use crate::management::Management;
use flate2::{Compression, write::GzEncoder};
use std::io::Write;

pub(super) fn level(root: &Root, format: i32, release: &str) -> Result<Vec<u8>> {
    let mut data = std::collections::HashMap::<String, fastnbt::Value>::new();
    data.insert("version".into(), fastnbt::Value::Int(format));
    if !release.is_empty() {
        data.insert(
            "Version".into(),
            fastnbt::Value::Compound(
                [("Name".to_owned(), fastnbt::Value::String(release.into()))]
                    .into_iter()
                    .collect(),
            ),
        );
    }
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(&fastnbt::to_bytes(&std::collections::HashMap::from([(
        "Data", data,
    )]))?)?;
    let bytes = gzip.finish()?;
    std::fs::write(root.dir("saves/Home")?.child("level.dat")?, &bytes)?;
    Ok(bytes)
}

fn setup_with_catalog(root: &Root) -> Result<Desktop> {
    let mut app = Desktop::open(root.dir("launcher")?.path(), &Context::default())?;
    app.setup_versions = Some((Instant::now(), vec!["1.21.1".into(), "1.21".into()]));
    Ok(app)
}

#[test]
fn a_slow_version_catalog_cannot_block_back_or_replace_a_new_setup() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    app.start_setup(Page::Standalone);
    let epoch = app.epoch;
    let task = || Task {
        label: "Loading Minecraft versions".into(),
        job: Job::observed(),
        started: Instant::now(),
    };
    app.task = Some(task());
    let previous = app.task.as_ref().unwrap().job.clone();
    let destination = app.setup.destination()?;
    app.back_from_setup();
    assert!(app.page == Page::Choose && !app.busy());
    assert!(!destination.exists());
    app.start_setup(Page::Custom);
    app.task = Some(task());
    app.sender
        .send(Event::Completed(
            epoch,
            previous,
            Ok(Box::new(|_| panic!("stale lookup"))),
        ))
        .unwrap();
    app.dispatch();
    assert!(app.page == Page::Custom && app.loading_versions());
    app.back_from_setup();
    assert!(app.page == Page::Method && !app.busy());
    Ok(())
}

#[test]
fn damaged_game_files_do_not_hide_a_profiles_existing_account() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    app.start_setup(Page::Standalone);
    app.create_standalone()?;
    let account = crate::auth::test_account();
    account.save(&app.hub.profile, &app.id())?;
    let game = app.root()?;
    let version = game.dir("versions/1.21.1")?;
    std::fs::write(version.child("1.21.1.jar")?, b"sample")?;
    std::fs::write(version.child("1.21.1.json")?, b"{")?;
    app.reload();
    assert!(app.standalone() && !app.friend.ready());
    assert_eq!(app.friend.name(), Some(account.login.name.as_str()));
    assert!(app.friend.session.is_none());
    Ok(())
}

#[test]
fn a_parent_can_be_a_drive_but_must_still_exist_at_creation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    app.start_setup(Page::Standalone);
    app.setup.name = "Mindplex".into();
    let drive = base.path().ancestors().last().unwrap();
    app.setup.set_parent(Some(drive.into()))?;
    assert_eq!(app.setup.destination()?, drive.join("Mindplex"));
    assert!(app.setup.folder.is_none());
    let games = base.dir("Games")?;
    app.setup.set_parent(Some(games.path().into()))?;
    std::fs::remove_dir(games.path())?;
    assert!(app.create_standalone().is_err());
    assert!(!games.path().exists());
    Ok(())
}

#[test]
fn standalone_custom_locations_names_collisions_and_reopening_are_safe() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let parent = base.dir("Other drive")?;
    let mut app = setup_with_catalog(&base)?;
    app.start_setup(Page::Standalone);
    assert_eq!(app.setup.mc, "1.21.1");
    let default = app.setup.destination()?;
    assert!(default.ends_with("Clients/Minecraft"));
    app.setup.set_parent(Some(parent.path().into()))?;
    for name in [
        "", ".", "  ", "..", "COM1", "Lpt1.txt", "a/b", "a\\b", "name.", "x;y", "C:", "../other",
        "a\nb",
    ] {
        app.setup.name = name.into();
        assert!(app.create_standalone().is_err(), "{name}");
    }
    assert!(parent.path().read_dir()?.next().is_none());
    app.setup.name = "  Mindplex  ".into();
    let game = parent.dir("Mindplex")?;
    let sentinel = game.child("options.txt")?;
    std::fs::write(&sentinel, "unchanged")?;
    assert!(app.create_standalone().is_err());
    assert_eq!(std::fs::read_to_string(&sentinel)?, "unchanged");
    assert!(!game.child(crate::profile::CLIENT_CONFIG)?.exists());
    app.setup.name = "Weekend".into();
    let location = app.setup.destination()?;
    assert_eq!(location, parent.path().join("Weekend"));
    assert!(!location.exists() && !default.exists());
    app.create_standalone()?;
    assert!(app.standalone() && !app.friend.paired() && app.friend.session.is_none());
    assert_eq!(app.root()?.path(), location);
    let mut second = Desktop::open(base.dir("second")?.path(), &Context::default())?;
    second.start_setup(Page::ClientSetup);
    assert!(
        second
            .folder_selected(location.clone(), Kind::Client)
            .is_err()
    );
    assert!(!second.standalone());
    second.setup_versions = app.setup_versions.clone();
    second.start_setup(Page::Standalone);
    second.folder_selected(location.clone(), Kind::Client)?;
    assert!(second.standalone() && second.page == Page::Play);
    assert_eq!(second.selected()?.name, "Weekend");
    let new_name = "ص".repeat(70);
    second.profile.rename_instance(&second.id(), &new_name)?;
    second.reload();
    assert_eq!(second.selected()?.name, new_name);
    assert_eq!(second.selected()?.path, location);
    assert!(
        second
            .friend
            .config
            .local_runtime(second.selected()?)
            .is_ok()
    );
    assert!(!second.friend.config.extra.contains_key("clientId"));
    app.start_setup(Page::Standalone);
    app.setup.set_parent(Some(location.clone()))?;
    assert!(app.create_standalone().is_err());
    assert!(!location.join("Minecraft").exists());
    app.setup.set_parent(None)?;
    assert_eq!(app.setup.destination()?, default);
    app.create_standalone()?;
    app.start_setup(Page::Standalone);
    assert_eq!(app.setup.name, "Minecraft 2");
    assert!(!app.setup.destination()?.exists());
    Ok(())
}

#[test]
fn opening_an_existing_server_folder_then_switching_location_does_not_copy_its_eula() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    let old = base.dir("Existing")?;
    std::fs::write(old.child("eula.txt")?, "eula=true\n")?;
    app.start_setup(Page::Method);
    app.folder_selected(old.path().into(), Kind::Server)?;
    assert!(app.page == Page::Custom && app.setup.accept);
    assert_eq!(app.setup.destination()?, old.path());
    app.setup
        .set_parent(Some(base.dir("games")?.path().into()))?;
    assert!(!app.setup.accept);
    app.setup.set_parent(None)?;
    assert_eq!(
        app.setup.destination()?,
        base.path().join("launcher Instances/Servers/Existing")
    );
    assert!(!app.setup.destination()?.exists());
    Ok(())
}

#[test]
fn standalone_host_and_join_each_offer_separate_destinations_before_writing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    for (page, group) in [
        (Page::ClientSetup, "Clients"),
        (Page::Standalone, "Clients"),
        (Page::Custom, "Servers"),
    ] {
        app.start_setup(page);
        app.setup.name = "Snowfall".into();
        let expected = base
            .path()
            .join("launcher Instances")
            .join(group)
            .join("Snowfall");
        assert_eq!(app.setup.destination()?, expected);
        if page == Page::Custom {
            assert!(app.custom_install().is_err());
            app.setup.accept = true;
            app.setup.config.port = 0;
            assert!(app.custom_install().is_err());
        }
        assert!(!expected.exists());
        app.back_from_setup();
        assert!(!expected.exists());
    }
    app.start_setup(Page::PackSetup);
    app.suggest_destination(Kind::Server, "../../unsafe:pack");
    let path = app.setup.destination()?;
    assert_eq!(
        path.parent(),
        Some(base.path().join("launcher Instances/Servers").as_path())
    );
    assert!(!path.exists());
    app.ensure_destination(Kind::Server)?;
    assert!(path.is_dir());
    app.setup.reset_destination();
    assert!(!path.exists());
    app.ensure_destination(Kind::Server)?;
    std::fs::write(path.join("world.txt"), "world")?;
    app.setup.reset_destination();
    assert_eq!(std::fs::read_to_string(path.join("world.txt"))?, "world");
    assert!(app.ensure_destination(Kind::Server).is_err());
    Ok(())
}

#[test]
#[ignore = "Download the current official release into a temporary named profile, without signing in or launching a game"]
fn standalone_current_release_download_and_menu_arguments() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = Desktop::open(base.dir("launcher")?.path(), &Context::default())?;
    app.start_setup(Page::Standalone);
    settle_profile(&mut app)?;
    let rt = app.setup.runtime()?;
    assert_eq!(Some(&rt.minecraft_version), app.setup.releases.first());
    println!("Default is Minecraft {}", rt.minecraft_version);
    check_menu_profile(&mut app)
}

#[test]
#[ignore = "Install Minecraft 1.0 from the live version picker and reopen its temporary profile"]
fn standalone_legacy_install_survives_reopening() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = tmp.path().join("launcher");
    let mut app = Desktop::open(&profile, &Context::default())?;
    app.start_setup(Page::Standalone);
    settle_profile(&mut app)?;
    ensure!(app.setup.releases.iter().any(|v| v == "1.0"));
    app.setup.mc = "1.0".into();
    app.get_loaders();
    check_menu_profile(&mut app)?;
    let id = app.id();
    drop(app);

    let reopened = Desktop::open(&profile, &Context::default())?;
    assert_eq!(reopened.id(), id);
    assert!(reopened.standalone() && reopened.friend.ready());
    assert!(!reopened.friend.paired() && reopened.friend.session.is_none());
    let rt = reopened.friend.config.local_runtime(reopened.selected()?)?;
    assert_eq!(rt.minecraft_version, "1.0");
    Ok(())
}

#[test]
#[ignore = "Download Fabric, Minecraft and a client mod from their public catalogs"]
fn standalone_fabric_download_and_personal_mod() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    app.start_setup(Page::Standalone);
    check_modded_profile(&mut app, "fabric")?;
    app.go(Page::Mods);
    settle_profile(&mut app)?;
    app.install_test_mod()?;
    settle_profile(&mut app)?;
    let game = app.root()?;
    let items = crate::mods::Store::new(&game, Kind::Client)
        .list(crate::mods::Location::Mods, &Job::default())?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].project_id, "P7dR8mSH");
    println!("Installed {} from Modrinth", items[0].file);
    app.go(Page::Play);
    assert!(app.friend.ready() && !app.friend.paired() && app.friend.session.is_none());
    assert!(!game.child("servers.dat")?.exists());
    Ok(())
}

#[test]
#[ignore = "Download Minecraft and run the official Forge installer in an isolated temporary profile"]
fn standalone_forge_download_and_menu_arguments() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    app.start_setup(Page::Standalone);
    check_modded_profile(&mut app, "forge")
}

fn check_modded_profile(app: &mut Desktop, loader: &str) -> Result<()> {
    app.setup.loader = loader.into();
    app.get_loaders();
    settle_profile(app)?;
    app.setup.version = app
        .setup
        .loaders
        .first()
        .context("No available loader build")?
        .clone();
    println!("Minecraft {}, {loader} {}", app.setup.mc, app.setup.version);
    check_menu_profile(app)
}

fn settle_profile(app: &mut Desktop) -> Result<()> {
    let started = Instant::now();
    while app.busy() {
        app.dispatch();
        ensure!(
            started.elapsed() < Duration::from_secs(90),
            "Profile setup timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn check_menu_profile(app: &mut Desktop) -> Result<()> {
    let rt = app.setup.runtime()?;
    app.setup.name = "Weekend Worlds".into();
    app.create_standalone()?;
    check_menu_version(app, rt)
}

fn check_menu_version(app: &mut Desktop, rt: Runtime) -> Result<()> {
    use crate::client;
    let game = app.root()?;
    assert_eq!(app.friend.config.local_runtime(app.selected()?)?, rt);
    let job = Job::default();
    let id = client::install(&game, &rt, &app.hub.web, &job)?;
    let data = client::resolved(&game, &id)?;
    let args = client::args(&game, &data, &crate::auth::test_account().login, 2, None)?;
    assert!(!args.iter().any(|arg| arg.starts_with("--quickPlay")
        || arg == "--server"
        || arg == "--port"
        || arg.contains("\u{24}{")));
    assert!(
        args.windows(2)
            .any(|p| p[0] == "--gameDir" && p[1] == game.path().to_string_lossy())
    );
    assert!(!game.child("servers.dat")?.exists());
    assert_eq!(client::installed(&game, &rt)?, Some(id));
    let files = client::check_files(&game, &rt, &job)?;
    assert!(files.ready(), "{files:?}");
    app.refresh();
    assert!(app.friend.ready() && !app.friend.paired());
    println!("{} files verified, main menu arguments OK", files.checked);
    Ok(())
}

#[test]
#[ignore = "Install three Minecraft releases in one disposable profile, without opening the game"]
fn version_switch_live_files_and_launch_arguments() -> Result<()> {
    use crate::profile::ownership::FolderId;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut app = setup_with_catalog(&base)?;
    app.start_setup(Page::Standalone);
    check_menu_profile(&mut app)?;
    let original = app.root()?;
    let item = app.selected()?.clone();
    let first = app.friend.config.local_runtime(&item)?;
    let other = Runtime::new("1.0", "vanilla", "")?;
    println!("{} to {}", first.minecraft_version, other.minecraft_version);
    app.hub
        .change_version(&mut app.profile, &item.id, |profile| {
            profile.switch_runtime(&item, &app.friend.config, other.clone())
        })?;
    app.version_changed();
    assert!(app.root()? != original && !app.friend.ready());
    check_menu_version(&mut app, other)?;
    let legacy = app.root()?;
    let save = level(&legacy, 19132, "")?;
    let folder = FolderId::read(&legacy.child("saves")?)?;
    let bridge = Runtime::new("1.6.4", "vanilla", "")?;
    let current = app.selected()?.clone();
    println!("1.0 to 1.6.4, checking the same save directory");
    app.hub
        .change_version(&mut app.profile, &current.id, |profile| {
            profile.switch_runtime(&current, &app.friend.config, bridge.clone())
        })?;
    app.version_changed();
    check_menu_version(&mut app, bridge)?;
    let middle = app.root()?;
    assert!(!legacy.child("saves")?.exists());
    assert_eq!(FolderId::read(&middle.child("saves")?)?, folder);
    assert_eq!(std::fs::read(middle.child("saves/Home/level.dat")?)?, save);
    // No game or world is opened. Simulate the state after Save and Quit.
    let converted = level(&middle, 19133, "")?;
    println!(
        "1.6.4 to {} with simulated converted header",
        first.minecraft_version
    );
    let active = app.selected()?.clone();
    app.hub
        .change_version(&mut app.profile, &active.id, |profile| {
            profile.switch_runtime(&active, &app.friend.config, first)
        })?;
    app.version_changed();
    assert_eq!(item.id, app.id());
    assert!(app.root()? == original && app.friend.ready());
    assert_eq!(FolderId::read(&original.child("saves")?)?, folder);
    assert_eq!(
        std::fs::read(original.child("saves/Home/level.dat")?)?,
        converted
    );
    assert!(!middle.child("saves")?.exists());
    println!("Original installation ready again without downloading");
    Ok(())
}

#[test]
fn automatic_client_folder_is_created_only_when_the_verified_invite_is_saved() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let host = Management::start(&base.dir("host")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let mut app = Desktop::open(base.dir("launcher")?.path(), &Context::default())?;
    let path = base.path().join("launcher Instances/Clients/Snowfall");
    app.start_setup(Page::ClientSetup);
    app.setup.name = "Snowfall".into();
    app.setup.invite = host.invite("127.0.0.1")?.link();
    app.setup.player = Some(crate::auth::test_account());
    let settle = |app: &mut Desktop| {
        let start = Instant::now();
        while app.busy() {
            app.dispatch();
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    app.setup.name = "ص".repeat(70);
    assert!(app.test_invite(true).is_err());
    app.setup.name = "Snowfall".into();
    std::fs::create_dir_all(&path)?;
    assert!(app.test_invite(true).is_err());
    assert!(!app.busy() && app.setup.connection_log.is_empty());
    std::fs::remove_dir(&path)?;
    app.test_invite(false)?;
    settle(&mut app);
    assert!(app.setup.paired.is_some());
    assert!(!path.exists());
    assert_eq!(host.count(), 0);
    app.save_connection()?;
    settle(&mut app);
    assert_eq!(app.selected()?.path, path);
    assert!(app.friend.paired());
    assert_eq!(app.friend.host()?.client_id, app.id());
    Ok(())
}

#[test]
fn pending_pairing_cannot_be_reused_for_an_edited_client_or_invite() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let game = base.dir("server")?;
    let root = base.dir("client")?;
    let other = base.dir("other")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(&base.dir("host")?, &game, "qa", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    let mut app = Desktop::open(base.dir("profile")?.path(), &Context::default())?;
    app.go(Page::ClientSetup);
    app.folder_selected(root.path().into(), Kind::Client)?;
    app.setup.invite = invite.link();
    app.setup.player = None;
    assert!(app.test_invite(false).is_err());
    assert!(app.test_invite(true).is_err());
    let mut expired = crate::auth::test_account();
    expired.expires_at = 0;
    app.setup.player = Some(expired);
    assert!(app.test_invite(true).is_err());
    assert_eq!(host.count(), 0);
    app.setup.player = Some(crate::auth::test_account());
    for edit in 0..3 {
        app.test_invite(edit < 2)?;
        if edit == 0 {
            app.setup.name = "Changed".into();
        }
        if edit == 1 {
            app.setup.invite.push_str("01");
        }
        let start = Instant::now();
        while app.busy() {
            app.dispatch();
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(3));
        }
        if edit == 2 {
            assert!(app.setup.paired.is_some());
            app.setup.folder = Some(other.path().into());
        } else {
            assert!(app.setup.paired.is_none());
        }
        assert!(app.save_connection().is_err());
        assert!(!root.child(crate::profile::CLIENT_CONFIG)?.exists());
        assert!(!other.child(crate::profile::CLIENT_CONFIG)?.exists());
        app.setup.invite = invite.link();
    }
    Ok(())
}

#[test]
fn saving_an_invite_keeps_the_verified_session_and_protects_an_existing_pairing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let game = base.dir("server")?;
    let root = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(&base.dir("host")?, &game, "qa", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    let mut app = Desktop::open(base.dir("profile")?.path(), &Context::default())?;
    let settle = |app: &mut Desktop| {
        let start = Instant::now();
        while app.busy() {
            app.dispatch();
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(3));
        }
    };
    app.go(Page::ClientSetup);
    app.folder_selected(root.path().into(), Kind::Client)?;
    app.setup.invite = invite.link();
    app.setup.player = Some(crate::auth::test_account());
    app.test_invite(false)?;
    settle(&mut app);
    assert_eq!(
        host.count(),
        0,
        "Testing connectivity must not register a client"
    );
    let path = root.child(crate::profile::CLIENT_CONFIG)?;
    std::fs::write(&path, b"{}")?;
    assert!(
        app.save_connection().is_err(),
        "Setup replaced another client's settings"
    );
    assert_eq!(std::fs::read(&path)?, b"{}");
    std::fs::remove_file(&path)?;
    app.test_invite(false)?;
    settle(&mut app);
    app.save_connection()?;
    settle(&mut app);
    let config: serde_json::Value = crate::storage::read_json(&path)?;
    let token = crate::auth::unprotect(config["sessionToken"].as_str().unwrap())?;
    let active = app.friend.host()?;
    assert_eq!(config["clientId"], active.client_id);
    assert_eq!(app.id(), active.client_id);
    let response = crate::net::transfer::send(
        crate::management::tls::transfer_client(&invite.pin)?
            .get(format!(
                "https://127.0.0.1:{}/api/server/status",
                invite.port
            ))
            .header("x-session-token", token),
        &Job::default(),
    )?;
    assert!(
        response.status().is_success(),
        "The verified session was replaced instead of reused"
    );
    drop(app);
    let config_file = base.child("profile/config/minecraft-core-config.json")?;
    let stored = std::fs::read_to_string(&config_file)?;
    assert!(!stored.contains(&invite.secret));
    assert!(!stored.contains(config["sessionToken"].as_str().unwrap()));

    // A certificate pin or invite may be lost in an older folder. The
    // original client retains its registration in the application profile.
    for removed in [
        vec!["managementCertFingerprint"],
        vec!["inviteSecret"],
        vec!["managementCertFingerprint", "inviteSecret"],
    ] {
        let mut edited = config.clone();
        for key in &removed {
            edited.as_object_mut().unwrap().remove(*key);
        }
        crate::storage::write_json(&path, &edited)?;
        let previous = std::fs::read(&path)?;
        let mut app = Desktop::open(base.dir("profile")?.path(), &Context::default())?;
        settle(&mut app);
        assert!(
            app.friend.host().is_ok(),
            "Could not reconnect without {removed:?}"
        );
        assert_eq!(app.friend.host()?.info()?["minecraftVersion"], "1.21.1");
        assert_eq!(
            std::fs::read(&path)?,
            previous,
            "Connecting rewrote the folder"
        );
    }
    Ok(())
}

impl Desktop {
    pub(in crate::desktop) fn fixture_old_profiles(&mut self, base: &Root) -> Result<()> {
        let old = base.dir("Previous launcher")?;
        let server = base.dir("Oak Hollow")?;
        let client = base.dir("Guest")?;
        let new_server = base.dir("River")?;
        let mut host = Server {
            version: Some("1.21.1".into()),
            loader: Some("vanilla".into()),
            network_access: "loopback".into(),
            ..Default::default()
        };
        host.save(&server)?;
        std::fs::write(server.child("server.jar")?, b"example")?;
        Server::default().save(&new_server)?;
        crate::storage::write_json(
            &client.child(crate::profile::CLIENT_CONFIG)?,
            &serde_json::json!({"clientId":"guest","clientName":"Guest","serverIp":"localhost"}),
        )?;
        old.dir("config")?;
        crate::storage::write_json(
            &old.child(crate::profile::legacy::FILE)?,
            &serde_json::json!({"instances":[
                {"id":"host","name":"Oak Hollow","type":"server","path":server.path()},
                {"id":"guest","name":"Guest","type":"client","path":client.path()},
                {"id":"river","name":"River Valley","type":"server","path":new_server.path()},
                {"id":"miss","name":"Old world","type":"client","path":base.child("Missing")?}
            ]}),
        )?;
        self.set_legacy_source(old);
        Ok(())
    }
    pub(in crate::desktop) fn fixture_parent(&mut self, server: bool) {
        self.setup.parent = Some(
            PathBuf::from(r"C:\Users\Player\AppData\Local")
                .join(destination::GAME_FOLDER)
                .join(if server { "Servers" } else { "Clients" }),
        );
    }
    pub(in crate::desktop) fn fixture_auto(&mut self, name: &str) -> Result<()> {
        self.setup_versions = Some((Instant::now(), vec!["1.21.1".into(), "1.21".into()]));
        let page = match name {
            "client-setup" => Page::ClientSetup,
            "custom-auto" => Page::Custom,
            _ => Page::Standalone,
        };
        self.start_setup(page);
        let standalone = page == Page::Standalone;
        let server = page == Page::Custom;
        self.setup.focus_name = false;
        self.setup.name = if server {
            "Oak Hollow"
        } else if standalone {
            "Mindplex"
        } else {
            "River Valley"
        }
        .into();
        if name == "solo-fabric" || name == "solo-content" {
            self.setup.loader = "fabric".into();
            self.setup.version = "0.16.12".into();
            self.setup.loaders = vec![self.setup.version.clone()];
        }
        if matches!(
            name,
            "solo-setup" | "solo-custom" | "solo-fabric" | "client-setup" | "custom-auto"
        ) {
            self.fixture_parent(server);
            if name == "solo-custom" {
                self.setup.custom_parent = Some(PathBuf::from(r"D:\Games\Minecraft"));
            }
        } else {
            if name == "solo-worlds-legacy" {
                self.setup.mc = "1.0".into();
            }
            self.create_standalone()?;
            if name != "solo-signin" {
                self.friend.fixture_name();
            }
            if matches!(name, "solo-ready" | "solo-running" | "solo-sidebar") {
                self.friend.files = crate::client::GameFiles::Ready;
            }
            match name {
                "solo-worlds-legacy" | "solo-worlds-older" => {
                    let legacy = name == "solo-worlds-legacy";
                    self.go(Page::Settings);
                    self.profile_tab = ProfileTab::Versions;
                    let target =
                        Runtime::new(if legacy { "1.21.1" } else { "1.20.1" }, "vanilla", "")?;
                    self.setup.use_runtime(&target);
                    self.setup.releases = ["1.21.1", "1.20.1", "1.6.4", "1.0"]
                        .map(str::to_owned)
                        .to_vec();
                    if legacy {
                        level(&self.root()?, 19132, "")?;
                    } else {
                        level(&self.root()?, 19133, "1.21.1")?;
                    }
                    self.review_worlds(target, false, |_| Ok(()))?;
                    let start = Instant::now();
                    while self.busy() && start.elapsed().as_secs() < 5 {
                        self.dispatch();
                        std::thread::yield_now();
                    }
                    ensure!(self.confirm.is_some(), "Missing world guidance");
                }
                "solo-switch" => {
                    let item = self.selected()?.clone();
                    self.hub
                        .change_version(&mut self.profile, &item.id, |profile| {
                            profile.switch_runtime(
                                &item,
                                &self.friend.config,
                                Runtime::new("1.0", "vanilla", "")?,
                            )
                        })?;
                    self.version_changed();
                    self.go(Page::Settings);
                    self.friend.fixture_name();
                    self.profile_tab = ProfileTab::Versions;
                    self.setup
                        .use_runtime(&Runtime::new("1.21.4", "fabric", "0.16.12")?);
                    self.setup.loaders = vec!["0.16.12".into()];
                    self.setup.releases = vec!["1.21.4".into(), "1.21.1".into(), "1.0".into()];
                }
                "solo-running" => self.hub.fixture_online(self.id(), &[]),
                "solo-sidebar" => self.sidebar = true,
                "solo-legacy" | "solo-import" => {
                    let temp = Root::open(self.hub.profile.path().parent().unwrap())?;
                    self.fixture_old_profiles(&temp)?;
                    self.choose_legacy_import(false)?;
                    self.sidebar = true;
                    if name == "solo-import" {
                        self.legacy_rows = Some(crate::profile::legacy::scan(
                            self.legacy_source.as_ref().unwrap(),
                            &self.hub.profile,
                            &self.hub.instances(),
                            &Job::default(),
                        )?);
                    }
                }
                "solo-remove" | "solo-delete" => {
                    let item = self.selected()?.clone();
                    if name == "solo-remove" {
                        self.sidebar = true;
                        self.remove_prompt(&item, true);
                    } else {
                        self.preferences.delete_files = true;
                        self.remove_instance(&item);
                    }
                }
                "solo-mod-support" | "solo-mod-ready" => {
                    self.go(Page::Settings);
                    self.open_mod_support()?;
                    self.setup.mod_support_from = Some(Page::Mods);
                    if name == "solo-mod-ready" {
                        self.setup.loader = "fabric".into();
                        self.setup.version = "0.16.12".into();
                        self.setup.loaders = vec![self.setup.version.clone()];
                    }
                }
                "solo-files" | "solo-account" => {
                    self.go(Page::Settings);
                    self.friend.fixture_name();
                    if name == "solo-files" {
                        self.fixture_parent(false);
                        self.instance.as_mut().unwrap().path =
                            self.setup.parent.as_ref().unwrap().join("Mindplex");
                        self.profile_tab = ProfileTab::Files;
                    }
                }
                "solo-options" => self.play_panel = PlayPanel::Launch,
                "solo-content" | "solo-resources" => {
                    self.go(Page::Mods);
                    let started = Instant::now();
                    while self.busy() {
                        self.dispatch();
                        ensure!(
                            started.elapsed() < Duration::from_secs(8),
                            "Content timeout"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub(in crate::desktop) fn fixture_setup(
        &mut self,
        name: &str,
        path: &std::path::Path,
    ) -> Result<()> {
        let client = name.starts_with("connection");
        self.go(if client {
            Page::ClientSetup
        } else {
            Page::Custom
        });
        let wizard = &mut self.setup;
        wizard.folder = Some(path.to_owned());
        wizard.name = "Example".into();
        if name == "custom" {
            return Ok(());
        }
        if client {
            wizard.invitation_edited = name != "connection";
            wizard.invite = match name {
                "connection-bad" => "https://new-host.example:8080/".into(),
                "connection" => "".into(),
                _ => format!("https://127.0.0.1:8080/#secret=demo&fp={}", "00".repeat(32)),
            };
            if matches!(name, "connection-tested" | "connection-saving") {
                wizard.player = Some(crate::auth::test_account());
                wizard.paired = Some(Pairing {
                    invite: Invite::parse(&wizard.invite)?,
                    name: wizard.name.clone(),
                    folder: path.to_owned(),
                });
                wizard.connection_log = [
                    "Testing connection to 127.0.0.1:8080...",
                    "Connection successful!",
                    "Server message: Management server is running",
                    "Connected clients: 0",
                ]
                .map(String::from)
                .into();
                if name == "connection-saving" {
                    wizard.start_registration_log();
                    self.task = Some(Task {
                        label: "Setting Up Client...".into(),
                        job: Job::observed(),
                        started: Instant::now(),
                    });
                }
            }
        } else {
            wizard.releases = ["1.21.1", "1.21", "1.20.1"].map(String::from).into();
            wizard.loaders = ["0.16.12", "0.16.11"].map(String::from).into();
            wizard.loader = if name.starts_with("license") || name.starts_with("install") {
                "vanilla"
            } else {
                "fabric"
            }
            .into();
            if name != "choose-mc" {
                wizard.mc = "1.21.1".into();
            }
            if name == "match-fabric" {
                wizard.version = "0.16.12".into();
            }
            wizard.accept = name == "license-yes" || name.starts_with("install");
            if name.starts_with("install") {
                wizard.installation.start();
                if name == "install-error" {
                    self.setup_failure(&anyhow::anyhow!("The connection timed out.").context(
                        "Couldn’t download the server. Check your connection and try again.",
                    ));
                } else {
                    self.task = Some(Task {
                        label: "Installing server".into(),
                        job: Job::observed(),
                        started: Instant::now(),
                    });
                }
            }
        }
        Ok(())
    }
}

#[test]
fn selecting_a_versioned_server_jar_opens_the_dashboard_without_reinstalling() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let root = base.dir("Existing Server")?;
    let file = root.child("minecraft_server.1.21.1.jar")?;
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&file)?);
    zip.start_file("version.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(br#"{"id":"1.21.1","java_version":21}"#)?;
    drop(zip.finish()?);
    let before = std::fs::read(&file)?;
    let mut app = Desktop::open(base.dir("profile")?.path(), &Context::default())?;
    app.folder_selected(root.path().into(), Kind::Server)?;
    assert!(app.page == Page::Dashboard);
    assert_eq!(app.root()?, root);
    assert_eq!(Server::load(&root)?.version.as_deref(), Some("1.21.1"));
    assert_eq!(std::fs::read(file)?, before);
    assert!(!root.child("server.jar")?.exists());
    Ok(())
}
