use super::*;
use crate::{
    control::Client,
    desktop::{Page, ProfileTab},
    packs::{
        personal::Personal,
        remote::{self, Identity, Selected},
    },
    profile::versions::NewVersion,
    runtime::Runtime,
};

fn versions(w: &mut Window) {
    w.dock("Settings");
    w.click("Game files");
    w.expect("Edit content");
    assert!(!w.output.iter().any(|(text, _)| text == "Change version"));
    w.click("Pack versions");
    no_host(w);
    assert!(!w.output.iter().any(|(text, _)| text == "Use version"));
}

fn installed(base: &Root) -> Result<Window> {
    let mut w = start(base)?;
    w.drop_file(archive(base)?);
    w.click("Install modpack");
    w.expect("Sign in with Microsoft");
    Ok(w)
}

#[test]
fn pack_version_switch_preserves_edited_mods_worlds_and_the_profile() -> Result<()> {
    for size in [egui::vec2(800., 600.), egui::vec2(1300., 850.)] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut w = installed(&base)?;
        w.size = size;
        let id = w.app.id();
        let original = w.app.root()?;
        let world = original.dir("saves/My World")?.child("level.dat")?;
        fs::write(&world, b"playthrough")?;
        w.dock("Content");
        w.click("Disable");
        assert!(original.child("mods/alpine.jar.disabled")?.exists());
        let item = w.app.selected()?.clone();
        assert!(
            w.app
                .profile
                .switch_runtime(
                    &item,
                    &w.app.friend.config,
                    Runtime::new("1.0", "vanilla", "")?
                )
                .is_err()
        );
        versions(&mut w);
        w.expect("Choose archive");
        let older = pack_version(&base.dir("older")?, false, "v1", "1.20.1")?;
        w.drop_file(older.clone());
        w.expect("Install version");
        w.press(egui::Key::Escape);
        w.expect("Choose archive");
        assert!(!original.child(".core-versions")?.exists());
        w.drop_file(older);
        w.click("Install version");
        let prompt = w.app.confirm.as_ref().context("No pack world warning")?;
        assert!(prompt.body.contains("1.20.1") && prompt.body.contains("damage"));
        w.click("Cancel");
        assert!(w.app.root()? == original && !original.child(".core-versions")?.exists());
        w.click("Install version");
        w.click("Install & switch");
        w.expect("Sign in with Microsoft");
        let other = w.app.root()?;
        assert!(other != original);
        assert_eq!(w.app.id(), id);
        assert_eq!(w.app.profile.data.instances.len(), 1);
        let cfg = Client::load(&other)?;
        assert_eq!(
            cfg.local_runtime(w.app.selected()?)?.minecraft_version,
            "1.20.1"
        );
        assert_eq!(cfg.personal_pack.context("Missing release")?.version, "v1");
        assert!(other.child("mods/alpine.jar")?.is_file());
        let shared = other.child("saves/My World/level.dat")?;
        assert_eq!(fs::read(&shared)?, b"playthrough");
        assert!(!world.exists());
        fs::write(&shared, b"later progress")?;
        assert!(original.child("mods/alpine.jar.disabled")?.exists());
        assert!(!crate::packs::state::active(&other, Kind::Client)?);
        w.dock("Content");
        w.click("Disable");
        assert!(other.child("mods/alpine.jar.disabled")?.is_file());
        drop(w);
        let mut w = Window::open(&base.dir("launcher")?)?;
        versions(&mut w);
        w.click("Switch back");
        w.click("Switch version");
        w.expect("Sign in with Microsoft");
        assert!(w.app.root()? == original);
        assert_eq!(fs::read(&world)?, b"later progress");
        assert!(!shared.exists());
        assert!(original.child("mods/alpine.jar.disabled")?.is_file());
        versions(&mut w);
        w.click("Switch back");
        w.click("Switch anyway");
        assert!(w.app.root()? == other && other.child("mods/alpine.jar.disabled")?.is_file());
        assert_eq!(w.app.selected()?.saved_versions()?.len(), 1);
        w.app.hub.forget(&mut w.app.profile, &id)?;
        w.app.reload();
        w.app.setup_versions = Some((std::time::Instant::now(), vec!["1.21.1".into()]));
        w.app.start_setup(Page::Standalone);
        w.app
            .folder_selected(original.path().to_owned(), Kind::Client)?;
        w.settle();
        assert!(w.app.root()? == other);
        assert_eq!(fs::read(&shared)?, b"later progress");
        assert_eq!(w.app.selected()?.saved_versions()?.len(), 1);
        versions(&mut w);
        w.click("Switch back");
        w.click("Switch version");
        assert!(w.app.root()? == original && other.child("mods/alpine.jar.disabled")?.is_file());
        assert_eq!(fs::read(&world)?, b"later progress");
        assert!(!shared.exists());
    }
    Ok(())
}

