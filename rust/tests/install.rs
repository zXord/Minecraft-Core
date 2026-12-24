use anyhow::{Context, Result};
use minecraft_core::{
    install,
    job::Job,
    net::Web,
    profile::Server,
    runtime::Runtime,
    storage::{Root, write_json},
};
use serde_json::json;
use std::{fs, io::Write};
use tempfile::tempdir;

#[test]
fn existing_managed_java_is_used_only_for_the_requested_release() -> Result<()> {
    let tmp = tempdir()?;
    let r = Root::open(tmp.path())?;
    r.dir("java/java-21/bin")?;
    fs::write(r.child("java/java-21/bin/java.exe")?, b"test")?;
    fs::write(
        r.child("java/java-21/release")?,
        "JAVA_VERSION=\"21.0.13\"\n",
    )?;
    assert_eq!(
        install::java_path(&r, 21)?,
        Some(r.child("java/java-21/bin/java.exe")?)
    );
    assert_eq!(install::java_path(&r, 17)?, None);
    fs::write(
        r.child("java/java-21/release")?,
        "JAVA_VERSION=\"17.0.9\"\n",
    )?;
    assert_eq!(install::java_path(&r, 21)?, None);
    Ok(())
}

#[test]
fn exact_forge_and_neoforge_build_lists_exclude_neighboring_minecraft_releases() -> Result<()> {
    let forge = "<versions><version>1.20.1-47.2.9</version><version>1.20-46.0.1</version><version>1.20.1-47.2.11</version></versions>";
    assert_eq!(
        install::parse_forge_versions(forge, "forge", "1.20.1")?,
        ["47.2.11", "47.2.9"]
    );
    let neo = "<versions><version>21.1.125</version><version>21.10.4</version><version>21.1.183</version></versions>";
    assert_eq!(
        install::parse_forge_versions(neo, "neoforge", "1.21.1")?,
        ["21.1.183", "21.1.125"]
    );
    Ok(())
}

#[test]
fn existing_server_jar_version_and_runtime_record_are_checked_from_disk() -> Result<()> {
    let tmp = tempdir()?;
    let r = Root::open(tmp.path())?;
    let mut zip = zip::ZipWriter::new(fs::File::create(r.child("server.jar")?)?);
    zip.start_file("version.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(br#"{"id":"1.20.4","java_version":17}"#)?;
    zip.finish()?;
    assert_eq!(install::server_version(&r)?.as_deref(), Some("1.20.4"));
    r.dir(".minecraft-core-state")?;
    let record = json!({"formatVersion":1,"runtime":Runtime::new("1.20.4","vanilla","")?,
        "loader":{"family":"vanilla","serverJar":"server.jar"},
        "artifacts":[{"relativePath":"server.jar","size":3,"sha256":"0".repeat(64),"sha512":"0".repeat(128)}]});
    write_json(&r.child(".minecraft-core-state/runtime.json")?, &record)?;
    assert!(install::verify_runtime(&r, &Job::default()).is_err());
    Ok(())
}

#[test]
fn unmanaged_setup_cannot_replace_an_existing_pack_or_accept_the_eula_implicitly() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let runtime = Runtime::new("1.21.1", "vanilla", "")?;
    let err = install::install_server(
        &root,
        &web,
        &Server::default(),
        &runtime,
        false,
        &Job::default(),
    )
    .err()
    .context("missing EULA check")?;
    assert!(err.to_string().contains("EULA"), "{err}");
    assert!(!root.child("eula.txt")?.exists());
    root.dir(".minecraft-core-state")?;
    fs::write(root.child(".minecraft-core-state/modpack.json")?, b"{}")?;
    let err = install::install_server(
        &root,
        &web,
        &Server::default(),
        &runtime,
        true,
        &Job::default(),
    )
    .err()
    .context("missing managed check")?;
    assert!(err.to_string().to_lowercase().contains("modpack"), "{err}");
    assert!(!root.child("eula.txt")?.exists());
    Ok(())
}

