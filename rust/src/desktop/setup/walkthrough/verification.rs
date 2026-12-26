use super::*;
use crate::{job::Job, profile::Instance};
use std::fs;

use crate::desktop::sample_pack as pack;

#[test]
fn upgrade_defaults_to_no_boot_and_optional_full_edit_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let game = base.dir("Game")?;
    pack::fixture(&game)?;
    let mut w = Window::open(&base.dir("Profile")?)?;
    w.app
        .register(Instance::new(Kind::Server, "Winter", game.path())?)?;
    w.settle();
    w.app.fixture_lifecycle("pack-update-summary")?;
    w.settle();
    w.expect("Update modpack");
    w.expect("Test startup before updating");
    w.expect("Start server after update");
    w.expect("Local edits  ·  1 kept  ·  1 replaced");
    assert!(
        !w.output
            .iter()
            .any(|(t, _)| t == "Remove file" || t == "config/clouds.toml")
    );
    w.click("Review files");
    w.expect("Remove file");
    w.click("Keep all my files");
    w.click("Search files");
    w.tick(vec![Event::Text("sNoW.JAr".into())]);
    w.tick(vec![]);
    w.expect("mods/Snow.jar");
    assert!(!w.output.iter().any(|(t, _)| t == "config/clouds.toml"));
    w.click("Use pack for matches");
    w.click("Done");
    w.expect("Local edits  ·  1 kept  ·  1 removed");
    w.click("Review files");
    w.expect("Search files");
    w.click("Use all pack changes");
    w.click("Done");
    w.expect("Local edits  ·  0 kept  ·  1 replaced  ·  1 removed");
    w.click("Review files");
    w.click("Keep all my files");
    w.click("Done");
    w.expect("Keeping 2 local edits");
    w.click("Update modpack");
    w.settle();
    ensure!(
        game.child("mods/Spring.jar")?.exists(),
        "The update never completed"
    );
    assert_eq!(fs::read(game.child("config/clouds.toml")?)?, b"rain");
    assert_eq!(fs::read(game.child("mods/Snow.jar")?)?, b"custom");
    Ok(())
}

#[test]
fn verification_survives_navigation_but_is_never_live_authority() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("Profile")?;
    let game = base.dir("Game")?;
    pack::fixture(&game)?;
    let path = base.child("Example.mrpack")?;
    pack::create(
        &path,
        "v1",
        &[("config/foo.txt", "original"), ("mods/gone.jar", "example")],
    )?;
    let mut win = Window::open(&profile)?;
    pack::review(&game, &path, &win.app.hub.web)?.apply(
        &win.app.hub.web,
        &Default::default(),
        false,
        &Job::default(),
    )?;
    let local = game.child("config/foo.txt")?;
    let missing = game.child("mods/gone.jar")?;
    fs::write(&local, "changed")?;
    fs::remove_file(&missing)?;
    win.app
        .register(Instance::new(Kind::Server, "QA Server", game.path())?)?;
    win.settle();
    win.dock("Content");
    win.click("Modpack");
    win.click("Actions");
    win.click("Verify");
    win.expect("Differences found");
    win.expect("Review repair");
    let id = win.app.pack.operation_id().context("verification job")?;
    win.dock("Server");
    win.dock("Content");
    win.click("Modpack");
    ensure!(
        win.output
            .iter()
            .all(|(s, _)| s != "Verification result unavailable")
    );
    win.expect("Overview");
    win.expect("Last verification");
    fs::write(&local, "original")?;
    fs::write(&missing, "example")?;
    win.dock("Server");
    win.dock("Content");
    win.click("Modpack");
    win.expect("Last verification");
    ensure!(win.output.iter().all(|(s, _)| !s.contains(&id.to_string())));
    win.expect("2 files checked  ·  2 differences");
    win.click("Show details");
    win.expect(&format!("Job {id}"));
    win.expect("config/foo.txt — modified (pack · configuration)");
    win.expect("mods/gone.jar — missing (pack · mod)");
    win.dock("Server");
    let record = profile.child(&format!("rust-pack-jobs/{id}.json"))?;
    let old = fs::read(&record)?;
    fs::write(&record, b"{}")?;
    win.dock("Content");
    win.click("Modpack");
    win.expect("Last verification attempt");
    win.expect("Retry");
    ensure!(win.output.iter().all(|(s, _)| !s.contains("files checked")));
    fs::write(&record, old)?;
    win.click("Retry");
    win.expect("Last verification");
    win.click("Actions");
    win.click("Verify");
    win.expect("Verified healthy");
    win.click("Modpack overview");
    win.expect("2 files checked  ·  0 differences");
    ensure!(win.output.iter().all(|(s, _)| !s.contains(&id.to_string())));
    drop(win);
    let mut reopened = Window::open(&profile)?;
    reopened.dock("Content");
    reopened.click("Modpack");
    ensure!(
        reopened
            .output
            .iter()
            .all(|(s, _)| !s.starts_with("Last verification"))
    );
    Ok(())
}

