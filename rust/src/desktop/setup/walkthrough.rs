//! Two independent native desktops with no OS clipboard or external UI automation.
//! Only the native folder picker's return value is supplied by the test.
use crate::{desktop::Desktop, management::Invite, process::State, profile::Kind, storage::Root};
use anyhow::{Context as _, Result, ensure};
use egui::{self, Context, Event, Modifiers, PointerButton, Pos2, Rect, epaint::Shape};

include!("../../../tests/fixtures/window.rs");
mod client_repairs;
mod imports;
mod launcher_update;
mod legacy;
mod library;
mod server_versions;
mod standalone;
mod game {
    use crate as minecraft_core;
    include!("../../../tests/fixtures/game.rs");
}

#[test]
fn host_can_inspect_and_reverse_server_only_recommendations() -> Result<()> {
    for size in [egui::vec2(980., 680.), egui::vec2(1440., 900.)] {
        let tmp = tempfile::tempdir()?;
        let mut w = Window::open(&Root::open(tmp.path())?)?;
        w.size = size;
        w.app.fixture_lifecycle("new-advice")?;
        w.settle();
        let initial = w.app.pack.selected_options().to_owned();
        assert_eq!(initial.len(), 66);
        w.expect("Modrinth  ·  v30  ·  226 mods");
        w.click("View list");
        w.expect("Hide list");
        w.expect("mods/player-interface-0.jar");
        w.click("Hide list");
        w.click("Skip 66 player-only mods");
        w.expect("Modrinth  ·  v30  ·  292 mods");
        assert!(w.app.pack.selected_options().is_empty());
        w.click("Skip 66 player-only mods");
        assert_eq!(w.app.pack.selected_options(), initial);
        w.expect("Modrinth  ·  v30  ·  226 mods");
        w.expect("Review installation");
    }
    Ok(())
}

#[test]
fn repairs_describe_previous_exclusions_without_claiming_current_catalog_proof() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = Window::open(&Root::open(tmp.path())?)?;
    w.app.fixture_lifecycle("repair-advice")?;
    w.settle();
    w.expect("Keep 66 saved exclusions");
    w.click("View list");
    w.expect("This server was installed without these files.");
    w.expect("mods/player-interface-0.jar");
    assert_eq!(w.app.pack.selected_options().len(), 66);
    Ok(())
}

#[test]
fn unavailable_profiles_can_be_retried_or_forgotten_without_creating_a_folder() -> Result<()> {
    use crate::profile::{Instance, Profile};
    for kind in [Kind::Server, Kind::Client] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let profile = base.dir("profile")?;
        let path = base.dir("missing")?.path().to_owned();
        let item = Instance::new(kind, "Away", &path)?;
        Profile::open(profile.path())?.edit(|data| data.register(item))?;
        std::fs::remove_dir(&path)?;
        let mut w = Window::open(&profile)?;
        w.size = egui::vec2(800., 600.);
        w.settle();
        w.expect("Folder unavailable");
        assert!(!path.exists());
        w.click("Check again");
        w.expect("Folder unavailable");
        assert!(!path.exists());
        w.click("Remove from list");
        w.click("Cancel");
        w.expect("Folder unavailable");
        assert_eq!(w.app.profile.data.instances.len(), 1);
        if kind == Kind::Server {
            std::fs::create_dir(&path)?;
            w.click("Check again");
            w.expect("Start server");
        } else {
            w.click("Remove from list");
            w.click("Remove entry");
            assert!(w.app.profile.data.instances.is_empty());
            assert!(!path.exists());
        }
    }
    Ok(())
}

#[test]
fn closing_app_settings_never_waits_for_the_separate_log_window() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = Window::open(&Root::open(tmp.path())?)?;
    // Native mode gives the log its own window. Without the worker,
    // single-viewport fixtures deliberately show the log instead of Settings.
    w.app.updates.enabled = false;
    w.app.startup();
    w.click("⚙");
    w.click("Diagnostics");
    w.click("Open app log");
    assert!(w.app.logger_open() && w.app.preferences.open);
    w.click("Done");
    assert!(!w.app.preferences.open && w.app.logger_open());

    w.click("⚙");
    let close = w
        .ctx
        .read_response(egui::Id::new("close-settings"))
        .unwrap();
    w.click_at(close.rect.center());
    assert!(!w.app.preferences.open && w.app.logger_open());

    w.click("⚙");
    w.press(egui::Key::Escape);
    assert!(!w.app.preferences.open && w.app.logger_open());
    w.click("⚙");
    w.click_at(egui::pos2(18., 300.));
    assert!(!w.app.preferences.open && w.app.logger_open());

    w.click("⚙");
    let saved = w.app.settings.minimize_to_tray;
    w.app.settings.minimize_to_tray = !saved;
    w.settle();
    w.click("Cancel");
    assert!(!w.app.preferences.open && w.app.logger_open());
    w.click("⚙");
    assert_eq!(w.app.settings.minimize_to_tray, saved);
    w.click("Done");
    assert!(!w.app.preferences.open && w.app.logger_open());
    w.app.close_logger();
    w.click("⚙");
    w.click("Done");
    assert!(!w.app.preferences.open && !w.app.logger_open());
    Ok(())
}

#[test]
fn an_error_opens_the_matching_entry_even_when_a_similar_failure_arrives_later() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = Window::open(&Root::open(tmp.path())?)?;
    w.size = egui::vec2(800., 600.);
    w.app
        .error(anyhow::anyhow!("First attempt").context("Could not connect"));
    let id = w.app.logs.latest_id();
    w.app
        .record_error(&anyhow::anyhow!("Second attempt").context("Could not connect"));
    for i in 0..60 {
        w.app.log(format!("Later event {i}"), false);
    }
    w.settle();
    w.expect("Could not connect");
    w.click("Open log");
    w.expect("Entry details");
    let copy = w
        .ctx
        .read_response(egui::Id::new((
            "log-tool",
            "Copy full log entry to clipboard",
        )))
        .unwrap();
    w.click_at(copy.rect.center());
    w.expect("Copied");
    let text = w.clipboard.take().unwrap();
    let clipped: serde_json::Value = serde_json::from_str(&text)?;
    ensure!(
        clipped["id"] == id && text.contains("First attempt") && !text.contains("Second attempt")
    );
    w.click("Issues");
    w.expect("2 of 62 entries");
    w.click("Clear view");
    w.expect("Show history");
    w.app.log("New message".into(), false);
    w.app.log("Third failure".into(), true);
    w.settle();
    w.expect("Third failure");
    w.expect("1 of 64 entries");
    w.click("Show history");
    w.expect("3 of 64 entries");
    w.click("Reset");
    w.expect("64 entries");
    w.click("Search logs");
    w.tick(vec![Event::Text("second attempt".into())]);
    w.settle();
    w.expect("1 of 64 entries");
    w.app.open_log_entry(id);
    w.settle();
    w.expect("Entry details");
    w.expect("64 entries");
    Ok(())
}

#[test]
fn logger_can_restore_saving_and_reveal_an_event_after_a_startup_failure() -> Result<()> {
    use crate::diagnostics::Log;
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let file = root.dir("logs")?.child("application.jsonl")?;
    Log::open(&root)?.push("Previous session", false)?;
    let saved = root.child("previous.jsonl")?;
    std::fs::rename(&file, &saved)?;
    std::fs::create_dir(&file)?;
    let mut w = Window::open(&root)?;
    w.size = egui::vec2(800., 600.);
    w.app.log("Current session".into(), false);
    let id = w.app.logs.latest_id();
    w.app.open_log_entry(id);
    w.settle();
    w.expect("Retry saving");
    w.click("Retry saving");
    w.expect("OK");
    w.click("OK");
    ensure!(file.is_dir() && w.app.logs.unsaved());
    std::fs::remove_dir(&file)?;
    std::fs::rename(&saved, &file)?;
    w.click("Retry saving");
    w.expect("Previous session");
    w.expect("Current session");
    w.expect("Entry details");
    ensure!(!w.app.logs.unsaved());
    w.click("Copy entry");
    ensure!(w.clipboard.take().unwrap().contains("Current session"));
    let saved = Log::open(&root)?;
    ensure!(
        saved.latest_id() == id
            && saved
                .entries()
                .iter()
                .filter(|e| e.text == "Current session")
                .count()
                == 1
    );
    Ok(())
}

#[test]
fn heap_crash_offers_a_direct_route_to_the_saved_limit() -> Result<()> {
    use crate::profile::{Instance, Profile};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("game")?;
    let client = Instance::new(Kind::Client, "Guest", game.path())?;
    let id = client.id.clone();
    Profile::open(profile.path())?.edit(|data| data.register(client))?;
    let mut w = Window::open(&profile)?;
    w.app.hub.fixture_online(
        id.clone(),
        &["Caused by: java.lang.OutOfMemoryError: Java heap space"],
    );
    let process = w.app.hub.process(&id).unwrap();
    process.clear();
    process.fixture_failure();
    w.settle();
    w.expect("Minecraft ran out of memory");
    w.click("Adjust memory");
    w.expect("Max RAM (GB)");
    ensure!(crate::control::Client::load(&game)?.max_memory == 2.);
    Ok(())
}

mod shutdown;

#[test]
fn a_crash_is_reported_once_for_its_own_instance_and_retains_the_game_log() -> Result<()> {
    use crate::profile::{Instance, Profile};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("game")?;
    let client = Instance::new(Kind::Client, "Guest", game.path())?;
    let id = client.id.clone();
    Profile::open(profile.path())?.edit(|data| data.register(client))?;
    let mut w = Window::open(&profile)?;
    let before = w.app.logs.latest_id();
    w.app.hub.fixture_online(
        id.clone(),
        &[
            "[main/ERROR]: Could not load Cloud Library.",
            "[Render thread/INFO]: [CHAT] <Alex> java.lang.OutOfMemoryError: Java heap space",
            "java.lang.OutOfMemoryError: unable to create native thread",
            "PRIVATE-CHAT",
        ],
    );
    w.app.hub.process(&id).unwrap().fixture_failure();
    w.settle();
    w.expect("Minecraft closed unexpectedly");
    w.click("Game log");
    ensure!(w.app.terminals.contains_key(&id));
    w.click("Back to Play");
    w.settle();
    ensure!(
        !w.output
            .iter()
            .any(|(s, _)| s == "Minecraft closed unexpectedly")
    );
    ensure!(w.app.logs.latest_id() == before + 1);
    let logged = w.app.logs.entries().back().unwrap();
    ensure!(logged.instance == "Guest" && logged.category == "Play" && logged.error);
    ensure!(logged.text.contains("exit code 1") && !logged.text.contains("PRIVATE-CHAT"));
    Ok(())
}

