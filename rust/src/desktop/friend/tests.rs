use super::*;
use crate::{management::Management, profile::Server};

pub(super) fn settle(app: &mut Desktop, condition: impl Fn(&Desktop) -> bool) {
    let start = Instant::now();
    loop {
        app.dispatch();
        if condition(app) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "Client didn't respond in time"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn download_alternatives_require_a_failed_transfer_and_an_available_source() {
    let mixed = serde_json::json!([
        {"fileName":"public.jar","projectId":"public","versionId":"version"},
        {"fileName":"private.jar","projectId":"custom","versionId":""},
        {"fileName":"local.jar"}
    ]);
    let offered = mixed.as_array().unwrap();
    let files = [
        "public.jar".to_owned(),
        "local.jar".to_owned(),
        "private.jar".to_owned(),
    ];
    assert_eq!(
        Files::selected(offered, files[..1].iter()),
        Files {
            catalog: 1,
            direct: 0
        }
    );
    assert_eq!(
        Files::selected(offered, files.iter()),
        Files {
            catalog: 1,
            direct: 2
        }
    );
    assert_eq!(Files::selected(offered, files[2..].iter()).direct, 1);
    let conflict = anyhow::anyhow!("The file changed");
    assert_eq!(alternative(&conflict, false, true), None);
    let server = conflict.context(management::SharedDownload(Source::Server));
    assert_eq!(alternative(&server, true, true), None);
    assert_eq!(alternative(&server, false, true), Some(Source::Modrinth));
    let catalog =
        anyhow::anyhow!("Unavailable").context(management::SharedDownload(Source::Modrinth));
    assert_eq!(alternative(&catalog, false, true), Some(Source::Server));
    assert_eq!(alternative(&catalog, false, false), None);
}

#[test]
fn local_file_failures_keep_their_remedy_and_never_suggest_a_different_download() {
    use std::io::{Error, ErrorKind};
    for source in [Source::Server, Source::Modrinth] {
        let transfer = management::SharedDownload(source);
        for (kind, hint) in [
            (ErrorKind::StorageFull, "disk space"),
            (ErrorKind::PermissionDenied, "write"),
            (ErrorKind::ReadOnlyFilesystem, "write"),
            (ErrorKind::ResourceBusy, "file"),
        ] {
            let local = anyhow::Error::new(Error::from(kind)).context("Could not save");
            let err = transfer.classify(local);
            assert_eq!(alternative(&err, false, true), None);
            assert!(err.to_string().contains(hint), "{err:#}");
            assert_eq!(err.downcast_ref::<Error>().unwrap().kind(), kind);
        }
        for message in [
            "Connection settings changed",
            "Checksum mismatch",
            "Cancelled",
        ] {
            let err = transfer.classify(anyhow::anyhow!(message));
            assert_eq!(alternative(&err, false, true), None);
            assert_eq!(err.to_string(), message);
        }
    }
}

#[test]
fn two_server_downloads_reach_play_with_one_private_timing_summary() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let game = base.dir("host")?;
    let config = base.dir("config")?;
    let client = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.10".into()),
        allow_server_downloads: true,
        ..Default::default()
    }
    .save(&game)?;
    let shared = game.dir("client/mods")?;
    let files = [
        ("first-file.jar", 2_085_418),
        ("second-file.jar", 2_183_651),
    ];
    for (name, size) in files {
        std::fs::write(shared.child(name)?, vec![42u8; size])?;
    }
    let host = Management::start(&base.dir("keys")?, &game, "qa", "127.0.0.1:0".parse()?)?;
    let item = Instance::new(Kind::Client, "Guest", client.path())?;
    Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?.save(&client)?;
    crate::auth::test_account().save(&config, &item.id)?;
    Profile::open(config.path())?.edit(|p| p.register(item))?;
    let mut app = Desktop::open(config.path(), &Context::default())?;
    settle(&mut app, |a| !a.busy());
    assert_eq!(app.friend.changes.missing.len(), 2);
    app.logs.write_in_background();
    app.apply_reviewed_mods(Source::Server, true)?;
    assert!(app.busy());
    settle(&mut app, |a| !a.busy());
    assert_eq!(app.friend.changes.count(), 0);
    app.logs.drain_writer();
    assert!(!app.logs.unsaved());
    assert!(crate::diagnostics::Log::open(&config)?.entries() == app.logs.entries());
    for (name, size) in files {
        assert!(std::fs::read(client.child(&format!("mods/{name}"))?)? == vec![42u8; size]);
    }
    let summaries = app
        .logs
        .entries()
        .iter()
        .filter_map(|entry| entry.details.data.as_ref())
        .filter(|data| data["operation"] == "Downloading Mods")
        .collect::<Vec<_>>();
    assert_eq!(summaries.len(), 1);
    let facts = summaries[0];
    assert_eq!(facts["outcome"], "completed");
    assert!(facts["receivedBytes"].as_u64().unwrap() >= 4_269_069);
    for key in [
        "hostListingMs",
        "clientReviewMs",
        "longestServerResponseMs",
        "longestServerReadMs",
        "longestFileWriteMs",
        "longestFileCheckMs",
        "sharedCommitMs",
        "refreshClientMs",
        "beforeWorkerMs",
        "workerMs",
        "afterWorkerMs",
    ] {
        assert!(facts[key].is_u64(), "Missing {key}");
    }
    let summary = facts.to_string();
    for private in [".jar", "127.0.0.1", "Guest", "https://"] {
        assert!(!summary.contains(private));
    }
    println!("PLAY {summary}");
    Ok(())
}

