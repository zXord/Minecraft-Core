use super::*;

mod soak;

#[test]
fn idle_schedule_skips_work_and_cleanup_but_a_saved_visit_survives_restart() -> Result<()> {
    use crate::{
        backup::{self, Scope},
        storage::write_json,
    };
    let (_tmp, app, mut queue, other) = playing()?;
    let server = other.root()?;
    let mut config = Server::default();
    config.extra.insert(
        "backupAutomation".into(),
        serde_json::json!({
            "enabled":true, "onlyAfterPlay":true, "runOnLaunch":true, "retentionCount":100
        }),
    );
    config.save(&server)?;
    let save = server.dir("world")?;
    std::fs::write(save.child("level.dat")?, "ticks are not visits")?;
    let before = Server::load(&server)?.stamp;
    assert!(
        queue.backup(&other, true)?.is_empty(),
        "idle launch ran the schedule"
    );
    assert!(backup::list(&server)?.is_empty());
    assert_eq!(Server::load(&server)?.stamp, before);
    let players = save.dir("playerdata")?;
    std::fs::write(players.child("not-a-player.dat")?, b"unrelated")?;
    assert!(queue.backup(&other, true)?.is_empty());
    std::fs::write(
        players.child("3d062ee8-116a-463f-8cde-79aaa30bca05.dat")?,
        b"player",
    )?;
    let mut fresh = Queue::new(&app);
    assert!(
        !fresh.backup(&other, true)?.is_empty(),
        "a player saved since the last run"
    );
    assert_eq!(backup::list(&server)?.len(), 1);
    let saved = Schedule::read(&Server::load(&server)?)?.last_run;
    assert!(saved.is_some());
    write_json(
        &save.child("state.json")?,
        &serde_json::json!({"ticks":123}),
    )?;
    assert!(
        queue.backup(&other, true)?.is_empty(),
        "already backed up this visit"
    );
    assert_eq!(saved, Schedule::read(&Server::load(&server)?)?.last_run);
    app.hub
        .backup(&other.id, Scope::World, "manual", &Job::default())?;
    app.hub
        .backup(&other.id, Scope::World, "manual-auto", &Job::default())?;
    assert_eq!(backup::list(&server)?.len(), 3);
    Ok(())
}

#[test]
fn new_schedules_skip_idle_periods_and_existing_schedules_keep_their_behavior() -> Result<()> {
    let mut config = Server::default();
    Schedule::read(&config)?.write(&mut config)?;
    assert_eq!(config.extra["backupAutomation"]["onlyAfterPlay"], true);
    for key in ["backupAutomation", "backupSettings"] {
        let mut old = Server::default();
        old.extra.insert(
            key.into(),
            serde_json::json!({"enabled":true, "runOnLaunch":true}),
        );
        Schedule::read(&old)?.write(&mut old)?;
        assert_eq!(old.extra["backupAutomation"]["onlyAfterPlay"], false);
    }
    Ok(())
}

#[test]
fn retention_keeps_the_new_backup_even_after_the_clock_moves_backwards() -> Result<()> {
    use crate::{
        backup::{self, Scope},
        storage::{read_json, write_json},
    };
    let (_tmp, app, _queue, item) = playing()?;
    let root = item.root()?;
    let mut config = Server::default();
    config.extra.insert(
        "backupAutomation".into(),
        serde_json::json!({"enabled":true, "retention":{"maxCount":1, "minKeep":1}}),
    );
    config.save(&root)?;
    let level = root.dir("world")?.child("level.dat")?;
    let job = Job::default();
    std::fs::write(&level, "prior")?;
    let previous = backup::create(&root, Scope::World, "auto", &job)?;
    let path = root
        .dir("backups")?
        .child(&previous.name)?
        .with_extension("json");
    let mut metadata: serde_json::Value = read_json(&path)?;
    metadata["timestamp"] = (chrono::Utc::now() + chrono::Duration::days(1))
        .to_rfc3339()
        .into();
    write_json(&path, &metadata)?;
    let ahead = backup::list(&root)?.remove(0);

    std::fs::write(&level, "recent")?;
    let newest = app.hub.backup(&item.id, Scope::World, "auto", &job)?;
    let remaining = backup::list(&root)?;
    assert!(
        remaining.contains(&newest),
        "cleanup deleted the backup just saved"
    );
    assert!(
        remaining.contains(&ahead),
        "do not guess which date was wrong"
    );
    assert_eq!(backup::storage_saved(&root)?, 0);
    std::fs::write(&level, "later")?;
    backup::restore(&root, &newest.name, Scope::World, &job)?;
    assert_eq!(std::fs::read_to_string(level)?, "recent");
    Ok(())
}

