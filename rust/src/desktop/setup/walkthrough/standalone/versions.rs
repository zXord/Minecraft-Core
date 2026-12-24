use super::*;
use crate::{control::Client, desktop::Page, profile::ownership::FolderId, runtime::Runtime};
use std::{fs, time::Instant};
mod worlds;

fn switch(app: &mut Desktop, rt: Runtime) -> Result<()> {
    let item = app.selected()?.clone();
    app.hub.change_version(&mut app.profile, &item.id, |p| {
        p.switch_runtime(&item, &app.friend.config, rt)
    })?;
    app.version_changed();
    Ok(())
}

fn vanilla(v: &str) -> Result<Runtime> {
    Runtime::new(v, "vanilla", "")
}

#[test]
fn version_switch_keeps_account_worlds_and_mods_through_reopen() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let profile = w.app.hub.profile.clone();
    let id = w.app.id();
    let original = w.app.root()?;
    let rt = w.app.friend.config.local_runtime(w.app.selected()?)?;
    let world = original.dir("saves/Home")?.child("level.dat")?;
    let worlds_id = FolderId::read(&original.child("saves")?)?;
    let home_id = FolderId::read(&original.child("saves/Home")?)?;
    let custom = original.dir("mods")?.child("personal.jar")?;
    fs::write(&world, b"player progress")?;
    fs::write(&custom, b"my mod")?;
    let before = fs::read(original.child(CLIENT_CONFIG)?)?;
    switch(&mut w.app, vanilla("1.21.4")?)?;
    let legacy = w.app.root()?;
    assert!(legacy != original && legacy.path().starts_with(original.path()));
    assert!(legacy == w.app.hub.find(&id)?.root()?);
    assert_eq!(
        fs::read(legacy.child("saves/Home/level.dat")?)?,
        b"player progress"
    );
    assert_eq!(FolderId::read(&legacy.child("saves")?)?, worlds_id);
    assert_eq!(FolderId::read(&legacy.child("saves/Home")?)?, home_id);
    assert!(!world.exists() && !legacy.child("mods/personal.jar")?.exists());
    fs::write(legacy.child("saves/Home/level.dat")?, b"next session")?;
    fs::write(legacy.dir("saves/Other")?.child("level.dat")?, b"second")?;
    drop(w);
    let mut w = Window::open(&profile)?;
    assert!(w.app.root()? == legacy);
    assert_eq!(w.app.id(), id);
    assert_eq!(
        w.app.friend.name(),
        Some(crate::auth::test_account().login.name.as_str())
    );
    switch(&mut w.app, Runtime::new("1.21.1", "forge", "52.0.1")?)?;
    assert!(w.app.root()? != original && w.app.root()? != legacy);
    assert_eq!(FolderId::read(&w.app.root()?.child("saves")?)?, worlds_id);
    switch(&mut w.app, rt)?;
    assert!(w.app.root()? == original);
    assert_eq!(fs::read(&world)?, b"next session");
    assert_eq!(
        fs::read(original.child("saves/Other/level.dat")?)?,
        b"second"
    );
    assert!(!legacy.child("saves")?.exists());
    assert_eq!(fs::read(&custom)?, b"my mod");
    assert_eq!(fs::read(original.child(CLIENT_CONFIG)?)?, before);
    switch(&mut w.app, vanilla("1.21.4")?)?;
    assert!(w.app.root()? == legacy);
    assert_eq!(
        fs::read(legacy.child("saves/Home/level.dat")?)?,
        b"next session"
    );
    assert_eq!(w.app.selected()?.saved_versions()?.len(), 2);
    assert_eq!(w.app.profile.data.instances.len(), 1);
    Ok(())
}

