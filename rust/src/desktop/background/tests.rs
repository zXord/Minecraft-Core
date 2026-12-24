use super::*;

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
