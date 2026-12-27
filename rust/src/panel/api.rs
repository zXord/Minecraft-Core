use super::*;
use crate::{
    backup::{self, Retention, Scope},
    catalog, control, install,
    mods::{self, Location, Store},
    players::List,
    profile::Server,
    properties::Properties,
    schedule::Schedule,
    storage::{Root, fingerprint},
};
use anyhow::bail;
use std::str::FromStr;
mod provider;
mod readers;

pub(super) fn events(service: Shared) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    let stream = futures_util::stream::unfold((service, false), |(service, wait)| async move {
        if wait {
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        if service.job.check().is_err() {
            return None;
        }
        let live = service
            .visible()
            .iter()
            .map(|item| status(&service, &item.id))
            .collect::<Vec<_>>();
        let event = Event::default()
            .event("status")
            .data(json!({"instances":live}).to_string());
        Some((Ok::<_, std::convert::Infallible>(event), (service, true)))
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}
pub(super) fn status(service: &Service, id: &str) -> Value {
    let snap = service
        .hub
        .process(id)
        .map(|process| process.snapshot())
        .unwrap_or_default();
    json!({"success":true,"id":id,"instanceId":id,"isRunning":snap.state.active(),"status":snap.state.label(),"players":snap.players,
        "uptimeMs":snap.uptime().as_millis(),"uptime":snap.elapsed_label(),"cpuPct":snap.cpu,"memUsedMB":snap.memory/(1<<20),"playerCount":snap.players.len(),"pid":snap.pid,
        "shutdownFailed": snap.shutdown_failed,
        "serverFailure": snap.server_failure.as_ref().map(|f| f.summary()),
        "managementRunning":service.hub.hosting(id),"connectedClients":service.hub.peers(id)})
}
pub(super) fn text<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("Missing {key}"))
}
fn number<T: FromStr + Copy>(data: &Value, key: &str, default: T) -> Result<T> {
    if data[key].is_null() {
        return Ok(default);
    }
    let raw = data[key]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| data[key].to_string());
    raw.parse().ok().with_context(|| format!("Invalid {key}"))
}
fn yes(data: &Value, key: &str, default: bool) -> Result<bool> {
    if data[key].is_null() {
        return Ok(default);
    }
    if let Some(value) = data[key].as_bool() {
        return Ok(value);
    }
    match data[key].as_str() {
        Some("true" | "on" | "1") => Ok(true),
        Some("false" | "off" | "0") => Ok(false),
        _ => bail!("Invalid {key}"),
    }
}
fn scope(data: &Value, default: Scope) -> Result<Scope> {
    match data["type"].as_str() {
        Some("world") => Ok(Scope::World),
        Some("full") => Ok(Scope::Full),
        None => Ok(default),
        _ => bail!("Invalid backup scope"),
    }
}
pub(super) fn list(data: &Value) -> Result<List> {
    Ok(match text(data, "listName")?.trim_end_matches(".json") {
        "ops" | "operators" => List::Operators,
        "whitelist" => List::Whitelist,
        "banned-players" | "banned" => List::Banned,
        "banned-ips" | "ips" => List::Addresses,
        _ => bail!("Invalid player list"),
    })
}
pub(super) use crate::properties::public;
fn safe_properties(root: &Root) -> Result<Value> {
    let data = Properties::load(root)?;
    Ok(serde_json::to_value(
        data.entries()
            .iter()
            .filter(|(k, _)| public(k))
            .collect::<BTreeMap<_, _>>(),
    )?)
}
pub(super) fn panel_settings(service: &Service, post: bool, data: &Value) -> Result<Value> {
    let mut next = service
        .pending_settings
        .lock()
        .unwrap()
        .clone()
        .unwrap_or(service.settings()?);
    if post {
        ensure!(
            data["browserPanel"].is_null(),
            "Change panel credentials and shared servers from the desktop"
        );
        next.minimize_to_tray = yes(data, "minimizeToTray", next.minimize_to_tray)?;
        next.start_minimized = yes(data, "startMinimized", next.start_minimized)?;
        if let Some(size) = data["windowSize"].as_str() {
            ensure!(
                matches!(size, "small" | "medium" | "large" | "custom"),
                "Unknown window size"
            );
            next.window_size = size.into();
        }
        next.custom_width = number(data, "customWidth", next.custom_width)?.clamp(800, 2560);
        next.custom_height = number(data, "customHeight", next.custom_height)?.clamp(600, 1440);
        *service.pending_settings.lock().unwrap() = Some(next.clone());
    }
    next.extra.clear();
    next.extra.insert(
        "browserPanel".into(),
        json!({"enabled":true,"hasPassword":true,"password":"","port":service.cfg.port,
        "username":service.cfg.username,"autoStart":service.cfg.auto_start}),
    );
    Ok(json!({"success":true,"settings":next,"pending":post}))
}
pub(super) fn serve(service: &Service, path: &str, data: &Value, post: bool) -> Result<Response> {
    if path == "/api/app-settings" {
        return Ok(Json(panel_settings(service, post, data)?).into_response());
    }
    if !post {
        match path{
            "/health"|"/api/panel/status"=>return Ok(Json(json!({"success":true,"isRunning":true,"port":service.cfg.port,"protocol":"https","status":"ok"})).into_response()),
            "/api/instances"=>{
                let items=service.visible().into_iter().map(|i|json!({"id":i.id,"name":i.name,"path":i.path,"type":"server"})).collect::<Vec<_>>();
                return Ok(Json(items).into_response());
            }
            "/favicon.ico"=>return Ok(([(header::CONTENT_TYPE,"image/x-icon")],include_bytes!("../../../build-resources/icon.ico").as_slice()).into_response()),
            _=>{}
        }
    }
    let Some(target) = service.target(path, data) else {
        return Ok(error(StatusCode::NOT_FOUND, "Server not found"));
    };
    let action = path
        .strip_prefix("/api/instances/")
        .and_then(|s| s.split_once('/'))
        .map(|(_, operation)| format!("server/{operation}"))
        .or_else(|| path.strip_prefix("/api/").map(str::to_string))
        .context("Unknown panel route")?;
    if !post && action == "server/logs" {
        return readers::logs(
            service,
            &target,
            number(data, "tail", 200usize)?.clamp(1, 1000),
        );
    }
    let response = if post {
        mutate(service, &target, &action, data)?
    } else {
        query(service, &target, &action, data)?
    };
    Ok(Json(response).into_response())
}
fn server_data(item: &Instance, cfg: &Server) -> Value {
    json!({"port":cfg.port,"maxRam":cfg.max_ram,"managementPort":cfg.management_port,"autoStartManagement":cfg.auto_start_management,
        "autoStartMinecraft":cfg.auto_start_minecraft,"allowServerDownloads":cfg.allow_server_downloads,"version":cfg.version,"loader":cfg.loader_name(),"loaderVersion":cfg.loader_version,
        "serverPath":item.path,"autoRestart":{"enabled":cfg.auto_restart.enabled,"delay":cfg.auto_restart.delay,"maxCrashes":cfg.auto_restart.max_crashes},
        "contentRevision":cfg.content_revision})
}
fn read_backups(root: &Root) -> Result<Value> {
    Ok(Value::Array(backup::list(root)?.iter().map(|b|json!({"name":b.name,"size":b.size,"timestamp":b.timestamp,
        "metadata":{"type":b.scope,"size":b.size,"timestamp":chrono::DateTime::from_timestamp_millis(b.timestamp).map(|v|v.to_rfc3339()),
        "automated":b.automatic,"trigger":b.trigger,"status":"complete"}})).collect()))
}
fn mc(root: &Root, data: &Value, config: &Server) -> Result<String> {
    if let Some(value) = data["minecraftVersion"].as_str() {
        return Ok(crate::net::segment(value)?.to_owned());
    }
    Ok(control::runtime(root, config)?.minecraft_version)
}
fn query(service: &Service, item: &Instance, action: &str, data: &Value) -> Result<Value> {
    let root = item.root()?;
    let cfg = Server::load(&root)?;
    Ok(match action {
        "server/info" => {
            json!({"success":true,"id":item.id,"name":item.name,"path":item.path,"serverProperties":safe_properties(&root)?,"minecraftVersion":cfg.version})
        }
        "server/status" => readers::game(service, item, &cfg),
        "settings" => json!({"success":true,"settings":server_data(item,&cfg)}),
        "config" => server_data(item, &cfg),
        "auto-restart" => readers::restart(service, item, &cfg),
        "server-properties/read" => {
            json!({"success":true,"properties":safe_properties(&root)?,"stamp":fingerprint(&root.child("server.properties")?)?})
        }
        "management/status" | "management/host-info" => readers::management(service, item, &cfg),
        "players/read" => json!({"success":true,"data":list(data)?.read(&root)?}),
        "players/last-banned" => {
            json!({"success":true,"lastBannedPlayer":crate::players::last_banned_player(&root)?})
        }
        "backups/list" => read_backups(&root)?,
        "backups/automation" => {
            let (clock, _) = Schedule::resolve(&service.hub.profile, &root, &cfg)?;
            let mut settings = serde_json::to_value(&clock)?;
            settings["nextBackupTime"] = json!(clock.next(chrono::Local::now())?);
            json!({"success":true,"settings":settings})
        }
        "backups/retention" => {
            let (_, limits) = Schedule::resolve(&service.hub.profile, &root, &cfg)?;
            json!({"success":true,"settings":limits.display_settings()})
        }
        "java/requirements" | "java/path" | "java/is-available" => {
            let major = install::server_java(&root, &mc(&root, data, &cfg)?)?;
            let path = install::available_java(&root, major)?;
            json!({"success":true,"requiredVersion":major,"javaVersion":major,"available":path.is_some(),"javaPath":path})
        }
        "java/available-versions" => {
            let mut available = vec![];
            for major in 8..=99 {
                if install::available_java(&root, major)?.is_some() {
                    available.push(major);
                }
            }
            json!({"success":true,"versions":available})
        }
        op if op.starts_with("mods/") => readers::content(service, &root, op, data)?,
        _ => bail!("Unknown control panel request"),
    })
}

