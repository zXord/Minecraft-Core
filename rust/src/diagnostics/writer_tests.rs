use super::*;

/// The desktop event handler must never have to open the JSONL file itself.
#[test]
fn desktop_accepts_records_when_the_log_file_is_blocked_then_retries_in_order() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let path = root.dir("logs")?.child(FILE)?;
    let mut log = Log::open(&root)?;
    log.push("before", false)?;
    log.write_in_background();
    let moved = tmp.path().join("moved");
    fs::rename(&path, &moved)?;
    fs::create_dir(&path)?;
    log.push("during", false)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while !log.unsaved() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    log.push("after", true)?;
    assert_eq!(log.latest_id(), 3);
    fs::remove_dir(&path)?;
    fs::rename(&moved, &path)?;
    log.retry_saving(&root, Settings::default())?;
    assert!(!log.unsaved());
    log.push("resumed", false)?;
    drop(log);
    let disk = Log::open(&root)?;
    assert_eq!(disk.latest_id(), 4);
    let rows: Vec<_> = disk.entries().iter().map(|r| r.text.as_str()).collect();
    assert_eq!(rows, ["before", "during", "after", "resumed"]);
    Ok(())
}

#[test]
fn background_writes_rotate_in_order_and_only_save_scrubbed_text() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let settings = Settings {
        max_file_size: 1,
        max_files: 2,
        ..Settings::default()
    };
    let mut log = Log::configured(&root, settings.clone())?;
    log.write_in_background();
    let message = "disk test ".repeat(380);
    for _ in 0..10 {
        for _ in 0..30 {
            log.push(&message, false)?;
        }
        log.push("Authorization: HIDDEN", true)?;
        log.drain_writer();
        assert!(!log.unsaved());
    }
    let dir = root.dir("logs")?;
    let files = archives(&dir)?;
    assert_eq!(files.len(), 1);
    for path in [&files[0].1, &dir.child(FILE)?] {
        assert!(!fs::read_to_string(path)?.contains("HIDDEN"));
    }
    let reopened = Log::configured(&root, settings)?;
    assert_eq!(reopened.latest_id(), 310);
    assert!(reopened.entries() == log.entries());
    Ok(())
}

#[test]
fn clear_and_shutdown_drain_queued_writes_without_resurrecting_old_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut log = Log::open(&root)?;
    log.write_in_background();
    for _ in 0..30 {
        log.push("old", false)?;
    }
    log.clear()?;
    for _ in 0..30 {
        log.push("new", false)?;
    }
    drop(log);
    let disk = Log::open(&root)?;
    assert_eq!(disk.entries().len(), 30);
    assert!(disk.entries().iter().all(|row| row.text == "new"));
    assert_eq!(disk.latest_id(), 60);
    Ok(())
}