#[test]
fn a_stale_session_reconnects_silently_on_play_and_waits_on_settings_or_when_hidden() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let game = base.dir("server")?;
    let profile = base.dir("profile")?;
    let root = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(&base.dir("host")?, &game, "qa", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    let client = Instance::new(Kind::Client, "First", root.path())?;
    Session::register(&invite, &client.id, &client.name)?.save(&root)?;
    crate::auth::test_account().save(&profile, &client.id)?;
    Profile::open(profile.path())?.edit(|data| data.register(client))?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    settle(&mut app, |app| !app.busy());
    app.friend.host()?.disconnect()?;
    app.friend.last_status = Some(Instant::now() - Duration::from_secs(61));
    app.poll_client();
    settle(&mut app, |app| app.friend.session.is_none());
    assert!(!app.friend.ready());
    let failed = app.friend.last_status;
    app.poll_client();
    assert_eq!(app.friend.last_status, failed);
    let due = Some(Instant::now() - Duration::from_secs(61));
    app.friend.last_status = due;
    app.page = Page::Settings;
    app.poll_client();
    assert_eq!(app.friend.last_status, due);
    app.page = Page::Play;
    app.hidden = true;
    app.poll_client();
    assert_eq!(app.friend.last_status, due);
    app.hidden = false;
    app.poll_client();
    assert_ne!(
        app.friend.last_status, due,
        "The connection was never retried"
    );
    assert!(
        !app.busy(),
        "A background check should leave controls usable"
    );
    settle(&mut app, |app| app.friend.session.is_some());
    assert_eq!(app.friend.info["minecraftVersion"], "1.21.1");
    assert_eq!(host.count(), 1);
    assert!(app.notice.is_none());
    Ok(())
}

