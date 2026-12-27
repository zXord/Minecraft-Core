#![cfg(feature = "desktop")]
use anyhow::Result;
use egui::{self, Context, Event, Modifiers, PointerButton, Pos2, Rect, epaint::Shape};
use minecraft_core::{
    desktop::Desktop,
    profile::{Instance, Kind, Profile, Server},
    storage::Root,
};

include!("fixtures/window.rs");

#[test]
fn player_activity_and_startup_toggles_persist_and_manual_run_still_works() -> Result<()> {
    use minecraft_core::{backup, schedule::Schedule};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    std::fs::write(game.dir("world")?.child("level.dat")?, b"idle")?;
    Server::default().save(&game)?;
    let item = Instance::new(Kind::Server, "Scheduled", game.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(item))?;
    let read = || Schedule::read(&Server::load(&game)?);
    let mut w = Window::open(&profile)?;
    w.dock("Backups");
    w.click("Schedule");
    w.click("Automatic backups");
    let active = read()?;
    assert!(active.enabled && active.only_after_play && !active.run_on_launch);
    w.click("Only after player activity");
    assert!(!read()?.only_after_play);
    w.click("Run on app launch");
    assert!(read()?.run_on_launch);
    drop(w);
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(800., 600.);
    w.dock("Backups");
    w.click("Schedule");
    w.click("Only after player activity");
    assert!(read()?.only_after_play && read()?.run_on_launch);
    w.click("Run schedule now");
    let saved = backup::list(&game)?;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].trigger, "manual-auto");
    assert!(read()?.player_checkpoint.is_some());
    Ok(())
}

#[test]
fn cleanup_requires_the_current_review_and_preserves_manual_backups() -> Result<()> {
    use minecraft_core::{
        backup::{self, Retention, Scope},
        job::Job,
        schedule::Schedule,
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("game")?;
    std::fs::write(game.dir("world")?.child("level.dat")?, b"world")?;
    let mut server = Server::default();
    let clock = Schedule {
        retention: Some(Retention {
            max_count: Some(1),
            min_keep: 1,
            ..Default::default()
        }),
        ..Default::default()
    };
    clock.write(&mut server)?;
    server.save(&game)?;
    for trigger in ["auto", "manual-auto", "manual"] {
        backup::create(&game, Scope::World, trigger, &Job::default())?;
    }
    let before = backup::list(&game)?;
    let target = clock.policy().preview(&before, 0)?;
    assert_eq!(target.len(), 1);
    let item = Instance::new(Kind::Server, "Alpine", game.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let mut w = Window::open(&profile)?;
    w.dock("Backups");
    w.click("Cleanup");
    w.click("Review cleanup");
    w.expect("Deletion is permanent.");
    w.expect("To keep (2)");
    w.expect(&target[0]);
    w.click("Cancel");
    assert_eq!(backup::list(&game)?, before);
    w.click("Review cleanup");
    // A new file after review makes the displayed list stale.
    backup::create(&game, Scope::World, "manual", &Job::default())?;
    let current = backup::list(&game)?;
    w.click("Delete 1 backup");
    assert_eq!(backup::list(&game)?, current);
    drop(w);
    let mut w = Window::open(&profile)?;
    w.dock("Backups");
    w.click("Cleanup");
    w.click("Review cleanup");
    w.expect("To keep (3)");
    w.click("Delete 1 backup");
    let kept = backup::list(&game)?;
    assert_eq!(kept.len(), 3);
    assert!(kept.iter().all(|b| !target.contains(&b.name)));
    assert_eq!(kept.iter().filter(|b| !b.automatic).count(), 2);
    Ok(())
}

#[test]
fn only_relevant_first_run_choices_and_each_setup_route_are_reachable_by_pointer() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = Window::open(&Root::open(tmp.path())?)?;
    w.expect("Play or host");
    w.expect("Join a server");
    w.click("Set up a server");
    w.expect("Open existing server");
    assert!(w.output.iter().all(|(s, _)| s != "Previous server setups"));
    w.click("Install a modpack");
    w.expect("Modrinth");
    w.expect("GitHub");
    w.expect("Local archive");
    w.click("GitHub");
    w.press(egui::Key::Escape);
    w.expect("Local archive");
    w.click("Back");
    w.expect("Open existing server");
    w.press(egui::Key::Escape);
    w.click("Join a server");
    w.expect("Invite link");
    w.expect("Open existing");
    w.press(egui::Key::Escape);
    w.expect("Play or host");
    assert!(
        w.ctx
            .read_response(egui::Id::new("sidebar-toggle"))
            .is_none()
    );
    Ok(())
}

#[test]
#[ignore = "Installs Ledger on an isolated Fabric host, shares just Fabric API and checks existing player files"]
fn a_server_dependency_can_also_go_to_the_client_without_moving_the_parent() -> Result<()> {
    use minecraft_core::{
        job::Job,
        mods::{Edit, Location, Store},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.14".into()),
        network_access: "loopback".into(),
        ..Default::default()
    }
    .save(&game)?;
    let host = Instance::new(Kind::Server, "Library placement", game.path())?;
    Profile::open(profile.path())?.edit(|p| p.register(host))?;
    let store = Store::new(&game, Kind::Server);
    let job = Job::default();
    // Live provider requests can outlast the regular five-second UI settle.
    let wait = |w: &mut Window| {
        let started = std::time::Instant::now();
        while w.app.busy() && started.elapsed().as_secs() < 90 {
            w.settle();
        }
        assert!(!w.app.busy(), "Timed out waiting for Modrinth");
    };
    let open = || -> Result<Window> {
        let mut w = Window::open(&profile)?;
        w.dock("Content");
        w.click("Browse");
        w.tick(vec![Event::Text("Ledger".into())]);
        w.press(egui::Key::Enter);
        wait(&mut w);
        w.expect("Ledger");
        let server = w
            .ctx
            .read_response(egui::Id::new(("browse-install", "LVN9ygNV", 0usize)))
            .unwrap();
        w.click_at(server.rect.center());
        wait(&mut w);
        w.expect("Needed by Ledger");
        w.expect("Fabric API");
        // egui measures the new dialog in a disabled pass. Wait for the
        // positioned controls before reading the previous frame's responses.
        w.settle();
        Ok(w)
    };
    let both = egui::Id::new(("dependency-side", "P7dR8mSH", true));
    let mut w = open()?;
    let button = w
        .ctx
        .read_response(both)
        .expect("Allow an extra client copy");
    assert!(button.enabled() && button.interact_rect.contains(button.rect.center()));
    w.click_at(button.rect.center());
    w.expect("Server Only");
    w.click("Install 3 mods");
    wait(&mut w);
    w.expect("Installed");
    w.expect("Browse");
    drop(w);
    let server = store.list(Location::Mods, &job)?;
    let client = store.list(Location::Shared, &job)?;
    assert_eq!(server.len(), 3);
    assert!(server.iter().any(|f| f.project_id == "LVN9ygNV"));
    let api = server.iter().find(|f| f.project_id == "P7dR8mSH").unwrap();
    assert_eq!(client.len(), 1);
    assert_eq!(client[0].project_id, api.project_id);
    assert_eq!(client[0].version_id, api.version_id);
    assert_eq!(client[0].sha256, api.sha256);
    println!(
        "Ledger and two libraries installed on server. Only the same Fabric API reached the client."
    );
    // Reopening should explain why Both is unavailable and never replace a
    // copy that is already present, especially one the host disabled.
    store.edit_many(&server, Edit::Delete, &job)?;
    for enabled in [true, false] {
        if !enabled {
            store.edit(&client[0], Edit::Toggle, &job)?;
        }
        let mut w = open()?;
        assert!(w.ctx.read_response(both).is_none());
        if enabled {
            w.expect(&format!("Already on the client  ·  {}", client[0].version));
        } else {
            w.expect("Disabled copy on the client");
        }
        w.click("Cancel");
        let current = store.list(Location::Shared, &job)?;
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].enabled, enabled);
        assert_eq!(current[0].sha256, api.sha256);
        assert!(store.list(Location::Mods, &job)?.is_empty());
    }
    println!("Existing and disabled copies were preserved.");
    Ok(())
}

