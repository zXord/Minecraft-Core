use super::*;
use crate::desktop::Page;
use std::time::Instant;

fn select(w: &mut Window, index: usize) {
    let r = w
        .ctx
        .read_response(egui::Id::new(("legacy-row", index)))
        .expect("legacy action");
    w.click_at(r.rect.center());
}

#[test]
fn legacy_picker_adds_from_home_then_preserves_the_active_game_from_the_switcher() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("current")?;
    let mut w = Window::open(&profile)?;
    assert!(w.app.legacy_source.is_none());
    w.app.fixture_old_profiles(&base)?;
    w.size = egui::vec2(850., 650.);
    w.settle();
    w.click("Import from Minecraft Core");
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
    w.click("Instances menu");
    w.click("Import from Minecraft Core");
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
    w.expect("Profiles & servers");
    assert_eq!(w.app.id(), id);
    assert_eq!(w.app.hub.instances().len(), 2);
    w.click("Guest");
    w.expect("Sign in with Microsoft");
    assert!(!w.app.friend.paired());
    w.click("Instances menu");
    w.click("Import from Minecraft Core");
    select(&mut w, 2);
    w.app.setup_versions = Some((Instant::now(), vec!["1.21.1".into()]));
    w.click("Continue setup");
    assert_eq!(w.app.page, Page::Custom);
    assert_eq!(w.app.setup.folder, Some(base.child("River")?));
    assert_eq!(w.app.hub.instances().len(), 2);
    drop(w);
    let mut reopened = Window::open(&profile)?;
    reopened.settle();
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
