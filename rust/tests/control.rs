use anyhow::Result;
use chrono::{Datelike, Local, TimeZone, Timelike};
use minecraft_core::{
    control::{Client, Hub, Source, check_ports},
    management::{Invite, Session},
    profile::{Instance, Kind, Server},
    properties::Properties,
    schedule::Schedule,
    storage::{Root, fingerprint, read_json, write_json},
};
use serde_json::{Value, json};
use std::{fs, net::TcpListener};

#[test]
fn changing_ports_reserves_other_servers_and_allows_the_instances_own_live_port() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("other"))?;
    let item = Instance::new(Kind::Server, "Existing", root.path())?;
    let other = TcpListener::bind("127.0.0.1:0")?;
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let mut stored = Server {
        port: other.local_addr()?.port(),
        management_port: 8090,
        ..Default::default()
    };
    stored.save(&root)?;
    drop(other);
    let current = Server {
        port: socket.local_addr()?.port(),
        management_port: 8081,
        ..Default::default()
    };
    let others = vec![item];
    assert!(check_ports(&others, "new", &current, None).is_err());
    check_ports(&others, "new", &current, Some(&current))?;
    let next = Server {
        management_port: stored.port,
        ..current.clone()
    };
    assert!(check_ports(&others, "new", &next, Some(&current)).is_err());
    assert!(check_ports(&others, "new", &Server { port: 0, ..next }, None).is_err());
    Ok(())
}

#[test]
fn server_settings_and_properties_publish_together_and_never_replace_a_concurrent_edit()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let root = Root::create(&tmp.path().join("demo"))?;
    let instance = Instance::new(Kind::Server, "Example", root.path())?;
    let hub = Hub::new(&profile, std::slice::from_ref(&instance))?;
    Server::default().save(&root)?;
    let path = root.child("server.properties")?;
    fs::write(&path, b"# own\nmotd=local\nserver-port=25565\n")?;
    let original = Server::load(&root)?;
    let mut changed = original.clone();
    changed.auto_start_management = true;
    let mut props = Properties::load(&root)?;
    let stamp = fingerprint(&path)?;
    props.set("motd", "new")?;
    fs::write(&path, b"motd=outside\n")?;
    assert!(
        hub.save(&instance.id, &changed, Some((&props, stamp)))
            .is_err()
    );
    assert!(!Server::load(&root)?.auto_start_management);
    assert_eq!(Properties::load(&root)?.get("motd"), Some("outside"));
    let fresh = hub.save(&instance.id, &changed, Some((&props, fingerprint(&path)?)))?;
    assert!(fresh.auto_start_management);
    assert_eq!(Properties::load(&root)?.get("motd"), Some("new"));
    assert!(hub.save(&instance.id, &original, None).is_err());
    let default = root.child("server.properties.default")?;
    let previous = root.child("server.properties.bak")?;
    assert_eq!(fs::read(&default)?, b"motd=outside\n");
    assert_eq!(fs::read(&previous)?, b"motd=outside\n");
    let first = fs::read(&path)?;
    let mut update = Properties::load(&root)?;
    update.set("motd", "newer")?;
    update.set("hardcore", "true")?;
    hub.save(&instance.id, &fresh, Some((&update, fingerprint(&path)?)))?;
    assert_eq!(fs::read(&default)?, b"motd=outside\n");
    assert_eq!(fs::read(&previous)?, first);
    let current = Properties::load(&root)?;
    let recovered = current.restored_defaults(&root)?;
    assert_eq!(recovered.get("motd"), Some("outside"));
    assert_eq!(recovered.get("hardcore"), None);
    fs::write(default, b"motd=\\u12")?;
    assert!(current.restored_defaults(&root).is_err());
    assert_eq!(Properties::load(&root)?.get("motd"), Some("newer"));
    Ok(())
}

