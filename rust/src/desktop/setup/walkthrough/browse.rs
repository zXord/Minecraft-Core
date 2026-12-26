//! Exercise the same events as the native window in isolated temporary profiles.
use super::*;
use crate::{
    mods::{Location, Store},
    profile::{Instance, Server},
};

fn host(base: &Root, version: &str) -> Result<Window> {
    let world = base.dir("world")?;
    Server {
        version: Some(version.into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.20.1".into()),
        ..Default::default()
    }
    .save(&world)?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.app
        .register(Instance::new(Kind::Server, "Catalog test", world.path())?)?;
    w.settle();
    Ok(w)
}

#[test]
fn content_opens_mods_first_and_keeps_modpack_accessible() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = host(&Root::open(tmp.path())?, "1.21.1")?;
    w.dock("Content");
    w.expect("Browse");
    w.expect("No mods installed");
    w.click("Modpack");
    ensure!(w.app.page == crate::desktop::Page::Modpack);
    w.click("Shaders");
    w.dock("Server");
    w.dock("Content");
    w.expect("No mods installed");
    Ok(())
}

#[test]
fn browse_puts_supported_destinations_on_the_result_card() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = host(&Root::open(tmp.path())?, "1.21.1")?;
    w.app.fixture_mods("mods-results")?;
    for (width, height) in [(800., 600.), (1200., 800.), (1920., 1080.)] {
        w.size = egui::vec2(width, height);
        w.settle();
        for name in [
            "Versions",
            "Server only",
            "Client only",
            "Both",
            "Unassigned",
        ] {
            w.expect(name);
        }
        assert!(!w.output.iter().any(|(s, _)| s == "Review"));
        for (index, supported) in [
            [true, true, true, true],
            [true, false, false, true],
            [false, true, false, true],
        ]
        .iter()
        .enumerate()
        {
            let mut previous = 0.;
            for (i, &ok) in supported.iter().enumerate() {
                let button = w
                    .ctx
                    .read_response(egui::Id::new((
                        "browse-install",
                        format!("abcdefg{index}"),
                        i,
                    )))
                    .context("Missing action")?;
                assert_eq!(button.sense.senses_click(), ok);
                assert!(button.rect.left() >= previous && button.rect.right() <= w.size.x);
                previous = button.rect.right();
            }
        }
    }
    Ok(())
}

#[test]
fn catalog_failure_records_project_target_and_step_without_query_or_invite() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = host(&Root::open(tmp.path())?, "1.21.1")?;
    w.dock("Content");
    w.click("Browse");
    w.app.content.picker.filter.search = "private-test-query".into();
    let hit = crate::catalog::Hit {
        project_id: "invalid/?secret=do-not-store".into(),
        slug: "sample-project".into(),
        ..Default::default()
    };
    w.app
        .market_versions(crate::desktop::market::Route::Content, hit);
    w.settle();
    let error = w
        .app
        .logs
        .entries()
        .iter()
        .rev()
        .find(|entry| entry.error)
        .context("Missing error")?;
    let data = error
        .details
        .data
        .as_ref()
        .context("Missing project details")?;
    assert_eq!(data["project"], "sample-project");
    assert_eq!(data["minecraft"], "1.21.1");
    assert_eq!(data["loader"], "fabric");
    assert_eq!(data["step"], "versions");
    assert_eq!(data["outcome"], "failed");
    assert!(data["elapsedMs"].is_number());
    let full = serde_json::to_string(&w.app.logs.entries())?;
    assert!(!full.contains("do-not-store") && !full.contains("private-test-query"));
    Ok(())
}

