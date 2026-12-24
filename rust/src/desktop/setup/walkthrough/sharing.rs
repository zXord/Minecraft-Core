//! End-to-end file sharing through an authenticated host and native clients.
use super::*;

#[test]
fn owner_can_limit_direct_downloads_live_and_sees_only_player_files_that_need_a_source()
-> Result<()> {
    use crate::management::Session;
    use crate::profile::{Instance, Profile, Server};
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("world")?;
    let mut server = Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port(),
        ..Default::default()
    };
    server.save(&game)?;
    let local = game.dir("mods")?;
    let shared = game.dir("client/mods")?;
    std::fs::write(local.child("server.jar")?, b"server")?;
    std::fs::write(shared.child("disabled.jar.disabled")?, b"off")?;
    std::fs::write(shared.child("matched.jar")?, b"ok")?;
    crate::storage::write_json(
        &game
            .dir("client/minecraft-core-manifests")?
            .child("matched.jar.json")?,
        &serde_json::json!({"projectId":"alpha","versionId":"specific"}),
    )?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "Alpine Pass", game.path())?))?;
    let mut w = Window::open(&profile)?;
    let _guard = game::Shutdown(w.app.hub.clone());
    let id = w.app.id();
    w.app.hub.start_host(&id)?;
    let link = w.app.hub.invite(&id, "127.0.0.1")?;
    let existing = Session::register(&Invite::parse(&link)?, "guest", "Guest")?;
    w.click("Profile settings");
    let label = "Allow downloads from this server";
    w.click(label);
    ensure!(existing.status()?["allowServerDownloads"] == false);
    ensure!(w.app.hub.hosting(&id));
    w.dock("Content");
    w.click("Mods");
    // An unfinished scan also hides the warning. Check a real row first.
    w.wait_for_step("matched")?;
    let quiet = |w: &Window| !w.output.iter().any(|(text, _)| text == "Allow downloads…");
    ensure!(quiet(&w));
    for folder in [&local, &shared] {
        std::fs::write(folder.child("both.jar")?, b"both")?;
    }
    // Same filename, different bytes. Only the client row needs a route.
    std::fs::write(local.child("split.jar")?, b"server edition")?;
    std::fs::write(shared.child("split.jar")?, b"client edition")?;
    w.dock("Server");
    w.dock("Content");
    w.click("Mods");
    w.wait_for_step("2 shared files have no Modrinth match")?;
    w.click("Show files");
    w.expect("Show all");
    w.expect("both");
    w.expect("split");
    w.expect("Mod Name (2)");
    ensure!(!w.output.iter().any(|(text, _)| matches!(
        text.as_str(),
        "server" | "matched" | "disabled" | "Server Only"
    )));
    w.click("Show all");
    w.expect("Show files");
    w.click("Allow downloads…");
    w.click("Cancel");
    ensure!(existing.status()?["allowServerDownloads"] == false);
    w.click("Allow downloads…");
    w.click("Allow downloads");
    ensure!(existing.status()?["allowServerDownloads"] == true);
    ensure!(quiet(&w));
    w.click("Profile settings");
    w.click(label);
    ensure!(existing.status()?["allowServerDownloads"] == false);
    w.dock("Content");
    w.click("Mods");
    w.wait_for_step("2 shared files have no Modrinth match")?;
    w.click("Shaders");
    w.wait_for_step("No shaders installed")?;
    ensure!(quiet(&w));
    std::fs::write(
        game.dir("client/shaderpacks")?.child("my-shader.zip")?,
        b"sky",
    )?;
    w.click("Mods");
    w.wait_for_step("2 shared files have no Modrinth match")?;
    w.click("Shaders");
    w.wait_for_step("1 shared file has no Modrinth match")?;
    w.app.hub.stop_host(&id)?;
    Ok(())
}

