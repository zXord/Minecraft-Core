//! Public catalog tests. Disposable clients only. No Microsoft credentials,
//! server setup or Minecraft process are involved.
use super::*;
use crate::{client, mods::Edit, packs::input::Format};
use std::time::Instant;

fn apply(mut w: Window, provider: &str) -> Result<Window> {
    w.wait_for_step("Install modpack")?;
    no_host(&w);
    let selected = w
        .app
        .pack
        .personal
        .as_ref()
        .context("No client archive")?
        .selected();
    let totals = selected.bundle.totals(&[])?;
    println!(
        "PACK {} {} {:?} {:?} files={} mods={} download_bytes={:?} sha256={}",
        selected.source.title,
        selected.source.version,
        selected.bundle.format,
        selected.bundle.runtime,
        totals.files,
        totals.mods,
        totals.download_bytes,
        selected.bundle.sha256
    );
    let start = Instant::now();
    w.click("Install modpack");
    w.wait_for_step("Sign in with Microsoft")?;
    no_host(&w);
    let root = w.app.root()?;
    let cfg = crate::control::Client::load(&root)?;
    let rt = cfg.local_runtime(w.app.selected()?)?;
    let origin = cfg.personal_pack.context("Missing pack information")?;
    assert_eq!(origin.provider, provider);
    assert!(!root.child("servers.dat")?.exists());
    assert!(!crate::packs::state::active(&root, Kind::Client)?);
    println!(
        "PROFILE {} {} {} elapsed_ms={} ram_gb={}",
        rt.minecraft_version,
        rt.loader_family,
        rt.loader_version,
        start.elapsed().as_millis(),
        cfg.max_memory
    );
    w.dock("Content");
    w.wait_for_step("My Mods")?;
    no_host(&w);
    let items = Store::new(&root, Kind::Client).list(Location::Mods, &Job::default())?;
    ensure!(!items.is_empty() && items.iter().all(|item| !item.managed));
    println!(
        "EDITABLE {} mods, {} verified Modrinth matches",
        items.len(),
        items.iter().filter(|i| !i.version_id.is_empty()).count()
    );
    Ok(w)
}

/// Prepare the official game files and validate the exact arguments that
/// would be passed to Java. This test never starts a game or signs in.
fn prepare_game(w: &Window, root: &Root, job: &Job) -> Result<()> {
    let cfg = crate::control::Client::load(root)?;
    let rt = cfg.local_runtime(w.app.selected()?)?;
    let start = Instant::now();
    let id = client::install(root, &rt, &w.app.hub.web, job)?;
    let installed = start.elapsed();
    let files = client::check_files(root, &rt, job)?;
    ensure!(files.ready(), "{files:?}");
    let data = client::resolved(root, &id)?;
    if let Some(required) = cfg.personal_pack.as_ref().and_then(|p| p.lwjgl.as_deref()) {
        client::check_lwjgl(&data, required)?;
    }
    let args = client::args(root, &data, &crate::auth::test_account().login, 2, None)?;
    ensure!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--quickPlay") || arg == "--server" || arg == "--port")
    );
    ensure!(!root.child("servers.dat")?.exists());
    println!(
        "RUNTIME {} {} files verified. Menu arguments OK. install_ms={}",
        rt.loader_family,
        files.checked,
        installed.as_millis()
    );
    Ok(())
}

