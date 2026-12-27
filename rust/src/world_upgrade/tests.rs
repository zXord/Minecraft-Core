use super::*;
use crate::{backup, storage::Root};
use anyhow::{Result, ensure};
use std::path::PathBuf;

#[test]
fn only_reuse_an_unchanged_verified_backup_and_keep_the_original_pinned() -> Result<()> {
    for kind in ["valid", "edited", "missing", "damaged", "auto"] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let root = base.dir("instance")?;
        root.dir("world")?;
        let live = root.child("world/value")?;
        fs::write(&live, b"old")?;
        fs::write(root.child("separate")?, b"not world data")?;
        let job = Job::default();
        let trigger = if kind == "auto" {
            "auto"
        } else {
            "before-version-change"
        };
        let archive = backup::create(&root, backup::Scope::Full, trigger, &job)?;
        match kind {
            "edited" => fs::write(&live, b"new")?,
            "missing" => fs::write(root.child("world/added")?, b"another")?,
            "damaged" => fs::write(
                root.child(&format!("backups/{}", archive.name))?,
                b"damaged",
            )?,
            _ => (),
        }
        let temp = base.dir("working")?;
        let copy = working_copy(&root, &temp, "world", &job)?;
        let history = backup::list(&root)?;
        assert_eq!(history.len(), if kind == "valid" { 1 } else { 2 }, "{kind}");
        assert_eq!(
            fs::read(copy.sandbox.child("world/value")?)?,
            fs::read(&live)?
        );
        assert!(!copy.sandbox.child("separate")?.exists());
        if kind == "valid" {
            let path = root.child(&format!("backups/{}", archive.name))?;
            assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
            drop(copy);
            assert!(fs::OpenOptions::new().write(true).open(&path).is_ok());
        }
    }
    Ok(())
}

#[test]
fn cancelled_upgrade_rolls_back_both_additions_and_removals() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let root = base.dir("host")?;
    let copy = base.dir("copy")?;
    root.dir("world")?;
    copy.dir("world")?;
    fs::write(root.child("world/file")?, b"old")?;
    fs::write(root.child("world/removed")?, b"before")?;
    fs::write(copy.child("world/file")?, b"new")?;
    fs::write(copy.child("world/added")?, b"after")?;
    let job = Job::default();
    let before = snapshot(&root, "world", &job)?;
    let after = snapshot(&copy, "world", &job)?;
    let mut batch = Batch::start(&root)?;
    stage(&mut batch, &copy, &before, &after, &job)?;
    assert!(
        batch
            .commit_checked(&job, |server| {
                ensure!(snapshot(server, "world", &job)? == after);
                job.cancel();
                job.check()
            })
            .is_err()
    );
    assert!(job.check().is_err());
    assert!(snapshot(&root, "world", &Job::default())? == before);
    ensure!(!crate::transaction::needs_recovery(&root)?);
    Ok(())
}

#[test]
fn changed_or_missing_world_and_an_external_server_cannot_be_overwritten() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let root = base.dir("host")?;
    root.dir("Map")?;
    std::fs::write(root.child("server.properties")?, "level-name=Map\n")?;
    let live = root.child("Map/level.dat")?;
    std::fs::write(&live, "original")?;
    let job = crate::job::Job::default();
    let _locks = lock_worlds(&root)?;
    assert!(backup::assert_world_idle(&root).is_err());
    let mut batch = crate::transaction::Batch::start(&root)?;
    let copy = base.dir("temp")?;
    copy.dir("Map")?;
    std::fs::write(copy.child("Map/level.dat")?, "new")?;
    let before = snapshot(&root, "Map", &job)?;
    let after = snapshot(&copy, "Map", &job)?;
    stage(&mut batch, &copy, &before, &after, &job)?;
    std::fs::write(&live, "changed")?;
    assert!(batch.commit(&job).is_err());
    assert_eq!(std::fs::read(live)?, b"changed");
    Ok(())
}

