use anyhow::Result;
use minecraft_core::{
    diagnostics::{Filter, Format, Level, Log, Settings},
    profile::Profile,
    storage::Root,
};
use serde_json::{Value, json};
use std::{
    fs,
    time::{Duration, SystemTime},
};

#[test]
fn settings_survive_a_restart_limit_memory_and_preserve_unknown_fields() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut profile = Profile::open(tmp.path())?;
    profile.edit(|d| {
        d.extra.insert(
            "loggerSettings".into(),
            json!({"maxLogs":100,"logLevel":"warn","exportFormat":"csv","other":42}),
        );
        Ok(())
    })?;
    let mut cfg = Settings::read(&profile.data)?;
    assert_eq!(cfg.max_logs, 100);
    assert_eq!(cfg.log_level, Level::Warn);
    assert_eq!(cfg.export_format, Format::Csv);
    cfg.max_files = 3;
    profile.edit(|d| cfg.write(d))?;
    let mut log = Log::configured(&profile.root, cfg.clone())?;
    for i in 0..250 {
        log.record(&format!("Event {i}"), Level::Info, "Dashboard", "Example")?;
    }
    assert_eq!(log.entries().len(), 100);
    drop(profile);
    let profile = Profile::open(tmp.path())?;
    assert_eq!(profile.data.extra["loggerSettings"]["other"], 42);
    assert_eq!(profile.data.extra["loggerSettings"]["maxFiles"], 3);
    let log = Log::configured(&profile.root, Settings::read(&profile.data)?)?;
    assert_eq!(log.entries().front().unwrap().text, "Event 150");
    assert_eq!(log.entries().back().unwrap().text, "Event 249");
    cfg.max_logs = 0;
    assert!(cfg.validate().is_err());
    Ok(())
}

#[test]
fn clear_view_can_be_undone_and_export_follows_the_visible_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut log = Log::open(&root)?;
    log.record("Previous entry", Level::Info, "Setup", "Lobby")?;
    let mut filter = Filter {
        after: Some(log.latest_id()),
        ..Default::default()
    };
    log.record_details("A download stopped", Level::Error, "Play", "Lobby", serde_json::from_value(json!({
        "source":"Pack installer", "stackTrace":"loader.rs line 19", "data":{"attempt":3, "cause":"A closed connection"}
    }))?)?;
    for query in ["installer", "LOADER.rs", "closed connection"] {
        filter.query = query.into();
        assert_eq!(
            log.entries().iter().filter(|e| filter.matches(e)).count(),
            1
        );
    }
    filter.query.clear();
    assert!(!log.unsaved());
    assert_eq!(
        log.export_filtered(&root.child("visible.json")?, &filter)?,
        1
    );
    filter.after = None;
    assert_eq!(
        log.export_filtered(&root.child("restored.json")?, &filter)?,
        2
    );
    assert_eq!(Log::open(&root)?.entries().len(), 2);
    Ok(())
}

#[test]
fn failed_file_writes_keep_a_readable_session_and_private_headers_never_reach_disk() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut log = Log::open(&root)?;
    for sensitive in [
        "Password : HIDDEN",
        "api-key = HIDDEN",
        "Authorization: HIDDEN",
        "Cookie: HIDDEN",
        "https://user:HIDDEN@localhost/",
        "token%3DHIDDEN",
    ] {
        log.push(sensitive, true)?;
    }
    let path = root.child("logs/application.jsonl")?;
    assert!(!fs::read_to_string(&path)?.contains("HIDDEN"));
    assert!(!log.unsaved());
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    assert!(log.push("Local diagnostic", true).is_err());
    assert!(log.unsaved());
    assert_eq!(log.entries().back().unwrap().text, "Local diagnostic");
    let id = log.latest_id();
    log.push("While saving was paused", false)?;
    assert!(log.retry_saving(&root, Settings::default()).is_err());
    assert!(path.is_dir());
    fs::remove_dir(&path)?;
    fs::write(&path, b"{incomplete")?;
    log.retry_saving(&root, Settings::default())?;
    assert!(!log.unsaved());
    log.retry_saving(&root, Settings::default())?;
    log.push("After resuming", false)?;
    let disk = Log::open(&root)?;
    assert_eq!(disk.entries().len(), 3);
    assert_eq!(disk.entries()[0].details.id, Some(id));
    assert_eq!(disk.entries()[0].text, "Local diagnostic");
    assert_eq!(disk.entries()[1].text, "While saving was paused");
    assert_eq!(disk.entries()[2].text, "After resuming");
    Ok(())
}