#[test]
fn failed_server_setup_links_to_the_correct_entry_and_an_explicit_cancel_stays_quiet() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.size = egui::vec2(800., 600.);
    w.app
        .fixture_setup("install-error", base.dir("game")?.path())?;
    let id = w.app.logs.latest_id();
    w.settle();
    w.expect("Server setup failed");
    w.expect("Try again");
    w.click("Show details");
    w.expect("Hide details");
    w.click("Open log");
    w.expect("Entry details");
    ensure!(w.app.logs.latest_id() == id);
    let log = w.app.logs.entries().back().unwrap();
    ensure!(log.category == "Server setup" && log.text.contains("timed out"));
    let mut v = Window::open(&base.dir("other")?)?;
    v.app
        .fixture_setup("installing", base.dir("other-game")?.path())?;
    v.app.task.as_ref().unwrap().job.request_cancel();
    v.app
        .sender
        .send(crate::desktop::Event::Completed(
            v.app.epoch,
            v.app.task.as_ref().unwrap().job.clone(),
            Err(anyhow::anyhow!("Operation cancelled")),
        ))
        .unwrap();
    v.settle();
    v.expect("Server setup cancelled.");
    v.expect("Install server");
    ensure!(v.app.logs.entries().iter().all(|e| !e.error));
    Ok(())
}

#[test]
fn appearance_preview_is_temporary_and_fixed_light_survives_reopening() -> Result<()> {
    use crate::desktop::style::scene::sky::{Mode, Moment};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut w = Window::open(&root)?;
    w.size = egui::vec2(778., 544.);
    w.settle();
    w.click("⚙");
    w.click("Appearance");
    w.click("Night");
    w.click("Landscape motion");
    w.click("Seasonal effects");
    w.settle();
    ensure!(w.app.sky_moment(&w.ctx) == Moment::at(0));
    w.click("Preview a day");
    w.expect("End preview");
    w.click("Cancel");
    w.expect("Play or host");
    ensure!(Mode::read(w.app.settings()) == Mode::Local);
    let saved = crate::desktop::style::scene::motion::Effects::read(w.app.settings());
    ensure!(saved.motion && saved.seasonal);
    w.click("⚙");
    w.click("Appearance");
    w.click("Sunset");
    w.click("Landscape motion");
    w.click("Seasonal effects");
    w.click("Save");
    drop(w);
    let mut w = Window::open(&root)?;
    ensure!(Mode::read(w.app.settings()) == Mode::Sunset);
    let saved = crate::desktop::style::scene::motion::Effects::read(w.app.settings());
    ensure!(!saved.motion && !saved.seasonal);
    ensure!(w.app.sky_moment(&w.ctx) == Moment::Still);
    Ok(())
}

#[test]
fn github_entry_accepts_a_paste_immediately_and_waits_for_submission() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.size = egui::vec2(778., 544.);
    w.settle();
    w.click("Set up a server");
    w.click("Install a modpack");
    w.click("GitHub");
    let link = "https://github.com/owner/example";
    w.tick(vec![Event::Paste(link.into())]);
    w.settle();
    w.expect(link);
    w.expect("Load releases");
    ensure!(!w.app.busy());
    w.click("Change source");
    w.expect("Local archive");
    Ok(())
}

#[test]
#[ignore = "Reads a public GitHub release. No asset is requested."]
fn github_paste_and_enter_suggest_the_server_before_transferring_any_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.click("Set up a server");
    w.click("Install a modpack");
    w.click("GitHub");
    let link = "https://github.com/TerraFirmaGreg-Team/Modpack-Modern/releases/tag/0.13.21";
    w.tick(vec![Event::Paste(link.into())]);
    w.tick(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    w.settle();
    let start = std::time::Instant::now();
    while w.app.busy() {
        ensure!(start.elapsed().as_secs() < 40, "GitHub did not respond");
        w.settle();
    }
    w.expect("Download server pack");
    w.expect("TerraFirmaGreg-Modern");
    w.click("3 other files");
    w.expect("Client only");
    let file = w
        .output
        .iter()
        .find(|(label, _)| label.ends_with("multimc.zip"))
        .context("Missing MultiMC export")?
        .1;
    w.click_at(file.center());
    w.expect("Download server pack");
    ensure!(!w.app.busy() && w.app.github_scene());
    ensure!(w.app.profile.data.instances.is_empty());
    Ok(())
}

impl Window {
    fn management_button(&mut self, text: &str) -> Result<()> {
        self.click(if text == "Start" {
            "Invite players"
        } else {
            "Manage invites"
        });
        self.click(&format!("{text} sharing"));
        Ok(())
    }
    fn process(&self) -> Result<crate::process::Process> {
        self.app
            .hub
            .process(&self.app.id())
            .context("No game process")
    }
    fn choose(&mut self, root: &Root, kind: Kind) -> Result<()> {
        self.expect(if kind == Kind::Server {
            "Open existing server"
        } else {
            "Open existing"
        });
        self.app.folder_selected(root.path().into(), kind)?;
        self.settle();
        Ok(())
    }
    fn save_client_connection(&mut self) -> Result<()> {
        use std::time::{Duration, Instant};
        self.click("Join server");
        // Saving the invite starts a second worker to fetch the host's
        // requirements. Navigation stays disabled until that worker finishes.
        let start = Instant::now();
        while self.app.busy() {
            ensure!(
                start.elapsed() < Duration::from_secs(20),
                "Client connection did not finish after saving the invite"
            );
            std::thread::sleep(Duration::from_millis(12));
            self.tick(vec![]);
        }
        ensure!(
            self.app.page == crate::desktop::Page::Play
                && self.app.friend.host()?.client_id == self.app.id(),
            "Joining did not leave the verified client connected"
        );
        ensure!(
            self.app.friend.name().is_some(),
            "Client has no verified player"
        );
        Ok(())
    }
}

#[test]
#[ignore = "Launches a private Minecraft 1.21.1 server and client via two native UI instances. Requires accepted QA EULA."]
fn desktop_to_desktop_join() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let (server, client, settings) = game::provision(&base)?;
    let mut host = Window::open(&base.dir("First profile")?)?;
    let _stop_host = game::Shutdown(host.app.hub.clone());
    let mut guest = Window::open(&base.dir("Second profile")?)?;
    let _stop_guest = game::Shutdown(guest.app.hub.clone());

    host.click("Set up a server");
    host.choose(&server, Kind::Server)?;
    ensure!(host.app.id() == host.app.selected()?.id);
    host.expect("Start server");
    host.management_button("Start")?;
    host.click("Copy invite");
    let invite = host
        .clipboard
        .take()
        .context("The dashboard did not copy an invite")?;
    let parsed = Invite::parse(&invite)?;
    ensure!(parsed.host == "127.0.0.1");
    ensure!(
        host.output
            .iter()
            .all(|(text, _)| !text.contains(&parsed.secret))
    );
    host.dock("Server");
    host.click("Start server");
    let running = host.process()?;
    game::wait_for(&running, 120, |p| p.state() == State::Running)?;
    host.settle();
    host.expect("Online");
    host.click("Profile settings");
    host.click("Versions");
    host.click("Check compatibility");
    host.expect("Stop the server before updating.");
    host.expect("Update server");
    host.click("Update server");
    ensure!(
        running.state() == State::Running
            && !host
                .output
                .iter()
                .any(|(text, _)| text == "Create restore point before updating")
    );
    host.dock("Server");
    println!("Server and management started through the dashboard");

    guest.click("Join a server");
    guest.choose(&client, Kind::Client)?;
    guest.click("Paste the invite from your host");
    guest.tick(vec![Event::Paste(invite)]);
    guest.settle();
    guest.expect("Sign in with Microsoft");
    guest.app.setup.player = Some(game::verified_player()?);
    guest.settle();
    guest.click("Test connection");
    guest.expect(&format!("Connected  ·  {}:{}", parsed.host, parsed.port));
    ensure!(
        host.app.hub.peers(&host.app.id()) == 0,
        "Testing an invite must not join the server"
    );
    guest.save_client_connection()?;
    let player_name = guest
        .app
        .friend
        .name()
        .context("Missing Microsoft player")?
        .to_owned();
    let username = player_name.as_str();
    guest.expect(username);
    println!("New client paired with a verified player");
    guest.expect("Ready");
    guest.click("Launch options");
    guest.expect("Max RAM (GB)");
    guest.dock("Play");
    guest.expect("Ready");
    guest.click("Play");
    guest.expect("Minecraft is running");
    guest.expect("Minecraft 1.21.1  ·  Vanilla");
    guest.expect(username);
    ensure!(
        !guest
            .output
            .iter()
            .any(|(label, _)| label == "Max RAM (GB)")
    );
    let game = guest.process()?;
    game::wait_for(&game, 150, |_| {
        running.snapshot().players.contains(username)
    })?;
    guest.expect("Return to game");
    ensure!(game.has_game_window() && !running.has_game_window());
    guest.click("Return to game");
    guest.expect("Stop Minecraft");
    ensure!(game.has_game_window() && running.snapshot().players.contains(username));
    if guest
        .output
        .iter()
        .any(|(text, _)| text.contains("Alt+Tab"))
    {
        println!("Windows limited foreground activation. The app offered the Alt+Tab fallback.");
    } else {
        println!("Return to game activated the running client.");
    }
    host.settle();
    host.click("Console");
    host.expect(username);
    host.dock("Players");
    host.expect("Whitelist");
    println!("Player appeared on the host dashboard and player management opened");

    guest.click("Stop Minecraft");
    game::wait_for(&game, 45, |p| !p.active())?;
    ensure!(game.snapshot().exit == Some(0));
    game::check_saved_server(&client, settings.port)?;
    host.dock("Server");
    host.click("Stop server");
    game::wait_for(&running, 90, |p| !p.active())?;
    ensure!(running.snapshot().exit == Some(0));
    host.settle();
    host.management_button("Stop")?;
    ensure!(!host.app.hub.hosting(&host.app.id()));
    ensure!(server.child("world/level.dat")?.is_file());
    println!("Host and client stopped cleanly through the native views");
    Ok(())
}

#[test]
fn sharing_is_explicit_and_the_link_can_be_copied_without_exposing_the_key() -> Result<()> {
    use crate::profile::{Instance, Profile, Server};
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("world")?;
    let mut server = Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port(),
        ..Default::default()
    };
    server.save(&game)?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "Alpine Pass", game.path())?))?;
    let mut w = Window::open(&profile)?;
    let _guard = game::Shutdown(w.app.hub.clone());
    w.size = egui::vec2(778., 544.);
    w.settle();
    let id = w.app.id();
    w.click("Invite players");
    w.expect("Start sharing");
    ensure!(!w.app.hub.hosting(&id) && !w.app.hub.has_invite(&id)?);
    w.click("Invite settings");
    w.expect("Create link only");
    w.click("Invite settings");
    w.click("Start sharing");
    ensure!(w.app.hub.hosting(&id));
    w.click("Copy invite");
    let link = w.clipboard.take().context("Copy failed")?;
    let parsed = Invite::parse(&link)?;
    ensure!(parsed.host == "127.0.0.1" && parsed.port == server.management_port);
    ensure!(!w.output.iter().any(|(s, _)| s.contains(&parsed.secret)));
    w.click("Invite settings");
    w.click("Regenerate link");
    w.expect("Regenerate invite");
    w.click("Cancel");
    ensure!(w.app.hub.invite(&id, "127.0.0.1")? == link);
    w.click("Stop sharing");
    ensure!(!w.app.hub.hosting(&id));
    ensure!(!Server::load(&game)?.auto_start_management);
    Ok(())
}