#[test]
fn all_existing_server_and_client_tabs_render_and_switch_in_a_narrow_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let profile = root.dir("profile")?;
    let server = root.dir("server")?;
    let client = root.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    {
        let mut p = Profile::open(profile.path())?;
        p.edit(|d| {
            d.register(Instance::new(Kind::Client, "Test client", client.path())?)?;
            d.register(Instance::new(Kind::Server, "Test server", server.path())?)
        })?;
    }
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(800., 600.);
    w.settle();
    w.expect("Core Launcher");
    w.expect("Test server");
    w.absent("Play");
    w.dock("Players");
    w.expect("Whitelist");
    w.dock("Content");
    w.expect("Modpack");
    w.click("Mods");
    w.expect("Library");
    w.dock("Backups");
    w.expect("Backups");
    w.click("Profile settings");
    w.expect("Server overview");
    w.dock("Server");
    w.expect("Start server");
    w.click("Instances menu");
    w.expect("Profiles & servers");
    w.expect("Add profile or server");
    w.expect("Server  ·  Stopped");
    w.expect("Client");
    w.click("Test client");
    w.expect("Test client");
    w.expect("Play");
    w.absent("Backups");
    w.absent("Players");
    w.dock("Connection");
    w.expect("Sign in with Microsoft");
    w.dock("Content");
    w.expect("Sign in with Microsoft");
    w.absent("Add invite");
    w.click("Profile settings");
    w.expect("Host & player");
    w.click("Files & downloads");
    w.expect("Sign in with Microsoft");
    w.absent("Shared file downloads");
    w.click("Remove client…");
    w.expect("Back to files");
    w.expect("Also permanently delete game files");
    w.expect("Only folders created by Core can be deleted.");
    w.click("Also permanently delete game files");
    w.absent("Review deletion");
    w.press(egui::Key::Escape);
    w.expect("Files & downloads");
    w.click("Remove client…");
    w.expect("Only folders created by Core can be deleted.");
    w.click("Remove client");
    w.expect("Remove this client?");
    w.click("Cancel");
    w.click("Back to files");
    w.expect("Sign in with Microsoft");
    w.absent("Shared file downloads");
    w.click("⚙");
    w.expect("App settings");
    Ok(())
}

#[test]
fn preview_profiles_are_separate_arguments_are_strict_and_the_second_launch_wakes_the_first()
-> Result<()> {
    use minecraft_core::desktop::native::{Options, activate, check_activation, dimensions};
    use std::ffi::OsString;
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("Preview profile");
    let options = Options::from_args([
        OsString::from("--profile"),
        path.as_os_str().to_owned(),
        OsString::from("--start-minimized"),
    ])?;
    assert_eq!(options.profile, path);
    assert!(options.minimized);
    assert!(Options::from_args([OsString::from("--profile"), "relative".into()]).is_err());
    assert!(Options::from_args([OsString::from("--typo")]).is_err());
    let mut settings = minecraft_core::profile::Settings::default();
    assert_eq!(dimensions(&settings), [1200., 800.]);
    settings.window_size = "custom".into();
    settings.custom_width = 20;
    settings.custom_height = 9900;
    assert_eq!(dimensions(&settings), [800., 1440.]);
    assert!(!activate(&path)?);
    let profile = Profile::open(&path)?;
    assert!(activate(&path)?);
    assert!(check_activation(&profile.root)?);
    assert!(!check_activation(&profile.root)?);
    drop(profile);
    assert!(!activate(&path)?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn play_requires_ownership_before_reconnecting_even_on_a_legacy_offline_server() -> Result<()> {
    use minecraft_core::{
        control::Hub,
        control::{Client, Source},
        management::{Invite, Session},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("host")?;
    let profile = base.dir("profile")?;
    let root = base.dir("client")?;
    let game = base.dir("game")?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: port,
        ..Default::default()
    }
    .save(&game)?;
    let item = Instance::new(Kind::Server, "Example", game.path())?;
    let hub = Hub::new(&host, std::slice::from_ref(&item))?;
    hub.start_host(&item.id)?;
    let invite = Invite::parse(&hub.invite(&item.id, "127.0.0.1")?)?;
    let client = Instance::new(Kind::Client, "QA", root.path())?;
    let session = Session::register(&invite, &client.id, &client.name)?;
    session.save(&root)?;
    let mut config = Client::load(&root)?;
    config
        .extra
        .insert("offlineUsername".into(), "OfflinePlayer".into());
    config.save(&root)?;
    let client_id = client.id.clone();
    Profile::open(profile.path())?.edit(|d| d.register(client))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1200.);
    w.settle();
    w.expect("Sign in to play Java Edition");
    w.absent("Offline player name");
    w.absent("Refresh");
    w.expect("Sign in with Microsoft");
    w.absent("Microsoft sign-in is unavailable in this build.");
    assert!(
        w.output
            .iter()
            .all(|(text, _)| !text.contains("OfflinePlayer") && !text.contains(&invite.secret))
    );
    std::fs::write(game.child("server.properties")?, b"online-mode=false\n")?;
    w.dock("Connection");
    w.expect("Sign in with Microsoft");
    w.absent("Offline player name");
    w.absent("Reconnect");
    w.dock("Play");
    w.expect("Sign in with Microsoft");
    w.absent("Play now");
    // Capture the OS handoff without opening a browser or using a real account.
    w.click_without_waiting(w.locate("Sign in with Microsoft").center());
    let start = std::time::Instant::now();
    while w.opened_urls.is_empty() && start.elapsed().as_secs() < 3 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        w.tick(vec![]);
    }
    assert_eq!(w.opened_urls.len(), 1);
    assert!(
        w.opened_urls[0]
            .starts_with("https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize?")
    );
    w.expect("Open browser again");
    w.click_without_waiting(w.locate("Open browser again").center());
    assert_eq!(w.opened_urls.len(), 2);
    assert!(w.opened_urls[0] == w.opened_urls[1]);
    w.click("Cancel");
    w.expect("Sign in with Microsoft");
    assert!(!w.app.busy());
    assert!(minecraft_core::auth::Account::load(&profile, &client_id)?.is_none());
    drop(w);
    // This is a synthetic, local UI fixture. Launch independently requires a live license.
    minecraft_core::auth::Account {
        skin: None,
        login: minecraft_core::auth::Login {
            name: "TestPlayer".into(),
            uuid: uuid::Uuid::new_v4(),
            access_token: "test-session".into(),
            xuid: String::new(),
        },
        expires_at: chrono::Utc::now().timestamp() + 900,
        refresh_token: "test-refresh".into(),
        client_id: minecraft_core::auth::CLIENT_ID.into(),
    }
    .save(&profile, &client_id)?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1200.);
    w.settle();
    w.dock("Connection");
    assert!(
        w.output
            .iter()
            .any(|(s, _)| s.starts_with("Connected  ·  "))
    );
    w.absent("Test & update");
    w.click("Change invite");
    w.expect("Test & update");
    w.click("Cancel");
    w.absent("Test & update");
    w.click("Refresh");
    w.dock("Play");
    w.expect("TestPlayer");
    w.expect("Get Minecraft");
    w.click("Launch options");
    w.expect("Get Minecraft");
    let field = w.locate("Max RAM (GB)").right_center() + egui::vec2(58., 0.);
    w.click_at(field);
    w.press(egui::Key::ArrowDown);
    w.expect("Suggested 2 GB");
    w.expect("1.5");
    assert_eq!(Client::load(&root)?.max_memory, 1.5);
    w.press(egui::Key::ArrowUp);
    assert_eq!(Client::load(&root)?.max_memory, 2.);
    w.click("Profile settings");
    w.expect("Sign out");
    w.click("Files & downloads");
    w.expect("Game files");
    w.expect("Get Minecraft");
    w.click("Check files");
    w.expect("Client installation incomplete.");
    w.click("Re-download all files");
    w.expect("Re-download client files");
    w.click("Cancel");
    assert!(!root.child("versions")?.exists());
    w.expect("Your host also allows direct downloads.");
    w.click("Modrinth");
    w.click("Server");
    assert_eq!(
        Client::load(&root)?.download_preferences.primary_source,
        Source::Server
    );
    w.dock("Play");
    w.click("Launch options");
    std::fs::write(game.child("server.properties")?, b"online-mode=true\n")?;
    w.click("Refresh");
    assert!(
        w.output
            .iter()
            .all(|(text, _)| !text.contains("OfflinePlayer"))
    );
    w.dock("Connection");
    w.click("Sign out");
    w.expect("Remove the saved login from this instance?");
    w.click("Sign out here");
    w.expect("Sign in with Microsoft");
    w.absent("TestPlayer");
    assert!(minecraft_core::auth::Account::load(&profile, &client_id)?.is_none());
    hub.stop_host(&item.id)?;
    Ok(())
}