fn github(multimc: bool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.click("GitHub");
    w.tick(vec![Event::Paste(
        "https://github.com/TerraFirmaGreg-Team/Modpack-Modern/releases/tag/0.13.21".into(),
    )]);
    w.press(egui::Key::Enter);
    w.wait_for_step("Download client pack")?;
    w.click("3 other files");
    w.expect("Unsupported");
    w.expect("Server only");
    let file = |w: &Window, suffix: &str| -> Result<Pos2> {
        Ok(w.output
            .iter()
            .find(|(s, _)| s.ends_with(suffix))
            .with_context(|| format!("Missing {suffix}"))?
            .1
            .center())
    };
    for name in ["serverpack.zip", "curseforge.zip"] {
        w.click_at(file(&w, name)?);
        w.expect("Download client pack");
        w.expect("3 other files");
        ensure!(!w.app.busy());
    }
    if multimc {
        w.click_at(file(&w, "multimc.zip")?);
    }
    let start = Instant::now();
    w.click("Download client pack");
    w.wait_for_step("Install modpack")?;
    println!("ARCHIVE elapsed_ms={}", start.elapsed().as_millis());
    let selected = w
        .app
        .pack
        .personal
        .as_ref()
        .context("No selection")?
        .selected();
    let (format, hash) = if multimc {
        (
            Format::MultiMc,
            "8eb624dccbd4da2000f70ab74c85803afd5256070ae54441dd55678e04ddab81",
        )
    } else {
        (
            Format::Mrpack,
            "e769c21a167de6bb3bab41dc841f81d44950dfb5ec2e7b0099b05ffb79ccf0e7",
        )
    };
    assert_eq!(selected.bundle.format, format);
    assert_eq!(selected.bundle.sha256, hash);
    let w = apply(w, "GitHub")?;
    let root = w.app.root()?;
    let store = Store::new(&root, Kind::Client);
    let job = Job::default();
    let list = store.list(Location::Mods, &job)?;
    ensure!(list.len() >= 200);
    let a = list.iter().find(|i| i.enabled).context("No enabled mods")?;
    store.edit(a, Edit::Toggle, &job)?;
    let after = store.list(Location::Mods, &job)?;
    let off = after
        .iter()
        .find(|i| i.file == a.file && !i.enabled)
        .context("Toggle did not persist")?;
    store.edit(off, Edit::Delete, &job)?;
    let new_file = base.child("extra.jar")?;
    fs::write(&new_file, density::jar(5)?)?;
    store.import_files(&[Location::Mods], &[new_file], &job)?;
    drop(w);
    let mut again = Window::open(&base.dir("launcher")?)?;
    again.dock("Content");
    again.wait_for_step("My Mods")?;
    no_host(&again);
    if multimc {
        prepare_game(&again, &root, &job)?;
    }
    let end = store.list(Location::Mods, &job)?;
    assert_eq!(end.len(), list.len());
    assert!(end.iter().all(|i| i.file != a.file));
    assert!(end.iter().any(|i| i.file == "extra.jar" && !i.managed));
    println!(
        "REOPEN disabled, removed, added and verified {} editable mods",
        end.len()
    );
    Ok(())
}

#[test]
#[ignore = "Downloads TerraFirmaGreg MultiMC and runs the official Forge installer in a disposable client"]
fn personal_github_multimc() -> Result<()> {
    github(true)
}

#[test]
#[ignore = "Downloads and modifies the pinned TerraFirmaGreg MRPACK from GitHub"]
fn personal_github_mrpack() -> Result<()> {
    github(false)
}

fn select_modrinth(base: &Root) -> Result<Window> {
    let mut w = start(base)?;
    w.click("Modrinth");
    w.app.pack.picker.filter.search = "fabulously optimized".into();
    w.app.pack.picker.filter.mc = "1.21.1".into();
    w.app.pack.picker.filter.loader = "fabric".into();
    w.click("Search");
    w.wait_for_step("Fabulously Optimized")?;
    w.click("Fabulously Optimized");
    w.wait_for_step("Versions")?;
    let picker = &w.app.pack.picker;
    let (hit, versions) = picker.project.as_ref().unwrap();
    assert_eq!(hit.project_id, "1KVo5zza");
    assert!(versions.iter().all(|r| r.supports("1.21.1", "fabric")));
    let release = versions
        .iter()
        .find(|r| r.id == "N276l2ON")
        .context("Missing pinned pack version")?;
    let label = release.number.clone();
    w.click(&label);
    Ok(w)
}

