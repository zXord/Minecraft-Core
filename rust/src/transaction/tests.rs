use super::*;

#[cfg(windows)]
mod pack_trees;

#[test]
fn staged_pack_edits_verify_every_file_keep_journal_order_and_abort_if_stale() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let live = base.dir("live")?;
    let incoming = base.dir("incoming")?;
    let names: Vec<_> = (0..72).map(|i| format!("file-{i}.jar")).collect();
    for name in &names {
        fs::write(live.child(name)?, b"before")?;
        fs::write(incoming.child(name)?, b"after")?;
    }
    let before = sha256(&live.child(&names[0])?)?;
    let after = sha256(&incoming.child(&names[0])?)?;
    let edits: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let source = (i % 3 != 0).then_some(Addition::Download {
                root: &incoming,
                name: path,
                bytes: 5,
                hash: &after,
            });
            (path.as_str(), before.as_str(), source)
        })
        .collect();
    let job = Job::default();
    fs::write(incoming.child(&names[71])?, b"other")?;
    ensure!(Batch::start(&live)?.stage_edits(&edits, &job).is_err());
    fs::write(incoming.child(&names[71])?, b"after")?;
    let mut batch = Batch::start(&live)?;
    batch.stage_edits(&edits, &job)?;
    for (i, entry) in batch.journal.entries.iter().enumerate() {
        assert_eq!(entry.path, names[i]);
    }
    fs::write(live.child(&names[65])?, b"edited")?;
    ensure!(batch.commit(&job).is_err());
    for (i, name) in names.iter().enumerate() {
        assert_eq!(
            fs::read(live.child(name)?)?,
            if i == 65 { b"edited" } else { b"before" }
        );
    }
    fs::write(live.child(&names[65])?, b"before")?;
    let mut batch = Batch::start(&live)?;
    batch.stage_edits(&edits, &job)?;
    batch.commit(&job)?;
    for (i, name) in names.iter().enumerate() {
        let path = live.child(name)?;
        if i % 3 == 0 {
            ensure!(!path.exists());
        } else {
            assert_eq!(fs::read(&path)?, b"after");
        }
    }
    Ok(())
}