#[test]
#[ignore = "Downloads real Fabric API metadata and jars from Modrinth into a temporary server"]
fn browse_fabric_api_title_versions_and_install() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = host(&base, "26.4.1")?;
    w.dock("Content");
    w.click("Browse");
    w.tick(vec![Event::Text("fabric api".into())]);
    w.press(egui::Key::Enter);
    w.wait_for_step("Fabric API")?;
    let project = "P7dR8mSH";
    w.click("Fabric API");
    w.wait_for_step("Minecraft 26.4.1")?;
    let (hit, versions) = w
        .app
        .content
        .picker
        .project
        .as_ref()
        .context("No release list")?;
    ensure!(hit.project_id == project && versions.len() > 1000);
    println!(
        "Fabric API history contains {} verified versions",
        versions.len()
    );
    for release in versions {
        release.validate()?;
        ensure!(release.project == project);
    }
    w.click("Fabric API");
    ensure!(w.app.content.picker.project.is_none());
    w.click("Versions");
    w.wait_for_step("Minecraft 26.4.1")?;
    // The open, verified history already includes this game and loader.
    let before = w.app.content.picker.filter.clone();
    let action = w
        .ctx
        .read_response(egui::Id::new(("browse-install", project, 2usize)))
        .context("Missing Both")?;
    let row_top = w.locate("Fabric API").top();
    w.click_at(action.rect.center());
    w.wait_for_step("Installed")?;
    w.expect("Fabric API");
    assert_eq!(w.app.content.picker.filter, before);
    assert!((row_top - w.locate("Fabric API").top()).abs() < 1.);
    let world = base.dir("world")?;
    let store = Store::new(&world, Kind::Server);
    for location in [Location::Mods, Location::Shared] {
        let files = store.list(location, &crate::job::Job::default())?;
        ensure!(files.len() == 1 && files[0].project_id == project);
        println!("Installed {} in {location:?}", files[0].file);
    }
    ensure!(
        store
            .list(Location::Unassigned, &crate::job::Job::default())?
            .is_empty()
    );
    let events = w
        .app
        .logs
        .entries()
        .iter()
        .filter_map(|entry| entry.details.data.as_ref())
        .filter(|data| data["projectId"] == project)
        .collect::<Vec<_>>();
    assert!(
        events.iter().any(|data| data["step"] == "versions"
            && data["accepted"].as_u64().is_some_and(|n| n > 1000))
    );
    assert!(events.iter().any(|data| data["step"] == "install"
        && data["outcome"] == "completed"
        && data["versionId"].is_string()
        && data["usedOpenHistory"] == true));
    Ok(())
}

/// The project is client-only. Its two required libraries also support servers.
/// A supported side is not a reason to install an extra copy there.
#[test]
#[ignore = "Installs a public Modrinth release and two real dependencies into a private temporary server"]
fn browse_reviews_client_dependencies_and_only_installs_to_the_approved_side() -> Result<()> {
    install_mod_menu(false)
}

#[test]
#[ignore = "Checks the on-disk result of sharing only one library with the server"]
fn browse_reviews_client_dependencies_and_chooses_both_for_one_library() -> Result<()> {
    install_mod_menu(true)
}

fn choose_both(w: &mut Window, project: &str, both: bool) -> Result<()> {
    let response = w
        .ctx
        .read_response(egui::Id::new(("dependency-side", project, both)))
        .with_context(|| format!("Missing dependency choice for {project}"))?;
    ensure!(response.sense.senses_click() && response.rect.width() >= 40.);
    w.click_at(response.rect.center());
    w.settle();
    Ok(())
}

#[test]
fn changing_one_dependency_can_be_undone_or_cancelled() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = host(&base, "1.21.1")?;
    w.size = egui::vec2(778., 544.);
    w.app.fixture_mods("mods-dependencies")?;
    w.settle();
    w.expect("Needed by Blue Skies");
    assert!(
        w.ctx
            .read_response(egui::Id::new(("dependency-side", "blue1234", true)))
            .is_none()
    );
    let store_root = base.dir("world")?;
    let store = Store::new(&store_root, Kind::Server);
    let list = || -> Result<Vec<_>> {
        Ok(store
            .list(Location::Mods, &crate::job::Job::default())?
            .into_iter()
            .map(|i| i.file)
            .collect())
    };
    let before = list()?;
    choose_both(&mut w, "library1", true)?;
    w.expect("Install 2 mods");
    w.expect("Client Only");
    assert_eq!(list()?, before);
    choose_both(&mut w, "library1", false)?;
    w.expect("Install 2 mods");
    choose_both(&mut w, "library1", true)?;
    w.click("Cancel");
    assert_eq!(list()?, before);
    assert!(!w.output.iter().any(|(s, _)| s == "Install 2 mods"));
    Ok(())
}

