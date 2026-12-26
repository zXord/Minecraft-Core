use super::*;

fn inspect(f: &Fixture, root: &Root) -> Result<Review> {
    Review::inspect(
        &f.hub,
        &f.item.id,
        Some(&f.runtime),
        root.path(),
        &Job::default(),
    )
}

#[test]
fn wrong_side_overlapping_or_ambiguous_roots_are_refused() -> Result<()> {
    let f = Fixture::new(false, false)?;
    for wrong in [
        &f.target,
        &f.hub.profile,
        &f.target.dir("nested")?,
        &Root::open(f._tmp.path())?,
    ] {
        assert!(inspect(&f, wrong).is_err());
    }
    assert!(f.read().is_err());
    write(&f.source, ".minecraft/options.txt", b"one")?;
    write(&f.source, "minecraft/options.txt", b"two")?;
    assert!(f.read().is_err());
    let wrong = f.source.dir("Server")?;
    write(&wrong, "server.properties", b"level-name=world")?;
    write(&wrong, "config/x.json", b"{}")?;
    assert!(inspect(&f, &wrong).is_err());
    let host = Fixture::new(true, false)?;
    write(&host.source, "options.txt", b"client setting")?;
    write(&host.source, "config/x.json", b"{}")?;
    assert!(host.read().is_err());
    assert!(!host.target.child("config")?.exists());
    Ok(())
}

#[test]
fn wrong_game_or_loader_block_import_and_loader_build_difference_gets_a_warning() -> Result<()> {
    let f = Fixture::new(false, false)?;
    write(&f.source, "options.txt", b"one")?;
    for (game, loader, ok) in [
        ("1.20.2", "fabric", false),
        ("1.21.1", "Forge", false),
        ("1.21.1", "FabricLoader", true),
    ] {
        write(
            &f.source,
            "instance.json",
            &serde_json::to_vec(
                &serde_json::json!({"id":game,"launcher":{"loaderVersion":{"type":loader,"version":"0.16.1"}}}),
            )?,
        )?;
        let review = f.read();
        assert_eq!(review.is_ok(), ok);
        if ok {
            assert!(review?.version_note.unwrap().contains("0.16.1"));
        }
    }
    assert!(!f.target.child("options.txt")?.exists());
    Ok(())
}

#[test]
fn unsafe_saves_do_not_block_importing_personal_options() -> Result<()> {
    let f = Fixture::new(false, false)?;
    write(&f.source, "options.txt", b"personal")?;
    level(&f.source, "saves/Newer", "1.21.5")?;
    write(&f.source, "saves/Damaged/level.dat", b"bad")?;
    write(
        &f.source,
        "saves/Legacy/level.dat",
        &fastnbt::to_bytes(&serde_json::json!({"Data":{"version":19132}}))?,
    )?;
    let mut r = f.read()?;
    assert_eq!(group(&mut r, Group::Skipped).rows.len(), 3);
    group(&mut r, Group::Skipped).select_all(true);
    assert_eq!(r.totals().files, 1);
    f.apply(r)?;
    assert!(!f.target.child("saves")?.exists());
    assert_eq!(fs::read(f.target.child("options.txt")?)?, b"personal");
    Ok(())
}

#[test]
fn standalone_save_as_server_world_also_retires_old_dimensions_and_can_be_reversed() -> Result<()> {
    let f = Fixture::new(true, false)?;
    level(&f.source, "My Save", "1.21.1")?;
    write(&f.source, "My Save/region/fresh.mca", b"new")?;
    level(&f.target, "world", "1.21.1")?;
    write(&f.target, "world/playerdata/previous.dat", b"original")?;
    write(&f.target, "world_nether/DIM-1/region/old.mca", b"nether")?;
    write(&f.target, "world_the_end/DIM1/region/old.mca", b"end")?;
    let mut r = inspect(&f, &f.source.dir("My Save")?)?;
    assert!(r.version_note.as_deref().unwrap().contains("Nether"));
    assert_eq!(r.totals().files, 0);
    group(&mut r, Group::ReplaceWorlds).select_all(true);
    let receipt = f.apply(r)?;
    let backup = Root::open(receipt.recovery.as_deref().unwrap())?;
    assert_eq!(fs::read(f.target.child("world/region/fresh.mca")?)?, b"new");
    for path in [
        "world/playerdata/previous.dat",
        "world_nether/DIM-1/region/old.mca",
        "world_the_end/DIM1/region/old.mca",
    ] {
        assert!(!f.target.child(path)?.exists());
        assert!(backup.child(path)?.is_file());
    }
    // Verify the recovery folder as a second import into an isolated server.
    let restored = Fixture::new(true, false)?;
    let plan = inspect(&restored, &backup)?;
    restored.apply(plan)?;
    assert_eq!(
        fs::read(restored.target.child("world/playerdata/previous.dat")?)?,
        b"original"
    );
    assert_eq!(
        fs::read(restored.target.child("world_nether/DIM-1/region/old.mca")?)?,
        b"nether"
    );
    assert_eq!(
        fs::read(restored.target.child("world_the_end/DIM1/region/old.mca")?)?,
        b"end"
    );
    Ok(())
}