#[test]
fn disk_checks_include_backup_and_working_copies_without_overflow() {
    assert!(check_space(Some(100), 1 << 30, 3).is_err());
    assert!(check_space(Some(200 << 30), 10 << 30, 3).is_ok());
    assert!(check_space(Some(1 << 30), u64::MAX, 3).is_err());
}

#[test]
#[ignore = "runs the installed server converter only on a disposable backup fixture"]
fn real_world_and_repeat_start() -> Result<()> {
    let temp = std::env::temp_dir().canonicalize()?;
    let root = Root::open(&temp.join("offline-full"))?;
    ensure!(root.path().canonicalize()?.parent() == Some(temp.as_path()));
    ensure!(std::fs::read(root.child(".qa-fixture")?)? == b"CoreWorldQA 26.12.4\n");
    let java = PathBuf::from(std::env::var_os("CORE_QA_WORLD_JAVA").unwrap());
    let game = std::env::var("CORE_QA_WORLD_GAME")?;
    let job = crate::job::Job::default();
    let source = root.child("world/level.dat")?;
    let version = || -> Result<i32> {
        Ok(crate::profile::world_header::header(&source)?
            .data_version
            .unwrap())
    };
    let before = version()?;
    let bundle = converter::candidate(&root, &game, before)?.unwrap();
    let synced = std::env::var_os("CORE_QA_EXPECT_SYNC").is_some();
    if synced {
        ensure!(
            cloud::restricted(root.path()),
            "Expected a restricted fixture"
        );
        ensure!(cloud::restricted(&source), "Expected a synced level");
    }
    let started = std::time::Instant::now();
    std::thread::scope(|scope| -> Result<()> {
        let (done, signal) = std::sync::mpsc::channel::<()>();
        let observe = &job;
        scope.spawn(move || {
            while signal
                .recv_timeout(std::time::Duration::from_secs(4))
                .is_err_and(|e| e == std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                let state = observe.progress();
                eprintln!(
                    "{:.1?} {} {} / {}",
                    started.elapsed(),
                    state.label,
                    state.completed,
                    state.total
                );
            }
        });
        if synced {
            let config = Server {
                version: Some(game.clone()),
                ..Server::default()
            };
            before_start(&root, &config, &java, &job)?;
        } else {
            ensure!(on_restricted_volume(&root, &game, &java, &job)?);
        }
        drop(done);
        Ok(())
    })?;
    ensure!(version()? == bundle.target);
    eprintln!(
        "World {before} -> {} in {:.2?}",
        version()?,
        started.elapsed()
    );
    let backups = backup::list(&root)?;
    ensure!(backups.len() == 1 && !backups[0].eligible_for_cleanup());
    ensure!(backups[0].trigger == "before-world-upgrade");
    let second = std::time::Instant::now();
    ensure!(!on_restricted_volume(
        &root,
        &game,
        &java,
        &crate::job::Job::default()
    )?);
    ensure!(backup::list(&root)? == backups);
    eprintln!(
        "Repeat start skipped conversion in {:.2?}",
        second.elapsed()
    );
    Ok(())
}

#[test]
#[ignore = "requires a local Windows sync root with hard links disabled. Read only"]
fn sync_policy_and_installed_world() -> Result<()> {
    let root = Root::open(&PathBuf::from(
        std::env::var_os("CORE_QA_SYNC_SERVER").unwrap(),
    ))?;
    let [name, ..] = backup::world_names(&root)?;
    let level = root.child(&format!("{name}/level.dat"))?;
    ensure!(level.is_file() && root.child("server.jar")?.is_file());
    ensure!(cloud::restricted(&level), "Missed the existing cloud file");
    ensure!(cloud::restricted(root.path()), "Missed the sync root");
    let temp = tempfile::tempdir()?;
    ensure!(!cloud::restricted(temp.path()), "Local disk misclassified");
    Ok(())
}
