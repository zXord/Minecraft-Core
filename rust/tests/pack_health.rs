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
        .install(&web, &Decisions::new(), Start::default(), &Job::default())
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