#[test]
fn modpack_sources_preview_without_installing_and_keep_a_conflict_until_approved() -> Result<()> {
    use serde_json::json;
    use std::{fs, io::Write};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&root)?;
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    fs::write(root.child("eula.txt")?, b"eula=true\n")?;
    let path = root.dir("mods")?.child("mine.jar")?;
    fs::write(&path, b"personal")?;
    let pack = base.child("fixture.mrpack")?;
    let mut z = zip::ZipWriter::new(fs::File::create(&pack)?);
    let opts = zip::write::SimpleFileOptions::default();
    z.start_file("modrinth.index.json", opts)?;
    serde_json::to_writer(
        &mut z,
        &json!({"formatVersion":1,"game":"minecraft","versionId":"v1","name":"Example Pack","dependencies":{"minecraft":"1.21.1"},"files":[]}),
    )?;
    z.start_file("overrides/mods/mine.jar", opts)?;
    z.write_all(b"replacement")?;
    drop(z.finish()?);
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1200.);
    w.dock("Content");
    w.click("Modpack");
    w.expect("Add a modpack");
    w.absent("History");
    w.absent("Recovery");
    w.absent("Overview");
    w.absent("Versions");
    w.absent("Actions");
    w.click("Modrinth");
    w.expect("Search");
    w.click("Change source");
    w.click("GitHub");
    w.expect("Load releases");
    w.click("Change source");
    w.drop_file(pack);
    w.expect("Archive details");
    w.click("Review changes");
    w.expect("Choose which files to keep");
    w.click("Keep mine");
    w.click("Review choices");
    w.expect("Example Pack");
    w.absent("I accept the Minecraft EULA");
    w.expect("Apply changes");
    w.click("Edit file choices");
    w.expect("Choose which files to keep");
    w.click("Back to archive");
    w.expect("Archive details");
    w.click("Choose another file");
    w.expect("Add a modpack");
    assert_eq!(fs::read(path)?, b"personal");
    assert!(!minecraft_core::packs::state::active(&root, Kind::Server)?);
    Ok(())
}

#[test]
fn mods_drop_toggle_shared_required_selection_and_catalog_navigation() -> Result<()> {
    use std::{fs, io::Write};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.12".into()),
        ..Default::default()
    }
    .save(&root)?;
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let path = base.child("fixture.jar")?;
    let mut z = zip::ZipWriter::new(fs::File::create(&path)?);
    z.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    z.write_all(br#"{"schemaVersion":1,"name":"Demo content","version":"1.2","id":"demo"}"#)?;
    drop(z.finish()?);
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1250., 1100.);
    w.dock("Content");
    w.click("Mods");
    w.expect("Choose files");
    w.absent("Check for updates");
    w.click("Watchlist");
    w.expect("Install a mod from Modrinth to watch for releases.");
    w.click("Browse Modrinth");
    w.expect("Search");
    w.click("Library");
    let unsupported = base.child("wrong.zip")?;
    fs::write(&unsupported, b"unsupported")?;
    w.drop_file(unsupported);
    w.expect("Choose .jar files for mods.");
    w.absent("Import files");
    w.drop_file(path);
    w.expect("Import files");
    w.click("Server Only");
    w.click("Client Only");
    w.click("Import");
    w.expect("Demo content");
    w.click("Watchlist");
    w.expect("Match a mod to Modrinth to watch for releases.");
    w.click("Open library");
    w.expect("Demo content");
    w.click("Required");
    assert!(!minecraft_core::mods::required(&profile, "fixture.jar")?);
    w.click("Disable");
    assert!(root.child("client/mods/fixture.jar.disabled")?.is_file());
    w.click("Enable");
    assert!(root.child("client/mods/fixture.jar")?.is_file());
    w.click("Browse");
    w.expect("Search");
    w.click("Library");
    w.click("Shaders");
    w.expect("Drop .zip files here");
    w.click("Resource Packs");
    w.expect("Choose files");
    Ok(())
}

#[test]
fn a_snapshot_without_a_world_warns_and_cancels_to_the_originating_backup_list() -> Result<()> {
    use minecraft_core::{backup, job::Job};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("Profile")?;
    let game = base.dir("Server")?;
    pack::fixture(&game)?;
    let file = base.child("example.mrpack")?;
    pack::create(&file, "1.2.3", &[("mods/test.jar", "test")])?;
    let web = minecraft_core::net::Web::new(&profile)?;
    let snapshot = pack::review(&game, &file, &web)?
        .apply(&web, &Default::default(), false, &Job::default())?
        .expect("pre-install backup");
    let world = game.dir("world")?.child("level.dat")?;
    std::fs::write(&world, b"current world")?;
    Profile::open(profile.path())?
        .edit(|p| p.register(Instance::new(Kind::Server, "Sandbox", game.path())?))?;
    let mut w = Window::open(&profile)?;
    w.dock("Backups");
    let open = |w: &mut Window| {
        let button = w
            .ctx
            .read_response(egui::Id::new(("backup", 0usize, "Restore")))
            .unwrap();
        w.click_at(button.rect.center());
        w.expect("Review server restore");
        w.expect("No saved world found");
        w.expect("Back to backups");
    };
    open(&mut w);
    w.click("Restore without worlds");
    w.expect("Restore without worlds?");
    w.click("Cancel");
    w.click("Back to backups");
    w.expect("Back up now");
    open(&mut w);
    w.press(egui::Key::Escape);
    w.expect("Back up now");
    assert_eq!(std::fs::read(world)?, b"current world");
    assert_eq!(backup::list(&game)?, [snapshot]);
    Ok(())
}

#[test]
fn backup_automation_settings_persist_and_restore_requires_confirmation() -> Result<()> {
    use minecraft_core::{backup, schedule::Schedule};
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    let file = root.dir("world")?.child("level.dat")?;
    fs::write(&file, b"first")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&root)?;
    let item = Instance::new(Kind::Server, "Demo", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1340.);
    w.dock("Backups");
    w.absent("Automatic backups");
    w.click("Schedule");
    w.click("Automatic backups");
    assert!(Schedule::read(&Server::load(&root)?)?.enabled);
    w.expect("Run schedule now");
    w.click("Saved backups");
    w.click("Back up now");
    let backups = backup::list(&root)?;
    assert_eq!(backups.len(), 1);
    assert!(!backups[0].automatic && backups[0].trigger == "manual");
    for key in [egui::Key::Escape, egui::Key::Enter] {
        let rename = w
            .ctx
            .read_response(egui::Id::new(("backup", 0usize, "Rename")))
            .expect("Rename backup button");
        w.click_at(rename.rect.center());
        w.expect("Rename Backup");
        w.tick(vec![Event::Text("Our first world".into())]);
        w.press(key);
        w.absent("Rename Backup");
        if key == egui::Key::Escape {
            assert_eq!(backup::list(&root)?, backups);
        }
    }
    let renamed = backup::list(&root)?;
    assert_eq!(renamed.len(), 1);
    assert_eq!(renamed[0].name, "Our first world.zip");
    fs::write(&file, b"second")?;
    let restore = w
        .ctx
        .read_response(egui::Id::new(("backup", 0usize, "Restore")))
        .expect("Restore backup button");
    w.click_at(restore.rect.center());
    let world = renamed[0].scope == backup::Scope::World;
    let title = if world {
        "Restore world?"
    } else {
        "Restore server?"
    };
    w.expect(title);
    let effect = if world {
        "This replaces the current world."
    } else {
        "This replaces the server and its worlds. Files and worlds missing from the backup will be removed."
    };
    w.expect(&format!(
        "Our first world.zip\n\n{effect} Current files will be backed up first."
    ));
    assert_eq!(fs::read(&file)?, b"second");
    w.press(egui::Key::Escape);
    w.absent(title);
    assert_eq!(fs::read(&file)?, b"second");
    w.click_at(restore.rect.center());
    w.click("Restore backup");
    assert_eq!(fs::read(&file)?, b"first");
    let restored = backup::list(&root)?;
    assert_eq!(restored.len(), 2);
    let del = w
        .ctx
        .read_response(egui::Id::new(("backup", 0usize, "Delete")))
        .expect("Delete backup button");
    w.click_at(del.rect.center());
    w.expect("Delete this backup?");
    w.expect(&format!("Permanently delete {}?", restored[0].name));
    w.click("Cancel");
    assert_eq!(backup::list(&root)?, restored);
    w.click_at(del.rect.center());
    w.click("Delete backup");
    assert_eq!(backup::list(&root)?, restored[1..]);
    w.click("Schedule");
    w.absent("Back up now");
    w.click("Run schedule now");
    let scheduled = backup::list(&root)?;
    assert_eq!(scheduled.len(), 2);
    assert!(
        scheduled
            .iter()
            .any(|b| b.automatic && b.trigger == "manual-auto")
    );
    assert!(scheduled.iter().any(|b| !b.automatic));
    assert!(Schedule::read(&Server::load(&root)?)?.last_run.is_some());
    Ok(())
}

