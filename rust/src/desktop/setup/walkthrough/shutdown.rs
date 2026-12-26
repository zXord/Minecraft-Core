//! Shutdown warnings must outlive the bounded console, including on quit.
use super::*;
use crate::desktop::{Page, ProfileTab};
use crate::profile::{Instance, Profile};

fn failing_host() -> Result<(tempfile::TempDir, Window, String)> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("game")?;
    let server = Instance::new(Kind::Server, "Valley", game.path())?;
    let id = server.id.clone();
    Profile::open(profile.path())?.edit(|data| data.register(server))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(800., 600.);
    w.app.hub.fixture_online(
        id.clone(),
        &["[12:20:28] [Server thread/ERROR] [minecraft/MinecraftServer]: Exception stopping the server"],
    );
    Ok((tmp, w, id))
}

#[test]
fn shutdown_error_stays_visible_on_the_host_and_in_the_log_after_clearing_output() -> Result<()> {
    let (_temp, mut w, id) = failing_host()?;
    let before = w.app.logs.latest_id();
    let process = w.app.hub.process(&id).unwrap();
    process.clear();
    w.settle();
    w.expect("Recent changes may not have saved");
    w.expect("Stopping…");
    process.fixture_failure();
    w.settle();
    w.expect("Recent changes may not have saved");
    w.click("View log");
    w.expect("Server stop failed. Recent changes may not have saved. Check the server log.");
    ensure!(w.app.logs.latest_id() == before + 1);
    let logged = w.app.logs.entries().back().unwrap();
    ensure!(
        logged.instance == "Valley" && logged.error && logged.text.contains("may not have saved")
    );
    Ok(())
}

#[test]
fn quitting_retains_the_affected_world_until_the_host_acknowledges_the_failed_stop() -> Result<()> {
    let (_temp, mut w, id) = failing_host()?;
    w.app.quit = true;
    w.app.shutdown();
    w.settle();
    ensure!(w.app.running());
    ensure!(!w.output.iter().any(|(text, _)| text == "Force stop"));
    w.app.closing_since =
        std::time::Instant::now().checked_sub(std::time::Duration::from_secs(121));
    w.settle();
    w.click("Force stop");
    w.expect("Force stop server");
    w.click("Cancel");
    ensure!(w.app.running() && w.app.confirm.is_none());
    w.app.hub.process(&id).unwrap().fixture_failure();
    w.settle();
    w.expect(crate::process::STOP_ERROR);
    w.expect("Valley");
    w.expect("Open server folder");
    ensure!(w.app.closing_failures.len() == 1 && w.app.drained());
    w.click("Close Core Launcher");
    ensure!(w.app.closing_failures.is_empty());
    Ok(())
}

#[cfg(windows)]
#[test]
fn panel_reports_failed_stops_while_java_is_stuck_and_after_exit() -> Result<()> {
    use crate::panel::{Config, Panel};
    let (_temp, w, id) = failing_host()?;
    let mut config = Config {
        enabled: true,
        port: std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port(),
        username: "Operator".into(),
        ..Default::default()
    };
    let password = "Only used for this temporary test";
    config.set_password(password)?;
    ensure!(config.local_only);
    let panel = Panel::start(&w.app.hub, &config)?;
    let client = panel.pinned_client()?;
    let get = |route: &str| {
        client
            .get(format!("https://{}/{route}", panel.address()))
            .basic_auth(&config.username, Some(password))
            .send()?
            .error_for_status()
    };
    let status = || get(&format!("api/instances/{id}/status"))?.json::<serde_json::Value>();
    let controls = || get(&format!("ui/game?instanceId={id}"))?.text();
    let live = status()?;
    ensure!(live["shutdownFailed"] == true && live["isRunning"] == true);
    let stopping = controls()?;
    ensure!(stopping.contains("Changes may not have saved") && stopping.contains("View log"));
    ensure!(!stopping.contains("server/restart") && !stopping.contains("server/start"));
    let process = w.app.hub.process(&id).unwrap();
    process.clear();
    process.fixture_failure();
    let failed = status()?;
    ensure!(failed["shutdownFailed"] == true && failed["isRunning"] == false);
    let off = controls()?;
    ensure!(off.contains("Changes may not have saved") && off.contains("server/start"));
    let logs = get(&format!("ui?instanceId={id}&tab=logs"))?.text()?;
    ensure!(logs.contains(crate::process::STOP_ERROR));
    Ok(())
}

#[test]
fn failed_boot_is_actionable_even_after_the_server_console_is_cleared() -> Result<()> {
    let (_temp, mut w, id) = failing_host()?;
    w.app.hub.fixture_online(id.clone(), &[
        "[main/ERROR]: Failed to start the minecraft server",
        "Caused by: java.lang.RuntimeException: Mixin transformation of game.TestSpawner failed",
        "[Server thread/INFO]: <Player> PRIVATE-CHAT",
    ]);
    let process = w.app.hub.process(&id).unwrap();
    process.fixture_startup_failure(&w.app.hub.server(&id)?);
    process.clear();
    let before = w.app.logs.latest_id();
    w.settle();
    w.expect("Server couldn't start");
    w.expect("Check versions");
    w.click("View log");
    ensure!(w.app.host_tools && w.app.server.tools_tab == 2);
    w.click("Back");
    w.click("Check versions");
    ensure!(w.app.page == Page::Settings && w.app.profile_tab == ProfileTab::Versions);
    ensure!(w.app.logs.latest_id() == before + 1);
    let logged = w.app.logs.entries().back().unwrap();
    ensure!(
        logged.error
            && logged.text.contains("TestSpawner")
            && !logged.text.contains("PRIVATE-CHAT")
            && !logged.text.contains("exit code 0")
    );
    Ok(())
}
