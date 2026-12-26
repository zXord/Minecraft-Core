use super::*;
use crate::{management::Management, profile::Server};
use std::fs;

const AFTER: &str = "Import data after setup";

fn click_modal(w: &mut Window, text: &str) {
    let (_, rect) = w
        .output
        .iter()
        .rev()
        .find(|(s, _)| s == text)
        .unwrap_or_else(|| panic!("Missing {text} in {:?}", w.output));
    let point = rect.center();
    assert!(Rect::from_min_size(Pos2::ZERO, w.size).contains(point));
    w.click_at(point);
}

#[test]
fn opt_in_is_transient_and_settings_can_reopen_a_selective_import() -> Result<()> {
    for size in [egui::vec2(980., 680.), egui::vec2(1366., 768.)] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let launcher = base.dir("launcher")?;
        let mut w = Window::open(&launcher)?;
        w.size = size;
        w.app.setup_versions = Some((std::time::Instant::now(), vec!["1.21.1".into()]));
        w.settle();
        w.click("Play Minecraft");
        w.app.setup.name = "Snowfall".into();
        w.app.setup.mc = "1.21.1".into();
        w.app.setup.releases = vec!["1.21.1".into()];
        w.settle();
        assert!(!w.app.setup.import_after);
        w.click(AFTER);
        assert!(w.app.setup.import_after);
        let dest = w.app.setup.destination()?;
        assert!(!dest.exists());
        w.click("Create profile");
        w.expect("Import game data");
        w.expect("Choose folder");
        click_modal(&mut w, "Cancel");
        assert!(!w.app.import_visible());
        w.click("Profile settings");
        w.click("Game files");
        w.click("Import data…");
        w.expect("Choose folder");
        w.app
            .choose_directory_with(crate::desktop::picker::Purpose::Import, || None);
        w.settle();
        w.expect("Choose folder");
        let empty = base.dir("Wrong folder")?;
        w.app
            .choose_directory_with(crate::desktop::picker::Purpose::Import, move || {
                Some(empty.path().into())
            });
        w.settle();
        w.expect("Choose folder");
        ensure!(
            w.output
                .iter()
                .any(|(s, _)| s.contains("No supported game data"))
        );
        assert!(!dest.join("options.txt").exists());
        let old = base.dir("Original")?;
        fs::write(old.child("options.txt")?, b"fov:0.4")?;
        fs::write(old.child("servers.dat")?, b"favourites")?;
        fs::write(old.child("launcher_accounts.json")?, b"ignored")?;
        let selected = old.path().to_owned();
        w.app
            .choose_directory_with(crate::desktop::picker::Purpose::Import, move || {
                Some(selected)
            });
        w.settle();
        w.expect("Review import");
        w.expect("Game settings");
        assert!(!dest.join("options.txt").exists());
        click_modal(&mut w, "View");
        w.expect("2 of 2 selected");
        click_modal(&mut w, "servers.dat");
        w.expect("1 of 2 selected");
        click_modal(&mut w, "Done");
        w.expect("Review import");
        click_modal(&mut w, "Import data");
        w.expect("Import complete");
        click_modal(&mut w, "Done");
        assert_eq!(fs::read(dest.join("options.txt"))?, b"fov:0.4");
        assert!(!dest.join("servers.dat").exists());
        assert!(!dest.join("launcher_accounts.json").exists());
        assert_eq!(fs::read(old.child("servers.dat")?)?, b"favourites");
        drop(w);
        let again = Window::open(&launcher)?;
        assert!(again.app.data_import.is_none());
        assert_eq!(again.app.selected()?.name, "Snowfall");
    }
    Ok(())
}