#[test]
#[ignore = "Reads public provider metadata"]
fn public_versions_and_loader_manifests() -> Result<()> {
    let temp = tempdir()?;
    let web = Web::new(&Root::open(temp.path())?)?;
    assert!(install::versions(&web, false)?.contains(&"1.21.1".into()));
    for (loader, mc) in [
        ("forge", "1.20.1"),
        ("neoforge", "1.21.1"),
        ("fabric", "1.21.1"),
        ("quilt", "1.20.1"),
    ] {
        let found = install::loaders(&web, loader, mc)?;
        assert!(!found.is_empty(), "{loader} {mc}");
        println!("{loader} {mc} {} builds", found.len());
    }
    Ok(())
}

#[test]
#[ignore = "Downloads the latest release server and its Java runtime. Does not start the server."]
fn latest_server_can_prepare_with_fresh_java() -> Result<()> {
    let temp = tempdir()?;
    let base = Root::open(temp.path())?;
    let root = base.dir("new-server")?;
    let web = Web::new(&base.dir("launcher")?)?;
    let job = Job::default();
    let versions = install::versions(&web, false)?;
    let latest = versions
        .first()
        .context("Missing latest Minecraft version")?;
    let requested = Runtime::new(latest, "vanilla", "")?;
    let staged = install::prepare(&root, &web, &requested, &job)?;
    let major = staged.runtime.java_major;
    let java = install::ensure_java(&root, major, &web, &job)?;
    assert_eq!(install::available_java(&root, major)?, Some(java.clone()));
    assert_eq!(
        install::verify_runtime(&staged.root, &job)?,
        Some(staged.runtime)
    );
    assert!(staged.root.child("server.jar")?.is_file() && java.is_file());
    assert!(!root.child("eula.txt")?.exists());
    println!("Prepared and verified Minecraft {latest} with Java {major}");
    Ok(())
}

#[test]
#[ignore = "Installs a disposable official server. Requires an existing same-version QA EULA file."]
fn real_vanilla_install_and_boot() -> Result<()> {
    use minecraft_core::{
        process::{Launch, Process, State},
        profile::Kind,
    };
    use std::{
        net::TcpListener,
        time::{Duration, Instant},
    };
    let dir = tempdir()?;
    let r = Root::open(dir.path())?;
    let profile = tempdir()?;
    let web = Web::new(&Root::open(profile.path())?)?;
    let fixture = Root::open(std::path::Path::new(&std::env::var("MC_QA_SERVER")?))?;
    assert_eq!(
        install::server_version(&fixture)?.as_deref(),
        Some("1.21.1")
    );
    fs::copy(fixture.child("eula.txt")?, r.child("eula.txt")?)?;
    let runtime = Runtime::new("1.21.1", "vanilla", "")?;
    let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
    let server = Server {
        port,
        max_ram: 2,
        network_access: "loopback".into(),
        ..Default::default()
    };
    let job = Job::default();
    let s = install::install_server(&r, &web, &server, &runtime, false, &job)?;
    assert_eq!(install::verify_runtime(&r, &job)?, Some(runtime));
    assert_eq!(s.port, port);
    let launch = Launch {
        kind: Kind::Server,
        root: r.clone(),
        java: install::ensure_java(&r, 21, &web, &job)?,
        args: minecraft_core::runtime::server_args(&r, &s)?,
        restart: Default::default(),
    };
    let started = Instant::now();
    let process = Process::start(launch)?;
    while process.state() == State::Starting && started.elapsed() < Duration::from_secs(180) {
        std::thread::sleep(Duration::from_millis(250));
    }
    let status = process.snapshot();
    if status.state != State::Running {
        let _ = process.stop();
        anyhow::bail!(
            "Server did not start: {:?}",
            status.lines.iter().rev().take(12).collect::<Vec<_>>()
        );
    }
    println!("Server ready in {:.2}s", started.elapsed().as_secs_f32());
    process.command("list")?;
    process.stop()?;
    while process.active() && started.elapsed() < Duration::from_secs(260) {
        std::thread::sleep(Duration::from_millis(200));
    }
    let result = process.snapshot();
    if process.active() {
        process.kill()?;
        anyhow::bail!("Graceful shutdown timed out");
    }
    assert_eq!(result.state, State::Stopped);
    assert_eq!(result.exit, Some(0));
    assert!(
        result
            .lines
            .iter()
            .any(|line| line.contains("players online"))
    );
    assert!(r.child("world/level.dat")?.is_file());
    Ok(())
}

