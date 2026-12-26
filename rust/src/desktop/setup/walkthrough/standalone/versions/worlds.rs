use super::*;
use crate::desktop::setup::tests::level;

fn profile(base: &Root, version: &str) -> Result<Window> {
    let mut w = local_client(base)?;
    let game = w.app.root()?;
    let mut client = Client::load(&game)?;
    client.standalone_runtime = Some(vanilla(version)?);
    client.save(&game)?;
    w.app.reload();
    w.size = egui::vec2(980., 680.);
    w.app.setup_versions = Some((
        Instant::now(),
        ["1.21.1", "1.10", "1.9", "1.6.4", "1.0"]
            .map(str::to_owned)
            .to_vec(),
    ));
    w.settle();
    Ok(w)
}

fn choose(w: &mut Window, current: &str, next: &str) {
    w.click("Profile settings");
    w.click("Game files");
    w.click("Change version");
    w.click(current);
    w.click(next);
    w.click("Use version");
}

#[test]
fn move_profile_includes_the_active_version_original_files_and_only_world() -> Result<()> {
    use crate::desktop::picker::Purpose;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = profile(&base, "1.9")?;
    let id = w.app.id();
    let old = w.app.root()?;
    fs::write(old.dir("screenshots")?.child("original.png")?, b"picture")?;
    let world = level(&old, 19133, "1.9")?;
    choose(&mut w, "1.9", "1.21.1");
    w.expect("Install & play");
    let current = w.app.root()?;
    assert_ne!(current, old);
    image::RgbImage::new(55, 44).save(current.dir("screenshots")?.child("active.png")?)?;
    let saves = FolderId::read(&current.child("saves")?)?;
    let destination = base.dir("New parent")?;
    let path = destination.path().join(old.path().file_name().unwrap());
    w.click("Profile settings");
    w.click("Game files");
    w.expect("Move folder…");
    w.app
        .choose_directory_with(Purpose::Move, move || Some(destination.path().to_owned()));
    w.settle();
    w.click("Move folder");
    assert_eq!(w.app.id(), id);
    assert_eq!(w.app.selected()?.path, path);
    assert!(!old.path().exists());
    assert_eq!(fs::read(path.join("screenshots/original.png"))?, b"picture");
    assert!(!path.join("saves").exists());
    let game = w.app.root()?;
    assert!(game.path().starts_with(&path) && game.path() != path);
    w.dock("Screenshots");
    w.wait_for_step("55 × 44")?;
    w.expect("active.png");
    assert!(!w.output.iter().any(|(s, _)| s == "original.png"));
    assert_eq!(FolderId::read(&game.child("saves")?)?, saves);
    assert_eq!(fs::read(game.child("saves/Home/level.dat")?)?, world);
    assert_eq!(w.app.selected()?.saved_versions()?.len(), 1);
    Ok(())
}

#[test]
fn mod_support_keeps_the_profile_and_single_save_directory_for_both_loaders() -> Result<()> {
    for (loader, build) in [("fabric", "0.16.12"), ("forge", "52.0.1")] {
        let tmp = tempfile::tempdir()?;
        let mut w = profile(&Root::open(tmp.path())?, "1.21.1")?;
        let old = w.app.root()?;
        let id = w.app.id();
        let bytes = level(&old, 19133, "1.21.1")?;
        let saves = FolderId::read(&old.child("saves")?)?;
        w.dock("Content");
        w.click("Add mod support");
        w.expect("Fabric");
        w.expect("Forge");
        w.press(egui::Key::Escape);
        w.expect("No resource packs installed");
        if loader == "forge" {
            w.click("Profile settings");
            w.click("Game files");
            w.click("Add mod support");
            w.click("Back to files");
        }
        w.click("Add mod support");
        w.app.setup.loader = loader.into();
        w.app.setup.version = build.into();
        w.app.setup.loaders = vec![build.into()];
        w.settle();
        let action = if loader == "forge" {
            "Enable Forge"
        } else {
            "Enable Fabric"
        };
        w.click(action);
        w.expect("Use your worlds with mods?");
        w.click("Cancel");
        assert!(w.app.root()? == old && !old.child(".core-versions")?.exists());
        w.click(action);
        w.click("Enable mods");
        w.expect("Mods");
        w.expect("Shaders");
        w.expect("Resource Packs");
        no_host(&w);
        w.click("Shaders");
        w.expect("Shader packs need a compatible shader mod. Install one from the Mods tab.");
        let root = w.app.root()?;
        assert_eq!(w.app.id(), id);
        assert_eq!(w.app.profile.data.instances.len(), 1);
        assert_eq!(
            w.app.friend.config.local_runtime(w.app.selected()?)?,
            Runtime::new("1.21.1", loader, build)?
        );
        assert_eq!(FolderId::read(&root.child("saves")?)?, saves);
        assert_eq!(fs::read(root.child("saves/Home/level.dat")?)?, bytes);
        assert!(!old.child("saves")?.exists());
        w.click("Profile settings");
        w.click("Game files");
        // Keep this test offline. The live picker test exercises the catalogs.
        w.app.profile_tab = crate::desktop::ProfileTab::Versions;
        w.app
            .setup
            .use_runtime(&Runtime::new("1.21.1", loader, build)?);
        w.app.setup.releases = vec!["1.21.1".to_owned()];
        w.app.setup.loaders = vec![build.to_owned()];
        w.settle();
        w.click("Switch back");
        w.click("Switch version");
        assert!(w.app.root()? == old);
        assert_eq!(FolderId::read(&old.child("saves")?)?, saves);
        assert_eq!(fs::read(old.child("saves/Home/level.dat")?)?, bytes);
    }
    Ok(())
}