#[test]
fn customizing_a_managed_server_is_reviewed_and_keeps_files_and_a_restore_point() -> Result<()> {
    use crate::{backup, packs::state};
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("game")?;
    pack::fixture(&game)?;
    let archive = base.child("sample.mrpack")?;
    pack::create(
        &archive,
        "v1",
        &[
            ("mods/custom.jar", "original"),
            ("config/play.toml", "default"),
        ],
    )?;
    let mut w = Window::open(&profile)?;
    pack::review(&game, &archive, &w.app.hub.web)?.apply(
        &w.app.hub.web,
        &Default::default(),
        false,
        &Job::default(),
    )?;
    fs::write(game.child("config/play.toml")?, "edited")?;
    w.app
        .register(Instance::new(Kind::Server, "Test host", game.path())?)?;
    w.settle();
    w.dock("Content");
    w.click("Mods");
    w.click("Customize mods");
    w.expect("Detach and keep all files");
    assert!(state::active(&game, Kind::Server)?);
    let backups = backup::list(&game)?.len();
    w.click("Detach and keep all files");
    w.expect("Detach modpack management?");
    w.click("Detach");
    w.expect("Modpack detached");
    assert!(!state::active(&game, Kind::Server)?);
    assert!(backup::list(&game)?.len() > backups);
    assert_eq!(fs::read(game.child("mods/custom.jar")?)?, b"original");
    assert_eq!(fs::read(game.child("config/play.toml")?)?, b"edited");
    w.click("Edit mods");
    w.expect("Choose files");
    w.click("Disable");
    assert_eq!(
        fs::read(game.child("mods/custom.jar.disabled")?)?,
        b"original"
    );
    w.click("Enable");
    let trash = w
        .ctx
        .read_response(egui::Id::new((
            "installed-delete",
            crate::mods::Location::Mods,
            "custom.jar",
        )))
        .context("Delete control after detaching")?;
    w.click_at(trash.rect.center());
    w.expect("Delete file");
    w.click("Delete");
    assert!(!game.child("mods/custom.jar")?.try_exists()?);
    let extra = base.child("extra.jar")?;
    fs::write(&extra, density::jar(77)?)?;
    w.drop_file(extra);
    w.expect("Server Only");
    w.click("Import");
    w.expect("Alpine Test 0077");
    assert!(game.child("mods/extra.jar")?.is_file());
    assert!(!game.child("client/mods/extra.jar")?.try_exists()?);
    assert_eq!(fs::read(game.child("config/play.toml")?)?, b"edited");
    Ok(())
}

#[test]
fn a_running_managed_server_can_share_an_invite_without_touching_its_files() -> Result<()> {
    use crate::{profile::Server, storage::fingerprint};
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let game = base.dir("Game")?;
    pack::fixture(&game)?;
    let mut config = Server::load(&game)?;
    config.management_port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    config.save(&game)?;
    let mut w = Window::open(&base.dir("Profile")?)?;
    let path = base.child("Example.mrpack")?;
    pack::create(&path, "v1", &[("mods/example.jar", "content")])?;
    pack::review(&game, &path, &w.app.hub.web)?.apply(
        &w.app.hub.web,
        &Default::default(),
        false,
        &Job::default(),
    )?;
    w.app
        .register(Instance::new(Kind::Server, "Local pack", game.path())?)?;
    let id = w.app.id();
    let hub = w.app.hub.clone();
    let managed = game.child(crate::install::MANAGED)?;
    let config = game.child(crate::profile::SERVER_CONFIG)?;
    let stamps = (fingerprint(&managed)?, fingerprint(&config)?);
    let _playing = game.guard(".minecraft-core-runtime.lock")?;
    hub.fixture_online(id.clone(), &[]);
    ensure!(hub.active(&id));
    {
        let _changing = crate::transaction::writer(&game)?;
        assert!(hub.start_host(&id).is_err());
    }
    w.settle();
    w.click("Invite players");
    w.click("Start sharing");
    ensure!(
        hub.hosting(&id),
        "Saves to the app profile must not stop a running game"
    );
    w.click("Copy invite");
    let link = w.clipboard.take().context("No invite")?;
    ensure!(Invite::parse(&link)?.host == "127.0.0.1");
    assert!(
        hub.rotate(&id).is_err(),
        "rotating an active server key must stay gated"
    );
    w.click("Stop sharing");
    ensure!(!hub.hosting(&id) && hub.active(&id));
    assert_eq!(stamps, (fingerprint(&managed)?, fingerprint(&config)?));
    Ok(())
}