#[test]
fn version_switch_reimports_games_and_skips_unrelated_folders() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let original = w.app.root()?;
    let id = w.app.id();
    switch(&mut w.app, vanilla("1.0")?)?;
    let legacy = w.app.root()?;
    let save = legacy.dir("saves/Old World")?.child("level.dat")?;
    fs::write(&save, b"old world")?;
    switch(&mut w.app, vanilla("1.21.4")?)?;
    let modern = w.app.root()?;
    let library = original.dir(".core-versions")?;
    // Interrupted creation, unrelated folder and a copy with the wrong identity.
    library.dir("6ef711337167459b89f830b44d293046")?;
    for name in ["my notes", "59d1eafe65af47bdaafc466ffbba1809"] {
        let other = library.dir(name)?;
        fs::copy(legacy.child(CLIENT_CONFIG)?, other.child(CLIENT_CONFIG)?)?;
    }
    w.app.hub.forget(&mut w.app.profile, &id)?;
    w.app.reload();
    w.app.setup_versions = Some((Instant::now(), vec!["1.21.4".into()]));
    w.app.start_setup(Page::Standalone);
    w.app
        .folder_selected(original.path().to_owned(), Kind::Client)?;
    assert!(w.app.root()? == modern);
    assert_eq!(
        fs::read(modern.child("saves/Old World/level.dat")?)?,
        b"old world"
    );
    assert_ne!(w.app.id(), id);
    assert!(w.app.friend.name().is_none());
    assert_eq!(w.app.selected()?.saved_versions()?.len(), 2);
    switch(&mut w.app, vanilla("1.0")?)?;
    assert!(w.app.root()? == legacy);
    assert_eq!(fs::read(&save)?, b"old world");
    switch(&mut w.app, vanilla("1.21.4")?)?;
    assert!(w.app.root()? == modern);
    Ok(())
}

#[test]
fn version_switch_rejects_live_stale_paired_and_damaged_targets() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let original = w.app.root()?;
    let current = w.app.friend.config.local_runtime(w.app.selected()?)?;
    let lock = original.guard(".minecraft-core-runtime.lock")?;
    assert!(switch(&mut w.app, vanilla("1.0")?).is_err());
    drop(lock);
    assert!(switch(&mut w.app, current.clone()).is_err());
    let paired = Instance::new(Kind::Client, "Paired", original.path())?;
    assert!(
        w.app
            .profile
            .switch_runtime(&paired, &w.app.friend.config, vanilla("1.0")?)
            .is_err()
    );
    let mut stale = w.app.friend.config.clone();
    stale.max_memory = 4.;
    stale.save(&original)?;
    assert!(switch(&mut w.app, vanilla("1.0")?).is_err());
    assert!(w.app.root()? == original);
    w.app.reload();
    switch(&mut w.app, vanilla("1.0")?)?;
    assert_eq!(w.app.friend.config.max_memory, 4.);
    let legacy = w.app.root()?;
    switch(&mut w.app, current)?;
    let lock = legacy.guard(".minecraft-core-runtime.lock")?;
    assert!(switch(&mut w.app, vanilla("1.0")?).is_err());
    drop(lock);
    let mut edited = Client::load(&legacy)?;
    edited.standalone_runtime = Some(vanilla("1.7.2")?);
    edited.save(&legacy)?;
    assert!(switch(&mut w.app, vanilla("1.0")?).is_err());
    fs::rename(legacy.path(), base.child("offline")?)?;
    assert!(switch(&mut w.app, vanilla("1.0")?).is_err());
    assert!(w.app.root()? == original && !legacy.path().exists());
    let mut invalid = w.app.selected()?.clone();
    invalid.extra.insert(
        "versionLibrary".into(),
        json!({"active":"../../outside","saved":[]}),
    );
    assert!(invalid.root().is_err());
    Ok(())
}