#[test]
fn app_settings_do_not_enable_startup_and_the_logger_and_panel_settings_are_reachable() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    Server::default().save(&root)?;
    let item = Instance::new(Kind::Server, "Test settings", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1400., 1200.);
    w.settle();
    w.click("⚙");
    w.expect("Startup and tray");
    w.expect("Window size");
    w.click("Updates");
    if let Some(number) = option_env!("CORE_LAUNCHER_ALPHA") {
        w.expect(&format!("Alpha {number}"));
        w.expect("Download new alpha builds manually from GitHub.");
        w.absent("Preview build");
    } else {
        w.expect("Preview build");
        w.expect("Preview builds do not download app updates.");
    }
    w.absent("Independent software by zXord");
    w.click("About");
    w.expect("Core Launcher");
    w.expect(
        "Unofficial Minecraft launcher. Not affiliated with or approved by Mojang or Microsoft.",
    );
    w.expect("Done");
    w.absent("Save");
    w.click("zXord/Minecraft-Core");
    assert_eq!(w.opened_urls, ["https://github.com/zXord/Minecraft-Core"]);
    w.opened_urls.clear();
    w.click("Report a bug");
    assert_eq!(
        w.opened_urls,
        ["https://github.com/zXord/Minecraft-Core/issues/new"]
    );
    w.absent("Check for updates");
    w.click("Web panel");
    w.expect("Web control panel · Beta");
    w.expect("Start");
    w.absent("Stop");
    w.expect("Enter a username and password.");
    w.click("General");
    w.expect("Done");
    w.absent("Save");
    w.click("Minimize to system tray");
    w.expect("Save");
    w.click("Save");
    assert!(w.app.settings().minimize_to_tray);
    assert!(!w.app.settings().start_on_startup);
    w.click("⚙");
    w.click("Diagnostics");
    w.click("Open app log");
    w.expect("App log");
    w.expect("Export");
    w.expect("Statistics");
    w.click("Filters");
    w.expect("All Levels");
    w.expect("All Instances");
    w.expect("All Categories");
    w.click("Log settings");
    w.expect("Default export format");
    w.expect("Entries in memory");
    w.click("Save");
    w.click("Statistics");
    w.expect("Log statistics");
    w.click("Close");
    w.click("Clear view");
    w.expect("Waiting for new events");
    w.click("Show history");
    w.expect("App log");
    drop(w);
    let saved = Profile::open(profile.path())?;
    assert_eq!(saved.data.extra["loggerSettings"]["maxLogs"], 1000);
    assert_eq!(saved.data.extra["loggerSettings"]["exportFormat"], "json");
    assert!(saved.data.settings.minimize_to_tray);
    assert!(!minecraft_core::panel::Config::load(&saved.data.settings)?.enabled);
    Ok(())
}

#[test]
fn notification_history_survives_restart_and_stale_reviews_cannot_change_an_instance() -> Result<()>
{
    use minecraft_core::packs::notices::{Inbox, Release, Watch};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let game = root.dir("game")?;
    pack::fixture(&game)?;
    let web = minecraft_core::net::Web::new(&root.dir("profile")?)?;
    let file = root.child("archive.mrpack")?;
    pack::create(&file, "v1", &[("mods/example.jar", "owned")])?;
    pack::review(&game, &file, &web)?.apply(
        &web,
        &Default::default(),
        false,
        &Default::default(),
    )?;
    let before = std::fs::read(game.child(minecraft_core::install::MANAGED)?)?;
    let server = Instance::new(Kind::Server, "Friends", game.path())?;
    let id = server.id.clone();
    Profile::open(root.path())?.edit(|data| data.register(server))?;
    let inbox = Inbox::open(&root)?;
    let installed = Release {
        id: "1".into(),
        version: "v1".into(),
        published: 100,
        preview: false,
        assets: None,
        complete: true,
    };
    let update = Release {
        id: "2".into(),
        version: "v2".into(),
        published: 210,
        ..installed.clone()
    };
    let watch = Watch {
        identity: "stale".into(),
        server: id,
        installed,
    };
    inbox.record(&watch, Some(update), 215)?;
    let mut window = Window::open(&root)?;
    window.settle();
    window.size = egui::vec2(800., 600.);
    window.settle();
    window.dock("Content");
    window.click("Modpack");
    let title = window.locate("Core Launcher");
    let notification = window.locate("Notifications (1)");
    assert!(
        !title.intersects(notification),
        "Notification controls overlap the title"
    );
    window.click("Notifications (1)");
    window.expect("Modpack update available");
    window.expect("This notice belongs to a previous installation.");
    window.click("Review details");
    window.expect("The installed pack has changed. Open Modpack to review the current version.");
    assert_eq!(Inbox::open(&root)?.unread(), 0);
    drop(window);
    let mut window = Window::open(&root)?;
    window.settle();
    window.dock("Content");
    window.click("Modpack");
    window.click("Notifications");
    window.expect("Modpack update available");
    window.expect("This notice belongs to a previous installation.");
    assert_eq!(
        std::fs::read(game.child(minecraft_core::install::MANAGED)?)?,
        before
    );
    Ok(())
}

#[test]
fn imported_server_has_java_and_license_controls_and_property_reset_needs_confirmation()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("standalone")?;
    let original=b"level-name=old-world\nserver-port=25595\nonline-mode=true\nwhite-list=true\nmotd=Test\nrcon.password=private\n";
    std::fs::write(game.child("server.properties")?, original)?;
    std::fs::write(game.child("eula.txt")?, b"eula=false\n")?;
    Server {
        version: Some("1.21.1".into()),
        port: 25595,
        ..Default::default()
    }
    .save(&game)?;
    let item = Instance::new(Kind::Server, "Existing", game.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(item))?;
    let mut window = Window::open(&profile)?;
    window.size = egui::vec2(1366., 1700.);
    window.settle();
    window.expect("I accept the Minecraft EULA");
    window.click("Start server");
    assert_eq!(std::fs::read(game.child("eula.txt")?)?, b"eula=false\n");
    assert!(!window.app.running());
    window.click("Profile settings");
    window.expect("Server overview");
    window.expect("Java 21");
    window.click("Properties");
    window.expect("Reload");
    window.click("Defaults");
    window.expect("Restore default properties");
    window.click("Cancel");
    assert_eq!(std::fs::read(game.child("server.properties")?)?, original);
    window.click("Defaults");
    window.click("Restore");
    assert_eq!(std::fs::read(game.child("server.properties")?)?, original);
    std::fs::write(game.child("server.properties.default")?,b"# Original\r\nmotd=Earlier\r\nlevel-name=wrong-world\r\nonline-mode=false\r\nwhite-list=false\r\nserver-port=1\r\nrcon.password=old\r\nenable-rcon=true\r\ncustom-mod=on\r\n")?;
    window.click("Defaults");
    window.click("Restore");
    let props = minecraft_core::properties::Properties::load(&game)?;
    assert_eq!(props.get("server-port"), Some("25595"));
    assert_eq!(props.get("level-name"), Some("old-world"));
    assert_eq!(props.get("online-mode"), Some("true"));
    assert_eq!(props.get("white-list"), Some("true"));
    assert_eq!(props.get("rcon.password"), Some("private"));
    assert_eq!(props.get("motd"), Some("Earlier"));
    assert_eq!(props.get("custom-mod"), Some("on"));
    assert_eq!(props.get("enable-rcon"), None);
    assert_eq!(
        std::fs::read(game.child("server.properties.bak")?)?,
        original
    );
    assert!(props.bytes().starts_with(b"# Original\r\n"));
    assert!(window.output.iter().all(|s| !s.0.contains("private")));
    Ok(())
}

#[test]
fn version_picker_reviews_enabled_mods_and_cancel_writes_nothing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("standalone")?;
    game.dir("mods")?;
    std::fs::write(game.child("mods/one.jar")?, b"existing")?;
    std::fs::write(game.child("mods/two.jar.disabled")?, b"off")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("vanilla".into()),
        ..Default::default()
    }
    .save(&game)?;
    let item = Instance::new(Kind::Server, "Existing", game.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(item))?;
    let mut window = Window::open(&profile)?;
    window.size = egui::vec2(1366., 2150.);
    window.settle();
    window.click("Profile settings");
    window.click("Versions");
    window.expect("Minecraft version");
    window.click("Check compatibility");
    window.expect("Will be disabled (1)");
    window.expect("No compatible version found");
    let row_action = |w: &Window, kind: &str| {
        w.ctx
            .read_response(egui::Id::new(("version-result", 0usize, kind)))
    };
    assert!(row_action(&window, "watch").is_none());
    assert!(row_action(&window, "link").is_none());
    window.click_at(row_action(&window, "details").unwrap().rect.center());
    assert!(
        window
            .output
            .iter()
            .any(|(text, _)| text.contains("This mod was added manually."))
    );
    window.click_at(row_action(&window, "details").unwrap().rect.center());
    assert!(
        !window
            .output
            .iter()
            .any(|(text, _)| text.contains("This mod was added manually."))
    );
    assert!(
        window
            .output
            .iter()
            .any(|s| s.0.contains("one.jar") || s.0 == "one")
    );
    assert!(!game.child("server.jar")?.exists());
    window.click("Update server");
    window.expect("Create restore point before updating");
    window.expect("Update");
    window.click("Create restore point before updating");
    window.click("Cancel");
    window.expect("Will be disabled (1)");
    window.click("Update server");
    window.expect("Create restore point before updating");
    assert!(
        window
            .output
            .iter()
            .any(|(s, _)| s.contains("Incompatible mods will be disabled."))
    );
    assert!(!window.output.iter().any(|s| s.0.contains("two.jar")));
    window.click("Cancel");
    assert_eq!(std::fs::read(game.child("mods/one.jar")?)?, b"existing");
    assert_eq!(std::fs::read(game.child("mods/two.jar.disabled")?)?, b"off");
    assert!(!game.child("server.jar")?.exists());
    assert!(!game.child("eula.txt")?.exists());
    Ok(())
}

