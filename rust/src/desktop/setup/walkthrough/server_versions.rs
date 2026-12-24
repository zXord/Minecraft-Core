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