#[test]
fn restoring_defaults_does_not_change_the_authentication_of_an_existing_world() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    for (live, original) in [("false", "true"), ("true", "false")] {
        let mut props = Properties::parse(format!("online-mode={live}\nmotd=New\n").as_bytes())?;
        assert!(props.set("online-mode", "false").is_err());
        fs::write(
            root.child("server.properties.default")?,
            format!("online-mode={original}\nmotd=Old\n"),
        )?;
        let restored = props.restored_defaults(&root)?;
        assert_eq!(restored.get("motd"), Some("Old"));
        assert_eq!(
            Properties::parse(&restored.bytes())?.get("online-mode"),
            Some(live)
        );
    }
    Ok(())
}

#[test]
fn backup_clock_preserves_legacy_settings_and_never_runs_the_same_day_twice() -> Result<()> {
    let mut config = Server::default();
    let now = Local
        .with_ymd_and_hms(2026, 10, 5, 2, 0, 0)
        .single()
        .unwrap();
    config.extra.insert("backupAutomation".into(),json!({"enabled":true,"frequency":86400000,"hour":3,"minute":15,"type":"world","retentionCount":37}));
    let mut clock = Schedule::read(&config)?;
    let next = clock.next(now)?.unwrap();
    assert_eq!((next.day(), next.hour(), next.minute()), (5, 3, 15));
    clock.last_run = Some(next.to_rfc3339());
    assert_eq!(clock.next(next)?.unwrap().day(), 6);
    clock.frequency = 604800000;
    clock.day = 0;
    assert_eq!(
        clock.next(next)?.unwrap().weekday().num_days_from_sunday(),
        0
    );
    clock.write(&mut config)?;
    assert_eq!(config.extra["backupAutomation"]["retentionCount"], 37);
    clock.frequency = 0;
    assert!(clock.write(&mut config).is_err());
    Ok(())
}

#[test]
fn changing_client_options_preserves_the_invite_and_source_choice() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let file = root.child("client-config.json")?;
    write_json(
        &file,
        &json!({"inviteSecret":"encrypted-fixture","contentRevision":2,"unknown":{"n":1},"downloadPreferences":{"primarySource":"server","fallbackSource":"modrinth"}}),
    )?;
    let mut prefs = Client::load(&root)?;
    assert_eq!(prefs.download_preferences.primary_source, Source::Server);
    prefs.max_memory = 8.;
    prefs.save(&root)?;
    let saved: Value = read_json(&file)?;
    assert!(saved.get("offlineUsername").is_none());
    assert_eq!(saved["unknown"]["n"], 1);
    assert_eq!(saved["contentRevision"], 3);
    assert_eq!(saved["inviteSecret"], "encrypted-fixture");
    for raw in ["0.5", "1.5", "8", "64"] {
        let memory = raw.parse::<f64>()?;
        write_json(&file, &json!({"maxMemory":memory}))?;
        let mut settings = Client::load(&root)?;
        assert_eq!(settings.max_memory, memory);
        settings.save(&root)?;
        assert_eq!(Client::load(&root)?.max_memory, memory);
    }
    for invalid in [0., 0.25, 3.2, 64.5, f64::NAN] {
        let mut prefs = Client::load(&root)?;
        prefs.max_memory = invalid;
        assert!(prefs.save(&root).is_err());
        assert_eq!(Client::load(&root)?.max_memory, 64.);
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn dashboard_can_save_an_unrelated_setting_while_its_management_server_is_running() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: port,
        ..Default::default()
    }
    .save(&root)?;
    let hub = Hub::new(&profile, std::slice::from_ref(&item))?;
    hub.start_host(&item.id)?;
    let invite = Invite::parse(&hub.invite(&item.id, "127.0.0.1")?)?;
    let session = Session::register(&invite, "friend", "Player")?;
    let mut config = Server::load(&root)?;
    config.auto_start_minecraft = true;
    hub.save(&item.id, &config, None)?;
    assert!(Server::load(&root)?.auto_start_minecraft);
    assert_eq!(session.info()?["minecraftVersion"], "1.21.1");
    let mut changed = Server::load(&root)?;
    changed.network_access = "pack-default".into();
    assert!(
        hub.save(&item.id, &changed, None).is_err(),
        "a running service still uses its original address"
    );
    assert_eq!(Server::load(&root)?.network_access, "loopback");
    hub.stop_host(&item.id)?;
    assert!(session.info().is_err());
    Ok(())
}