#[test]
fn changing_the_client_folder_keeps_the_invite_and_invalidates_the_pairing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.click("Join a server");
    w.expect("Invite link");
    let link = format!(
        "https://127.0.0.1:8080/#secret=example&fp={}",
        "00".repeat(32)
    );
    w.tick(vec![Event::Paste(link.clone())]);
    w.settle();
    w.expect("Host  ·  127.0.0.1:8080");
    ensure!(
        !w.output
            .iter()
            .any(|(text, _)| text == "Join server" || text == "Test connection")
    );
    ensure!(!w.app.busy() && w.app.profile.data.instances.is_empty());
    let first = base.dir("first")?;
    w.choose(&first, Kind::Client)?;
    w.app.setup.paired = Some(super::Pairing {
        invite: Invite::parse(&link)?,
        folder: first.path().to_owned(),
        name: w.app.setup.name.clone(),
    });
    w.app
        .folder_selected(base.dir("second")?.path().into(), Kind::Client)?;
    w.settle();
    ensure!(w.app.setup.invite == link && w.app.setup.paired.is_none());
    ensure!(
        w.output
            .iter()
            .all(|(text, _)| !text.contains("secret=example"))
    );
    w.click("Back");
    w.expect("Play or host");
    ensure!(w.app.setup.invite.is_empty());
    Ok(())
}

#[test]
fn version_and_eula_fields_follow_the_custom_setup_steps() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut window = Window::open(&base.dir("profile")?)?;
    window.click("Set up a server");
    window.expect("Open existing server");
    window.app.go(super::Page::Custom);
    // Supply the picker response and a fixed catalog without making a network request.
    window.app.setup.folder = Some(base.dir("instance")?.path().to_owned());
    window.app.setup.name = "Test Server".into();
    window.app.setup.loader = "vanilla".into();
    window.app.setup.releases = vec!["1.21.1".into(), "1.21".into()];
    window.settle();
    window.click("Select version");
    window.click("1.21.1");
    window.expect("Server loader");
    window.expect("Vanilla");
    window.expect("Read EULA");
    window.click("Install server");
    ensure!(!window.app.busy() && !window.app.setup.accept);
    window.click("I accept the Minecraft EULA");
    ensure!(window.app.setup.accept);
    window.expect("Install server");
    ensure!(
        window
            .output
            .iter()
            .all(|(text, _)| !text.starts_with("You must accept"))
    );
    window.click("I accept the Minecraft EULA");
    window.click("Back");
    window.expect("Open existing server");
    ensure!(!window.app.setup.accept && window.app.setup.folder.is_none());
    Ok(())
}

#[test]
fn the_connection_form_tests_before_registering_and_reuses_the_verified_session() -> Result<()> {
    use crate::{management::Management, profile::Server};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("host")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let host = Management::start(&base.dir("keys")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    let client = base.dir("guest")?;
    let config = client.child(crate::profile::CLIENT_CONFIG)?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.click("Join a server");
    w.choose(&client, Kind::Client)?;
    w.expect("Sign in with Microsoft");
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    let address = invite.link().split('#').next().unwrap().to_owned();
    w.tick(vec![Event::Paste(address)]);
    w.settle();
    w.expect("Missing key. Ask the host to use Copy invite.");
    w.click("Join server");
    ensure!(!config.exists());
    let input = w
        .ctx
        .read_response(egui::Id::new("setup-invite"))
        .expect("Invite field");
    w.click_at(input.rect.center());
    w.tick(vec![
        Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        },
        Event::Paste(invite.link()),
    ]);
    w.settle();
    w.click("Test connection");
    w.expect(&format!(
        "Connected  ·  127.0.0.1:{}",
        host.invite("127.0.0.1")?.port
    ));
    ensure!(
        w.output
            .iter()
            .all(|(s, _)| !s.contains(&invite.secret) && !s.contains("Connected clients:"))
    );
    w.click("Show details");
    w.expect("Connected clients: 0");
    ensure!(host.count() == 0 && !config.exists());
    w.save_client_connection()?;
    ensure!(host.count() == 1 && config.is_file());
    ensure!(w.app.selected()?.created_folder().is_err());
    ensure!(!std::fs::read_to_string(&config)?.contains(&invite.secret));
    ensure!(w.output.iter().all(|(s, _)| !s.contains(&invite.secret)));
    Ok(())
}

