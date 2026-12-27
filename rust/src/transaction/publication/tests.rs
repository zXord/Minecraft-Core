use super::*;
use std::cell::Cell;

#[test]
fn a_failed_live_boot_restores_even_files_rewritten_by_the_game() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let level = root.dir("world")?.child("level.dat")?;
    let config = root.child("server.properties")?;
    fs::write(&level, "my world")?;
    fs::write(&config, "my settings")?;
    root.dir("backups")?;
    let mut batch = Batch::start(&root)?;
    batch.put("server.properties", b"new settings")?;
    batch.put("mods/example.jar", b"mod")?;
    let checked = Cell::new(0);
    let job = Job::default();
    let outcome: Result<()> = batch.publish(&job, true, |server, lease| {
        assert_eq!(fs::read(server.child("mods/example.jar")?)?, b"mod");
        assert_eq!(
            fs::read(server.child("server.properties")?)?,
            b"new settings"
        );
        if lease.is_none() {
            assert_ne!(server, &root);
            assert_eq!(fs::read(&config)?, b"my settings");
            checked.set(1);
            return Ok(());
        }
        assert_eq!(server, &root);
        assert!(Batch::start(&root).is_err());
        assert!(needs_recovery(&root)?);
        fs::write(&config, b"changed by startup")?;
        fs::write(&level, b"upgraded and broken")?;
        fs::write(root.child("created.txt")?, b"from startup")?;
        checked.set(2);
        bail!("Boot failed")
    });
    assert_eq!(outcome.unwrap_err().to_string(), "Boot failed");
    assert_eq!(checked.get(), 2);
    assert!(
        job.restored(),
        "A verified rollback must reach the operation result"
    );
    assert_eq!(fs::read(&level)?, b"my world");
    assert_eq!(fs::read(&config)?, b"my settings");
    assert!(!root.child("created.txt")?.exists());
    assert!(!root.child("mods/example.jar")?.exists());
    assert!(!needs_recovery(&root)?);
    Ok(())
}

#[test]
fn validation_failure_and_cancellation_leave_the_existing_server_untouched() -> Result<()> {
    for cancel in [true, false] {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let config = root.child("config.txt")?;
        fs::write(&config, b"prior")?;
        let mut batch = Batch::start(&root)?;
        batch.put("config.txt", b"after")?;
        let job = Job::default();
        let result = batch.publish(&job, true, |_, lease| {
            assert!(lease.is_none());
            if cancel {
                job.cancel();
                Ok(())
            } else {
                bail!("candidate rejected")
            }
        });
        assert!(result.is_err());
        assert!(
            !job.restored(),
            "Rejected candidates never replaced a server"
        );
        assert_eq!(fs::read(config)?, b"prior");
        assert!(!needs_recovery(&root)?);
    }
    Ok(())
}

#[test]
fn new_servers_boot_once_at_the_destination_and_keep_files_generated_during_boot() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut batch = Batch::start(&root)?;
    batch.put("server.jar", b"version")?;
    let calls = Cell::new(0);
    let result = batch.publish(&Job::default(), false, |server, lease| {
        assert!(lease.is_some());
        assert_eq!(server, &root);
        assert_eq!(fs::read(server.child("server.jar")?)?, b"version");
        fs::write(server.dir("world")?.child("level.dat")?, b"generated")?;
        calls.set(calls.get() + 1);
        Ok(24)
    })?;
    assert_eq!(result, 24);
    assert_eq!(calls.get(), 1);
    assert_eq!(fs::read(root.child("world/level.dat")?)?, b"generated");
    assert!(!needs_recovery(&root)?);
    Ok(())
}

fn interrupted(root: &Root) -> Result<Root> {
    fs::write(root.child("old")?, b"before")?;
    fs::write(root.dir("world")?.child("level.dat")?, b"save")?;
    let mut batch = Batch::start(root)?;
    batch.put("old", b"after")?;
    batch.put("new", b"download")?;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        batch.publish(&Job::default(), false, |_, _| -> Result<()> {
            panic!("simulate loss during boot");
        })
    }));
    assert!(result.is_err());
    assert!(needs_recovery(root)?);
    Root::open(&root.child(TRANSACTION)?)
}

#[test]
fn restart_recovery_preserves_unrelated_changes_and_the_previous_world() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let stage = interrupted(&root)?;
    fs::write(root.child("world/level.dat")?, b"partially upgraded")?;
    fs::write(root.child("unrelated")?, b"new after crash")?;
    fs::write(stage.child("other")?, b"not ours")?;
    crate::transaction::recover(&root)?;
    assert_eq!(fs::read(root.child("old")?)?, b"before");
    assert_eq!(fs::read(root.child("world/level.dat")?)?, b"save");
    assert_eq!(fs::read(root.child("unrelated")?)?, b"new after crash");
    assert!(!root.child("new")?.exists());
    let recovery = fs::read_dir(root.child("backups")?)?
        .next()
        .unwrap()?
        .path();
    assert_eq!(fs::read(recovery.join("other"))?, b"not ours");
    assert_eq!(
        fs::read(recovery.join("failed/world/level.dat"))?,
        b"partially upgraded"
    );
    assert!(!needs_recovery(&root)?);
    Ok(())
}

