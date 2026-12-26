use anyhow::{Result, ensure};
use minecraft_core::{
    archive, install,
    job::Job,
    net::Web,
    packs::{
        plan::{Decisions, Start},
        state,
    },
    process::State,
    profile::{Kind, Server},
    storage::Root,
};
use std::fs;
use std::path::Path;
#[path = "fixtures/pack.rs"]
mod pack;

/// Rehearse a real upgrade with only loader artifacts copied into a new
/// server. The Java placeholder cannot execute. No world, properties, account,
/// server profile, invite or backup from the source enters this test.
#[test]
#[ignore = "Requires two cached server archives and a matching installed runtime"]
fn replay_stopped_server_upgrade_without_java() -> Result<()> {
    use minecraft_core::{
        packs::{
            plan::{Decision, Review, ServerOptions},
            remote,
        },
        storage::{self, read_json},
    };
    use std::{path::PathBuf, time::Instant};
    let path = |name| std::env::var(name).map(PathBuf::from);
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("instance"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let job = Job::default();
    let source = Root::open(&path("MC_QA_SERVER_RUNTIME")?)?;
    let data: serde_json::Value = read_json(&source.child(install::RECORD)?)?;
    let files = data["artifacts"].as_array().unwrap();
    let copy = |name: &str| -> Result<()> {
        let out = root.child(name)?;
        fs::create_dir_all(out.parent().unwrap())?;
        fs::copy(source.child(name)?, out)?;
        Ok(())
    };
    for file in files {
        let name = file["relativePath"].as_str().unwrap();
        ensure!(name == "server.jar" || name.starts_with("libraries/"));
        copy(name)?;
    }
    copy(install::RECORD)?;
    let rt = install::verify_runtime(&root, &job)?.unwrap();
    let java = root.dir(&format!("java/java-{}", rt.java_major))?;
    fs::write(java.dir("bin")?.child("java.exe")?, b"not executable")?;
    fs::write(
        java.child("release")?,
        format!("JAVA_VERSION=\"{}.0.1\"\n", rt.java_major),
    )?;
    assert!(install::java_path(&root, rt.java_major)?.is_some());
    let mut settings = Server {
        network_access: "loopback".into(),
        ..Default::default()
    };
    rt.server_config(&mut settings);
    settings.save(&root)?;
    fs::write(
        root.child("server.properties")?,
        b"motd=Custom name\nserver-ip=127.0.0.1\nserver-port=25565\n",
    )?;
    fs::write(root.child("eula.txt")?, b"eula=true\n")?;
    let review = |env| -> Result<Review> {
        let archive = remote::local(&path(env)?, &job)?;
        eprintln!("Inspecting archive {}", archive.bundle.sha256);
        Review::server(
            &root,
            archive,
            ServerOptions {
                runtime: rt.clone(),
                config: Server::load(&root)?,
                choices: vec![],
                accept: false,
                repair: false,
            },
            &web,
            &job,
        )
    };
    let initial = Instant::now();
    let old = review("MC_QA_OLD_SERVER_ARCHIVE")?;
    old.install(&web, &Decisions::new(), Start::default(), &job)?;
    drop(old);
    eprintln!("First install in {:?}", initial.elapsed());
    let old = state::read(&root, Kind::Server)?.unwrap();
    let before = fs::read(root.child("server.properties")?)?;
    let level = root.dir("world")?.child("level.dat")?;
    fs::write(&level, b"preserve")?;
    let created = level.metadata()?.created()?;
    let mut edits = Vec::new();
    for item in old
        .entries
        .values()
        .filter(|e| e.path.starts_with("config/") && e.path.ends_with(".toml"))
    {
        let file = root.child(&item.path)?;
        let contents = fs::read_to_string(&file)?;
        if !contents.contains('\r') && contents.contains('\n') {
            fs::write(file, contents.replace('\n', "\r\n"))?;
        }
    }
    for name in std::env::var("MC_QA_EDITED_NAMES")?.split(';') {
        let p = format!("config/{}", storage::simple_name(name)?);
        ensure!(old.entries.contains_key(&p.to_lowercase()));
        let file = root.child(&p)?;
        let contents = fs::read_to_string(&file)?;
        fs::write(&file, format!("{contents}\n# local edit\n"))?;
        edits.push(p);
    }
    let start = Instant::now();
    let next = review("MC_QA_NEW_SERVER_ARCHIVE")?;
    let choices = next.recommended_choices();
    next.validate_choices(&choices)?;
    for key in &edits {
        assert_eq!(choices.get(key), Some(&Decision::UsePack), "{key}");
    }
    eprintln!(
        "Review in {:?}, {} additions, {} removals, {} replacements, {} local edits, 0 manual choices",
        start.elapsed(),
        next.changes.additions.len(),
        next.changes.removals.len(),
        next.changes.replacements.len(),
        choices.len()
    );
    let done = next.install(&web, &choices, Start::default(), &job)?;
    assert!(done.backup.is_some() && done.process().is_none());
    let elapsed = start.elapsed();
    assert_eq!(fs::read(&level)?, b"preserve");
    assert_eq!(level.metadata()?.created()?, created);
    assert_eq!(fs::read(root.child("server.properties")?)?, before);
    assert!(!root.child("logs")?.exists());
    let after = state::read(&root, Kind::Server)?.unwrap();
    for key in edits {
        let file = &after.entries[&key.to_lowercase()];
        assert!(!file.preserve && file.hash != old.entries[&key.to_lowercase()].hash);
        assert_eq!(file.hash, storage::sha256(&root.child(&key)?)?);
    }
    let result = state::verify(&root, Kind::Server, &job)?;
    assert!(
        result.modified.is_empty() && result.absent.is_empty() && result.runtime_error.is_none()
    );
    eprintln!(
        "Server upgrade in {elapsed:?} including review and restore point. {} files checked. World and properties unchanged. No Java launch.",
        result.checked
    );
    Ok(())
}

#[test]
fn upgrade_explicit_test_or_start_aborts_on_failure_and_retains_the_prior_pack() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("server"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    pack::fixture(&root)?;
    let path = tmp.path().join("pack.mrpack");
    let empty = Decisions::new();
    pack::create(&path, "v1", &[("config/example.toml", "old")])?;
    pack::review(&root, &path, &web)?.apply(&web, &empty, false, &Job::default())?;
    let old = fs::read(root.child(install::MANAGED)?)?;
    pack::create(&path, "v2", &[("config/example.toml", "next")])?;
    for (test_before_update, running) in [(true, false), (false, true), (true, true)] {
        let options = Start {
            test_before_update,
            running,
            ..Default::default()
        };
        let err = pack::review(&root, &path, &web)?
            .install(&web, &empty, options, &Job::default())
            .err()
            .expect("A requested startup must fail with fake Java");
        ensure!(format!("{err:#}").contains("Java"), "{err:#}");
        assert_eq!(fs::read(root.child(install::MANAGED)?)?, old);
        assert_eq!(fs::read(root.child("config/example.toml")?)?, b"old");
        assert!(!minecraft_core::transaction::needs_recovery(&root)?);
    }
    Ok(())
}

#[test]
fn upgrade_without_start_saves_restore_point_without_booting_fake_java() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("offline"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    pack::fixture(&root)?;
    let archive = tmp.path().join("release.mrpack");
    let empty = Decisions::new();
    pack::create(&archive, "1", &[("config/game.toml", "first")])?;
    pack::review(&root, &archive, &web)?.apply(&web, &empty, false, &Job::default())?;
    let props = fs::read(root.child("server.properties")?)?;
    let untouched = root.dir("world")?.child("level.dat")?;
    fs::write(&untouched, b"saved game")?;
    let before = fs::metadata(&untouched)?.created()?;
    pack::create(&archive, "2", &[("config/game.toml", "second")])?;
    let current = pack::review(&root, &archive, &web)?;
    let done = current.install(&web, &empty, Start::default(), &Job::default())?;
    assert!(done.backup.is_some() && done.process().is_none());
    assert_eq!(fs::read(&untouched)?, b"saved game");
    assert_eq!(fs::metadata(&untouched)?.created()?, before);
    assert_eq!(fs::read(root.child("config/game.toml")?)?, b"second");
    assert_eq!(fs::read(root.child("server.properties")?)?, props);
    assert!(!root.child("logs")?.exists());
    assert!(
        state::verify(&root, Kind::Server, &Job::default())?
            .modified
            .is_empty()
    );
    Ok(())
}

#[test]
fn an_unbootable_installation_never_replaces_the_previous_server() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("server"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    pack::fixture(&root)?;
    let zip = tmp.path().join("pack.mrpack");
    pack::create(&zip, "v1", &[("config/test.txt", "new")])?;
    let plan = pack::review(&root, &zip, &web)?;
    let error = plan
        .install(
            &web,
            &Decisions::new(),
            Start {
                test_before_update: true,
                ..Default::default()
            },
            &Job::default(),
        )
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("Java"), "{error:#}");
    assert!(!root.child("config/test.txt")?.exists());
    assert!(state::read(&root, Kind::Server)?.is_none());
    assert_eq!(fs::read(root.child("server.jar")?)?, b"fixture");
    Ok(())
}