#[test]
fn paused_saving_keeps_the_latest_records_and_never_merges_an_unrelated_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = Root::open(tmp.path())?;
    let dir = profile.dir("logs")?;
    let current = dir.child("application.jsonl")?;
    let mut log = Log::open(&profile)?;
    fs::create_dir(&current)?;
    assert!(log.push("Failed write", true).is_err());
    for n in 0..1050 {
        log.push(&format!("event {n}"), false)?;
    }
    let settings = Settings {
        max_logs: 100,
        ..Default::default()
    };
    log.apply_settings(settings.clone())?;
    let other = profile.dir("other")?;
    assert!(log.retry_saving(&other, settings.clone()).is_err());
    assert!(!other.child("logs")?.exists());
    fs::remove_dir(&current)?;
    let different = r#"{"at":"2026-12-18 10:00:00", "id":1002, "text":"Unrelated"}"#;
    fs::write(&current, different)?;
    assert!(log.retry_saving(&profile, settings.clone()).is_err());
    assert_eq!(fs::read_to_string(&current)?, different);
    assert!(log.unsaved());
    fs::rename(&current, dir.child("other.jsonl")?)?;
    log.retry_saving(&profile, settings.clone())?;
    assert!(!log.unsaved());
    let reopened = Log::configured(&profile, settings)?;
    assert_eq!(reopened.entries().len(), 100);
    assert_eq!(reopened.entries()[0].text, "event 950");
    assert_eq!(reopened.entries()[99].text, "event 1049");
    Ok(())
}

#[test]
fn exports_honor_filters_escape_csv_and_never_copy_credentials() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut log = Log::open(&root)?;
    log.record("Unrelated", Level::Info, "Play", "Personal")?;
    log.record(
        "=formula, \"text\"\nline",
        Level::Warn,
        "Network",
        "Example",
    )?;
    log.record("secret=DO_NOT_WRITE", Level::Error, "Network", "Example")?;
    let mut filter = Filter::default();
    filter.instances.insert("Example".into());
    filter.categories.insert("Network".into());
    filter.levels.extend([Level::Warn, Level::Error]);
    let current = chrono::Local::now().format("%Y-%m-%d").to_string();
    filter.start = current.clone();
    filter.end = current;
    filter.validate()?;
    for ext in ["json", "csv", "txt"] {
        let path = root.child(&format!("report.{ext}"))?;
        assert_eq!(log.export_filtered(&path, &filter)?, 2);
        assert!(log.export_filtered(&path, &Filter::default()).is_err());
        let text = fs::read_to_string(path)?;
        assert!(!text.contains("DO_NOT_WRITE") && !text.contains("Unrelated"));
        assert!(text.contains("formula"));
        if ext == "csv" {
            assert!(text.contains("\"'=formula, \"\"text\"\""));
        }
        if ext == "json" {
            let data: Value = serde_json::from_str(&text)?;
            assert_eq!(data.as_array().unwrap().len(), 2);
            assert_eq!(data[0]["level"], "warn");
            assert_eq!(data[1]["instance"], "Example");
        }
    }
    filter.query = "fOrMuLa".into();
    assert_eq!(
        log.entries().iter().filter(|r| filter.matches(r)).count(),
        1
    );
    filter.end = "2020-02-30".into();
    assert!(filter.validate().is_err());
    Ok(())
}