#[test]
fn visible_mods_page_rechecks_the_offer_and_discards_responses_after_leaving() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let game = base.dir("host")?;
    let config = base.dir("config")?;
    let client = base.dir("guest")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    let host = Management::start(&base.dir("keys")?, &game, "qa", "127.0.0.1:0".parse()?)?;
    let item = Instance::new(Kind::Client, "Guest", client.path())?;
    Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?.save(&client)?;
    crate::auth::test_account().save(&config, &item.id)?;
    Profile::open(config.path())?.edit(|p| p.register(item))?;
    let mut app = Desktop::open(config.path(), &Context::default())?;
    settle(&mut app, |a| !a.busy());
    app.go(Page::Mods);
    settle(&mut app, |a| !a.busy());
    assert!(management::offered_mods(&app.friend.info)?.is_empty());
    let dir = game.dir("client/mods")?;
    std::fs::write(dir.child("a.jar")?, b"first")?;
    let due = Some(Instant::now() - Duration::from_secs(301));
    app.friend.last_status = due;
    app.friend.last_inspection = due;
    app.poll_client();
    assert!(app.friend.polling.is_some() && !app.busy());
    settle(&mut app, |a| a.friend.polling.is_none());
    assert_eq!(management::offered_mods(&app.friend.info)?.len(), 1);
    std::fs::write(dir.child("b.jar")?, b"second")?;
    app.content.fixture_server_retry("a.jar");
    assert!(app.content.sync_location().is_none());
    let mut server = Server::load(&game)?;
    server.allow_server_downloads = false;
    server.save(&game)?;
    app.friend.last_status = due;
    app.friend.last_inspection = due;
    app.poll_client();
    assert!(app.friend.polling.is_some());
    settle(&mut app, |a| a.friend.polling.is_none());
    assert!(!app.friend.direct_allowed());
    assert!(
        app.content.sync_location().is_some(),
        "Revocation clears the stale retry"
    );
    assert_eq!(
        management::offered_mods(&app.friend.info)?.len(),
        1,
        "A retry check only asks for status"
    );
    app.friend.last_status = due;
    app.friend.last_inspection = due;
    app.poll_client();
    let stale = app.friend.polling.as_ref().unwrap().0;
    app.go(Page::Settings);
    assert!(app.friend.polling.is_none());
    app.peer_status(stale, Err(anyhow::anyhow!("stale response")));
    assert_eq!(management::offered_mods(&app.friend.info)?.len(), 1);
    assert!(app.friend.session.is_some());
    Ok(())
}

#[test]
fn changing_hosts_replaces_the_profile_invite_and_checks_for_newer_settings() -> Result<()> {
    use crate::storage::{read_json, write_json};
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let client = base.dir("client")?;
    let profile = base.dir("profile")?;
    let mut item = Instance::new(Kind::Client, "Alice", client.path())?;
    let start = |id: &str| -> Result<Management> {
        let server = base.dir(id)?;
        Server {
            version: Some("1.21.1".into()),
            ..Default::default()
        }
        .save(&server)?;
        Management::start(
            &base.dir(&format!("host-{id}"))?,
            &server,
            id,
            "127.0.0.1:0".parse()?,
        )
    };
    let first = start("first")?;
    let second = start("second")?;
    let invite = first.invite("127.0.0.1")?;
    let mut session = Session::register(&invite, &item.id, &item.name)?;
    session.remember_pairing(&client, &mut item)?;
    session.save(&client)?;
    crate::auth::test_account().save(&profile, &item.id)?;
    Profile::open(profile.path())?.edit(|data| data.register(item))?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    settle(&mut app, |app| !app.busy());
    assert_eq!(app.friend.info["instanceId"], "first");
    let record = client.child(crate::profile::CLIENT_CONFIG)?;
    let mut config: Value = read_json(&record)?;
    config["laterSetting"] = serde_json::json!("keep");
    write_json(&record, &config)?;
    app.change_invite(second.invite("127.0.0.1")?)?;
    settle(&mut app, |app| !app.busy());
    assert_eq!(read_json::<Value>(&record)?, config);
    drop(app);

    let mut app = Desktop::open(profile.path(), &Context::default())?;
    settle(&mut app, |app| !app.busy());
    app.change_invite(second.invite("127.0.0.1")?)?;
    settle(&mut app, |app| !app.busy());
    assert_eq!(app.friend.info["instanceId"], "second");
    drop(app);
    let mut config: Value = read_json(&record)?;
    assert_eq!(config["laterSetting"], "keep");
    config.as_object_mut().unwrap().remove("inviteSecret");
    write_json(&record, &config)?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    settle(&mut app, |app| !app.busy());
    assert_eq!(app.friend.info["instanceId"], "second");
    app.friend.session = None;
    app.go(Page::Mods);
    settle(&mut app, |app| !app.busy());
    assert_eq!(app.friend.host()?.info()?["instanceId"], "second");
    Ok(())
}
