//! Exercise the real distribution identity, transfer digest, process supervisor
//! and installer handoff in a private profile. Only our test executable runs.
use super::*;
use crate::{desktop::ConfirmAction, process::State, profile::Server};
use std::{env, fs, path::Path, thread, time::Duration};

const CHILD: &str = "CORE_LAUNCHER_QA_INSTALLED_CHILD";
const CASE: &str = "desktop::updates::rehearsal::installed_update";

#[test]
fn console_process() -> Result<()> {
    let mode = Path::new("qa-console");
    if !mode.is_file() {
        return Ok(());
    }
    println!("[Server thread/INFO]: Done (2.0s)! For help, type \"help\"");
    for line in std::io::stdin().lines() {
        if line? == "stop" {
            fs::write("qa-stop-received", "ok")?;
            if fs::read_to_string(mode)? == "save-failure" {
                eprintln!("[Server thread/ERROR]: Exception stopping the server");
            } else {
                println!("[Server thread/INFO]: Saving worlds");
            }
            return Ok(());
        }
    }
    anyhow::bail!("No stop command")
}

#[test]
#[ignore = "requires a Windows release distribution build"]
fn installed_update() -> Result<()> {
    ensure!(
        update::enabled(),
        "Run this test with --release --all-features"
    );
    let Some(case) = env::var_os(CHILD) else {
        for case in [
            "sharing",
            "checked",
            "download-only",
            "save",
            "save-failure",
            "tampered",
        ] {
            let home = tempfile::tempdir()?;
            let base = Root::open(home.path())?;
            let dir = base.dir("local/Programs/Core Launcher")?;
            let exe = dir.child("minecraft-core.exe")?;
            fs::copy(env::current_exe()?, &exe)?;
            fs::write(dir.child("Uninstall.exe")?, "test only")?;
            let mut child = std::process::Command::new(exe);
            child
                .env("LOCALAPPDATA", base.dir("local")?.path())
                .env("APPDATA", base.dir("roaming")?.path())
                .env(CHILD, case)
                .current_dir(base.path())
                .args(["--exact", CASE, "--ignored", "--nocapture"]);
            ensure!(child.status()?.success(), "Failed update with {case}");
            eprintln!("Passed {case}");
        }
        return Ok(());
    };
    let case = case.to_str().unwrap();
    let base = Root::open(&env::current_dir()?)?;
    let exe = env::current_exe()?;
    ensure!(
        base.path().canonicalize()?.parent() == Some(env::temp_dir().canonicalize()?.as_path())
    );
    ensure!(base.child("local/Programs/Core Launcher/minecraft-core.exe")? == exe);
    let profile = base.dir("roaming/Minecraft Core Rust")?;
    ensure!(update::installed(profile.path()));
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    app.detect_installed_updates();
    ensure!(app.updates.enabled);
    let mut ids = Vec::new();
    for n in 0..2 {
        let dir = base.dir(&format!("server-{n}"))?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        Server {
            version: Some("1.21.1".into()),
            network_access: "loopback".into(),
            management_port: port,
            ..Default::default()
        }
        .save(&dir)?;
        let server = Instance::new(Kind::Server, &format!("Host {n}"), dir.path())?;
        ids.push(server.id.clone());
        app.register(server)?;
        app.hub.start_host(&ids[n])?;
    }
    let host = app.hub.server(&ids[0])?;
    let stopped = host.child("qa-stop-received")?;
    let game_running = matches!(case, "save" | "save-failure" | "tampered");
    if game_running {
        fs::write(host.child("qa-console")?, case)?;
        let console = app.hub.fixture_server(
            &ids[0],
            vec![
                "--exact".into(),
                "desktop::updates::rehearsal::console_process".into(),
                "--nocapture".into(),
            ],
        )?;
        let limit = Instant::now() + Duration::from_secs(15);
        while console.state() != State::Running {
            ensure!(
                console.active() && Instant::now() < limit,
                "Console did not start"
            );
            thread::sleep(Duration::from_millis(15));
        }
    }
    let version = future_version(1);
    let name = format!("Core-Launcher-Setup-{version}.exe");
    let path = profile.dir("updates")?.child(&name)?;
    // A libtest executable invoked with /WAITPID=... simply runs zero tests.
    let len = fs::copy(&exe, &path)?;
    let hash = crate::storage::sha256(&path)?;
    let release=update::select(&serde_json::json!([{
        "tag_name":format!("v{version}"),"draft":false,"prerelease":false,"assets":[{
            "name":name,"state":"uploaded","size":len,"digest":format!("sha256:{hash}"),
            "browser_download_url":format!("https://github.com/zXord/Minecraft-Core/releases/download/v{version}/{name}")
        }]
    }]),CURRENT,None)?.unwrap();
    if case == "tampered" {
        fs::write(&path, b"tampered")?;
    }
    app.updates.auto_install = case == "checked";
    let explicit = !matches!(case, "checked" | "download-only");
    app.finish_update(release, &Job::default(), explicit)?;
    ensure!(!app.updates.auto_install);
    if game_running {
        let dialog = app
            .confirm
            .take()
            .context("Expected a running server prompt")?;
        ensure!(dialog.button == "Stop & install");
        let ConfirmAction::Plain(action) = dialog.action else {
            anyhow::bail!("Unexpected prompt");
        };
        action(&mut app)?;
    } else {
        ensure!(app.confirm.is_none() && app.busy() == (case != "download-only"));
    }
    let limit = Instant::now() + Duration::from_secs(20);
    while app.busy() {
        ensure!(Instant::now() < limit, "Update did not finish");
        app.dispatch();
        thread::sleep(Duration::from_millis(15));
    }
    ensure!(
        app.quit == matches!(case, "sharing" | "checked" | "save"),
        "Unexpected handoff for {case} ({:?})",
        app.logs.entries().back().map(|row| &row.text)
    );
    ensure!(stopped.exists() == matches!(case, "save" | "save-failure"));
    ensure!(app.updates.ready == (case != "tampered"));
    ensure!(ids.iter().all(|id| app.hub.hosting(id)));
    ensure!(app.hub.active(&ids[0]) == (case == "tampered"));
    app.shutdown();
    while !app.hub.running().is_empty() {
        ensure!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}