#[test]
fn join_tests_the_current_invite_then_registers_without_exposing_it() -> Result<()> {
    use crate::{management::Management, profile::Server};
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let game = root.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(&root.dir("cert")?, &game, "host", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    let mut w = Window::open(&root.dir("preferences")?)?;
    w.click("Join a server");
    let client = w.app.setup.destination()?;
    ensure!(!client.exists());
    w.expect("Sign in with Microsoft");
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    w.tick(vec![Event::Paste(invite.link())]);
    w.settle();
    w.expect(&format!("Host  ·  127.0.0.1:{}", invite.port));
    ensure!(host.count() == 0);
    ensure!(w.output.iter().all(|(s, _)| !s.contains(&invite.secret)));
    w.save_client_connection()?;
    ensure!(w.app.page == crate::desktop::Page::Play && host.count() == 1);
    ensure!(client.join(crate::profile::CLIENT_CONFIG).is_file());
    w.app.selected()?.created_folder()?;
    ensure!(w.app.friend.session.is_some());
    w.click("Profile settings");
    let checked = w.app.friend.recently_inspected();
    ensure!(checked);
    w.dock("Play");
    ensure!(w.app.friend.session.is_some() && !w.app.busy());
    Ok(())
}

#[test]
fn changing_invites_keeps_the_active_host_until_the_new_link_is_complete() -> Result<()> {
    use crate::{
        management::Management,
        profile::{CLIENT_CONFIG, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let start = |id: &str| -> Result<Management> {
        let game = base.dir(id)?;
        Server {
            version: Some("1.21.1".into()),
            ..Default::default()
        }
        .save(&game)?;
        Management::start(
            &base.dir(&format!("keys-{id}"))?,
            &game,
            id,
            "127.0.0.1:0".parse()?,
        )
    };
    let first = start("original")?;
    let second = start("next")?;
    let client = base.dir("client")?;
    let config = client.child(CLIENT_CONFIG)?;
    let original = first.invite("127.0.0.1")?;
    let next = second.invite("127.0.0.1")?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.click("Join a server");
    w.choose(&client, Kind::Client)?;
    w.expect("Sign in with Microsoft");
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    w.tick(vec![Event::Paste(original.link())]);
    w.settle();
    w.save_client_connection()?;
    let saved = std::fs::read(&config)?;
    w.dock("Connection");
    w.click("Change invite");
    w.click("Paste the new invite link");
    w.tick(vec![Event::Paste(format!("127.0.0.1:{}", next.port))]);
    w.settle();
    w.expect("Missing key. Ask the host to use Copy invite.");
    w.press(egui::Key::Enter);
    w.click("Test & update");
    ensure!(second.count() == 0 && std::fs::read(&config)? == saved);
    ensure!(w.app.friend.info["instanceId"] == "original");
    w.click("Cancel");
    w.click("Change invite");
    w.click("Paste the new invite link");
    w.tick(vec![Event::Paste(next.link())]);
    w.settle();
    ensure!(
        w.output
            .iter()
            .all(|(s, _)| !s.contains(&next.secret) && !s.contains(&original.secret))
    );
    w.click("Test & update");
    ensure!(w.app.friend.info["instanceId"] == "next" && second.count() == 1);
    ensure!(w.app.page == crate::desktop::Page::Play);
    ensure!(!std::fs::read_to_string(config)?.contains(&next.secret));
    Ok(())
}

#[test]
fn pending_registration_replaces_the_test_log_and_a_failed_attempt_can_be_retried() -> Result<()> {
    use crate::{management::Management, profile::Server};
    // A loopback listener holds the connection open without answering. Dropping
    // it lets the same test check the failure path without waiting for a timeout.
    let pending = std::net::TcpListener::bind("127.0.0.1:0")?;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let client = base.dir("guest")?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.app.fixture_setup("connection-tested", client.path())?;
    let wizard = &mut w.app.setup;
    let pair = wizard.paired.as_mut().unwrap();
    pair.invite.port = pending.local_addr()?.port();
    wizard.invite = pair.invite.link();
    w.app.setup.connection_details = true;
    w.app.save_connection()?;
    for _ in 0..4 {
        w.tick(vec![]);
    }
    ensure!(w.app.busy());
    w.expect("Saving the client connection…");
    w.expect("Hide details");
    w.expect("Starting client setup...");
    w.expect("Registering with management server...");
    ensure!(
        w.output
            .iter()
            .all(|(s, _)| !s.contains("Connected clients:"))
    );
    drop(pending);
    w.settle();
    ensure!(!w.app.busy());
    ensure!(
        w.output
            .iter()
            .any(|(s, _)| s.starts_with("Registration failed:"))
    );
    w.expect("Join server");
    ensure!(w.app.setup.paired.is_some());
    ensure!(!client.child(crate::profile::CLIENT_CONFIG)?.exists());
    ensure!(w.app.profile.data.instances.is_empty());

    let server = base.dir("host")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let host = Management::start(&base.dir("keys")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    w.app.setup.invite = host.invite("127.0.0.1")?.link();
    w.settle();
    w.click("Test connection");
    w.expect(&format!(
        "Connected  ·  127.0.0.1:{}",
        host.invite("127.0.0.1")?.port
    ));
    w.save_client_connection()?;
    ensure!(host.count() == 1 && client.child(crate::profile::CLIENT_CONFIG)?.is_file());
    ensure!(w.app.profile.data.instances.len() == 1);
    Ok(())
}

#[test]
fn a_new_files_import_survives_restart_and_only_the_selected_record_reopens() -> Result<()> {
    use crate::{
        packs::operations::{Outcome, previous},
        profile::Profile,
    };
    use std::{fs, io::Write};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let server = base.dir("Imported")?;
    let archive = base.child("loose.zip")?;
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive)?);
    zip.start_file("config/file.txt", zip::write::SimpleFileOptions::default())?;
    zip.write_all(b"new data")?;
    drop(zip.finish()?);
    let mut win = Window::open(&profile)?;
    win.click("Set up a server");
    win.click("Install a modpack");
    win.drop_file(archive);
    win.expect("Archive details");
    win.app
        .folder_selected(server.path().to_owned(), Kind::Server)?;
    win.settle();
    win.click("Import files only");
    ensure!(
        !win.output
            .iter()
            .any(|(s, _)| s == "I accept the Minecraft EULA")
    );
    win.click("Import files");
    win.expect("Start server");
    let record = previous(&profile)?
        .pop()
        .context("Missing new server setup")?;
    ensure!(record.server_id == win.app.id() && record.outcome == Outcome::Completed);
    ensure!(win.app.selected()?.created_folder().is_err());
    ensure!(fs::read(server.child("config/file.txt")?)? == b"new data");
    drop(win);
    // Model an interrupted sidebar write independently from the committed
    // server. Opening the method page and refreshing must never add it.
    Profile::open(profile.path())?.edit(|p| p.forget(&record.server_id))?;
    let mut win = Window::open(&profile)?;
    win.click("Set up a server");
    win.click("Previous server setups");
    win.click("Refresh");
    ensure!(win.app.profile.data.instances.is_empty());
    win.click(&format!(
        "Imported · installed · {}",
        record
            .started
            .with_timezone(&chrono::Local)
            .format("%e %b %Y, %H:%M")
    ));
    win.expect("Start server");
    ensure!(record.server_id == win.app.id());
    ensure!(win.app.profile.data.instances.len() == 1);
    ensure!(fs::read(server.child("config/file.txt")?)? == b"new data");
    Ok(())
}

#[test]
#[ignore = "Opens the native update and bulk review screens with a disposable Modrinth host"]
fn native_legacy_dependency_single_and_bulk_update_review() -> Result<()> {
    use crate::{
        job::Job,
        mods::{self, Location, Store},
        profile::{Instance, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    for bulk in [false, true] {
        let host = base.dir(if bulk { "bulk" } else { "individual" })?;
        Server {
            version: Some("26.1.2".into()),
            loader: Some("fabric".into()),
            loader_version: Some("0.19.3".into()),
            ..Default::default()
        }
        .save(&host)?;
        let mut w = Window::open(&base.dir(if bulk { "bulk-profile" } else { "profile" })?)?;
        let request = mods::fixtures::seed_legacy_dependencies(&host, &w.app.hub.web)?;
        let store = Store::new(&host, Kind::Server);
        let job = Job::default();
        let dep = store.propose(&w.app.hub.web, &request, &job)?.groups[0].files[1].clone();
        let id = dep.id.clone();
        // Review all must announce the reactivation even when the dependency
        // precedes the parent and the duplicate download has been coalesced.
        let offers = if bulk {
            vec![dep, request.release]
        } else {
            vec![request.release, dep]
        };
        w.app
            .register(Instance::new(Kind::Server, "Test host", host.path())?)?;
        w.dock("Content");
        w.expect("Disabled mods (1)");
        w.app.fixture_host_releases(offers)?;
        w.click("Updates");
        w.expect("2 updates available");
        w.click(if bulk { "Review all" } else { "Review" });
        w.wait_for_step("Enable and update")?;
        if bulk {
            w.expect("Client Mods  ·  Will enable");
        } else {
            w.expect("1 required dependency");
            w.expect("libIPN");
            assert!(w.output.iter().any(|(s, _)| s.contains("Update & enable")));
        }
        ensure!(
            !w.output
                .iter()
                .any(|(s, _)| s == "Version conflicts" || s == "mOgUt4GM")
        );
        ensure!(host.child("client/mods/libIPN.jar.disabled")?.is_file());
        w.click("Enable and update");
        w.wait_for_step("No new updates found")?;
        w.app.assert_remaining_server_updates(0);
        w.app.verify_host_receipt()?;
        let items = store.list(Location::Shared, &job)?;
        ensure!(items.len() == 5 && items.iter().all(|v| v.enabled));
        ensure!(items.iter().any(|v| v.version_id == id));
        ensure!(items.iter().any(|v| v.version_id == "b3doPNaA"));
        ensure!(items.iter().any(|v| v.version_id == "p7gjPPpV"));
        ensure!(store.list(Location::Mods, &job)?.is_empty());
        eprintln!(
            "Review all={bulk}, both offers resolved, existing optional mod preserved, in-memory list matches disk"
        );
    }
    Ok(())
}

#[test]
fn reviewing_one_host_mod_keeps_the_next_update_available_without_a_rescan() -> Result<()> {
    for from_updates in [true, false] {
        review_host_updates(from_updates)?;
    }
    Ok(())
}

fn review_host_updates(from_updates: bool) -> Result<()> {
    use crate::{
        mods::fixtures::seed,
        profile::{Instance, Server},
    };
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let host = root.dir("server")?;
    let client = host.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.14".into()),
        ..Default::default()
    }
    .save(&host)?;
    seed(&client, "A.jar", "first")?;
    seed(&client, "B.jar", "second")?;
    seed(&host, "B.jar", "second")?;
    let mut w = Window::open(&root.dir("profile")?)?;
    w.app
        .register(Instance::new(Kind::Server, "Test", host.path())?)?;
    w.dock("Content");
    w.app.fixture_server_updates()?;
    let open = |w: &mut Window, count: usize| {
        if from_updates {
            w.expect(if count == 2 {
                "2 updates available"
            } else {
                "1 update available"
            });
            w.click("Review");
        } else {
            w.settle();
            w.expect("Mod Name (2)");
            let update = w
                .output
                .iter()
                .filter(|(s, _)| s == "Update")
                .nth(1)
                .expect("first actionable update")
                .1;
            w.click_at(update.center());
        }
    };
    if from_updates {
        w.click("Updates");
    }
    open(&mut w, 2);
    w.click("Update files");
    ensure!(client.child("mods/first-2.jar")?.is_file());
    w.app.assert_remaining_server_updates(1);
    open(&mut w, 1);
    w.click("Update files");
    ensure!(client.child("mods/second-2.jar")?.is_file());
    ensure!(host.child("mods/second-2.jar")?.is_file());
    if from_updates {
        w.expect("No new updates found");
        w.click("Library");
    }
    w.app.assert_remaining_server_updates(0);
    w.expect("Mod Name (2)");
    Ok(())
}

#[test]
fn the_client_mod_table_downloads_toggles_and_updates_only_the_clicked_files() -> Result<()> {
    use crate::{control::Client, management::Management, profile::Server};
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("host")?;
    let keys = base.dir("keys")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let shared = server.dir("client/mods")?;
    for f in ["a.jar", "b.jar", "c.jar"] {
        fs::write(shared.child(f)?, f.as_bytes())?;
    }
    crate::mods::set_required(&keys, "c.jar", false)?;
    let assets = server.dir("client/resourcepacks")?;
    for f in ["a.zip", "b.zip"] {
        fs::write(assets.child(f)?, f.as_bytes())?;
    }
    let host = Management::start(&keys, &server, "qa", "127.0.0.1:0".parse()?)?;
    let client = base.dir("guest")?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.click("Join a server");
    w.choose(&client, Kind::Client)?;
    w.expect("Sign in with Microsoft");
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    w.tick(vec![Event::Paste(host.invite("127.0.0.1")?.link())]);
    w.settle();
    w.click("Test connection");
    w.save_client_connection()?;
    w.dock("Content");
    w.expect("Required Mods");
    w.expect("Only available from your server");
    w.click("Mod Name");
    assert!(w.locate("b.jar").top() < w.locate("a.jar").top());
    w.click("Mod Name");
    assert!(w.locate("a.jar").top() < w.locate("b.jar").top());
    w.click("Download");
    w.expect("Download from your server?");
    w.expect("This file has no Modrinth match. Download it from your server just this once?");
    w.click("Cancel");
    ensure!(!client.child("mods/a.jar")?.exists());
    w.click("Download");
    w.click("Use server");
    let files = client.dir("mods")?;
    ensure!(fs::read(files.child("a.jar")?)? == b"a.jar");
    ensure!(!files.child("b.jar")?.exists() && !files.child("c.jar")?.exists());
    fs::write(shared.child("a.jar")?, b"updated")?;
    w.click("Refresh");
    w.click("Sync required (2)");
    w.expect(
        "These 2 files have no Modrinth match. Download them from your server just this once?",
    );
    w.click("Use server");
    ensure!(fs::read(files.child("a.jar")?)? == b"updated");
    ensure!(fs::read(files.child("b.jar")?)? == b"b.jar");
    ensure!(!files.child("c.jar")?.exists());
    w.scroll(-535.);
    w.click("Download");
    w.click("Use server");
    w.scroll(-535.);
    w.click("Disable");
    ensure!(files.child("c.jar.disabled")?.exists() && !files.child("c.jar")?.exists());
    w.click("Disabled mods (1)");
    assert!(!w.output.iter().any(|(s, _)| s == "c.jar"));
    w.click("Disabled mods (1)");
    w.click("Enable");
    ensure!(files.child("c.jar")?.exists() && !files.child("c.jar.disabled")?.exists());
    ensure!(Client::load(&client)?.selection("mods")? == ["c.jar"]);
    w.scroll(1600.);
    w.click("Resource Packs");
    w.expect("Only available from your server");
    w.click("Download");
    w.click("Use server");
    ensure!(
        client.child("resourcepacks/a.zip")?.exists()
            && !client.child("resourcepacks/b.zip")?.exists()
    );
    w.click("Download optional (1)");
    w.click("Use server");
    ensure!(client.child("resourcepacks/b.zip")?.exists());
    ensure!(Client::load(&client)?.selection("resourcepacks")?.len() == 2);
    Ok(())
}

#[test]
fn imported_31_local_files_are_required_not_31_extra_mods() -> Result<()> {
    use crate::{
        control::Client,
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let client = base.dir("game")?;
    let profile = base.dir("profile")?;
    Client::default().save(&client)?;
    let files = client.dir("mods")?;
    let server = base.dir("host")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let shared = server.dir("client/mods")?;
    for i in 0..31 {
        let name = format!("test-{i:02}.jar");
        for root in [&files, &shared] {
            std::fs::write(root.child(&name)?, name.as_bytes())?;
        }
    }
    let host = Management::start(&base.dir("keys")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let instance = Instance::new(Kind::Client, "Guest", client.path())?;
    Session::register(&host.invite("127.0.0.1")?, &instance.id, &instance.name)?.save(&client)?;
    crate::auth::test_account().save(&profile, &instance.id)?;
    Profile::open(profile.path())?.edit(|p| p.register(instance))?;
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.expect("31 files");
    w.click("Hide list");
    w.expect("0 extra mods");
    w.click("Show required (31)");
    w.expect("test-00.jar");
    w.click("Hide required (31)");
    std::fs::write(files.child("test-02.jar")?, b"changed")?;
    w.click("Refresh");
    w.expect("1 extra mod");
    w.expect("test-02.jar");
    w.expect("Show required (30)");
    assert_eq!(std::fs::read(files.child("test-00.jar")?)?, b"test-00.jar");
    Ok(())
}

#[test]
fn local_client_mod_table_keeps_manual_controls_and_scoped_delete() -> Result<()> {
    use crate::{
        control::Client,
        profile::{Instance, Profile},
    };
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let client = base.dir("game")?;
    let profile = base.dir("profile")?;
    Client::default().save(&client)?;
    let files = client.dir("mods")?;
    fs::write(files.child("manual.jar")?, b"demo")?;
    fs::write(files.child("local.jar.disabled")?, b"other")?;
    let item = Instance::new(Kind::Client, "Guest", client.path())?;
    let host_dir = base.dir("host")?;
    crate::profile::Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host_dir)?;
    let host = crate::management::Management::start(
        &base.dir("keys")?,
        &host_dir,
        "qa",
        "127.0.0.1:0".parse()?,
    )?;
    crate::management::Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?
        .save(&client)?;
    crate::auth::test_account().save(&profile, &item.id)?;
    Profile::open(profile.path())?.edit(|p| p.register(item))?;
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.scroll(-650.);
    w.expect("Mod Name");
    w.expect("2 mods");
    w.expect("Disabled mods (1)");
    w.click("Enable");
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| s.starts_with("Disabled mods ("))
    );
    ensure!(files.child("local.jar")?.is_file());
    let r = w
        .ctx
        .read_response(egui::Id::new(("client-delete", "manual.jar")))
        .context("remove control")?
        .rect;
    w.click_at(r.center());
    w.click("Cancel");
    ensure!(files.child("manual.jar")?.is_file());
    w.click_at(r.center());
    w.click("Delete");
    ensure!(!files.child("manual.jar")?.exists() && files.child("local.jar")?.exists());
    Ok(())
}

#[test]
fn a_connected_player_can_repair_incomplete_game_files_from_play() -> Result<()> {
    use crate::{
        management::{Management, Session},
        profile::{Instance, Profile, Server},
        storage::write_json,
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let host = Management::start(&base.dir("keys")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let game = base.dir("client")?;
    let item = Instance::new(Kind::Client, "Guest", game.path())?;
    Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?.save(&game)?;
    crate::auth::test_account().save(&profile, &item.id)?;
    Profile::open(profile.path())?.edit(|data| data.register(item))?;
    let version = game.dir("versions/1.21.1")?;
    std::fs::write(version.child("1.21.1.jar")?, b"game")?;
    write_json(
        &version.child("1.21.1.json")?,
        &serde_json::json!({"id":"1.21.1", "libraries":[{"name":"test:lib:1"}]}),
    )?;
    let mut w = Window::open(&profile)?;
    w.settle();
    w.expect("Repair files");
    w.expect("Repair needed");
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| s == "Ready" || s == "Get Minecraft")
    );
    w.click("Launch options");
    w.expect("Repair files");
    assert!(!game.child("libraries/test/lib/1/lib-1.jar")?.exists());
    std::fs::write(
        game.dir("libraries/test/lib/1")?.child("lib-1.jar")?,
        b"library",
    )?;
    drop(w);
    let mut w = Window::open(&profile)?;
    w.settle();
    w.expect("Ready");
    Ok(())
}

#[test]
fn play_discovers_new_assets_on_first_connection_and_stops_when_the_offer_changes() -> Result<()> {
    use crate::{
        control::Client,
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    fs::write(server.child("server.properties")?, "online-mode=false\n")?;
    let keys = base.dir("keys")?;
    let mods = server.dir("client/mods")?;
    fs::write(mods.child("library.jar")?, b"original")?;
    fs::write(mods.child("optional.jar")?, b"opt")?;
    crate::mods::set_required(&keys, "optional.jar", false)?;
    let assets = server.dir("client/shaderpacks")?;
    fs::write(assets.child("demo.zip")?, b"shader")?;
    let client = base.dir("guest")?;
    let profile = base.dir("profile")?;
    let host = Management::start(&keys, &server, "qa", "127.0.0.1:0".parse()?)?;
    let item = Instance::new(Kind::Client, "Guest", client.path())?;
    Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?.save(&client)?;
    crate::auth::test_account().save(&profile, &item.id)?;
    let mut config = Client::load(&client)?;
    config.download_preferences.primary_source = crate::control::Source::Server;
    config.save(&client)?;
    Profile::open(profile.path())?.edit(|p| p.register(item))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1600.);
    w.settle();
    w.expect("Optional files (1)");
    w.expect("Required mods");
    fs::write(mods.child("library.jar")?, b"changed")?;
    fs::write(assets.child("demo.zip")?, b"changed")?;
    w.click("Download mods (1)");
    ensure!(!client.child("mods/library.jar")?.exists());
    ensure!(
        w.output.iter().all(|(text, _)| text != "Try Modrinth"),
        "A stale offer must not suggest changing providers."
    );
    w.click("Optional files (1)");
    w.click("Download Shaders (1)");
    ensure!(!client.child("shaderpacks/demo.zip")?.exists());
    w.click("Back to Play");
    w.click("Refresh");
    w.click("Download mods (1)");
    ensure!(client.child("mods/library.jar")?.exists());
    ensure!(!client.child("mods/optional.jar")?.exists());
    assert!(!w.output.iter().any(|(text, _)| text == "Required mods"));
    w.expect("Get Minecraft");
    w.click("Optional files (1)");
    w.expect("Back to Play");
    w.press(egui::Key::Escape);
    w.expect("Get Minecraft");
    w.click("Optional files (1)");
    w.click("Download Shaders (1)");
    ensure!(fs::read(client.child("shaderpacks/demo.zip")?)? == b"changed");
    // One reviewed queue for new and changed shaders. Reject changes to
    // the expected local file state before starting either transfer.
    fs::write(assets.child("demo.zip")?, b"updated shader")?;
    fs::write(assets.child("extra.zip")?, b"new shader")?;
    w.click("Launch options");
    w.click("Refresh");
    w.click("Optional files (2)");
    w.expect("Sync Shaders (2)");
    let local = client.child("shaderpacks/extra.zip")?;
    fs::write(&local, b"private copy")?;
    w.click("Sync Shaders (2)");
    ensure!(fs::read(&local)? == b"private copy");
    ensure!(fs::read(client.child("shaderpacks/demo.zip")?)? == b"changed");
    fs::remove_file(&local)?;
    w.click("Refresh");
    w.click("Sync Shaders (2)");
    ensure!(fs::read(&local)? == b"new shader");
    ensure!(fs::read(client.child("shaderpacks/demo.zip")?)? == b"updated shader");
    fs::remove_file(assets.child("extra.zip")?)?;
    fs::remove_file(assets.child("demo.zip")?)?;
    // Syncing the last item returns to Play. Request the new list from
    // the host instead of leaving a disconnected refresh on that screen.
    w.expect("Get Minecraft");
    assert!(w.app.play_scene());
    w.dock("Connection");
    w.click("Refresh");
    w.dock("Play");
    w.click("Optional files (2)");
    w.click("Remove Shaders (2)");
    w.expect("Remove shaders?");
    w.click("Cancel");
    ensure!(local.exists() && client.child("shaderpacks/demo.zip")?.exists());
    w.click("Remove Shaders (2)");
    w.click("Remove files");
    ensure!(!local.exists());
    ensure!(!client.child("shaderpacks/demo.zip")?.exists());
    ensure!(Client::load(&client)?.selection("shaderpacks")?.is_empty());
    Ok(())
}

#[test]
fn matching_reviews_require_a_choice_and_expire_on_a_changed_descriptor() -> Result<()> {
    use crate::{
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let client = base.dir("guest")?;
    let profile = base.dir("profile")?;
    let host = Management::start(&base.dir("keys")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let item = Instance::new(Kind::Client, "Test Client", client.path())?;
    Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?.save(&client)?;
    crate::auth::test_account().save(&profile, &item.id)?;
    Profile::open(profile.path())?.edit(|p| p.register(item))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1600.);
    w.app.fixture_matching("match-review")?;
    w.settle();
    w.expect("Review changes");
    w.expect("Optional utilities");
    w.click("Additions (2)");
    w.expect("mods/required.jar");
    w.click("Install client pack");
    w.expect("Review changes");
    w.click("Keep mine");
    w.click("Install client pack");
    ensure!(!client.child("mods/required.jar")?.exists());
    ensure!(std::fs::read(client.child("config/test.cfg")?)? == b"mine");
    ensure!(
        w.output.iter().all(|(s, _)| s != "Install client pack"),
        "An obsolete review was presented for reuse"
    );
    Ok(())
}

#[test]
fn native_update_reminders_respect_the_profile_and_the_exact_version() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let release = crate::desktop::updates::simulated_release(1)?;
    let version_label = format!("Version {}", release.version());
    let mut w = Window::open(&profile)?;
    w.app.register(crate::profile::Instance::new(
        Kind::Server,
        "Host",
        base.dir("host")?.path(),
    )?)?;
    w.app.updates.enabled = true;
    w.app.update_available(Ok(Some(release.clone())), true);
    w.settle();
    w.expect(&version_label);
    assert!(!w.output.iter().any(|(s, _)| s == "Download update"));
    w.click("View details");
    w.expect("Download update");
    w.click("Install and restart Core after download");
    w.click("Remind me later");
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "Download update" | "View details"))
    );
    w.app.update_available(Ok(Some(release.clone())), true);
    w.settle();
    w.click("View details");
    w.click("Skip version");
    drop(w);
    let mut w = Window::open(&profile)?;
    w.app.updates.enabled = true;
    w.app.update_available(Ok(Some(release)), true);
    w.settle();
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "Download update" | "View details"))
    );
    w.click("⚙");
    w.click("Updates");
    w.expect("Download update");
    w.expect(&version_label);
    w.click("Done");
    let next = crate::desktop::updates::simulated_release(2)?;
    let next_label = format!("Version {}", next.version());
    w.app.update_available(Ok(Some(next)), true);
    w.settle();
    w.expect(&next_label);
    w.click("View details");
    w.expect("Download update");
    Ok(())
}

