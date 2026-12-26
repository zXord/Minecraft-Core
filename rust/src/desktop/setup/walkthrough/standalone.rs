use super::*;

mod deletion;
mod personal;
mod versions;
use crate::profile::{CLIENT_CONFIG, Instance};
use crate::storage::{read_json, write_json};
use serde_json::{Value, json};

// An unpaired invite, a damaged connection and a deliberate menu launch
// have different behavior even though none has a live session.
fn local_client(base: &Root) -> Result<Window> {
    let mut w = Window::open(&base.dir("launcher")?)?;
    let game = base.dir("Mindplex")?;
    let mut item = Instance::new(Kind::Client, "Mindplex", game.path())?;
    item.extra.insert("clientMode".into(), json!("standalone"));
    write_json(
        &game.child(CLIENT_CONFIG)?,
        &json!({
            "standaloneRuntime":crate::runtime::Runtime::new("1.21.1", "fabric", "0.16.12")?,
            "autoConnect":false
        }),
    )?;
    crate::auth::test_account().save(&w.app.hub.profile, &item.id)?;
    w.app.register(item)?;
    w.settle();
    Ok(w)
}

#[test]
#[ignore = "Exercises the standalone mod review in a disposable profile with Modrinth files"]
fn native_personal_mod_update_reviews_its_linked_dependency() -> Result<()> {
    use crate::{
        job::Job,
        mods::{self, Location, Store, compatibility::Review},
        runtime::Runtime,
    };
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let mut w = Window::open(&base.dir("launcher")?)?;
    w.size = egui::vec2(1200., 800.);
    let request = mods::fixtures::seed_pinned_pair(&base, &w.app.hub.web)?;
    let game = base.dir("client")?;
    let mut player = Instance::new(Kind::Client, "Local", game.path())?;
    player
        .extra
        .insert("clientMode".into(), json!("standalone"));
    let target = Runtime::new(&request.mc, &request.loader, "0.19.3")?;
    write_json(
        &game.child(CLIENT_CONFIG)?,
        &json!({
            "standaloneRuntime": target, "autoConnect":false
        }),
    )?;
    crate::auth::test_account().save(&w.app.hub.profile, &player.id)?;
    w.app.register(player)?;
    w.dock("Content");
    let job = Job::default();
    let store = Store::new(&game, Kind::Client);
    let old = store
        .list(Location::Mods, &job)?
        .into_iter()
        .find(|m| m.project_id == request.release.project)
        .context("Missing test mod")?;
    let mut report = Review::example(&game, target);
    report.updates = vec![(old, request.release)];
    w.app.content.set_client_updates(&report);
    w.settle();
    w.click("Linked");
    w.wait_for_step("Update files")?;
    w.expect("Needed by Iris Shaders");
    w.expect("Sodium");
    w.click("Update files");
    w.wait_for_step("Mod Name")?;
    let items = store.list(Location::Mods, &job)?;
    ensure!(items.len() == 2 && items.iter().all(|m| m.enabled));
    for id in ["sZbVsl2Q", "tZQ3jqnf"] {
        ensure!(items.iter().any(|m| m.version_id == id));
    }
    ensure!(!game.child("client/mods")?.exists());
    Ok(())
}

#[test]
#[ignore = "Isolated standalone profile, real public catalog and files"]
fn native_personal_linked_update_opens_from_the_library_dependency() -> Result<()> {
    use crate::{
        job::Job,
        mods::{self, Location, Store, compatibility::Review},
        runtime::Runtime,
    };
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let mut w = Window::open(&base.dir("launcher")?)?;
    w.size = egui::vec2(1200., 800.);
    mods::fixtures::seed_linked_updates(&base, &w.app.hub.web)?;
    let game = base.dir("client")?;
    let mut player = Instance::new(Kind::Client, "Local", game.path())?;
    player
        .extra
        .insert("clientMode".into(), json!("standalone"));
    let target = Runtime::new("26.1.2", "fabric", "0.19.3")?;
    write_json(
        &game.child(CLIENT_CONFIG)?,
        &json!({"standaloneRuntime":target,"autoConnect":false}),
    )?;
    crate::auth::test_account().save(&w.app.hub.profile, &player.id)?;
    w.app.register(player)?;
    w.dock("Content");
    let job = Job::default();
    let store = Store::new(&game, Kind::Client);
    let before = store.list(Location::Mods, &job)?;
    let report = Review::check(&game, &target, &before, &[], &w.app.hub.web, &job)?;
    ensure!(
        report.errors.is_empty()
            && ["5H9TsVy4", "Zt3LPI0b"]
                .iter()
                .all(|id| report.updates.iter().any(|(_, file)| file.id == *id))
    );
    w.app.content.set_client_updates(&report);
    w.settle();
    w.click("Linked");
    w.wait_for_step("Update together")?;
    w.expect("Review linked updates");
    w.click("Update together");
    w.wait_for_step("Mod Name")?;
    let items = store.list(Location::Mods, &job)?;
    ensure!(items.len() == 5 && items.iter().all(|m| m.enabled));
    for id in ["5H9TsVy4", "Zt3LPI0b", "vf7UgZpC", "CKhti9T9", "eWibLX0f"] {
        ensure!(items.iter().any(|m| m.version_id == id));
    }
    ensure!(!game.child("client/mods")?.exists());
    Ok(())
}

