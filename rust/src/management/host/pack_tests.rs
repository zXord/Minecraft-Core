use super::*;
use crate::{
    job::Job,
    management::Session,
    net::Web,
    packs::{
        companion::{self, Descriptor},
        plan::{Review, ServerOptions},
        remote::{self, Identity},
    },
    storage::sha256,
};
use std::io::{Read, Write};
#[allow(dead_code)]
mod pack {
    use crate as minecraft_core;
    include!("../../../tests/fixtures/pack.rs");
}

fn hosted(test: impl FnOnce(&Root, &Root, &Descriptor, &Session) -> Result<()>) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let game = base.dir("server")?;
    let profile = base.dir("profile")?;
    let web = Web::new(&profile)?;
    let job = Job::default();
    pack::fixture(&game)?;
    let path = base.child("server.mrpack")?;
    pack::create(&path, "1.0", &[("mods/required.jar", "pack")])?;
    let mut server = remote::local(&path, &job)?;
    server.source.identity = Identity::Github {
        repository_id: "12".into(),
        github_owner: "example".into(),
        github_repo: "pack".into(),
        release_id: "314".into(),
        selected_asset_ids: vec!["5".into()],
        artifact_set_digest: "ab".repeat(32),
    };
    let mut pair = Descriptor::unpaired(&server.source, &pack::runtime()?, &[])?;
    pair.source = Some(server.source.companion(Some("9"))?);
    pair.runtime = Some(pack::runtime()?);
    pair.status = "ready".into();
    let options = ServerOptions {
        config: Server::load(&game)?,
        runtime: pack::runtime()?,
        accept: false,
        repair: false,
        choices: vec![],
    };
    Review::server(&game, server, options, &web, &job)?.apply(
        &web,
        &Default::default(),
        false,
        &job,
    )?;
    let file = base.child("client.mrpack")?;
    create_pack(&file)?;
    let digest = sha256(&file)?;
    fs::copy(file, profile.child(&format!("cache/objects/{digest}"))?)?;
    pair.artifact_sha256 = Some(digest);
    companion::remember(&profile, "host", &pair)?;
    let host = Management::start(&profile, &game, "host", "127.0.0.1:0".parse()?)?;
    let player = Session::register(&host.invite("127.0.0.1")?, "player", "Test")?;
    let result = test(&profile, &game, &pair, &player);
    host.stop();
    result
}

const SHARED: &[u8] = b"author supplied client add-on";
const PRIVATE: &[u8] = b"server only file";

#[test]
#[ignore = "Requires a self-contained client pack in MC_QA_NEW_CLIENT_ARCHIVE"]
fn full_archive_delivery_from_an_isolated_host() -> Result<()> {
    use crate::{
        packs::{input, state},
        profile::Kind,
        transaction::Batch,
    };
    use std::{path::PathBuf, time::Instant};
    let archive = PathBuf::from(std::env::var("MC_QA_NEW_CLIENT_ARCHIVE")?);
    hosted(|profile, game, pair, peer| {
        let archived = input::inspect(&archive, Kind::Client, &Job::default())?;
        ensure!(
            archived.remote_files().next().is_none(),
            "Expected a self-contained client pack"
        );
        let rt = archived.runtime.context("Missing game version")?;
        let mut installed = state::read(game, Kind::Server)?.unwrap();
        installed.runtime = rt.clone();
        let mut batch = Batch::start(game)?;
        state::save_server(&mut batch, &installed, None)?;
        batch.commit(&Job::default())?;
        let hash = archived.sha256;
        let bytes = fs::copy(&archive, profile.child(&format!("cache/objects/{hash}"))?)?;
        let mut approved = pair.clone();
        approved.runtime = Some(rt);
        approved.server_fingerprint = installed.fingerprint()?;
        approved.artifact_sha256 = Some(hash.clone());
        companion::remember(profile, "host", &approved)?;
        let info = peer.info()?;
        assert_eq!(crate::management::pack_download_size(&info), Some(bytes));
        let target = tempfile::tempdir()?;
        let player = Root::open(target.path())?;
        let web = Web::new(&player)?;
        let cached = player.child(&format!("cache/objects/{hash}"))?;
        assert!(!cached.exists());
        let start = Instant::now();
        let job = Job::observed();
        let offered = peer.download_pack(&approved, &info, &web, &job)?;
        ensure!(offered.bundle.sha256 == hash && offered.bundle.runtime == approved.runtime);
        eprintln!(
            "Verified {} bytes over loopback HTTPS in {:?} (includes inspection).",
            bytes,
            start.elapsed()
        );
        assert_eq!(job.traffic().received, bytes);
        assert_eq!(sha256(&cached)?, hash);
        let start = Instant::now();
        let cached_job = Job::observed();
        let second = peer.download_pack(&approved, &info, &web, &cached_job)?;
        assert_eq!(second.bundle.sha256, hash);
        assert_eq!(cached_job.traffic().received, 0);
        eprintln!(
            "Verified cached copy without transferring any bytes in {:?}.",
            start.elapsed()
        );
        Ok(())
    })
}