#[test]
fn level_discovery_does_not_follow_reserved_paths_or_import_the_wrong_world() -> Result<()> {
    let f = Fixture::new(true, false)?;
    write(&f.source, "server.properties", b"motd=Hello")?;
    level(&f.source, "backups", "1.21.1")?;
    level(&f.source, "Hills", "1.21.1")?;
    let review = f.read()?;
    assert_eq!(review.totals().files, 1);
    write(&f.source, "server.properties", b"level-name=Missing")?;
    assert!(f.read().is_err());
    write(&f.source, "server.properties", b"level-name=backups")?;
    assert!(f.read().is_err());
    write(&f.source, "server.properties", b"level-name=Hills")?;
    write(&f.target, "server.properties", b"level-name=client")?;
    assert!(f.read().is_err());
    assert!(f.apply(review).is_err());
    assert!(!f.target.child("world")?.exists());
    assert!(!f.target.child("client")?.exists());
    Ok(())
}

#[test]
fn reviewed_files_cannot_be_substituted_or_silently_added() -> Result<()> {
    for change in ["previous", "current", "new-member", "new-mod"] {
        let f = Fixture::new(true, false)?;
        level(&f.source, "world", "1.21.1")?;
        write(&f.source, "world/region/r.mca", b"source")?;
        level(&f.target, "world", "1.21.1")?;
        write(&f.target, "world/region/r.mca", b"before")?;
        write(&f.source, "config/added.json", b"{}")?;
        fabric(&f.source, "extra.jar", "extra", "*", "1")?;
        let mut r = f.read()?;
        group(&mut r, Group::ReplaceWorlds).select_all(true);
        group(&mut r, Group::Mods).select_all(true);
        let path = "world/region/r.mca";
        match change {
            "previous" => write(&f.source, path, b"edited")?,
            "current" => write(&f.target, path, b"edited")?,
            "new-member" => write(&f.target, "world/region/surprise.mca", b"added")?,
            _ => fabric(&f.target, "other.jar", "extra", "*", "2")?,
        };
        assert!(f.apply(r).is_err(), "{change}");
        assert_eq!(
            fs::read(f.target.child(path)?)?,
            if change == "current" {
                b"edited"
            } else {
                b"before"
            }
        );
        for path in ["config/added.json", "mods/extra.jar", "backups"] {
            assert!(!f.target.child(path)?.exists(), "{change}: {path}");
        }
        assert!(!transaction::needs_recovery(&f.target)?);
    }
    Ok(())
}

#[test]
fn running_game_and_concurrent_backup_are_never_disturbed() -> Result<()> {
    let f = Fixture::new(true, false)?;
    level(&f.source, "world", "1.21.1")?;
    let world = f.source.dir("world")?;
    let original = world.guard("session.lock")?;
    assert!(f.read().is_err());
    drop(original);
    let plan = f.read()?;
    let lock = f.target.guard(".minecraft-core-runtime.lock")?;
    assert!(f.apply(plan).is_err());
    drop(lock);
    let plan = f.read()?;
    let backup = f.target.guard(".minecraft-core-backup.lock")?;
    assert!(f.apply(plan).is_err());
    drop(backup);
    let plan = f.read()?;
    let other = world.guard("session.lock")?;
    assert!(f.apply(plan).is_err());
    assert!(!f.target.child("world")?.exists());
    drop(other);
    f.apply(f.read()?)?;
    assert!(f.target.child("world/level.dat")?.is_file());
    assert!(!f.target.child("world/session.lock")?.exists());
    Ok(())
}

