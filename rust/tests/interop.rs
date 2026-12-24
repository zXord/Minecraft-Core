//! Optional cross-implementation checks. The JavaScript harness is only a
//! test fixture, never a runtime dependency or part of either package.
use anyhow::Result;
use minecraft_core::{
    job::Job,
    management::{self, Invite, Management, Session},
    storage::Root,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
};

struct Peer(Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn peer(folder: &Root, data: serde_json::Value) -> Result<Peer> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference/management.cjs");
    let mut node = Peer(
        minecraft_core::process::hidden(Command::new("node").arg(fixture))
            .current_dir(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    node.0
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&data)?)?;
    Ok(node)
}
fn server(base: &Root) -> Result<Root> {
    let game = base.dir("server")?;
    fs::write(
        game.child("server.properties")?,
        b"server-port=25565\nonline-mode=false\n",
    )?;
    fs::write(
        game.child(".minecraft-core.json")?,
        br#"{"version":"1.21.1","loader":"vanilla"}"#,
    )?;
    fs::write(game.dir("client/mods")?.child("Example.jar")?, b"abc")?;
    fs::write(
        game.dir("client/resourcepacks")?.child("Clouds.zip")?,
        b"clouds",
    )?;
    Ok(game)
}

#[test]
#[ignore = "Runs the Electron session broker in Node against a private Rust host"]
fn existing_broker_accepts_a_native_invite_and_reads_the_same_response_shape() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let host = Management::start(
        &root.dir("profile")?,
        &server(&root)?,
        "server-qa",
        "127.0.0.1:0".parse()?,
    )?;
    let invite = host.invite("127.0.0.1")?;
    let mut client = peer(
        &root.dir("client")?,
        json!({"role":"client","port":invite.port,"secret":invite.secret,"pin":invite.pin}),
    )?;
    assert!(client.0.wait()?.success());
    assert_eq!(host.count(), 1);
    Ok(())
}

#[test]
#[ignore = "Runs the Electron HTTPS management routes in Node against a private Rust client"]
fn native_guest_can_read_status_and_sync_from_the_existing_management_server() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
    let pin = hex::encode(Sha256::digest(key.cert.der()));
    let secret = uuid::Uuid::new_v4().simple().to_string();
    let mut host = peer(
        &server(&root)?,
        json!({"role":"host","secret":secret,"key":key.signing_key.serialize_pem(),"cert":key.cert.pem()}),
    )?;
    let mut port = String::new();
    BufReader::new(host.0.stdout.take().unwrap()).read_line(&mut port)?;
    let invite = Invite {
        host: "127.0.0.1".into(),
        port: port.trim().parse()?,
        secret,
        pin,
    };
    let session = Session::register(&invite, "guest", "Guest")?;
    let info = session.info()?;
    assert_eq!(
        management::required_runtime(&info)?.minecraft_version,
        "1.21.1"
    );
    assert_eq!(info["minecraftServerStatus"]["isRunning"], true);
    assert_eq!(info["serverProperties"]["online-mode"], "false");
    let status = session.status()?;
    assert_eq!(status["playerCount"], 0);
    assert!(status["players"].is_array());
    let client = root.dir("client")?;
    assert_eq!(session.sync(&client, &[], &Job::default())?, 1);
    assert_eq!(fs::read(client.child("mods/Example.jar")?)?, b"abc");
    assert_eq!(
        session.sync_assets(
            &client,
            "resourcepacks",
            &["Clouds.zip".into()],
            &Job::default()
        )?,
        1
    );
    assert_eq!(
        fs::read(client.child("resourcepacks/Clouds.zip")?)?,
        b"clouds"
    );
    session.disconnect()?;
    Ok(())
}

#[path = "fixtures/pack.rs"]
mod pack;

