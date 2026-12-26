use super::*;

#[test]
fn new_pack_subtrees_are_atomic_but_existing_directories_and_edits_stay_separate() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let items = many()?;
    let names: Vec<_> = (0..items.len())
        .map(|i| {
            let prefix = if i < 20 { "new" } else { "existing" };
            format!("resources/assets/test/lang/{prefix}/part-{i}.txt")
        })
        .collect();
    let files: Vec<_> = items
        .iter()
        .zip(&names)
        .map(|((_, file), name)| (name.as_str(), file))
        .collect();
    let live = root.dir("resources/assets/test/lang/existing")?;
    let keep = live.child("mine.txt")?;
    fs::write(&keep, b"custom")?;
    let job = Job::default();
    let mut batch = Batch::start(&root)?;
    batch.put("resources/assets/test/config.json", b"settings")?;
    batch.add_members(&files, &job)?;
    assert_eq!(batch.journal.entries.len(), 22);
    assert_eq!(batch.journal.version, 4);
    let group = &batch.journal.entries[1];
    assert_eq!(group.path, "resources/assets/test/lang/new");
    assert_eq!(group.files.len(), 20);
    batch.journal.validate_folders()?;
    batch.commit(&job)?;
    assert_eq!(fs::read(&keep)?, b"custom");
    for (i, name) in names.iter().enumerate() {
        assert_eq!(fs::read_to_string(root.child(name)?)?, i.to_string());
    }
    Ok(())
}

#[test]
fn new_pack_subtrees_never_claim_a_late_folder_or_an_unknown_recovery_file() -> Result<()> {
    let items = many()?;
    let top = "config/assets/sound/ambient";
    let names: Vec<_> = (0..items.len())
        .map(|i| format!("{top}/set/{i}.json"))
        .collect();
    let files: Vec<_> = items
        .iter()
        .zip(&names)
        .map(|((_, file), name)| (name.as_str(), file))
        .collect();
    for mode in ["late", "rollback", "interrupted", "committed"] {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let keep = root.dir("config/assets/sound")?.child("mine.txt")?;
        fs::write(&keep, b"custom")?;
        let job = Job::default();
        let mut batch = Batch::start(&root)?;
        batch.add_members(&files, &job)?;
        assert_eq!(batch.journal.entries.len(), 1);
        assert_eq!(batch.journal.entries[0].path, top);
        if mode == "late" {
            let new = root.dir(top)?.child("late.txt")?;
            fs::write(&new, b"late")?;
            assert!(batch.commit(&job).is_err());
            assert_eq!(fs::read(new)?, b"late");
            assert!(!root.child(&names[0])?.exists());
        } else if mode == "rollback" {
            let result = batch.commit_checked(&job, |_| anyhow::bail!("stop after publication"));
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("stop after publication")
            );
            assert!(!root.child(top)?.exists());
        } else {
            let stage = root.child(TRANSACTION)?;
            batch
                .journal
                .save(&batch.temp.path().join("journal.json"))?;
            fs::rename(batch.temp.path(), &stage)?;
            drop(batch);
            fs::rename(stage.join("0.new"), root.child(top)?)?;
            if mode == "committed" {
                fs::write(stage.join("committed"), b"1")?;
            }
            let extra = root.child(&format!("{top}/local.txt"))?;
            fs::write(&extra, b"mine")?;
            assert!(recover(&root).is_err());
            assert_eq!(fs::read(&extra)?, b"mine");
            fs::remove_file(extra)?;
            recover(&root)?;
            assert_eq!(root.child(&names[0])?.exists(), mode == "committed");
        }
        assert_eq!(fs::read(keep)?, b"custom");
        assert!(!needs_recovery(&root)?);
    }
    Ok(())
}

#[test]
fn new_pack_subtrees_reject_protected_and_overlapping_recovery_entries() -> Result<()> {
    let files: folder::Members = (0..20)
        .map(|i| (format!("{i}.json"), "ea".repeat(32)))
        .collect();
    let mut journal = Journal {
        version: 4,
        entries: vec![Entry {
            path: "config/assets/sound/ambient".into(),
            before: None,
            after: Some(folder::digest(&files)?),
            files,
        }],
    };
    journal.validate_folders()?;
    for name in [
        "config",
        "CONFIG/assets",
        "config/assets/sound",
        "config/assets/SOUND/ambient",
        "config/assets/sound/ambient/item",
    ] {
        journal.entries.push(Entry {
            path: name.into(),
            before: None,
            after: Some("cd".repeat(32)),
            files: Default::default(),
        });
        assert!(journal.validate_folders().is_err(), "{name}");
        journal.entries.pop();
    }
    for name in [
        "world/region/new",
        "saves/new",
        "backups/private",
        "config/../bad",
        "java/bin",
        "config/.hidden",
        "config/.minecraft-core-state/hidden",
        "config",
    ] {
        journal.entries[0].path = name.into();
        assert!(journal.validate_folders().is_err(), "{name}");
    }
    journal.entries[0].path = "config/assets/sound/ambient".into();
    journal.version = 2;
    assert!(journal.validate_folders().is_err());
    Ok(())
}
