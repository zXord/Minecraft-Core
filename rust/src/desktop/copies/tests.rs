use super::*;

fn open_scheduled() -> Result<(tempfile::TempDir, Root, Desktop)> {
    let folder = tempfile::tempdir()?;
    let root = Root::open(folder.path())?;
    let server = root.dir("server")?;
    std::fs::write(server.dir("world")?.child("level.dat")?, b"test save")?;
    let mut config = Server::default();
    Schedule {
        enabled: true,
        run_on_launch: true,
        only_after_play: false,
        ..Schedule::default()
    }
    .write(&mut config)?;
    config.save(&server)?;
    let profile = root.dir("profile")?;
    Profile::open(profile.path())?
        .edit(|d| d.register(Instance::new(Kind::Server, "Test", server.path())?))?;
    let app = Desktop::open(profile.path(), &Context::default())?;
    Ok((folder, server, app))
}

#[test]
fn cleanup_controls_show_the_limit_the_scheduler_will_enforce() {
    let clock = Schedule::default();
    let settings = Limits::from_clock(&clock, &Server::default());
    assert!(settings.use_count);
    assert_eq!(clock.policy().max_count, Some(settings.count as usize));
    let custom = Schedule {
        retention: Some(Retention {
            max_count: None,
            min_keep: 3,
            ..Default::default()
        }),
        ..clock
    };
    let settings = Limits::from_clock(&custom, &Server::default());
    assert!(!settings.use_count);
    assert_eq!(settings.keep, 3);
}

fn wait_for_backup(app: &mut Desktop, root: &Root) -> Result<Server> {
    app.startup();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        app.dispatch();
        if let Some((text, error, _)) = &app.notice {
            ensure!(error.is_none(), "{text}");
            if text.contains("Saved ") && app.copies.reading.is_none() {
                let list = backup::list(root)?;
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].trigger, "app-launch");
                return Server::load(root);
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    anyhow::bail!("No scheduled launch backup")
}

#[test]
fn scheduled_save_advances_the_open_dashboard_without_discarding_edits() -> Result<()> {
    let (_tmp, root, mut app) = open_scheduled()?;
    app.server.config.max_ram = 7;
    let on_disk = wait_for_backup(&mut app, &root)?;
    let when = Schedule::read(&on_disk)?.last_run;
    assert!(when.is_some());
    assert_eq!(app.server.config.max_ram, 7);
    assert_eq!(
        app.server.config.stamp, on_disk.stamp,
        "open dashboard is stale after backup"
    );
    app.hub.save(&app.id(), &app.server.config, None)?;
    let persisted = Server::load(&root)?;
    assert_eq!(persisted.max_ram, 7);
    assert_eq!(Schedule::read(&persisted)?.last_run, when);
    Ok(())
}

