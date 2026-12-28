//! Measure three independent paths with real metadata and payloads. Wall-clock
//! figures are diagnostics, never pass/fail thresholds for slow CI machines.
use super::*;
use crate::{
    job::Job,
    management::{Management, Session, changes, offered_mods},
    mods::{Location, Store},
    profile::{Instance, Server},
};
use std::{
    fs,
    io::{Cursor, Write},
    time::Instant,
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

pub(super) fn jar(id: usize) -> Result<Vec<u8>> {
    let mut file = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    file.start_file("fabric.mod.json", options)?;
    serde_json::to_writer(
        &mut file,
        &serde_json::json!({
            "schemaVersion":1,"id":format!("sample_{id:04}"),"version":"1.0.0",
            "name":format!("Alpine Test {id:04}"),"environment":"*",
        }),
    )?;
    file.start_file("assets/fixture.bin", options)?;
    file.write_all(&vec![id as u8; 512 << 10])?;
    Ok(file.finish()?.into_inner())
}

fn search_last(window: &mut Window, count: usize) {
    window.press(egui::Key::Slash);
    let query = format!("alPINE-{:04}", count - 1);
    let start = Instant::now();
    window.tick(vec![Event::Text(query)]);
    window.tick(vec![]);
    let filtered = start.elapsed();
    window.expect("Mod Name (1)");
    window.expect(&format!("Alpine Test {:04}", count - 1));
    eprintln!(
        "SEARCH count={count} two_frames_us={}",
        filtered.as_micros()
    );
}

#[test]
fn filtered_result_uses_its_own_actions_after_scrolling_and_expanding() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let host = base.dir("host")?;
    let mods = host.dir("mods")?;
    Server::default().save(&host)?;
    for i in 0..32 {
        fs::write(mods.child(&format!("Alpine-{i:04}.jar"))?, jar(i)?)?;
    }
    let mut window = Window::open(&base.dir("profile")?)?;
    window
        .app
        .register(Instance::new(Kind::Server, "Search test", host.path())?)?;
    window.settle();
    window.dock("Content");
    window.click("Mods");
    window.expect("Mod Name (32)");
    window.click("Alpine Test 0000");
    window.expect("Alpine-0000.jar");
    window.scroll(-100_000.);
    window.expect("Alpine Test 0031");
    search_last(&mut window, 32);
    window.tick(vec![Event::Text("x".repeat(96))]);
    window.settle();
    window.expect("No matching files");
    window.click("Clear search");
    window.expect("Mod Name (32)");
    window.tick(vec![Event::Text("alpine-0031".into())]);
    window.settle();
    window.expect("Mod Name (1)");
    window.click("Disable");
    window.expect("Enable");
    assert!(mods.child("Alpine-0031.jar.disabled")?.is_file());
    assert!(mods.child("Alpine-0000.jar")?.is_file());
    assert_eq!(fs::read_dir(mods.path())?.count(), 32);
    Ok(())
}

#[test]
fn large_download_list_scrolls_to_the_last_item_and_marks_local_copies() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let host = base.dir("host")?;
    Server::default().save(&host)?;
    let mut w = Window::open(&base.dir("profile")?)?;
    w.app
        .register(Instance::new(Kind::Server, "Transfer test", host.path())?)?;
    w.settle();
    w.dock("Content");
    w.app.fixture_bulk_downloads(1000, 0);
    w.settle();
    let first = w.locate("File-0000.jar");
    w.expect("50%");
    w.scroll_at(first.center(), -200_000.);
    w.expect("File-0999.jar");
    w.expect("Queued · #999");
    assert!(!w.output.iter().any(|(s, _)| s == "File-0000.jar"));
    let mut durations = Vec::new();
    for _ in 0..90 {
        let start = Instant::now();
        w.tick(vec![]);
        durations.push(start.elapsed().as_micros());
    }
    durations.sort_unstable();
    println!(
        "QUEUE items=1000 median_us={} p95_us={}",
        durations[44], durations[85]
    );
    w.scroll_at(first.center(), 200_000.);
    w.expect("File-0000.jar");
    w.expect("This PC");
    w.expect("Checking local copy");

    // Reopening a long queue near the end of a job shows live progress
    // without scrolling past all the files that are already on disk.
    let tracker = w.app.fixture_bulk_downloads(1000, 997);
    w.settle();
    w.expect("File-0997.jar");
    assert!(w.locate("File-0998.jar").top() < w.locate("File-0999.jar").top());
    tracker.prioritize(999);
    w.settle();
    assert!(w.locate("File-0999.jar").top() < w.locate("File-0998.jar").top());
    w.expect("3 left");
    w.click_at(
        w.ctx
            .read_response(egui::Id::new("downloads-toggle"))
            .unwrap()
            .rect
            .center(),
    );
    w.expect("3 left");
    w.app.downloads.finish(None, false);
    w.settle();
    w.expect("1,000 files ready");
    Ok(())
}