#[test]
fn host_pack_import_defers_start_and_allows_an_explicit_replacement() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let launcher = base.dir("launcher")?;
    let mut w = Window::open(&launcher)?;
    w.size = egui::vec2(1300., 960.);
    w.app.fixture_lifecycle("new-inspection")?;
    w.app.setup.name = "Snowfall".into();
    w.settle();
    let dest = w.app.setup.destination()?;
    w.click("Review installation");
    w.expect(AFTER);
    if w.output.iter().any(|(s, _)| s == "Install server files") {
        w.click("Start server after install");
    }
    w.expect("Install and start");
    w.click(AFTER);
    assert!(w.app.setup.import_after);
    w.click("Start server after install");
    w.expect("Install, then import");
    // Provide the result of the runtime installer at the same boundary as
    // the real download. A UI test must not fetch Java or start a server.
    let game = Root::open(&dest)?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&game)?;
    w.app.pack = Default::default();
    w.app.register_setup(crate::profile::Instance::new(
        Kind::Server,
        "Snowfall",
        game.path(),
    )?)?;
    w.settle();
    w.expect("Choose folder");
    assert!(!w.app.hub.active(&w.app.id()));
    let old = base.dir("Old Server")?;
    let config = "config/oldgame.toml";
    fs::create_dir_all(dest.join("config"))?;
    fs::write(dest.join(config), b"old=1")?;
    old.dir("config")?;
    fs::write(old.child(config)?, b"old=2")?;
    w.app.review_data_folder(old.path().into())?;
    w.settle();
    w.expect("Replace changed files");
    click_modal(&mut w, "Import data");
    w.expect("Review import");
    click_modal(&mut w, "Replace changed files");
    click_modal(&mut w, "Import data");
    w.expect("Review import");
    assert_eq!(fs::read(dest.join(config))?, b"old=1");
    click_modal(
        &mut w,
        "Replace the selected files and save the originals under backups.",
    );
    click_modal(&mut w, "Import data");
    w.expect("Import complete");
    w.expect("Show previous files");
    click_modal(&mut w, "Done");
    assert_eq!(fs::read(dest.join(config))?, b"old=2");
    assert_eq!(fs::read(old.child(config)?)?, b"old=2");
    assert!(!w.app.hub.active(&w.app.id()));
    w.click("Profile settings");
    w.click("Import data…");
    w.expect("Choose folder");
    Ok(())
}

#[test]
fn slow_native_folder_picker_keeps_drawing_and_never_applies_a_late_answer() -> Result<()> {
    use crate::desktop::picker::Purpose;
    use std::{sync::mpsc, thread, time::Duration};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("launcher")?)?;
    let old = base.dir("Previous")?;
    fs::write(old.child("options.txt")?, "fov:0.7")?;
    let folder = old.path().to_owned();
    let (signal, worker) = mpsc::channel();
    let (reply, path) = mpsc::channel();
    w.app.choose_directory_with(Purpose::Import, move || {
        signal.send(thread::current().id()).unwrap();
        path.recv_timeout(Duration::from_secs(2)).ok()
    });
    assert_ne!(
        worker.recv_timeout(Duration::from_secs(3))?,
        thread::current().id()
    );
    for _ in 0..4 {
        w.tick(vec![]);
    }
    w.expect("Choose a folder in the system window");
    w.app.reload();
    reply.send(folder)?;
    w.settle();
    assert!(w.app.data_import.is_none());
    assert!(!w.app.busy());
    w.expect("Join a server");
    Ok(())
}