#[test]
fn post_install_check_can_reject_a_whole_stopped_server_update() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    fs::write(root.child("original")?, b"old")?;
    fs::write(root.child("obsolete")?, b"keep")?;
    for cancel in [false, true] {
        let job = Job::observed();
        let mut batch = Batch::start(&root)?;
        batch.put("original", b"new")?;
        batch.remove("obsolete")?;
        batch.put("added", b"new")?;
        let result = batch.commit_checked(&job, |staged| {
            assert_eq!(fs::read(staged.child("original")?)?, b"new");
            assert!(!staged.child("obsolete")?.exists());
            assert!(staged.child("added")?.is_file());
            assert!(Batch::start(staged).is_err());
            if cancel {
                job.cancel();
                Ok(())
            } else {
                anyhow::bail!("invalid runtime")
            }
        });
        assert!(result.is_err());
        assert_eq!(fs::read(root.child("original")?)?, b"old");
        assert_eq!(fs::read(root.child("obsolete")?)?, b"keep");
        assert!(!root.child("added")?.exists());
        assert!(!needs_recovery(&root)?);
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_large_staged_tree_rechecks_the_last_member_and_refuses_unknown_folders() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let live = Root::open(temp.path())?;
    let stage = Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(live.path())?;
    let from = Root::open(stage.path())?;
    let world = from.dir("world/tiles")?;
    let names: Vec<_> = (0..1025).map(|i| format!("world/tiles/{i}.dat")).collect();
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    for i in 0..paths.len() {
        fs::write(world.child(&format!("{i}.dat"))?, i.to_string())?;
    }
    let job = Job::observed();
    let mut batch = Batch::start(&live)?;
    batch.restore_extracted(&stage, &paths, &job)?;
    let member = &batch.journal.entries[0];
    let tree = batch.temp.path().join("0.new");
    let last = tree.join("tiles/1024.dat");
    fs::write(&last, b"9999")?;
    assert!(member.observed(&tree, false, &job).is_err());
    fs::write(&last, b"1024")?;
    fs::create_dir(tree.join("unrelated"))?;
    assert!(member.observed(&tree, false, &job).is_err());
    fs::remove_dir(tree.join("unrelated"))?;
    fs::hard_link(&last, live.child("shared.dat")?)?;
    assert!(member.observed(&tree, false, &job).is_err());
    fs::remove_file(live.path().join("shared.dat"))?;
    let cancelled = Job::observed();
    cancelled.cancel();
    assert!(member.observed(&tree, false, &cancelled).is_err());
    assert!(!live.child("world")?.exists());
    batch.commit(&job)?;
    assert_eq!(fs::read(live.child("world/tiles/1024.dat")?)?, b"1024");
    assert!(!needs_recovery(&live)?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn private_restore_handles_a_longer_windows_prefix_on_the_stage_only() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let length = base.path().to_string_lossy().encode_utf16().count();
    if length >= 238 {
        return Ok(());
    }
    let live = base.dir(&"x".repeat(238 - length))?;
    let stage = Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(live.path())?;
    let from = Root::open(stage.path())?;
    let world = from.dir("world")?;
    let names: Vec<_> = (0..24).map(|i| format!("world/{i}.dat")).collect();
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    for i in 0..24 {
        fs::write(world.child(&format!("{i}.dat"))?, i.to_string())?;
    }
    let mut batch = Batch::start(&live)?;
    let job = Job::default();
    batch.restore_extracted(&stage, &paths, &job)?;
    batch.commit(&job)?;
    assert_eq!(fs::read(live.child("world/23.dat")?)?, b"23");
    Ok(())
}

#[cfg(windows)]
#[test]
fn private_restore_groups_only_complete_new_trees_and_preserves_rollback() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let live = Root::open(tmp.path())?;
    let job = Job::default();
    let names: Vec<_> = (0..48).map(|i| format!("world/data/{i}.dat")).collect();
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    fs::write(live.child("settings")?, b"original")?;
    for action in ["cancel", "interruption", "race", "extra", "success"] {
        let temp = Builder::new()
            .prefix(".minecraft-core-stage-")
            .tempdir_in(live.path())?;
        let from = Root::open(temp.path())?;
        from.dir("world/data")?;
        for p in &paths {
            fs::write(from.child(p)?, p)?;
        }
        if action == "extra" {
            fs::write(from.child("world/other")?, b"unreviewed")?;
        }
        let mut batch = Batch::start(&live)?;
        batch.put("settings", b"new")?;
        let stage = batch.restore_extracted(&temp, &paths, &job);
        if action == "extra" {
            assert!(
                stage.is_err(),
                "A folder must match the complete selection before journaling"
            );
            assert!(!live.child("world")?.exists());
            continue;
        }
        stage?;
        assert_eq!(batch.journal.entries.len(), 2);
        assert_eq!(batch.journal.entries[1].files.len(), paths.len());
        assert!(!from.child("world")?.exists());
        assert!(!live.child("world")?.exists());
        let commit = Job::default();
        match action {
            "cancel" => commit.cancel(),
            "interruption" => {
                batch.put("receipt", b"new")?;
                fs::remove_file(batch.temp.path().join("2.new"))?;
            }
            "race" => fs::write(live.dir("world")?.child("my.dat")?, b"personal")?,
            _ => {}
        }
        assert_eq!(batch.commit(&commit).is_ok(), action == "success");
        assert!(!needs_recovery(&live)?);
        if action == "race" {
            assert_eq!(fs::read(live.child("world/my.dat")?)?, b"personal");
            assert!(!live.child("world/data")?.exists());
            fs::remove_file(live.child("world/my.dat")?)?;
            fs::remove_dir(live.child("world")?)?;
        }
        if action == "success" {
            assert_eq!(fs::read(live.child("settings")?)?, b"new");
            for p in &paths {
                assert_eq!(fs::read(live.child(p)?)?, p.as_bytes());
            }
        } else {
            assert_eq!(fs::read(live.child("settings")?)?, b"original");
            assert!(!live.child("world")?.exists());
        }
    }
    Ok(())
}