#[test]
fn native_update_alerts_reach_clients_but_leave_preview_copies_alone() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.app.update_available(
        Ok(Some(crate::desktop::updates::simulated_release(1)?)),
        true,
    );
    w.settle();
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "Download update" | "View details"))
    );
    w.app.register(crate::profile::Instance::new(
        Kind::Client,
        "Client",
        base.dir("client")?.path(),
    )?)?;
    w.app.updates.enabled = true;
    w.app.update_available(
        Ok(Some(crate::desktop::updates::simulated_release(2)?)),
        true,
    );
    w.settle();
    w.expect("View details");
    w.expect("App update");
    w.click("View details");
    w.expect("Core servers require matching launcher versions.");
    w.click("Remind me later");
    w.click("App update");
    w.expect("Download update");
    w.click("Skip version");
    assert!(!w.output.iter().any(|(s, _)| s == "App update"));
    w.click("⚙");
    w.click("Updates");
    w.expect("Download update");
    w.expect("Core servers require matching launcher versions.");
    Ok(())
}

#[test]
fn standalone_game_gets_update_details_without_a_server_warning() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    let client = base.dir("client")?;
    crate::control::Client::standalone(
        "Solo",
        crate::runtime::Runtime::new("1.21.1", "vanilla", "")?,
    )
    .save(&client)?;
    w.app
        .register(crate::profile::Instance::standalone("Solo", client.path())?)?;
    w.app.updates.enabled = true;
    w.click("⚙");
    w.app.update_available(
        Ok(Some(crate::desktop::updates::simulated_release(1)?)),
        true,
    );
    w.settle();
    assert!(!w.output.iter().any(|(s, _)| s == "View details"));
    w.click("Done");
    w.expect("View details");
    w.click("View details");
    w.expect("Download update");
    assert!(
        !w.output.iter().any(
            |(s, _)| s.contains("matching launcher versions") || s.contains("join your server")
        )
    );
    w.click("Skip version");
    Ok(())
}