#[test]
fn client_reports_required_changes_preserves_manual_files_and_recalls_optional_selections()
-> Result<()> {
    use minecraft_core::job::Job;
    use minecraft_core::management::changes;
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mods = root.dir("mods")?;
    fs::write(mods.child("manual.jar")?, b"data")?;
    fs::write(mods.child("selected.jar")?, b"edit")?;
    fs::write(mods.child("old.jar")?, b"data")?;
    let mut prefs = Client::load(&root)?;
    prefs.set_selection("mods", &["selected.jar".into()])?;
    prefs.save(&root)?;
    let selection = Client::load(&root)?.selection("mods")?;
    assert_eq!(selection, vec!["selected.jar"]);
    let checksum = "8d777f385d3dfec8815d20f7496026dc";
    let offered = vec![
        json!({"fileName":"missing.jar","size":4,"checksum":checksum}),
        json!({"fileName":"manual.jar","size":4,"checksum":checksum}),
        json!({"fileName":"selected.jar","size":4,"checksum":checksum,"required":false}),
        json!({"fileName":"optional.jar","size":4,"checksum":checksum,"required":false}),
    ];
    write_json(
        &root.child(".minecraft-core-synced-mods.json")?,
        &json!({"old.jar":fingerprint(&mods.child("old.jar")?)?}),
    )?;
    let diff = changes(&root, "mods", &offered, &selection, &Job::default())?;
    assert_eq!(diff.missing, vec!["missing.jar"]);
    assert_eq!(diff.changed, vec!["selected.jar"]);
    assert_eq!(diff.withdrawn, vec!["old.jar"]);
    assert!(!diff.ready());
    assert!(
        changes(
            &root,
            "mods",
            &[json!({"fileName":"../escape.jar"})],
            &[],
            &Job::default()
        )
        .is_err()
    );
    assert!(prefs.set_selection("x", &[]).is_err());
    assert!(prefs.set_selection("mods", &["../secret".into()]).is_err());
    Ok(())
}

#[test]
fn automatic_backup_deadlines_do_not_move_every_poll_or_repeat_on_failure() -> Result<()> {
    use minecraft_core::{backup::Scope, schedule::Timer};
    let now = Local
        .with_ymd_and_hms(2026, 10, 1, 7, 0, 0)
        .single()
        .unwrap();
    let mut timer = Timer::default();
    let mut cfg = Schedule {
        enabled: true,
        frequency: 900000,
        ..Default::default()
    };
    assert_eq!(timer.poll(&cfg, now)?, None);
    assert_eq!(timer.poll(&cfg, now + chrono::Duration::minutes(14))?, None);
    let due = now + chrono::Duration::minutes(15);
    assert_eq!(timer.poll(&cfg, due)?, Some(Scope::World));
    assert_eq!(timer.poll(&cfg, due + chrono::Duration::seconds(5))?, None);
    cfg.last_run = Some(due.to_rfc3339());
    cfg.scope = Scope::Full;
    assert_eq!(
        timer.poll(&cfg, due + chrono::Duration::minutes(16))?,
        Some(Scope::Full)
    );
    cfg.enabled = false;
    assert_eq!(timer.poll(&cfg, due + chrono::Duration::days(1))?, None);
    cfg.enabled = true;
    cfg.frequency = 86_400_000;
    cfg.hour = 8;
    cfg.minute = 15;
    cfg.last_run = None;
    assert_eq!(timer.poll(&cfg, now)?, None);
    assert_eq!(
        timer.poll(&cfg, now + chrono::Duration::minutes(76))?,
        Some(Scope::Full)
    );
    assert_eq!(timer.poll(&cfg, now + chrono::Duration::minutes(77))?, None);
    Ok(())
}

