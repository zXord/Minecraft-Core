use super::*;
use crate::profile::{Instance, Profile, Server};

fn sharing_window(size: egui::Vec2) -> Result<(tempfile::TempDir, Window, Vec<String>)> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let mut ids = Vec::new();
    // Reserve both ports before starting either host.
    let ports = [
        std::net::TcpListener::bind("127.0.0.1:0")?,
        std::net::TcpListener::bind("127.0.0.1:0")?,
    ];
    for (i, port) in ports.iter().enumerate() {
        let server = base.dir(&format!("host-{i}"))?;
        Server {
            version: Some("1.21.1".into()),
            management_port: port.local_addr()?.port(),
            network_access: "loopback".into(),
            ..Default::default()
        }
        .save(&server)?;
        let item = Instance::new(Kind::Server, &format!("Host {i}"), server.path())?;
        ids.push(item.id.clone());
        Profile::open(profile.path())?.edit(|data| data.register(item))?;
    }
    let mut w = Window::open(&profile)?;
    w.size = size;
    drop(ports);
    for id in &ids {
        w.app.hub.start_host(id)?;
    }
    Ok((tmp, w, ids))
}

#[test]
fn both_update_buttons_accept_sharing_and_offer_an_in_place_stop_for_games() -> Result<()> {
    for (view, size) in [
        ("update-downloaded", egui::vec2(1060., 720.)),
        ("update-ready-dialog", egui::vec2(800., 600.)),
    ] {
        let (_tmp, mut w, ids) = sharing_window(size)?;
        w.app.fixture_update(view)?;
        w.settle();
        w.expect("Sharing will pause while Core Launcher restarts.");
        w.expect("Install & restart");
        let prev = w.app.logs.latest_id();
        w.click("Install & restart");
        ensure!(!w.app.quit && w.app.confirm.is_none());
        // The isolated preview has no installer. It must try to verify the
        // download, report that failure and leave both listeners available.
        ensure!(w.app.logs.latest_id() > prev && w.app.hub.running().len() == 2);
        ensure!(
            w.app
                .logs
                .entries()
                .iter()
                .rev()
                .any(|row| row.error && row.text.contains("preview builds"))
        );
        w.app.hub.fixture_online(ids[0].clone(), &[]);
        w.app.fixture_update(view)?;
        w.settle();
        w.expect("You can save and stop Minecraft here.");
        w.click("Install & restart");
        w.expect("Stop & install");
        w.click("Cancel");
        ensure!(w.app.hub.active(&ids[0]) && w.app.hub.hosting(&ids[1]));
        w.app.shutdown();
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn world_upgrade_explains_why_and_where_even_on_small_screens() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = Window::open(&Root::open(tmp.path())?)?;
    w.size = egui::vec2(800., 600.);
    let job = crate::job::Job::default();
    job.world_upgrade(true);
    job.report("Verifying world files", 14, 28);
    w.app.task = Some(crate::desktop::Task {
        label: "Starting Minecraft".into(),
        job,
        started: std::time::Instant::now() - std::time::Duration::from_secs(1),
    });
    for _ in 0..6 {
        w.tick(vec![]);
    }
    w.expect("Upgrading your world on a local copy");
    w.expect("Verifying world files  ·  50%");
    w.expect("Core saves a backup and keeps your server in the same folder.");
    w.expect("Cancel");
    w.app.task = None;
    Ok(())
}
