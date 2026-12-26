use super::*;
use crate::{
    backup, install,
    job::Job,
    profile::{Instance, Profile, Server},
};
use std::{fs, path::Path};

fn server(base: &Root, current: &str) -> Result<Window> {
    let game = base.dir("server")?;
    let profile = base.dir("launcher")?;
    fs::write(game.dir("world")?.child("level.dat")?, b"preserve world")?;
    let mut settings = Server {
        version: (!current.is_empty()).then(|| current.to_owned()),
        loader: Some("vanilla".into()),
        network_access: "loopback".into(),
        ..Default::default()
    };
    settings.save(&game)?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "My server", game.path())?))?;
    let mut w = Window::open(&profile)?;
    w.size = egui::vec2(1024., 768.);
    w.settle();
    w.click("Profile settings");
    w.app.setup.releases = vec!["1.21.4".into(), "1.21.1".into()];
    w.click("Versions");
    Ok(w)
}

fn review(w: &mut Window, from: &str, to: &str) {
    w.click(from);
    w.click(&format!("{from} → {to}"));
    w.click("Check compatibility");
    w.click("Update server");
}

#[test]
fn restore_point_cancel_keeps_the_review_open_for_retry_and_cannot_interrupt_commit() -> Result<()>
{
    use crate::job::BackupStep;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = server(&base, "1.21.1")?;
    w.size = egui::vec2(800., 600.);
    w.app.fixture_versions("versions-overview")?;
    w.settle();
    for step in [
        BackupStep::Scan,
        BackupStep::Write { files: 5, count: 9 },
        BackupStep::Verify,
    ] {
        w.app.run(
            "Updating server version",
            move |_, job| {
                job.backup_step(step, 4, if step == BackupStep::Scan { 0 } else { 10 });
                let start = std::time::Instant::now();
                while start.elapsed() < std::time::Duration::from_secs(10) {
                    job.check()?;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                anyhow::bail!("Cancellation timed out")
            },
            |_, (): ()| anyhow::bail!("Cancelled action finished"),
        );
        for _ in 0..4 {
            w.tick(vec![]);
        }
        w.click("Cancel");
        ensure!(!w.app.busy());
        w.expect("Server update cancelled");
        ensure!(
            !w.output
                .iter()
                .any(|(s, _)| s.contains("Update did not finish"))
        );
        w.scroll(-1500.);
        w.expect("Update server");
    }
    w.app.fixture_versions("versions-writing")?;
    let job = w.app.task.as_ref().unwrap().job.clone();
    job.begin_commit()?;
    w.scroll(1500.);
    w.tick(vec![]);
    ensure!(!w.output.iter().any(|(s, _)| s == "Cancel"));
    ensure!(!job.request_cancel());
    w.app.task = None;
    assert_eq!(
        fs::read(base.child("server/world/level.dat")?)?,
        b"preserve world"
    );
    assert!(backup::list(&base.dir("server")?)?.is_empty());
    Ok(())
}

#[test]
fn server_version_picker_warns_before_downgrade_and_cancel_keeps_world() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = server(&base, "1.21.4")?;
    review(&mut w, "1.21.4", "1.21.1");
    let prompt = w.app.confirm.as_ref().context("Missing server review")?;
    assert!(
        prompt.body.contains("world") && prompt.body.contains("restore point"),
        "{}",
        prompt.body
    );
    w.expect("Downgrade");
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| s == "Create restore point before updating")
    );
    w.click("Cancel");
    assert_eq!(
        fs::read(base.child("server/world/level.dat")?)?,
        b"preserve world"
    );
    assert_eq!(
        Server::load(&base.dir("server")?)?.version.as_deref(),
        Some("1.21.4")
    );
    assert!(backup::list(&base.dir("server")?)?.is_empty());
    Ok(())
}

#[test]
fn server_version_picker_detects_imported_jar_and_rechecks_before_writing() -> Result<()> {
    use std::io::Write;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let game = base.dir("server")?;
    let replace_jar = |v: &str| -> Result<()> {
        let file = fs::File::create(game.child("server.jar")?)?;
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("version.json", zip::write::SimpleFileOptions::default())?;
        zip.write_all(
            serde_json::to_string(&serde_json::json!({"id":v, "java_version":21}))?.as_bytes(),
        )?;
        zip.finish()?;
        Ok(())
    };
    replace_jar("1.21.4")?;
    let mut w = server(&base, "")?;
    w.click("1.21.4");
    w.click("1.21.1");
    w.click("Check compatibility");
    w.click("Update server");
    w.expect("Downgrade");
    replace_jar("1.21.2")?;
    w.click("Downgrade");
    assert!(
        w.app
            .logs
            .entries()
            .iter()
            .any(|entry| entry.text.contains("server version changed"))
    );
    assert_eq!(install::server_version(&game)?.as_deref(), Some("1.21.2"));
    assert!(backup::list(&game)?.is_empty());
    Ok(())
}