#[cfg(windows)]
#[test]
fn shutdown_blocks_new_hosts_even_if_a_startup_task_returns_late() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let game = root.dir("game")?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: port,
        ..Default::default()
    }
    .save(&game)?;
    let item = Instance::new(Kind::Server, "Test", game.path())?;
    let hub = Hub::new(&root.dir("profile")?, std::slice::from_ref(&item))?;
    hub.shutdown();
    assert!(hub.start_host(&item.id).is_err());
    assert!(hub.running().is_empty());
    Ok(())
}

#[test]
fn moving_a_client_folder_requires_review_of_every_server_and_an_idle_folder() -> Result<()> {
    use minecraft_core::profile::Profile;
    for same in [false, true] {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let mut profile = Profile::open(root.dir("profile")?.path())?;
        let folder = root.dir("player")?;
        let nested = if same {
            folder.clone()
        } else {
            folder.dir("private server")?
        };
        let me = Instance::new(Kind::Client, "Me", folder.path())?;
        let server = Instance::new(Kind::Server, "Private server", nested.path())?;
        let other = Instance::new(Kind::Server, "Other", root.dir("elsewhere")?.path())?;
        Client::default().save(&folder)?;
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        Server {
            management_port: port,
            network_access: "loopback".into(),
            ..Default::default()
        }
        .save(&nested)?;
        let level = nested.dir("world")?;
        fs::write(level.child("level.dat")?, b"retain")?;
        profile.edit(|d| {
            d.register(me.clone())?;
            d.register(other.clone())?;
            d.register(server.clone())
        })?;
        let hub = Hub::new(&profile.root, &profile.data.instances)?;
        let reviewed = profile.removal_set(&me.id)?;
        assert_eq!(
            reviewed.iter().map(|r| &r.id).collect::<Vec<_>>(),
            [&me.id, &server.id]
        );
        assert!(
            hub.remove_files(&mut profile, &reviewed[..1]).is_err(),
            "a stale single-folder review allowed moving the server"
        );
        for lock in [
            ".minecraft-core-runtime.lock",
            ".minecraft-core-write.lock",
            ".minecraft-core-backup.lock",
        ] {
            let _writing = nested.guard(lock)?;
            assert!(hub.remove_files(&mut profile, &reviewed).is_err());
        }
        let world = level.guard("session.lock")?;
        assert!(hub.remove_files(&mut profile, &reviewed).is_err());
        drop(world);
        hub.start_host(&server.id)?;
        assert!(hub.remove_files(&mut profile, &reviewed).is_err());
        hub.stop_host(&server.id)?;
        assert_eq!(profile.data.instances.len(), 3);
        let removed = hub.remove_files(&mut profile, &reviewed)?;
        let saved = if same {
            removed
        } else {
            removed.join("private server")
        };
        assert_eq!(fs::read(saved.join("world/level.dat"))?, b"retain");
        assert!(!folder.path().exists());
        assert_eq!(profile.data.instances.len(), 1);
        assert_eq!(profile.data.instances[0].id, other.id);
        assert_eq!(hub.instances().len(), 1);
        assert!(other.path.is_dir());
    }
    Ok(())
}

#[test]
fn a_pending_recovery_blocks_saves_and_startup_until_the_journal_is_resolved() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let base = root.dir("host")?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut cfg = Server {
        network_access: "loopback".into(),
        management_port: port,
        ..Default::default()
    };
    cfg.save(&base)?;
    let recorded = fs::read(base.child(".minecraft-core.json")?)?;
    let item = Instance::new(Kind::Server, "Interrupted", base.path())?;
    let hub = Hub::new(&root.dir("profile")?, std::slice::from_ref(&item))?;
    base.dir(".minecraft-core-transaction")?;
    assert!(hub.start_host(&item.id).is_err());
    assert!(!hub.hosting(&item.id));
    assert!(cfg.save(&base).is_err());
    assert_eq!(fs::read(base.child(".minecraft-core.json")?)?, recorded);
    assert!(Client::default().save(&base).is_err());
    assert!(!base.child("client-config.json")?.exists());
    Ok(())
}