fn pick(base: &Root, identity: Identity) -> Result<Selected> {
    let mut selected = remote::local_for(&archive(base)?, Kind::Client, &Job::default())?;
    selected.source.identity = identity;
    Ok(selected)
}

#[test]
fn pack_version_duplicate_archive_returns_to_settings_with_the_reason() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = installed(&base)?;
    let root = w.app.root()?;
    versions(&mut w);
    w.drop_file(base.child("download.mrpack")?);
    w.expect("Choose archive");
    assert!(
        w.app
            .notice
            .as_ref()
            .is_some_and(|(msg, _, _)| msg.contains("already using this release"))
    );
    assert!(w.app.root()? == root && !root.child(".core-versions")?.exists());
    w.drop_file(pack_version(&base.dir("another")?, false, "v3", "1.21.4")?);
    w.expect("Install version");
    w.press(egui::Key::Escape);
    w.expect("Choose archive");
    Ok(())
}

#[test]
fn pack_version_switch_rejects_duplicate_downloads_wrong_sources_and_cancellation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let w = installed(&base)?;
    let item = w.app.selected()?;
    let config = &w.app.friend.config;
    let root = w.app.root()?;
    let copy = Personal::new(remote::local_for(
        &base.child("download.mrpack")?,
        Kind::Client,
        &Job::default(),
    )?)?;
    assert!(NewVersion::pack(item, config, &copy).is_err());
    let invalid = Personal::new(pick(&base.dir("other")?, modrinth("project", "version"))?)?;
    assert!(NewVersion::pack(item, config, &invalid).is_err());
    assert!(!root.child(".core-versions")?.exists());
    let new = pack_version(&base.dir("upgrade")?, false, "v3", "1.21.4")?;
    let next = Personal::new(remote::local_for(&new, Kind::Client, &Job::default())?)?;
    let draft = NewVersion::pack(item, config, &next)?;
    let pending = draft.root()?;
    let stopped = Job::default();
    stopped.cancel();
    assert!(
        next.write_game(
            &w.app.hub.web,
            &pending,
            draft.config(item, config),
            &[],
            &stopped
        )
        .is_err()
    );
    drop(draft);
    assert!(!pending.path().exists());
    assert!(item.saved_versions()?.is_empty());
    assert!(w.app.root()? == root);
    Ok(())
}

