use super::*;

#[test]
fn unchanged_restore_files_bypass_writes_and_remain_part_of_the_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = Root::open(tmp.path())?;
    let live = dir.dir("live")?;
    let from = dir.dir("extracted")?;
    let job = Job::default();
    let names: Vec<_> = (0..40).map(|i| format!("item-{i}")).collect();
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    for name in &paths {
        fs::write(live.child(name)?, name)?;
        fs::write(from.child(name)?, name)?;
    }

    // An identical selection must need no write slots, even temporarily.
    let mut batch = Batch::start(&live)?;
    let blocked = batch.temp.path().join("0.new");
    fs::create_dir(&blocked)?;
    batch.restore_copies(&from, &paths, &job)?;
    assert_eq!(batch.unchanged.len(), names.len());
    assert!(batch.journal.entries.is_empty());
    assert!(batch.put("ITEM-30", b"alias").is_err());
    fs::remove_dir(blocked)?;
    batch.put("receipt.json", b"new")?;
    fs::write(live.child("item-17")?, b"changed")?;
    assert!(batch.commit(&job).is_err());
    assert_eq!(fs::read(live.child("item-17")?)?, b"changed");
    assert!(!live.child("receipt.json")?.exists());

    // One same-length edit and one missing file must still be restored.
    fs::remove_file(live.child("item-31")?)?;
    let mut batch = Batch::start(&live)?;
    batch.restore_copies(&from, &paths, &job)?;
    assert_eq!(batch.unchanged.len(), names.len() - 2);
    assert_eq!(batch.journal.entries.len(), 2);
    assert_eq!(batch.journal.entries[0].path, "item-17");
    assert_eq!(batch.journal.entries[1].path, "item-31");
    batch.commit(&job)?;
    for name in &paths {
        assert_eq!(fs::read(live.child(name)?)?, name.as_bytes());
    }
    Ok(())
}

#[test]
fn restore_preparation_never_replaces_an_occupied_slot_or_commits_a_partial_set() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let live = root.dir("live")?;
    let from = root.dir("extracted")?;
    let names: Vec<_> = (0..32).map(|i| format!("item-{i}")).collect();
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    for name in &paths {
        fs::write(live.child(name)?, b"live")?;
        fs::write(from.child(name)?, b"next")?;
    }
    for mode in ["occupied", "cancel", "edited", "publish"] {
        let job = Job::default();
        let mut batch = Batch::start(&live)?;
        batch.put("settings", b"first")?;
        if mode == "occupied" {
            let slot = batch.temp.path().join("17.new");
            fs::write(&slot, b"unexpected")?;
            assert!(batch.restore_copies(&from, &paths, &job).is_err());
            assert_eq!(fs::read(slot)?, b"unexpected");
            assert_eq!(batch.journal.entries.len(), 1);
        } else {
            batch.restore_copies(&from, &paths, &job)?;
            assert_eq!(batch.journal.entries.len(), 33);
            assert!(batch.additions.is_empty());
            if mode == "cancel" {
                job.cancel();
            } else if mode == "edited" {
                fs::write(live.child("item-31")?, b"user")?;
            }
            assert_eq!(batch.commit(&job).is_ok(), mode == "publish");
        }
        for name in &paths {
            let expected = match mode {
                "edited" if *name == "item-31" => b"user",
                "publish" => b"next",
                _ => b"live",
            };
            assert_eq!(fs::read(live.child(name)?)?, expected);
        }
        assert_eq!(live.child("settings")?.exists(), mode == "publish");
        assert!(!needs_recovery(&live)?);
    }
    Ok(())
}

#[test]
fn restore_scan_rejects_missing_input_reserved_paths_and_ambiguous_names() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = Root::open(tmp.path())?;
    let live = dir.dir("live")?;
    let from = dir.dir("extracted")?;
    for name in ["a", "A", ".minecraft-core-write.lock"] {
        fs::write(from.child(name)?, b"value")?;
    }
    fs::write(live.child("a")?, b"value")?;
    for paths in [
        ["a", "missing"],
        ["a", "A"],
        ["a", ".minecraft-core-write.lock"],
        ["a", "../escape"],
    ] {
        let mut batch = Batch::start(&live)?;
        assert!(
            batch
                .restore_copies(&from, &paths, &Job::default())
                .is_err()
        );
    }
    let cancelled = Job::default();
    cancelled.cancel();
    let mut batch = Batch::start(&live)?;
    assert!(batch.restore_copies(&from, &["a"], &cancelled).is_err());
    assert_eq!(fs::read(live.child("a")?)?, b"value");
    assert!(!needs_recovery(&live)?);
    Ok(())
}

