use super::*;
use crate::desktop::Page;
use std::time::Instant;

const PROMPT: &str = "We found your previous profiles";
const MANUAL: &str = "Import from Minecraft Core";

fn absent(w: &Window, label: &str) {
    assert!(
        !w.output.iter().any(|(text, _)| text == label),
        "Unexpected {label}"
    );
}

fn reopen(base: &Root) -> Result<Window> {
    let mut w = Window::open(&base.dir("current")?)?;
    w.app.set_legacy_source(base.dir("Previous launcher")?);
    w.settle();
    Ok(w)
}

#[test]
fn a_clean_install_has_no_import_controls() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = Window::open(&Root::open(tmp.path())?)?;
    absent(&w, PROMPT);
    absent(&w, MANUAL);
    w.click("⚙");
    w.expect("General");
    absent(&w, MANUAL);
    Ok(())
}

// The real startup lookup is gated on the installed Windows profile. Give only
// the child test process a private roaming directory, never the rest of the suite.
#[cfg(windows)]
#[test]
fn installed_import_discovery_respects_the_profile_boundary() -> Result<()> {
    const CHILD: &str = "MC_TEST_IMPORT_ROAMING";
    if let Some(roaming) = std::env::var_os(CHILD) {
        assert_eq!(Some(&roaming), std::env::var_os("APPDATA").as_ref());
        let base = Root::open(std::path::Path::new(&roaming))?;
        assert!(std::fs::read_dir(base.path())?.next().is_none());
        let old = base
            .dir("Minecraft Core/config")?
            .child("minecraft-core-config.json")?;
        let list = serde_json::to_vec(&serde_json::json!({"instances":[{
            "id":"old", "type":"server", "name":"Hills", "path":base.dir("Hills")?.path()
        }]}))?;
        std::fs::write(&old, &list)?;
        let isolated = Window::open(&base.dir("isolated")?)?;
        absent(&isolated, PROMPT);
        assert!(isolated.app.legacy_source.is_none());
        let current = base.dir(crate::desktop::native::PROFILE)?;
        let mut w = Window::open(&current)?;
        if crate::update::enabled() {
            w.expect(PROMPT);
            w.click("Skip");
            drop(w);
            let mut reopened = Window::open(&current)?;
            absent(&reopened, PROMPT);
            reopened.click("⚙");
            reopened.expect(MANUAL);
        } else {
            absent(&w, PROMPT);
            w.click("⚙");
            absent(&w, MANUAL);
        }
        assert_eq!(std::fs::read(old)?, list);
        return Ok(());
    }

    let tmp = tempfile::tempdir()?;
    let child = std::process::Command::new(std::env::current_exe()?)
        .arg("installed_import_discovery_respects_the_profile_boundary")
        .env(CHILD, tmp.path())
        .env("APPDATA", tmp.path())
        .output()?;
    assert!(
        child.status.success() && tmp.path().join("Minecraft Core/config").is_dir(),
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    Ok(())
}

#[test]
fn skip_is_remembered_and_only_settings_can_reopen_the_picker() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("current")?;
    let mut w = Window::open(&profile)?;
    w.app.fixture_old_profiles(&base)?;
    w.settle();
    w.expect(PROMPT);
    w.expect("Would you like to bring them into Core Launcher?");
    w.click("Skip");
    absent(&w, PROMPT);
    absent(&w, MANUAL);
    assert!(w.app.profile.data.instances.is_empty());
    drop(w);

    let mut w = reopen(&base)?;
    absent(&w, PROMPT);
    absent(&w, MANUAL);
    w.click("⚙");
    w.expect("General");
    w.click(MANUAL);
    w.expect("From Minecraft Core");
    w.click("Done");
    assert!(w.app.profile.data.instances.is_empty());
    absent(&w, PROMPT);
    absent(&w, MANUAL);
    Ok(())
}

#[test]
fn reviewing_without_importing_is_also_a_one_time_choice() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("current")?;
    let mut w = Window::open(&profile)?;
    w.app.fixture_old_profiles(&base)?;
    w.settle();
    w.expect(PROMPT);
    w.click("Review profiles");
    w.expect("From Minecraft Core");
    w.click("Done");
    drop(w);
    let w = reopen(&base)?;
    absent(&w, PROMPT);
    absent(&w, MANUAL);
    assert!(w.app.profile.data.instances.is_empty());
    Ok(())
}

