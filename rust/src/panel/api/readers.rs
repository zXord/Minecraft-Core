//! Wire shapes used by the original browser panel. Keep the presentation
//! model private and only serialize fields authorized for remote access.
use super::*;
use crate::diagnostics::scrub;
use std::io::{Read, Seek, SeekFrom};

pub(super) fn logs(service: &Service, item: &Instance, tail: usize) -> Result<Response> {
    // Never read an entire multi-gigabyte log into memory for a tail request.
    let path = item.root()?.child("logs/latest.log")?;
    let lines = if path.try_exists()? {
        const LIMIT: u64 = 2 << 20;
        let mut file = std::fs::File::open(path)?;
        let offset = file.metadata()?.len().saturating_sub(LIMIT);
        file.seek(SeekFrom::Start(offset))?;
        let mut data = Vec::new();
        file.take(LIMIT).read_to_end(&mut data)?;
        let raw = String::from_utf8_lossy(&data);
        // A partial first line can omit the marker used to redact its contents.
        let text = if offset > 0 {
            raw.split_once('\n').map_or("", |(_, s)| s)
        } else {
            &raw
        };
        let mut lines = text.rsplit('\n').take(tail).map(scrub).collect::<Vec<_>>();
        lines.reverse();
        lines
    } else {
        let log = service
            .hub
            .process(&item.id)
            .map(|p| p.snapshot().lines)
            .unwrap_or_default();
        log.iter()
            .skip(log.len().saturating_sub(tail))
            .map(|s| scrub(s))
            .collect()
    };
    Ok(lines.join("\n").into_response())
}

pub(super) fn game(service: &Service, item: &Instance, cfg: &Server) -> Value {
    let mut reply = status(service, &item.id);
    let names = reply["players"].take();
    reply["players"] = json!({"count":reply["playerCount"],"names":names});
    reply["isThisInstance"] = reply["isRunning"].clone();
    reply["maxRamMB"] = json!(u64::from(cfg.max_ram) * 1024);
    reply["serverInfo"] = if reply["isRunning"] == true {
        json!({"instanceId":item.id,"targetPath":item.path,"port":cfg.port,"maxRam":cfg.max_ram})
    } else {
        Value::Null
    };
    reply
}

pub(super) fn restart(service: &Service, item: &Instance, cfg: &Server) -> Value {
    let mut state = server_data(item, cfg)["autoRestart"].take();
    state["crashCount"] = json!(
        service
            .hub
            .process(&item.id)
            .map_or(0, |p| p.snapshot().crashes)
    );
    state
}

pub(super) fn management(service: &Service, item: &Instance, cfg: &Server) -> Value {
    let status = json!({"isRunning":service.hub.hosting(&item.id),"port":cfg.management_port,
        "serverPath":item.path,"connectedClients":service.hub.peers(&item.id)});
    let mut result = status.clone();
    result["success"] = true.into();
    result["status"] = status;
    result["externalHost"] = json!(cfg.management_invite_host);
    result["configuredHost"] = json!(cfg.management_invite_host);
    result["downloadHost"] = json!(control::invite_host(cfg));
    result["detectedPublicHost"] = Value::Null;
    result
}

fn info(item: &mods::Item) -> Value {
    json!({"name":item.name,"fileName":item.file,"location":item.location.title(),
    "size":item.bytes,"enabled":item.enabled,"projectId":item.project_id,"versionId":item.version_id,
    "versionNumber":item.version,"sha256":item.sha256,"loader":item.info.loader,
    "installedAt":item.installation.installed_at,"installationDate":item.installation.installed_at,
    "lastUpdated":item.installation.last_updated})
}

pub(super) fn content(service: &Service, root: &Root, action: &str, data: &Value) -> Result<Value> {
    let store = Store::new(root, Kind::Server);
    match action {
        "mods/disabled" => return Ok(Value::Array(store.disabled()?)),
        "mods/categories" => {
            return Ok(Value::Array(
                mods::categories(&service.hub.profile)?
                    .into_iter()
                    .map(|(id, required)| json!({"modId":id,"required":required}))
                    .collect(),
            ));
        }
        "mods/installed-info" | "mods/list" => {}
        _ => bail!("Unknown mods request"),
    }
    let loc = location(data)?;
    if matches!(loc, Location::Shaders | Location::Resources) {
        let rows = store.list(loc, &service.job)?;
        let names = rows.iter().map(|i| &i.file).collect::<Vec<_>>();
        let mut result = json!({"mods":rows.iter().map(info).collect::<Vec<_>>()});
        let key = if loc == Location::Shaders {
            "shaderFiles"
        } else {
            "resourcePackFiles"
        };
        result[key] = json!(names);
        return Ok(result);
    }
    if action == "mods/installed-info" {
        let mut by_file = BTreeMap::new();
        for loc in [Location::Mods, Location::Shared, Location::Unassigned] {
            for item in store.list(loc, &service.job)? {
                by_file
                    .entry(item.file.to_lowercase())
                    .or_insert_with(|| info(&item));
            }
        }
        return Ok(Value::Array(by_file.into_values().collect()));
    }

    // Read the inexpensive filename inventory for list requests. Metadata and
    // checksums are requested separately through installed-info.
    let mut files = BTreeMap::new();
    let mut groups = BTreeMap::<(bool, String), Vec<&str>>::new();
    for (dir, side) in [
        ("mods", "server"),
        ("client/mods", "client"),
        ("mods_disabled", "server"),
        ("mods_unassigned", "unassigned"),
    ] {
        for (name, disabled) in store.jar_paths(dir)? {
            service.job.check()?;
            let key = name.to_lowercase();
            files.entry(key.clone()).or_insert(name);
            let sides = groups
                .entry((disabled || dir == "mods_disabled", key))
                .or_default();
            if !sides.contains(&side) {
                sides.push(side);
            }
        }
    }
    let mut rows = vec![];
    for ((disabled, key), mut sides) in groups {
        let file = &files[&key];
        if sides.last() == Some(&"unassigned") {
            sides.pop();
            rows.push(json!({"fileName":file,"locations":["unassigned"],"category":"unassigned","enabled":!disabled}));
        }
        if sides.is_empty() {
            continue;
        }
        sides.sort_by_key(|name| *name == "client");
        let category = match sides.as_slice() {
            ["server"] => "server-only",
            ["client"] => "client-only",
            _ => "both",
        };
        rows.push(
            json!({"fileName":file,"locations":sides,"category":category,"enabled":!disabled}),
        );
    }
    Ok(
        json!({"mods":rows,"modFiles":files.into_values().collect::<Vec<_>>(),
        "serverPath":root.path(),"clientPath":root.path().join("client")}),
    )
}