#[test]
fn pack_sharing_client_uses_host_archive_and_only_approved_remote_dependencies() -> Result<()> {
    hosted(|profile, game, pair, peer| {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let web = Web::new(&base.dir("launcher")?)?;
        let client = base.dir("player")?;
        let java = client.dir("java/java-21")?;
        fs::write(java.dir("bin")?.child("java.exe")?, b"test-only")?;
        fs::write(java.child("release")?, b"JAVA_VERSION=\"21.0.1\"\n")?;
        let version = client.dir("versions/1.21.1")?;
        fs::write(version.child("1.21.1.jar")?, b"base")?;
        fs::write(
            version.child("1.21.1.json")?,
            br#"{"id":"1.21.1","libraries":[]}"#,
        )?;
        assert!(crate::client::installed(&client, &pack::runtime()?)?.is_some());
        let job = Job::default();
        for data in [SHARED, PRIVATE] {
            fs::write(
                profile.child(&format!("cache/objects/{}", long(data)))?,
                data,
            )?;
        }
        let info = peer.info()?;
        let mut forged = info.clone();
        forged["clientPackDownload"]["sha256"] = "ad".repeat(32).into();
        assert!(peer.download_pack(pair, &forged, &web, &job).is_err());
        let matching = peer.download_pack(pair, &info, &web, &job)?;
        assert!(matching.source.accepts(pair.source.as_ref().unwrap()));
        assert!(
            matching
                .bundle
                .remote_files()
                .any(|(key, _)| key == long(SHARED))
        );
        let review = Review::client(&client, &matching, pair, &[], &web, &job)?;
        let mut config = Server::load(game)?;
        config.allow_server_downloads = false;
        config.save(game)?;
        let denied = review
            .apply(&web, &Default::default(), false, &Job::default())
            .err()
            .context("Expected a denial")?;
        ensure!(
            denied.is::<crate::management::DownloadsDisabled>(),
            "{denied:#}"
        );
        assert!(!client.child("mods/addon.jar")?.exists());
        assert!(!client.child(crate::packs::state::CLIENT)?.exists());
        config.allow_server_downloads = true;
        config.save(game)?;
        let next = Review::client(&client, &matching, pair, &[], &web, &job)?;
        next.apply(&web, &Default::default(), false, &Job::default())?;
        assert_eq!(fs::read(client.child("mods/addon.jar")?)?, SHARED);
        assert_eq!(fs::read(client.child("config/side.txt")?)?, b"client");
        assert!(!client.child("mods/owner.jar")?.exists());
        assert!(
            !base
                .child(&format!("launcher/cache/objects/{}", long(PRIVATE)))?
                .exists()
        );
        assert!(
            base.child(&format!("launcher/cache/objects/{}", long(SHARED)))?
                .is_file()
        );
        Ok(())
    })
}

#[test]
fn pack_sharing_finds_a_sha512_archive_without_storing_a_second_copy() -> Result<()> {
    hosted(|profile, _, pair, peer| {
        let hash = pair.artifact_sha256.as_deref().unwrap();
        let file = profile.child(&format!("cache/objects/{hash}"))?;
        let payload = fs::read(&file)?;
        let key = long(&payload);
        let alt = profile.child(&format!("cache/objects/{key}"))?;
        fs::rename(&file, &alt)?;
        assert!(peer.info()?["clientPackDownload"].is_null());
        crate::packs::companion::remember_archive(profile, hash, &key)?;
        let info = peer.info()?;
        assert_eq!(info["clientPackDownload"]["sha256"], hash);
        let mut out = vec![];
        peer.get(
            &format!("/api/client-pack/download/{hash}"),
            &Job::default(),
        )?
        .read_to_end(&mut out)?;
        assert_eq!(out, payload);
        assert!(!file.exists());
        assert!(crate::packs::companion::remember_archive(profile, hash, "../secret").is_err());
        Ok(())
    })
}
fn long(data: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha512::digest(data))
}
fn create_pack(target: &std::path::Path) -> Result<()> {
    use sha2::Digest;
    let entry = |name: &str, body: &[u8], client: &str| {
        json!({
            "path":format!("mods/{name}.jar"),"fileSize":body.len(),
            "hashes":{"sha512":long(body),"sha1":hex::encode(sha1::Sha1::digest(body))},
            "env":{"client":client,"server":"required"},
            "downloads":[format!("https://cdn.modrinth.com/data/example/versions/abc/{name}.jar")]
        })
    };
    let mut zip = zip::ZipWriter::new(fs::File::create(target)?);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", opts)?;
    serde_json::to_writer(
        &mut zip,
        &json!({"formatVersion":1,"game":"minecraft","versionId":"v1","name":"Test pack",
        "dependencies":{"minecraft":"1.21.1"},"files":[entry("addon",SHARED,"required"),entry("owner",PRIVATE,"unsupported")]}),
    )?;
    zip.start_file("overrides/config/side.txt", opts)?;
    zip.write_all(b"client")?;
    zip.finish()?;
    Ok(())
}

