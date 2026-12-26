use anyhow::Result;
use minecraft_core::{
    players::List,
    process::{Launch, Process, Snapshot, State},
    profile::{Kind, Restart},
    storage::Root,
    transaction::Batch,
};
use std::{
    env, fs,
    io::{self, BufRead},
    thread,
    time::{Duration, Instant},
};
use tempfile::tempdir;

// A child test binary emulates just the process I/O contract. There is no
// network listener or dependency on online Minecraft accounts.
#[test]
fn child_console() {
    if !std::path::Path::new("test-only-fixture").is_file() {
        return;
    }
    let text = fs::read_to_string("test-only-fixture").unwrap();
    if text == "stay" {
        fs::write("own-child-started", b"started").unwrap();
        thread::sleep(Duration::from_secs(8));
        return;
    }
    if text == "crash" {
        eprintln!("crashing");
        std::process::exit(7);
    }
    if text == "failed-init" {
        println!("[22:02:28] [main/ERROR]: Failed to start the minecraft server");
        println!(
            "Caused by: java.lang.RuntimeException: Mixin transformation of example.game.TestSpawner failed"
        );
        println!("Caused by: java.lang.ClassCastException: unrelated exception internals");
        for _ in 0..1550 {
            println!("Additional diagnostics");
        }
        return;
    }
    if text == "early" {
        println!("[main/INFO]: Loading Minecraft");
        return;
    }
    if text == "cancel" {
        println!("[main/INFO]: Loading Minecraft");
        let mut input = String::new();
        io::stdin().read_line(&mut input).unwrap();
        return;
    }
    println!("[Server thread/INFO]: Done (1.00s)! For help, type \"help\"");
    if text == "game-crash" {
        eprintln!(
            "[Server thread/ERROR] [minecraft/MinecraftServer]: Encountered an unexpected exception"
        );
        return;
    }
    if text == "normal-quit" {
        println!(
            "[Server thread/INFO]: <Guest> [main/ERROR]: Failed to start the minecraft server"
        );
        println!("[Server thread/INFO]: Stopping server");
        return;
    }
    println!("[Server thread/INFO]: Guest joined the game");
    eprintln!("diagnostics from error stream");
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        println!("Received: {line}");
        if line == "quit-from-game" {
            eprintln!("[12:20:28] [Server thread/ERROR]: Exception stopping the server");
            std::process::exit(9);
        }
        if line == "stop" {
            match text.as_str() {
                "blocked-shutdown" => {
                    eprintln!(
                        "[12:20:28] [Server thread/ERROR] [minecraft/MinecraftServer]: Exception stopping the server"
                    );
                    let started = Instant::now();
                    while !std::path::Path::new("finish-stop").is_file()
                        && started.elapsed().as_secs() < 8
                    {
                        thread::sleep(Duration::from_millis(20));
                    }
                }
                "shutdown-error" => {
                    println!(
                        "[21Dec2026 12:20:28.651] [Server thread/ERROR] [net.minecraft.server.MinecraftServer/]: Exception stopping the server"
                    );
                    for _ in 0..1550 {
                        println!("Shutdown diagnostics");
                    }
                }
                "bad-exit" => std::process::exit(8),
                "chat" => {
                    println!(
                        "[Server thread/INFO]: <Guest> [Server thread/ERROR]: Exception stopping the server"
                    );
                    println!("[Server thread/ERROR]: Unrelated error");
                    println!(
                        "[Stuck Thread Watcher/WARN] [AllTheLeaks/]: Seems like server is stuck while trying to close."
                    );
                }
                _ => {}
            }
            break;
        }
        if line == "chat" {
            println!("[Server thread/INFO]: <Guest> Saved the game");
        }
        if line == "save-all flush" {
            if text == "slow" {
                thread::sleep(Duration::from_millis(650));
            }
            println!("[Server thread/INFO]: Saved the game");
        }
        if line == "leave" {
            println!("[Server thread/INFO]: Guest left the game");
        }
    }
}