#[test]
fn pending_player_import_survives_switching_to_host_and_restarting_until_dismissed() -> Result<()> {
    use crate::profile::Instance;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("Host")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host)?;
    let service = Management::start(&base.dir("keys")?, &host, "host", "127.0.0.1:0".parse()?)?;
    let shared = host.dir("client/mods")?.child("example.jar")?;
    fs::write(&shared, b"required file")?;
    let profile = base.dir("launcher")?;
    let mut w = Window::open(&profile)?;
    w.click("Join a server");
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    w.tick(vec![Event::Paste(service.invite("127.0.0.1")?.link())]);
    w.settle();
    w.click(AFTER);
    w.save_client_connection()?;
    w.settle();
    assert!(
        !w.app.import_visible(),
        "Wait until the required mod is synced"
    );
    let player_id = w.app.id();
    let player = w.app.root()?;
    w.app
        .register(Instance::new(Kind::Server, "Host", host.path())?)?;
    w.settle();
    assert!(
        w.app.data_import.is_none(),
        "Never invite a client import on the host"
    );
    let host_id = w.app.id();
    w.app.select(&player_id)?;
    w.settle();
    assert!(!w.app.import_visible());
    assert!(
        w.app.data_import.is_some(),
        "Switching profiles forgot the request"
    );
    w.app.select(&host_id)?;
    drop(w);
    fs::copy(shared, player.dir("mods")?.child("example.jar")?)?;
    let mut w = Window::open(&profile)?;
    assert!(!w.app.import_visible());
    w.app.select(&player_id)?;
    w.settle();
    w.expect("Choose folder");
    click_modal(&mut w, "Cancel");
    drop(w);
    let w = Window::open(&profile)?;
    assert_eq!(w.app.id(), player_id);
    assert!(
        w.app.data_import.is_none(),
        "Cancel should dismiss the offer permanently"
    );
    Ok(())
}

#[test]
fn joining_before_pairing_waits_for_both_the_client_pack_and_game_before_import() -> Result<()> {
    with_paired_player(|_, _, _| Ok(()))
}

fn with_paired_player(test: impl FnOnce(&mut Window, &Root, &Root) -> Result<()>) -> Result<()> {
    with_pairing(false, test)
}

