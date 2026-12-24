use anyhow::Result;
use minecraft_core::{
    archive,
    backup::{self, Backup, Retention, Scope},
    job::Job,
    storage::Root,
    transaction::{Batch, recover},
};
use std::{fs, io::Write, path::Path};
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

fn zip(path: &Path, data: &[(&str, &[u8])]) -> Result<()> {
    let mut w = ZipWriter::new(fs::File::create(path)?);
    for (name, bytes) in data {
        w.start_file(*name, SimpleFileOptions::default())?;
        w.write_all(bytes)?;
    }
    w.finish()?;
    Ok(())
}

#[test]
fn mutations_serialize_and_recheck_inputs_before_publish() -> Result<()> {
    let d = tempdir()?;
    let r = Root::open(d.path())?;
    fs::write(r.child("config.txt")?, b"one")?;
    let mut batch = Batch::start(&r)?;
    assert!(Batch::start(&r).is_err());
    batch.put("config.txt", b"two")?;
    batch.put("mods/first.jar", b"jar")?;
    assert!(batch.put("Mods/FIRST.jar", b"other").is_err());
    fs::write(r.child("config.txt")?, b"manual")?;
    assert!(batch.commit(&Job::default()).is_err());
    assert_eq!(fs::read(r.child("config.txt")?)?, b"manual");
    assert!(!r.child("mods/first.jar")?.exists());
    let mut batch = Batch::start(&r)?;
    batch.remove("config.txt")?;
    batch.put("mods/first.jar", b"jar")?;
    batch.commit(&Job::default())?;
    assert!(!r.child("config.txt")?.exists());
    assert_eq!(fs::read(r.child("mods/first.jar")?)?, b"jar");
    Ok(())
}

#[test]
fn cancelled_mutation_publishes_nothing() -> Result<()> {
    let d = tempdir()?;
    let r = Root::open(d.path())?;
    let mut batch = Batch::start(&r)?;
    batch.put("added", b"no")?;
    let job = Job::default();
    job.cancel();
    assert!(batch.commit(&job).is_err());
    assert!(!r.child("added")?.exists());
    assert!(Batch::start(&r).is_ok());
    Ok(())
}