#[test]
fn the_player_never_offers_a_disabled_host_or_forgets_a_previous_preference() -> Result<()> {
    use crate::{
        control::{Client, Source},
        management::Management,
        profile::Server,
    };
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let host = root.dir("server")?;
    let player = root.dir("guest")?;
    let mut cfg = Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    };
    cfg.save(&host)?;
    let jars = host.dir("client/mods")?;
    std::fs::write(jars.child("shared.jar")?, b"installed from the host")?;
    crate::storage::write_json(
        &host
            .dir("client/minecraft-core-manifests")?
            .child("shared.jar.json")?,
        &serde_json::json!({"projectId":"lib","versionId":"version"}),
    )?;
    let service = Management::start(&root.dir("keys")?, &host, "test", "127.0.0.1:0".parse()?)?;
    let mut w = Window::open(&root.dir("profile")?)?;
    w.click("Join a server");
    w.choose(&player, Kind::Client)?;
    w.expect("Sign in with Microsoft");
    w.app.setup.player = Some(crate::auth::test_account());
    w.settle();
    w.click("Paste the invite from your host");
    w.tick(vec![Event::Paste(service.invite("127.0.0.1")?.link())]);
    w.settle();
    w.click("Test connection");
    w.save_client_connection()?;
    w.dock("Content");
    w.expect("Downloads from Modrinth");
    cfg.allow_server_downloads = false;
    cfg.save(&host)?;
    w.click("Switch to server");
    assert_eq!(
        Client::load(&player)?.download_preferences.primary_source,
        Source::Modrinth
    );
    ensure!(!w.output.iter().any(|(text, _)| text == "Switch to server"));
    cfg.allow_server_downloads = true;
    cfg.save(&host)?;
    w.click("Refresh");
    w.click("Switch to server");
    assert_eq!(
        Client::load(&player)?.download_preferences.primary_source,
        Source::Server
    );
    w.expect("Downloads from your server");
    cfg.allow_server_downloads = false;
    cfg.save(&host)?;
    // An owner can revoke permission between review and confirmation.
    w.click("Download");
    ensure!(!player.child("mods/shared.jar")?.exists());
    let no_switch = |win: &Window| {
        !win.output.iter().any(|(s, _)| {
            matches!(
                s.as_str(),
                "Switch to server" | "Switch to Modrinth" | "Try Server" | "Use server"
            )
        })
    };
    ensure!(no_switch(&w));
    std::fs::write(jars.child("private.jar")?, b"local")?;
    w.click("Refresh");
    w.expect("Ask host");
    w.expect("Download available (1)");
    ensure!(no_switch(&w));
    w.dock("Connection");
    w.click("Files & downloads");
    w.expect("Modrinth only");
    w.expect("Direct downloads are off for this server.");
    ensure!(no_switch(&w));
    assert_eq!(
        Client::load(&player)?.download_preferences.primary_source,
        Source::Server
    );
    cfg.allow_server_downloads = true;
    cfg.save(&host)?;
    w.dock("Content");
    w.expect("Downloads from your server");
    w.click("Download required (2)");
    ensure!(std::fs::read(player.child("mods/private.jar")?)? == b"local");
    ensure!(std::fs::read(player.child("mods/shared.jar")?)? == b"installed from the host");
    service.stop();
    Ok(())
}