#[test]
fn empty_invalid_and_already_listed_profiles_do_not_trigger_a_prompt() -> Result<()> {
    use crate::profile::{Instance, Profile, legacy::FILE};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let old = base.dir("Previous launcher")?;
    old.dir("config")?;
    let path = old.child(FILE)?;
    let existing = base.dir("Existing")?;
    let server = Instance::new(Kind::Server, "Existing", existing.path())?;
    Profile::open(base.dir("current")?.path())?.edit(|data| data.register(server.clone()))?;
    for list in [
        b"{bad json".to_vec(),
        br#"{"instances":[]}"#.to_vec(),
        br#"{"instances":[null,{"name":"broken"}]}"#.to_vec(),
        serde_json::to_vec(&serde_json::json!({"instances":[server]}))?,
    ] {
        std::fs::write(&path, &list)?;
        let w = reopen(&base)?;
        absent(&w, PROMPT);
        assert_eq!(std::fs::read(&path)?, list);
    }
    // Encountering an empty list shouldn't consume an offer for a later valid list.
    let mut w = Window::open(&base.dir("current")?)?;
    w.app.fixture_old_profiles(&base)?;
    w.settle();
    w.expect(PROMPT);
    w.click("Skip");
    assert_eq!(w.app.selected()?.name, "Existing");
    Ok(())
}

#[test]
fn dismissing_with_escape_keeps_manual_import_and_unsaved_settings_safe() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = Window::open(&base.dir("current")?)?;
    w.app.fixture_old_profiles(&base)?;
    w.settle();
    w.expect(PROMPT);
    w.press(egui::Key::Escape);
    absent(&w, PROMPT);
    drop(w);
    let mut w = reopen(&base)?;
    absent(&w, PROMPT);
    w.click("⚙");
    w.click("Minimize to system tray");
    w.expect("Save");
    w.click(MANUAL);
    w.expect("Save");
    absent(&w, "From Minecraft Core");
    w.click("Cancel");
    w.click("⚙");
    w.click(MANUAL);
    w.expect("From Minecraft Core");
    w.press(egui::Key::Escape);
    absent(&w, "From Minecraft Core");
    Ok(())
}

fn select(w: &mut Window, index: usize) {
    let r = w
        .ctx
        .read_response(egui::Id::new(("legacy-row", index)))
        .expect("legacy action");
    w.click_at(r.rect.center());
}

#[test]
fn review_accepts_multiple_profiles_and_preserves_the_active_game() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("current")?;
    let mut w = Window::open(&profile)?;
    assert!(w.app.legacy_source.is_none());
    w.app.fixture_old_profiles(&base)?;
    w.size = egui::vec2(850., 650.);
    w.settle();
    w.click("Review profiles");
    w.expect("From Minecraft Core");
    w.expect("Server  ·  Ready");
    w.expect("Client  ·  Needs an invite");
    w.expect("Server  ·  Setup unfinished");
    w.expect("Client  ·  Folder missing");
    select(&mut w, 0);
    w.click("Cancel");
    assert!(w.app.profile.data.instances.is_empty());
    select(&mut w, 0);
    w.click("Add to list");
    assert_eq!(w.app.selected()?.name, "Oak Hollow");
    let id = w.app.id();
    w.expect("From Minecraft Core");
    w.expect("Server  ·  Already listed");
    assert!(
        w.ctx
            .read_response(egui::Id::new(("legacy-row", 0usize)))
            .is_none()
    );
    select(&mut w, 1);
    w.expect("Add this client?");
    w.click("Add to list");
    w.expect("Client  ·  Already listed");
    w.click("Done");
    absent(&w, "From Minecraft Core");
    w.click("Instances menu");
    w.expect("Profiles & servers");
    absent(&w, MANUAL);
    assert_eq!(w.app.id(), id);
    assert_eq!(w.app.hub.instances().len(), 2);
    w.click("Guest");
    w.expect("Sign in with Microsoft");
    assert!(!w.app.friend.paired());
    w.click("⚙");
    w.click(MANUAL);
    select(&mut w, 2);
    w.app.setup_versions = Some((Instant::now(), vec!["1.21.1".into()]));
    w.click("Continue setup");
    assert_eq!(w.app.page, Page::Custom);
    assert_eq!(w.app.setup.folder, Some(base.child("River")?));
    assert_eq!(w.app.hub.instances().len(), 2);
    drop(w);
    let reopened = reopen(&base)?;
    absent(&reopened, PROMPT);
    assert_eq!(reopened.app.selected()?.name, "Guest");
    assert!(
        reopened
            .app
            .profile
            .data
            .instances
            .iter()
            .all(|item| !item.has_receipt())
    );
    Ok(())
}