#[test]
fn new_neoforge_numbering_and_ordered_release_lists_do_not_cross_minor_versions() -> Result<()> {
    let raw = "<versions><version>26.1.0.3</version><version>26.1.1.9</version><version>26.1.0.22-beta</version><version>26.2.0.3</version></versions>";
    assert_eq!(
        install::parse_forge_versions(raw, "neoforge", "26.1")?,
        ["26.1.0.22-beta", "26.1.0.3"]
    );
    assert_eq!(
        install::parse_forge_versions(raw, "neoforge", "26.1.1")?,
        ["26.1.1.9"]
    );
    assert!(install::parse_forge_versions(raw, "neoforge", "1.21.1.1").is_err());
    assert!(install::parse_forge_versions(raw, "neoforge", "26.1-pre").is_err());
    Ok(())
}

#[test]
fn importing_a_bare_jar_reads_the_existing_port_and_loopback_binding_without_writing() -> Result<()>
{
    let tmp = tempdir()?;
    let r = Root::open(tmp.path())?;
    let mut zip = zip::ZipWriter::new(fs::File::create(r.child("minecraft_server.jar")?)?);
    zip.start_file("version.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(br#"{"id":"1.21.1","java_version":21}"#)?;
    zip.finish()?;
    let original = b"server-port=25618\r\nserver-ip=127.0.0.1\r\n";
    fs::write(r.child("server.properties")?, original)?;
    let server = Server::load(&r)?;
    assert_eq!(server.port, 25618);
    assert_eq!(server.network_access, "loopback");
    assert_eq!(server.version.as_deref(), Some("1.21.1"));
    assert!(
        minecraft_core::runtime::server_args(&r, &server)?.contains(&"minecraft_server.jar".into())
    );
    assert_eq!(fs::read(r.child("server.properties")?)?, original);
    assert!(!r.child(".minecraft-core.json")?.exists());
    Ok(())
}

#[test]
fn imported_forge_layout_is_detected_without_executing_any_scripts() -> Result<()> {
    let tmp = tempdir()?;
    let r = Root::open(tmp.path())?;
    let folder = r.dir("libraries/net/minecraftforge/forge/1.20.1-47.4.0")?;
    fs::write(folder.child("win_args.txt")?, b"--launchTarget forgeserver")?;
    fs::write(r.child("run.bat")?, b"unused")?;
    let server = Server::load(&r)?;
    assert_eq!(server.loader_name(), "forge");
    assert_eq!(server.version.as_deref(), Some("1.20.1"));
    assert_eq!(server.loader_version.as_deref(), Some("47.4.0"));
    let args = minecraft_core::runtime::server_args(&r, &server)?;
    assert!(args.iter().any(|a| a.ends_with("/win_args.txt")));
    assert_eq!(args.last().unwrap(), "nogui");
    Ok(())
}

#[test]
#[ignore = "Real 1.21.1 vanilla to Fabric change with a shared mod, full backup and restore. Needs accepted QA EULA."]
fn real_reviewed_version_change_and_full_restore() -> Result<()> {
    use minecraft_core::{
        backup::{self, Scope},
        catalog,
        mods::{Location, Store, transition::Transition},
        profile::Kind,
    };
    let dir = tempdir()?;
    let root = Root::open(dir.path())?;
    let game = root.dir("server")?;
    let web = Web::new(&root.dir("profile")?)?;
    let donor = Root::open(std::path::Path::new(&std::env::var("MC_QA_SERVER")?))?;
    assert_eq!(install::server_version(&donor)?.as_deref(), Some("1.21.1"));
    assert!(install::eula_accepted(&donor)?);
    fs::copy(donor.child("eula.txt")?, game.child("eula.txt")?)?;
    let job = Job::default();
    let vanilla = Runtime::new("1.21.1", "vanilla", "")?;
    let server = Server {
        network_access: "loopback".into(),
        ..Default::default()
    };
    let settings = install::install_server(&game, &web, &server, &vanilla, false, &job)?;
    let builds = install::loaders(&web, "fabric", "1.21.1")?;
    let target = Runtime::new("1.21.1", "fabric", builds.first().context("Fabric builds")?)?;
    let candidates = catalog::versions(&web, "sodium", "mod", "1.21.1", "fabric")?;
    let mut stable = candidates.iter().filter(|v| v.channel == "release");
    let latest = stable.next().context("Missing stable Sodium release")?;
    let prior = stable.next().context("Need two different releases")?;
    let store = Store::new(&game, Kind::Server);
    store.install(&[Location::Shared], &web, prior, None, &job)?;
    fs::write(game.dir("world")?.child("level.dat")?, b"test level")?;
    let review = Transition::review(&game, &target, &web, &job)?;
    println!("Reviewed {}", review.summary());
    assert!(review.summary().contains(&latest.file));
    let next =
        install::change_server_version(&game, &web, &settings, &target, Some(&review), &job)?;
    assert_eq!(next.loader_name(), "fabric");
    assert_eq!(install::verify_runtime(&game, &job)?, Some(target.clone()));
    assert!(
        store
            .list(Location::Shared, &job)?
            .iter()
            .any(|item| item.version_id == latest.id)
    );
    assert_eq!(fs::read(game.child("world/level.dat")?)?, b"test level");
    let before = backup::list(&game)?
        .into_iter()
        .find(|b| b.trigger == "before-version-change")
        .context("Missing backup")?;
    println!("Full backup {} bytes", before.size);
    assert!(backup::restore(&game, &before.name, Scope::Full, &job)?.is_some());
    assert_eq!(install::verify_runtime(&game, &job)?, Some(vanilla));
    assert_eq!(Server::load(&game)?.loader_name(), "vanilla");
    let items = store.list(Location::Shared, &job)?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].version_id, prior.id);
    assert!(!game.child("fabric-server-launch.jar")?.exists());
    assert_eq!(fs::read(game.child("world/level.dat")?)?, b"test level");
    let current = Server::load(&game)?;
    let review = Transition::review(&game, &target, &web, &job)?;
    let before = backup::list(&game)?;
    install::update_reviewed_server(&game, &web, &current, &target, &review, false, &job)?;
    assert_eq!(backup::list(&game)?, before);
    assert_eq!(install::verify_runtime(&game, &job)?, Some(target));
    assert_eq!(fs::read(game.child("world/level.dat")?)?, b"test level");
    Ok(())
}