#[test]
fn watch_from_the_mod_row_requires_a_target_and_confirmation() -> Result<()> {
    use minecraft_core::{mods, storage::write_json};
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.10".into()),
        network_access: "loopback".into(),
        ..Default::default()
    }
    .save(&game)?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "Watch test", game.path())?))?;
    std::fs::write(game.dir("mods")?.child("blue.jar")?, b"fixture")?;
    write_json(
        &game
            .dir("minecraft-core-manifests")?
            .child("blue.jar.json")?,
        &serde_json::json!({"fileName":"blue.jar","name":"Blue Skies","projectId":"Blue1234","versionId":"version1","versionNumber":"1.1"}),
    )?;
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.click("Mods");
    w.click("Blue Skies");
    w.click("Watch");
    w.expect("1.21.1");
    w.expect("fabric");
    w.expect("0.16.10");
    w.click("Cancel");
    assert!(mods::watches(&game)?.is_empty());
    w.click("Library");
    w.click("Watch");
    w.click("Start watching");
    let saved = mods::watches(&game)?;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].project_id, "Blue1234");
    assert_eq!(saved[0].target.loader_version.as_deref(), Some("0.16.10"));
    w.click("Library");
    w.click("Watch");
    w.expect("Already on your watchlist");
    w.click("Start watching");
    w.expect("Already on your watchlist");
    assert_eq!(mods::watches(&game)?.len(), 1);
    w.click("Cancel");
    w.click("Stop watching");
    assert!(mods::watches(&game)?.is_empty());
    Ok(())
}

#[test]
fn changing_watch_frequency_and_clearing_history_preserves_installed_watch() -> Result<()> {
    use minecraft_core::{mods, storage::write_json};
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("server")?;
    Server::default().save(&game)?;
    mods::watch(
        &game,
        &mods::Watch::new("abcdefgh", "Example", "1.21.1", "fabric", "0.16.0")?,
        true,
    )?;
    write_json(
        &game.child("minecraft-core-configs/mod-availability-history.json")?,
        &serde_json::json!([{"modName":"History","foundAt":"2026-01-02T03:04:05Z","versionFound":"3"}]),
    )?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "Test", game.path())?))?;
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.click("Mods");
    w.click("Watchlist");
    w.absent("Loader version");
    w.click("Alert settings");
    w.click("12 hours");
    w.click("24 hours");
    w.click("Save");
    assert_eq!(w.app.settings().extra["modWatch"]["intervalHours"], 24);
    w.click("Notification history");
    assert!(w.output.iter().any(|row| row.0.contains("Jan 2, 2026")));
    w.click("Clear history");
    w.click("Clear");
    assert!(mods::history(&game)?.is_empty());
    assert_eq!(mods::watches(&game)?.len(), 1);
    Ok(())
}

#[path = "fixtures/pack.rs"]
mod pack;

#[test]
fn managed_mod_list_retains_matching_browsing_and_resource_controls() -> Result<()> {
    use minecraft_core::{job::Job, net::Web, packs::plan::Decisions};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    pack::fixture(&root)?;
    let path = base.child("source.mrpack")?;
    pack::create(&path, "v1", &[("mods/abc.jar", "abc")])?;
    let web = Web::new(&profile)?;
    pack::review(&root, &path, &web)?.apply(&web, &Decisions::new(), false, &Job::default())?;
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1366., 1300.);
    w.settle();
    w.dock("Content");
    w.click("Mods");
    w.expect("abc");
    w.click("Disable");
    assert!(root.child("mods/abc.jar")?.is_file());
    w.click("Manual");
    w.expect("Match on Modrinth");
    w.expect("abc.jar");
    w.expect("Save match");
    w.click("Cancel");
    w.click("Library");
    w.click("Watchlist");
    w.expect("Mod availability");
    w.click("Resource Packs");
    w.expect("Drop .zip files here");
    Ok(())
}

#[test]
fn dashboard_applies_control_edits_on_change_and_preserves_unrelated_settings() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    let mut cfg = Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        ..Default::default()
    };
    cfg.extra.insert("future".into(), serde_json::json!(37));
    cfg.save(&root)?;
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let mut w = Window::open(&profile)?;
    w.click("Server controls");
    w.click("Auto-start server");
    let saved = Server::load(&root)?;
    assert!(saved.auto_start_minecraft);
    assert!(!saved.auto_start_management);
    assert_eq!(saved.content_revision, cfg.content_revision + 1);
    w.click("4");
    w.press(egui::Key::End);
    w.press(egui::Key::Backspace);
    w.tick(vec![Event::Text("6".into())]);
    w.tick(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    w.settle();
    let saved = Server::load(&root)?;
    assert_eq!(saved.max_ram, 6);
    assert_eq!(saved.content_revision, cfg.content_revision + 2);
    assert_eq!(saved.extra["future"], 37);
    w.click("Auto-start server");
    assert!(!Server::load(&root)?.auto_start_minecraft);
    Ok(())
}

#[test]
fn a_committed_change_awaiting_cleanup_is_identified_and_preserved() -> Result<()> {
    use minecraft_core::storage::{sha256, write_json};
    use serde_json::json;
    use std::fs;
    for kind in [Kind::Server, Kind::Client] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let profile = base.dir("profile")?;
        let folder = base.dir("instance")?;
        let item = Instance::new(kind, "Saved change", folder.path())?;
        Profile::open(profile.path())?.edit(|d| d.register(item))?;
        let stage = folder.dir(".minecraft-core-transaction")?;
        let old = stage.child("0.old")?;
        let live = folder.child("options.txt")?;
        fs::write(&old, "original")?;
        fs::write(&live, "replacement")?;
        write_json(
            &stage.child("journal.json")?,
            &json!({"version":1,"entries":[{"path":"options.txt","before":sha256(&old)?,"after":sha256(&live)?}]}),
        )?;
        fs::write(stage.child("committed")?, b"1")?;
        let mut w = Window::open(&profile)?;
        w.expect("Your changes were saved. Clear the temporary files to continue.");
        w.click("Finish cleanup");
        assert_eq!(fs::read(live)?, b"replacement");
        assert!(!stage.path().exists());
        w.expect(if kind == Kind::Server {
            "Start server"
        } else {
            "Sign in with Microsoft"
        });
    }
    Ok(())
}

#[test]
fn unpaired_clients_and_plain_servers_offer_recovery_before_loading_interrupted_settings()
-> Result<()> {
    use minecraft_core::profile::{CLIENT_CONFIG, SERVER_CONFIG};
    use minecraft_core::storage::{sha256, write_json};
    use serde_json::json;
    use std::fs;
    for kind in [Kind::Server, Kind::Client] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let profile = base.dir("profile")?;
        let folder = base.dir("instance")?;
        let item = Instance::new(kind, "Pending", folder.path())?;
        Profile::open(profile.path())?.edit(|d| d.register(item))?;
        let key = if kind == Kind::Server {
            SERVER_CONFIG
        } else {
            CLIENT_CONFIG
        };
        let stage = folder.dir(".minecraft-core-transaction")?;
        let old = stage.child("0.old")?;
        fs::write(&old, b"{}")?;
        write_json(
            &stage.child("journal.json")?,
            &json!({"version":1,"entries":[{"path":key,"before":sha256(&old)?,"after":null}]}),
        )?;
        let mut w = Window::open(&profile)?;
        w.expect("Recover files");
        assert!(
            !w.output
                .iter()
                .any(|(label, _)| label == "Start server" || label == "Sign in with Microsoft")
        );
        w.click("Recover files");
        assert_eq!(fs::read(folder.child(key)?)?, b"{}");
        assert!(!stage.path().exists());
        w.expect(if kind == Kind::Server {
            "Start server"
        } else {
            "Sign in with Microsoft"
        });
    }
    Ok(())
}

impl Window {
    fn absent(&self, text: &str) {
        assert!(
            !self.output.iter().any(|(s, _)| s == text),
            "Still displaying {text}"
        );
    }
}
fn sidebar_window(root: &Root) -> Result<Window> {
    let server = Instance::new(Kind::Server, "First", root.dir("game")?.path())?;
    Profile::open(root.path())?.edit(|data| data.register(server))?;
    let mut w = Window::open(root)?;
    w.size = egui::vec2(800., 600.);
    w.settle();
    w.click("Instances menu");
    w.expect("Profiles & servers");
    Ok(w)
}