#[test]
#[ignore = "Release-mode load test. Uses up to 1.6 GiB of temporary data and a loopback server"]
fn large_mod_library_workload() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let profile = base.dir("profile")?;
    let host = base.dir("host")?;
    let local = base.dir("player")?;
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        ..Default::default()
    }
    .save(&host)?;
    let folders = [
        host.dir("mods")?,
        host.dir("client/mods")?,
        local.dir("mods")?,
    ];
    let mut window = Window::open(&profile)?;
    window
        .app
        .register(Instance::new(Kind::Server, "Load test", host.path())?)?;
    window.settle();
    let service = Management::start(&profile, &host, "load", "127.0.0.1:0".parse()?)?;
    let guest = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
    let mut names = vec![];
    for count in [400, 1000] {
        for i in names.len()..count {
            let name = format!("Alpine-{i:04}+mc1.21.1.jar");
            let bytes = jar(i)?;
            for folder in &folders {
                fs::write(folder.child(&name)?, &bytes)?;
            }
            names.push(name);
        }
        for pass in 0..3 {
            let start = Instant::now();
            let info = guest.info()?;
            let endpoint = start.elapsed();
            let files = offered_mods(&info)?;
            ensure!(files.len() == count);
            let check = Instant::now();
            ensure!(changes(&local, "mods", files, &names, &Job::default())?.ready());
            let comparison = check.elapsed();
            let scan = Instant::now();
            let listed = Store::new(&local, Kind::Client).list(Location::Mods, &Job::default())?;
            let listing = scan.elapsed();
            ensure!(
                listed.len() == count
                    && listed
                        .iter()
                        .all(|item| item.name.starts_with("Alpine Test "))
            );
            eprintln!(
                "DENSITY count={count} pass={pass} https_ms={} diff_ms={} list_ms={}",
                endpoint.as_millis(),
                comparison.as_millis(),
                listing.as_millis()
            );
        }
        window.dock("Content");
        let start = Instant::now();
        window.click("Mods");
        let loaded = start.elapsed();
        window.expect(&format!("Mod Name ({count})"));
        let mut durations = Vec::with_capacity(120);
        for _ in 0..120 {
            let now = Instant::now();
            window.tick(vec![]);
            durations.push(now.elapsed().as_micros());
        }
        durations.sort_unstable();
        eprintln!(
            "LIBRARY count={count} open_ms={} ui_frame_p50_us={} ui_frame_p95_us={}",
            loaded.as_millis(),
            durations[59],
            durations[113]
        );
        for select in [true, false] {
            let check = window
                .ctx
                .read_response(egui::Id::new("installed-select-all"))
                .context("select visible rows")?;
            window.click_at(check.rect.center());
            if select {
                window.expect(&format!("Disable selected ({count})"));
                durations.clear();
                for _ in 0..120 {
                    let now = Instant::now();
                    window.tick(vec![]);
                    durations.push(now.elapsed().as_micros());
                }
                durations.sort_unstable();
                eprintln!(
                    "SELECTED count={count} ui_frame_p50_us={} ui_frame_p95_us={}",
                    durations[59], durations[113]
                );
            }
        }
        let header = format!("Mod Name ({count})");
        let enabled = format!("Enabled mods ({count})");
        window.click(&header);
        window.expect(&format!("Alpine Test {:04}", count - 1));
        window.click(&enabled);
        assert!(
            !window
                .output
                .iter()
                .any(|(s, _)| s.starts_with("Alpine Test "))
        );
        window.click(&enabled);
        window.click("Location");
        window.expect("Alpine Test 0000");
        window.app.content.fixture_alternating_updates();
        window.settle();
        window.click("Update");
        window.expect("Alpine Test 0001");
        assert!(!window.output.iter().any(|(s, _)| s == "Alpine Test 0000"));
        let mut sorted = Vec::with_capacity(120);
        for _ in 0..120 {
            let now = Instant::now();
            window.tick(vec![]);
            sorted.push(now.elapsed().as_micros());
        }
        sorted.sort_unstable();
        eprintln!(
            "SORTED count={count} offers={} ui_frame_p50_us={} ui_frame_p95_us={}",
            count / 2,
            sorted[59],
            sorted[113]
        );
        window.click("Update");
        window.expect("Alpine Test 0000");
        window.click(&header);
        window.scroll(-100_000.);
        window.expect(&format!("Alpine Test {:04}", count - 1));
        let mut scrolling = Vec::with_capacity(120);
        for i in 0..120 {
            let now = Instant::now();
            window.tick(vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., if i < 60 { 320. } else { -320. }),
                modifiers: Modifiers::NONE,
            }]);
            scrolling.push(now.elapsed().as_micros());
        }
        scrolling.sort_unstable();
        eprintln!(
            "SCROLL count={count} ui_frame_p50_us={} ui_frame_p95_us={}",
            scrolling[59], scrolling[113]
        );
        search_last(&mut window, count);
        window.click("Clear search");
        window.expect(&format!("Mod Name ({count})"));
        window.dock("Server");
    }
    service.stop();
    Ok(())
}