#[test]
fn backup_reads_never_block_the_editor_or_publish_after_navigation() -> Result<()> {
    let (_tmp, root, mut app) = open_scheduled()?;
    wait_for_backup(&mut app, &root)?;
    app.go(Page::Backups);
    assert!(!app.busy());
    assert!(
        app.copies.items.is_empty(),
        "history was read inside the click"
    );
    let first = app.copies.reading.clone().context("no reader")?;
    app.refresh_backups();
    assert!(first.check().is_err());
    let second = app.copies.reading.clone().context("no new reader")?;
    app.server.clock.hour = 13;
    app.finish_history(first, Ok((vec![], 999)))?;
    assert_eq!(app.copies.saved, 0);
    assert!(app.copies.reading.is_some());
    let start = Instant::now();
    while app.copies.reading.is_some() {
        ensure!(start.elapsed() < Duration::from_secs(5), "history stalled");
        app.dispatch();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(app.copies.items, backup::list(&root)?);
    assert_eq!(app.server.clock.hour, 13);
    app.refresh_backups();
    let last = app.copies.reading.clone().context("no last reader")?;
    app.go(Page::Dashboard);
    assert!(last.check().is_err());
    app.finish_history(second, Ok((vec![], 42)))?;
    app.finish_history(last, Err(anyhow::anyhow!("obsolete folder")))?;
    assert!(app.copies.reading.is_none());
    assert_eq!(app.copies.saved, 0);
    assert_eq!(app.copies.items.len(), 1);
    Ok(())
}

#[test]
fn rescans_keep_unchanged_selections_and_clear_stale_actions_on_failure() -> Result<()> {
    let (_tmp, root, mut app) = open_scheduled()?;
    wait_for_backup(&mut app, &root)?;
    let first = backup::list(&root)?.remove(0);
    let second = backup::create(&root, Scope::World, "manual", &Job::default())?;
    app.copies.items = vec![first.clone(), second.clone()];
    app.copies.selected = BTreeSet::from([first.name.clone(), second.name.clone()]);
    app.copies.rename = Some(Rename::for_backup(&first));
    let mut changed = first;
    changed.revision.push_str("new");
    let read = Job::default();
    app.copies.reading = Some(read.clone());
    app.finish_history(read, Ok((vec![second.clone(), changed], 12)))?;
    assert_eq!(app.copies.selected, BTreeSet::from([second.name]));
    assert!(app.copies.rename.is_none());
    let read = Job::default();
    app.copies.reading = Some(read.clone());
    assert!(
        app.finish_history(read, Err(anyhow::anyhow!("disconnected")))
            .is_err()
    );
    assert!(app.copies.selected.is_empty());
    assert!(app.copies.items.is_empty());
    assert_eq!(app.copies.saved, 0);
    Ok(())
}

#[test]
fn scheduled_save_refreshes_history_and_keeps_the_schedule_being_edited() -> Result<()> {
    let (_tmp, root, mut app) = open_scheduled()?;
    app.go(Page::Backups);
    app.server.clock.hour = 14;
    let current = wait_for_backup(&mut app, &root)?;
    assert_eq!(app.copies.items.len(), 1);
    assert_eq!(app.server.clock.hour, 14);
    app.save_schedule()?;
    let after = Schedule::read(&Server::load(&root)?)?;
    assert_eq!(after.last_run, Schedule::read(&current)?.last_run);
    assert_eq!(after.hour, 14);
    Ok(())
}

#[test]
fn scheduled_save_does_not_authorize_overwriting_an_unrelated_edit() -> Result<()> {
    let (_tmp, root, mut app) = open_scheduled()?;
    let mut external = Server::load(&root)?;
    external.max_ram = 9;
    external.save(&root)?;
    let _ = wait_for_backup(&mut app, &root)?;
    assert!(app.hub.save(&app.id(), &app.server.config, None).is_err());
    assert_eq!(Server::load(&root)?.max_ram, 9);
    Ok(())
}

impl Desktop {
    pub(in crate::desktop) fn fixture_archives(&mut self, name: &str) {
        self.copies.stop_reading();
        let clock = &mut self.server.clock;
        clock.enabled = true;
        clock.frequency = 604_800_000;
        clock.day = 2;
        clock.hour = 4;
        clock.minute = 15;
        clock.scope = Scope::Full;
        clock.retention = Some(Retention {
            max_count: Some(2),
            min_keep: 1,
            ..Default::default()
        });
        self.copies.limits = Limits::from_clock(clock, &self.server.config);
        self.copies.full = true;
        self.copies.items = ["Survival", "Exploration", "First World"]
            .iter()
            .enumerate()
            .map(|(i, title)| Backup {
                revision: String::new(),
                name: title.to_string(),
                scope: if i == 0 { Scope::Full } else { Scope::World },
                size: 100 * (i as u64 + 1) * 1024 * 1024,
                timestamp: DateTime::parse_from_rfc3339(&format!("2026-12-0{}T10:00:00Z", 8 - i))
                    .unwrap()
                    .timestamp_millis(),
                trigger: "auto".into(),
                automatic: true,
            })
            .collect();
        self.copies.tab = match name {
            "backups-schedule" => 1,
            "backups-cleanup" | "backup-optimization" | "backup-preview" => 2,
            _ => 0,
        };
        self.copies.stats = name == "backup-stats";
        self.copies.optimize = name == "backup-optimization";
        if name == "backup-preview" {
            self.copies.preview = Some(self.plan_retention().unwrap());
        }
    }
}

impl Desktop {
    pub(in crate::desktop) fn fixture_backup_dialog(&mut self, name: &str) -> Result<()> {
        let first = &self.copies.items[0];
        match name {
            "backups-rename" => self.copies.rename = Some(Rename::for_backup(first)),
            "backups-delete" => self.backup_action(Action::Delete(first.name.clone()))?,
            "backups-bulk-delete" => {
                self.copies.selected = self.copies.items.iter().map(|b| b.name.clone()).collect();
                self.backup_action(Action::DeleteSelected)?
            }
            "backups-restore" => self.backup_action(Action::Restore(first.clone(), first.scope))?,
            _ => {}
        }
        Ok(())
    }
}

#[test]
fn original_retention_rules_follow_the_server_and_yield_to_a_saved_native_change() -> Result<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let a = base.dir("Server one")?;
    let b = base.dir("Server two")?;
    let profile = base.dir("profile")?;
    let path = profile.dir("config")?.child("minecraft-core-config.json")?;
    let key = |server: &Root| {
        format!(
            "retentionSettings_{}",
            STANDARD.encode(server.path().to_str().unwrap())
        )
    };
    let instances = [
        Instance::new(Kind::Server, "One", a.path())?,
        Instance::new(Kind::Server, "Two", b.path())?,
    ];
    for root in [&a, &b] {
        std::fs::write(root.dir("world")?.child("level.dat")?, b"test world")?;
        let mut cfg = Server::default();
        cfg.extra.insert(
            "backupAutomation".into(),
            serde_json::json!({"retentionCount":3,"frequency":86400000}),
        );
        cfg.save(root)?;
    }
    let settings = serde_json::json!({"instances":instances,"currentInstanceId":instances[0].id,
        (key(&a)):{"ageRetentionEnabled":true,"maxAgeValue":2,"maxAgeUnit":"weeks","maxCountValue":42,"maxSizeUnit":"TB","maxSizeValue":6},
        (key(&b)):{"sizeRetentionEnabled":false,"ageRetentionEnabled":false,"countRetentionEnabled":false}});
    crate::storage::write_json(&path, &settings)?;
    let original = std::fs::read(a.child(crate::profile::SERVER_CONFIG)?)?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    app.go(Page::Backups);
    assert_eq!(
        app.server.clock.policy().max_age,
        Some(14 * crate::schedule::limits::DAY)
    );
    assert_eq!(app.server.clock.policy().max_count, None);
    assert_eq!((app.copies.limits.unit, app.copies.limits.age), (1, 2));
    assert_eq!(
        (
            app.copies.limits.count,
            app.copies.limits.size,
            app.copies.limits.tb
        ),
        (42, 6, true)
    );
    assert_eq!(
        std::fs::read(a.child(crate::profile::SERVER_CONFIG)?)?,
        original
    );
    let next = Limits {
        use_age: false,
        use_count: true,
        count: 2,
        ..app.copies.limits
    };
    app.set_limits(next)?;
    app.refresh_backups();
    assert_eq!(app.copies.limits, next);
    for item in &instances {
        app.hub
            .backup(&item.id, Scope::World, "auto", &Job::default())?;
    }
    assert_eq!(
        Schedule::read(&Server::load(&a)?)?.policy().max_count,
        Some(2)
    );
    assert_eq!(
        Schedule::read(&Server::load(&b)?)?.policy().max_count,
        Some(100)
    );
    let data: serde_json::Value = crate::storage::read_json(&path)?;
    assert_eq!(data[key(&a)], settings[key(&a)]);
    Ok(())
}
