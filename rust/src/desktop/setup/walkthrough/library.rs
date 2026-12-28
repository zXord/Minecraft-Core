use super::*;
use crate::{
    mods::fixtures::{cached, seed},
    profile::{Instance, Server},
};

#[test]
#[ignore = "Real Modrinth metadata and files in an isolated native profile"]
fn native_review_changes_the_exact_library_only_after_confirmation() -> Result<()> {
    use crate::{
        job::Job,
        mods::{self, Location, Store},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("host")?;
    Server {
        version: Some("26.1.2".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.19.3".into()),
        ..Default::default()
    }
    .save(&host)?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.size = egui::vec2(1200., 800.);
    let request = mods::fixtures::seed_pinned_pair(&host, &w.app.hub.web)?;
    let store = Store::new(&host, Kind::Server);
    let job = Job::default();
    w.app
        .register(Instance::new(Kind::Server, "Test host", host.path())?)?;
    w.dock("Content");
    w.app.fixture_host_releases(vec![request.release])?;
    w.settle();
    w.expect("Linked");
    for apply in [false, true] {
        if apply {
            w.click("Updates");
            w.click("Review");
        } else {
            w.click("Linked");
        }
        w.wait_for_step("Update files")?;
        w.expect("1 required dependency");
        w.expect("Needed by Iris Shaders");
        w.expect("Sodium");
        for (from, to) in [("1.10.9", "1.11.4"), ("0.8.12", "0.9.2")] {
            ensure!(
                w.output
                    .iter()
                    .any(|(s, _)| s.contains(from) && s.contains('→') && s.contains(to)),
                "Missing {from} → {to}: {:?}",
                w.output
            );
        }
        ensure!(!w.output.iter().any(|(s, _)| s == "Version conflicts"
            || s == "Enable and update"
            || s.contains("AANobbMI")
            || s.contains("tZQ3jqnf")));
        for file in ["Iris_Shaders.jar", "Sodium.jar"] {
            ensure!(host.child(&format!("client/mods/{file}"))?.is_file());
        }
        if apply {
            w.click("Update files");
        } else {
            w.click("Cancel");
            w.app.assert_remaining_server_updates(1);
        }
    }
    w.wait_for_step("No new updates found")?;
    w.app.assert_remaining_server_updates(0);
    w.app.verify_host_receipt()?;
    w.click("Library");
    ensure!(!w.output.iter().any(|(s, _)| s == "Linked"));
    let items = store.list(Location::Shared, &job)?;
    ensure!(items.len() == 2 && items.iter().all(|m| m.enabled));
    for id in ["sZbVsl2Q", "tZQ3jqnf"] {
        ensure!(items.iter().any(|m| m.version_id == id));
    }
    ensure!(store.list(Location::Mods, &job)?.is_empty());
    eprintln!(
        "Review → Cancel preserved both originals. Review → Update files replaced both and refreshed the library."
    );
    Ok(())
}

#[test]
#[ignore = "Real, isolated catalog and native linked update window"]
fn native_linked_review_starts_from_either_mod_and_applies_once() -> Result<()> {
    use crate::{
        job::Job,
        mods::{self, Location, Store},
    };
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("host")?;
    Server {
        version: Some("26.1.2".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.19.3".into()),
        ..Default::default()
    }
    .save(&host)?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.size = egui::vec2(1200., 800.);
    let mut offers = mods::fixtures::seed_linked_updates(&host, &w.app.hub.web)?;
    w.app
        .register(Instance::new(Kind::Server, "Linked host", host.path())?)?;
    w.dock("Content");
    let store = Store::new(&host, Kind::Server);
    let job = Job::default();
    let before = store.list(Location::Shared, &job)?;
    w.app
        .fixture_host_releases(offers.iter().map(|(_, r)| r.clone()).collect())?;
    w.settle();
    w.click("Updates");
    for apply in [false, true] {
        w.app
            .fixture_host_releases(offers.iter().map(|(_, r)| r.clone()).collect())?;
        w.settle();
        eprintln!("Starting review from {}", offers[0].0.name);
        w.click("Review");
        w.wait_for_step("Update together")?;
        w.expect("Review linked updates");
        for (from, to) in [
            ("1.10.9", "1.11.3"),
            ("0.2.16", "0.2.18"),
            ("0.8.12", "0.9.1"),
        ] {
            ensure!(
                w.output
                    .iter()
                    .any(|(s, _)| s.contains(from) && s.contains('→') && s.contains(to)),
                "Missing {from} → {to}: {:?}",
                w.output
            );
        }
        ensure!(
            !w.output.iter().any(|(s, _)| s == "Version conflicts"
                || s.contains("1.11.4")
                || s.contains("0.9.2"))
        );
        if apply {
            w.click("Update together");
        } else {
            w.click("Cancel");
            w.app.assert_remaining_server_updates(2);
            let now = store.list(Location::Shared, &job)?;
            ensure!(
                before.len() == now.len()
                    && before
                        .iter()
                        .all(|m| now.iter().any(|v| v.file == m.file && v.sha256 == m.sha256))
            );
            offers.reverse();
        }
    }
    w.wait_for_step("No new updates found")?;
    w.app.assert_remaining_server_updates(0);
    w.app.verify_host_receipt()?;
    let items = store.list(Location::Shared, &job)?;
    ensure!(items.len() == 5 && items.iter().all(|m| m.enabled));
    for id in ["5H9TsVy4", "Zt3LPI0b", "vf7UgZpC"] {
        ensure!(items.iter().any(|m| m.version_id == id));
    }
    ensure!(store.list(Location::Mods, &job)?.is_empty());
    Ok(())
}

#[test]
#[ignore = "Real two-sided catalog upgrades in disposable host folders"]
fn native_two_sided_review_only_offers_missing_copies() -> Result<()> {
    use crate::{
        job::Job,
        mods::{self, Location, Store},
    };
    for disabled in [false, true] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let host = base.dir("host")?;
        Server {
            version: Some("26.1.2".into()),
            loader: Some("fabric".into()),
            loader_version: Some("0.19.3".into()),
            ..Default::default()
        }
        .save(&host)?;
        let mut w = Window::open(&base.dir("profile")?)?;
        w.size = egui::vec2(1200., 800.);
        let offer = mods::fixtures::seed_two_sided_review(&host, &w.app.hub.web, disabled)?;
        w.app
            .register(Instance::new(Kind::Server, "Copy check", host.path())?)?;
        w.dock("Content");
        let store = Store::new(&host, Kind::Server);
        let job = Job::default();
        let before = store.list(Location::Shared, &job)?;
        w.app.fixture_host_releases(vec![offer.clone()])?;
        w.settle();
        w.click("Updates");
        w.click("Review");
        let confirm = if disabled {
            "Enable and update"
        } else {
            "Update files"
        };
        w.wait_for_step(confirm)?;
        ensure!(
            !w.output.iter().any(|(s, _)| s == "Mod Menu"
                || s.contains("Sound Physics")
                || s == "Version conflicts"),
            "Unexpected choices: {:?}",
            w.output
        );
        if disabled {
            w.expect("One more copy needed");
            w.expect("Server only");
            ensure!(
                w.output
                    .iter()
                    .any(|(s, _)| s.contains("Already on the client")),
                "{:?}",
                w.output
            );
        } else {
            w.expect("Client & Server");
            w.expect("Simple Voice Chat");
            w.expect("Optional add-ons (5)");
            ensure!(!w.output.iter().any(|(s, _)| s == "Vanish"));
            w.click("Optional add-ons (5)");
            w.expect("Server only");
            w.expect("Vanish");
            ensure!(
                !w.output
                    .iter()
                    .any(|(s, _)| s == "Mod Menu" || s.contains("Sound Physics"))
            );
            ensure!(
                w.output
                    .iter()
                    .skip_while(|(s, _)| s != "Review update")
                    .filter(|(s, _)| s.contains("2.6.27")
                        && s.contains('→')
                        && s.contains("2.6.28"))
                    .count()
                    == 1,
                "{:?}",
                w.output
            );
            w.click("Vanish");
            w.wait_for_step("Update files")?;
            w.expect("1 selected");
            ensure!(
                !w.output
                    .iter()
                    .any(|(s, _)| s == "Install anyway" || s == "Version conflicts")
            );
        }
        w.click(confirm);
        w.wait_for_step("No new updates found")?;
        w.app.verify_host_receipt()?;
        for side in [Location::Mods, Location::Shared] {
            let files = store.list(side, &job)?;
            ensure!(
                files
                    .iter()
                    .filter(|m| m.version_id == offer.id && m.enabled)
                    .count()
                    == 1
            );
            if side == Location::Shared {
                ensure!(files.len() == before.len());
                ensure!(
                    before
                        .iter()
                        .filter(|m| m.project_id != offer.project)
                        .all(|old| files
                            .iter()
                            .any(|m| m.file == old.file && m.sha256 == old.sha256))
                );
            } else {
                ensure!(files.len() == 3);
                ensure!(disabled || files.iter().any(|m| m.project_id == "UL4bJFDY"));
                ensure!(!disabled || files.iter().any(|m| m.version_id == "FiJU8T5w"));
            }
        }
    }
    Ok(())
}

fn host_library(base: &Root) -> Result<Window> {
    let host = base.dir("server")?;
    let client = host.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.14".into()),
        ..Default::default()
    }
    .save(&host)?;
    seed(&client, "Alpine.jar", "first")?;
    seed(&host, "Ember.jar", "second")?;
    seed(&host, "Zinc.jar", "update")?;
    seed(&client, "Zinc.jar", "update")?;
    seed(&host, "Birch.jar.disabled", "fourth")?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.size = egui::vec2(1250., 1020.);
    w.app
        .register(Instance::new(Kind::Server, "Test", host.path())?)?;
    w.dock("Content");
    w.app
        .fixture_host_releases(vec![cached(&w.app.hub.profile)?])?;
    w.settle();
    Ok(w)
}

fn order(w: &Window, labels: &[&str]) {
    for pair in labels.windows(2) {
        assert!(
            w.locate(pair[0]).center().y < w.locate(pair[1]).center().y,
            "Expected {} before {}",
            pair[0],
            pair[1]
        );
    }
}

fn absent(w: &Window, text: &str) {
    assert!(
        !w.output.iter().any(|(s, _)| s == text),
        "{text} should be hidden"
    );
}

#[test]
fn host_resolves_two_installed_versions_without_downloading_again() -> Result<()> {
    use crate::mods::fixtures::duplicate_fixture;
    for width in [980., 1280.] {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let host = root.dir("host")?;
        Server {
            version: Some("1.21.1".into()),
            loader: Some("fabric".into()),
            loader_version: Some("0.16.14".into()),
            ..Default::default()
        }
        .save(&host)?;
        let shared = host.dir("client")?;
        duplicate_fixture(&shared, "widget-before.jar", "1.0.0")?;
        duplicate_fixture(&shared, "widget-after.jar", "2.0.0")?;
        let before = shared.child("mods/widget-before.jar")?;
        let after = shared.child("mods/widget-after.jar")?;
        let mut w = Window::open(&root.dir("profile")?)?;
        w.size = egui::vec2(width, 780.);
        w.app
            .register(Instance::new(Kind::Server, "Test", host.path())?)?;
        w.dock("Content");
        w.settle();
        w.expect("Duplicate");
        assert_eq!(w.output.iter().filter(|(s, _)| s == "Keep this").count(), 2);
        for accept in [false, true] {
            let center = w.locate("2.0.0").center();
            let button = w
                .output
                .iter()
                .find(|(s, b)| s == "Keep this" && (b.center().y - center.y).abs() < 12.)
                .context("Current copy action")?
                .1;
            w.click_at(button.center());
            w.expect("Keep this copy?");
            assert!(
                w.output
                    .iter()
                    .any(|(s, _)| s.contains("widget-before.jar"))
            );
            assert!(w.output.iter().any(|(s, _)| s.contains("widget-after.jar")));
            assert!(before.is_file() && after.is_file());
            w.click(if accept { "Keep this copy" } else { "Cancel" });
            assert_eq!(before.is_file(), !accept);
            assert!(after.is_file());
        }
        absent(&w, "Keep this");
        absent(&w, "Duplicate");
        w.expect("2.0.0");
        w.app.verify_host_receipt()?;
    }
    Ok(())
}

#[test]
fn host_library_sorts_each_section_without_changing_grouped_update_targets() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = host_library(&root)?;
    order(&w, &["Alpine", "Ember", "Zinc", "Disabled mods (1)"]);
    w.click("Mod Name (4)");
    order(&w, &["Zinc", "Ember", "Alpine", "Disabled mods (1)"]);
    w.click("Mod Name (4)");
    order(&w, &["Alpine", "Ember", "Zinc"]);
    w.click("Location");
    order(&w, &["Ember", "Alpine", "Zinc", "Disabled mods (1)"]);
    w.click("Location");
    order(&w, &["Zinc", "Alpine", "Ember"]);
    w.click("Update");
    order(&w, &["Zinc", "Alpine", "Ember", "Disabled mods (1)"]);
    w.click("Update");
    order(&w, &["Alpine", "Ember", "Zinc", "Disabled mods (1)"]);
    w.click("Update");
    w.app.assert_remaining_server_updates(1);
    let update = w
        .output
        .iter()
        .filter(|(s, _)| s == "Update")
        .nth(1)
        .context("row action")?
        .1;
    w.click_at(update.center());
    w.expect("Review update");
    w.click("Update files");
    w.app.assert_remaining_server_updates(0);
    order(&w, &["Alpine", "Ember", "Example", "Disabled mods (1)"]);
    for prefix in ["server/mods", "server/client/mods"] {
        assert!(root.child(&format!("{prefix}/new.jar"))?.is_file());
        assert!(!root.child(&format!("{prefix}/Zinc.jar"))?.exists());
    }
    Ok(())
}