#[test]
fn escape_dismisses_one_layer_at_a_time_without_renaming_the_instance() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = sidebar_window(&root)?;
    let profile: minecraft_core::profile::Data =
        minecraft_core::storage::read_json(&root.child("config/minecraft-core-config.json")?)?;
    let rename = egui::Id::new(("rename", &profile.instances[0].id));
    w.click_at(w.ctx.read_response(rename).unwrap().rect.center());
    w.expect("Server name");
    w.press(egui::Key::Escape);
    w.expect("Profiles & servers");
    w.expect("First");
    w.absent("Server name");
    w.press(egui::Key::Escape);
    w.absent("Profiles & servers");
    Ok(())
}

#[test]
fn settings_keep_pointer_actions_and_escape_out_of_the_covered_dashboard() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = sidebar_window(&root)?;
    // The instance drawer covers the dashboard until the backdrop is clicked.
    w.click("⚙");
    w.absent("Profiles & servers");
    w.absent("App settings");
    w.click("⚙");
    w.expect("App settings");
    let save = w.locate("Done");
    assert!(save.bottom() <= 600.0 && save.left() >= 0.0 && save.right() <= 800.0);
    // The settings modal covers the drawer toggle even after resizing.
    w.size = egui::vec2(1200., 800.);
    w.settle();
    let close = w
        .ctx
        .read_response(egui::Id::new("close-settings"))
        .expect("Close settings");
    w.click_at(close.rect.center());
    w.absent("Profiles & servers");
    w.absent("App settings");
    w.click("⚙");
    w.expect("App settings");
    w.press(egui::Key::Escape);
    w.absent("App settings");
    w.absent("Profiles & servers");
    Ok(())
}

#[test]
fn slash_focuses_the_installed_mod_filter_and_does_not_insert_a_slash() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = sidebar_window(&root)?;
    w.press(egui::Key::Escape);
    std::fs::write(root.dir("game/mods")?.child("example.jar")?, b"fixture")?;
    w.dock("Content");
    w.click("Mods");
    w.expect("Search mods ( / )");
    w.tick(vec![
        Event::Key {
            key: egui::Key::Slash,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        Event::Text("/".into()),
    ]);
    w.tick(vec![Event::Text("SearchTest".into())]);
    w.settle();
    w.expect("SearchTest");
    w.tick(vec![Event::Text("/suffix".into())]);
    w.settle();
    w.expect("SearchTest/suffix");
    Ok(())
}

#[cfg(windows)]
#[test]
fn stopping_the_browser_panel_persists_when_auto_start_was_selected() -> Result<()> {
    use minecraft_core::panel::Config;
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let server = Instance::new(Kind::Server, "Private", root.dir("game")?.path())?;
    let address = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let mut config = Config {
        auto_start: true,
        local_only: true,
        username: "tester".into(),
        port: address.port(),
        ..Default::default()
    };
    config.set_password(&uuid::Uuid::new_v4().to_string())?;
    Profile::open(root.path())?.edit(|data| {
        data.register(server)?;
        config.save(&mut data.settings)
    })?;
    let mut w = Window::open(&root)?;
    w.size = egui::vec2(1400., 1250.);
    w.settle();
    w.click("⚙");
    w.click("Web panel");
    let click_panel = |w: &mut Window, text: &str| {
        let pos = w
            .output
            .iter()
            .rev()
            .find(|(label, _)| label == text)
            .unwrap()
            .1
            .center();
        w.tick(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            w.tick(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
        w.settle();
    };
    click_panel(&mut w, "Start");
    w.expect("Browser panel started.");
    assert!(Config::load(w.app.settings())?.enabled);
    assert!(std::net::TcpListener::bind(address).is_err());
    click_panel(&mut w, "Stop");
    w.expect("Browser panel stopped.");
    assert!(
        !Config::load(w.app.settings())?.enabled,
        "Stop did not persist"
    );
    assert!(std::net::TcpListener::bind(address).is_ok());
    w.click("Done");
    drop(w);
    let profile = Profile::open(root.path())?;
    let saved = Config::load(&profile.data.settings)?;
    assert!(!saved.enabled);
    assert!(
        saved.auto_start,
        "Keep the user's preference if they choose Start again"
    );
    assert!(saved.password.starts_with("dpapi:1:"));
    Ok(())
}

#[test]
fn separate_player_inputs_add_and_remove_only_the_requested_entry() -> Result<()> {
    use minecraft_core::players::List;
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    std::fs::write(game.child("server.properties")?, "online-mode=false\n")?;
    let instance = Instance::new(Kind::Server, "Game", game.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(instance))?;
    let mut view = Window::open(&profile)?;
    view.dock("Players");
    let add = |window: &Window, title: &str| {
        window
            .ctx
            .read_response(egui::Id::new(("add-player", title)))
            .expect("list action")
            .rect
    };
    for (title, value) in [("Whitelist", "River"), ("Operators", "BackupOperator")] {
        let r = add(&view, title);
        view.click_at(r.left_center() - egui::vec2(35., 0.));
        view.tick(vec![Event::Text(value.into())]);
        view.settle();
        view.expect(value);
    }
    view.click_at(add(&view, "Whitelist").center());
    assert!(List::Whitelist.contains(&game, "River")?);
    assert!(!List::Operators.contains(&game, "BackupOperator")?);
    view.expect("BackupOperator");
    view.click("✕");
    assert!(List::Whitelist.read(&game)?.is_empty());
    view.expect("BackupOperator");
    view.click_at(add(&view, "Operators").center());
    assert!(List::Operators.contains(&game, "BackupOperator")?);
    assert!(List::Banned.read(&game)?.is_empty());
    Ok(())
}

#[test]
fn properties_search_and_restart_save_independently() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    let item = Instance::new(Kind::Server, "Test", game.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let path = game.child("server.properties")?;
    let before =
        b"# preserve me\nmax-players=20\nonline-mode=false\nrcon.password=private\nmotd=Test\n";
    std::fs::write(&path, before)?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 800.);
    w.settle();
    w.click("Profile settings");
    w.click("Properties");
    w.absent("Max Players:");
    w.click("Search properties...");
    w.tick(vec![egui::Event::Text("authentication".into())]);
    w.settle();
    w.expect("Online Mode (Authentication):");
    w.absent("Max Players:");
    let y = w.locate("Online Mode (Authentication):").center().y;
    if y > 690. {
        w.scroll(480. - y);
    }
    let checkbox = w
        .ctx
        .read_response(egui::Id::new(("server-property", "online-mode")))
        .expect("Online mode property");
    w.click_at(checkbox.rect.left_center() + egui::vec2(8., 0.));
    w.click("Overview");
    w.click("Auto-restart server on crash");
    assert!(Server::load(&game)?.auto_restart.enabled);
    assert_eq!(std::fs::read(&path)?, before);
    w.click("Properties");
    w.click("Save changes");
    let after = std::fs::read_to_string(&path)?;
    assert!(after.contains("online-mode=true"), "{after}");
    let locked = w
        .ctx
        .read_response(egui::Id::new(("server-property", "online-mode")))
        .expect("protected online mode");
    w.click_at(locked.rect.left_center() + egui::vec2(8., 0.));
    assert_eq!(std::fs::read_to_string(&path)?, after);
    assert!(after.contains("# preserve me") && after.contains("rcon.password=private"));
    assert!(w.output.iter().all(|(s, _)| !s.contains("private")));
    Ok(())
}

#[test]
fn one_visible_mod_tracks_both_destinations_and_the_server_update_preference() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let server = base.dir("server")?;
    let id = Instance::new(Kind::Server, "Mods", server.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(id))?;
    let a = server.dir("mods")?.child("sample.jar")?;
    let b = server.dir("client/mods")?.child("sample.jar")?;
    for file in [&a, &b] {
        std::fs::write(file, b"test")?;
    }
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 800.);
    w.settle();
    w.dock("Content");
    w.click("Mods");
    w.expect("Client & Server");
    w.expect("Mod Name (1)");
    w.click("Mod tools");
    w.click("Auto-check updates");
    if egui::Popup::is_any_open(&w.ctx) {
        w.press(egui::Key::Escape);
    }
    w.click("Disable");
    assert!(!a.exists() && !b.exists());
    w.click("Enable");
    assert!(a.is_file() && b.is_file());
    w.click("Client & Server");
    w.click("Client Only");
    assert!(!a.exists() && b.exists());
    w.expect("Choose files");
    w.click("Mod tools");
    w.click("Show drop zone");
    w.expect("Drop .jar files here");
    w.expect("Choose files");
    drop(w);
    let saved = Profile::open(profile.path())?;
    assert_eq!(
        saved.data.instances[0].extra["autoUpdateChecksEnabled"],
        false
    );
    Ok(())
}