#[test]
fn personal_library_sorts_titles_and_reveals_a_hidden_search_result() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = local_client(&root)?;
    let game = w.app.root()?;
    for file in ["Alpine.jar", "Ember.jar", "Birch.jar.disabled"] {
        std::fs::write(game.dir("mods")?.child(file)?, file)?;
    }
    w.dock("Content");
    w.expect("Mod Name");
    w.click("Mod Name");
    assert!(w.locate("Ember.jar").top() < w.locate("Alpine.jar").top());
    w.click("Enabled mods (2)");
    assert!(!w.output.iter().any(|(s, _)| s == "Alpine.jar"));
    w.click("Disabled mods (1)");
    assert!(!w.output.iter().any(|(s, _)| s == "Birch.jar"));
    w.press(egui::Key::Slash);
    w.tick(vec![Event::Text("Birch".into())]);
    w.settle();
    w.expect("Birch.jar");
    w.click("Enable");
    assert!(game.child("mods/Birch.jar")?.is_file());
    Ok(())
}

#[test]
fn play_offers_repair_for_partial_game_files_and_returns_to_ready() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    w.expect("Install & play");
    let root = w.app.root()?;
    let version = root.dir("versions/1.21.1")?;
    std::fs::write(version.child("1.21.1.jar")?, b"base")?;
    write_json(&version.child("1.21.1.json")?, &json!({"id":"1.21.1"}))?;
    let id = "1.21.1-fabric0.16.12";
    write_json(
        &root
            .dir(&format!("versions/{id}"))?
            .child(&format!("{id}.json"))?,
        &json!({"id":id, "inheritsFrom":"1.21.1", "libraries":[{"name":"test:lib:1"}]}),
    )?;
    w.app.refresh();
    w.settle();
    w.expect("Repair files");
    no_host(&w);
    w.dock("Settings");
    w.click("Game files");
    w.expect("Repair files");
    w.expect("Minecraft 1.21.1  ·  Repair needed");
    std::fs::write(
        root.dir("libraries/test/lib/1")?.child("lib-1.jar")?,
        b"library",
    )?;
    w.app.refresh();
    w.dock("Play");
    w.expect("Ready");
    assert!(!w.output.iter().any(|(s, _)| s == "Repair files"));
    Ok(())
}

fn no_host(w: &Window) {
    for (s, _) in &w.output {
        for host in [
            "invite",
            "reconnect",
            "disconnected",
            "players online",
            "server stopped",
            "server connection",
            "host & player",
            "shared by this server",
            "server unavailable",
            "connect to",
            "server files",
            "from the server",
            "server pack",
            "your host",
        ] {
            assert!(
                !s.to_lowercase().contains(host),
                "Host control leaked into this profile: {s}"
            );
        }
    }
    assert!(w.app.friend.session.is_none() && !w.app.friend.paired());
}

#[test]
fn standalone_running_and_removal_use_profile_controls() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    w.click("Instances menu");
    w.expect("Profiles & servers");
    w.expect("Add profile or server");
    w.expect("Minecraft profile");
    w.press(egui::Key::Escape);
    w.dock("Settings");
    w.click("Game files");
    w.click("Remove profile…");
    w.expect("Remove profile");
    no_host(&w);
    w.click("Remove profile");
    w.expect("Remove this profile?");
    w.click("Cancel");
    w.dock("Play");
    w.app.hub.fixture_online(w.app.id(), &[]);
    w.settle();
    w.expect("Minecraft is running");
    w.expect("Minecraft 1.21.1  ·  Fabric");
    w.expect("Stop Minecraft");
    no_host(&w);
    Ok(())
}