#[test]
fn version_switch_reopens_the_original_from_game_files() -> Result<()> {
    for size in [egui::vec2(980., 680.), egui::vec2(1300., 850.)] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut w = local_client(&base)?;
        w.size = size;
        let original = w.app.root()?;
        let mut settings = Client::load(&original)?;
        settings.standalone_runtime = Some(vanilla("1.21.1")?);
        settings.save(&original)?;
        w.app.reload();
        w.app.setup_versions = Some((Instant::now(), vec!["1.21.1".into(), "1.0".into()]));
        w.settle();
        w.click("Profile settings");
        w.click("Game files");
        w.click("Change version");
        w.click("Back to files");
        w.click("Change version");
        w.press(egui::Key::Escape);
        w.expect("Change version");
        assert!(!original.child(".core-versions")?.exists());
        w.click("Change version");
        w.click("1.21.1");
        w.click("1.0");
        w.click("Use version");
        w.expect("Install & play");
        no_host(&w);
        assert!(w.app.root()? != original);
        w.click("Profile settings");
        w.click("Game files");
        w.click("Change version");
        w.click("Switch back");
        w.expect("Install & play");
        assert!(w.app.root()? == original);
    }
    Ok(())
}

#[test]
fn version_switch_reviews_and_guards_the_whole_folder_before_a_move() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let original = w.app.root()?;
    let identity = crate::profile::ownership::FolderId::read(original.path())?;
    w.app.profile.edit(|data| {
        data.instances[0].record_creation(Some(&identity));
        Ok(())
    })?;
    w.app.reload();
    let id = w.app.id();
    let stale = w.app.profile.removal_set(&id)?;
    switch(&mut w.app, vanilla("1.0")?)?;
    let legacy = w.app.root()?;
    let relative = legacy.path().strip_prefix(original.path())?;
    assert!(w.app.selected()?.created_folder()? == identity);
    assert!(w.app.hub.remove_files(&mut w.app.profile, &stale).is_err());
    let reviewed = w.app.profile.removal_set(&id)?;
    let lock = original.guard(".minecraft-core-runtime.lock")?;
    assert!(
        w.app
            .hub
            .remove_files(&mut w.app.profile, &reviewed)
            .is_err()
    );
    drop(lock);
    let lock = legacy.guard(".minecraft-core-runtime.lock")?;
    assert!(
        w.app
            .hub
            .remove_files(&mut w.app.profile, &reviewed)
            .is_err()
    );
    drop(lock);
    let moved = w.app.hub.remove_files(&mut w.app.profile, &reviewed)?;
    assert!(
        moved.join(CLIENT_CONFIG).is_file() && moved.join(relative).join(CLIENT_CONFIG).is_file()
    );
    assert!(!original.path().exists());
    w.app.reload();
    w.app.setup_versions = Some((Instant::now(), vec!["1.21.1".into()]));
    w.app.start_setup(Page::Standalone);
    w.app.folder_selected(moved.clone(), Kind::Client)?;
    assert_eq!(w.app.selected()?.saved_versions()?.len(), 1);
    switch(&mut w.app, vanilla("1.0")?)?;
    assert_eq!(w.app.root()?.path(), moved.join(relative));
    Ok(())
}

#[test]
fn version_switch_can_return_to_original_if_the_active_subfolder_disappears() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let original = w.app.root()?;
    switch(&mut w.app, vanilla("1.0")?)?;
    let legacy = w.app.root()?;
    fs::rename(legacy.path(), base.child("temporarily-offline")?)?;
    w.app.reload();
    w.settle();
    w.expect("Folder unavailable");
    w.click("Use original version");
    w.expect("Install & play");
    assert!(w.app.root()? == original && !legacy.path().exists());
    fs::rename(base.child("temporarily-offline")?, legacy.path())?;
    switch(&mut w.app, vanilla("1.0")?)?;
    assert!(w.app.root()? == legacy);
    Ok(())
}

#[test]
fn version_switch_does_not_publish_a_half_written_profile() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = local_client(&base)?;
    let original = w.app.root()?;
    let save = original.dir("saves/My World")?.child("level.dat")?;
    fs::write(&save, b"untouched")?;
    let file = w
        .app
        .hub
        .profile
        .child("config/minecraft-core-config.json")?;
    let mut bytes = fs::read(&file)?;
    bytes.push(b' ');
    fs::write(&file, &bytes)?;
    assert!(switch(&mut w.app, vanilla("1.0")?).is_err());
    assert!(w.app.root()? == original && w.app.selected()?.saved_versions()?.is_empty());
    assert_eq!(fs::read(&file)?, bytes);
    assert_eq!(fs::read(&save)?, b"untouched");
    assert_eq!(fs::read_dir(original.child(".core-versions")?)?.count(), 0);
    Ok(())
}