#[test]
#[ignore = "Boots only the QA copy of vanilla Minecraft and Java, with its existing EULA acceptance"]
fn private_server_validation_boot_and_handoff() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("Server under review"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let source = Root::open(Path::new(&std::env::var("MC_QA_SERVER")?))?;
    ensure!(
        install::server_version(&source)?.as_deref() == Some("1.21.1")
            && install::eula_accepted(&source)?,
        "Requires an existing accepted QA installation"
    );
    let job = Job::default();
    for name in ["server.jar", "eula.txt"] {
        fs::copy(source.child(name)?, root.child(name)?)?;
    }
    let java = "java/java-21";
    for (name, from) in archive::files(&Root::open(&source.child(java)?)?, |_| true, &job)? {
        let dest = format!("{java}/{name}");
        root.dir(dest.rsplit_once('/').unwrap().0)?;
        fs::copy(from, root.child(&dest)?)?;
    }
    pack::record_server(&root)?;
    let runtime = pack::runtime()?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let mut server = Server {
        max_ram: 2,
        network_access: "loopback".into(),
        port,
        ..Default::default()
    };
    runtime.server_config(&mut server);
    server.save(&root)?;
    fs::write(
        root.child("server.properties")?,
        format!(
            "server-ip=127.0.0.1\nserver-port={port}\nview-distance=3\nsimulation-distance=3\nlevel-type=minecraft\\:flat\ngenerate-structures=false\nmotd=Private validation\n"
        ),
    )?;
    let path = tmp.path().join("pack.mrpack");
    pack::create(&path, "v1", &[("config/validation.txt", "v1")])?;
    let plan = pack::review(&root, &path, &web)?;
    let mut installed = plan.install(
        &web,
        &Decisions::new(),
        Start {
            running: true,
            ..Default::default()
        },
        &job,
    )?;
    let process = installed.process().expect("running server");
    assert_eq!(process.state(), State::Running);
    assert_eq!(fs::read(root.child("config/validation.txt")?)?, b"v1");
    assert!(state::read(&root, Kind::Server)?.is_some());
    assert!(minecraft_core::transaction::Batch::start(&root).is_err());
    installed.stop()?;
    assert!(minecraft_core::transaction::Batch::start(&root).is_ok());
    assert!(fs::read_to_string(root.child("server.properties")?)?.contains("Private validation"));
    let name = installed.backup.as_ref().unwrap().name.clone();
    let restored = minecraft_core::packs::plan::rollback_verified(&root, &name, &web, false, &job)?;
    assert!(restored.process().is_none());
    assert!(state::read(&root, Kind::Server)?.is_none());
    assert!(!root.child("config/validation.txt")?.try_exists()?);
    assert_eq!(state::history(&root)?[0]["action"], "Rollback");
    assert!(fs::read_to_string(root.child("server.properties")?)?.contains("Private validation"));
    Ok(())
}

#[test]
fn late_file_in_a_new_destination_is_never_overwritten() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("new"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let zip = tmp.path().join("pack.mrpack");
    pack::create(&zip, "v1", &[("config/test.txt", "new")])?;
    let plan = pack::review(&root, &zip, &web)?;
    fs::write(root.child("mine.txt")?, b"keep")?;
    let error = plan
        .install(
            &web,
            &Decisions::new(),
            Start {
                new_server: true,
                accept: true,
                ..Default::default()
            },
            &Job::default(),
        )
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("empty"), "{error:#}");
    assert_eq!(fs::read(root.child("mine.txt")?)?, b"keep");
    assert!(!root.child("eula.txt")?.exists());
    assert!(!root.child("backups")?.exists());
    Ok(())
}