#[test]
fn shared_download_handoff_rechecks_both_sides_before_publication() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let name = "mods/example.jar";
    let dest = root.dir("mods")?.child("example.jar")?;
    fs::write(&dest, b"mine")?;
    let before = sha256(&dest)?;
    for mode in ["before", "after", "cancel", "missing", "ok"] {
        fs::write(&dest, b"mine")?;
        let mut batch = Batch::start(&root)?;
        let dir = batch.download_workspace()?;
        let ready = dir.path().join("download");
        fs::write(&ready, b"next")?;
        let digest = sha256(&ready)?;
        if mode == "before" {
            fs::write(&dest, b"user")?;
            assert!(
                batch
                    .adopt_download(name, &ready, Some(&before), &digest)
                    .is_err()
            );
            assert_eq!(fs::read(&dest)?, b"user");
            continue;
        }
        batch.adopt_download(name, &ready, Some(&before), &digest)?;
        assert!(!ready.exists());
        dir.close()?;
        batch.put("receipt.json", b"new state")?;
        let job = Job::default();
        match mode {
            "after" => fs::write(&dest, b"user")?,
            "cancel" => job.cancel(),
            "missing" => fs::remove_file(batch.temp.path().join("0.new"))?,
            _ => {}
        }
        assert_eq!(batch.commit(&job).is_ok(), mode == "ok", "{mode}");
        assert_eq!(
            fs::read(&dest)?,
            match mode {
                "after" => b"user",
                "ok" => b"next",
                _ => b"mine",
            }
        );
        assert_eq!(root.child("receipt.json")?.exists(), mode == "ok");
        assert!(!needs_recovery(&root)?);
    }
    Ok(())
}

fn interrupted(committed: bool) -> Result<(tempfile::TempDir, Root, Root)> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let stage = root.dir(TRANSACTION)?;
    let mut entries = vec![];
    for (i, name) in ["options.txt", "config/settings.toml"]
        .into_iter()
        .enumerate()
    {
        let dest = root.child(name)?;
        let original = stage.child(&format!("{i}.old"))?;
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::write(&dest, format!("replacement {i}"))?;
        fs::write(&original, format!("original {i}"))?;
        entries.push(Entry {
            path: name.into(),
            before: Some(sha256(&original)?),
            after: Some(sha256(&dest)?),
            files: Default::default(),
        });
    }
    write_json(
        &stage.child("journal.json")?,
        &Journal {
            version: 1,
            entries,
        },
    )?;
    if committed {
        fs::write(stage.child("committed")?, "1")?;
    }
    Ok((tmp, root, stage))
}

#[test]
fn recovery_checks_every_live_file_before_reversing_any_changes() -> Result<()> {
    let (_tmp, root, stage) = interrupted(false)?;
    fs::write(root.child("options.txt")?, "my newer work")?;
    assert!(recover(&root).is_err());
    assert_eq!(
        fs::read_to_string(root.child("options.txt")?)?,
        "my newer work"
    );
    assert_eq!(
        fs::read_to_string(root.child("config/settings.toml")?)?,
        "replacement 1"
    );
    assert_eq!(fs::read_to_string(stage.child("1.old")?)?, "original 1");
    assert!(!stage.child("1.new")?.exists());
    Ok(())
}

#[test]
fn recovery_keeps_all_evidence_if_a_copy_changed_or_an_extra_file_appeared() -> Result<()> {
    for committed in [true, false] {
        for (name, bytes) in [
            ("1.old", "changed"),
            ("notes", "extra"),
            ("0.new", "mismatch"),
        ] {
            let (_tmp, root, stage) = interrupted(committed)?;
            fs::write(stage.child(name)?, bytes)?;
            assert!(recover(&root).is_err());
            assert_eq!(fs::read_to_string(stage.child(name)?)?, bytes);
            assert_eq!(fs::read_to_string(stage.child("0.old")?)?, "original 0");
            assert_eq!(
                fs::read_to_string(root.child("config/settings.toml")?)?,
                "replacement 1"
            );
            assert_eq!(
                fs::read_to_string(root.child("options.txt")?)?,
                "replacement 0"
            );
        }
    }
    Ok(())
}

#[test]
fn recovery_can_resume_a_partly_completed_rollback_or_cleanup() -> Result<()> {
    for committed in [false, true] {
        let (_tmp, root, stage) = interrupted(committed)?;
        if committed {
            fs::remove_file(stage.child("0.old")?)?;
        } else {
            move_new(&root.child("config/settings.toml")?, &stage.child("1.new")?)?;
            move_new(&stage.child("1.old")?, &root.child("config/settings.toml")?)?;
            move_new(&root.child("options.txt")?, &stage.child("0.new")?)?;
        }
        recover(&root)?;
        assert!(!needs_recovery(&root)?);
        let expected = if committed { "replacement" } else { "original" };
        for (i, name) in ["options.txt", "config/settings.toml"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                fs::read_to_string(root.child(name)?)?,
                format!("{expected} {i}")
            );
        }
    }
    Ok(())
}