#[test]
fn version_switch_leaves_two_preexisting_sets_of_saves_untouched() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = local_client(&Root::open(tmp.path())?)?;
    let a = w.app.root()?;
    let rt = w.app.friend.config.local_runtime(w.app.selected()?)?;
    switch(&mut w.app, vanilla("1.21.4")?)?;
    let b = w.app.root()?;
    let left = a.dir("saves/Home")?.child("level.dat")?;
    let right = b.dir("saves/Home")?.child("level.dat")?;
    fs::write(&left, b"first")?;
    fs::write(&right, b"second")?;
    assert!(switch(&mut w.app, rt).is_err());
    assert!(w.app.root()? == b);
    assert_eq!(fs::read(&left)?, b"first");
    assert_eq!(fs::read(&right)?, b"second");
    Ok(())
}

#[test]
fn version_switch_respects_an_external_game_lock_and_an_empty_destination() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = local_client(&Root::open(tmp.path())?)?;
    let a = w.app.root()?;
    let rt = w.app.friend.config.local_runtime(w.app.selected()?)?;
    a.dir("saves")?;
    switch(&mut w.app, vanilla("1.21.4")?)?;
    let b = w.app.root()?;
    let world = b.dir("saves/Home")?;
    let lock = world.guard("session.lock")?;
    fs::write(world.child("level.dat")?, b"still open")?;
    assert!(switch(&mut w.app, rt.clone()).is_err());
    assert!(w.app.root()? == b);
    assert_eq!(fs::read(world.child("level.dat")?)?, b"still open");
    drop(lock);
    switch(&mut w.app, rt)?;
    assert!(w.app.root()? == a);
    assert_eq!(fs::read(a.child("saves/Home/level.dat")?)?, b"still open");
    assert!(!world.path().exists());
    Ok(())
}

#[test]
fn version_switch_recovers_if_interrupted_before_the_profile_commit() -> Result<()> {
    for (reverse, conflict) in [(false, false), (true, false), (true, true)] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut w = local_client(&base)?;
        let profile = w.app.hub.profile.clone();
        let base_game = w.app.root()?;
        let old = w.app.friend.config.local_runtime(w.app.selected()?)?;
        switch(&mut w.app, vanilla("1.21.4")?)?;
        let child = w.app.root()?;
        let key = child
            .path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let (original, target) = if reverse {
            (child, base_game)
        } else {
            switch(&mut w.app, old)?;
            (base_game, child)
        };
        let saves = original.dir("saves")?;
        let id = FolderId::read(saves.path())?;
        fs::write(saves.dir("Home")?.child("level.dat")?, b"prior progress")?;
        // On-disk state after the save directory rename, before activation.
        let intent = json!({
            "from": reverse.then_some(&key),
            "to": (!reverse).then_some(&key),
            "source": FolderId::read(original.path())?,
            "destination": FolderId::read(target.path())?,
            "saves": id
        });
        w.app.profile.edit(|data| {
            data.instances[0]
                .extra
                .insert("pendingWorldMove".into(), intent);
            Ok(())
        })?;
        drop(w);
        let moved = target.child("saves")?;
        fs::rename(saves.path(), &moved)?;
        if conflict {
            fs::write(original.dir("saves/Home")?.child("level.dat")?, b"external")?;
        }
        let w = Window::open(&profile)?;
        if conflict {
            assert!(w.app.root().is_err());
            assert_eq!(
                fs::read(original.child("saves/Home/level.dat")?)?,
                b"external"
            );
            assert_eq!(fs::read(moved.join("Home/level.dat"))?, b"prior progress");
        } else {
            assert!(w.app.root()? == original);
            assert_eq!(FolderId::read(saves.path())?, id);
            assert_eq!(
                fs::read(original.child("saves/Home/level.dat")?)?,
                b"prior progress"
            );
            assert!(!moved.exists());
        }
    }
    Ok(())
}