#[test]
fn standalone_folder_preview_follows_typing_at_small_window_size() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("launcher")?)?;
    w.app.setup_versions = Some((
        std::time::Instant::now(),
        vec!["1.21.1".into(), "1.21".into()],
    ));
    w.size = egui::vec2(778., 544.);
    w.settle();
    w.click("Play Minecraft");
    w.tick(vec![Event::Text("Mindplex".into())]);
    w.settle();
    assert_eq!(w.app.setup.name, "Mindplex");
    w.click("Mindplex");
    w.tick(vec![
        Event::Key {
            key: egui::Key::A,
            physical_key: Some(egui::Key::A),
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                ctrl: true,
                command: true,
                ..Default::default()
            },
        },
        Event::Paste("Friday Night".into()),
    ]);
    w.settle();
    assert_eq!(w.app.setup.name, "Friday Night");
    let path = w.app.setup.destination()?;
    assert!(
        w.output
            .iter()
            .any(|(label, _)| label.ends_with(r"Clients\Friday Night"))
    );
    w.click("1.21.1");
    w.click("1.21");
    assert!(!path.exists());
    w.click("Create profile");
    assert_eq!(w.app.selected()?.path, path);
    w.app.selected()?.created_folder()?;
    assert_eq!(
        w.app
            .friend
            .config
            .standalone_runtime
            .as_ref()
            .unwrap()
            .minecraft_version,
        "1.21"
    );
    w.dock("Content");
    w.expect("No resource packs installed");
    w.click("Browse");
    no_host(&w);
    assert!(w.output.iter().all(|(s, _)| s != "Mods" && s != "Shaders"));
    w.dock("Play");
    w.expect("Sign in with Microsoft");
    Ok(())
}

#[test]
fn host_created_in_a_custom_location_is_still_verified_after_reopening() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let launcher = base.dir("launcher")?;
    let mut w = Window::open(&launcher)?;
    w.app.setup.name = "Snowfall".into();
    w.app
        .setup
        .set_parent(Some(base.dir("My server collection")?.path().to_owned()))?;
    w.app.ensure_destination(Kind::Server)?;
    let game = Root::open(&w.app.setup.destination()?)?;
    crate::profile::Server::default().save(&game)?;
    w.app
        .register_setup(Instance::new(Kind::Server, "Snowfall", game.path())?)?;
    w.app.selected()?.created_folder()?;
    drop(w);
    let review = crate::profile::removal::Review::inspect(launcher.path())?;
    assert_eq!(review.games.len(), 1);
    assert_eq!(review.games[0].path, game.path());
    Ok(())
}

#[test]
fn standalone_pack_review_releases_only_the_new_empty_server_folder() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("launcher")?)?;
    w.app.fixture_lifecycle("new-inspection")?;
    w.app.setup.name = "Snowfall".into();
    w.settle();
    let path = w.app.setup.destination()?;
    assert!(path.ends_with("Servers/Snowfall") && !path.exists());
    w.click("Review installation");
    w.expect("Change selection");
    assert!(path.is_dir());
    w.click("Change selection");
    assert!(!path.exists());
    w.expect("Review installation");
    w.click("Review installation");
    w.expect("Change selection");
    std::fs::write(path.join("note.txt"), "keep")?;
    w.click("Change selection");
    assert_eq!(std::fs::read_to_string(path.join("note.txt"))?, "keep");
    Ok(())
}