#[test]
#[ignore = "Downloads pinned Modrinth releases for two private desktop clients on loopback"]
fn download_routes_follow_the_host_for_real_modrinth_mods_shaders_and_resources() -> Result<()> {
    use crate::{
        catalog,
        control::{Client, Source},
        job::Job,
        management::Management,
        net::Web,
        profile::Server,
        storage::{sha256, write_json},
    };
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let host = root.dir("server")?;
    let profile = root.dir("keys")?;
    let web = Web::new(&profile)?;
    let mut settings = Server {
        version: Some("1.21.1".into()),
        allow_server_downloads: false,
        ..Default::default()
    };
    settings.save(&host)?;
    let mut releases = vec![];
    let meta = host.dir("client/minecraft-core-manifests")?;
    for (folder, kind, id) in [
        ("mods", "mod", "73DMCY3S"),
        ("shaderpacks", "shader", "6R8q1g3h"),
        ("resourcepacks", "resourcepack", "SAxnWzwK"),
    ] {
        let release = catalog::by_id(&web, id, kind)?;
        let path = host
            .dir(&format!("client/{folder}"))?
            .child(&release.file)?;
        web.fetch(&release.artifact, &path, &Job::default())?;
        let prefix = if kind == "mod" {
            String::new()
        } else {
            format!("{folder}-")
        };
        write_json(
            &meta.child(&format!("{prefix}{}.json", release.file))?,
            &serde_json::json!({
                "name":release.file,"projectId":release.project, "versionId":release.id,"sha256":sha256(&path)?
            }),
        )?;
        releases.push((folder, release));
    }
    let service = Management::start(&profile, &host, "host", "127.0.0.1:0".parse()?)?;
    let invite = service.invite("127.0.0.1")?.link();
    let connect = |name: &str| -> Result<(Window, Root, Root)> {
        let game = root.dir(&format!("{name}-game"))?;
        let profile = root.dir(&format!("{name}-profile"))?;
        let mut w = Window::open(&profile)?;
        w.click("Join a server");
        w.choose(&game, Kind::Client)?;
        w.expect("Sign in with Microsoft");
        w.app.setup.player = Some(crate::auth::test_account());
        w.settle();
        w.click("Paste the invite from your host");
        w.tick(vec![Event::Paste(invite.clone())]);
        w.settle();
        w.click("Test connection");
        w.save_client_connection()?;
        w.dock("Content");
        Ok((w, game, profile))
    };
    let checked = |w: &mut Window, game: &Root, profile: &Root, index: usize| -> Result<()> {
        let now = std::time::Instant::now();
        while w.app.busy() && now.elapsed().as_secs() < 120 {
            w.settle();
        }
        let (folder, r) = &releases[index];
        let file = game.child(&format!("{folder}/{}", r.file))?;
        let key = r.artifact.digest().context("Expected a digest")?;
        let cached = profile.child(&format!("cache/objects/{key}"))?;
        ensure!(
            r.artifact.matches(&file)? && r.artifact.matches(&cached)?,
            "Missing {folder} download"
        );
        eprintln!(
            "ROUTE {folder} {} from Modrinth, checked file and player cache",
            r.id
        );
        Ok(())
    };
    let private = host.child("client/mods/local.jar")?;
    std::fs::write(&private, b"private file")?;
    let (mut w, game, profile) = connect("catalog")?;
    w.expect("Ask host");
    w.click("Download available (1)");
    checked(&mut w, &game, &profile, 0)?;
    ensure!(!game.child("mods/local.jar")?.exists());
    for (index, label) in [(1, "Shaders"), (2, "Resource Packs")] {
        w.click(label);
        w.expect("Downloads from Modrinth");
        w.click("Download");
        checked(&mut w, &game, &profile, index)?;
    }
    eprintln!("ROUTE host disabled: private JAR unavailable, 3 matching public files installed");
    settings.allow_server_downloads = true;
    settings.save(&host)?;
    let (mut w, game, profile) = connect("mixed")?;
    w.expect("1 from Modrinth  ·  1 from your server");
    w.click("Download required (2)");
    w.expect("Download from both sources?");
    w.expect("1 from Modrinth  ·  1 from your server");
    w.click("Cancel");
    ensure!(
        !game.child("mods/local.jar")?.exists()
            && !game
                .child(&format!("mods/{}", releases[0].1.file))?
                .exists()
    );
    w.click("Download required (2)");
    w.click("Use both");
    checked(&mut w, &game, &profile, 0)?;
    ensure!(std::fs::read(game.child("mods/local.jar")?)? == b"private file");
    ensure!(Client::load(&game)?.download_preferences.primary_source == Source::Modrinth);
    eprintln!(
        "ROUTE host enabled: 1 local JAR from the server after consent, catalog preference unchanged"
    );
    service.stop();
    Ok(())
}