fn many() -> Result<Vec<(String, crate::archive::Member)>> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(tempfile::tempfile()?);
    for i in 0..40 {
        zip.start_file(
            format!("config/{}/file-{i}", i % 4),
            zip::write::SimpleFileOptions::default(),
        )?;
        write!(zip, "{i}")?;
    }
    crate::archive::snapshot(zip.finish()?, &Job::default())
}

#[test]
fn failed_receipt_rolls_back_all_parallel_additions_and_earlier_replacements() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    fs::write(root.child("config.toml")?, "original")?;
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();
    let mut batch = Batch::start(&root)?;
    let job = Job::default();
    batch.put("config.toml", b"new")?;
    batch.add_members(&files, &job)?;
    batch.put("receipt.json", b"saved")?;
    fs::remove_file(
        batch
            .temp
            .path()
            .join(format!("{}.new", batch.journal.entries.len() - 1)),
    )?;
    assert!(batch.commit(&job).is_err());
    for (path, _) in files {
        assert!(!root.child(path)?.exists());
    }
    assert!(!root.child("receipt.json")?.exists());
    assert_eq!(fs::read(root.child("config.toml")?)?, b"original");
    assert!(!needs_recovery(&root)?);
    Ok(())
}

#[test]
fn bulk_cancellation_or_a_new_destination_does_not_publish_any_member() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();
    let first = files[0].0;
    let mut batch = Batch::start(&root)?;
    let job = Job::default();
    batch.add_members(&files, &job)?;
    job.cancel();
    assert!(batch.commit(&job).is_err());
    assert!(!root.child(first)?.exists());
    let mut batch = Batch::start(&root)?;
    let job = Job::default();
    batch.add_members(&files, &job)?;
    let (name, _) = *files.last().unwrap();
    root.dir(name.rsplit_once('/').unwrap().0)?;
    fs::write(root.child(name)?, b"external")?;
    assert!(batch.commit(&job).is_err());
    assert!(!root.child(first)?.exists());
    assert_eq!(fs::read(root.child(name)?)?, b"external");
    assert!(!needs_recovery(&root)?);
    Ok(())
}