#[test]
fn gallery_tracks_new_captures_and_stays_with_its_standalone_profile() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let game = w.app.root()?;
    let first = w.app.id();
    w.dock("Screenshots");
    w.wait_for_step("No screenshots yet")?;
    no_host(&w);
    let photos = game.dir("screenshots")?;
    let image = photos.child("New capture.png")?;
    // Simulate an F2 capture while the gallery remains open.
    image::RgbImage::new(112, 63).save(&image)?;
    w.wait_for_step("112 × 63")?;
    w.expect("New capture.png");
    w.expect("Open folder");
    assert!(!w.app.busy());
    // A corrupt image is isolated to the tile. It never disables navigation.
    std::fs::write(photos.child("Corrupt.png")?, b"unexpected contents")?;
    w.wait_for_step("Preview unavailable")?;
    w.click("Corrupt.png");
    w.wait_for_step("Preview unavailable")?;
    w.expect("All screenshots");
    w.click("All screenshots");
    w.expect("New capture.png");
    w.click("New capture.png");
    w.wait_for_step("112 × 63")?;
    no_host(&w);

    let other = base.dir("Another game")?;
    crate::control::Client::standalone(
        "Another",
        crate::runtime::Runtime::new("1.21.1", "vanilla", "")?,
    )
    .save(&other)?;
    w.app
        .register(Instance::standalone("Another", other.path())?)?;
    w.dock("Screenshots");
    w.wait_for_step("No screenshots yet")?;
    assert!(!w.output.iter().any(|(s, _)| s == "New capture.png"));
    assert!(!other.child("screenshots")?.exists());
    w.app.select(&first)?;
    w.dock("Screenshots");
    w.wait_for_step("New capture.png")?;
    w.expect("Corrupt.png");
    assert!(!w.output.iter().any(|(s, _)| s == "All screenshots"));
    Ok(())
}

#[test]
fn standalone_play_settings_and_library_never_ask_for_a_host() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    no_host(&w);
    w.expect("Mindplex");
    w.expect("Install & play");
    w.click("Launch options");
    w.expect("Max RAM (GB)");
    no_host(&w);
    w.click("Back to Play");
    w.click("Profile settings");
    no_host(&w);
    w.expect("Sign out");
    w.click("Game files");
    w.expect("Check files");
    no_host(&w);
    w.dock("Content");
    no_host(&w);
    w.click("Browse");
    w.expect("Browse");
    w.dock("Play");
    no_host(&w);
    assert!(!base.child("Mindplex/servers.dat")?.exists());
    Ok(())
}

#[test]
fn standalone_from_welcome_uses_the_name_and_back_does_not_create_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let launcher = base.dir("launcher")?;
    let path = base.path().join("launcher Instances/Clients/Mindplex");
    let mut w = Window::open(&launcher)?;
    w.app.setup_versions = Some((
        std::time::Instant::now(),
        vec!["1.21.1".into(), "1.21".into()],
    ));
    w.click("Play Minecraft");
    w.expect("Profile name");
    w.expect("Vanilla");
    w.app.setup.name = "Mindplex".into();
    w.settle();
    assert!(!path.exists());
    w.click("Back");
    w.expect("Play or host");
    assert!(!path.exists());
    w.click("Play Minecraft");
    w.app.setup.name = "Mindplex".into();
    w.app.setup.mc = "1.21.1".into();
    w.app.setup.releases = vec!["1.21.1".into()];
    w.settle();
    w.click("Create profile");
    w.expect("Sign in with Microsoft");
    let item = w.app.selected()?;
    assert_eq!(item.path, path);
    assert_eq!(item.name, "Mindplex");
    let config: Value = read_json(&path.join(CLIENT_CONFIG))?;
    assert_eq!(config["standaloneRuntime"]["minecraftVersion"], "1.21.1");
    assert_eq!(config["autoConnect"], false);
    assert!(config.get("serverIp").is_none());
    drop(w);
    let again = Window::open(&launcher)?;
    again.app.selected()?.created_folder()?;
    again.expect("Sign in with Microsoft");
    no_host(&again);
    Ok(())
}

#[test]
fn standalone_and_invited_profiles_have_different_settings_even_while_signed_out() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let local_id = w.app.id();
    let guest = base.dir("guest")?;
    let item = Instance::new(Kind::Client, "Guest", guest.path())?;
    crate::auth::test_account().save(&w.app.hub.profile, &item.id)?;
    w.app.register(item)?;
    w.settle();
    w.expect("Add invite");
    crate::auth::Account::clear(&w.app.hub.profile, &local_id)?;
    w.app.select(&local_id)?;
    w.settle();
    w.expect("Sign in with Microsoft");
    w.expect("Use saved account");
    w.click("Use saved account");
    no_host(&w);
    w.expect("Sign in with Microsoft");
    Ok(())
}
