use anyhow::Result;
use minecraft_core::{job::Job, net::Web, storage::Root, update};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;

/// Contact only public release endpoints. Never run a downloaded asset.
#[cfg(all(windows, feature = "distribution", not(debug_assertions)))]
#[test]
#[ignore = "Queries the public GitHub release feed"]
fn live_update_feed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let latest = update::check(&web, None)?;
    let selected = latest.as_ref().map(|release| release.version());
    println!("Newer native installer: {selected:?}");
    if let Some(ref version) = selected {
        assert_ne!(version, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            update::check(&web, Some(version))?.unwrap().version(),
            *version
        );
    }
    // 26.6.1 only shipped an Electron installer. Removing this tag is also OK.
    assert!(update::check(&web, Some("26.6.1"))?.is_none());
    assert!(!root.child("updates")?.exists());
    Ok(())
}

fn info(version: &str) -> Value {
    let name = format!("Core-Launcher-Setup-{version}.exe");
    json!({"tag_name":format!("v{version}"),"draft":false,"prerelease":false,
        "assets":[{"name":name,"state":"uploaded","size":6,"digest":format!("sha256:{}",hex::encode(Sha256::digest(b"MZtest"))),
            "browser_download_url":format!("https://github.com/zXord/Minecraft-Core/releases/download/v{version}/{name}")}]})
}

#[test]
fn portable_alpha_is_never_an_update_even_if_a_release_is_mislabeled() -> Result<()> {
    for prerelease in [true, false] {
        let mut alpha = info("26.11.1-alpha.1");
        alpha["prerelease"] = json!(prerelease);
        let list = json!([alpha]);
        assert!(update::select(&list, "26.6.1", None)?.is_none());
        assert!(update::select(&list, "26.6.1", Some("26.11.1-alpha.1")).is_err());
    }
    let mut zip = info("26.11.1");
    zip["assets"][0]["name"] = json!("Core-Launcher-26.11.1-alpha.1-Windows-x64.zip");
    assert!(update::select(&json!([zip]), "26.6.1", None)?.is_none());
    Ok(())
}

#[test]
fn only_the_native_windows_installer_for_the_exact_release_can_be_selected() -> Result<()> {
    let mut preview = info("26.12.4");
    preview["prerelease"] = json!(true);
    let mut draft = info("26.12.5");
    draft["draft"] = json!(true);
    let mut electron = info("26.12.6");
    electron["assets"][0]["name"] = json!("Minecraft-Core-Setup-26.12.6.exe");
    let list = json!([
        preview,
        draft,
        electron,
        info("26.12.2"),
        info("26.12.11"),
        info("26.11.1")
    ]);
    let latest = update::select(&list, "26.11.1", None)?.unwrap();
    assert_eq!(latest.version(), "26.12.11");
    assert_eq!(latest.size(), 6);
    assert_eq!(
        update::select(&list, "26.11.1", Some("26.12.2"))?
            .unwrap()
            .version(),
        "26.12.2"
    );
    assert!(update::select(&list, "26.12.11", None)?.is_none());
    assert!(update::select(&list, "26.11.1", Some("26.12.6"))?.is_none());
    assert!(update::select(&list, "26.11.1", Some("path/26.12.11")).is_err());
    let mut wrong = info("26.12.1");
    wrong["assets"][0]["browser_download_url"] =
        json!("https://github.com/fork/other/download/installer.exe");
    assert!(update::select(&json!([wrong]), "26.11.1", None).is_err());
    let mut bad = info("26.12.1");
    bad["assets"][0]["digest"] = json!("sha256:missing");
    assert!(update::select(&json!([bad]), "26.11.1", None).is_err());
    Ok(())
}