pub(super) fn check_revision(data: &Value, cfg: &Server) -> Result<()> {
    ensure!(
        number(data, "contentRevision", cfg.content_revision)? == cfg.content_revision
            && data["serverStamp"]
                .as_str()
                .is_none_or(|stamp| stamp == cfg.stamp.as_deref().unwrap_or_default()),
        "Settings have changed. Refresh and try again."
    );
    Ok(())
}
fn update_server(service: &Service, item: &Instance, cfg: &mut Server, data: &Value) -> Result<()> {
    check_revision(data, cfg)?;
    cfg.port = number(data, "port", cfg.port)?;
    cfg.max_ram = number(data, "maxRam", cfg.max_ram)?;
    cfg.management_port = number(data, "managementPort", cfg.management_port)?;
    cfg.auto_start_minecraft = yes(data, "autoStartMinecraft", cfg.auto_start_minecraft)?;
    cfg.auto_start_management = yes(data, "autoStartManagement", cfg.auto_start_management)?;
    cfg.allow_server_downloads = yes(data, "allowServerDownloads", cfg.allow_server_downloads)?;
    service.hub.save(&item.id, cfg, None)?;
    Ok(())
}
fn set_properties(
    hub: &Hub,
    item: &Instance,
    cfg: &Server,
    data: &Value,
    reset: bool,
) -> Result<()> {
    let root = item.root()?;
    let stamp = fingerprint(&root.child("server.properties")?)?;
    if let Some(expected) = data["stamp"].as_str() {
        ensure!(
            expected == stamp.as_deref().unwrap_or_default(),
            "Properties changed. Refresh before saving."
        );
    }
    let mut props = Properties::load(&root)?;
    if reset {
        ensure!(
            !hub.active(&item.id),
            "Stop the server before restoring defaults"
        );
        props = props.restored_defaults(&root)?;
    } else {
        let mut patch = data["properties"].as_object().cloned().unwrap_or_default();
        for (key, value) in data.as_object().context("Invalid settings")? {
            if let Some(name) = key.strip_prefix("property.") {
                patch.insert(name.to_string(), value.clone());
            }
        }
        ensure!(!patch.is_empty(), "No properties selected");
        for (key, value) in patch {
            ensure!(
                public(&key)
                    && !matches!(
                        key.as_str(),
                        "server-ip" | "server-port" | "level-name" | "online-mode"
                    ),
                "Change {key} from the desktop"
            );
            let text = match value {
                Value::Number(_) | Value::Bool(_) => value.to_string(),
                Value::String(s) => s,
                _ => bail!("Invalid value for {key}"),
            };
            props.set(&key, &text)?;
        }
    }
    hub.save(&item.id, cfg, Some((&props, stamp)))?;
    Ok(())
}
fn retention(data: &Value, clock: &Schedule) -> Result<Retention> {
    let value = data
        .get("policy")
        .or_else(|| data.get("settings"))
        .unwrap_or(data);
    let mut policy = clock.policy();
    macro_rules! limit {
        ($key:literal,$field:ident) => {
            if let Some(input) = value.get($key) {
                policy.$field = if input.is_null() || input == "" {
                    None
                } else {
                    Some(number(value, $key, 0)?)
                };
            }
        };
    }
    limit!("maxCount", max_count);
    limit!("maxAge", max_age);
    limit!("maxSize", max_size);
    policy.min_keep = number(
        value,
        "preserveRecent",
        number(value, "minKeep", policy.min_keep)?,
    )?
    .max(1);
    policy.preview(&[], 0)?;
    Ok(policy)
}
fn save_clock(
    service: &Service,
    item: &Instance,
    action: &str,
    data: &Value,
    cfg: &mut Server,
) -> Result<()> {
    check_revision(data, cfg)?;
    let (mut schedule, old) = Schedule::resolve(&service.hub.profile, &item.root()?, cfg)?;
    if action == "backups/retention" && data["displayLimits"] == "true" {
        use crate::schedule::limits::Limits;
        let draft = Limits {
            use_size: yes(data, "useSize", false)?,
            size: number(data, "size", old.size)?,
            tb: yes(data, "tb", old.tb)?,
            use_age: yes(data, "useAge", false)?,
            age: number(data, "age", old.age)?,
            unit: number(data, "unit", old.unit)?,
            use_count: yes(data, "useCount", false)?,
            count: number(data, "count", old.count)?,
            keep: number(data, "keep", old.keep)?,
        };
        ensure!(
            draft.unit < 3 && draft.age > 0 && draft.size > 0 && draft.count > 0 && draft.keep > 0,
            "Choose positive backup limits"
        );
        schedule.retention = Some(draft.update_policy(old, &schedule.policy()));
        schedule.write(cfg)?;
        draft.store(cfg);
        return service.hub.save(&item.id, cfg, None).map(|_| ());
    }
    let mut display = old;
    if action == "backups/retention" {
        if let Some(settings) = data.get("settings")
            && [
                "sizeRetentionEnabled",
                "ageRetentionEnabled",
                "countRetentionEnabled",
                "maxSizeUnit",
                "maxAgeUnit",
                "maxSizeValue",
                "maxAgeValue",
                "maxCountValue",
            ]
            .iter()
            .any(|key| settings.get(*key).is_some())
        {
            display = old.with_settings(settings)?;
            schedule.retention = Some(display.update_policy(old, &schedule.policy()));
        } else {
            schedule.retention = Some(retention(data, &schedule)?);
            display = crate::schedule::limits::Limits::from_clock(&schedule, cfg);
        }
    } else {
        schedule.enabled = yes(data, "enabled", schedule.enabled)?;
        schedule.run_on_launch = yes(data, "runOnLaunch", schedule.run_on_launch)?;
        schedule.only_after_play = yes(data, "onlyAfterPlay", schedule.only_after_play)?;
        schedule.scope = scope(data, schedule.scope)?;
        schedule.frequency = number(data, "frequency", schedule.frequency)?;
        schedule.retention_count = number(data, "retentionCount", schedule.retention_count)?;
        schedule.hour = number(data, "hour", schedule.hour)?;
        schedule.minute = number(data, "minute", schedule.minute)?;
        schedule.day = number(data, "day", schedule.day)?;
    }
    schedule.write(cfg)?;
    display.store(cfg);
    service.hub.save(&item.id, cfg, None)?;
    Ok(())
}
fn reviewed_backup(root: &Root, data: &Value, key: &str) -> Result<backup::Backup> {
    let name = text(data, key)?;
    let item = backup::list(root)?
        .into_iter()
        .find(|b| b.name == name)
        .context("Backup is no longer available")?;
    ensure!(
        data["review"]
            .as_str()
            .is_none_or(|review| review == item.revision),
        "Backup changed. Refresh and try again."
    );
    Ok(item)
}

