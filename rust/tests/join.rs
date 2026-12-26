//! Opt-in integration tests using prepared QA folders. Each run copies the
//! required program files and prior EULA acceptance into a new, loopback-only
//! instance. Live joins require a fresh browser sign-in, kept only in the temporary profile.
#![cfg(windows)]
use anyhow::{Context, Result, ensure};
use minecraft_core::{
    backup::Scope,
    control::{Client, Hub},
    install,
    job::Job,
    management::{Invite, Session},
    process::State,
    profile::{Instance, Kind},
    storage::Root,
};
use std::time::Instant;

#[path = "fixtures/game.rs"]
mod game;
#[path = "fixtures/legacy.rs"]
mod legacy;
#[path = "fixtures/managed.rs"]
mod managed;
use game::{Shutdown, check_saved_server, wait_for};

#[test]
fn launch_failure_keeps_the_cause_above_a_large_mod_list() {
    let mut lines = std::collections::VecDeque::from([
        "Caused by: previous warning".into(),
        "---- Minecraft Crash Report ----".into(),
        "Description: Initializing game".into(),
        "java.lang.RuntimeException: Could not execute entrypoint provided by 'example'".into(),
        "Caused by: inner exception".into(),
        "Caused by: access_token=private".into(),
        "-- System Details --".into(),
    ]);
    lines.extend((0..700).map(|i| format!("Mod {i}")));
    lines.push_back("Java stopped unexpectedly".into());
    let excerpt = game::failure_lines(&lines);
    assert!(excerpt.len() <= 36);
    assert_eq!(excerpt[0], "Description: Initializing game");
    assert!(excerpt[1].contains("provided by 'example'"));
    assert_eq!(excerpt[2], "Caused by: inner exception");
    assert!(
        !excerpt
            .iter()
            .any(|s| s.contains("previous") || s.contains("private"))
    );
    assert_eq!(excerpt.last().unwrap(), "Java stopped unexpectedly");
    assert_eq!(game::failure_lines(&["short".into()].into()), ["short"]);
}

#[test]
#[ignore = "Live local server backup, retention and restore with a disposable, EULA-accepted QA server"]
fn live_backups_resume_saving_and_restore_after_a_failed_attempt() -> Result<()> {
    use minecraft_core::{backup, schedule::Schedule, transaction};
    use std::fs;
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let (server, mut settings) = game::provision_server(&root)?;
    Schedule {
        enabled: true,
        only_after_play: false,
        // Use the current cleanup policy. Old installations stored a low
        // retention_count even when count-based cleanup was disabled.
        retention: Some(backup::Retention {
            max_count: Some(2),
            min_keep: 1,
            ..Default::default()
        }),
        ..Default::default()
    }
    .write(&mut settings)?;
    settings.save(&server)?;
    let host = Instance::new(Kind::Server, "Backup trial", server.path())?;
    let hub = Hub::new(&root.dir("profile")?, std::slice::from_ref(&host))?;
    let _shutdown = Shutdown(hub.clone());
    let process = hub.start_server(&host.id, &Job::default())?;
    wait_for(&process, 180, |p| p.state() == State::Running)?;
    let resumed = |count| {
        wait_for(&process, 10, |p| {
            p.snapshot()
                .lines
                .iter()
                .filter(|s| s.contains("Automatic saving is now enabled"))
                .count()
                >= count
        })
    };
    let marker = server.child("world/qa-marker.txt")?;
    fs::write(&marker, b"manual")?;
    let manual = hub.backup(&host.id, Scope::World, "manual", &Job::default())?;
    resumed(1)?;
    // An unexpected hard link makes the live archive fail after save-off.
    let link = server.child("world/qa-link.txt")?;
    fs::hard_link(&marker, &link)?;
    assert!(
        hub.backup(&host.id, Scope::World, "auto", &Job::default())
            .is_err()
    );
    fs::remove_file(link)?;
    resumed(2)?;
    assert_eq!(backup::list(&server)?, std::slice::from_ref(&manual));
    let mut autos = Vec::new();
    for index in 0..3 {
        fs::write(&marker, format!("turn {index}"))?;
        let next = hub.backup(&host.id, Scope::World, "auto", &Job::default())?;
        resumed(index + 3)?;
        autos.insert(0, next);
    }
    let expired = autos.pop().unwrap();
    autos.push(manual.clone());
    assert_eq!(backup::list(&server)?, autos);
    assert_eq!(backup::storage_saved(&server)?, expired.size);
    assert!(process.snapshot().saves >= 5);
    assert_eq!(process.state(), State::Running);
    hub.stop_and_wait(&host.id, &Job::default())?;
    assert_eq!(process.snapshot().exit, Some(0));
    let safety = backup::restore(&server, &manual.name, Scope::World, &Job::default())?;
    assert_eq!(fs::read(&marker)?, b"manual");
    let safety = safety.context("Missing pre-restore safety copy")?;
    backup::restore(&server, &safety.name, Scope::World, &Job::default())?;
    assert_eq!(fs::read(&marker)?, b"turn 2");
    assert!(!transaction::needs_recovery(&server)?);
    let reopened = hub.start_server(&host.id, &Job::default())?;
    wait_for(&reopened, 180, |p| p.state() == State::Running)?;
    hub.stop_and_wait(&host.id, &Job::default())?;
    assert_eq!(reopened.snapshot().exit, Some(0));
    println!("Confirmed five live save resumes, retention, restore, undo and a clean reboot");
    Ok(())
}

