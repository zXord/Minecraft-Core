use anyhow::Result;
use minecraft_core::{
    job::Job,
    management::{Invite, Management, Session},
    profile::Server,
    storage::{Root, write_json},
};
use std::fs;
use tempfile::tempdir;

#[test]
fn invite_requires_a_host_secret_and_exact_certificate_pin_and_handles_ipv6() -> Result<()> {
    let pin = "ab".repeat(32);
    let invite = Invite::parse(&format!("mccore://[::1]:1337/#s=test%2Bsecret&fp={pin}"))?;
    assert_eq!(invite.host, "::1");
    assert_eq!(invite.port, 1337);
    assert_eq!(invite.secret, "test+secret");
    assert_eq!(invite.pin, pin);
    let second = Invite::parse(&invite.link())?;
    assert_eq!(second.secret, invite.secret);
    assert_eq!(second.host, "::1");
    for bad in [
        "https://example.com/#secret=x",
        "https://example.com/#secret=x&fp=invalid",
        "http://user@example.com",
        "file:///folder",
        "https://example.com:0/",
    ] {
        assert!(Invite::parse(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn local_host_checks_the_invite_and_pin_rotates_sessions_and_syncs_only_approved_files()
-> Result<()> {
    let tmp = tempdir()?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let server = Root::create(&tmp.path().join("server"))?;
    let client = Root::create(&tmp.path().join("client"))?;
    Server {
        version: Some("1.21.1".into()),
        max_ram: 3,
        management_port: 8091,
        ..Default::default()
    }
    .save(&server)?;
    fs::write(
        server.child("server.properties")?,
        b"motd=Test\nserver-port=25589\nrcon.password=private\n",
    )?;
    server.dir("client/mods")?;
    server.dir("client/resourcepacks")?;
    fs::write(server.child("client/mods/Example.jar")?, b"abc")?;
    fs::write(server.child("client/mods/Opt.jar")?, b"optional")?;
    fs::write(server.child("client/mods/do-not-serve.txt")?, b"no")?;
    fs::write(server.child("client/resourcepacks/Sky.zip")?, b"resources")?;
    let config = profile.dir("config")?;
    write_json(
        &config.child("mod-categories.json")?,
        &json!([{"modId":"Opt.jar","required":false}]),
    )?;
    let host = Management::start(&profile, &server, "server-1", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    let mut other = invite.clone();
    other.secret.push('a');
    assert!(Session::register(&other, "client-1", "Friend").is_err());
    other = invite.clone();
    other.pin = "00".repeat(32);
    assert!(Session::register(&other, "client-1", "Friend").is_err());
    let session = Session::register(&invite, "client-1", "Friend")?;
    let data = session.info()?;
    assert_eq!(data["minecraftPort"], "25589");
    assert_eq!(data["minecraftVersion"], "1.21.1");
    assert!(data.get("clientModpack").is_some_and(|v| v.is_null()));
    assert!(!data.to_string().contains("private"));
    assert_eq!(data["requiredMods"].as_array().unwrap().len(), 1);
    assert_eq!(data["requiredMods"][0]["fileName"], "Example.jar");
    assert_eq!(
        data["requiredMods"][0]["checksum"],
        "900150983cd24fb0d6963f7d28e17f72"
    );
    assert_eq!(data["allClientMods"].as_array().unwrap().len(), 2);
    session.save(&client)?;
    assert!(!fs::read_to_string(client.child("client-config.json")?)?.contains(&invite.secret));
    let next = Session::reconnect(&client)?;
    assert!(session.info().is_err());
    assert_eq!(next.sync(&client, &[], &Job::default())?, 1);
    assert_eq!(fs::read(client.child("mods/Example.jar")?)?, b"abc");
    assert!(!client.child("mods/Opt.jar")?.exists());
    assert_eq!(next.sync(&client, &["Opt.jar".into()], &Job::default())?, 1);
    assert_eq!(fs::read(client.child("mods/Opt.jar")?)?, b"optional");
    fs::write(client.child("mods/Example.jar")?, b"manually changed")?;
    assert!(next.sync(&client, &[], &Job::default()).is_err());
    assert_eq!(
        fs::read(client.child("mods/Example.jar")?)?,
        b"manually changed"
    );
    next.disconnect()?;
    assert!(next.info().is_err());
    host.stop();
    let restarted = Management::start(&profile, &server, "server-1", "127.0.0.1:0".parse()?)?;
    let second = restarted.invite("localhost")?;
    assert_eq!(second.pin, invite.pin);
    assert_eq!(second.secret, invite.secret);
    restarted.stop();
    Ok(())
}

use serde_json::json;

#[cfg(windows)]
#[test]
fn sync_removes_only_owned_withdrawn_files_and_leaves_personal_files_alone() -> Result<()> {
    let tmp = tempdir()?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let server = Root::create(&tmp.path().join("server"))?;
    let client = Root::create(&tmp.path().join("client"))?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let shared = server.dir("client/mods")?;
    let local = client.dir("mods")?;
    fs::write(shared.child("a.jar")?, b"one")?;
    fs::write(local.child("personal.jar")?, b"mine")?;
    fs::write(shared.child("personal.jar")?, b"mine")?;
    let host = Management::start(&profile, &server, "server-1", "127.0.0.1:0".parse()?)?;
    let auth = Session::register(&host.invite("127.0.0.1")?, "client-1", "Friend")?;
    let job = Job::default();
    assert_eq!(auth.sync(&client, &[], &job)?, 1);
    fs::remove_file(shared.child("a.jar")?)?;
    fs::remove_file(shared.child("personal.jar")?)?;
    auth.sync(&client, &[], &job)?;
    assert!(!local.child("a.jar")?.exists());
    assert!(local.child("personal.jar")?.exists());
    fs::write(shared.child("a.jar")?, b"new")?;
    fs::write(local.child("a.jar.disabled")?, b"mine")?;
    assert!(auth.sync(&client, &[], &job).is_err());
    assert!(!local.child("a.jar")?.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn the_selected_mod_source_never_silently_switches_to_the_host() -> Result<()> {
    use minecraft_core::{control::Source, net::Web};
    let tmp = tempdir()?;
    let p = Root::create(&tmp.path().join("profile"))?;
    let server = Root::create(&tmp.path().join("game"))?;
    let client = Root::create(&tmp.path().join("client"))?;
    let web = Web::new(&p)?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    fs::write(
        server.dir("client/mods")?.child("manual.jar")?,
        b"not on Modrinth",
    )?;
    let host = Management::start(&p, &server, "host", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&host.invite("127.0.0.1")?, "user", "Player")?;
    let job = Job::default();
    assert!(
        session
            .sync_from(&client, &[], Source::Modrinth, &web, &job)
            .is_err()
    );
    assert!(!client.child("mods/manual.jar")?.exists());
    assert_eq!(
        session.sync_from(&client, &[], Source::Server, &web, &job)?,
        1
    );
    assert_eq!(
        fs::read(client.child("mods/manual.jar")?)?,
        b"not on Modrinth"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn play_screen_asset_actions_apply_only_the_reviewed_group() -> Result<()> {
    use minecraft_core::management::AssetAction;
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let server = root.dir("game")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let client = root.dir("client")?;
    let host = Management::start(
        &root.dir("profile")?,
        &server,
        "server",
        "127.0.0.1:0".parse()?,
    )?;
    let auth = Session::register(&host.invite("127.0.0.1")?, "friend", "Guest")?;
    let shared = server.dir("client/resourcepacks")?;
    for name in ["A.zip", "B.zip"] {
        fs::write(shared.child(name)?, b"initial")?;
    }
    let job = Job::default();
    let chosen = ["A.zip".to_owned(), "B.zip".to_owned(), "C.zip".to_owned()];
    auth.sync_assets(&client, "resourcepacks", &chosen, &job)?;
    fs::write(shared.child("A.zip")?, b"updated")?;
    fs::remove_file(shared.child("B.zip")?)?;
    fs::write(shared.child("C.zip")?, b"new")?;
    let apply = |action, file: &str| {
        auth.apply_assets(
            &client,
            "resourcepacks",
            &chosen,
            action,
            &[file.to_owned()],
            &job,
        )
    };
    let folder = client.dir("resourcepacks")?;
    apply(AssetAction::Download, "C.zip")?;
    assert_eq!(fs::read(folder.child("A.zip")?)?, b"initial");
    assert_eq!(fs::read(folder.child("B.zip")?)?, b"initial");
    assert_eq!(fs::read(folder.child("C.zip")?)?, b"new");
    assert!(apply(AssetAction::Remove, "A.zip").is_err());
    apply(AssetAction::Update, "A.zip")?;
    assert_eq!(fs::read(folder.child("A.zip")?)?, b"updated");
    assert!(folder.child("B.zip")?.exists());
    apply(AssetAction::Remove, "B.zip")?;
    assert!(!folder.child("B.zip")?.exists());
    assert!(folder.child("A.zip")?.exists() && folder.child("C.zip")?.exists());
    Ok(())
}

#[test]
fn individual_mod_actions_never_sync_or_remove_other_files_and_reject_changed_offers() -> Result<()>
{
    use minecraft_core::{
        control::Client,
        management::{SharedAction, SharedRequest, offered_mods},
        mods,
        net::Web,
    };
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let host_dir = base.dir("server")?;
    let profile = base.dir("profile")?;
    let client = base.dir("game")?;
    let shared = host_dir.dir("client/mods")?;
    for file in ["A.jar", "B.jar", "C.jar"] {
        fs::write(shared.child(file)?, file.as_bytes())?;
    }
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host_dir)?;
    mods::set_required(&profile, "C.jar", false)?;
    let host = Management::start(&profile, &host_dir, "host", "127.0.0.1:0".parse()?)?;
    let auth = Session::register(&host.invite("127.0.0.1")?, "client", "Guest")?;
    let job = Job::default();
    let offers = offered_mods(&auth.info()?)?.to_vec();
    let web = Web::new(&profile)?;
    let apply = |file: &str, action, provider| {
        auth.apply_shared(
            &client,
            SharedRequest {
                kind: "mods",
                action,
                names: &[file.to_owned()],
                offered: &offers,
            },
            provider,
            &job,
        )
    };
    let files = client.dir("mods")?;
    use SharedAction::*;
    assert!(apply("A.jar", Download, Some(&web)).is_err());
    assert!(!files.child("A.jar")?.exists());
    apply("A.jar", Download, None)?;
    assert!(!files.child("B.jar")?.exists());
    assert!(!files.child("C.jar")?.exists());
    assert!(apply("A.jar", Disable, None).is_err());
    assert!(apply("A.jar", Remove, None).is_err());
    apply("C.jar", Download, None)?;
    assert_eq!(Client::load(&client)?.selection("mods")?, ["C.jar"]);
    apply("C.jar", Disable, None)?;
    assert!(files.child("C.jar.disabled")?.exists());
    assert!(Client::load(&client)?.selection("mods")?.is_empty());
    apply("C.jar", Enable, None)?;
    assert!(files.child("C.jar")?.exists());
    fs::write(shared.child("B.jar")?, b"NEW VERSION")?;
    assert!(apply("B.jar", Download, None).is_err());
    fs::remove_file(shared.child("A.jar")?)?;
    apply("C.jar", Remove, None)?;
    assert!(files.child("A.jar")?.exists());
    assert!(!files.child("B.jar")?.exists());
    assert!(!files.child("C.jar")?.exists());
    assert!(Client::load(&client)?.selection("mods")?.is_empty());
    assert!(apply("A.jar", Remove, None).is_err());
    let next = offered_mods(&auth.info()?)?.to_vec();
    auth.apply_shared(
        &client,
        SharedRequest {
            kind: "mods",
            action: Remove,
            names: &["A.jar".to_owned()],
            offered: &next,
        },
        None,
        &job,
    )?;
    assert!(!files.child("A.jar")?.exists());
    Ok(())
}

#[test]
fn a_disabled_mod_stays_local_until_required_by_the_host() -> Result<()> {
    use minecraft_core::{
        management::{SharedAction, SharedRequest, offered_mods},
        mods,
    };
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let keys = base.dir("keys")?;
    let client = base.dir("game")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let shared = server.dir("client/mods")?;
    for file in ["A.jar", "B.jar"] {
        fs::write(shared.child(file)?, file.as_bytes())?;
    }
    mods::set_required(&keys, "A.jar", false)?;
    let host = Management::start(&keys, &server, "host", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&host.invite("127.0.0.1")?, "client", "Guest")?;
    let offers = offered_mods(&session.info()?)?.to_vec();
    let job = Job::default();
    let change = |action| {
        session.apply_shared(
            &client,
            SharedRequest {
                kind: "mods",
                action,
                names: &["A.jar".into()],
                offered: &offers,
            },
            None,
            &job,
        )
    };
    change(SharedAction::Download)?;
    change(SharedAction::Disable)?;
    let files = client.dir("mods")?;
    assert_eq!(session.sync(&client, &[], &job)?, 1);
    assert_eq!(fs::read(files.child("A.jar.disabled")?)?, b"A.jar");
    mods::set_required(&keys, "A.jar", true)?;
    fs::write(files.child("A.jar.disabled")?, b"user edit")?;
    assert!(session.sync(&client, &[], &job).is_err());
    assert_eq!(fs::read(files.child("A.jar.disabled")?)?, b"user edit");
    fs::write(files.child("A.jar.disabled")?, b"A.jar")?;
    session.sync(&client, &[], &job)?;
    assert_eq!(fs::read(files.child("A.jar")?)?, b"A.jar");
    assert!(!files.child("A.jar.disabled")?.exists());
    Ok(())
}

#[test]
fn withdrawn_server_library_needed_by_a_manual_mod_can_be_kept_as_a_local_file() -> Result<()> {
    use minecraft_core::management::{SharedAction, SharedRequest, changes};
    use std::io::Write;
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let client = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let libs = server.dir("client/mods")?;
    let local = client.dir("mods")?;
    for (dir, file, data) in [
        (&libs, "library.jar", r#"{"id":"library","version":"1.3"}"#),
        (
            &libs,
            "wrapper.jar",
            r#"{"id":"wrapper","depends":{"library":"*"},"version":"1.2"}"#,
        ),
        (
            &local,
            "manual.jar",
            r#"{"id":"manual","depends":{"wrapper":"*"},"version":"2.1"}"#,
        ),
    ] {
        let mut writer = zip::ZipWriter::new(fs::File::create(dir.child(file)?)?);
        writer.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
        writer.write_all(data.as_bytes())?;
        writer.finish()?;
    }
    let host = Management::start(&base.dir("keys")?, &server, "host", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&host.invite("127.0.0.1")?, "client", "Guest")?;
    let job = Job::default();
    session.sync(&client, &[], &job)?;
    for file in ["library.jar", "wrapper.jar"] {
        fs::remove_file(libs.child(file)?)?;
    }
    let diff = changes(&client, "mods", &[], &[], &job)?;
    assert!(
        diff.withdrawn.is_empty(),
        "dependent libraries must be reviewed as Keep"
    );
    assert!(!diff.ready());
    let names = ["library.jar".into(), "wrapper.jar".into()];
    session.apply_shared(
        &client,
        SharedRequest {
            kind: "mods",
            action: SharedAction::Keep,
            names: &names,
            offered: &[],
        },
        None,
        &job,
    )?;
    assert!(changes(&client, "mods", &[], &[], &job)?.ready());
    session.sync(&client, &[], &job)?;
    assert!(local.child("library.jar")?.exists() && local.child("wrapper.jar")?.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn conflict_in_the_last_shared_mod_prevents_all_payload_transfers() -> Result<()> {
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("server")?;
    let player = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host)?;
    let shared = host.dir("client/mods")?;
    for i in 0..12 {
        fs::write(
            shared.child(&format!("mod-{i:02}.jar"))?,
            vec![i; 128 * 1024],
        )?;
    }
    let service = Management::start(&base.dir("profile")?, &host, "qa", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
    let info = session.info()?;
    let last = minecraft_core::management::offered_mods(&info)?
        .last()
        .unwrap()["fileName"]
        .as_str()
        .unwrap();
    let mods = player.dir("mods")?;
    fs::write(mods.child(last)?, b"personal")?;
    let job = Job::observed();
    let err = session.sync(&player, &[], &job).unwrap_err();
    assert!(err.to_string().contains(last), "{err:#}");
    assert!(
        job.traffic().received < 128 * 1024,
        "transferred payloads before local review: {:?}",
        job.traffic()
    );
    assert!(job.traffic().files.is_none());
    assert_eq!(fs::read(mods.child(last)?)?, b"personal");
    assert_eq!(fs::read_dir(mods.path())?.count(), 1);
    assert!(!player.child(".minecraft-core-synced-mods.json")?.exists());
    service.stop();
    Ok(())
}

#[test]
#[ignore = "Resolves two public Modrinth versions and downloads their shared mods into a separate client cache"]
fn live_shared_modrinth_downloads_verify_the_host_and_the_player_cache() -> Result<()> {
    use minecraft_core::{catalog, control::Source, net::Web, storage::sha256};
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("server")?;
    let player = base.dir("client")?;
    let cache = base.dir("client-profile")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host)?;
    let shared = host.dir("client/mods")?;
    let manifests = host.dir("client/minecraft-core-manifests")?;
    let profile = base.dir("profile")?;
    let web = Web::new(&profile)?;
    let mut releases = Vec::new();
    for id in ["73DMCY3S", "sOzRw3CG"] {
        let release = catalog::by_id(&web, id, "mod")?;
        let path = shared.child(&release.file)?;
        web.fetch(&release.artifact, &path, &Job::default())?;
        let manifest = manifests.child(&format!("{}.json", release.file))?;
        write_json(
            &manifest,
            &json!({"projectId":release.project,"versionId":release.id,"sha256":sha256(&path)?}),
        )?;
        releases.push(release);
    }
    let service = Management::start(&profile, &host, "qa", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
    let web = Web::new(&cache)?;
    let job = Job::observed();
    assert_eq!(
        session.sync_from(&player, &[], Source::Modrinth, &web, &job)?,
        2
    );
    for r in &releases {
        assert!(
            r.artifact
                .matches(&player.child(&format!("mods/{}", r.file))?)?
        );
        let digest = r.artifact.digest().unwrap();
        assert!(
            r.artifact
                .matches(&cache.child(&format!("cache/objects/{digest}"))?)?
        );
    }
    let r = &releases[1];
    write_json(
        &manifests.child(&format!("{}.json", r.file))?,
        &json!({"projectId":"wrong", "versionId":r.id}),
    )?;
    let another = base.dir("other")?;
    let error = session
        .sync_from(&another, &[], Source::Modrinth, &web, &job)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("differs from the host"),
        "{error:#}"
    );
    assert!(!another.child("mods")?.exists());
    assert_eq!(
        session.sync_from(&player, &[], Source::Modrinth, &web, &job)?,
        0
    );
    service.stop();
    Ok(())
}

#[test]
#[ignore = "Compares a fresh 400-file HTTPS sync with a repeat and a one-file update"]
fn four_hundred_shared_mods_only_transfer_what_changed() -> Result<()> {
    const BYTES: usize = 512 * 1024;
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("server")?;
    let player = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host)?;
    let shared = host.dir("client/mods")?;
    for index in 0..400 {
        fs::write(
            shared.child(&format!("mod-{index:04}.jar"))?,
            vec![(index % 251) as u8; BYTES],
        )?;
    }
    let service = Management::start(&base.dir("profile")?, &host, "qa", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
    for expected in [400, 0, 1] {
        if expected == 1 {
            fs::write(shared.child("mod-0399.jar")?, vec![255; BYTES])?;
        }
        let job = Job::observed();
        let start = std::time::Instant::now();
        let count = session.sync(&player, &[], &job)?;
        let elapsed = start.elapsed();
        let bytes = job.traffic().received;
        eprintln!(
            "SHARED count={count} ms={} bytes={bytes}",
            elapsed.as_millis()
        );
        assert_eq!(count, expected);
        // The authenticated inventory is also metered. Its encoded size
        // may change between versions, but it must stay under one more JAR.
        assert!(((count * BYTES) as u64..((count + 1) * BYTES) as u64).contains(&bytes));
        assert!(job.traffic().files.is_none());
        assert_eq!(fs::read_dir(player.child("mods")?)?.count(), 400);
    }
    for index in 0..400 {
        let file = format!("mod-{index:04}.jar");
        assert_eq!(
            fs::read(shared.child(&file)?)?,
            fs::read(player.child(&format!("mods/{file}"))?)?
        );
    }
    service.stop();
    Ok(())
}

#[test]
fn large_mod_list_reaches_the_client_without_truncation() -> Result<()> {
    use minecraft_core::management::{changes, offered_mods};
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let client = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let local = server.dir("mods")?;
    let shared = server.dir("client/mods")?;
    let installed = client.dir("mods")?;
    let host = Management::start(&base.dir("profile")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&host.invite("127.0.0.1")?, "guest", "Guest")?;
    let mut names = Vec::new();
    for count in [400, 1000] {
        for i in names.len()..count {
            let name = format!("Example Add-on {i:04}+mc1.21.1.jar");
            let bytes = i.to_le_bytes();
            for dest in [&local, &shared, &installed] {
                fs::write(dest.child(&name)?, bytes)?;
            }
            names.push(name);
        }
        let start = std::time::Instant::now();
        let info = session.info()?;
        eprintln!(
            "{count} files per folder, HTTPS /api/server/info {:?}",
            start.elapsed()
        );
        assert_eq!(info["requiredMods"].as_array().unwrap().len(), count);
        let offered = offered_mods(&info)?;
        assert_eq!(offered.len(), count);
        assert!(changes(&client, "mods", offered, &names, &Job::default())?.ready());
    }
    host.stop();
    Ok(())
}

#[test]
fn shared_mod_replacement_cannot_keep_the_previous_download_identity() -> Result<()> {
    use minecraft_core::{management::offered_mods, storage::sha256};
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let profile = base.dir("profile")?;
    let path = server.dir("client/mods")?.child("example.jar")?;
    fs::write(&path, b"jar-a")?;
    let time = path.metadata()?.modified()?;
    let manifest = server
        .dir("client/minecraft-core-manifests")?
        .child("example.jar.json")?;
    write_json(
        &manifest,
        &json!({"name":"Example","versionId":"a","projectId":"test","sha256":sha256(&path)?}),
    )?;
    let host = Management::start(&profile, &server, "test", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&host.invite("127.0.0.1")?, "guest", "Guest")?;
    let first = session.info()?;
    assert_eq!(offered_mods(&first)?[0]["versionId"], "a");
    assert_eq!(session.info()?["requiredMods"], first["requiredMods"]);
    fs::write(&path, b"jar-b")?;
    fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(time)?;
    let second = session.info()?;
    let row = &offered_mods(&second)?[0];
    assert_eq!(row["sha256"], sha256(&path)?);
    assert!(row["versionId"].is_null() && row["projectId"].is_null());
    write_json(
        &manifest,
        &json!({"versionId":"b","projectId":"test","sha256":sha256(&path)?}),
    )?;
    assert_eq!(offered_mods(&session.info()?)?[0]["versionId"], "b");
    fs::remove_file(&path)?;
    assert!(offered_mods(&session.info()?)?.is_empty());
    host.stop();
    Ok(())
}

#[test]
fn required_assets_cannot_be_skipped_or_removed_and_unspecified_zips_stay_optional() -> Result<()> {
    use minecraft_core::management::{SharedAction, SharedRequest, changes};
    let tmp = tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("host")?;
    let player = base.dir("player")?;
    let job = Job::default();
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let service = Management::start(&base.dir("keys")?, &server, "host", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&service.invite("127.0.0.1")?, "client", "Guest")?;
    for kind in ["resourcepacks", "shaderpacks"] {
        let folder = server.dir(&format!("client/{kind}"))?;
        fs::write(folder.child("required.zip")?, b"required")?;
        fs::write(folder.child("optional.zip")?, b"optional")?;
        let path = server
            .dir("client/minecraft-core-manifests")?
            .child(&format!("{kind}-required.zip.json"))?;
        write_json(&path, &serde_json::json!({"required":true}))?;
        let files = session.assets(kind)?;
        let diff = changes(&player, kind, &files, &[], &job)?;
        assert_eq!(diff.missing, ["required.zip"]);
        assert_eq!(session.sync_assets(&player, kind, &[], &job)?, 1);
        let installed = player.child(&format!("{kind}/required.zip"))?;
        assert_eq!(fs::read(&installed)?, b"required");
        assert!(!player.child(&format!("{kind}/optional.zip"))?.exists());
        let remove = || {
            session.apply_shared(
                &player,
                SharedRequest {
                    kind,
                    action: SharedAction::Remove,
                    names: &["required.zip".to_owned()],
                    offered: &files,
                },
                None,
                &job,
            )
        };
        assert!(remove().is_err());
        assert!(installed.exists());
        write_json(&path, &serde_json::json!({"required":false}))?;
        assert!(
            remove().is_err(),
            "a stale requirement cannot authorize removal"
        );
        let updated = session.assets(kind)?;
        assert!(updated.iter().all(|row| row["required"] == false));
        assert_eq!(
            session.apply_shared(
                &player,
                SharedRequest {
                    kind,
                    action: SharedAction::Remove,
                    names: &["required.zip".to_owned()],
                    offered: &updated
                },
                None,
                &job
            )?,
            1
        );
        assert!(!installed.exists());
        let legacy = serde_json::json!({"fileName":"legacy.zip"});
        assert!(changes(&player, kind, &[legacy], &[], &job)?.ready());
    }
    Ok(())
}