fn selection(data: &Value) -> Result<std::collections::HashSet<&str>> {
    Ok(data
        .as_object()
        .context("Invalid selection")?
        .iter()
        .filter_map(|(key, value)| {
            key.strip_prefix("pick.")
                .map(|_| value.as_str().unwrap_or(""))
        })
        .collect())
}

pub(super) fn selected_backups(root: &Root, data: &Value) -> Result<Vec<backup::Backup>> {
    let mut ids = selection(data)?;
    ensure!(!ids.is_empty(), "Choose backups first");
    let selected = backup::list(root)?
        .into_iter()
        .filter(|v| ids.remove(v.revision.as_str()))
        .collect::<Vec<_>>();
    ensure!(
        ids.is_empty(),
        "A selected backup changed. Refresh and try again."
    );
    Ok(selected)
}

pub(super) fn content_items(
    service: &Service,
    root: &Root,
    loc: Location,
) -> Result<Vec<mods::Item>> {
    let store = Store::new(root, Kind::Server);
    let mut items = Vec::new();
    for &location in if loc.kind() == "mod" {
        &[Location::Mods, Location::Shared, Location::Unassigned][..]
    } else {
        std::slice::from_ref(&loc)
    } {
        items.extend(store.list(location, &service.job)?);
    }
    items.sort_by_cached_key(|row| row.name.to_lowercase());
    Ok(items)
}