fn spec(root: &Root, text: &str) -> Result<Launch> {
    fs::write(root.child("test-only-fixture")?, text)?;
    Ok(Launch {
        root: root.clone(),
        kind: Kind::Server,
        java: env::current_exe()?,
        args: vec![
            "--exact".into(),
            "child_console".into(),
            "--nocapture".into(),
        ],
        restart: Restart::default(),
    })
}
fn wait(process: &Process, ok: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let started = Instant::now();
    loop {
        let snapshot = process.snapshot();
        if ok(&snapshot) {
            return snapshot;
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = process.kill();
            panic!("Timeout: {snapshot:?}");
        }
        thread::sleep(Duration::from_millis(30));
    }
}
#[test]
fn child_is_owned_logs_are_drained_and_stop_uses_console_without_dropping_final_output()
-> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let launch = spec(&root, "ok")?;
    let p = Process::start(launch.clone())?;
    let status = wait(&p, |s| {
        s.state == State::Running && s.players.contains("Guest")
    });
    assert!(status.pid.is_some());
    assert!(status.uptime() > Duration::ZERO);
    assert_eq!(status.elapsed_label().split(':').count(), 3);
    assert!(Process::start(launch).is_err());
    assert!(p.command("list\nstop").is_err());
    p.command("leave")?;
    wait(&p, |s| s.players.is_empty());
    p.stop()?;
    let end = wait(&p, |s| s.state == State::Stopped);
    assert_eq!(end.exit, Some(0));
    assert!(
        end.lines
            .iter()
            .any(|s| s.contains("diagnostics from error stream"))
    );
    assert!(end.lines.iter().any(|s| s.contains("Received: stop")));
    assert_eq!(end.pid, None);
    assert_eq!(end.memory, 0);
    assert_eq!(end.uptime(), Duration::ZERO);
    assert_eq!(end.elapsed_label(), "00:00:00");
    assert!(p.command("list").is_err());
    Ok(())
}

#[test]
fn failed_save_returns_before_a_stuck_server_exits_but_keeps_its_world_locked() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let p = Process::start(spec(&root, "blocked-shutdown")?)?;
    wait(&p, |s| s.state == State::Running);
    let error = p.stop_and_wait(&Default::default()).unwrap_err();
    assert!(error.to_string().contains("may not have saved"));
    p.clear();
    let pending = p.snapshot();
    assert_eq!(pending.state, State::Stopping);
    assert!(pending.pid.is_some() && pending.shutdown_failed);
    assert!(p.restart().is_err());
    assert!(Batch::start(&root).is_err());
    fs::write(root.child("finish-stop")?, b"ok")?;
    let end = wait(&p, |s| !s.state.active());
    assert!(end.shutdown_failed);
    assert_eq!(end.state, State::Failed);
    assert_eq!(end.exit, Some(0));
    assert!(Batch::start(&root).is_ok());
    Ok(())
}

#[test]
fn a_failed_server_stop_aborts_restart_even_if_java_exits_zero_or_logs_roll_over() -> Result<()> {
    for (mode, exit) in [("shutdown-error", 0), ("bad-exit", 8)] {
        let tmp = tempdir()?;
        let root = Root::open(tmp.path())?;
        let p = Process::start(spec(&root, mode)?)?;
        let initial = wait(&p, |s| s.state == State::Running);
        p.restart()?;
        let end = wait(&p, |s| {
            !s.state.active() || (s.state == State::Running && s.pid != initial.pid)
        });
        if end.state.active() {
            p.stop()?;
            wait(&p, |s| !s.state.active());
        }
        assert_eq!(end.state, State::Failed, "{mode} must not restart");
        assert_eq!(end.exit, Some(exit));
        assert!(end.lines.iter().any(|s| s.contains("may not have saved")));
    }
    Ok(())
}