#[test]
fn a_player_can_follow_a_detached_host_only_while_the_pack_is_withdrawn() -> Result<()> {
    use crate::{
        management::{Management, Session},
        packs::{plan::Review, state},
        profile::Profile,
    };
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let profile = base.dir("profile")?;
    let server = base.dir("server")?;
    pack::fixture(&server)?;
    let host = Management::start(&base.dir("keys")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let player = base.dir("player")?;
    let item = Instance::new(Kind::Client, "Player", player.path())?;
    Session::register(&host.invite("127.0.0.1")?, &item.id, &item.name)?.save(&player)?;
    crate::auth::test_account().save(&profile, &item.id)?;
    Profile::open(profile.path())?.edit(|p| p.register(item))?;
    let mut w = Window::open(&profile)?;
    w.app.fixture_matching("match-switch")?;
    let original = fs::read(player.child(state::CLIENT)?)?;
    w.settle();
    w.dock("Content");
    w.click("Manage mods separately");
    w.click("Cancel");
    assert_eq!(fs::read(player.child(state::CLIENT)?)?, original);
    w.click("Manage mods separately");
    let file = base.child("new.mrpack")?;
    pack::create(&file, "2", &[("mods/example.jar", "b")])?;
    let web = w.app.hub.web.clone();
    pack::review(&server, &file, &web)?.apply(&web, &Default::default(), false, &Job::default())?;
    w.click("Keep files and switch");
    assert_eq!(fs::read(player.child(state::CLIENT)?)?, original);
    Review::remove(&server, Kind::Server, false, &Job::default())?.apply(
        &web,
        &Default::default(),
        false,
        &Job::default(),
    )?;
    w.click("Refresh");
    w.click("Manage mods separately");
    w.expect("Keep all your files?");
    w.click("Keep files and switch");
    assert!(!state::active(&player, Kind::Client)?);
    assert_eq!(fs::read(player.child("config/test.cfg")?)?, b"mine");
    assert_eq!(fs::read(player.child("mods/required.jar")?)?, b"pack");
    ensure!(!w.app.friend.matching());
    Ok(())
}

#[test]
fn different_shared_mods_prioritize_an_alternative_and_require_an_explicit_override() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    let game = base.dir("server")?;
    pack::fixture(&game)?;
    w.app
        .register(Instance::new(Kind::Server, "Server", game.path())?)?;
    w.app.fixture_companion("companion-different")?;
    w.settle();
    w.expect("example-1.0.jar");
    w.expect("other-1.jar");
    w.click("Pair anyway");
    w.expect("Pair despite mod differences?");
    w.click("Cancel");
    w.click("Choose another");
    w.expect("Suggested");
    w.expect("Test Pack - MultiMC.zip");
    w.expect("From GitHub  ·  3.8 MB");
    Ok(())
}

#[test]
fn invites_inspect_only_one_clear_match_and_do_not_retry_after_cancel() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let mut w = Window::open(&base.dir("profile")?)?;
    let game = base.dir("server")?;
    crate::profile::Server::default().save(&game)?;
    w.app
        .register(Instance::new(Kind::Server, "Server", game.path())?)?;
    for (fixture, on_invite, automatic) in [
        ("invite-auto", false, false),
        ("invite-uncertain", true, false),
        ("invite-large", true, false),
        ("invite-auto", true, true),
        ("invite-auto", true, false),
    ] {
        w.app.fixture_companion(fixture)?;
        if on_invite {
            w.app.page = crate::desktop::Page::Dashboard;
            w.app.host_tools = true;
            w.app.server.managed = true;
            w.app.server.tools_tab = 1;
        }
        w.tick(vec![]);
        if automatic {
            assert!(
                w.app.inspecting_companion(),
                "expected automatic inspection"
            );
            w.app.task.as_ref().unwrap().job.request_cancel();
            w.settle();
        } else {
            assert!(!w.app.inspecting_companion());
        }
        w.expect("Download & check");
        if on_invite {
            assert!(w.app.needs_invite_pairing());
        }
    }
    Ok(())
}