pub(super) fn selected_content(
    service: &Service,
    root: &Root,
    data: &Value,
) -> Result<Vec<mods::Item>> {
    let mut ids = selection(data)?;
    ensure!(!ids.is_empty(), "Select at least one file");
    let items = content_items(service, root, location(data)?)?;
    let mut selected = Vec::new();
    for row in mods::rows::group(&items) {
        if ids.remove(row.review(&items)?.as_str()) {
            selected.extend(row.members.iter().map(|&i| items[i].clone()));
        }
    }
    ensure!(
        ids.is_empty(),
        "Files changed. Refresh the list before editing."
    );
    Ok(selected)
}

/// Tie the remote confirmation to the exact list and the proposed deletions.
pub(super) fn retention_review(items: &[backup::Backup], expired: &[String]) -> Result<String> {
    let rows = items
        .iter()
        .map(|b| {
            (
                &b.name,
                b.size,
                b.timestamp,
                b.scope,
                b.automatic,
                &b.trigger,
                &b.revision,
            )
        })
        .collect::<Vec<_>>();
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        rows, expired,
    ))?)))
}
pub(super) fn mutate(
    service: &Service,
    item: &Instance,
    action: &str,
    data: &Value,
) -> Result<Value> {
    let hub = &service.hub;
    let job = &service.job;
    job.check()?;
    let id = &item.id;
    let root = item.root()?;
    let mut cfg = Server::load(&root)?;
    ensure!(
        service.cfg.visible(item) && hub.find(id)?.path == item.path,
        "Server is no longer shared"
    );
    match action {
        "settings" => update_server(service, item, &mut cfg, data)?,
        "auto-restart" => {
            check_revision(data, &cfg)?;
            let options = &mut cfg.auto_restart;
            options.enabled = yes(data, "enabled", options.enabled)?;
            options.delay = number(data, "delay", options.delay)?;
            options.max_crashes = number(data, "maxCrashes", options.max_crashes)?;
            ensure!(
                options.delay <= 3600 && options.max_crashes <= 100,
                "Invalid restart settings"
            );
            hub.save(id, &cfg, None)?;
            return Ok(readers::restart(service, item, &cfg));
        }
        "server/start" => {
            if data.get("maxRam").is_some() || data.get("port").is_some() {
                update_server(service, item, &mut cfg, data)?;
            }
            hub.start_server(id, job)?;
        }
        "server/kill" | "server/stop" | "server/command" | "server/restart" => {
            let process = hub.process(id).context("Server is stopped")?;
            match action {
                "server/kill" => process.kill()?,
                "server/stop" => process.stop()?,
                "server/restart" => process.restart()?,
                _ => process.command(text(data, "command")?)?,
            }
        }
        "management/start" => {
            if data.get("port").is_some()
                || data.get("managementPort").is_some()
                || data.get("autoStartManagement").is_some()
            {
                check_revision(data, &cfg)?;
                cfg.management_port = number(
                    data,
                    "managementPort",
                    number(data, "port", cfg.management_port)?,
                )?;
                cfg.auto_start_management =
                    yes(data, "autoStartManagement", cfg.auto_start_management)?;
                hub.save(id, &cfg, None)?;
            }
            hub.start_host(id)?;
        }
        "management/stop" => hub.stop_host(id)?,
        "management/update-path" => *service.active.lock().unwrap() = Some(item.id.clone()),
        "management/set-external-host" => {
            check_revision(data, &cfg)?;
            cfg.management_invite_host = data["host"].as_str().unwrap_or("").trim().into();
            hub.save(id, &cfg, None)?;
        }
        "server-properties/write" | "server-properties/restore-default" => {
            set_properties(hub, item, &cfg, data, action.ends_with("restore-default"))?
        }
        "players/kick" => hub.kick_player(id, text(data, "name")?)?,
        "players/add" | "players/remove" => {
            let entry = data.get("entry").unwrap_or(data);
            let list = list(data)?;
            let name = list.entry(entry).context("Enter a player name or IP")?;
            hub.change_player(
                id,
                list,
                name.trim(),
                action == "players/add",
                entry["reason"].as_str().unwrap_or(""),
            )?;
        }
        "java/ensure" => {
            let java = install::ensure_java(
                &root,
                install::server_java(&root, &mc(&root, data, &cfg)?)?,
                &hub.web,
                job,
            )?;
            install::finish_java(&root, &java, job);
            return Ok(json!({"success":true,"javaPath":java}));
        }
        "backups/rename" => backup::rename_reviewed(
            &root,
            &reviewed_backup(&root, data, "oldName")?,
            text(data, "newName")?,
        )?,
        "backups/delete" => {
            backup::delete_reviewed(&root, &[reviewed_backup(&root, data, "name")?], job)?
        }
        "backups/delete-selected" => {
            ensure!(
                data["confirm"] == "yes",
                "Confirm the list of backups to delete"
            );
            backup::delete_reviewed(&root, &selected_backups(&root, data)?, job)?;
        }
        "backups/restore" => {
            let backup = reviewed_backup(&root, data, "name")?;
            ensure!(!hub.active(id), "Stop Minecraft before restoring");
            backup::restore_reviewed(&root, &backup, scope(data, backup.scope)?, job)?;
        }
        "backups/run-now" => {
            let item = hub.backup(id, scope(data, Scope::World)?, "manual", job)?;
            return Ok(json!({"success":true,"name":item.name,"size":item.size}));
        }
        "backups/automation" | "backups/retention" => {
            save_clock(service, item, action, data, &mut cfg)?;
            return query(service, item, action, data);
        }
        "backups/apply-retention-policy" => {
            check_revision(data, &cfg)?;
            let (clock, _) = Schedule::resolve(&service.hub.profile, &root, &cfg)?;
            let policy = retention(data, &clock)?;
            let inventory = backup::list_with_job(&root, job)?;
            let expired = policy.preview(&inventory, chrono::Local::now().timestamp_millis())?;
            let dry = yes(data, "dryRun", true)?;
            if let Some(review) = data["review"].as_str() {
                ensure!(
                    review == retention_review(&inventory, &expired)?,
                    "The backup list changed. Preview the policy again."
                );
            }
            if !dry && !expired.is_empty() {
                backup::prune(&root, &inventory, &expired, job)?;
            }
            let mut saved = 0u64;
            let mut deleted = vec![];
            if !dry {
                let names = expired.iter().collect::<std::collections::HashSet<_>>();
                for item in &inventory {
                    if names.contains(&item.name) {
                        saved = saved.saturating_add(item.size);
                        deleted.push(json!({"name":item.name,"size":item.size}));
                    }
                }
            }
            return Ok(
                json!({"success":true,"dryRun":dry,"backups":expired,"deletedBackups":deleted,"spaceSaved":saved}),
            );
        }
        "backups/watch-size-changes" | "backups/calculate-sizes" => {
            let sum = backup::list(&root)?.iter().map(|b| b.size).sum::<u64>();
            return Ok(
                json!({"success":true,"totalSize":sum,"totalSizeFormatted":sum.to_string(),"backups":read_backups(&root)?}),
            );
        }
        "mods/delete-selected" | "mods/enable-selected" | "mods/disable-selected" => {
            check_revision(data, &cfg)?;
            let mut selected = selected_content(service, &root, data)?;
            ensure!(
                !hub.active(id) || selected.iter().all(|v| v.location != Location::Mods),
                "Stop the server before changing its mods"
            );
            let edit = if action == "mods/delete-selected" {
                ensure!(
                    data["confirm"] == "yes",
                    "Confirm deletion of the selected files"
                );
                mods::Edit::Delete
            } else {
                let enable = action == "mods/enable-selected";
                selected.retain(|v| v.enabled != enable);
                mods::Edit::Toggle
            };
            if !selected.is_empty() {
                Store::new(&root, Kind::Server).edit_many(&selected, edit, job)?;
            }
        }
        "mods/fill-empty" => {
            check_revision(data, &cfg)?;
            ensure!(!hub.active(id), "Stop the server before changing its mods");
            let selected = selected_content(service, &root, data)?;
            let changes = selected
                .iter()
                .map(|v| {
                    ensure!(
                        v.location == Location::Unassigned,
                        "Only unassigned mods can be filled"
                    );
                    Ok((
                        v.file.clone(),
                        v.info
                            .suggested_location
                            .context("No suggested location")?
                            .to_string(),
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            Store::new(&root, Kind::Server).assign_many(&changes, job)?;
        }
        "mods/ignore" | "mods/unignore" => {
            check_revision(data, &cfg)?;
            let selected = selected_content(service, &root, data)?;
            let first = &selected[0];
            ensure!(
                selected.iter().all(|v| mods::rows::same(v, first)),
                "Select one mod"
            );
            let version = if action == "mods/ignore" {
                let rt = control::runtime(&root, &cfg)?;
                let updated = catalog::versions(
                    &hub.web,
                    &first.project_id,
                    first.location.kind(),
                    &rt.minecraft_version,
                    &rt.loader_family,
                )?;
                let release = updated.into_iter().next().context("No updates available")?;
                ensure!(
                    release.id == text(data, "versionId")? && release.id != first.version_id,
                    "Check for updates again"
                );
                Some(release)
            } else {
                None
            };
            mods::ignore(
                &root,
                &first.file,
                version.as_ref().map(|r| (r.id.as_str(), r.number.as_str())),
            )?;
        }
        "mods/dependencies" => {
            check_revision(data, &cfg)?;
            ensure!(
                !hub.active(id),
                "Stop the server before installing dependencies"
            );
            let review = text(data, "review")?;
            let group = match text(data, "group")? {
                "all" => None,
                i => Some(i.parse::<usize>().context("Invalid dependency selection")?),
            };
            let current = mods::dependencies::Report::inspect(&root, &hub.web, job)?;
            ensure!(
                review == current.review()?,
                "Files or dependencies changed. Check compatibility again."
            );
            ensure!(
                service.cfg.visible(item) && hub.find(id)?.path == item.path,
                "Server is no longer shared"
            );
            check_revision(data, &Server::load(&root)?)?;
            ensure!(
                !hub.active(id),
                "Stop the server before installing dependencies"
            );
            current.install(&root, &hub.web, group, job)?;
        }
        op if op.starts_with("mods/") => {
            if matches!(
                op,
                "mods/delete"
                    | "mods/toggle"
                    | "mods/save-disabled"
                    | "mods/move-file"
                    | "mods/install"
                    | "mods/enable-and-update"
            ) {
                check_revision(data, &cfg)?;
                let server = matches!(op, "mods/save-disabled" | "mods/move-file")
                    || location(data)? == Location::Mods
                    || data["contentData"]["category"] == "both"
                    || data["category"] == "both";
                ensure!(
                    !server || !hub.active(id),
                    "Stop the server before changing its mods"
                );
            }
            if op == "mods/categories"
                && matches!(location(data)?, Location::Resources | Location::Shaders)
            {
                check_revision(data, &cfg)?;
            }
            return mod_action(service, &root, op, data);
        }
        _ => bail!("Unknown panel action"),
    }
    Ok(json!({"success":true}))
}

pub(super) fn location(data: &Value) -> Result<Location> {
    Ok(match data["contentType"].as_str().unwrap_or("mods") {
        "shaders" | "shaderpacks" => Location::Shaders,
        "resourcepacks" => Location::Resources,
        "shared" | "client" => Location::Shared,
        "unassigned" => Location::Unassigned,
        "mods" | "server" | "both" => Location::Mods,
        _ => bail!("Unknown content type"),
    })
}
pub(super) fn optional_key(dep: &catalog::Dependency) -> String {
    let key = (&dep.project_id, &dep.version_id, &dep.file_name);
    format!(
        "optional.{}",
        hex::encode(Sha256::digest(
            serde_json::to_vec(&key).expect("string tuple")
        ))
    )
}

fn install_locations(
    service: &Service,
    root: &Root,
    data: &Value,
    loc: Location,
    project: &str,
) -> Result<Vec<Location>> {
    if loc.kind() != "mod" {
        return Ok(vec![loc]);
    }
    let args = data.get("contentData").unwrap_or(data);
    if data["contentType"] == "both" || args["category"] == "both" {
        return Ok(vec![Location::Mods, Location::Shared]);
    }
    if loc != Location::Mods
        || data.get("contentData").is_none() && data.get("modFileName").is_none()
    {
        return Ok(vec![loc]);
    }
    let file = text(data, "modFileName").ok();
    let mut target = Vec::new();
    for row in content_items(service, root, loc)? {
        if row.project_id != project || file.is_some_and(|name| row.file != name) {
            continue;
        }
        if file.is_some() && row.enabled {
            continue;
        }
        ensure!(
            !target.contains(&row.location),
            "Multiple installed versions need review"
        );
        target.push(row.location);
    }
    if target.is_empty() {
        ensure!(
            file.is_none(),
            "Disabled mod changed. Refresh and try again."
        );
        // The old installer starts new server mods in Unassigned. Replacing
        // a known project preserves all its existing sides.
        target.push(Location::Unassigned);
    }
    Ok(target)
}

/// Regenerate the plan from provider data. A browser can only select optional
/// dependencies that the catalog returned for this plan.
pub(super) fn install_proposal(
    service: &Service,
    root: &Root,
    data: &Value,
) -> Result<(mods::Request, mods::Proposal)> {
    let loc = location(data)?;
    let cfg = Server::load(root)?;
    check_revision(data, &cfg)?;
    let rt = control::runtime(root, &cfg)?;
    let web = &service.hub.web;
    let job = &service.job;
    let release =
        provider::install_release(service, data, loc, &rt.minecraft_version, &rt.loader_family)?;
    let target = install_locations(service, root, data, loc, &release.project)?;
    let mut request = mods::Request {
        release,
        mc: rt.minecraft_version,
        loader: rt.loader_family,
        target,
        optional: vec![],
    };
    let store = Store::new(root, Kind::Server);
    let mut plan = store.propose(web, &request, job)?;
    let available = plan.optional.clone();
    for dep in &available {
        if yes(data, &optional_key(dep), false)? {
            request.optional.push(dep.clone());
        }
    }
    if !request.optional.is_empty() {
        plan = store.propose(web, &request, job)?;
        plan.optional = available;
    }
    Ok((request, plan))
}

pub(super) fn install_review(
    action: &str,
    request: &mods::Request,
    plan: &mods::Proposal,
) -> Result<String> {
    let groups = plan
        .groups
        .iter()
        .map(|group| {
            let old = group.replace.as_ref().map(|item| {
                (
                    &item.file,
                    &item.sha256,
                    item.enabled,
                    &item.project_id,
                    &item.version_id,
                )
            });
            let files = group
                .files
                .iter()
                .map(|r| (&r.project, &r.id, &r.name, &r.number, &r.file, &r.artifact))
                .collect::<Vec<_>>();
            (group.location.title(), old, files)
        })
        .collect::<Vec<_>>();
    let data = (
        action,
        &request.mc,
        &request.loader,
        &request.optional,
        groups,
        plan.dependency_replacements
            .iter()
            .map(|v| {
                (
                    v.location.title(),
                    &v.project_id,
                    &v.version_id,
                    &v.file,
                    &v.sha256,
                    v.enabled,
                )
            })
            .collect::<Vec<_>>(),
        &plan.optional,
        &plan.conflicts,
    );
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&data)?)))
}