#[test]
#[ignore = "Starts disposable Minecraft 1.21.1 game and private server with existing accepted QA EULA"]
fn real_private_game_join_live_backup_and_shutdown() -> Result<()> {
    exercise("vanilla", false)
}

#[test]
#[ignore = "Boots a private managed pack, joins with its companion and restores both QA instances"]
fn real_managed_pair_join_and_restore() -> Result<()> {
    exercise("vanilla", true)
}

#[test]
#[ignore = "Installs and joins real 1.21.1 loaders, using an accepted QA EULA and disposable instances"]
fn real_loader_pairs() -> Result<()> {
    let loaders =
        std::env::var("MC_QA_LOADERS").unwrap_or_else(|_| "fabric,quilt,neoforge,forge".into());
    let mut failures = vec![];
    for loader in loaders.split(',') {
        println!("Testing {loader}");
        if let Err(error) = exercise(loader, false) {
            eprintln!("{loader}: {error:#}");
            failures.push(format!("{loader}: {error:#}"));
        }
    }
    ensure!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn exercise(loader: &str, managed: bool) -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = Root::open(directory.path())?;
    let profile = root.dir("profile")?;
    let (server, game, settings) = game::provision(&root)?;
    let port = settings.port;
    let host = Instance::new(Kind::Server, "QA", server.path())?;
    let player = Instance::new(Kind::Client, "QA Client", game.path())?;
    let hub = Hub::new(&profile, &[host.clone(), player.clone()])?;
    let _shutdown = Shutdown(hub.clone());
    let job = Job::default();
    let account = game::verified_player()?;
    account.save(&profile, &player.id)?;
    let username = account.login.name.as_str();

    if loader != "vanilla" {
        use minecraft_core::{client, runtime::Runtime};
        let list = install::loaders(&hub.web, loader, "1.21.1")?;
        let release = list
            .iter()
            .find(|s| s.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .or(list.first())
            .context("No loader for 1.21.1")?;
        let requested = Runtime::new("1.21.1", loader, release)?;
        let time = Instant::now();
        println!("Selected {loader} {release}");
        install::install_server(&server, &hub.web, &settings, &requested, false, &job)
            .context("Server install")?;
        println!(
            "Server installed after {:.2}s",
            time.elapsed().as_secs_f32()
        );
        assert_eq!(
            install::verify_runtime(&server, &job)?,
            Some(requested.clone())
        );
        let id = client::install(&game, &requested, &hub.web, &job).context("Client install")?;
        assert_eq!(client::installed(&game, &requested)?, Some(id.clone()));
        println!(
            "Client installed {id} after {:.2}s",
            time.elapsed().as_secs_f32()
        );
    }
    let pair = managed
        .then(|| managed::install(&root, &server, &hub, &job))
        .transpose()?;
    let start = Instant::now();
    hub.start_host(&host.id)?;
    let process = hub.start_server(&host.id, &job)?;
    wait_for(&process, 180, |p| p.state() == State::Running).context("Server startup")?;
    println!(
        "Rust control server ready at {:.2}s",
        start.elapsed().as_secs_f32()
    );
    let invitation = Invite::parse(&hub.invite(&host.id, "127.0.0.1")?)?;
    let session = Session::register(&invitation, &player.id, &player.name)?;
    session.save(&game)?;
    if let Some(pair) = &pair {
        pair.attach(&hub, &session, &host.id, &player.id, &game, &job)?;
    } else {
        session.sync(&game, &[], &job)?;
    }
    let prefs = Client::load(&game)?;
    let launch = Instant::now();
    let game_process = hub.start_client(&player.id, &session, &prefs, &job)?;
    check_saved_server(&game, port).context("Launcher handoff")?;
    let joined = wait_for(&game_process, 150, |_| {
        process.snapshot().players.contains(username)
    });
    if let Err(error) = joined {
        for line in process.snapshot().lines.iter().rev().take(12).rev() {
            eprintln!("{line}");
        }
        return Err(error.context("Client join"));
    }
    println!(
        "Client on server in {:.2}s after Play",
        launch.elapsed().as_secs_f32()
    );
    let live = session.status()?;
    assert_eq!(live["isRunning"], true);
    assert_eq!(live["playerCount"], 1);
    assert_eq!(live["players"][0], username);
    assert!(live["uptimeMs"].as_u64().is_some_and(|value| value > 0));
    if loader == "vanilla" && !managed {
        use minecraft_core::players::List;
        // Test only this ephemeral server and a documentation-only IP.
        for (list, name, field) in [
            (List::Addresses, "192.0.2.19", "ip"),
            (List::Whitelist, username, "name"),
            (List::Operators, username, "name"),
        ] {
            for add in [true, false] {
                hub.change_player(&host.id, list, name, add, "QA")?;
                let rows = list.read(&server)?;
                ensure!(
                    rows.iter().any(|row| row[field] == name) == add,
                    "{list:?} change was acknowledged before it appeared in {}",
                    list.file()
                );
            }
            println!("Added and removed {list:?} during play");
        }
    }
    let saved = hub.backup(&host.id, Scope::World, "manual", &job)?;
    assert!(saved.size > 0);
    println!("Live world backup {} bytes", saved.size);
    let second = hub.backup(&host.id, Scope::World, "manual", &job)?;
    assert_ne!(saved.name, second.name);
    assert!(second.size > 0);
    assert!(process.snapshot().saves >= 2);
    println!("Second live world backup {} bytes", second.size);
    process.command("list")?;
    if loader == "vanilla" && !managed {
        use minecraft_core::players::List;
        wait_for(&process, 10, |p| {
            p.snapshot()
                .lines
                .iter()
                .any(|line| line.contains(username) && line.contains("players online"))
        })?;
        // This server and its only client live in the test's temp directory.
        // Ask Minecraft to resolve the username. No generated IP may appear.
        hub.change_player(&host.id, List::Addresses, username, true, "QA")?;
        let banned = List::Addresses.read(&server)?;
        ensure!(
            banned.len() == 1
                && banned[0]["ip"] == "127.0.0.1"
                && banned[0]["playerName"] == username,
            "Unexpected confirmed IP ban {banned:?}"
        );
        wait_for(&process, 10, |p| p.snapshot().players.is_empty())?;
        hub.change_player(&host.id, List::Addresses, "127.0.0.1", false, "")?;
        ensure!(
            List::Addresses.read(&server)?.is_empty(),
            "Pardon did not clear the test IP"
        );
        println!("Confirmed player IP ban and pardon on the private host");
    }
    hub.stop_and_wait(&host.id, &job)?;
    assert_eq!(process.snapshot().exit, Some(0));
    assert!(
        process
            .snapshot()
            .lines
            .iter()
            .any(|s| s.contains(username) && s.contains("players online"))
    );
    if game_process.active() {
        game_process.stop()?;
    }
    wait_for(&game_process, 24, |p| !p.active())?;
    assert_eq!(
        game_process.snapshot().exit,
        Some(0),
        "Minecraft did not exit cleanly"
    );
    check_saved_server(&game, port).context("Game shutdown")?;
    session.disconnect()?;
    hub.stop_host(&host.id)?;
    assert!(server.child("world/level.dat")?.is_file());
    if let Some(pair) = pair {
        pair.restore(&hub, &server, &game, &job)?;
    }
    Ok(())
}
