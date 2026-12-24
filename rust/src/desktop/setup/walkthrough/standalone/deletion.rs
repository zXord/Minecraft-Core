use super::*;
use crate::{
    job::Job,
    profile::{Server, ownership::FolderId},
};
use std::fs;

const ERASE: &str = "Also permanently delete game files";

fn owned(w: &mut Window, game: &Root, server: bool) -> Result<Instance> {
    let mut item = if server {
        Server {
            network_access: "loopback".into(),
            ..Default::default()
        }
        .save(game)?;
        Instance::new(Kind::Server, "Sample server", game.path())?
    } else {
        crate::control::Client::standalone(
            "My game",
            crate::runtime::Runtime::new("1.21.1", "vanilla", "")?,
        )
        .save(game)?;
        Instance::standalone("My game", game.path())?
    };
    item.record_creation(Some(&FolderId::read(game.path())?));
    item.created_folder()?;
    w.app.register(item.clone())?;
    w.settle();
    Ok(item)
}

fn trash(w: &mut Window, id: &str) {
    let button = w
        .ctx
        .read_response(egui::Id::new(("remove-instance", id)))
        .expect("Remove button");
    w.click_at(button.rect.center());
}

#[test]
fn switcher_deletes_only_the_confirmed_row_and_never_moves_files() -> Result<()> {
    for server in [true, false] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut w = local_client(&base)?;
        w.size = egui::vec2(800., 600.);
        let original = w.app.id();
        let files = w.app.root()?;
        let target = base.dir("delete")?;
        let item = owned(&mut w, &target, server)?;
        let file = target.dir("backups")?.child("test.zip")?;
        fs::write(&file, b"sample")?;
        if !server {
            crate::auth::test_account().save(&w.app.hub.profile, &item.id)?;
        }
        w.app.select(&original)?;
        w.settle();
        w.click("Instances menu");
        trash(&mut w, &item.id);
        assert_eq!(w.app.id(), original);
        w.expect("Remove entry");
        w.click(ERASE);
        w.click("Review deletion");
        w.expect("Permanently delete this folder?");
        w.press(egui::Key::Enter);
        assert!(w.app.confirm.is_none());
        assert_eq!(fs::read(&file)?, b"sample");
        assert_eq!(w.app.id(), original);
        trash(&mut w, &item.id);
        w.expect("Remove entry");
        w.click(ERASE);
        w.click("Review deletion");
        w.click("Delete permanently");
        assert!(!target.path().try_exists()?, "{:?}", w.output);
        assert!(files.path().is_dir());
        assert_eq!(w.app.id(), original);
        assert!(w.app.profile.data.index(&item.id).is_err());
        assert!(w.app.hub.find(&item.id).is_err());
        assert!(crate::auth::Account::load(&w.app.hub.profile, &item.id)?.is_none());
        assert!(
            fs::read_dir(base.path())?.all(|p| !p
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("removed"))
        );
    }
    Ok(())
}

#[test]
fn settings_deletion_is_optional_and_preserves_cancelled_or_unchecked_games() -> Result<()> {
    for (server, erase) in [(true, true), (true, false), (false, false), (false, true)] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut w = Window::open(&base.dir("launcher")?)?;
        let game = base.dir("custom folder")?;
        let item = owned(&mut w, &game, server)?;
        let file = game
            .dir(if server { "world" } else { "saves/Example" })?
            .child("level.dat")?;
        fs::write(&file, b"world")?;
        w.click("Profile settings");
        if server {
            w.click("Reset & remove");
        } else {
            w.click("Game files");
            w.click("Remove profile…");
        }
        w.click(ERASE);
        w.click("Review deletion");
        w.expect("Delete permanently");
        w.click("Cancel");
        assert_eq!(fs::read(&file)?, b"world");
        assert!(!w.app.preferences.delete_files);
        if erase {
            w.click(ERASE);
            w.click("Review deletion");
            w.click("Delete permanently");
            assert!(!game.path().exists(), "{:?}", w.output);
        } else {
            w.click(if server {
                "Remove server"
            } else {
                "Remove profile"
            });
            w.click("Remove entry");
            assert_eq!(fs::read(file)?, b"world");
        }
        assert!(w.app.hub.find(&item.id).is_err());
        assert!(w.app.profile.data.instances.is_empty());
    }
    Ok(())
}

#[test]
fn deletion_requires_a_valid_receipt_idle_folder_and_unchanged_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    assert!(w.app.profile.review_deletion(w.app.selected()?).is_err());
    let game = base.dir("created")?;
    let item = owned(&mut w, &game, false)?;
    let plan = || w.app.profile.review_deletion(&item);
    let file = game.dir("saves/Only")?.child("level.dat")?;
    fs::write(&file, b"keep")?;
    for lock in [
        ".minecraft-core-runtime.lock",
        ".minecraft-core-write.lock",
        ".minecraft-core-backup.lock",
        ".minecraft-core-java.lock",
        ".minecraft-core-settings.lock",
        "saves/Only/session.lock",
    ] {
        let _lock = game.guard(lock)?;
        assert!(plan()?.delete(&w.app.hub, &Job::default()).is_err());
        assert!(file.exists());
    }
    let job = Job::default();
    job.cancel();
    assert!(plan()?.delete(&w.app.hub, &job).is_err());
    let reviewed = plan()?;
    let old = base.child("original")?;
    fs::rename(game.path(), &old)?;
    let fresh = base.dir("created")?;
    fs::write(fresh.child("private.txt")?, b"untouched")?;
    assert!(reviewed.delete(&w.app.hub, &Job::default()).is_err());
    assert!(plan().is_err());
    assert!(old.join("saves/Only/level.dat").exists());
    assert!(fresh.child("private.txt")?.is_file());
    Ok(())
}

#[test]
fn deletion_checks_saved_versions_and_protects_another_registered_folder() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let game = base.dir("owned")?;
    let item = owned(&mut w, &game, false)?;
    let saves = game.dir("saves/Home")?;
    fs::write(saves.child("level.dat")?, b"unchanged")?;
    let client = crate::control::Client::load(&game)?;
    let target = crate::runtime::Runtime::new("1.21.1", "fabric", "0.16.12")?;
    w.app
        .hub
        .change_version(&mut w.app.profile, &item.id, |profile| {
            profile.switch_runtime(&item, &client, target)
        })?;
    let active = w.app.hub.find(&item.id)?;
    let other = active.root()?;
    assert_ne!(other.path(), game.path());
    let world = other.child("saves/Home/level.dat")?;
    for root in [&game, &other] {
        let _lease = root.guard(".minecraft-core-runtime.lock")?;
        let plan = w.app.profile.review_deletion(&active)?;
        assert!(plan.delete(&w.app.hub, &Job::default()).is_err());
        assert_eq!(fs::read(&world)?, b"unchanged");
    }
    let plan = w.app.profile.review_deletion(&active)?;
    let nested = game.dir("another-server")?;
    let host = Instance::new(Kind::Server, "Nested server", nested.path())?;
    Server::default().save(&nested)?;
    w.app.profile.edit(|data| data.register(host))?;
    w.app.hub.update(&w.app.profile.data.instances);
    assert!(plan.delete(&w.app.hub, &Job::default()).is_err());
    assert!(w.app.profile.review_deletion(&active).is_err());
    assert_eq!(fs::read(world)?, b"unchanged");
    assert!(nested.path().is_dir());
    Ok(())
}