#[test]
fn a_server_shutdown_exception_prevents_automatic_crash_retries() -> Result<()> {
    let tmp = tempdir()?;
    let mut launch = spec(&Root::open(tmp.path())?, "ok")?;
    launch.restart = Restart {
        enabled: true,
        max_crashes: 2,
        delay: 1,
        ..Default::default()
    };
    let p = Process::start(launch)?;
    wait(&p, |s| s.state == State::Running);
    p.command("quit-from-game")?;
    let end = wait(&p, |s| matches!(s.state, State::Failed | State::Restarting));
    if end.state == State::Restarting {
        p.stop()?;
        wait(&p, |s| !s.state.active());
    }
    assert_eq!(end.state, State::Failed);
    assert_eq!(end.exit, Some(9));
    Ok(())
}

#[test]
fn chat_and_slow_shutdown_warnings_do_not_turn_a_clean_stop_into_a_failure() -> Result<()> {
    let tmp = tempdir()?;
    let p = Process::start(spec(&Root::open(tmp.path())?, "chat")?)?;
    wait(&p, |s| s.state == State::Running);
    p.stop()?;
    assert_eq!(wait(&p, |s| !s.state.active()).state, State::Stopped);
    Ok(())
}

#[test]
fn server_exits_are_classified_by_readiness_and_fatal_evidence_even_when_java_succeeds()
-> Result<()> {
    for (text, expected) in [
        ("failed-init", State::Failed),
        ("early", State::Failed),
        ("game-crash", State::Failed),
        ("normal-quit", State::Stopped),
    ] {
        let tmp = tempdir()?;
        let mut launch = spec(&Root::open(tmp.path())?, text)?;
        if text == "failed-init" {
            launch.restart = Restart {
                enabled: true,
                max_crashes: 3,
                delay: 1,
                ..Default::default()
            };
        }
        let p = Process::start(launch)?;
        let end = wait(&p, |s| !s.state.active());
        assert_eq!(end.exit, Some(0));
        assert_eq!(end.state, expected, "{text}");
        match text {
            "failed-init" => {
                let failure = end.server_failure.as_ref().unwrap();
                assert!(failure.startup && failure.reason.contains("TestSpawner"));
                assert!(!failure.reason.contains("unrelated exception"));
                p.clear();
                assert!(p.snapshot().server_failure.is_some());
            }
            "game-crash" => assert!(!end.server_failure.as_ref().unwrap().startup),
            "normal-quit" => assert!(end.server_failure.is_none()),
            _ => assert!(end.server_failure.as_ref().unwrap().startup),
        }
        assert_eq!(end.crashes, u32::from(expected == State::Failed));
        assert!(!end.shutdown_failed);
    }
    Ok(())
}

#[test]
fn cancelling_a_start_and_quitting_a_client_do_not_require_the_server_ready_line() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let p = Process::start(spec(&root, "cancel")?)?;
    wait(&p, |s| {
        s.lines
            .iter()
            .any(|line| line.contains("Loading Minecraft"))
    });
    p.stop()?;
    assert_eq!(wait(&p, |s| !s.state.active()).state, State::Stopped);
    let mut client = spec(&root, "early")?;
    client.kind = Kind::Client;
    let p = Process::start(client)?;
    assert_eq!(wait(&p, |s| !s.state.active()).state, State::Stopped);
    Ok(())
}

#[test]
fn repeated_failure_stops_at_the_configured_crash_budget() -> Result<()> {
    let tmp = tempdir()?;
    let mut launch = spec(&Root::open(tmp.path())?, "crash")?;
    launch.restart = Restart {
        enabled: true,
        max_crashes: 2,
        delay: 1,
        ..Default::default()
    };
    let p = Process::start(launch)?;
    let end = wait(&p, |s| s.state == State::Failed);
    assert_eq!(end.crashes, 2);
    assert_eq!(end.exit, Some(7));
    assert_eq!(
        end.lines.iter().filter(|s| s.contains("crashing")).count(),
        2
    );
    Ok(())
}

#[test]
fn runtime_and_content_writes_exclude_each_other() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut launch = spec(&root, "ok")?;
    launch.kind = Kind::Client;
    let batch = Batch::start(&root)?;
    assert!(Process::start(launch.clone()).is_err());
    drop(batch);
    let p = Process::start(launch)?;
    assert!(Batch::start(&root).is_err());
    p.kill()?;
    wait(&p, |s| s.state == State::Stopped);
    assert!(Batch::start(&root).is_ok());
    Ok(())
}