#[test]
fn private_restore_refuses_unrelated_staging_and_leaves_existing_folders_intact() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let live = Root::open(tmp.path())?;
    let job = Job::default();
    let names: Vec<_> = (0..24).map(|i| format!("world/{i}.dat")).collect();
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    let unrelated = Builder::new().prefix(".minecraft-core-stage-").tempdir()?;
    let other = Builder::new().prefix("other-").tempdir_in(live.path())?;
    let temp = Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(live.path())?;
    for source in [&unrelated, &other, &temp] {
        let from = Root::open(source.path())?;
        from.dir("world")?;
        for p in &paths {
            fs::write(from.child(p)?, p)?;
        }
        if source.path() != temp.path() {
            let mut batch = Batch::start(&live)?;
            assert!(batch.restore_extracted(source, &paths, &job).is_err());
            assert!(from.child(paths[0])?.is_file());
        }
    }
    let existing = live.dir("world")?;
    fs::write(existing.child("personal.dat")?, b"personal")?;
    fs::write(live.child(paths[0])?, paths[0])?;
    fs::write(live.child(paths[1])?, b"replaced")?;
    let mut batch = Batch::start(&live)?;
    batch.restore_extracted(&temp, &paths, &job)?;
    assert_eq!(batch.unchanged.len(), 1);
    assert_eq!(batch.journal.entries.len(), paths.len() - 1);
    assert!(batch.journal.entries.iter().all(|e| e.files.is_empty()));
    batch.commit(&job)?;
    assert_eq!(fs::read(existing.child("personal.dat")?)?, b"personal");
    for p in &paths {
        assert_eq!(fs::read(live.child(p)?)?, p.as_bytes());
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn interrupted_cleanup_recovers_only_the_approved_windows_archive() -> Result<()> {
    for (committed, replace) in [(false, false), (true, false), (true, true), (false, true)] {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let path = root.dir("backups")?.child("fixture.zip")?;
        fs::write(&path, b"old")?;
        let mut batch = Batch::live(&root)?;
        batch.remove_backup_zip("backups/fixture.zip")?;
        let dir = root.dir(TRANSACTION)?;
        let slot = dir.child("0.old")?;
        batch.journal.save(&dir.child("journal.json")?)?;
        fs::rename(&path, &slot)?;
        drop(batch);
        if committed {
            fs::write(dir.child("committed")?, b"1")?;
        }
        if replace {
            fs::rename(&slot, root.child("elsewhere")?)?;
            fs::write(&slot, b"new")?;
            assert!(recover(&root).is_err());
            assert_eq!(fs::read(&slot)?, b"new");
            assert_eq!(fs::read(root.child("elsewhere")?)?, b"old");
            assert!(!path.exists());
            continue;
        }
        recover(&root)?;
        assert!(!needs_recovery(&root)?);
        if committed {
            assert!(!path.exists());
        } else {
            assert_eq!(fs::read(&path)?, b"old");
        }
    }
    Ok(())
}

#[test]
fn restoring_an_absent_tree_publishes_only_new_files_in_parallel_and_rolls_back() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = Root::open(tmp.path())?;
    let live = dir.dir("live")?;
    let from = dir.dir("extracted")?;
    let names: Vec<_> = (0..96)
        .map(|i| format!("tiles/{}/{i}.bin", i / 24))
        .collect();
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    for name in &paths {
        from.dir(name.rsplit_once('/').unwrap().0)?;
        fs::write(from.child(name)?, name)?;
    }
    fs::write(live.child("settings")?, b"old")?;
    for fail in [true, false] {
        let job = Job::default();
        let mut batch = Batch::start(&live)?;
        batch.put("settings", b"new")?;
        batch.restore_copies(&from, &paths, &job)?;
        assert_eq!(batch.additions, 1..97);
        if fail {
            // A later failed move must roll all previous additions back.
            batch.put("receipt", b"expected")?;
            fs::remove_file(batch.temp.path().join("97.new"))?;
        }
        assert_eq!(batch.commit(&job).is_ok(), !fail);
        assert!(!needs_recovery(&live)?);
        assert_eq!(
            fs::read(live.child("settings")?)?,
            if fail { b"old" } else { b"new" }
        );
        for name in &paths {
            let dest = live.child(name)?;
            if fail {
                assert!(!dest.exists());
            } else {
                assert_eq!(fs::read(dest)?, name.as_bytes());
            }
        }
    }
    Ok(())
}

#[test]
fn recovery_journal_still_has_a_hard_limit_and_accepts_legacy_json() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("journal.json");
    fs::write(
        &path,
        b"\xef\xbb\xbf{\n  \"version\": 1,\n  \"entries\": []\n}",
    )?;
    assert_eq!(Journal::load(&path)?.version, 1);
    File::options()
        .write(true)
        .open(&path)?
        .set_len(Journal::LIMIT + 1)?;
    let error = Journal::load(&path)
        .err()
        .context("Accepted oversized journal")?;
    assert!(error.to_string().contains("File too large"), "{error}");
    Ok(())
}