#[test]
fn interruption_after_one_rename_restores_only_verifiable_original_bytes() -> Result<()> {
    let d = tempdir()?;
    let r = Root::open(d.path())?;
    let journal = r.dir(".minecraft-core-transaction")?;
    fs::write(journal.child("0.old")?, b"abc")?;
    fs::write(journal.child("journal.json")?,br#"{"version":1,"entries":[{"path":"config.txt","before":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad","after":null}]}"#)?;
    assert!(Batch::start(&r).is_err());
    fs::write(r.child("config.txt")?, b"other")?;
    assert!(recover(&r).is_err());
    assert_eq!(fs::read(r.child("config.txt")?)?, b"other");
    fs::remove_file(r.child("config.txt")?)?;
    recover(&r)?;
    assert_eq!(fs::read(r.child("config.txt")?)?, b"abc");
    assert!(Batch::start(&r).is_ok());
    Ok(())
}

#[test]
fn extraction_rejects_unsafe_or_colliding_entries_before_writing() -> Result<()> {
    for bad in [
        "../escape",
        "World/level.dat",
        "folder/aux.log",
        "C:/a",
        "./script",
        r"dir\file",
    ] {
        let d = tempdir()?;
        let z = d.path().join("pack.zip");
        zip(&z, &[("world/level.dat", b"a"), (bad, b"x")])?;
        let out = Root::create(&d.path().join("out"))?;
        assert!(
            archive::extract(&z, &out, &Job::default()).is_err(),
            "{bad}"
        );
        assert_eq!(fs::read_dir(out.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn a_full_restore_never_enables_direct_downloads_by_itself() -> Result<()> {
    use minecraft_core::profile::{SERVER_CONFIG, Server};
    for (prior, live) in [
        (Some(true), false),
        (None, false),
        (Some(false), true),
        (Some(true), true),
    ] {
        let tmp = tempdir()?;
        let r = Root::open(tmp.path())?;
        let file = r.child(SERVER_CONFIG)?;
        let mut old = serde_json::json!({"version":"1.21.1","maxRam":5,"extraSetting":"keep"});
        if let Some(allowed) = prior {
            old["allowServerDownloads"] = allowed.into();
        }
        minecraft_core::storage::write_json(&file, &old)?;
        fs::write(r.child("server.properties")?, b"motd=original\n")?;
        let job = Job::default();
        let point = backup::create(&r, Scope::Full, "manual", &job)?;
        let mut current = Server::load(&r)?;
        current.allow_server_downloads = live;
        current.max_ram = 8;
        current.save(&r)?;
        let original =
            minecraft_core::storage::sha256(&r.child(&format!("backups/{}", point.name))?)?;
        backup::restore(&r, &point.name, Scope::Full, &job)?;
        let restored = Server::load(&r)?;
        assert_eq!(restored.max_ram, 5);
        assert_eq!(restored.extra["extraSetting"], "keep");
        assert_eq!(
            restored.allow_server_downloads,
            live && prior.unwrap_or(true)
        );
        assert_eq!(
            minecraft_core::storage::sha256(&r.child(&format!("backups/{}", point.name))?)?,
            original
        );
    }
    Ok(())
}

#[test]
fn a_full_restore_when_settings_are_lost_requires_new_download_permission() -> Result<()> {
    use minecraft_core::profile::{SERVER_CONFIG, Server};
    for damaged in [false, true] {
        let tmp = tempdir()?;
        let root = Root::open(tmp.path())?;
        let file = root.child(SERVER_CONFIG)?;
        fs::write(
            &file,
            br#"{"version":"1.21.1","allowServerDownloads":true,"maxRam":5}"#,
        )?;
        fs::write(root.child("server.properties")?, b"motd=original\n")?;
        let job = Job::default();
        let point = backup::create(&root, Scope::Full, "manual", &job)?;
        if damaged {
            fs::write(&file, b"{")?;
        } else {
            fs::remove_file(&file)?;
        }
        assert!(!Server::load(&root)?.allow_server_downloads);
        backup::restore(&root, &point.name, Scope::Full, &job)?;
        let restored = Server::load(&root)?;
        assert_eq!(restored.max_ram, 5);
        assert!(!restored.allow_server_downloads);
    }
    Ok(())
}

#[test]
fn world_restore_removes_later_regions_preserves_configuration_and_backup_history() -> Result<()> {
    let d = tempdir()?;
    let r = Root::open(d.path())?;
    r.dir("custom/region")?;
    fs::write(r.child("server.properties")?, b"level-name=custom\n")?;
    fs::write(r.child("custom/region/first.mca")?, b"original")?;
    let j = Job::default();
    let b = backup::create(&r, Scope::World, "manual", &j)?;
    assert!(b.size > 0);
    backup::rename(&r, &b.name, "Sunday")?;
    assert_eq!(backup::list(&r)?[0].name, "Sunday.zip");
    fs::write(r.child("custom/region/first.mca")?, b"changed")?;
    fs::write(r.child("custom/region/second.mca")?, b"new")?;
    fs::write(
        r.child("server.properties")?,
        b"level-name=custom\nmotd=keep",
    )?;
    let prior = backup::restore(&r, "Sunday.zip", Scope::World, &j)?.unwrap();
    assert_eq!(fs::read(r.child("custom/region/first.mca")?)?, b"original");
    assert!(!r.child("custom/region/second.mca")?.exists());
    assert_eq!(
        fs::read(r.child("server.properties")?)?,
        b"level-name=custom\nmotd=keep"
    );
    assert_eq!(backup::list(&r)?.len(), 2);
    assert!(backup::delete(&r, "../server.properties").is_err());
    backup::delete(&r, &prior.name)?;
    assert_eq!(backup::list(&r)?.len(), 1);
    Ok(())
}

#[test]
fn managed_full_restore_and_injected_archive_paths_fail_before_content_changes() -> Result<()> {
    let d = tempdir()?;
    let r = Root::open(d.path())?;
    let backups = r.dir("backups")?;
    fs::write(r.child("server.properties")?, b"safe")?;
    zip(
        &backups.child("bad.zip")?,
        &[("server.properties", b"replace"), ("../evil", b"no")],
    )?;
    assert!(backup::restore(&r, "bad.zip", Scope::Full, &Job::default()).is_err());
    r.dir(".minecraft-core-state")?;
    fs::write(r.child(".minecraft-core-state/modpack.json")?, b"{}")?;
    zip(
        &backups.child("ok.zip")?,
        &[("server.properties", b"replace")],
    )?;
    assert!(backup::restore(&r, "ok.zip", Scope::Full, &Job::default()).is_err());
    assert_eq!(fs::read(r.child("server.properties")?)?, b"safe");
    Ok(())
}

#[test]
fn retention_protects_manual_restore_points_and_minimum_recent_automatic_copies() -> Result<()> {
    let items = (1..=6)
        .map(|n| Backup {
            revision: String::new(),
            name: format!("{n}.zip"),
            scope: Scope::World,
            size: 100,
            timestamp: n,
            automatic: n > 2,
            trigger: match n {
                1 => "pre-update",
                2 => "manual",
                _ => "auto",
            }
            .into(),
        })
        .collect::<Vec<_>>();
    let policy = Retention {
        max_size: Some(200),
        min_keep: 2,
        ..Default::default()
    };
    assert_eq!(policy.preview(&items, 12)?, ["3.zip", "4.zip"]);
    let strict = Retention {
        max_count: Some(1),
        min_keep: 2,
        ..Default::default()
    };
    assert_eq!(strict.preview(&items, 12)?, ["3.zip", "4.zip"]);
    assert!(
        Retention {
            max_count: Some(0),
            ..Default::default()
        }
        .preview(&items, 12)
        .is_err()
    );
    Ok(())
}

#[test]
fn backup_export_and_batch_delete_do_not_overwrite_or_partially_delete() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    fs::write(root.dir("world")?.child("level.dat")?, b"world")?;
    let job = Job::default();
    let one = backup::create(&root, Scope::World, "manual", &job)?;
    let two = backup::create(&root, Scope::World, "auto", &job)?;
    let copy = tmp.path().join("export.zip");
    backup::export(&root, &one.name, &copy, &job)?;
    assert_eq!(
        fs::read(&copy)?,
        fs::read(root.child(&format!("backups/{}", one.name))?)?
    );
    assert!(backup::export(&root, &two.name, &copy, &job).is_err());
    assert!(backup::delete_group(&root, &[one.name.clone(), "gone.zip".into()], &job).is_err());
    assert_eq!(backup::list(&root)?.len(), 2);
    backup::delete_group(&root, &[one.name, two.name], &job)?;
    assert!(backup::list(&root)?.is_empty());
    assert!(copy.is_file());
    Ok(())
}

#[test]
fn read_only_settings_cannot_be_replaced_or_deleted_by_a_transaction() -> Result<()> {
    let d = tempdir()?;
    let root = Root::open(d.path())?;
    let file = root.child(".minecraft-core.json")?;
    fs::write(&file, b"original")?;
    let initial = file.metadata()?.permissions();
    let mut locked = initial.clone();
    locked.set_readonly(true);
    for delete in [false, true] {
        let mut batch = Batch::start(&root)?;
        batch.put("server.properties", b"motd=test")?;
        if delete {
            batch.remove(".minecraft-core.json")?;
        } else {
            batch.put(".minecraft-core.json", b"new")?;
        }
        fs::set_permissions(&file, locked.clone())?;
        let result = batch.commit(&Job::default());
        let untouched = file.try_exists()?
            && fs::read(&file)? == b"original"
            && file.metadata()?.permissions().readonly();
        if file.try_exists()? {
            fs::set_permissions(&file, initial.clone())?;
        }
        assert!(
            result.is_err() && untouched,
            "read-only configuration was replaced"
        );
        assert!(!root.child("server.properties")?.exists());
        assert!(!minecraft_core::transaction::needs_recovery(&root)?);
    }
    Ok(())
}

#[test]
fn a_no_op_input_changed_before_commit_invalidates_the_rest_of_the_batch() -> Result<()> {
    let d = tempdir()?;
    let root = Root::open(d.path())?;
    let base = root.child("same.txt")?;
    fs::write(&base, b"old")?;
    let mut batch = Batch::start(&root)?;
    batch.put("same.txt", b"old")?;
    batch.put("other.txt", b"update")?;
    fs::write(&base, b"modified")?;
    assert!(batch.commit(&Job::default()).is_err());
    assert_eq!(fs::read(&base)?, b"modified");
    assert!(!root.child("other.txt")?.exists());
    Ok(())
}