fn with_pairing(
    before_install: bool,
    test: impl FnOnce(&mut Window, &Root, &Root) -> Result<()>,
) -> Result<()> {
    use crate::{
        desktop::sample_pack as pack,
        job::Job,
        packs::{
            companion::{self, Descriptor},
            plan::{Review, ServerOptions},
            remote::{self, Companion, Identity},
        },
        profile::Instance,
    };
    use std::io::Write;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("launcher")?;
    let host = base.dir("host")?;
    pack::fixture(&host)?;
    let mut w = Window::open(&profile)?;
    let web = w.app.hub.web.clone();
    let job = Job::default();
    let runtime = crate::runtime::Runtime::new("1.21.1", "fabric", "0.16.12")?;
    let mut settings = Server::load(&host)?;
    runtime.server_config(&mut settings);
    settings.save(&host)?;
    let record = host.child(crate::install::RECORD)?;
    let mut header: serde_json::Value = crate::storage::read_json(&record)?;
    header["runtime"] = serde_json::to_value(&runtime)?;
    header["loader"]["family"] = "fabric".into();
    fs::copy(
        host.child("server.jar")?,
        host.child("fabric-server-launch.jar")?,
    )?;
    let mut loader = header["artifacts"][0].clone();
    loader["relativePath"] = "fabric-server-launch.jar".into();
    header["artifacts"].as_array_mut().unwrap().push(loader);
    crate::storage::write_json(&record, &header)?;
    assert_eq!(
        crate::install::verify_runtime(&host, &job)?.as_ref(),
        Some(&runtime)
    );
    let archive = base.child("example.mrpack")?;
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive)?);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", options)?;
    serde_json::to_writer(
        &mut zip,
        &serde_json::json!({
            "formatVersion":1,"game":"minecraft","versionId":"v1","name":"Example Pack",
            "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.12"},"files":[]
        }),
    )?;
    for (file, bytes) in [
        ("mods/base.jar", b"pack".to_vec()),
        ("mods/core.jar", density::jar(1)?),
        (
            "config/graphics/state.json",
            br#"{"style":"default"}"#.to_vec(),
        ),
        ("resourcepacks/theme.zip", b"theme".to_vec()),
        ("shaderpacks/light.zip", b"light".to_vec()),
    ] {
        zip.start_file(format!("overrides/{file}"), options)?;
        zip.write_all(&bytes)?;
    }
    drop(zip.finish()?);
    let mut server = remote::local(&archive, &job)?;
    server.source.identity = Identity::Modrinth {
        project_id: "example".into(),
        version_id: "v1".into(),
        artifact_set_digest: "cd".repeat(32),
    };
    let mut client = remote::local_for(&archive, Kind::Client, &job)?;
    client.source = server.source.clone();
    let options = ServerOptions {
        config: Server::load(&host)?,
        runtime: runtime.clone(),
        accept: false,
        repair: false,
        choices: vec![],
    };
    Review::server(&host, server, options, &web, &job)?.apply(
        &web,
        &Default::default(),
        false,
        &job,
    )?;
    let item = Instance::new(Kind::Server, "Host", host.path())?;
    let host_id = item.id.clone();
    let keys = base.dir("keys")?;
    let service = Management::start(&keys, &host, &host_id, "127.0.0.1:0".parse()?)?;
    w.click("Join a server");
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    w.tick(vec![Event::Paste(service.invite("127.0.0.1")?.link())]);
    w.settle();
    w.click(AFTER);
    w.save_client_connection()?;
    w.settle();
    w.expect("Waiting for the host");
    let player = w.app.root()?;
    let id = w.app.id();
    let mut pair: Descriptor = serde_json::from_value(w.app.friend.info["clientModpack"].clone())?;
    w.app.register(item)?;
    w.settle();
    assert!(w.app.data_import.is_none());
    pair.status = "ready".into();
    pair.source = Some(Companion::Modrinth {
        project_id: "example".into(),
        version_id: "v1".into(),
    });
    pair.artifact_sha256 = Some(client.bundle.sha256.clone());
    pair.runtime = client.bundle.runtime.clone();
    companion::remember(&keys, &host_id, &pair)?;
    if before_install {
        fs::copy(
            &archive,
            keys.dir("cache/objects")?.child(&client.bundle.sha256)?,
        )?;
    }
    w.app.select(&id)?;
    w.settle();
    w.expect("Download & review");
    assert!(!w.app.import_visible());
    // Supply the runtime locally. No network download, Java process or
    // real player account is needed to exercise the invitation and import.
    let java = player.dir("java/java-21")?;
    fs::write(java.dir("bin")?.child("java.exe")?, b"fixture")?;
    fs::write(java.child("release")?, b"JAVA_VERSION=\"21.0.1\"\n")?;
    let version = player.dir("versions/1.21.1")?;
    let jar = version.child("1.21.1.jar")?;
    fs::write(&jar, b"base")?;
    fs::write(
        version.child("1.21.1.json")?,
        br#"{"id":"1.21.1","libraries":[]}"#,
    )?;
    let fabric = "1.21.1-fabric0.16.12";
    crate::storage::write_json(
        &player
            .dir(&format!("versions/{fabric}"))?
            .child(&format!("{fabric}.json"))?,
        &serde_json::json!({"id":fabric, "inheritsFrom":"1.21.1", "libraries":[]}),
    )?;
    assert!(crate::client::installed(&player, &runtime)?.is_some());
    assert!(crate::install::java_path(&player, runtime.java_major)?.is_some());
    if before_install {
        return test(&mut w, &base, &player);
    }
    Review::client(&player, client, &pair, &[], &web, &job)?.apply(
        &web,
        &Default::default(),
        false,
        &job,
    )?;
    // An intact modpack is not enough when the game itself needs repair.
    fs::write(&jar, b"")?;
    w.app.reconnect();
    w.settle();
    assert!(w.app.friend.managed);
    assert!(!w.app.import_visible());
    fs::write(&jar, b"base")?;
    w.app.reconnect();
    w.settle();
    w.expect("Choose folder");
    let old = base.dir("previous/.minecraft")?;
    fs::write(old.child("options.txt")?, b"particles:1")?;
    w.app.review_data_folder(base.child("previous")?)?;
    w.settle();
    click_modal(&mut w, "Import data");
    w.expect("Import complete");
    click_modal(&mut w, "Done");
    drop(w);
    let mut w = Window::open(&profile)?;
    w.settle();
    assert!(w.app.data_import.is_none());
    assert_eq!(fs::read(player.child("mods/base.jar")?)?, b"pack");
    assert_eq!(fs::read(player.child("options.txt")?)?, b"particles:1");
    assert_eq!(fs::read(old.child("options.txt")?)?, b"particles:1");
    test(&mut w, &base, &player)
}