#[test]
fn a_large_map_restore_can_save_and_reopen_its_recovery_journal() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("journal.json");
    let records = 130_352;
    let journal = Journal {
        version: 1,
        entries: (0..records)
            .map(|i| Entry {
                path: format!("maps/tiles/{}/{i}.gz", i / 125),
                before: Some(format!("{i:064x}")),
                after: Some(format!("{:064x}", i + 1)),
                files: Default::default(),
            })
            .collect(),
    };
    journal.save(&path)?;
    let size = path.metadata()?.len();
    assert!(size > crate::storage::JSON_LIMIT);
    assert!(read_json::<Journal>(&path).is_err());
    let loaded = Journal::load(&path)?;
    assert_eq!(loaded.version, journal.version);
    assert_eq!(loaded.entries.len(), records);
    for (a, b) in loaded.entries.iter().zip(&journal.entries) {
        assert_eq!(a.path, b.path);
        assert_eq!(a.before, b.before);
        assert_eq!(a.after, b.after);
    }
    println!("Reopened {records} journal records in {size} bytes");
    Ok(())
}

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

#[cfg(all(windows, feature = "desktop"))]
#[test]
fn fresh_imports_move_only_the_new_child_and_recover_without_touching_siblings() -> Result<()> {
    let entries = many()?;
    let job = Job::default();
    for child in ["backups/Before import Example", "saves/Summit"] {
        let parent = child.split_once('/').unwrap().0;
        let names = entries
            .iter()
            .map(|(path, _)| format!("{child}/{path}"))
            .collect::<Vec<_>>();
        let files = entries
            .iter()
            .zip(&names)
            .map(|((_, entry), name)| (name.as_str(), Addition::Archive(entry)))
            .collect::<Vec<_>>();
        for mode in ["commit", "interrupted", "committed"] {
            let temp = tempfile::tempdir()?;
            let root = Root::open(temp.path())?;
            let keep = root.dir(parent)?.child("unrelated.dat")?;
            fs::write(&keep, b"protected")?;
            let mut batch = Batch::start(&root)?;
            batch.import_files(&files, &[], &job)?;
            assert_eq!(batch.journal.entries.len(), 1);
            assert_eq!(batch.journal.entries[0].path, child);
            assert_eq!(batch.journal.entries[0].files.len(), files.len());
            batch.journal.validate_folders()?;
            if mode == "commit" {
                batch.commit(&job)?;
            } else {
                let stage = root.child(TRANSACTION)?;
                batch
                    .journal
                    .save(&batch.temp.path().join("journal.json"))?;
                fs::rename(batch.temp.path(), &stage)?;
                drop(batch);
                fs::rename(stage.join("0.new"), root.child(child)?)?;
                if mode == "committed" {
                    fs::write(stage.join("committed"), b"1")?;
                }
                let extra = root.child(&format!("{child}/new-user-file"))?;
                fs::write(&extra, b"unreviewed")?;
                assert!(recover(&root).is_err());
                assert_eq!(fs::read(&extra)?, b"unreviewed");
                fs::remove_file(extra)?;
                recover(&root)?;
            }
            assert!(!needs_recovery(&root)?);
            assert_eq!(fs::read(keep)?, b"protected");
            if mode == "interrupted" {
                assert!(!root.child(child)?.exists());
            } else {
                for (i, path) in names.iter().enumerate() {
                    assert_eq!(fs::read_to_string(root.child(path)?)?, i.to_string());
                }
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn nested_import_journals_reject_unexpected_directories_and_path_collisions() -> Result<()> {
    let members = folder::Members::from([("level.dat".into(), "ae".repeat(32))]);
    let mut journal = Journal {
        version: 2,
        entries: vec![Entry {
            path: "saves/Summit".into(),
            before: None,
            after: Some(folder::digest(&members)?),
            files: members,
        }],
    };
    journal.validate_folders()?;
    for name in [
        "SAVES",
        "saves/summit",
        "saves/SUMMIT/level.dat",
        "saves/Summit/region/world.mca",
    ] {
        journal.entries.push(Entry {
            path: name.into(),
            before: None,
            after: Some("bb".repeat(32)),
            files: Default::default(),
        });
        assert!(journal.validate_folders().is_err(), "{name}");
        journal.entries.pop();
    }
    for name in [
        "mods/new",
        "saves/../other",
        "saves/.private",
        "backups/Old",
        "backups/Before import Example/other",
    ] {
        journal.entries[0].path = name.into();
        assert!(journal.validate_folders().is_err(), "{name}");
    }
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
    assert!(Batch::live(&root)?.runtime_lease().is_err());
    let entries = many()?;
    let files: Vec<_> = entries
        .iter()
        .map(|(name, file)| (name.as_str(), Addition::Archive(file)))
        .collect();
    let mut batch = Batch::start(&root)?;
    let result: Result<()> = batch.add_members_with(&files, &Job::default(), |held, _| {
        assert_eq!(held.runtime_lease()?.root().path(), root.path());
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