#[test]
#[ignore = "Uses the public Fabric and Forge catalogs to select compatible builds"]
fn public_mod_support_picker() -> Result<()> {
    for loader in ["Fabric", "Forge"] {
        let tmp = tempfile::tempdir()?;
        let mut w = profile(&Root::open(tmp.path())?, "1.21.1")?;
        w.dock("Content");
        w.click("Add mod support");
        w.click(loader);
        let started = Instant::now();
        while w.app.busy() && started.elapsed().as_secs() < 60 {
            w.settle();
        }
        let version = w.app.setup.version.clone();
        assert!(!version.is_empty() && w.app.setup.loaders.contains(&version));
        println!("{loader} {version} for Minecraft 1.21.1");
        w.click(&format!("Enable {loader}"));
        w.expect("Mods");
        w.expect("Shaders");
        assert_eq!(
            w.app
                .friend
                .config
                .local_runtime(w.app.selected()?)?
                .loader_version,
            version
        );
    }
    Ok(())
}

#[test]
fn version_switch_guides_an_old_world_through_164_without_changing_it() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = profile(&Root::open(tmp.path())?, "1.0")?;
    let old = w.app.root()?;
    let original = level(&old, 19132, "")?;
    let identity = FolderId::read(&old.child("saves")?)?;
    choose(&mut w, "1.0", "1.21.1");
    let prompt = w.app.confirm.as_ref().context("No old-world guidance")?;
    assert!(prompt.body.contains("1.6.4") && prompt.body.contains("Save and Quit"));
    w.expect("Use 1.6.4 first");
    w.click("Cancel");
    assert!(w.app.root()? == old && !old.child(".core-versions")?.exists());
    w.click("Use version");
    w.click("Continue");
    w.expect("Install & play");
    let bridge = w.app.root()?;
    assert_eq!(
        w.app.friend.config.local_runtime(w.app.selected()?)?,
        vanilla("1.6.4")?
    );
    assert_eq!(fs::read(bridge.child("saves/Home/level.dat")?)?, original);
    assert_eq!(FolderId::read(&bridge.child("saves")?)?, identity);
    choose(&mut w, "1.6.4", "1.21.1");
    let prompt = w
        .app
        .confirm
        .as_ref()
        .context("Merely switching is not a conversion")?;
    assert!(prompt.body.contains("1.6.4"));
    w.click("Cancel");
    // Only the game changes this header. Once converted, stale .mcr files
    // left by the converter must not keep triggering the recommendation.
    let converted = level(&bridge, 19133, "")?;
    fs::write(
        bridge.dir("saves/Home/region")?.child("r.0.0.mcr")?,
        b"old region",
    )?;
    w.click("Use version");
    w.expect("Install & play");
    let current = w.app.root()?;
    assert_eq!(
        w.app.friend.config.local_runtime(w.app.selected()?)?,
        vanilla("1.21.1")?
    );
    assert_eq!(fs::read(current.child("saves/Home/level.dat")?)?, converted);
    assert_eq!(FolderId::read(&current.child("saves")?)?, identity);
    assert!(!bridge.child("saves")?.exists() && !old.child("saves")?.exists());
    Ok(())
}

#[test]
fn version_switch_warns_on_downgrades_and_respects_cancel() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = profile(&Root::open(tmp.path())?, "1.10")?;
    let old = w.app.root()?;
    let original = level(&old, 19133, "1.10")?;
    choose(&mut w, "1.10", "1.9");
    let prompt = w.app.confirm.as_ref().context("No downgrade warning")?;
    assert!(prompt.body.contains("damage") && prompt.body.contains("1.9"));
    w.click("Cancel");
    assert!(!old.child(".core-versions")?.exists());
    w.click("Use version");
    w.click("Switch anyway");
    w.expect("Install & play");
    assert_eq!(
        fs::read(w.app.root()?.child("saves/Home/level.dat")?)?,
        original
    );
    // Even a nominal upgrade can be too old for a world saved elsewhere.
    level(&w.app.root()?, 19133, "1.21.1")?;
    w.click("Profile settings");
    w.click("Game files");
    w.click("Change version");
    w.click("Switch back");
    w.expect("Switch anyway");
    w.click("Cancel");
    assert!(w.app.root()? != old);
    Ok(())
}

