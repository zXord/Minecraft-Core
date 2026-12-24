use super::*;

fn finish(app: &mut Desktop, job: Job) -> Result<Operation> {
    app.task = Some(Task {
        label: "Applying pack changes".into(),
        job,
        started: Instant::now(),
    });
    let failure = anyhow::anyhow!("Simulated failure");
    let view = app.finish_operation(Some(&failure)).unwrap();
    app.task = None;
    view.ticket.check(&app.profile.root)?;
    Ok(view)
}

#[test]
fn cancelled_setup_can_reopen_and_remove_only_its_own_managed_download() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("app")?;
    let target = Instance::new(Kind::Server, "Testing", root.dir("destination")?.path())?;
    let ticket = {
        let mut app = Desktop::open(profile.path(), &Context::default())?;
        app.go(Page::PackSetup);
        let bundle = crate::packs::retained::tests::example(&profile)?;
        let selected = Selected {
            bundle,
            source: Source {
                title: "Example".into(),
                version: "1.2.3".into(),
                meta: Default::default(),
                identity: Identity::Modrinth {
                    project_id: "Example1".into(),
                    version_id: "Release1".into(),
                    artifact_set_digest: "a".repeat(64),
                },
            },
        };
        app.choose_pack(selected, false)?;
        app.begin_operation(&target, Purpose::Setup)?;
        let job = Job::default();
        assert!(job.request_cancel());
        let view = finish(&mut app, job)?;
        assert_eq!(view.ticket.outcome, Outcome::Cancelled);
        assert!(view.retained.is_some() && view.before_commit && !view.retry);
        view.ticket
    };
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    app.go(Page::Method);
    app.reopen_setup(&ticket)?;
    assert!(app.page == Page::PackSetup && app.profile.data.instances.is_empty());
    let view = app.pack.operation.take().unwrap();
    let folder = view
        .retained
        .as_ref()
        .unwrap()
        .open(&profile, &ticket, &Job::default())?;
    assert!(folder.join("bundle.zip").is_file());
    app.operation_action(view, Some(Request::Remove));
    let started = Instant::now();
    while app.busy() {
        ensure!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
        app.dispatch();
    }
    let view = app.pack.operation.take().unwrap();
    assert!(view.retained.is_none() && view.removed && !folder.exists());
    app.operation_action(view, Some(Request::Change));
    assert!(app.pack.operation.is_none());
    assert!(target.path.is_dir() && std::fs::read_dir(&target.path)?.next().is_none());
    Ok(())
}

#[test]
fn durability_does_not_report_a_failed_publish_as_a_successful_rollback() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut app = Desktop::open(root.dir("profile")?.path(), &Context::default())?;
    let target = Instance::new(Kind::Server, "Testing", root.dir("destination")?.path())?;
    for restored in [false, true] {
        app.begin_operation(&target, Purpose::Change)?;
        let job = Job::default();
        job.begin_commit()?;
        if restored {
            job.mark_restored();
        }
        let view = finish(&mut app, job)?;
        assert_eq!(
            view.ticket.outcome,
            if restored {
                Outcome::RolledBack
            } else {
                Outcome::Failed
            }
        );
        assert!(!view.before_commit && !view.retry);
    }
    Ok(())
}

#[test]
fn retry_a_local_import_requires_a_fresh_review_and_keeps_the_original_archive() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let server = root.dir("game")?;
    let profile = root.dir("profile")?;
    let zip = root.child("local.zip")?;
    {
        use std::io::Write;
        let mut input = zip::ZipWriter::new(std::fs::File::create(&zip)?);
        input.start_file("config/one.cfg", zip::write::SimpleFileOptions::default())?;
        input.write_all(b"incoming")?;
        input.finish()?;
    }
    let original = crate::storage::sha256(&zip)?;
    let target = Instance::new(Kind::Server, "Testing", server.path())?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    app.register(target.clone())?;
    app.go(Page::Modpack);
    app.choose_pack(remote::local(&zip, &Job::default())?, false)?;
    app.pack.files_only = true;
    let review = Review::files_only(
        &server,
        app.pack.selected.as_ref().unwrap(),
        &app.hub.web,
        &Job::default(),
    )?;
    assert!(review.changes.conflicts.is_empty());
    app.begin_review(target.clone(), review)?;
    app.pack.eula = true;
    app.begin_operation(&target, Purpose::Files)?;
    let view = finish(&mut app, Job::default())?;
    assert_eq!(view.outcome, Outcome::Failed);
    assert!(view.retry && view.retained.is_none());
    let mine = server.dir("config")?.child("one.cfg")?;
    std::fs::write(&mine, "edit")?;
    app.operation_action(view, Some(Request::Retry));
    assert!(app.busy() && app.pack.review.is_none() && !app.pack.eula);
    let started = Instant::now();
    while app.busy() {
        ensure!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
        app.dispatch();
    }
    assert!(app.pack.operation.is_none() && !app.pack.resolved);
    assert_eq!(
        app.pack.review.unwrap().changes.conflicts,
        ["config/one.cfg"]
    );
    assert_eq!(std::fs::read_to_string(&mine)?, "edit");
    assert_eq!(crate::storage::sha256(&zip)?, original);
    Ok(())
}