#[test]
fn cancelled_or_empty_reviews_produce_no_files_and_space_accounts_for_recovery() -> Result<()> {
    let f = Fixture::new(false, false)?;
    write(&f.source, "options.txt", b"new")?;
    let mut r = f.read()?;
    group(&mut r, Group::Player).select_all(false);
    assert!(f.apply(r).is_err());
    let r = f.read()?;
    let job = Job::default();
    job.cancel();
    assert!(r.apply(&f.hub, None, &job).is_err());
    assert!(Review::inspect(&f.hub, &f.item.id, None, f.source.path(), &job).is_err());
    assert!(!f.target.child("options.txt")?.exists());
    let small = Totals {
        files: 10,
        bytes: 2048,
        ..Default::default()
    };
    let replacing = Totals {
        originals: 1,
        saved: 4 << 20,
        ..small
    };
    assert!(small.fits(Some(small.required())));
    assert!(!replacing.fits(Some(small.required())));
    assert!(!replacing.fits(Some(replacing.required() - 1)));
    Ok(())
}

#[test]
#[cfg(windows)]
fn replacement_failure_rolls_back_earlier_additions_and_replacements() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new(false, false)?;
    for name in ["config/a.toml", "config/b.toml"] {
        write(&f.target, name, b"before")?;
        write(&f.source, name, b"after")?;
    }
    write(&f.source, "options.txt", b"new")?;
    let mut r = f.read()?;
    group(&mut r, Group::Replacements).select_all(true);
    // Another application permits reads, but blocks the second rename.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2)
        .open(f.target.child("config/b.toml")?)?;
    let result = f.apply(r);
    assert!(result.is_err());
    drop(held);
    for name in ["config/a.toml", "config/b.toml"] {
        assert_eq!(fs::read(f.target.child(name)?)?, b"before");
        assert_eq!(fs::read(f.source.child(name)?)?, b"after");
    }
    assert!(!f.target.child("options.txt")?.exists());
    assert!(!transaction::needs_recovery(&f.target)?);
    let mut retry = f.read()?;
    group(&mut retry, Group::Replacements).select_all(true);
    f.apply(retry)?;
    assert_eq!(fs::read(f.target.child("config/b.toml")?)?, b"after");
    Ok(())
}

#[test]
fn cancelling_after_staging_keeps_the_profile_and_original_intact() -> Result<()> {
    let f = Fixture::new(false, false)?;
    let job = Job::default();
    write(&f.target, "options.txt", b"current")?;
    write(&f.source, "options.txt", b"previous")?;
    let current = storage::sha256(&f.target.child("options.txt")?)?;
    let previous = storage::sha256(&f.source.child("options.txt")?)?;
    let old = Addition::Download {
        root: &f.target,
        name: "options.txt",
        bytes: 7,
        hash: &current,
    };
    let incoming = Addition::Download {
        root: &f.source,
        name: "options.txt",
        bytes: 8,
        hash: &previous,
    };
    let mut batch = Batch::start(&f.target)?;
    batch.import_files(
        &[("backups/Before import/options.txt", old)],
        &[("options.txt", &current, Some(incoming))],
        &job,
    )?;
    assert!(job.request_cancel());
    assert!(batch.commit_final(&job, "Finishing import").is_err());
    assert_eq!(fs::read(f.target.child("options.txt")?)?, b"current");
    assert_eq!(fs::read(f.source.child("options.txt")?)?, b"previous");
    assert!(!f.target.child("backups")?.exists());
    assert!(!transaction::needs_recovery(&f.target)?);
    Ok(())
}

#[test]
fn hard_linked_content_does_not_extend_the_import_to_other_folders() -> Result<()> {
    let f = Fixture::new(false, false)?;
    write(&f.source, "options.txt", b"would be copied")?;
    let private = f._tmp.path().join("unrelated.txt");
    fs::write(&private, b"not a game file")?;
    fs::hard_link(&private, f.source.dir("config")?.child("shared.json")?)?;
    assert!(f.read().is_err());
    assert!(!f.target.child("options.txt")?.exists());
    assert_eq!(fs::read(&private)?, b"not a game file");
    Ok(())
}