mod paired;
mod sharing;

#[test]
fn paired_profile_offers_import_only_after_link_and_preserves_the_connection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("Host")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host)?;
    let server = Management::start(&base.dir("cert")?, &host, "host", "127.0.0.1:0".parse()?)?;
    let invite = server.invite("127.0.0.1")?;
    let mut w = Window::open(&base.dir("launcher")?)?;
    w.click("Join a server");
    let dest = w.app.setup.destination()?;
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    w.tick(vec![Event::Paste(invite.link())]);
    w.settle();
    w.click(AFTER);
    assert!(!w.app.import_visible());
    assert!(!dest.exists());
    w.save_client_connection()?;
    w.settle();
    w.expect("Choose folder");
    // A sync can also become necessary during a pending import.
    w.app.friend.changes.missing.push("Needed.jar".to_string());
    w.app.offer_data_import(true);
    w.settle();
    assert!(!w.app.import_visible());
    assert!(w.app.review_data_folder(base.path().into()).is_err());
    w.app.friend.changes.missing.clear();
    w.settle();
    w.expect("Choose folder");
    let previous = base.dir("Instance/minecraft")?;
    fs::write(previous.child("options.txt")?, b"particles:0")?;
    fs::write(previous.child("servers.dat")?, b"old favourites")?;
    let connection = dest.join(crate::profile::CLIENT_CONFIG);
    let config = fs::read(&connection)?;
    w.app.review_data_folder(base.child("Instance")?)?;
    w.settle();
    w.expect("Skipped files");
    click_modal(&mut w, "Import data");
    w.expect("Import complete");
    click_modal(&mut w, "Done");
    assert_eq!(fs::read(&connection)?, config);
    assert_eq!(fs::read(dest.join("options.txt"))?, b"particles:0");
    assert!(!dest.join("servers.dat").exists());
    assert!(w.app.friend.session.is_some());
    w.click("Profile settings");
    w.click("Files & downloads");
    w.click("Import data…");
    w.expect("Choose folder");
    Ok(())
}