#[test]
fn files_only_import_flows_from_overview_through_review_to_history() -> Result<()> {
    use std::{fs, io::Write};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    Server::default().save(&root)?;
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let pack = base.child("loose.zip")?;
    let mut zip = zip::ZipWriter::new(fs::File::create(&pack)?);
    zip.start_file("config/file.txt", zip::write::SimpleFileOptions::default())?;
    zip.write_all(b"user data")?;
    drop(zip.finish()?);
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.click("Modpack");
    w.click("Import files only");
    w.drop_file(pack);
    w.expect("Archive details");
    w.click("Import files only");
    w.expect("Files only");
    w.expect("1 added");
    w.click("View files");
    w.expect("config/file.txt");
    w.click("Hide files");
    assert!(!root.child("config/file.txt")?.exists());
    w.absent("I accept the Minecraft EULA");
    w.click("Import files");
    w.expect("Files imported");
    w.click("Activity log");
    w.expect("Queued");
    w.click("Modpack overview");
    w.expect("Files imported");
    assert_eq!(
        fs::read_to_string(root.child("config/file.txt")?)?,
        "user data"
    );
    assert!(!root.child("eula.txt")?.exists());
    w.click("History");
    w.expect("Modpack history");
    assert_eq!(minecraft_core::packs::state::history(&root)?.len(), 1);
    Ok(())
}

#[test]
fn instance_dialog_keeps_focus_on_cancel_and_blocks_clicks_behind_it() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let instance = Instance::new(Kind::Server, "Test Server", root.dir("game")?.path())?;
    Profile::open(root.path())?.edit(|data| data.register(instance))?;
    let mut w = Window::open(&root)?;
    w.click("Profile settings");
    w.click("Reset & remove");
    w.click("Remove server");
    let text = "Remove “Test Server” from Core Launcher? Its files will stay where they are.";
    w.expect(text);
    w.expect("Remove entry");
    w.click_at(egui::pos2(18., 17.));
    w.expect(text);
    w.absent("Profiles & servers");
    w.press(egui::Key::Escape);
    w.absent(text);
    w.click("Remove server");
    w.press(egui::Key::Enter);
    w.absent(text);
    w.expect("Remove server");
    drop(w);
    assert_eq!(Profile::open(root.path())?.data.instances.len(), 1);
    Ok(())
}

#[test]
fn recovery_can_refresh_an_instance_which_was_restored_in_another_window() -> Result<()> {
    use minecraft_core::{
        profile::SERVER_CONFIG,
        storage::{sha256, write_json},
        transaction,
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let folder = base.dir("interrupted")?;
    let item = Instance::new(Kind::Server, "Server under recovery", folder.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let stage = folder.dir(".minecraft-core-transaction")?;
    let old = stage.child("0.old")?;
    std::fs::write(&old, b"{}")?;
    write_json(
        &stage.child("journal.json")?,
        &serde_json::json!({"version":1,"entries":[
            {"path":SERVER_CONFIG,"before":sha256(&old)?,"after":null}
        ]}),
    )?;
    let mut w = Window::open(&profile)?;
    w.expect("Recover your server");
    w.absent("Manual review required");
    w.click("Check again");
    w.expect("Recover files");
    w.absent("Start");
    transaction::recover(&folder)?;
    w.click("Check again");
    w.expect("Start server");
    w.absent("Recover files");
    Ok(())
}

#[test]
fn detached_server_keeps_the_original_manifest_and_restore_point_actions() -> Result<()> {
    use minecraft_core::{
        job::Job,
        net::Web,
        packs::{
            plan::{Decisions, Review},
            state,
        },
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let root = base.dir("server")?;
    pack::fixture(&root)?;
    let path = base.child("example.mrpack")?;
    pack::create(&path, "v1", &[("mods/abc.jar", "abc")])?;
    let web = Web::new(&profile)?;
    let job = Job::default();
    pack::review(&root, &path, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    let active = state::read(&root, Kind::Server)?.unwrap();
    Review::remove(&root, Kind::Server, false, &job)?.apply(
        &web,
        &Decisions::new(),
        false,
        &job,
    )?;
    assert!(state::read(&root, Kind::Server)?.is_none());
    let data: serde_json::Value =
        minecraft_core::storage::read_json(&root.child(".minecraft-core-state/modpack.json")?)?;
    assert_eq!(data["manifestId"], active.manifest.unwrap());
    assert_eq!(data["modpackManaged"], false);
    assert!(data.get("lifecycleMode").is_none());
    assert_eq!(std::fs::read(root.child("mods/abc.jar")?)?, b"abc");
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    Profile::open(profile.path())?.edit(|d| d.register(item))?;
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.click("Modpack");
    w.expect("Detached");
    w.absent("Actions");
    w.absent("Versions");
    w.click("Choose restore point");
    w.expect("Choose a restore point");
    w.click("Before detaching the modpack");
    w.expect("Review server restore");
    w.click("Restore points");
    w.expect("Choose a restore point");
    w.click("Back to Modpack overview");
    w.expect("Detached");
    assert!(!state::active(&root, Kind::Server)?);
    Ok(())
}

#[test]
fn sidebar_rename_uses_inline_controls_and_preserves_selection_and_folders() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let first = Root::create(&tmp.path().join("server"))?;
    let other = Root::create(&tmp.path().join("guest"))?;
    let server = Instance::new(Kind::Server, "Host", first.path())?;
    let id = server.id.clone();
    let client = Instance::new(Kind::Client, "Guest", other.path())?;
    let selected = client.id.clone();
    let config = other.child("client-config.json")?;
    minecraft_core::storage::write_json(
        &config,
        &serde_json::json!({"clientId":"registered-client","clientName":"Guest","custom":{"data":17},"sessionToken":"test-value"}),
    )?;
    Profile::open(profile.path())?.edit(|data| {
        data.register(server)?;
        data.register(client)
    })?;
    let mut w = Window::open(&profile)?;
    w.click("Instances menu");
    let rename = egui::Id::new(("rename", &id));
    for (key, value) in [(egui::Key::Escape, "Stay"), (egui::Key::Enter, "West")] {
        let edit = w.ctx.read_response(rename).expect("rename button").rect;
        w.click_at(edit.center());
        w.settle();
        w.expect("Server name");
        w.expect("Save");
        w.expect("Cancel");
        w.tick(vec![
            Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            Event::Text(value.into()),
        ]);
        w.tick(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        w.settle();
        w.expect("Profiles & servers");
        let saved: minecraft_core::profile::Data = minecraft_core::storage::read_json(
            &profile.child("config/minecraft-core-config.json")?,
        )?;
        assert_eq!(
            saved.instances[0].name,
            if key == egui::Key::Escape {
                "Host"
            } else {
                "West"
            }
        );
        assert_eq!(saved.instances[0].path, first.path());
        assert_eq!(saved.selected().unwrap().id, selected);
    }
    let edit = w
        .ctx
        .read_response(egui::Id::new(("rename", &selected)))
        .unwrap()
        .rect;
    w.click_at(edit.center());
    w.expect("Client name");
    let field = w
        .ctx
        .read_response(egui::Id::new("rename-input"))
        .unwrap()
        .rect;
    w.click_at(field.right_center() - egui::vec2(14., 0.));
    w.tick(vec![Event::Text("QA".into())]);
    let save = w
        .ctx
        .read_response(egui::Id::new(("edit-instance", "Save")))
        .unwrap()
        .rect;
    w.click_at(save.center());
    w.settle();
    let config: serde_json::Value = minecraft_core::storage::read_json(&config)?;
    let saved: minecraft_core::profile::Data =
        minecraft_core::storage::read_json(&profile.child("config/minecraft-core-config.json")?)?;
    assert_eq!(config["clientName"], "GuestQA");
    assert_eq!(config["clientId"], "registered-client");
    assert_eq!(config["custom"]["data"], 17);
    assert_eq!(config["sessionToken"], "test-value");
    assert_eq!(saved.instances[1].extra["clientName"], "GuestQA");
    assert_eq!(saved.instances[1].name, "GuestQA");
    Ok(())
}

#[test]
fn version_review_keeps_installed_modrinth_links_and_target_specific_watches() -> Result<()> {
    use minecraft_core::{mods, storage::write_json};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("standalone")?;
    std::fs::write(game.dir("mods")?.child("one.jar")?, b"one")?;
    write_json(
        &game
            .dir("minecraft-core-manifests")?
            .child("one.jar.json")?,
        &serde_json::json!({"projectId":"OneOne12","versionId":"example1","name":"Example","versionNumber":"1.0"}),
    )?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("vanilla".into()),
        ..Default::default()
    }
    .save(&game)?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "Existing", game.path())?))?;
    let other = mods::Watch::new("OneOne12", "Example", "1.20.1", "fabric", "0.16.0")?;
    mods::watch(&game, &other, true)?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 2450.);
    w.settle();
    w.click("Profile settings");
    w.click("Versions");
    w.click("Check compatibility");
    w.expect("Will be disabled (1)");
    let action = |w: &Window, kind: &str| {
        w.ctx
            .read_response(egui::Id::new(("version-result", 0usize, kind)))
            .expect("Modrinth project controls")
            .rect
            .center()
    };
    action(&w, "link");
    w.click_at(action(&w, "watch"));
    assert_eq!(mods::watches(&game)?.len(), 2);
    w.click("Watched mods");
    w.expect("Watched mods (2)");
    w.click_at(action(&w, "watch"));
    w.expect("Watched mods (1)");
    let left = mods::watches(&game)?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].target.mc, "1.20.1");
    w.click("Unwatch");
    w.expect("Use the bell beside a mod to watch for a compatible release.");
    w.click_at(action(&w, "watch"));
    w.expect("Watched mods (1)");
    w.click("Unwatch");
    w.expect("Use the bell beside a mod to watch for a compatible release.");
    w.click_at(action(&w, "watch"));
    assert_eq!(mods::watches(&game)?.len(), 1);
    Ok(())
}

