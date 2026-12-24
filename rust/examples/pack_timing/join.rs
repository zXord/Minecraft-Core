//! Opt-in loopback smoke test on the actual installed pack and its companion.
use super::*;
use minecraft_core::{
    control::{Client, Hub},
    management::{Invite, Session},
    process::{Process, State},
    profile::Instance,
};
use std::{net::TcpListener, thread, time::Duration};

#[path = "../../tests/fixtures/pack_runtime.rs"]
mod pack_runtime;

#[allow(dead_code)]
#[path = "../../tests/fixtures/game.rs"]
mod game;

// Only this example's new, disposable world is ever used. Ask the game
// itself to read the chunk on a second boot, without rewriting the block.
fn check_marker(process: &Process, second_boot: bool) -> Result<()> {
    let start = Instant::now();
    if !second_boot {
        process.command("forceload add 0 0")?;
    }
    loop {
        if !second_boot {
            process.command("setblock 0 120 0 minecraft:lodestone")?;
        }
        process.command("execute if block 0 120 0 minecraft:lodestone run say CoreMarkerFound")?;
        thread::sleep(Duration::from_secs(1));
        let s = process.snapshot();
        ensure!(
            s.state == State::Running,
            "Server stopped during the save check"
        );
        if s.lines
            .iter()
            .any(|line| line.ends_with("[Server] CoreMarkerFound"))
        {
            println!("WORLD marker=lodestone reopened={second_boot}");
            return Ok(());
        }
        ensure!(start.elapsed().as_secs() < 60, "World marker not confirmed");
    }
}

pub(super) fn play(base: &Root, paired: &Descriptor, player_mods: usize) -> Result<()> {
    let server = base.dir("Server")?;
    let player = base.dir("Client")?;
    let mut config = Server::load(&server)?;
    let reserved = TcpListener::bind("127.0.0.1:0")?;
    config.port = reserved.local_addr()?.port();
    config.management_port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    config.auto_restart.enabled = false;
    config.network_access = "loopback".into();
    // Match the host default and the native install suggestions on the QA PC.
    config.max_ram = Server::default().max_ram;
    println!("MEMORY server_gb={}", config.max_ram);
    config.save(&server)?;
    pack_runtime::private_world(&server, config.port)?;
    pack_runtime::quiet_client(&player)?;
    let host = Instance::new(Kind::Server, "Local pack", server.path())?;
    let guest = Instance::new(Kind::Client, "Local player", player.path())?;
    let hub = Hub::new(&base.dir("Play profile")?, &[host.clone(), guest.clone()])?;
    let _stop = game::Shutdown(hub.clone());
    let job = Job::default();
    let account = game::verified_player()?;
    account.save(&hub.profile, &guest.id)?;
    let username = account.login.name.as_str();
    drop(reserved);
    let process = measure("server-start", |j| {
        let process = hub.start_server(&host.id, j)?;
        game::wait_for(&process, 360, |p| p.state() == State::Running)?;
        Ok(process)
    })?;
    measure("pair-live", |j| hub.pair_client_pack(&host.id, paired, j))?;
    hub.start_host(&host.id)?;
    ensure!(hub.active(&host.id) && hub.hosting(&host.id));
    ensure!(
        hub.rotate(&host.id).is_err(),
        "Invite key changed during a managed game"
    );
    let invite = Invite::parse(&hub.invite(&host.id, "127.0.0.1")?)?;
    ensure!(invite.host == "127.0.0.1");
    let session = Session::register(&invite, &guest.id, &guest.name)?;
    session.save(&player)?;
    let data = session.info()?;
    ensure!(
        data["clientModpack"] == serde_json::to_value(paired)?,
        "The host advertised a different companion"
    );
    let mut prefs = Client::load(&player)?;
    prefs.max_memory = match player_mods {
        0..=50 => 4.,
        51..=149 => 6.,
        _ => 8.,
    };
    println!("MEMORY client_gb={}", prefs.max_memory);
    prefs.auto_connect = true;
    let rounds = if env::args().any(|a| a == "--rejoin") {
        2
    } else {
        1
    };
    let check_save = env::args().any(|a| a == "--check-save");
    for round in 1..=rounds {
        ensure!(
            session.status()?["playerCount"] == 0,
            "Previous guest still present"
        );
        println!("PLAY round={round}");
        let game = measure("play", |j| hub.start_client(&guest.id, &session, &prefs, j))?;
        game::check_saved_server(&player, config.port)?;
        measure("join", |_| {
            game::wait_for(&game, 480, |_| {
                process.snapshot().players.contains(username)
            })?;
            ensure!(session.status()?["playerCount"] == 1);
            Ok(())
        })?;
        if check_save && round == rounds {
            check_marker(&process, false)?;
            let start = Instant::now();
            while start.elapsed().as_secs() < 60 {
                ensure!(
                    game.active() && process.snapshot().players.contains(username),
                    "Guest left before the save check"
                );
                thread::sleep(Duration::from_millis(250));
            }
            println!("WORLD guest_online_seconds={}", start.elapsed().as_secs());
        }
        hub.stop_and_wait(&guest.id, &job)?;
        ensure!(game.snapshot().exit == Some(0), "Unclean client exit");
        game::wait_for(&process, 60, |_| {
            !process.snapshot().players.contains(username)
        })?;
    }
    hub.stop_host(&host.id)?;
    ensure!(hub.active(&host.id) && !hub.hosting(&host.id));
    hub.stop_and_wait(&host.id, &job)?;
    ensure!(process.snapshot().exit == Some(0), "Unclean server exit");
    if check_save {
        let next = hub.start_server(&host.id, &job)?;
        game::wait_for(&next, 360, |p| p.state() == State::Running)?;
        check_marker(&next, true)?;
        hub.stop_and_wait(&host.id, &job)?;
        ensure!(
            next.snapshot().exit == Some(0),
            "Unclean second server exit"
        );
        println!("WORLD verified marker after restart and two clean exits");
    }
    for (root, kind) in [(&player, Kind::Client), (&server, Kind::Server)] {
        let report = state::verify(root, kind, &job)?;
        println!(
            "AFTER PLAY {kind:?} checked={} local_settings={}",
            report.checked,
            report.settings.len()
        );
        for path in report
            .absent
            .iter()
            .chain(&report.modified)
            .filter(|p| !report.settings.contains(*p))
        {
            eprintln!("UNEXPECTED {kind:?} {path}");
        }
        ensure!(
            !report.requires_repair() && report.runtime_error.is_none(),
            "Unexpected pack difference after playing"
        );
    }
    println!("JOIN verified private guest and clean shutdown");
    Ok(())
}