#[test]
#[ignore = "Runs the original local file format validators in Node, using generated data"]
fn both_implementations_round_trip_saved_instances_and_pairing_records() -> Result<()> {
    use minecraft_core::{
        net::Web,
        packs::{
            companion::{self, Descriptor},
            input,
            plan::{Decisions, Review},
            remote::{Companion, Identity, Selected, Source},
            state,
        },
        profile::Kind,
        storage::{read_json, write_json},
    };
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let server = base.dir("server")?;
    let client = base.dir("client")?;
    let profile = base.dir("profile")?;
    let web = Web::new(&profile)?;
    let job = Job::default();
    let runtime = pack::runtime()?;
    let file = base.child("example.mrpack")?;
    pack::fixture(&server)?;
    pack::create(
        &file,
        "1.2.3",
        &[("mods/example.jar", "mod"), ("config/settings.json", "{}")],
    )?;
    pack::review(&server, &file, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    let local = state::read(&server, Kind::Server)?.unwrap();
    let mut hashes = vec![local.fingerprint()?];
    let mut sources = Vec::new();
    let choices = vec!["zeta".into(), "alpha".into()];
    let identities = [
        Identity::Github {
            repository_id: "123".into(),
            github_owner: "Example".into(),
            github_repo: "Test".into(),
            release_id: "246".into(),
            selected_asset_ids: vec!["49".into(), "105".into()],
            artifact_set_digest: "ab".repeat(32),
        },
        Identity::Modrinth {
            project_id: "abc".into(),
            version_id: "v1".into(),
            artifact_set_digest: "cd".repeat(32),
        },
    ];
    for identity in identities {
        let source = Source {
            identity,
            title: "Example".into(),
            version: "1.2.3".into(),
            meta: Default::default(),
        };
        hashes.push(source.fingerprint(&runtime, &choices)?);
        sources.push(json!({"modpackManaged":true,"source":source,"runtime":runtime,"selectedOptionalFiles":choices}));
    }
    write_json(&base.child("sources.json")?, &sources)?;
    pack::fixture(&client)?;
    let versions = client.dir("versions/1.21.1")?;
    fs::write(versions.child("1.21.1.jar")?, b"game")?;
    write_json(
        &versions.child("1.21.1.json")?,
        &json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}),
    )?;
    let file = base.child("client-example.mrpack")?;
    pack::create(
        &file,
        "1.2.3",
        &[("mods/example.jar", "mod"), ("options.txt", "seed")],
    )?;
    let bundle = input::inspect(&file, Kind::Client, &job)?;
    let descriptor = Descriptor {
        schema_version: 1,
        status: "ready".into(),
        server_fingerprint: hashes[2].clone(),
        server_version: "1.2.3".into(),
        source: Some(Companion::Modrinth {
            project_id: "abc".into(),
            version_id: "v1".into(),
        }),
        runtime: Some(runtime),
        artifact_sha256: Some(bundle.sha256.clone()),
    };
    let source = serde_json::from_value(sources[1]["source"].clone())?;
    Review::client(
        &client,
        Selected { bundle, source },
        &descriptor,
        &[],
        &web,
        &job,
    )?
    .apply(&web, &Decisions::new(), false, &job)?;
    companion::remember(&profile, "server-1", &descriptor)?;
    let detached = base.dir("detached")?;
    pack::fixture(&detached)?;
    pack::review(&detached, &base.child("example.mrpack")?, &web)?.apply(
        &web,
        &Decisions::new(),
        false,
        &job,
    )?;
    Review::remove(&detached, Kind::Server, false, &job)?.apply(
        &web,
        &Decisions::new(),
        false,
        &job,
    )?;
    let reference = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference/state.cjs");
    let status = minecraft_core::process::hidden(Command::new("node").arg(reference))
        .current_dir(base.path())
        .status()?;
    assert!(
        status.success(),
        "The existing implementation rejected native file data"
    );
    let old = state::history(&detached)?;
    assert_eq!(old[0]["kind"], "repair");
    assert_eq!(old[1]["kind"], "detach");
    assert_eq!(old[2]["kind"], "install");
    assert!(!state::active(&detached, Kind::Server)?);
    assert_eq!(
        read_json::<Vec<String>>(&base.child("hashes.json")?)?,
        hashes
    );
    assert_eq!(
        state::read(&server, Kind::Server)?.unwrap().entries,
        local.entries
    );
    assert_eq!(
        state::read(&client, Kind::Client)?
            .unwrap()
            .descriptor
            .as_ref(),
        Some(&descriptor)
    );
    assert_eq!(
        companion::lookup(&profile, "server-2", &hashes[2])?,
        Some(descriptor)
    );
    Ok(())
}

#[test]
#[ignore = "Uses the original restore point service on two temporary servers"]
fn restore_points_are_verified_in_both_directions() -> Result<()> {
    use minecraft_core::{
        backup,
        net::Web,
        packs::plan::{self, Decisions, RestorePoint, Review},
        profile::Kind,
        storage::{read_json, write_json},
    };
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let legacy = root.dir("legacy")?;
    let native = root.dir("native")?;
    let job = Job::default();
    let web = Web::new(&root.dir("profile")?)?;
    pack::fixture(&native)?;
    fs::write(native.dir("world")?.child("level.dat")?, b"old world")?;
    let file = root.child("example.mrpack")?;
    pack::create(&file, "v1", &[("mods/ready.jar", "mod")])?;
    pack::review(&native, &file, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    Review::remove(&native, Kind::Server, false, &job)?.apply(
        &web,
        &Decisions::new(),
        false,
        &job,
    )?;
    write_json(&root.child("runtime.json")?, &pack::runtime()?)?;
    write_json(
        &legacy.child(".minecraft-core.json")?,
        &json!({"contentRevision":1,"version":"1.21.1"}),
    )?;
    fs::write(legacy.child("server.properties")?, b"motd=Earlier")?;
    fs::write(legacy.dir("world")?.child("level.dat")?, b"reference world")?;
    let reference = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference/restore.cjs");
    let status = minecraft_core::process::hidden(Command::new("node").arg(reference))
        .current_dir(root.path())
        .status()?;
    assert!(
        status.success(),
        "Original restore point validator rejected native backups"
    );
    let name = fs::read_to_string(root.child("original-point.txt")?)?;
    let items = backup::list(&legacy)?;
    assert_eq!(items[0].scope, backup::Scope::Full);
    assert_eq!(items[0].trigger, "pre-update");
    assert!(backup::rename(&legacy, &name, "renamed").is_err());
    let sidecar = legacy.child(&format!(
        "backups/{}.json",
        name.strip_suffix(".zip").unwrap()
    ))?;
    let mut meta: serde_json::Value = read_json(&sidecar)?;
    meta["pins"] = json!(["busy"]);
    write_json(&sidecar, &meta)?;
    assert!(backup::delete(&legacy, &name).is_err());
    meta["pins"] = json!([]);
    write_json(&sidecar, &meta)?;
    fs::write(legacy.child("world/level.dat")?, b"changed world")?;
    let point = RestorePoint::inspect(&legacy, &name, &job)?;
    assert!(point.world);
    let mut broken = meta.clone();
    broken["scope"]["entries"][0]["size"] = json!(123);
    write_json(&sidecar, &broken)?;
    assert!(RestorePoint::inspect(&legacy, &name, &job).is_err());
    assert!(plan::rollback(&legacy, &name, &job).is_err());
    assert_eq!(
        fs::read(legacy.child("world/level.dat")?)?,
        b"changed world"
    );
    write_json(&sidecar, &meta)?;
    plan::rollback(&legacy, &name, &job)?;
    assert_eq!(
        fs::read(legacy.child("world/level.dat")?)?,
        b"reference world"
    );
    Ok(())
}