#[test]
#[ignore = "Updates a temporary Minecraft 1.21.1 server through Settings using a previously accepted QA server."]
fn native_settings_checks_updates_disables_and_closes_the_receipt() -> Result<()> {
    use minecraft_core::{backup, install, job::Job};
    use std::{fs, path::Path, time::Instant};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("standalone")?;
    let old = Root::open(Path::new(&std::env::var("MC_QA_SERVER")?))?;
    assert_eq!(install::server_version(&old)?.as_deref(), Some("1.21.1"));
    assert!(install::eula_accepted(&old)?);
    for name in ["server.jar", "eula.txt"] {
        fs::copy(old.child(name)?, game.child(name)?)?;
    }
    fs::write(game.dir("mods")?.child("example.jar")?, b"manual")?;
    fs::write(game.dir("world")?.child("level.dat")?, b"level")?;
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        ..Default::default()
    }
    .save(&game)?;
    Profile::open(profile.path())?
        .edit(|d| d.register(Instance::new(Kind::Server, "Existing", game.path())?))?;
    let mut w = Window::open(&profile)?;
    w.click("Profile settings");
    w.click("Versions");
    w.click("Check compatibility");
    w.scroll(-5000.);
    w.expect("Will be disabled (1)");
    w.click("Update server");
    w.expect("Create restore point before updating");
    w.click("Update");
    let start = Instant::now();
    while w.app.busy() && start.elapsed().as_secs() < 420 {
        std::thread::sleep(std::time::Duration::from_millis(180));
        w.tick(vec![]);
    }
    assert!(!w.app.busy(), "Version update timed out");
    w.settle();
    w.expect("Server updated");
    w.expect("Disabled mods (1)");
    assert_eq!(
        install::verify_runtime(&game, &Job::default())?
            .unwrap()
            .minecraft_version,
        "1.21.1"
    );
    assert!(
        backup::list(&game)?
            .iter()
            .any(|b| b.trigger == "before-version-change")
    );
    assert_eq!(fs::read(game.child("world/level.dat")?)?, b"level");
    assert_eq!(
        fs::read(game.child("mods/example.jar.disabled")?)?,
        b"manual"
    );
    assert!(!game.child("mods/example.jar")?.exists());
    w.click("Done");
    assert!(!w.output.iter().any(|(label, _)| label == "Server updated"));
    w.click("Check compatibility");
    w.expect("No enabled mods need changes.");
    Ok(())
}

#[test]
#[ignore = "Downloads a compatible Sodium release through the native Mods screen on a disposable server"]
fn updating_the_disabled_client_copy_does_not_replace_the_server_copy() -> Result<()> {
    use minecraft_core::{
        job::Job,
        mods::{Location, Store},
        storage::write_json,
    };
    use serde_json::json;
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.10".into()),
        network_access: "loopback".into(),
        ..Default::default()
    }
    .save(&game)?;
    let instance = Instance::new(Kind::Server, "Split copies", game.path())?;
    Profile::open(profile.path())?.edit(|p| p.register(instance))?;
    for (prefix, title, suffix) in [("", "A server", ""), ("client/", "Z client", ".disabled")] {
        let file = game
            .dir(&format!("{prefix}mods"))?
            .child(&format!("old.jar{suffix}"))?;
        fs::write(file, title)?;
        write_json(
            &game
                .dir(&format!("{prefix}minecraft-core-manifests"))?
                .child("old.jar.json")?,
            &json!({"fileName":"old.jar","name":title,"projectId":"AANobbMI","versionId":"older","versionNumber":"old"}),
        )?;
    }
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.click("Mods");
    w.expect("A server");
    w.expect("Z client");
    let check = w
        .ctx
        .read_response(egui::Id::new(("mod-action", "Check for updates")))
        .unwrap()
        .rect
        .center();
    w.click_at(check);
    let badge = |w: &Window| {
        let slot = w
            .ctx
            .read_response(egui::Id::new(("dock", "Content")))
            .expect("Content tab")
            .rect;
        w.output
            .iter()
            // These copies have different bytes and enablement states. Each
            // is a separate update, even though the filename is identical.
            .any(|(name, rect)| name == "2" && slot.contains(rect.center()))
    };
    let start = std::time::Instant::now();
    while !badge(&w) && start.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        w.tick(vec![]);
    }
    assert!(badge(&w), "Expected two independent Content updates");
    w.dock("Server");
    assert!(badge(&w), "Changing tabs lost the Mods notification");
    w.dock("Content");
    w.click("Mods");
    assert!(badge(&w));
    let y = w.locate("Z client").center().y;
    let action = w
        .output
        .iter()
        .find(|(text, rect)| {
            (text == "Update" || text.starts_with('↑')) && (rect.center().y - y).abs() < 25.
        })
        .expect("client row update")
        .1
        .center();
    w.click_at(action);
    w.click("Enable and update");
    assert_eq!(fs::read(game.child("mods/old.jar")?)?, b"A server");
    assert!(!game.child("client/mods/old.jar.disabled")?.exists());
    let store = Store::new(&game, Kind::Server);
    let client = store.list(Location::Shared, &Job::default())?;
    let item = client.iter().find(|i| i.project_id == "AANobbMI").unwrap();
    assert!(item.enabled && item.version_id != "older");
    assert!(store.disabled()?.is_empty());
    Ok(())
}

#[test]
fn log_details_copy_each_part_and_export_only_the_sanitized_record() -> Result<()> {
    use serde_json::{Value, json};
    let tmp = tempfile::tempdir()?;
    let profile = Root::open(tmp.path())?;
    let log = profile.dir("logs")?.child("application.jsonl")?;
    let entry = json!({
        "at":"2026-12-18 15:34:53","error":true,"level":"error",
        "text":"Server failed","instance":"Lobby","category":"server",
        "id":42,"source":"Server","stackTrace":"main.rs:12",
        "data":{"attempt":3,"nested":{"refreshToken":"not-for-display","detail":"Stopped"}}
    });
    let mut previous = entry.clone();
    previous["id"] = json!(41);
    previous["stackTrace"] = json!("previous.rs:123");
    std::fs::write(log, format!("{previous}\n{entry}\n"))?;
    Profile::open(profile.path())?.edit(|p| {
        p.register(Instance::new(
            Kind::Server,
            "Lobby",
            profile.dir("example")?.path(),
        )?)
    })?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1450., 1600.);
    w.settle();
    w.click("⚙");
    w.click("Diagnostics");
    w.click("Open app log");
    w.click("Server failed");
    w.expect("Entry details");
    let copy = |w: &mut Window, name: &str| {
        let button = w
            .ctx
            .read_response(egui::Id::new(("log-tool", name)))
            .unwrap_or_else(|| panic!("Missing {name}"));
        w.clipboard = None;
        w.click_at(button.rect.center());
        w.clipboard
            .take()
            .unwrap_or_else(|| panic!("No clipboard data for {name}"))
    };
    let full = copy(&mut w, "Copy full log entry to clipboard");
    assert!(!full.contains("not-for-display"));
    let copied: Value = serde_json::from_str(&full)?;
    assert_eq!(copied["id"], 42);
    assert_eq!(copied["message"], "Server failed");
    assert_eq!(copied["level"], "error");
    assert_eq!(copied["instanceId"], "Lobby");
    assert_eq!(copied["source"], "Server");
    assert_eq!(copied["stackTrace"], "main.rs:12");
    assert_eq!(copy(&mut w, "Copy message to clipboard"), "Server failed");
    assert_eq!(copy(&mut w, "Copy stack trace to clipboard"), "main.rs:12");
    let context = copy(&mut w, "Copy context data to clipboard");
    assert!(!context.contains("not-for-display"));
    let data: Value = serde_json::from_str(&context)?;
    assert_eq!(data["attempt"], 3);
    assert_eq!(data["nested"]["detail"], "Stopped");
    // Repeated errors can arrive within the same second with different context.
    let second = w
        .output
        .iter()
        .filter(|(s, _)| s == "Server failed")
        .nth(1)
        .unwrap()
        .1;
    w.click_at(second.center());
    assert_eq!(
        copy(&mut w, "Copy stack trace to clipboard"),
        "previous.rs:123"
    );
    assert!(
        w.output
            .iter()
            .all(|(text, _)| !text.contains("not-for-display"))
    );
    Ok(())
}