#[test]
fn retention_requires_the_exact_new_snapshot_before_pruning_older_ones() -> Result<()> {
    use crate::backup::{self, Scope};
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let root = base.dir("server")?;
    let mut settings = Server::default();
    let clock = Schedule {
        enabled: true,
        retention: Some(backup::Retention {
            max_count: Some(1),
            ..Default::default()
        }),
        ..Default::default()
    };
    clock.write(&mut settings)?;
    settings.save(&root)?;
    let job = Job::default();
    std::fs::write(root.dir("world")?.child("level.dat")?, "saved")?;
    let started = chrono::Utc::now();
    backup::create(&root, Scope::World, "auto", &job)?;
    let mut saved = backup::create(&root, Scope::World, "auto", &job)?;
    let before = backup::list(&root)?;
    saved.revision.push_str("-stale");
    let mut advanced = false;
    let result = crate::schedule::complete(
        &base.dir("profile")?,
        &root,
        &job,
        started,
        &saved,
        |_, _| advanced = true,
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("cleanup was skipped")
    );
    assert!(
        advanced,
        "a cleanup failure does not undo the recorded backup"
    );
    assert_eq!(backup::list(&root)?, before);
    assert_eq!(backup::storage_saved(&root)?, 0);
    Ok(())
}

#[test]
fn skipped_intervals_wait_for_the_next_deadline_and_never_prune_on_idle() -> Result<()> {
    use crate::backup::{self, Scope};
    let (_tmp, app, mut queue, item) = playing()?;
    let root = item.root()?;
    let mut cfg = Server::default();
    cfg.extra.insert(
        "backupAutomation".into(),
        serde_json::json!({
            "enabled":true, "onlyAfterPlay":true, "frequency":900000,
            "lastRun":(chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
            "retention":{"maxCount":1, "minKeep":1}
        }),
    );
    cfg.save(&root)?;
    let world = root.dir("world")?;
    std::fs::write(world.child("level.dat")?, b"world")?;
    for _ in 0..2 {
        backup::create(&root, Scope::World, "auto", &Job::default())?;
    }
    let before = backup::list(&root)?;
    assert!(queue.backup(&item, false)?.is_empty());
    assert_eq!(backup::list(&root)?, before);
    std::fs::write(
        world
            .dir("players/data")?
            .child("448bd820-5b77-47ea-8d05-79ec991edbfe.dat")?,
        b"newer",
    )?;
    assert!(
        queue.backup(&item, false)?.is_empty(),
        "ran between deadlines"
    );
    // Reopening with an overdue interval catches up once, then applies the saved retention.
    let mut restarted = Queue::new(&app);
    assert!(!restarted.backup(&item, false)?.is_empty());
    assert_eq!(backup::list(&root)?.len(), 1);
    assert!(restarted.backup(&item, false)?.is_empty());
    Ok(())
}

fn playing() -> Result<(tempfile::TempDir, Desktop, Queue, Instance)> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut app = Desktop::open(root.dir("profile")?.path(), &Context::default())?;
    app.page = Page::Play;
    app.instance = Some(Instance::new(
        Kind::Client,
        "Current",
        root.dir("current")?.path(),
    )?);
    let other = Instance::new(Kind::Server, "Other", root.dir("other")?.path())?;
    app.hub.update(std::slice::from_ref(&other));
    let queue = Queue::new(&app);
    Ok((tmp, app, queue, other))
}