#[test]
fn offline_lists_preserve_uuid_and_live_commands_reject_injection() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    fs::write(
        root.child("usercache.json")?,
        br#"[{"name":"Guest","uuid":"859cc539-8dce-40b6-9c61-5531417a1234"}]"#,
    )?;
    List::Operators.edit(&root, "Guest", true, "")?;
    List::Operators.edit(&root, "guest", true, "")?;
    let ops = List::Operators.read(&root)?;
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0]["uuid"], "859cc539-8dce-40b6-9c61-5531417a1234");
    assert_eq!(ops[0]["level"], 4);
    List::Operators.edit(&root, "Guest", false, "")?;
    assert!(List::Operators.read(&root)?.is_empty());
    assert_eq!(
        List::Whitelist.command("Guest", true, "")?,
        "whitelist add Guest"
    );
    assert_eq!(List::Banned.command("Guest", false, "")?, "pardon Guest");
    assert_eq!(
        List::Addresses.command("127.0.0.1", true, "spam")?,
        "ban-ip 127.0.0.1 spam"
    );
    let address = serde_json::json!({"ip":"192.0.2.33","name":"OldName"});
    assert_eq!(List::Addresses.entry(&address), Some("192.0.2.33"));
    assert_eq!(List::Operators.entry(&address), Some("OldName"));
    assert!(List::Addresses.command("wrong", true, "").is_err());
    assert!(List::Banned.command("Guest", true, "one\nstop").is_err());
    assert!(List::Operators.command("Guest stop", true, "").is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "Uses the QA copy of Java to exercise Windows' command-line limit"]
fn very_long_java_classpaths_launch_and_leave_no_argument_files() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?.dir("Test client with spaces")?;
    let java =
        std::path::PathBuf::from(env::var("MC_QA_CLIENT")?).join("java/java-21/bin/java.exe");
    let cp = std::env::join_paths((0..600).map(|i| {
        root.path()
            .join(format!("libraries/org/example/demo/demo-{i}.jar"))
    }))?
    .into_string()
    .unwrap();
    assert!(cp.encode_utf16().count() > 32767);
    let launch = Launch {
        root: root.clone(),
        kind: Kind::Client,
        java,
        args: vec!["-cp".into(), cp, "-version".into()],
        restart: Default::default(),
    };
    let process = Process::start(launch)?;
    let end = wait(&process, |s| !s.state.active());
    assert_eq!(end.exit, Some(0), "{:?}", end.lines);
    assert!(end.lines.iter().any(|line| line.contains("version \"21")));
    assert!(
        fs::read_dir(root.path())?
            .all(|p| p.unwrap().file_name() == ".minecraft-core-runtime.lock")
    );
    Ok(())
}

#[test]
fn saves_are_confirmed_by_a_fresh_server_event_and_resumed_even_on_cancellation() -> Result<()> {
    use minecraft_core::job::Job;
    let tmp = tempdir()?;
    let p = Process::start(spec(&Root::open(tmp.path())?, "slow")?)?;
    wait(&p, |s| s.state == State::Running);
    p.command("chat")?;
    wait(&p, |s| s.lines.iter().any(|l| l.contains("<Guest>")));
    assert_eq!(p.snapshot().saves, 0);
    let first = p.pause_saving(&Job::default())?;
    assert_eq!(p.snapshot().saves, 1);
    assert!(p.pause_saving(&Job::default()).is_err());
    drop(first);
    wait(&p, |s| s.lines.iter().any(|l| l == "Received: save-on"));
    p.clear();
    let job = Job::default();
    let cancel = job.clone();
    let trigger = p.clone();
    let thread = thread::spawn(move || {
        wait(&trigger, |s| {
            s.lines.iter().any(|l| l == "Received: save-all flush")
        });
        cancel.cancel();
    });
    assert!(p.pause_saving(&job).is_err());
    thread.join().unwrap();
    wait(&p, |s| s.lines.iter().any(|l| l == "Received: save-on"));
    assert_eq!(p.snapshot().saves, 2);
    let before = p.snapshot();
    assert!(std::sync::Arc::ptr_eq(&before.lines, &p.snapshot().lines));
    p.clear();
    assert!(!before.lines.is_empty());
    assert!(p.snapshot().lines.is_empty());
    let last = p.pause_saving(&Job::default())?;
    assert_eq!(p.snapshot().saves, 3);
    drop(last);
    p.stop()?;
    wait(&p, |s| s.state == State::Stopped);
    Ok(())
}

