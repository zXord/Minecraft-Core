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