#[test]
fn bulk_toggle_includes_both_copies_of_each_selected_mod() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = host_library(&root)?;
    w.click("Disabled mods (1)");
    let check = w
        .ctx
        .read_response(egui::Id::new("installed-select-all"))
        .context("select visible")?;
    w.click_at(check.rect.center());
    w.expect("Disable selected (3)");
    w.click("Delete selected (3)");
    w.expect("Delete 4 selected files?");
    w.click("Cancel");
    w.click("Disable selected (3)");
    for path in [
        "server/mods/Zinc.jar",
        "server/client/mods/Zinc.jar",
        "server/client/mods/Alpine.jar",
        "server/mods/Ember.jar",
        "server/mods/Birch.jar",
    ] {
        assert!(root.child(&format!("{path}.disabled"))?.is_file(), "{path}");
        assert!(!root.child(path)?.exists(), "{path}");
    }
    Ok(())
}

#[test]
fn folding_a_section_excludes_hidden_mods_from_bulk_actions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut w = host_library(&root)?;
    w.click("Enabled mods (3)");
    absent(&w, "Zinc");
    w.expect("Birch.jar.disabled");
    let check = w
        .ctx
        .read_response(egui::Id::new("installed-select-all"))
        .context("select visible")?;
    w.click_at(check.rect.center());
    w.expect("Enable selected (1)");
    w.click("Disabled mods (1)");
    absent(&w, "Birch.jar.disabled");
    absent(&w, "Enable selected (1)");
    absent(&w, "Delete selected (1)");
    w.click("Enabled mods (3)");
    order(&w, &["Alpine", "Ember", "Zinc"]);
    absent(&w, "Birch.jar.disabled");
    w.click("Disabled mods (1)");
    w.expect("Birch.jar.disabled");
    assert!(root.child("server/mods/Birch.jar.disabled")?.is_file());
    Ok(())
}