#[test]
fn version_switch_can_skip_legacy_conversion_without_creating_a_copy() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = profile(&Root::open(tmp.path())?, "1.0")?;
    let old = w.app.root()?;
    let original = level(&old, 19132, "")?;
    choose(&mut w, "1.0", "1.21.1");
    w.click("Use 1.6.4 first");
    w.click("Continue");
    assert_eq!(
        w.app.friend.config.local_runtime(w.app.selected()?)?,
        vanilla("1.21.1")?
    );
    assert_eq!(
        fs::read(w.app.root()?.child("saves/Home/level.dat")?)?,
        original
    );
    assert!(!old.child("saves")?.exists());
    Ok(())
}

#[test]
fn version_switch_offers_the_bridge_for_an_old_vanilla_world_before_adding_mods() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = profile(&Root::open(tmp.path())?, "1.0")?;
    let before = w.app.root()?;
    level(&before, 19132, "")?;
    w.app
        .review_worlds(Runtime::new("1.21.4", "fabric", "0.16.12")?, false, |_| {
            anyhow::bail!("Unexpected change")
        })?;
    w.settle();
    w.expect("Use 1.6.4 first");
    w.click("Cancel");
    assert!(w.app.root()? == before);
    Ok(())
}

#[test]
fn version_switch_legacy_guidance_does_not_cross_profiles() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = profile(&base, "1.0")?;
    let old = w.app.root()?;
    let bytes = level(&old, 19132, "")?;
    choose(&mut w, "1.0", "1.21.1");
    let prompt = w.app.confirm.take().context("Missing confirmation")?;
    let other = base.dir("Other")?;
    let item = Instance::standalone("Other", other.path())?;
    Client::standalone("Other", vanilla("1.21.1")?).save(&other)?;
    w.app.register(item)?;
    let crate::desktop::ConfirmAction::WithOption { apply, .. } = prompt.action else {
        anyhow::bail!("Expected upgrade option")
    };
    assert!(apply(&mut w.app, true).is_err());
    assert!(w.app.root()? == other && !other.child(".core-versions")?.exists());
    assert_eq!(fs::read(old.child("saves/Home/level.dat")?)?, bytes);
    Ok(())
}

#[test]
fn version_switch_continues_the_only_save_set_from_an_older_preview() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = profile(&Root::open(tmp.path())?, "1.0")?;
    let old = w.app.root()?;
    switch(&mut w.app, vanilla("1.9")?)?;
    let empty = w.app.root()?;
    // Earlier builds could leave worlds in an inactive installation.
    let bytes = level(&old, 19132, "")?;
    let id = FolderId::read(&old.child("saves")?)?;
    let lock = old.guard(".minecraft-core-runtime.lock")?;
    assert!(switch(&mut w.app, vanilla("1.10")?).is_err());
    drop(lock);
    assert!(w.app.root()? == empty);
    w.settle();
    choose(&mut w, "1.9", "1.21.1");
    w.expect("Use 1.6.4 first");
    w.click("Continue");
    let active = w.app.root()?;
    assert_eq!(
        w.app.friend.config.local_runtime(w.app.selected()?)?,
        vanilla("1.6.4")?
    );
    assert_eq!(FolderId::read(&active.child("saves")?)?, id);
    assert_eq!(fs::read(active.child("saves/Home/level.dat")?)?, bytes);
    assert!(!old.child("saves")?.exists() && !empty.child("saves")?.exists());
    Ok(())
}

#[test]
fn version_switch_does_not_guess_between_older_preview_saves() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = profile(&Root::open(tmp.path())?, "1.0")?;
    let a = w.app.root()?;
    switch(&mut w.app, vanilla("1.9")?)?;
    let b = w.app.root()?;
    switch(&mut w.app, vanilla("1.10")?)?;
    let active = w.app.root()?;
    let first = level(&a, 19132, "")?;
    let second = level(&b, 19133, "1.9")?;
    assert!(switch(&mut w.app, vanilla("1.21.1")?).is_err());
    assert!(w.app.root()? == active && !active.child("saves")?.exists());
    assert_eq!(fs::read(a.child("saves/Home/level.dat")?)?, first);
    assert_eq!(fs::read(b.child("saves/Home/level.dat")?)?, second);
    Ok(())
}