#[test]
fn fulfilled_watches_show_independent_dismissible_availability_alerts() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = Window::open(&root.dir("profile")?)?;
    w.app.register(crate::profile::Instance::new(
        Kind::Server,
        "Host",
        root.dir("server")?.path(),
    )?)?;
    let events = (0..7)
        .map(|i| {
            serde_json::json!({
                "modName":format!("Item {i}"),"versionFound":"v2",
                "target":{"mc":"1.21.1","loader":"fabric","loaderVersion":"0.16.0"}
            })
        })
        .collect::<Vec<_>>();
    w.app.mod_availability(&w.app.id(), &events)?;
    w.settle();
    w.expect("Item 6 now available");
    w.expect("1.21.1/fabric 0.16.0 • v2");
    assert_eq!(
        w.output
            .iter()
            .filter(|(name, _)| name.ends_with(" now available"))
            .count(),
        2
    );
    assert!(
        !w.output
            .iter()
            .any(|(name, _)| name == "Item 4 now available")
    );
    w.click("×");
    w.expect("Item 4 now available");
    assert!(
        !w.output
            .iter()
            .any(|(name, _)| name == "Item 6 now available")
    );
    w.dock("Players");
    w.expect("Item 4 now available");
    Ok(())
}

#[test]
fn local_matches_require_explicit_confirmation_and_only_update_metadata() -> Result<()> {
    use crate::mods::{Location, Store};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("server")?;
    crate::profile::Server::default().save(&host)?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.app.register(crate::profile::Instance::new(
        Kind::Server,
        "Host",
        host.path(),
    )?)?;
    let list = || -> Result<crate::mods::Item> {
        Store::new(&host, Kind::Server)
            .list(Location::Shared, &crate::job::Job::default())?
            .into_iter()
            .find(|row| row.file == "fixture.jar")
            .context("Missing installed file")
    };
    for (screen, action) in [
        ("manual-confirm", "Cancel"),
        ("manual-match", "Cancel"),
        ("manual-pending", "Dismiss suggestion"),
        ("auto-match", "Dismiss"),
    ] {
        w.app.fixture_mods(screen)?;
        w.settle();
        w.click(action);
        assert!(list()?.project_id.is_empty());
        assert!(
            !w.output
                .iter()
                .any(|(s, _)| s == "Save match" || s == "Dismiss")
        );
    }
    w.app.fixture_mods("manual-select")?;
    w.settle();
    w.click("Save match");
    w.expect("Choose version");
    assert!(list()?.project_id.is_empty());
    w.click("Choose version");
    w.click("1.2.0  ·  2026-12-18");
    w.click("Save match");
    let matched = list()?;
    assert_eq!(matched.project_id, "abcdefg0");
    assert_eq!(matched.version_id, "v1234567");
    assert_eq!(
        std::fs::read(host.child("client/mods/fixture.jar")?)?,
        b"synthetic"
    );
    Ok(())
}

#[test]
fn replacing_a_file_during_manual_matching_invalidates_the_choice() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("server")?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.app.register(crate::profile::Instance::new(
        Kind::Server,
        "Host",
        host.path(),
    )?)?;
    w.app.fixture_mods("manual-confirm")?;
    w.settle();
    let path = host.child("client/mods/fixture.jar")?;
    std::fs::write(&path, "replaced")?;
    w.click("Save match");
    let items = crate::mods::Store::new(&host, Kind::Server)
        .list(crate::mods::Location::Shared, &crate::job::Job::default())?;
    assert!(items.iter().all(|item| item.project_id.is_empty()));
    assert_eq!(std::fs::read(path)?, b"replaced");
    Ok(())
}