#[test]
fn rotation_and_expiration_are_limited_to_our_log_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let logs = root.dir("logs")?;
    fs::write(logs.child("application-keep.jsonl")?, b"unrelated")?;
    let cfg = Settings {
        max_file_size: 1,
        max_files: 2,
        retention_days: 3,
        ..Default::default()
    };
    let mut log = Log::configured(&root, cfg.clone())?;
    let line = "a".repeat(3800);
    for i in 0..625 {
        log.push(&format!("{i} {line}"), false)?;
    }
    let files = fs::read_dir(logs.path())?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), 3);
    let mut active = false;
    for file in files {
        if file.file_name() == "application-keep.jsonl" {
            continue;
        }
        if file.file_name() == "application.jsonl" {
            active = true;
            continue;
        }
        assert!(file.metadata()?.len() <= 1 << 20);
        fs::File::options()
            .write(true)
            .open(file.path())?
            .set_modified(SystemTime::now() - Duration::from_secs(5 * 86400))?;
    }
    assert!(active);
    let mut log = Log::configured(&root, cfg)?;
    assert!(log.entries().back().unwrap().text.starts_with("624 "));
    assert_eq!(fs::read_dir(logs.path())?.count(), 2);
    log.clear()?;
    assert!(Log::open(&root)?.entries().is_empty());
    assert_eq!(
        fs::read(logs.child("application-keep.jsonl")?)?,
        b"unrelated"
    );
    Ok(())
}

#[test]
fn logger_searches_source_fields_and_limits_the_range_to_the_selected_time() -> Result<()> {
    use minecraft_core::diagnostics::{Entry, Filter, Level};
    let row = Entry {
        at: "2026-12-19 19:09:35".into(),
        details: Default::default(),
        error: false,
        text: "Current line".into(),
        level: Level::Info,
        instance: "Lobby".into(),
        category: "Server".into(),
    };
    let mut filter = Filter {
        start: "2026-12-19 19:09".into(),
        end: "2026-12-19 19:09".into(),
        ..Default::default()
    };
    filter.validate()?;
    for query in ["lobby", "Server", "INFO", "LINE"] {
        filter.query = query.into();
        assert!(filter.matches(&row));
    }
    filter.end = "2026-12-19 19:09:34".into();
    assert!(!filter.matches(&row));
    filter.end = "2026-12-19 25:09".into();
    assert!(filter.validate().is_err());
    Ok(())
}

#[test]
fn clearing_the_viewer_and_changing_its_limits_preserves_persisted_history() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let mut logs = Log::open(&root)?;
    logs.record("A", Level::Info, "notice", "Lobby")?;
    logs.clear_memory();
    logs.apply_settings(Settings {
        max_logs: 100,
        ..Default::default()
    })?;
    assert!(logs.entries().is_empty());
    logs.record("B", Level::Info, "notice", "Lobby")?;
    logs.record("C", Level::Info, "notice", "Other")?;
    let when = &logs.entries().front().unwrap().at[..16];
    let filter = Filter {
        start: when.to_string(),
        end: when.to_string(),
        query: "lobby".into(),
        ..Default::default()
    };
    let path = root.child("filtered.json")?;
    assert_eq!(logs.export_filtered(&path, &filter)?, 1);
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(path)?)?;
    assert_eq!(rows[0]["text"], "B");
    assert_eq!(Log::open(&root)?.entries().len(), 3);
    Ok(())
}