#[test]
fn parallel_additions_are_complete_before_server_validation_and_restore_on_failure() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();
    fs::write(root.child("config.toml")?, b"original")?;
    let mut batch = Batch::start(&root)?;
    let job = Job::default();
    batch.add_members(&files, &job)?;
    batch.put("config.toml", b"new")?;
    let error = batch
        .publish(&job, true, |candidate, lease| -> Result<()> {
            for (index, (name, _)) in files.iter().enumerate() {
                assert_eq!(
                    fs::read_to_string(candidate.child(name)?)?,
                    index.to_string()
                );
            }
            if lease.is_some() {
                bail!("Simulated boot error")
            }
            Ok(())
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("Simulated boot error"));
    assert!(!root.child(files[0].0)?.exists());
    assert_eq!(fs::read(root.child("config.toml")?)?, b"original");
    assert!(!needs_recovery(&root)?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_fresh_pack_folder_uses_one_atomic_move_but_an_existing_folder_is_merged_per_file() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();
    let job = Job::default();
    let mut batch = Batch::start(&root)?;
    batch.add_members(&files, &job)?;
    assert_eq!(
        batch.journal.entries.len(),
        1,
        "Every new file had its own move"
    );
    assert_eq!(batch.journal.entries[0].path, "config");
    drop(batch);
    fs::write(root.dir("config")?.child("personal.ini")?, b"keep")?;
    let mut batch = Batch::start(&root)?;
    batch.add_members(&files, &job)?;
    assert_eq!(batch.journal.entries.len(), files.len());
    batch.commit(&job)?;
    assert_eq!(fs::read(root.child("config/personal.ini")?)?, b"keep");
    Ok(())
}

#[cfg(windows)]
#[test]
fn pending_pack_folder_recovery_rejects_user_edits_and_unknown_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();
    let job = Job::default();
    let mut batch = Batch::start(&root)?;
    batch.add_members(&files, &job)?;
    let stage = root.child(TRANSACTION)?;
    write_json(&batch.temp.path().join("journal.json"), &batch.journal)?;
    fs::rename(batch.temp.path(), &stage)?;
    drop(batch);
    fs::rename(stage.join("0.new"), root.child("config")?)?;
    let firsthand = root.child(files[0].0)?;
    fs::write(&firsthand, "x")?;
    assert!(recover(&root).is_err());
    assert_eq!(fs::read(&firsthand)?, b"x");
    fs::write(&firsthand, "0")?;
    let extra = root.child("config/personal.ini")?;
    fs::write(&extra, b"keep")?;
    assert!(recover(&root).is_err());
    assert!(firsthand.exists());
    assert_eq!(fs::read(&extra)?, b"keep");
    fs::remove_file(extra)?;
    recover(&root)?;
    assert!(!root.child("config")?.exists());
    assert!(!needs_recovery(&root)?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn interrupted_folder_cleanup_allows_only_known_remaining_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();
    let job = Job::default();
    let mut batch = Batch::start(&root)?;
    batch.add_members(&files, &job)?;
    let stage = root.child(TRANSACTION)?;
    write_json(&batch.temp.path().join("journal.json"), &batch.journal)?;
    fs::rename(batch.temp.path(), &stage)?;
    drop(batch);
    let folder = Root::open(&stage.join("0.new"))?;
    fs::remove_file(folder.child("0/file-0")?)?;
    let unknown = folder.child("personal.txt")?;
    fs::write(&unknown, "mine")?;
    assert!(recover(&root).is_err());
    assert_eq!(fs::read(&unknown)?, b"mine");
    assert!(folder.child("1/file-1")?.is_file());
    fs::remove_file(unknown)?;
    recover(&root)?;
    assert!(!needs_recovery(&root)?);
    assert!(!root.child("config")?.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn committed_group_recovery_keeps_the_entire_live_tree() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();
    let job = Job::default();
    let mut batch = Batch::start(&root)?;
    batch.add_members(&files, &job)?;
    let stage = root.child(TRANSACTION)?;
    write_json(&batch.temp.path().join("journal.json"), &batch.journal)?;
    fs::rename(batch.temp.path(), &stage)?;
    drop(batch);
    fs::rename(stage.join("0.new"), root.child("config")?)?;
    fs::write(stage.join("committed"), b"1")?;
    let later = root.child("config/3/file-39")?;
    fs::remove_file(&later)?;
    assert!(recover(&root).is_err());
    fs::write(&later, "39")?;
    recover(&root)?;
    assert!(!needs_recovery(&root)?);
    for (name, file) in files {
        assert_eq!(sha256(&root.child(name)?)?, file.hash);
    }
    Ok(())
}

#[test]
fn reviewed_downloads_and_overrides_share_one_verified_publication() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let incoming = tempfile::tempdir()?;
    let from = Root::open(incoming.path())?;
    let staged = from.child("mod.jar")?;
    fs::write(&staged, b"original")?;
    let hash = sha256(&staged)?;
    let entries = many()?;
    let mut files: Vec<_> = entries
        .iter()
        .map(|(name, member)| (name.as_str(), Addition::Archive(member)))
        .collect();
    files.push((
        "config/download.jar",
        Addition::Download {
            root: &from,
            name: "mod.jar",
            bytes: 8,
            hash: &hash,
        },
    ));
    for bad in ["modified", "small", "original plus extra"] {
        fs::write(&staged, bad)?;
        let mut batch = Batch::start(&root)?;
        assert!(
            batch
                .add_members_with(&files, &Job::default(), |_, _| Ok(()))
                .is_err()
        );
        drop(batch);
        assert!(!root.child("config")?.exists());
        assert!(!needs_recovery(&root)?);
    }
    fs::write(&staged, b"original")?;
    let mut batch = Batch::start(&root)?;
    let job = Job::default();
    batch.add_members_with(&files, &job, |_, _| Ok(()))?;
    if cfg!(windows) {
        assert_eq!(batch.journal.entries.len(), 1);
        assert_eq!(batch.journal.entries[0].files.len(), files.len());
    }
    fs::write(&staged, b"changed after staging")?;
    batch.commit(&job)?;
    assert_eq!(fs::read(root.child("config/download.jar")?)?, b"original");
    assert_eq!(fs::read(root.child("config/1/file-1")?)?, b"1");
    Ok(())
}

#[test]
fn pack_setup_holds_the_runtime_lease_and_never_publishes_partial_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    assert!(Batch::live(&root)?.runtime_root().is_err());
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), Addition::Archive(file)))
        .collect();
    let mut batch = Batch::start(&root)?;
    let result: Result<()> = batch.add_members_with(&files, &Job::default(), |held, _| {
        assert_eq!(held.runtime_root()?.path(), root.path());
        assert!(root.guard(".minecraft-core-runtime.lock").is_err());
        assert!(!root.child("config")?.try_exists()?);
        anyhow::bail!("loader unavailable")
    });
    assert_eq!(result.unwrap_err().to_string(), "loader unavailable");
    drop(batch);
    assert!(!root.child("config")?.try_exists()?);
    assert!(!needs_recovery(&root)?);
    let _again = Batch::start(&root)?;
    Ok(())
}