#[test]
fn scheduled_work_is_logged_against_its_own_profile_while_play_is_open() -> Result<()> {
    let (_tmp, mut app, mut queue, other) = playing()?;
    queue.report(
        &other,
        "Mod availability",
        Err(anyhow::anyhow!("Missing folder")),
    );
    app.dispatch();
    let error = app.logs.entries().back().unwrap();
    assert_eq!(error.instance, "Other");
    assert_eq!(error.category, "Mod availability");
    assert!(error.error && error.text.contains("Missing folder"));
    assert_eq!(app.notice.as_ref().unwrap().1, Some(app.logs.latest_id()));
    queue.report(
        &other,
        "Automatic backup",
        Ok("Other · Saved backup".into()),
    );
    app.dispatch();
    let success = app.logs.entries().back().unwrap();
    assert_eq!(success.instance, "Other");
    assert_eq!(success.category, "Automatic backup");
    assert!(!success.error);
    app.sender
        .send(Event::Background {
            work: "Modpack notifications",
            instance: String::new(),
            result: Err(anyhow::anyhow!("Request failed ?token=do-not-log")),
        })
        .unwrap();
    app.dispatch();
    let global = app.logs.entries().back().unwrap();
    assert!(global.instance.is_empty());
    assert_eq!(global.category, "Modpack notifications");
    assert!(!global.text.contains("do-not-log"));
    assert!(
        !global
            .details
            .data
            .as_ref()
            .unwrap()
            .to_string()
            .contains("do-not-log")
    );
    Ok(())
}

#[test]
fn missing_server_pauses_all_checks_without_interrupting_a_different_profile() -> Result<()> {
    let (_tmp, mut app, mut queue, other) = playing()?;
    std::fs::remove_dir(&other.path)?;
    queue.tick(true); // Startup, automatic backups and mod checks share this folder.
    app.dispatch();
    let first = app.logs.latest_id();
    let warning = app.logs.entries().back().unwrap();
    assert_eq!(warning.instance, "Other");
    assert_eq!(warning.category, "Profile folder");
    assert_eq!(warning.level, crate::diagnostics::Level::Warn);
    assert!(app.notice.is_none());
    assert!(!other.path.exists());
    queue.tick(false);
    queue.tick(false);
    app.dispatch();
    assert_eq!(app.logs.latest_id(), first);
    std::fs::create_dir(&other.path)?;
    queue.watch_check.clear();
    queue.tick(false);
    app.dispatch();
    let restored = app.logs.latest_id();
    assert!(restored > first);
    assert_eq!(
        app.logs.entries().back().unwrap().level,
        crate::diagnostics::Level::Info
    );
    assert!(app.notice.is_none());
    std::fs::remove_dir(&other.path)?;
    queue.watch_check.clear();
    queue.tick(false);
    app.dispatch();
    assert!(app.logs.latest_id() > restored);
    assert!(app.notice.is_none());
    Ok(())
}

#[test]
fn reconnecting_a_missing_selected_folder_resumes_checks_and_refreshes_the_view() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let item = Instance::new(Kind::Server, "Saved server", base.dir("host")?.path())?;
    Profile::open(profile.path())?.edit(|data| data.register(item.clone()))?;
    std::fs::remove_dir(&item.path)?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    let mut queue = Queue::new(&app);
    let first = app.logs.latest_id();
    queue.tick(true);
    app.dispatch();
    assert!(app.folder_unavailable());
    assert_eq!(app.logs.latest_id(), first);
    assert!(app.notice.is_none());
    let epoch = app.epoch;
    std::fs::create_dir(&item.path)?;
    queue.tick(false);
    app.dispatch();
    assert!(!app.folder_unavailable());
    assert_ne!(epoch, app.epoch);
    assert_eq!(app.id(), item.id);
    assert!(queue.watch_check.contains_key(&item.id));
    assert!(app.notice.is_none());
    Ok(())
}

#[test]
fn skipped_checks_do_not_clear_real_mod_errors() -> Result<()> {
    let (_tmp, mut app, mut queue, other) = playing()?;
    let report = |q: &mut Queue| {
        q.report(
            &other,
            "Mod availability",
            Err(anyhow::anyhow!("Network failed")),
        )
    };
    queue.watch_check.insert(other.id.clone(), Instant::now());
    report(&mut queue);
    app.dispatch();
    let first = app.logs.latest_id();
    assert!(app.logs.entries().back().unwrap().error);
    queue.tick(false);
    report(&mut queue);
    app.dispatch();
    assert_eq!(app.logs.latest_id(), first);
    queue.report(&other, "Mod availability", Ok(String::new()));
    report(&mut queue);
    app.dispatch();
    assert!(app.logs.latest_id() > first);
    Ok(())
}