fn modrinth(project: &str, id: &str) -> Identity {
    Identity::Modrinth {
        project_id: project.into(),
        version_id: id.into(),
        artifact_set_digest: "ab".repeat(32),
    }
}
fn github(repo: &str, id: &str) -> Identity {
    Identity::Github {
        repository_id: repo.into(),
        github_owner: "sample".into(),
        github_repo: "example".into(),
        release_id: id.into(),
        selected_asset_ids: vec!["543".into()],
        artifact_set_digest: "ef".repeat(32),
    }
}
#[test]
fn pack_version_switch_pins_the_project_and_uses_release_ids_instead_of_titles() -> Result<()> {
    for (first, different, other) in [
        (
            modrinth("project", "v1"),
            modrinth("project", "v2"),
            modrinth("wrong", "v2"),
        ),
        (github("123", "1"), github("123", "2"), github("456", "2")),
    ] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut w = start(&base)?;
        let original = Personal::new(pick(&base.dir("first")?, first.clone())?)?;
        let item = original.install(
            &w.app.hub.web,
            &base.child("Pack")?,
            &[],
            4.,
            &Job::default(),
        )?;
        w.app.register(item.clone())?;
        let config = Client::load(&item.root()?)?;
        let recorded = config
            .personal_pack
            .as_ref()
            .context("Missing release source")?;
        assert_eq!(recorded.identity.as_ref(), Some(&first));
        assert!(NewVersion::pack(&item, &config, &original).is_err());
        let wrong = Personal::new(pick(&base.dir("wrong")?, other)?)?;
        assert!(NewVersion::pack(&item, &config, &wrong).is_err());
        let next = Personal::new(pick(&base.dir("second")?, different.clone())?)?;
        let draft = NewVersion::pack(&item, &config, &next)?;
        next.write_game(
            &w.app.hub.web,
            &draft.root()?,
            draft.config(&item, &config),
            &[],
            &Job::default(),
        )?;
        w.app
            .hub
            .change_version(&mut w.app.profile, &item.id, |p| {
                draft.publish(p, &item, &config)
            })?;
        w.app.version_changed();
        let updated = &w.app.friend.config;
        assert_eq!(
            updated.personal_pack.as_ref().unwrap().identity,
            Some(different)
        );
        assert!(NewVersion::pack(w.app.selected()?, updated, &original).is_err());
        versions(&mut w);
        w.expect("Browse releases");
        w.click("Switch back");
        assert!(w.app.root()? == item.root()?);
    }
    Ok(())
}

#[test]
fn pack_version_switch_from_legacy_metadata_asks_first_and_can_go_back() -> Result<()> {
    for provider in ["Modrinth", "GitHub"] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut w = installed(&base)?;
        let root = w.app.root()?;
        let mut cfg: Value = read_json(&root.child(CLIENT_CONFIG)?)?;
        cfg["personalPack"] = json!({"title":"Mountain Trails","version":"v2","provider":provider});
        write_json(&root.child(CLIENT_CONFIG)?, &cfg)?;
        w.app.reload();
        versions(&mut w);
        w.expect("Find project");
        w.click("Find project");
        assert!(w.app.page == Page::PersonalPack);
        if provider == "Modrinth" {
            assert_eq!(w.app.pack.picker.filter.search, "Mountain Trails");
        }
        w.click("Back to pack versions");
        assert!(w.app.page == Page::Settings && w.app.profile_tab == ProfileTab::Versions);
        assert!(w.app.root()? == root);
        assert!(!root.child(".core-versions")?.exists());
    }
    Ok(())
}