pub(super) fn search_filter(
    data: &Value,
    loc: Location,
    mc: &str,
    loader: &str,
    page: usize,
) -> Result<catalog::Filter> {
    let value = |keys: &[&str]| keys.iter().find_map(|key| data[*key].as_str());
    let filter = catalog::Filter {
        kind: loc.kind().into(),
        search: value(&["query", "keyword", "search"])
            .unwrap_or_default()
            .trim()
            .into(),
        mc: mc.into(),
        loader: loader.into(),
        page,
        sort: match value(&["sort", "sortBy"]) {
            None | Some("popular") => "relevance",
            Some(other) => other,
        }
        .into(),
        side: if loc.kind() == "mod" {
            value(&["side", "environmentType", "filterType"]).unwrap_or("all")
        } else {
            "all"
        }
        .into(),
        categories: value(&["categories"]).unwrap_or_default().into(),
    };
    filter.url()?;
    Ok(filter)
}

pub(super) fn mod_action(
    service: &Service,
    root: &Root,
    action: &str,
    data: &Value,
) -> Result<Value> {
    let loc = location(data)?;
    let store = Store::new(root, Kind::Server);
    let hub = &service.hub;
    let web = &hub.web;
    let job = &service.job;
    let args = data.get("contentData").unwrap_or(data);
    let project = || {
        text(args, "projectId")
            .or_else(|_| text(args, "modId"))
            .or_else(|_| text(args, "id"))
    };
    let version = || text(args, "versionId").or_else(|_| text(args, "id"));
    let runtime = || control::runtime(root, &Server::load(root)?);
    let entry = || -> Result<mods::Item> {
        let file = text(data, "fileName").or_else(|_| text(data, "itemName"))?;
        let candidate = store
            .list(loc, job)?
            .into_iter()
            .find(|item| item.file == file)
            .context("File not found")?;
        ensure!(
            data["sha256"]
                .as_str()
                .is_none_or(|hash| hash == candidate.sha256),
            "Refresh changed files first"
        );
        if data["enabled"].is_string() || data["enabled"].is_boolean() {
            ensure!(
                yes(data, "enabled", candidate.enabled)? == candidate.enabled,
                "Refresh changed files first"
            );
        }
        Ok(candidate)
    };
    match action {
        "mods/toggle" | "mods/delete" => {
            let edit = if action.ends_with("delete") {
                mods::Edit::Delete
            } else {
                mods::Edit::Toggle
            };
            store.edit(&entry()?, edit, job)?;
        }
        "mods/move-file" => {
            if data.get("sha256").is_some() {
                entry()?;
            }
            store.assign(text(data, "fileName")?, text(data, "newCategory")?, job)?
        }
        "mods/save-disabled" => store.save_disabled(
            data["disabledMods"].as_array().context("Expected a list")?,
            job,
        )?,
        "mods/categories" if matches!(loc, Location::Resources | Location::Shaders) => {
            ensure!(data["sha256"].is_string(), "Refresh the file list first");
            store.set_asset_required(&entry()?, yes(data, "required", false)?, job)?;
        }
        "mods/categories" => {
            if data.get("sha256").is_some() {
                entry()?;
            }
            if let Some(rows) = data["categories"].as_array() {
                ensure!(rows.len() <= 10000, "Too many categories");
                let pairs = rows
                    .iter()
                    .map(|row| Ok((text(row, "modId")?, yes(row, "required", true)?)))
                    .collect::<Result<Vec<_>>>()?;
                for (name, required) in pairs {
                    job.check()?;
                    mods::set_required(&hub.profile, name, required)?;
                }
            } else {
                mods::set_required(
                    &hub.profile,
                    text(data, "fileName")?,
                    yes(data, "required", true)?,
                )?;
            }
        }
        "mods/search" => {
            let rt = runtime()?;
            let mc = data["mcVersion"]
                .as_str()
                .or_else(|| data["version"].as_str())
                .unwrap_or(&rt.minecraft_version);
            let loader = data["loader"].as_str().unwrap_or(&rt.loader_family);
            let f = search_filter(data, loc, mc, loader, number(data, "page", 1usize)?)?;
            return Ok(provider::page(catalog::search(web, &f)?, f.page));
        }
        "mods/versions" => {
            let rt = runtime()?;
            let mc = args["mcVersion"].as_str().unwrap_or(&rt.minecraft_version);
            let loader = args["loader"].as_str().unwrap_or(&rt.loader_family);
            let releases = catalog::versions(web, project()?, loc.kind(), mc, loader)?;
            return Ok(provider::versions(
                &releases,
                yes(args, "loadLatestOnly", false)?,
            ));
        }
        "mods/project-info" | "mods/mod-info"
            if action == "mods/project-info" || project().is_ok() =>
        {
            let id = crate::net::segment(project()?)?;
            return web.json(&format!("https://api.modrinth.com/v2/project/{id}"));
        }
        "mods/version-info" => {
            let row = catalog::version_details(web, version()?)?;
            if let Some(id) = args["modId"]
                .as_str()
                .or_else(|| args["projectId"].as_str())
            {
                ensure!(
                    row["project_id"] == id,
                    "The version belongs to a different project"
                );
            }
            return Ok(row);
        }
        "mods/mod-info" => {
            let item = entry()?;
            return Ok(
                json!({"success":true,"name":item.name,"version":item.version,"fileName":item.file,"loader":item.info.loader,
                "required":item.info.required,"optional":item.info.optional}),
            );
        }
        "mods/check-disabled-updates" => {
            let disabled = store
                .list(loc, job)?
                .into_iter()
                .filter(|item| !item.enabled)
                .collect::<Vec<_>>();
            let rt = runtime()?;
            let updates = mods::updates_for(
                root,
                web,
                &disabled,
                &rt.minecraft_version,
                &rt.loader_family,
                Some(&rt),
                job,
            )?;
            return Ok(provider::updates(&disabled, &updates.offers));
        }
        "mods/check-compatibility" => {
            let current = runtime()?;
            let mc = data["mcVersion"]
                .as_str()
                .unwrap_or(&current.minecraft_version);
            let family = data["loader"]
                .as_str()
                .or_else(|| data["loaderFamily"].as_str())
                .unwrap_or(&current.loader_family);
            let build = data["loaderVersion"]
                .as_str()
                .or_else(|| data["fabricVersion"].as_str())
                .unwrap_or(&current.loader_version);
            let rt = crate::runtime::Runtime::new(
                mc,
                family,
                if family == "vanilla" { "" } else { build },
            )?;
            let review = mods::transition::Transition::review(root, &rt, web, job)?;
            return Ok(json!(review.results()));
        }
        "mods/install" | "mods/enable-and-update" => {
            let (request, proposal) = install_proposal(service, root, data)?;
            if let Some(review) = data["review"].as_str() {
                ensure!(
                    review == install_review(action, &request, &proposal)?,
                    "Files or dependencies changed. Review before installing."
                );
            }
            if action.ends_with("enable-and-update") {
                if let Ok(file) = text(data, "modFileName") {
                    ensure!(
                        proposal.groups.iter().all(|group| group
                            .replace
                            .as_ref()
                            .is_some_and(|item| item.file == file)),
                        "Disabled mod changed. Refresh and try again."
                    );
                }
                store.enable_and_update(web, &proposal, job)?;
            } else {
                store.apply(web, &proposal, job)?;
            }
        }
        _ => bail!("Unknown content action"),
    }
    Ok(json!({"success":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approving_a_panel_install_binds_its_dependencies_and_location() -> Result<()> {
        let mut proposal = mods::Proposal::default();
        let release = catalog::Release {
            file: "example.jar".into(),
            id: "1".into(),
            ..Default::default()
        };
        let request = mods::Request {
            mc: "1.21.1".into(),
            loader: "fabric".into(),
            release: release.clone(),
            target: vec![Location::Mods],
            optional: vec![],
        };
        proposal.groups.push(mods::Group {
            location: Location::Mods,
            files: vec![release.clone()],
            replace: None,
        });
        let first = install_review("mods/install", &request, &proposal)?;
        assert_ne!(
            first,
            install_review("mods/enable-and-update", &request, &proposal)?
        );
        proposal.groups[0].files.push(catalog::Release {
            file: "api.jar".into(),
            id: "2".into(),
            ..release
        });
        let next = install_review("mods/install", &request, &proposal)?;
        assert_ne!(first, next);
        proposal.groups[0].location = Location::Shared;
        assert_ne!(next, install_review("mods/install", &request, &proposal)?);
        proposal.groups[0].location = Location::Mods;
        proposal.groups[0].files[0].artifact.sha512 = Some("9".repeat(128));
        assert_ne!(next, install_review("mods/install", &request, &proposal)?);
        Ok(())
    }

    #[test]
    fn panel_forms_reject_external_edits_even_if_revision_stayed_the_same() {
        let mut cfg = Server::default();
        let data = json!({"contentRevision":0,"serverStamp":""});
        assert!(check_revision(&data, &cfg).is_ok());
        cfg.stamp = Some("external change".into());
        assert!(check_revision(&data, &cfg).is_err());
        assert!(check_revision(&json!({}), &cfg).is_ok());
    }
}
