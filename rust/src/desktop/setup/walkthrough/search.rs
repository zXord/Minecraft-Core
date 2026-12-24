use super::*;
use crate::{
    catalog,
    profile::{Instance, Server},
    runtime::Runtime,
};
use std::time::{Duration, Instant};

fn catalog_window(root: &Root, name: &str) -> Result<Window> {
    let game = root.dir("game")?;
    let mut server = Server::default();
    Runtime::new("1.21.1", "fabric", "0.16.12")?.server_config(&mut server);
    server.save(&game)?;
    let mut w = Window::open(&root.dir("profile")?)?;
    w.app
        .register(Instance::new(Kind::Server, "Game", game.path())?)?;
    w.app.fixture_mods(name)?;
    w.settle();
    Ok(w)
}

#[test]
fn selecting_all_versions_immediately_reloads_page_one_using_the_same_loader() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = catalog_window(&Root::open(tmp.path())?, "mods-results")?;
    let picker = &mut w.app.content.picker;
    picker.filter.page = 2;
    let mut key = picker.filter.clone();
    key.mc.clear();
    key.page = 1;
    let mut page = picker.result.clone().unwrap();
    page.total_hits = 34;
    w.app.searches.save(key.clone(), Instant::now(), &page);
    w.settle();
    w.expect("Modrinth  ·  Minecraft 1.21.1  ·  Fabric");
    w.click("Filters");
    w.click("1.21.1 (Current)");
    w.click("All Versions");
    ensure!(w.app.content.picker.filter == key);
    ensure!(
        w.app
            .content
            .picker
            .result
            .as_ref()
            .is_some_and(|p| p.total_hits == 34)
    );
    ensure!(!w.app.busy());
    Ok(())
}

#[test]
fn excessive_retry_after_cannot_hold_the_worker_or_restart_search_early() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut w = catalog_window(&Root::open(tmp.path())?, "mods-rate-limit")?;
    let p = &mut w.app.content.picker;
    p.rate_limit = Some((Instant::now(), Duration::from_secs(u64::MAX)));
    let mut key = p.filter.clone();
    key.page = 1;
    w.app
        .searches
        .save(key, Instant::now(), &catalog::Page::default());
    w.settle();
    let retry = w
        .output
        .iter()
        .find(|(s, _)| s.starts_with("Retry in "))
        .unwrap()
        .0
        .clone();
    w.click(&retry);
    ensure!(!w.app.busy() && w.app.content.picker.rate_limit.is_some());
    w.click("Search");
    ensure!(!w.app.busy() && w.app.content.picker.rate_limit.is_some());
    w.app.content.picker.rate_limit = Some((
        Instant::now() - Duration::from_secs(60),
        Duration::from_secs(31),
    ));
    w.settle();
    w.click("Search");
    ensure!(
        !w.app.busy()
            && w.app.content.picker.result.is_some()
            && w.app.content.picker.rate_limit.is_none()
    );
    Ok(())
}