#[test]
#[ignore = "Uses a Modrinth release in a disposable instance"]
fn native_drop_suggests_the_exact_jar_and_waits_for_confirmation() -> Result<()> {
    use crate::{
        job::Job,
        mods::{Location, Store},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let profile = base.dir("profile")?;
    let mut w = Window::open(&profile)?;
    crate::profile::Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.14".into()),
        ..Default::default()
    }
    .save(&server)?;
    w.app.register(crate::profile::Instance::new(
        Kind::Server,
        "Host",
        server.path(),
    )?)?;
    let web = &w.app.hub.web;
    let project = "AANobbMI";
    let release = crate::catalog::versions(web, project, "mod", "1.21.1", "fabric")?.remove(0);
    let incoming = base.dir("incoming")?;
    web.download_many(
        &incoming,
        &[(release.file.clone(), release.artifact.clone())],
        &Job::default(),
    )?;
    let source = incoming.child(&release.file)?;
    let expected = crate::storage::sha256(&source)?;
    w.settle();
    w.dock("Content");
    w.click("Mods");
    w.drop_file(source);
    w.click("Import");
    let start = std::time::Instant::now();
    while !w.output.iter().any(|(name, _)| name == "Dismiss") && start.elapsed().as_secs() < 40 {
        w.tick(vec![]);
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    w.expect("Dismiss");
    let list = || Store::new(&server, Kind::Server).list(Location::Mods, &Job::default());
    assert!(list()?[0].project_id.is_empty());
    drop(w);
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.click("Mods");
    w.expect("Dismiss");
    w.click("Use match");
    let matched = list()?.remove(0);
    assert_eq!(matched.project_id, project);
    assert_eq!(matched.version_id, release.id);
    assert_eq!(matched.sha256, expected);
    assert!(matched.matched);
    let key = format!("{}|{}|true", matched.file.to_lowercase(), matched.sha256);
    let point = w
        .ctx
        .read_response(egui::Id::new(("reset-mod-match", key)))
        .context("No reset button after confirming")?
        .rect
        .center();
    w.click_at(point);
    let reset = list()?.remove(0);
    assert!(reset.project_id.is_empty() && !reset.matched);
    assert_eq!(reset.sha256, expected);
    Ok(())
}

#[test]
fn startup_diagnostics_preserve_unreadable_history_and_can_retry_without_a_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    crate::profile::Profile::open(profile.path())?.edit(|data| {
        data.register(crate::profile::Instance::new(
            Kind::Server,
            "Host",
            base.dir("server")?.path(),
        )?)
    })?;
    let path = profile.child("config/rust-release-notices.json")?;
    std::fs::write(&path, b"{broken secret=do-not-include")?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(800., 600.);
    w.settle();
    w.expect("Modpack notifications paused");
    w.expect("Start server");
    assert!(!w.output.iter().any(|(text, _)| text == "Restart"
        || text == "Copy details"
        || text == "Check for updates"));
    w.click("Review");
    w.expect("Diagnostics");
    w.expect("Open log");
    w.click("Copy details");
    let report = w.clipboard.as_deref().context("Missing health report")?;
    assert!(
        report.contains("startup health")
            && report.contains("notification")
            && !report.contains("do-not-include")
    );
    w.click("Try again");
    w.expect("Still unable to read the file. Open the log for details.");
    assert_eq!(std::fs::read(&path)?, b"{broken secret=do-not-include");
    assert!(!w.app.quit && w.app.inbox.is_none());
    w.click("Open log");
    w.expect("Entry details");
    w.app.close_logger();
    w.settle();
    std::fs::write(&path, br#"{"last":{},"notices":[]}"#)?;
    w.click("Try again");
    w.expect("Modpack notifications restored.");
    assert!(w.app.inbox.is_some() && !w.app.quit);
    w.click("Done");
    w.expect("Start server");
    assert!(
        !w.output
            .iter()
            .any(|(text, _)| text == "Modpack notifications paused")
    );
    drop(w);
    std::fs::write(&path, b"{broken")?;
    let mut recovered = Window::open(&profile)?;
    recovered.click("Review");
    recovered.click("Restart");
    assert!(recovered.app.quit);
    Ok(())
}

#[test]
fn client_mod_review_can_show_details_and_continue_without_writing_files() -> Result<()> {
    use crate::{
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("host")?;
    let player = base.dir("client")?;
    let guest = Instance::new(Kind::Client, "Guest", player.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(guest))?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(
        &base.dir("fixture")?,
        &game,
        "server",
        "127.0.0.1:0".parse()?,
    )?;
    let session = Session::register(&host.invite("127.0.0.1")?, "guest", "Test Client")?;
    let mut info = session.info()?;
    info["serverProperties"]["online-mode"] = "false".into();
    let mut w = Window::open(&profile)?;
    w.app.friend.connected(session, info);
    w.app.friend.files = crate::client::GameFiles::Ready;
    w.app.friend.fixture_name();
    w.app.fixture_compatibility("client-updates")?;
    w.settle();
    w.expect("Client updates");
    w.expect("Blue Skies");
    w.expect("1.0 → 2.0");
    w.expect("Mod changes (1)");
    w.expect("1 incompatible mod");
    assert!(
        !w.app.play_scene(),
        "Pending compatibility choices must block quick launch"
    );
    w.click("Review compatibility");
    w.expect("Review client mods");
    w.click("View Details");
    w.expect("Mod compatibility");
    w.expect("Iron Tools");
    w.click("Back");
    w.expect("Incompatible mods");
    w.size = egui::vec2(778., 544.);
    w.settle();
    w.click("Continue Anyway");
    w.expect("Launch options");
    assert!(!player.child("mods/Blue Skies.jar")?.exists());
    Ok(())
}

#[test]
fn download_details_copy_scrubs_secrets_and_retry_replays_only_the_reviewed_job() -> Result<()> {
    use crate::{
        job::downloads::{Origin, Stage},
        profile::{Instance, Profile},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    Profile::open(profile.path())?.edit(|data| {
        data.register(Instance::new(
            Kind::Server,
            "Downloads",
            base.dir("host")?.path(),
        )?)
    })?;
    let mut w = Window::open(&profile)?;
    w.dock("Content");
    w.click("Mods");
    let failed = Arc::new(AtomicBool::new(false));
    w.app.run_download(
        "Installing files",
        move |_, job| {
            let order = job.schedule(1, |_| ("Mod.jar", Origin::Server, Some(60)));
            let (_, file) = order.claim().unwrap();
            if !failed.swap(true, Ordering::SeqCst) {
                anyhow::bail!("Connection closed. https://example.org/#secret=never-copy-this");
            }
            file.file_received(60);
            file.stage_file(Stage::Staged);
            Ok(())
        },
        |_, ()| Ok(()),
    );
    w.settle();
    w.expect("Download failed");
    w.expect("Your server");
    w.click("Details");
    w.expect("Connection interrupted");
    w.expect("Your server");
    w.expect("Try again");
    assert!(w.output.iter().all(|(s, _)| !s.contains("never-copy-this")));
    w.click("Copy details");
    let report = w.clipboard.as_deref().context("Missing report")?;
    assert!(
        report.contains("Mod.jar")
            && report.contains("Connection interrupted")
            && report.contains("omitted")
            && !report.contains("never-copy-this")
    );
    let id = w.app.logs.latest_id();
    w.click("Open log");
    w.expect("Entry details");
    ensure!(
        w.app.logs.latest_id() == id,
        "Opening a download error duplicated it"
    );
    w.app.close_logger();
    w.settle();
    w.click("Details");
    w.click("Try again");
    w.expect("1 file downloaded");
    ensure!(!w.output.iter().any(|(v, _)| v == "Mod.jar"));
    w.click_at(
        w.ctx
            .read_response(egui::Id::new("downloads-expand"))
            .unwrap()
            .rect
            .center(),
    );
    w.expect("Download completed");
    w.expect("Mod.jar");
    w.click_at(
        w.ctx
            .read_response(egui::Id::new("downloads-toggle"))
            .unwrap()
            .rect
            .center(),
    );
    w.expect("1 file downloaded");
    ensure!(!w.output.iter().any(|(v, _)| v == "Mod.jar"));
    Ok(())
}

#[test]
#[ignore = "Uses a public Modrinth release with a required dependency in a disposable instance"]
fn native_compatibility_report_finds_and_installs_missing_client_side_dependencies() -> Result<()> {
    use crate::{
        job::Job,
        mods::{Location, Store},
        profile::{Instance, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("host")?;
    let mut w = Window::open(&base.dir("profile")?)?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.14".into()),
        ..Default::default()
    }
    .save(&server)?;
    w.app
        .register(Instance::new(Kind::Server, "Host", server.path())?)?;
    let web = &w.app.hub.web;
    let release = crate::catalog::versions(web, "PtjYWJkn", "mod", "1.21.1", "fabric")?
        .into_iter()
        .find(|r| {
            r.dependencies.iter().any(|d| {
                d.dependency_type == "required" && d.project_id.as_deref() == Some("AANobbMI")
            })
        })
        .context("Missing test release with a known dependency")?;
    let store = Store::new(&server, Kind::Server);
    let job = Job::default();
    store.install(&[Location::Shared], web, &release, None, &job)?;
    ensure!(store.list(Location::Shared, &job)?.len() == 1);
    w.settle();
    w.dock("Content");
    w.click("Mods");
    let finish = |w: &mut Window| -> Result<()> {
        let start = std::time::Instant::now();
        while w.app.busy() {
            ensure!(
                start.elapsed().as_secs() < 150,
                "Compatibility check timed out"
            );
            w.settle();
        }
        Ok(())
    };
    w.click("Check compatibility");
    finish(&mut w)?;
    w.expect("Missing dependency");
    if let Some(label) = w
        .output
        .iter()
        .find(|(v, _)| v.starts_with("Download missing ("))
        .map(|v| v.0.clone())
    {
        w.click(&label);
    } else {
        w.click("Download");
    }
    finish(&mut w)?;
    let installed = store.list(Location::Shared, &job)?;
    ensure!(
        installed.iter().any(|v| v.project_id == "AANobbMI"),
        "Sodium was not installed: {:?}",
        w.app.notice
    );
    ensure!(
        store.list(Location::Mods, &job)?.is_empty(),
        "Client dependency appeared on server"
    );
    ensure!(
        installed
            .iter()
            .any(|v| v.project_id == release.project && v.version_id == release.id)
    );
    ensure!(w.output.iter().any(|(v, _)| v.contains("checked")));
    ensure!(
        !w.output.iter().any(|(v, _)| v == "Missing dependency"),
        "Remaining dependencies after installation: {:?}",
        w.output.iter().map(|(v, _)| v).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn play_can_cancel_preparation_and_recover_from_an_invalid_profile_without_launching_java()
-> Result<()> {
    use crate::{
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("host")?;
    let player = base.dir("client")?;
    let guest = Instance::new(Kind::Client, "Guest", player.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(guest))?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(
        &base.dir("fixture")?,
        &game,
        "server",
        "127.0.0.1:0".parse()?,
    )?;
    let session = Session::register(&host.invite("127.0.0.1")?, "guest", "Test Client")?;
    let mut info = session.info()?;
    info["serverProperties"]["online-mode"] = "false".into();
    let mut w = Window::open(&profile)?;
    w.app.friend.connected(session, info);
    w.app.friend.files = crate::client::GameFiles::Ready;
    w.app.friend.fixture_name();
    let (tx, rx) = std::sync::mpsc::channel();
    w.app.run(
        "Launching Minecraft",
        move |_, job| {
            let since = std::time::Instant::now();
            while job.check().is_ok() && since.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = tx.send(job.check().is_err());
            Ok(())
        },
        |_, _| Ok(()),
    );
    for _ in 0..4 {
        w.tick(vec![]);
    }
    w.expect("Cancel launch");
    w.click("Cancel launch");
    assert!(rx.recv_timeout(std::time::Duration::from_secs(1))?);
    w.expect("Launch options");
    w.click("Play");
    w.expect("Couldn’t start Minecraft");
    let failure = w.app.logs.entries().back().unwrap();
    assert!(failure.error);
    let data = failure.details.data.as_ref().unwrap();
    assert_eq!(data["operation"], "Launching Minecraft");
    assert_eq!(data["outcome"], "failed");
    w.click("Back to Play");
    w.expect("Launch options");
    assert!(!w.app.running() && !player.child("versions")?.exists());
    Ok(())
}

#[test]
fn leaving_archive_review_cancels_the_worker_and_discards_a_queued_success() -> Result<()> {
    use crate::{
        desktop::{Event as WorkerEvent, Task},
        job::Job,
    };
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut window = Window::open(&root.dir("profile")?)?;
    window.app.register(crate::profile::Instance::new(
        Kind::Server,
        "Host",
        root.dir("host")?.path(),
    )?)?;
    for (name, task, back) in [
        (
            "pack-asset",
            "Reading release archive",
            "Choose another release",
        ),
        (
            "pack-inspection",
            "Reviewing server pack",
            "Choose another file",
        ),
        (
            "pack-asset",
            "Reading release archive",
            "Host  /  Server pack",
        ),
    ] {
        window.app.fixture_lifecycle(name)?;
        let job = Job::observed();
        let epoch = window.app.epoch;
        window.app.task = Some(Task {
            label: task.into(),
            started: std::time::Instant::now(),
            job: job.clone(),
        });
        for _ in 0..4 {
            window.tick(vec![]);
        }
        let pos = window.locate(back).center();
        window.tick(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            window.tick(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert!(job.check().is_err(), "{back} did not cancel the task");
        window
            .app
            .sender
            .send(WorkerEvent::Completed(
                epoch,
                job,
                Ok(Box::new(|_| panic!("a stale review reopened"))),
            ))
            .unwrap();
        window.settle();
        assert!(!window.app.busy());
        assert!(
            !window
                .output
                .iter()
                .any(|(label, _)| label == "Inspection in progress…")
        );
    }
    Ok(())
}

#[test]
fn legacy_profile_sources_follow_their_own_folder_and_respect_an_explicit_local_choice()
-> Result<()> {
    use crate::control::{Client, Source};
    use crate::storage::{read_json, write_json};
    use serde_json::{Value, json};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let file = profile.dir("config")?.child("minecraft-core-config.json")?;
    let a = root.dir("first")?;
    let b = root.dir("second")?;
    let config = a.child("client-config.json")?;
    write_json(
        &config,
        &json!({"clientName":"First","clientId":"a","serverPort":"8123","other":"keep"}),
    )?;
    let old = std::fs::read(&config)?;
    let path = a.path().to_string_lossy().to_string();
    write_json(
        &file,
        &json!({
            "currentInstanceId":"a","serverSettings":{"port":25565},"windowBounds":{"width":1200,"height":800},
            "instances":[{"type":"client","name":"First","path":a.path(),"id":"a"},{"type":"client","name":"Second","path":b.path(),"id":"b"}],
            "appSettings":{"windowSize":"medium","minimizeToTray":true},
            "instanceConfigs":{(path.replace('\\',"/").to_uppercase()):{"downloadPreferences":{"primarySource":"server","fallbackSource":"modrinth"}},
                (b.path().to_str().unwrap()):{"downloadPreferences":{"primarySource":"modrinth","fallbackSource":"server"}}}
        }),
    )?;
    let old_profile = std::fs::read(&file)?;
    let mut window = Window::open(&profile)?;
    let choice = |win: &Window| win.app.friend.config.download_preferences.primary_source;
    assert_eq!(choice(&window), Source::Server);
    assert_eq!(std::fs::read(&file)?, old_profile);
    assert_eq!(std::fs::read(&config)?, old);
    assert!(!b.child("client-config.json")?.exists());
    // An unrelated edit without an open profile cannot override an inherited source.
    let mut plain = Client::load(&a)?;
    plain.max_memory = 4.;
    plain.save(&a)?;
    window.app.refresh();
    assert_eq!(choice(&window), Source::Server);
    window.app.profile.edit(|p| p.select("b"))?;
    window.app.reload();
    assert_eq!(choice(&window), Source::Modrinth);
    window.app.profile.edit(|p| p.select("a"))?;
    window.app.reload();
    assert_eq!(choice(&window), Source::Server);
    window.app.friend.config.download_preferences.primary_source = Source::Modrinth;
    window.app.friend.config.save(&a)?;
    window.app.reload();
    assert_eq!(choice(&window), Source::Modrinth);
    let kept: Value = read_json(&config)?;
    assert_eq!(kept["other"], "keep");
    assert_eq!(kept["downloadPreferences"]["fallbackSource"], "server");
    assert_eq!(read_json::<Value>(&file)?["serverSettings"]["port"], 25565);
    Ok(())
}

#[test]
fn server_console_pages_back_and_returns_to_live_output() -> Result<()> {
    use crate::profile::{Instance, Profile, Server};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let item = Instance::new(Kind::Server, "Host", game.path())?;
    Profile::open(profile.path())?.edit(|p| p.register(item))?;
    let mut w = Window::open(&profile)?;
    let lines = (0..800)
        .map(|n| format!("[03:04:05] [Server/INFO]: event {n}"))
        .collect::<Vec<_>>();
    w.app.hub.fixture_online(
        w.app.id(),
        &lines.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    w.settle();
    w.click("Console");
    w.scroll(-10000.);
    let sees = |w: &Window, label: &str| w.output.iter().any(|(s, _)| s.ends_with(label));
    ensure!(
        sees(&w, "Load Older Logs (400)"),
        "Missing history controls"
    );
    ensure!(sees(&w, "03:04:05] [Server/INFO]: event 799"));
    w.click("Load Older Logs (400)");
    w.expect("Load Older Logs (100)");
    ensure!(sees(&w, "event 799"));
    let mouse = w.locate("Jump To Latest").center() + egui::vec2(0., 85.);
    w.scroll_at(mouse, 18000.);
    // Once the inner scroll area reaches the top, excess wheel input
    // scrolls the outer dashboard. Bring the console back into view.
    w.scroll(-10000.);
    ensure!(
        sees(&w, "event 100") && !sees(&w, "event 799"),
        "Older messages were not reachable"
    );
    w.click("Jump To Latest");
    w.expect("Load Older Logs (400)");
    ensure!(sees(&w, "event 799") && !sees(&w, "event 100"));
    w.click("Load Older Logs (400)");
    w.click("Load Older Logs (100)");
    ensure!(!sees(&w, "Jump To Latest"));
    w.scroll_at(mouse, 24000.);
    w.scroll(-10000.);
    ensure!(sees(&w, "event 0"));

    // An online list longer than the window must keep every player's
    // menu accessible without scrolling the command box out of view.
    w.size = egui::vec2(778., 544.);
    let guests = (1..=48)
        .map(|i| format!("[Server thread/INFO]: Guest{i:02} joined the game"))
        .collect::<Vec<_>>();
    w.app.hub.fixture_online(
        w.app.id(),
        &guests.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    w.settle();
    w.expect("48 players");
    let command_y = w.locate("Send").center().y;
    let first = w.locate("Guest01");
    w.scroll_at(first.center(), -10_000.);
    let last = w.locate("Guest48");
    ensure!((w.locate("Send").center().y - command_y).abs() < 1.);
    ensure!(last.bottom() < command_y && command_y < w.size.y - 80.);
    w.click("Guest48");
    w.expect("Kick");
    Ok(())
}

#[test]
fn keep_both_requires_the_displayed_alternate_before_preflight_can_continue() -> Result<()> {
    use std::{fs, io::Write};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("Server")?;
    let config = server.dir("config")?;
    fs::write(config.child("one.cfg")?, b"edit")?;
    let archive = base.child("loose.zip")?;
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive)?);
    zip.start_file("config/one.cfg", zip::write::SimpleFileOptions::default())?;
    zip.write_all(b"incoming")?;
    drop(zip.finish()?);
    let mut win = Window::open(&base.dir("Profile")?)?;
    win.app.register(crate::profile::Instance::new(
        Kind::Server,
        "Server",
        server.path(),
    )?)?;
    win.settle();
    win.dock("Content");
    win.click("Modpack");
    win.expect("Add a modpack");
    win.drop_file(archive);
    win.click("Import files only");
    win.expect("Copy to config/one.pack.cfg");
    win.click("Review choices");
    win.expect("Keep both");
    win.click("Keep both");
    win.expect("Copy to config/one.pack.cfg");
    win.click("Review choices");
    win.expect("Import files");
    win.expect("1 added   ·   1 kept");
    win.click("View files");
    win.expect("config/one.cfg");
    win.expect("config/one.pack.cfg");
    win.click("Hide files");
    ensure!(!config.child("one.pack.cfg")?.exists());
    win.click("Import files");
    win.expect("Files imported");
    ensure!(fs::read(config.child("one.cfg")?)? == b"edit");
    ensure!(fs::read(config.child("one.pack.cfg")?)? == b"incoming");
    Ok(())
}

#[test]
fn mods_page_can_reconnect_and_read_the_current_offer_without_leaving_the_page() -> Result<()> {
    use crate::{
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let game = base.dir("game")?;
    let client = base.dir("guest")?;
    let profile = base.dir("data")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(&base.dir("keys")?, &game, "qa", "127.0.0.1:0".parse()?)?;
    let item = Instance::new(Kind::Client, "Guest", client.path())?;
    Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?.save(&client)?;
    crate::auth::test_account().save(&profile, &item.id)?;
    Profile::open(profile.path())?.edit(|p| p.register(item))?;
    let mut win = Window::open(&profile)?;
    win.dock("Content");
    win.expect("No mods shared by this server");
    win.app.friend.host()?.disconnect()?;
    win.click("Refresh");
    win.expect("Server unavailable");
    fs::write(game.dir("client/mods")?.child("rejoined.jar")?, b"new")?;
    win.click("Reconnect");
    win.expect("Required Mods");
    win.expect("Download");
    ensure!(host.count() == 1 && !client.child("mods/rejoined.jar")?.exists());
    Ok(())
}

mod browse;
mod density;
mod modpack;
mod sharing;
mod verification;

mod previous;

mod search;

#[test]
fn server_asset_picker_rejects_client_exports_before_any_download() -> Result<()> {
    use crate::profile::Instance;
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let mut win = Window::open(&base.dir("profile")?)?;
    win.app.register(Instance::new(
        Kind::Server,
        "Oak Hollow",
        base.dir("server")?.path(),
    )?)?;
    win.app.fixture_lifecycle("alpenglow-pack")?;
    win.size = egui::vec2(1200., 800.);
    win.settle();
    win.expect("Download server pack");
    win.expect("Pinevale-Server.zip");
    for file in ["Pinevale-MultiMC.zip", "Pinevale-Client.mrpack"] {
        win.click(file);
        win.expect("Download server pack");
        win.expect("Pinevale-Server.zip");
        win.expect("Client only");
        assert!(win.app.github_scene() && !win.app.busy());
    }
    win.click("Pinevale.zip");
    win.expect("Download and inspect");
    assert!(!win.app.busy());
    win.click("3 other files");
    win.click("Pinevale-Server.zip");
    win.expect("Download server pack");
    win.click("File details");
    win.expect("Suggest matching files in future releases");
    win.click("Choose another release");
    win.expect("GitHub releases");
    assert!(!win.app.github_scene() && !win.app.busy());
    Ok(())
}

#[test]
fn app_log_shortcut_opens_from_the_first_screen_without_a_server() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = Window::open(&Root::open(tmp.path())?)?;
    w.tick(vec![egui::Event::Key {
        key: egui::Key::L,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    }]);
    w.settle();
    w.expect("App log");
    w.app.close_logger();
    w.settle();
    w.expect("Play or host");
    w.click("⚙");
    w.click("Web panel");
    w.expect("Add a server to manage it in a browser.");
    w.click("Configure");
    w.expect("Password");
    Ok(())
}

#[test]
fn backing_out_of_an_interrupted_folder_never_attempts_recovery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    for kind in [Kind::Server, Kind::Client] {
        let mut w = Window::open(&root.dir("profile")?)?;
        let folder = root.dir("interrupted")?;
        let stage = folder.dir(".minecraft-core-transaction")?;
        let evidence = stage.child("journal.json")?;
        std::fs::write(&evidence, "untouched")?;
        w.size = egui::vec2(800., 600.);
        w.click(if kind == Kind::Server {
            "Set up a server"
        } else {
            "Join a server"
        });
        w.app.folder_selected(folder.path().into(), kind)?;
        w.settle();
        w.expect("Unfinished setup");
        w.click("Back");
        w.expect(if kind == Kind::Server {
            "Install a modpack"
        } else {
            "Invite link"
        });
        ensure!(w.app.recovery.is_none() && w.app.profile.data.instances.is_empty());
        ensure!(std::fs::read(&evidence)? == b"untouched");
    }
    Ok(())
}

#[test]
fn a_failed_recovery_retains_its_log_link_until_the_user_chooses_another_folder() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut w = Window::open(&root.dir("profile")?)?;
    let folder = root.dir("interrupted")?;
    let stage = folder.dir(".minecraft-core-transaction")?;
    let evidence = stage.child("journal.json")?;
    std::fs::write(&evidence, "broken")?;
    w.size = egui::vec2(778., 544.);
    w.click("Set up a server");
    w.app.folder_selected(folder.path().into(), Kind::Server)?;
    w.settle();
    w.click("Recover files");
    w.expect("Recovery needs review");
    let id = w.app.logs.latest_id();
    w.click("Open log");
    w.expect("Entry details");
    ensure!(w.app.logs.latest_id() == id && w.app.recovery.is_some());
    ensure!(std::fs::read(evidence)? == b"broken");
    Ok(())
}

#[test]
fn play_requires_only_the_host_selected_packs_and_keeps_extras_separate() -> Result<()> {
    use crate::{
        control::Client,
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let client = base.dir("guest")?;
    let profile = base.dir("profile")?;
    let manifests = server.dir("client/minecraft-core-manifests")?;
    for kind in ["shaderpacks", "resourcepacks"] {
        let folder = server.dir(&format!("client/{kind}"))?;
        std::fs::write(folder.child("world.zip")?, kind)?;
        std::fs::write(folder.child("extra.zip")?, b"optional")?;
        crate::storage::write_json(
            &manifests.child(&format!("{kind}-world.zip.json"))?,
            &serde_json::json!({"required":true}),
        )?;
    }
    let service = Management::start(&base.dir("keys")?, &server, "test", "127.0.0.1:0".parse()?)?;
    let player = Instance::new(Kind::Client, "Guest", client.path())?;
    Session::register(&service.invite("127.0.0.1")?, &player.id, &player.name)?.save(&client)?;
    crate::auth::test_account().save(&profile, &player.id)?;
    let mut config = Client::load(&client)?;
    config.download_preferences.primary_source = crate::control::Source::Server;
    config.save(&client)?;
    Profile::open(profile.path())?.edit(|p| p.register(player))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1400.);
    w.settle();
    w.expect("Required files (2)");
    w.expect("Optional files (2)");
    assert!(!w.app.client_content_ready());
    w.click("Download Shaders (1)");
    w.expect("Required files (1)");
    w.click("Download Resource Packs (1)");
    w.expect("Optional files (2)");
    assert!(w.app.client_content_ready());
    for kind in ["shaderpacks", "resourcepacks"] {
        assert_eq!(
            std::fs::read(client.child(&format!("{kind}/world.zip"))?)?,
            kind.as_bytes()
        );
        assert!(!client.child(&format!("{kind}/extra.zip"))?.exists());
    }
    Ok(())
}

#[test]
fn withdrawn_mod_can_be_disabled_in_play_and_kept_later_without_reenabling_it() -> Result<()> {
    use crate::{
        management::{Management, Session},
        profile::{Instance, Profile, Server},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let server = base.dir("host")?;
    let client = base.dir("guest")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let old = server.dir("client/mods")?.child("earlier.jar")?;
    std::fs::write(&old, b"shared")?;
    let service = Management::start(&base.dir("keys")?, &server, "test", "127.0.0.1:0".parse()?)?;
    let player = Instance::new(Kind::Client, "Guest", client.path())?;
    let session = Session::register(&service.invite("127.0.0.1")?, &player.id, &player.name)?;
    session.save(&client)?;
    session.sync(&client, &[], &crate::job::Job::default())?;
    std::fs::rename(&old, old.with_extension("jar.disabled"))?;
    crate::auth::test_account().save(&profile, &player.id)?;
    Profile::open(profile.path())?.edit(|p| p.register(player))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1200., 1250.);
    w.settle();
    w.expect("No longer shared by the server");
    w.click("Disable mods (1)");
    assert!(w.app.client_content_ready());
    let disabled = client.child("mods/earlier.jar.disabled")?;
    assert_eq!(std::fs::read(&disabled)?, b"shared");
    w.dock("Content");
    w.expect("No longer shared");
    assert!(!w.output.iter().any(|(s, _)| s == "Required Mods"));
    w.expect("earlier.jar");
    w.click("Keep");
    w.expect("My Mods");
    w.expect("1 mod");
    assert_eq!(std::fs::read(&disabled)?, b"shared");
    assert!(!client.child("mods/earlier.jar")?.exists());
    Ok(())
}