fn live_round_trip(w: &mut Window, selected: Selected, github_title: Option<String>) -> Result<()> {
    use crate::{desktop::setup::tests::level, profile::ownership::FolderId};
    let before = selected.source.version.clone();
    w.app.choose_personal(selected)?;
    w.settle();
    w.click("Install modpack");
    w.wait_for_step("Sign in with Microsoft")?;
    let id = w.app.id();
    let original = w.app.root()?;
    let first = Client::load(&original)?;
    let save = level(
        &original,
        19133,
        &first.local_runtime(w.app.selected()?)?.minecraft_version,
    )?;
    let saves = FolderId::read(&original.child("saves")?)?;
    let custom = original.dir("config")?.child("my-local-change.txt")?;
    fs::write(&custom, b"keep my edits")?;
    println!("Installed {before}, looking up the original project from its saved ID");
    versions(w);
    w.click("Browse releases");
    if let Some(title) = github_title {
        w.wait_for_step("Release history")?;
        w.click(&title);
        w.wait_for_step("Download client pack")?;
        w.click("Download client pack");
    } else {
        w.wait_for_step("Versions")?;
        let (hit, choices) = w
            .app
            .pack
            .picker
            .project
            .as_ref()
            .context("Missing pack history")?;
        assert_eq!(hit.project_id, "1KVo5zza");
        let next = choices
            .iter()
            .find(|v| {
                v.channel == "release"
                    && v.id != "N276l2ON"
                    && v.loaders.iter().any(|loader| loader == "fabric")
            })
            .context("No other stable Fabric pack")?;
        let label = next.number.clone();
        println!("Found {} versions, choosing {label}", choices.len());
        w.click(&label);
    }
    w.wait_for_step("Install version")?;
    let next = w
        .app
        .pack
        .personal
        .as_ref()
        .context("Missing client pack")?;
    let totals = next.selected().bundle.totals(&[])?;
    let origin = next.origin();
    let rt = next
        .selected()
        .bundle
        .runtime
        .clone()
        .context("Missing version")?;
    println!(
        "{} {} · Minecraft {} · {} mods · {} files",
        origin.provider, origin.version, rt.minecraft_version, totals.mods, totals.files
    );
    let start = std::time::Instant::now();
    w.click("Install version");
    w.click("Install & switch");
    w.wait_for_step("Sign in with Microsoft")?;
    let other = w.app.root()?;
    assert_eq!(FolderId::read(&other.child("saves")?)?, saves);
    assert_eq!(fs::read(other.child("saves/Home/level.dat")?)?, save);
    assert!(!original.child("saves")?.exists());
    let latest = level(&other, 19133, &rt.minecraft_version)?;
    let cfg = Client::load(&other)?;
    assert_eq!(cfg.local_runtime(w.app.selected()?)?, rt);
    assert_eq!(cfg.personal_pack, Some(origin));
    assert!(original != other && !other.child("config/my-local-change.txt")?.exists());
    assert_eq!(w.app.id(), id);
    let mods = Store::new(&other, Kind::Client).list(Location::Mods, &Job::default())?;
    assert!(!mods.is_empty() && mods.iter().all(|m| !m.managed));
    println!(
        "Installed in {} ms. Found {} editable mods.",
        start.elapsed().as_millis(),
        mods.len()
    );
    versions(w);
    w.click("Switch back");
    let action = w
        .app
        .confirm
        .as_ref()
        .context("Missing pack warning")?
        .button
        .clone();
    ensure!(matches!(
        action.as_str(),
        "Switch anyway" | "Switch version"
    ));
    w.click(&action);
    w.wait_for_step("Sign in with Microsoft")?;
    assert!(w.app.root()? == original);
    assert_eq!(FolderId::read(&original.child("saves")?)?, saves);
    assert_eq!(fs::read(original.child("saves/Home/level.dat")?)?, latest);
    assert!(!other.child("saves")?.exists());
    assert_eq!(w.app.friend.config.personal_pack, first.personal_pack);
    assert_eq!(fs::read(&custom)?, b"keep my edits");
    assert_eq!(w.app.profile.data.instances.len(), 1);
    println!("Original {before} and user edit restored with the same saves and latest world data.");
    Ok(())
}

#[test]
#[ignore = "Downloads two public Fabulously Optimized modpack releases into one temporary profile"]
fn pack_version_live_modrinth() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    let web = &w.app.hub.web;
    let release = crate::catalog::by_id(web, "N276l2ON", "modpack")?;
    let selected = remote::modrinth(web, &release, Kind::Client, &Job::default())?;
    live_round_trip(&mut w, selected, None)
}

#[test]
#[ignore = "Downloads two TerraFirmaGreg client releases from GitHub into one temporary profile"]
fn pack_version_live_github() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    let web = &w.app.hub.web;
    let repo = remote::Github::parse("https://github.com/TerraFirmaGreg-Team/Modpack-Modern")?;
    let list = repo.releases(web, 1)?;
    let mut published = list
        .iter()
        .filter(|r| !r.prerelease && r.assets.iter().any(|asset| asset.file.ends_with(".mrpack")));
    let next = published.next().context("No GitHub client releases")?;
    let older = published
        .next()
        .context("No second GitHub client release")?;
    let pack = older
        .assets
        .iter()
        .find(|a| a.file.ends_with(".mrpack"))
        .context("Missing client archive")?;
    println!("GitHub {} to {}", older.tag, next.tag);
    let selected = older.resolve(web, &pack.id, Kind::Client, &Job::default())?;
    live_round_trip(&mut w, selected, Some(next.title.clone()))
}