#[test]
fn pack_sharing_can_resume_after_a_connection_ends_but_never_after_revocation() -> Result<()> {
    hosted(|profile, game, pair, peer| {
        let hash = pair.artifact_sha256.as_ref().unwrap();
        let source = profile.child(&format!("cache/objects/{hash}"))?;
        let data = fs::read(&source)?;
        let size = data.len() as u64;
        let job = Job::default();
        let route = format!("/api/client-pack/download/{hash}");
        let mut requests = Vec::new();
        let mut body = crate::management::pack_delivery::resuming(size, |start| {
            requests.push(start);
            let response = peer.get_from(&route, start, &job)?;
            assert_eq!(
                response.status().as_u16(),
                if start == 0 { 200 } else { 206 }
            );
            assert_eq!(response.content_length(), Some(size - start));
            // Simulate a lost socket without waiting ten minutes. Each new
            // request still goes over the actual authenticated HTTPS route.
            Ok(response.take(if start < 98 { 49 } else { size }))
        })?;
        let mut received = vec![];
        body.read_to_end(&mut received)?;
        drop(body);
        assert_eq!(requests, [0, 49, 98]);
        assert_eq!(received, data);
        assert_eq!(peer.get_from(&route, size, &job)?.status().as_u16(), 416);
        let mut settings = Server::load(game)?;
        settings.allow_server_downloads = false;
        settings.save(game)?;
        assert_eq!(peer.get_from(&route, 98, &job)?.status().as_u16(), 403);
        Ok(())
    })
}

#[test]
fn pack_sharing_only_serves_the_current_approved_client_archive() -> Result<()> {
    hosted(|profile, game, pair, peer| {
        let digest = pair.artifact_sha256.as_ref().unwrap();
        let cached = profile.child(&format!("cache/objects/{digest}"))?;
        let original = fs::read(&cached)?;
        let job = Job::default();
        let route = format!("/api/client-pack/download/{digest}");
        let info = peer.info()?;
        assert_eq!(info["clientModpack"], serde_json::to_value(pair)?);
        assert_eq!(info["clientPackDownload"]["sha256"], digest.as_str());
        assert_eq!(info["clientPackDownload"]["size"], original.len() as u64);
        assert!(!info.to_string().contains("cache/objects"));
        let mut got = vec![];
        let mut response = peer.get(&route, &job)?;
        assert_eq!(response.status().as_u16(), 200);
        response.read_to_end(&mut got)?;
        assert_eq!(got, original);
        let unrelated = "d1".repeat(32);
        fs::write(
            profile.child(&format!("cache/objects/{unrelated}"))?,
            b"not public",
        )?;
        assert_eq!(
            peer.get(&format!("/api/client-pack/download/{unrelated}"), &job)?
                .status()
                .as_u16(),
            404
        );
        let mut cfg = Server::load(game)?;
        cfg.allow_server_downloads = false;
        cfg.save(game)?;
        assert!(peer.info()?["clientPackDownload"].is_null());
        assert_eq!(peer.get(&route, &job)?.status().as_u16(), 403);
        cfg.allow_server_downloads = true;
        cfg.save(game)?;
        fs::write(&cached, vec![0; original.len()])?;
        assert!(!peer.get(&route, &job)?.status().is_success());
        fs::write(&cached, &original)?;
        fs::write(game.child("mods/required.jar")?, b"edit")?;
        assert!(!peer.get(&route, &job)?.status().is_success());
        fs::write(game.child("mods/required.jar")?, b"pack")?;
        let mut changed = pair.clone();
        changed.artifact_sha256 = Some("ae".repeat(32));
        companion::remember(profile, "host", &changed)?;
        assert!(!peer.get(&route, &job)?.status().is_success());
        Ok(())
    })
}

#[test]
fn pack_sharing_includes_only_cached_client_files_declared_by_the_archive() -> Result<()> {
    hosted(|profile, game, pair, peer| {
        let hash = pair.artifact_sha256.as_ref().unwrap();
        let index = format!("/api/client-pack/files/{hash}");
        let route = |body: &[u8]| format!("/api/client-pack/download/{hash}/{}", long(body));
        for data in [SHARED, PRIVATE] {
            fs::write(
                profile.child(&format!("cache/objects/{}", long(data)))?,
                data,
            )?;
        }
        let job = Job::default();
        let mut response = peer.get(&index, &job)?;
        assert_eq!(response.status().as_u16(), 200);
        let mut raw = vec![];
        response.read_to_end(&mut raw)?;
        let list: Value = serde_json::from_slice(&raw)?;
        assert_eq!(list["files"], json!([long(SHARED)]));
        let mut received = vec![];
        peer.get(&route(SHARED), &job)?.read_to_end(&mut received)?;
        assert_eq!(received, SHARED);
        assert_eq!(peer.get(&route(PRIVATE), &job)?.status().as_u16(), 404);
        let mut config = Server::load(game)?;
        config.allow_server_downloads = false;
        config.save(game)?;
        assert_eq!(peer.get(&route(SHARED), &job)?.status().as_u16(), 403);
        assert_eq!(peer.get(&index, &job)?.status().as_u16(), 403);
        Ok(())
    })
}