#[test]
fn fresh_host_import_checks_the_published_runtime_before_any_world_is_generated() -> Result<()> {
    use crate::{
        archive,
        control::Hub,
        desktop::sample_pack,
        job::Job,
        packs::plan::health,
        transaction::{self, Batch},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let prepared = base.dir("fixture")?;
    sample_pack::fixture(&prepared)?;
    let file = base.child("sample.mrpack")?;
    sample_pack::create(&file, "1.0", &[("config/test.toml", "enabled=true")])?;
    let hub = Hub::new(&base.dir("profiles")?, &[])?;
    sample_pack::review(&prepared, &file, &hub.web)?.apply(
        &hub.web,
        &Default::default(),
        false,
        &Job::default(),
    )?;
    let files = archive::files(
        &prepared,
        |path| {
            !transaction::internal(path)
                && !path.starts_with("backups")
                && !path.starts_with("java")
        },
        &Job::default(),
    )?;
    let rt = sample_pack::runtime()?;
    for defect in ["jar", "eula", "valid"] {
        let game = base.dir(defect)?;
        let mut batch = Batch::start(&game)?;
        for (name, path) in &files {
            match (name.as_str(), defect) {
                ("server.jar", "jar") => batch.put(name, b"wrong runtime")?,
                ("eula.txt", "eula") => batch.put(name, b"eula=false")?,
                _ => batch.copy(name, path)?,
            }
        }
        let job = Job::default();
        let result = batch.publish(&job, false, |dir, lease| {
            ensure!(lease.is_some());
            health::check_files(dir, &rt, &job)
        });
        assert!(!game.child("world")?.exists());
        if defect == "valid" {
            assert!(result?.process().is_none());
            assert!(game.child("server.jar")?.is_file());
            assert!(game.child("config/test.toml")?.is_file());
        } else {
            ensure!(result.is_err());
            assert!(!game.child("server.jar")?.exists());
            assert!(!game.child("config/test.toml")?.exists());
        }
        assert!(!transaction::needs_recovery(&game)?);
    }
    Ok(())
}

#[test]
fn imported_gameplay_never_takes_ownership_of_the_installed_server_pack() -> Result<()> {
    use crate::{
        control::Hub,
        desktop::sample_pack,
        folder_import::{Group, Review},
        job::Job,
        packs::state,
        profile::Instance,
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("host")?;
    let original = base.dir("original")?;
    let item = Instance::new(Kind::Server, "Ridge", host.path())?;
    let hub = Hub::new(&base.dir("profile")?, std::slice::from_ref(&item))?;
    sample_pack::fixture(&host)?;
    let pack = base.child("Pack.mrpack")?;
    sample_pack::create(
        &pack,
        "1.0",
        &[
            ("config/clouds.toml", "clear=true"),
            ("mods/Snow.jar", "original jar"),
            ("config/required.txt", "required pack data"),
        ],
    )?;
    sample_pack::review(&host, &pack, &hub.web)?.apply(
        &hub.web,
        &Default::default(),
        false,
        &Job::default(),
    )?;
    let installed = state::read(&host, Kind::Server)?.context("No managed pack")?;
    let staged =
        crate::packs::plan::health::check_files(&host, &installed.runtime, &Job::default())?;
    assert!(staged.process().is_none());
    assert!(!host.child("world")?.exists());
    fs::write(
        original.dir("config")?.child("clouds.toml")?,
        b"clear=false",
    )?;
    fs::write(original.child("config/required.txt")?, b"must stay out")?;
    fs::write(original.dir("mods")?.child("Snow.jar")?, b"changed mod")?;
    fs::write(
        original.child("server.properties")?,
        b"level-name=Previous\nserver-port=12345\n",
    )?;
    fs::write(
        original.dir("Previous")?.child("level.dat")?,
        fastnbt::to_bytes(
            &serde_json::json!({"Data":{"Version":{"Name":"1.21.1"},"version":19133}}),
        )?,
    )?;
    fs::write(
        original.dir("Previous/playerdata")?.child("one.dat")?,
        b"player",
    )?;
    let mut plan = Review::inspect(&hub, &item.id, None, original.path(), &Job::default())?;
    let group = plan
        .groups
        .iter_mut()
        .find(|g| g.kind == Group::Replacements)
        .context("Missing editable pack settings")?;
    assert_eq!(group.rows.len(), 1);
    group.select_all(true);
    assert_eq!(plan.totals().originals, 1);
    let receipt = plan.apply(&hub, None, &Job::default())?;
    let saved = Root::open(&receipt.recovery.unwrap())?;
    assert_eq!(fs::read(saved.child("config/clouds.toml")?)?, b"clear=true");
    assert_eq!(fs::read(host.child("config/clouds.toml")?)?, b"clear=false");
    assert_eq!(fs::read(host.child("mods/Snow.jar")?)?, b"original jar");
    assert_eq!(
        fs::read(host.child("config/required.txt")?)?,
        b"required pack data"
    );
    assert_eq!(
        fs::read(host.child("world/playerdata/one.dat")?)?,
        b"player"
    );
    assert!(fs::read_to_string(host.child("server.properties")?)?.contains("25565"));
    let kept = state::read(&host, Kind::Server)?.context("Lost pack metadata")?;
    assert_eq!(kept.fingerprint()?, installed.fingerprint()?);
    assert_eq!(kept.entries, installed.entries);
    assert_eq!(kept.manifest, installed.manifest);
    assert_eq!(kept.revision, installed.revision);
    let report = state::verify(&host, Kind::Server, &Job::default())?;
    assert!(!report.requires_repair(), "{report:?}");
    Ok(())
}