#[test]
fn a_backup_cannot_capture_an_unpublished_server_change() -> Result<()> {
    use minecraft_core::{
        backup::{self, Scope},
        job::Job,
        transaction::Batch,
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let root = base.dir("game")?;
    let item = Instance::new(Kind::Server, "Shared server", root.path())?;
    let hub = Hub::new(&base.dir("profile")?, std::slice::from_ref(&item))?;
    fs::write(root.child("server.properties")?, b"motd=test\n")?;
    let writing = root.guard(".minecraft-core-write.lock")?;
    assert!(
        hub.backup(&item.id, Scope::Full, "manual", &Job::default())
            .is_err()
    );
    assert!(backup::list(&root)?.is_empty());
    drop(writing);
    let mut pending = Batch::start(&root)?;
    pending.put("server.properties", b"motd=changed\n")?;
    assert!(
        hub.backup(&item.id, Scope::Full, "manual", &Job::default())
            .is_err()
    );
    pending.commit(&Job::default())?;
    hub.backup(&item.id, Scope::Full, "manual", &Job::default())?;
    assert_eq!(backup::list(&root)?.len(), 1);
    Ok(())
}

#[test]
fn a_concurrent_sidebar_refresh_cannot_orphan_a_running_service() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let root = base.dir("game")?;
    let item = Instance::new(Kind::Server, "Existing", root.path())?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    Server {
        network_access: "loopback".into(),
        management_port: port,
        ..Default::default()
    }
    .save(&root)?;
    let hub = Hub::new(&base.dir("profile")?, std::slice::from_ref(&item))?;
    let mut profile = minecraft_core::profile::Profile::open(hub.profile.path())?;
    profile.edit(|data| data.register(item.clone()))?;
    hub.start_host(&item.id)?;
    assert!(hub.forget(&mut profile, &item.id).is_err());
    assert_eq!(profile.data.instances.len(), 1);
    hub.update(&[]);
    assert_eq!(
        hub.running().len(),
        1,
        "Active host was lost during sidebar refresh"
    );
    hub.stop_host(&item.id)?;
    hub.forget(&mut profile, &item.id)?;
    assert!(profile.data.instances.is_empty());
    assert!(hub.start_host(&item.id).is_err());
    hub.update(&[]);
    assert!(hub.instances().is_empty());
    Ok(())
}

#[cfg(windows)]
#[test]
fn dashboard_can_prepare_an_invite_before_starting_management() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let item = Instance::new(Kind::Server, "Example", root.path())?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: port,
        ..Default::default()
    }
    .save(&root)?;
    let hub = Hub::new(&profile, std::slice::from_ref(&item))?;
    let link = || hub.invite(&item.id, "127.0.0.1");
    assert!(
        link().is_err(),
        "reading an empty dashboard must not create an invite"
    );
    assert!(!hub.has_invite(&item.id)?);
    hub.rotate(&item.id)?;
    assert!(hub.has_invite(&item.id)?);
    assert!(!hub.hosting(&item.id));
    let first = link()?;
    assert_eq!(Invite::parse(&first)?.port, port);
    hub.start_host(&item.id)?;
    assert_eq!(first, link()?);
    let session = Session::register(&Invite::parse(&first)?, "guest", "Guest")?;
    assert_eq!(session.info()?["minecraftVersion"], "1.21.1");
    hub.stop_host(&item.id)?;
    assert_eq!(first, link()?);
    hub.rotate(&item.id)?;
    assert_ne!(first, link()?);
    assert!(hub.invite(&item.id, "bad/host").is_err());
    Ok(())
}