#[test]
#[cfg(windows)]
fn parent_fixture() -> Result<()> {
    if !std::path::Path::new("test-only-parent").exists() {
        return Ok(());
    }
    let root = Root::open(&env::current_dir()?)?;
    let process = Process::start(spec(&root, "stay")?)?;
    let started = Instant::now();
    while !root.child("own-child-started")?.exists() {
        assert!(started.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(10));
    }
    let pid = process.snapshot().pid.unwrap();
    fs::write(root.child("started-child-id")?, pid.to_string())?;
    while !root.child("depart")?.exists() {
        assert!(started.elapsed() < Duration::from_secs(4));
        thread::sleep(Duration::from_millis(10));
    }
    // Exit the fixture process abruptly, bypassing Rust's destructors.
    std::process::exit(0)
}

#[test]
#[cfg(windows)]
fn windows_exits_the_owned_game_if_its_supervisor_disappears() -> Result<()> {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::Command,
    };
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    fs::write(root.child("test-only-parent")?, b"parent")?;
    let mut parent = minecraft_core::process::hidden(Command::new(env::current_exe()?).args([
        "--exact",
        "parent_fixture",
        "--nocapture",
    ]))
    .current_dir(tmp.path())
    .spawn()?;
    let start = Instant::now();
    let pid = loop {
        if let Ok(text) = fs::read_to_string(root.child("started-child-id")?)
            && let Ok(pid) = text.parse::<u32>()
        {
            break pid;
        }
        assert!(start.elapsed() < Duration::from_secs(4));
        thread::sleep(Duration::from_millis(10));
    };
    // SAFETY: this fixture's child is still alive and we only request wait access.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!handle.is_null());
    // SAFETY: OpenProcess returned a new owned, non-null handle.
    let child = unsafe { OwnedHandle::from_raw_handle(handle) };
    fs::write(root.child("depart")?, b"exit")?;
    assert!(parent.wait()?.success());
    // SAFETY: child owns the handle until this wait has finished.
    assert_eq!(
        unsafe { WaitForSingleObject(child.as_raw_handle(), 1500) },
        WAIT_OBJECT_0
    );
    Ok(())
}

#[test]
fn every_server_boot_uses_the_saved_network_policy_without_rewriting_unrelated_settings()
-> Result<()> {
    use minecraft_core::{profile::Server, properties::Properties};
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let file = root.child("server.properties")?;
    let mut config = Server {
        network_access: "loopback".into(),
        port: 25680,
        ..Default::default()
    };
    config.save(&root)?;
    let start_stop = || -> Result<()> {
        let p = Process::start(spec(&root, "run")?)?;
        wait(&p, |s| s.state == State::Running);
        p.stop()?;
        wait(&p, |s| s.state == State::Stopped);
        Ok(())
    };
    start_stop()?;
    let props = Properties::load(&root)?;
    assert_eq!(props.get("server-ip"), Some("127.0.0.1"));
    assert_eq!(props.get("server-port"), Some("25680"));

    let unmanaged=b"# Server settings\r\nmotd=Private server\r\nserver-ip=0.0.0.0\r\nserver-port=1234\r\nonline-mode=true\r\n";
    fs::write(&file, unmanaged)?;
    start_stop()?;
    assert_eq!(fs::read(&file)?,b"# Server settings\r\nmotd=Private server\r\nserver-ip=127.0.0.1\r\nserver-port=25680\r\nonline-mode=true\r\n");
    config.network_access = "pack-default".into();
    config.port = 1234;
    config.save(&root)?;
    fs::write(&file, unmanaged)?;
    start_stop()?;
    assert_eq!(fs::read(&file)?, unmanaged);
    Ok(())
}