#[test]
fn recovery_refuses_invalid_publication_before_moving_live_files() -> Result<()> {
    for change in ["destination", "digest", "previous", "candidate"] {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let stage = interrupted(&root)?;
        let path = stage.child(RECORD)?;
        let mut plan: Publication = read_json(&path)?;
        match change {
            "previous" => plan.previous.clear(),
            "candidate" => plan.candidate.push("../other".into()),
            "digest" => plan.digest = "0".repeat(64),
            _ => plan.destination = temp.path().join("other"),
        }
        write_json(&path, &plan)?;
        assert!(crate::transaction::recover(&root).is_err());
        assert_eq!(fs::read(root.child("old")?)?, b"after");
        assert_eq!(fs::read(root.child("new")?)?, b"download");
        assert!(needs_recovery(&root)?);
    }
    Ok(())
}

#[test]
fn detects_changed_inputs_during_boot_and_cancel_during_publication() -> Result<()> {
    for live in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let job = Job::default();
        let path = root.child("old")?;
        fs::write(&path, b"before")?;
        let mut batch = Batch::start(&root)?;
        batch.put("old", b"after")?;
        let result = batch.publish(&job, true, |_, lease| {
            if !live {
                fs::write(&path, b"external change")?;
            }
            if lease.is_some() {
                job.cancel();
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(path)?,
            if live { "before" } else { "external change" }
        );
        assert!(!needs_recovery(&root)?);
    }
    Ok(())
}

#[test]
fn recovery_leaves_every_live_item_in_place_when_quarantine_is_blocked() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let stage = interrupted(&root)?;
    let failed = stage.dir("failed")?;
    fs::write(failed.child("world")?, "keep both")?;
    assert!(crate::transaction::recover(&root).is_err());
    assert_eq!(fs::read(root.child("old")?)?, b"after");
    assert_eq!(fs::read(root.child("new")?)?, b"download");
    assert_eq!(fs::read(failed.child("world")?)?, b"keep both");
    Ok(())
}

#[test]
fn resuming_a_split_server_restore_checks_both_halves_first() -> Result<()> {
    for restoring in [false, true] {
        for changed in ["prior", "live", "neither"] {
            let temp = tempfile::tempdir()?;
            let root = Root::open(temp.path())?;
            let stage = interrupted(&root)?;
            let prior = Root::open(&stage.child("prior")?)?;
            let failed = stage.dir("failed")?;
            transfer(&root, &failed, &top(&root)?, None)?;
            if restoring {
                write_bytes(&stage.child("restoring")?, b"1")?;
            } else {
                fs::remove_file(stage.child("publishing")?)?;
            }
            transfer(&prior, &root, &["world".into()], None)?;
            fs::write(root.child("unrelated")?, "keep me")?;
            if changed == "prior" {
                fs::write(prior.child("old")?, "newer settings")?;
            }
            if changed == "live" {
                fs::write(root.child("world/level.dat")?, "newer world")?;
            }
            let result = crate::transaction::recover(&root);
            if changed == "neither" {
                result?;
                assert_eq!(fs::read(root.child("old")?)?, b"before");
                assert!(!needs_recovery(&root)?);
            } else {
                assert!(result.is_err());
                assert!(prior.child("old")?.is_file());
                assert!(!root.child("old")?.exists());
                assert!(needs_recovery(&root)?);
            }
            assert_eq!(fs::read(root.child("unrelated")?)?, b"keep me");
        }
    }
    Ok(())
}
#[test]
fn failed_preparation_never_boots_or_replaces_the_live_directory() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = crate::storage::Root::open(temp.path())?;
    std::fs::write(root.child("marker")?, b"live")?;
    let mut called = false;
    let result: anyhow::Result<()> = crate::transaction::Batch::start(&root)?.publish_prepared(
        &crate::job::Job::default(),
        false,
        |copy| {
            assert_ne!(copy.path(), root.path());
            std::fs::write(copy.child("marker")?, b"changed")?;
            called = true;
            anyhow::bail!("conversion failed")
        },
        |_, _| panic!("must not boot if preparation fails"),
    );
    assert!(called && result.is_err());
    assert_eq!(std::fs::read(root.child("marker")?)?, b"live");
    assert!(!crate::transaction::needs_recovery(&root)?);
    Ok(())
}

#[test]
fn successful_world_preparation_reclaims_only_known_empty_locks() -> Result<()> {
    for extra in [None, Some(LOCK), Some(".minecraft-core-unknown.lock")] {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let level = root.dir("world")?.child("level.dat")?;
        fs::write(&level, b"original")?;
        let mut update = Batch::start(&root)?;
        update.put("pack.txt", b"new")?;
        let job = Job::default();
        update.publish_prepared(
            &job,
            false,
            |next| {
                let _backup = next.guard(".minecraft-core-backup.lock")?;
                let mut conversion = Batch::start(next)?;
                conversion.put("world/level.dat", b"converted")?;
                conversion.commit(&job)?;
                if let Some(path) = extra {
                    let data = if path == LOCK { "preserve me" } else { "" };
                    fs::write(next.child(path)?, data)?;
                }
                Ok(())
            },
            |_, lease| {
                assert!(lease.is_some());
                Ok(())
            },
        )?;
        assert_eq!(fs::read(&level)?, b"converted");
        let backups = root.child("backups")?;
        if let Some(path) = extra {
            let retained = fs::read_dir(backups)?.next().unwrap()?.path();
            assert!(retained.join("next").join(path).is_file());
            assert_eq!(
                fs::read(retained.join("prior/world/level.dat"))?,
                b"original"
            );
        } else {
            assert!(!backups.exists(), "Redundant copy of the previous server");
        }
    }
    Ok(())
}