#[test]
#[ignore = "Downloads two vanilla game releases for a disposable QA server, without starting it"]
fn server_version_picker_upgrade_and_downgrade() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let source = Root::open(Path::new(&std::env::var("MC_QA_SERVER")?))?;
    assert!(install::eula_accepted(&source)?);
    assert_eq!(install::server_version(&source)?.as_deref(), Some("1.21.1"));
    let game = base.dir("server")?;
    for name in ["server.jar", "eula.txt"] {
        fs::copy(source.child(name)?, game.child(name)?)?;
    }
    let mut w = server(&base, "1.21.1")?;
    for (index, (from, to, button)) in [
        ("1.21.1", "1.21.4", "Update"),
        ("1.21.4", "1.21.1", "Downgrade"),
    ]
    .into_iter()
    .enumerate()
    {
        review(&mut w, from, to);
        w.click(button);
        w.wait_for_step("Server updated")?;
        let installed = install::verify_runtime(&game, &Job::default())?.context("Missing game")?;
        assert_eq!(installed.minecraft_version, to);
        assert_eq!(install::server_version(&game)?.as_deref(), Some(to));
        assert_eq!(fs::read(game.child("world/level.dat")?)?, b"preserve world");
        let backups = backup::list(&game)?;
        assert_eq!(
            backups
                .iter()
                .filter(|b| b.trigger == "before-version-change")
                .count(),
            index + 1
        );
        assert!(!w.app.hub.active(&w.app.id()));
        println!(
            "{from} to {to} through Settings • {} restore points • unchanged world file",
            backups.len()
        );
        w.scroll(-5000.);
        w.click("Done");
        w.scroll(5000.);
    }
    Ok(())
}

fn overview(profile: &Root, world: &Root) -> Result<Window> {
    if !world.child(crate::profile::SERVER_CONFIG)?.exists() {
        Server {
            version: Some("1.21.1".into()),
            loader: Some("fabric".into()),
            loader_version: Some("0.16.1".into()),
            network_access: "loopback".into(),
            ..Default::default()
        }
        .save(world)?;
        Profile::open(profile.path())?
            .edit(|data| data.register(Instance::new(Kind::Server, "Valley", world.path())?))?;
    }
    let mut w = Window::open(profile)?;
    w.size = egui::vec2(800., 600.);
    w.app.fixture_server_versions();
    w.settle();
    Ok(w)
}

#[test]
fn detaching_a_pack_clears_its_badge_even_with_old_unread_notices() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = overview(&base.dir("profile")?, &base.dir("game")?)?;
    w.app.fixture_overview_update()?;
    w.settle();
    assert_eq!(w.app.tab_update_count(None), 1);
    w.app.server.managed = false;
    w.app.server.pack_watch = None;
    assert_eq!(w.app.tab_update_count(None), 0);
    Ok(())
}

#[test]
fn modpack_updates_link_overview_to_matching_content_badge_and_notification() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let world = base.dir("world")?;
    let mut w = overview(&profile, &world)?;
    w.app.fixture_overview_update()?;
    w.settle();
    w.expect("1.0.0 → 1.2.3");
    w.click("Hide these updates");
    drop(w);
    let mut w = Window::open(&profile)?;
    w.settle();
    assert!(!w.output.iter().any(|(t, _)| t == "View modpack update"));
    w.dock("Content");
    let tab = w.locate("Modpack");
    assert!(w.output.iter().any(|(t, r)| t == "1"
        && r.left() > tab.right()
        && (r.center().y - tab.center().y).abs() < 8.));
    w.click("Profile settings");
    w.click("Versions");
    w.click("Show updates on the server overview");
    w.app.go(crate::desktop::Page::Dashboard);
    w.settle();
    w.click("View modpack update");
    w.expect("Modpack notifications");
    w.expect("Modpack update available");
    assert_eq!(w.app.page, crate::desktop::Page::Modpack);
    assert!(!w.app.busy());
    Ok(())
}

#[test]
fn overview_hide_is_durable_and_the_version_picker_reuses_the_checked_builds() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let world = base.dir("world")?;
    let mut w = overview(&profile, &world)?;
    w.expect("Updates available");
    w.click("Hide these updates");
    assert!(!w.output.iter().any(|(text, _)| text == "Review versions"));
    drop(w);
    let mut w = overview(&profile, &world)?;
    assert!(!w.output.iter().any(|(text, _)| text == "Review versions"));
    w.click("Profile settings");
    w.click("Versions");
    w.click("Show updates on the server overview");
    w.app.go(crate::desktop::Page::Dashboard);
    w.settle();
    w.click("Review versions");
    assert_eq!(w.app.setup.mc, "1.21.1");
    assert_eq!(w.app.setup.version, "0.16.1");
    assert_eq!(w.app.setup.loaders, ["0.17.2", "0.16.1"]);
    assert_eq!(w.app.setup.releases, ["1.21.3", "1.21.1"]);
    Ok(())
}

#[test]
fn overview_mixin_shortcut_selects_only_a_newer_loader_for_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let world = base.dir("world")?;
    let mut w = overview(&profile, &world)?;
    let id = w.app.id();
    w.app.hub.fixture_online(id.clone(), &[
        "[main/ERROR]: Failed to start the minecraft server",
        "Caused by: java.lang.RuntimeException: Mixin transformation of game.TestSpawner failed",
    ]);
    w.app
        .hub
        .process(&id)
        .unwrap()
        .fixture_startup_failure(&world);
    w.settle();
    w.expect("Server couldn't start");
    w.click("Review loader");
    w.expect("0.16.1 → 0.17.2");
    w.expect("Check compatibility");
    assert_eq!(
        w.app.setup.runtime()?,
        crate::runtime::Runtime::new("1.21.1", "fabric", "0.17.2")?
    );
    w.click("Check compatibility");
    w.expect("Update server");
    w.click("Update server");
    assert!(w.app.confirm.as_ref().unwrap().body.contains("0.17.2"));
    w.click("Cancel");
    let kept = Server::load(&world)?;
    assert_eq!(kept.version.as_deref(), Some("1.21.1"));
    assert_eq!(kept.loader_version.as_deref(), Some("0.16.1"));
    Ok(())
}