#[test]
fn updates_detect_changes_after_download_and_preview_never_runs_an_installer() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let release = update::select(&json!([info("26.12.1")]), "26.11.1", None)?.unwrap();
    let dir = root.dir("updates")?;
    let path = dir.child("Core-Launcher-Setup-26.12.1.exe")?;
    fs::write(&path, b"MZtest")?;
    assert!(release.verified(&root, &Job::default())?);
    fs::write(&path, b"MZedit")?;
    assert!(!release.verified(&root, &Job::default())?);
    if !update::enabled() {
        let web = Web::new(&root)?;
        assert!(update::check(&web, None).is_err());
        assert!(release.download(&root, &web, &Job::default()).is_err());
        assert_eq!(fs::read(&path)?, b"MZedit");
    }
    Ok(())
}

#[test]
fn downgrade_requires_a_positive_check_of_every_registered_directory() -> Result<()> {
    use minecraft_core::profile::{Instance, Kind};
    let tmp = tempfile::tempdir()?;
    let profile = Root::open(tmp.path())?;
    let game = profile.dir("game")?;
    let items = [Instance::new(Kind::Client, "Guest", game.path())?];
    let older = || update::check_target(&profile, &items, "26.11.1", "26.10.1");
    assert!(older()?);
    assert!(!update::check_target(
        &profile, &items, "26.11.1", "26.12.1"
    )?);
    assert!(update::check_target(&profile, &items, "unknown", "26.10.1").is_err());
    let directory = profile.dir("client-packs/transactions")?;
    assert!(older()?);
    fs::write(directory.child("transaction.json")?, b"{}")?;
    assert!(older().is_err());
    fs::remove_file(directory.child("transaction.json")?)?;
    game.dir(".minecraft-core-state/history")?;
    assert!(
        older().is_err(),
        "check both kinds even if registered as a client"
    );
    let absent = profile.child("not-available")?;
    fs::rename(game.path(), absent)?;
    assert!(older().is_err());
    assert!(!update::check_target(
        &profile, &items, "26.11.1", "26.12.1"
    )?);
    Ok(())
}

#[test]
fn installer_refuses_active_jobs_runtime_leases_and_interrupted_changes() -> Result<()> {
    use minecraft_core::profile::{Instance, Kind};
    let tmp = tempfile::tempdir()?;
    let profile = Root::open(tmp.path())?;
    let game = profile.dir("game")?;
    let items = [Instance::new(Kind::Server, "Host", game.path())?];
    let ready = |busy, running| {
        update::install_ready(&profile, &items, "26.11.1", "26.12.1", busy, running)
    };
    ready(false, false)?;
    assert!(ready(true, false).is_err());
    assert!(ready(false, true).is_err());
    assert_eq!(
        fs::read_dir(game.path())?.count(),
        0,
        "inspection is read-only"
    );
    let lock = game.guard(".minecraft-core-runtime.lock")?;
    assert!(ready(false, false).is_err());
    drop(lock);
    ready(false, false)?;
    game.dir(".minecraft-core-transaction")?;
    assert!(ready(false, false).is_err());
    Ok(())
}

#[test]
fn host_comparison_matches_the_previous_client_version_rules() {
    use std::cmp::Ordering::*;
    for (client, host, expected) in [
        ("26.11.1", "26.6.1", Some(Greater)),
        ("26.6.1", "26.11.1", Some(Less)),
        ("26.7.0-beta.1", "26.7.0-beta.1", Some(Equal)),
        ("26.7.0-beta.2", "26.7.0-beta.10", Some(Less)),
        ("26.7.0-beta", "26.7.0", Some(Less)),
        ("26.11.1", "26.06.1", None),
        ("26.11.1", "v26.11.1", None),
        ("26.11.1", "26.11.1+build.7", None),
        ("26.11.1", "", None),
        ("9007199254740992.0.0", "1.0.0", None),
    ] {
        assert_eq!(update::compare_versions(client, host), expected);
    }
    assert!(update::compare_versions("1.0.0", &format!("1.0.0-{}", "a".repeat(2500))).is_none());
}