#[test]
fn later_server_launch_and_health_use_the_installed_java_for_snapshots() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let mc = "24w40a";
    let mut rt = Runtime::new(mc, "vanilla", mc)?;
    rt.java_major = 21;
    root.dir(".minecraft-core-state")?;
    write_json(
        &root.child(install::RECORD)?,
        &json!({"formatVersion":1,"runtime":rt,"loader":{"family":"vanilla"}}),
    )?;
    let config = Server::load(&root)?;
    assert_eq!(
        minecraft_core::control::runtime(&root, &config)?.java_major,
        21
    );
    assert_eq!(install::server_java(&root, mc)?, 21);
    assert_eq!(
        install::server_java(&root, "1.16.5")?,
        8,
        "metadata for a different release must not leak into a version change"
    );
    fs::remove_file(root.child(install::RECORD)?)?;
    let mut jar = zip::ZipWriter::new(fs::File::create(root.child("server.jar")?)?);
    jar.start_file("version.json", zip::write::SimpleFileOptions::default())?;
    jar.write_all(br#"{"id":"24w40a","java_version":21}"#)?;
    jar.finish()?;
    assert_eq!(install::server_java(&root, mc)?, 21);
    assert_eq!(install::server_java(&root, "1.18.2")?, 17);
    Ok(())
}