fn install_mod_menu(share_fabric: bool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = host(&base, "26.4.1")?;
    w.size = egui::vec2(800., 600.);
    w.dock("Content");
    w.click("Browse");
    w.tick(vec![Event::Text("Mod Menu".into())]);
    w.press(egui::Key::Enter);
    w.wait_for_step("Mod Menu")?;
    let id = "mOgUt4GM";
    // Pin the version shown in this example even if a newer release was published.
    let project = w
        .app
        .content
        .picker
        .result
        .as_ref()
        .context("Missing results")?
        .hits
        .iter()
        .find(|hit| hit.project_id == id)
        .cloned()
        .context("No matching project")?;
    let release = crate::catalog::by_id(&w.app.hub.web, "YGfRZrvk", "mod")?;
    ensure!(release.project == id);
    w.app.content.picker.project = Some((project, vec![release]));
    w.settle();
    let filter = w.app.content.picker.filter.clone();
    let action = w
        .ctx
        .read_response(egui::Id::new(("browse-install", id, 1usize)))
        .context("Missing client action")?;
    w.click_at(action.rect.center());
    w.wait_for_step("2 required dependencies")?;
    for name in [
        "Needed by Mod Menu",
        "Main mod",
        "Client Only",
        "Suggested",
        "Supports",
        "Install on",
        "Fabric API",
        "Text Placeholder API",
        "Install 3 mods",
    ] {
        w.expect(name);
    }
    let world = base.dir("world")?;
    let store = Store::new(&world, Kind::Server);
    let job = crate::job::Job::default();
    let empty = || -> Result<()> {
        for location in [Location::Mods, Location::Shared, Location::Unassigned] {
            ensure!(
                store.list(location, &job)?.is_empty(),
                "An unconfirmed file was installed"
            );
        }
        Ok(())
    };
    empty()?;
    choose_both(&mut w, "P7dR8mSH", true)?;
    empty()?;
    w.click("Client Only");
    let unassigned = w
        .output
        .iter()
        .rev()
        .find(|(t, _)| t == "Unassigned")
        .context("No unassigned option")?
        .1;
    ensure!(
        !w.output
            .iter()
            .any(|(label, _)| label == "Server Only" || label == "Client & Server")
    );
    w.click_at(unassigned.center());
    w.wait_for_step("Use client only")?;
    assert!(
        w.ctx
            .read_response(egui::Id::new(("dependency-side", "P7dR8mSH", true)))
            .is_none()
    );
    empty()?;
    w.click("Use client only");
    w.wait_for_step("Suggested")?;
    w.expect("Client Only");
    empty()?;
    assert!(
        w.ctx
            .read_response(egui::Id::new(("dependency-side", id, true)))
            .is_none()
    );
    if share_fabric {
        choose_both(&mut w, "eXts2L7r", true)?;
        choose_both(&mut w, "P7dR8mSH", true)?;
        choose_both(&mut w, "eXts2L7r", false)?;
        w.expect("Client Only");
        w.expect("Install 3 mods");
        empty()?;
    }
    w.click("Install 3 mods");
    w.wait_for_step("Installed")?;
    w.expect("Browse");
    assert_eq!(filter, w.app.content.picker.filter);
    ensure!(store.list(Location::Unassigned, &job)?.is_empty());
    let server = store.list(Location::Mods, &job)?;
    let installed = store.list(Location::Shared, &job)?;
    let mut ids = installed
        .iter()
        .map(|m| m.project_id.as_str())
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, ["P7dR8mSH", "eXts2L7r", "mOgUt4GM"]);
    if share_fabric {
        ensure!(
            server.len() == 1 && server[0].project_id == "P7dR8mSH",
            "Only Fabric API belongs on the server"
        );
        let fabric = installed
            .iter()
            .find(|f| f.project_id == "P7dR8mSH")
            .unwrap();
        assert_eq!(server[0].version_id, fabric.version_id);
        assert_eq!(server[0].sha256, fabric.sha256);
        println!("Client has all 3 mods. Only Fabric API has an identical server copy.");
    } else {
        ensure!(server.is_empty());
        println!("Approved 3 client files. Server and unassigned folders stayed empty.");
    }
    Ok(())
}

#[test]
fn hosts_can_require_shaders_and_resource_packs_independently() -> Result<()> {
    use crate::management::{Management, Session};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("world")?;
    for kind in ["shaderpacks", "resourcepacks"] {
        std::fs::write(
            server.dir(&format!("client/{kind}"))?.child("demo.zip")?,
            kind,
        )?;
    }
    let mut w = host(&base, "1.21.1")?;
    let control = Management::start(&base.dir("keys")?, &server, "test", "127.0.0.1:0".parse()?)?;
    let peer = Session::register(&control.invite("127.0.0.1")?, "friend", "Guest")?;
    assert_eq!(peer.assets("shaderpacks")?[0]["required"], false);
    w.dock("Content");
    w.click("Shaders");
    w.click("Required");
    assert_eq!(peer.assets("shaderpacks")?[0]["required"], true);
    assert_eq!(peer.assets("resourcepacks")?[0]["required"], false);
    w.click("Resource Packs");
    w.click("Required");
    w.click("Shaders");
    w.click("Required");
    assert_eq!(peer.assets("shaderpacks")?[0]["required"], false);
    assert_eq!(peer.assets("resourcepacks")?[0]["required"], true);
    Ok(())
}