#[test]
#[ignore = "Installs a real Modrinth release, then imports a generated previous game folder"]
fn personal_modrinth_folder_import() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = select_modrinth(&base)?;
    w.wait_for_step("Install modpack")?;
    w.click("Import data after setup");
    w.click("Install modpack");
    w.wait_for_step("Choose folder")?;
    let root = w.app.root()?;
    let before = fs::read(root.child(CLIENT_CONFIG)?)?;
    let job = Job::default();
    let store = Store::new(&root, Kind::Client);
    let mods = store.list(Location::Mods, &job)?;
    let api = mods
        .iter()
        .find(|m| m.project_id == "P7dR8mSH" && m.enabled)
        .context("Missing bundled Fabric API")?;
    let original = base.dir("Previous")?;
    let game = original.dir(".minecraft")?;
    fs::write(
        original.child("instance.json")?,
        br#"{"id":"1.21.1","launcher":{"version":"6.5.0","loaderVersion":{"type":"Fabric"}}}"#,
    )?;
    let duplicate = game.dir("mods")?.child("renamed.jar")?;
    fs::copy(root.child(&format!("mods/{}", api.file))?, &duplicate)?;
    let map = "XaeroWaypoints/Example/dim/waypoints.txt";
    game.dir("XaeroWaypoints/Example/dim")?;
    fs::write(game.child(map)?, b"waypoint:Spawn:S:1:64:8")?;
    let clock = Instant::now();
    w.app.review_data_folder(original.path().into())?;
    w.wait_for_step("Maps & waypoints")?;
    w.expect("Skipped files");
    w.click("Import data");
    w.wait_for_step("Import complete")?;
    let elapsed = clock.elapsed();
    assert_eq!(before, fs::read(root.child(CLIENT_CONFIG)?)?);
    assert!(duplicate.is_file());
    assert!(!root.child("mods/renamed.jar")?.exists());
    drop(w);
    let again = Window::open(&base.dir("launcher")?)?;
    assert_eq!(again.app.root()?, root);
    assert_eq!(fs::read(root.child(map)?)?, fs::read(game.child(map)?)?);
    let after = store.list(Location::Mods, &job)?;
    assert_eq!(mods.len(), after.len());
    assert_eq!(
        after
            .iter()
            .filter(|m| m.project_id == api.project_id)
            .count(),
        1
    );
    let config = crate::control::Client::load(&root)?;
    let pack = config.personal_pack.context("Missing pack after restart")?;
    assert_eq!(pack.provider, "Modrinth");
    println!(
        "IMPORT Modrinth N276l2ON mods={} time_ms={} restart=ok duplicate=skipped map=preserved",
        mods.len(),
        elapsed.as_millis()
    );
    drop(again);
    tmp.close()?;
    Ok(())
}

#[test]
#[ignore = "Downloads a public Modrinth pack, Minecraft, Fabric and Fabric API into an isolated client"]
fn personal_modrinth_profile_and_runtime() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let w = select_modrinth(&base)?;
    let mut w = apply(w, "Modrinth")?;
    let root = w.app.root()?;
    let rt = w.app.friend.config.local_runtime(w.app.selected()?)?;
    assert_eq!(rt.minecraft_version, "1.21.1");
    assert_eq!(rt.loader_family, "fabric");
    let store = Store::new(&root, Kind::Client);
    let job = Job::default();
    let mods = store.list(Location::Mods, &job)?;
    let api = mods
        .iter()
        .find(|m| m.file.starts_with("fabric-api-"))
        .context("No bundled Fabric API")?;
    assert_eq!(api.project_id, "P7dR8mSH");
    assert!(!api.version_id.is_empty());
    let same = crate::catalog::by_id(&w.app.hub.web, &api.version_id, "mod")?;
    let mut request = crate::mods::Request {
        target: vec![Location::Mods],
        mc: rt.minecraft_version.clone(),
        loader: rt.loader_family.clone(),
        release: same,
        optional: Vec::new(),
    };
    let error = store
        .propose(&w.app.hub.web, &request, &job)
        .err()
        .context("Duplicate install")?;
    assert_eq!(error.to_string(), "This release is already installed");
    request.release = crate::catalog::Release {
        kind: "mod".into(),
        project: "demo".into(),
        id: "demov2".into(),
        file: "demo.jar".into(),
        dependencies: vec![crate::catalog::Dependency {
            project_id: Some(api.project_id.clone()),
            version_id: Some(api.version_id.clone()),
            dependency_type: "required".into(),
            file_name: None,
        }],
        ..Default::default()
    };
    let plan = store.propose(&w.app.hub.web, &request, &job)?;
    assert!(plan.conflicts.is_empty());
    assert_eq!(plan.groups[0].files.len(), 1);
    assert_eq!(plan.groups[0].files[0].project, "demo");
    println!("MATCH recognized the installed Fabric API and reused it in a dependency plan");
    store.edit(api, Edit::Delete, &job)?;
    let another = mods
        .iter()
        .find(|m| m.file != api.file && m.enabled)
        .unwrap();
    store.edit(another, Edit::Toggle, &job)?;
    w.dock("Play");
    w.dock("Content");
    w.app.install_test_mod()?;
    w.wait_for_step("Browse")?;
    let edited = store.list(Location::Mods, &job)?;
    assert!(
        edited
            .iter()
            .any(|i| i.project_id == "P7dR8mSH" && !i.managed)
    );
    println!("EDIT removed bundled Fabric API and installed it from Browse");
    prepare_game(&w, &root, &job)?;
    let after = store.list(Location::Mods, &job)?;
    assert_eq!(after.len(), edited.len());
    assert!(after.iter().any(|i| i.file == another.file && !i.enabled));
    assert!(after.iter().any(|i| i.project_id == "P7dR8mSH"));
    println!("CUSTOMIZED replacement and disabled mod survived game setup");
    Ok(())
}