#[test]
fn ip_ban_names_follow_the_exact_server_address_and_are_removed_on_pardon() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let bans=br#"["192.0.2.1 (Player: Kit)",{"ip":"192.0.2.4","playerName":"Unknown"},{"ip":"192.0.2.6","playerName":"Fox"},{"ip":"192.0.2.8"}]"#;
    fs::write(root.child("banned-ips.json")?, bans)?;
    fs::write(
        root.child("player-ip-map.json")?,
        br#"{"192.0.2.4":"Tree","192.0.2.6":"Wrong","192.0.2.7":"Other"}"#,
    )?;
    let list = List::Addresses.read(&root)?;
    assert_eq!(list[0]["ip"], "192.0.2.1");
    assert_eq!(list[0]["playerName"], "Kit");
    assert_eq!(list[1]["playerName"], "Tree");
    assert_eq!(list[2]["playerName"], "Fox");
    assert_eq!(list[3]["playerName"], serde_json::Value::Null);
    assert_eq!(fs::read(root.child("banned-ips.json")?)?, bans);
    assert!(List::Addresses.contains(&root, "192.0.2.1")?);
    List::Addresses.edit(&root, "192.0.2.1", false, "")?;
    List::Addresses.edit(&root, "192.0.2.4", false, "")?;
    List::Addresses.edit(&root, "192.0.2.4", true, "")?;
    let list = List::Addresses.read(&root)?;
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["playerName"], "Fox");
    assert_eq!(list[2]["playerName"], serde_json::Value::Null);
    Ok(())
}

#[test]
fn a_restart_rechecks_the_current_server_authentication_setting() -> Result<()> {
    for auto in [false, true] {
        let temp = tempdir()?;
        let root = Root::open(temp.path())?;
        let path = root.child("server.properties")?;
        fs::write(&path, "online-mode=true\n")?;
        let mut launch = spec(&root, if auto { "crash" } else { "ok" })?;
        launch.restart = Restart {
            enabled: auto,
            max_crashes: 2,
            delay: 2,
            ..Default::default()
        };
        let process = Process::start(launch)?;
        let ready = if auto {
            State::Restarting
        } else {
            State::Running
        };
        wait(&process, |s| s.state == ready);
        let disabled = "online-mode=false\n";
        fs::write(&path, disabled)?;
        if !auto {
            process.restart()?;
        }
        let end = wait(&process, |s| !s.state.active());
        assert_eq!(end.state, State::Failed);
        assert!(
            end.lines.iter().any(|line| line.contains("Online Mode")),
            "{end:?}"
        );
        assert_eq!(fs::read_to_string(&path)?, disabled);
    }
    Ok(())
}

#[test]
fn unauthenticated_world_never_starts_or_gets_rewritten_behind_the_owners_back() -> Result<()> {
    use minecraft_core::{profile::Server, properties::Properties};
    let temp = tempdir()?;
    let root = Root::open(temp.path())?;
    Server::default().save(&root)?;
    let path = root.child("server.properties")?;
    for value in ["false", "False", "off", "", "true ", "0"] {
        let file = format!("level-name=Friends\nonline-mode=true\nonline-mode={value}\n");
        fs::write(&path, &file)?;
        let result = Process::start(spec(&root, "run")?);
        if let Ok(proc) = result.as_ref() {
            proc.stop()?;
        }
        let error = result.err().expect("Booted with authentication disabled");
        assert!(error.to_string().contains("Online Mode"));
        assert_eq!(fs::read_to_string(&path)?, file);
    }
    let mut props = Properties::default();
    assert!(props.set("online-mode", "false").is_err());
    props.set("online-mode", "true")?;
    Ok(())
}