#[test]
fn older_log_context_and_new_structured_entries_stay_sanitized_across_reopen_and_export()
-> Result<()> {
    use minecraft_core::diagnostics::{Details, Level, Log};
    use serde_json::{Value, json};
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let old = json!({"timestamp":"2026-01-01T03:04:05.000Z","level":"warn","id":101,
       "instanceId":"Local","category":"host","message":"Retrying",
       "rawData":json!({"task":"download","user_code":"never-expose","nested":[{"password":"never-expose","port":443}]}).to_string(),
       "stackTrace":"authorization: never-expose"});
    let path = root.dir("logs")?.child("application.jsonl")?;
    std::fs::write(&path, format!("{old}\n"))?;
    let mut log = Log::open(&root)?;
    let mut details = Details::default();
    details.data = Some(json!({"first":"retained","access_token":"never-expose"}));
    details.stack_trace = Some("https://example.com/#secret=never-expose".into());
    log.record_details("Stopped", Level::Error, "server", "Local", details)?;
    let reopened = Log::open(&root)?;
    let export = root.child("filtered.json")?;
    reopened.export(&export)?;
    let bytes = std::fs::read_to_string(export)?;
    assert!(!bytes.contains("never-expose"));
    let entries: Value = serde_json::from_str(&bytes)?;
    assert_eq!(entries.as_array().unwrap().len(), 2);
    assert_eq!(entries[0]["id"], 101);
    assert_eq!(entries[0]["data"]["nested"][0]["port"], 443);
    assert_eq!(entries[1]["id"], 102);
    assert_eq!(entries[1]["data"]["first"], "retained");
    assert!(
        !std::fs::read_to_string(path)?
            .lines()
            .last()
            .unwrap()
            .contains("never-expose")
    );
    Ok(())
}

#[test]
fn logger_reopens_unscoped_and_long_multibyte_entries() -> Result<()> {
    use minecraft_core::diagnostics::{Details, Level, Log};
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let path = root.dir("logs")?.child("application.jsonl")?;
    let old = serde_json::json!({"timestamp":"2026-01-01T03:04:05.000Z","level":"info","id":31,"instanceId":null,"message":"Application started"});
    std::fs::write(&path, format!("{old}\n"))?;
    let text = "🟩".repeat(4096);
    let mut log = Log::open(&root)?;
    let mut details = Details::default();
    details.stack_trace = Some(text.clone());
    details.source = Some(text.clone());
    log.record_details(&text, Level::Warn, &text, &text, details)?;
    let reopened = Log::open(&root)?;
    assert_eq!(reopened.entries().len(), 2);
    assert_eq!(reopened.entries()[0].text, "Application started");
    assert!(reopened.entries()[0].instance.is_empty());
    assert_eq!(reopened.entries()[1].details.id, Some(32));
    assert_eq!(reopened.entries()[1].text, text);
    Ok(())
}
#[test]
fn callback_links_and_login_fields_stay_private_in_logs_and_exports() -> anyhow::Result<()> {
    use minecraft_core::diagnostics::{Details, Log};
    let dir = tempfile::tempdir()?;
    let root = minecraft_core::storage::Root::open(dir.path())?;
    let mut log = Log::open(&root)?;
    for text in [
        "GET /?code=qa-private&state=random HTTP/1.1",
        "http://localhost:12341/?state=random&code=qa-private",
        "code_verifier=qa-private",
        "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize?state=qa-private",
        "Cookie: session=qa-private",
        "inviteKey=qa-private",
        "X-Invite-Key: qa-private",
    ] {
        log.push(text, true)?;
    }
    let mut details = Details::default();
    details.data = Some(serde_json::json!({
        "projectId":"safe1234","httpStatus":429,
        "credentials":{"codeVerifier":"qa-private"},
        "authorizationCode":"qa-private","inviteKey":"qa-private",
        "redirectUri":"http://localhost/?code=qa-private",
        "rpsTicket":"qa-private","code_verifier":"qa-private",
        "oauthState":"qa-private","Cookie":"qa-private"
    }));
    log.record_details("Loading versions", Level::Info, "Mods", "Test", details)?;
    let bytes = std::fs::read_to_string(root.child("logs/application.jsonl")?)?;
    assert!(!bytes.contains("qa-private"));
    let restored = Log::open(&root)?;
    for ext in ["json", "csv", "txt"] {
        let out = root.child(&format!("test.{ext}"))?;
        restored.export(&out)?;
        let text = std::fs::read_to_string(out)?;
        assert!(!text.contains("qa-private"));
        assert!(text.contains("safe1234") && text.contains("429"));
    }
    Ok(())
}