#[test]
fn copied_server_carries_its_java_requirement_until_the_version_changes() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let path = root.child(minecraft_core::profile::SERVER_CONFIG)?;
    write_json(
        &path,
        &json!({"version":"24w40a","javaVersion":"21","javaComponent":"java-runtime-delta","other":true}),
    )?;
    let mut config = Server::load(&root)?;
    assert_eq!(install::server_java(&root, "24w40a")?, 21);
    assert_eq!(install::server_java(&root, "1.16.5")?, 8);
    Runtime::new("1.18.2", "vanilla", "")?.server_config(&mut config);
    config.save(&root)?;
    assert_eq!(config.extra["javaVersion"], 17);
    assert!(!config.extra.contains_key("javaComponent"));
    assert_eq!(config.extra["other"], true);
    assert_eq!(install::server_java(&root, "24w40a")?, 8);
    Ok(())
}

#[test]
fn bundled_server_recognizes_both_metadata_layouts_and_the_java_class_fallback() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    root.dir("libraries")?;
    fs::write(
        root.child("fabric-server-launcher.properties")?,
        "serverJar=libraries/game.jar\n",
    )?;
    let path = root.child("libraries/game.jar")?;
    let mut jar = zip::ZipWriter::new(fs::File::create(&path)?);
    let options = zip::write::SimpleFileOptions::default();
    jar.start_file("version.json", options)?;
    jar.write_all(br#"{"id":"24w40a","javaVersion":{"majorVersion":21}}"#)?;
    jar.finish()?;
    assert_eq!(install::server_version(&root)?.as_deref(), Some("24w40a"));
    assert_eq!(install::server_java(&root, "24w40a")?, 21);
    let mut jar = zip::ZipWriter::new(fs::File::create(&path)?);
    jar.start_file("META-INF/versions.list", options)?;
    jar.write_all(b"hash\t25w02a\t25w02a/server-25w02a.jar\n")?;
    jar.start_file("net/minecraft/bundler/Main.class", options)?;
    jar.write_all(b"\xca\xfe\xba\xbe\0\0\0\x41")?;
    jar.finish()?;
    assert_eq!(install::server_version(&root)?.as_deref(), Some("25w02a"));
    assert_eq!(install::server_java(&root, "25w02a")?, 21);
    fs::write(
        root.child("fabric-server-launcher.properties")?,
        "serverJar=../game.jar\n",
    )?;
    let mut jar = zip::ZipWriter::new(fs::File::create(root.child("server.jar")?)?);
    jar.start_file("META-INF/versions/1.19.2/server-1.19.2.jar", options)?;
    jar.finish()?;
    assert_eq!(install::server_version(&root)?.as_deref(), Some("1.19.2"));
    Ok(())
}

#[test]
fn a_copied_loader_configuration_cannot_change_the_verified_managed_launch_target() -> Result<()> {
    let rt = Runtime::new("1.21.1", "forge", "52.1.22")?;
    let mut config = Server::default();
    rt.server_config(&mut config);
    assert!(rt.matches(&config));
    config.loader_version = Some("52.1.21".into());
    assert!(!rt.matches(&config));
    config.loader_version = None;
    assert!(!rt.matches(&config));
    let vanilla = Runtime::new("1.21.1", "vanilla", "")?;
    vanilla.server_config(&mut config);
    assert!(vanilla.matches(&config));
    Ok(())
}
