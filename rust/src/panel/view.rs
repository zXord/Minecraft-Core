//! Render forms on the server. The panel never downloads runtime code.
use super::*;
use crate::{
    backup, catalog, control,
    mods::{self, Location, Store},
    players::List,
    profile::Server,
    properties::Properties,
    schedule::{FREQUENCIES, Schedule},
    storage::{Root, fingerprint},
};
use axum::response::Redirect;
use std::fmt::Write;

mod backups;
mod catalog_ui;
mod content;
mod dashboard;
mod live;
mod settings;
mod shell;

fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if value < 1024. || unit == "TB" {
            return if bytes == 0 {
                "0 B".into()
            } else {
                format!("{value:.2} {unit}")
            };
        }
        value /= 1024.;
    }
    unreachable!()
}
fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}
fn head(refresh: bool) -> String {
    let refresh = if refresh {
        "<meta http-equiv=refresh content=4>"
    } else {
        ""
    };
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">{refresh}<title>Core Launcher</title><link rel="icon" href="/favicon.ico"><style>{}</style></head><body><main>"#,
        include_str!("panel.css")
    )
}
pub(super) fn failure(message: &str) -> Response {
    (StatusCode::BAD_REQUEST,Html(format!("{}<section><h1>Core Launcher</h1><p>{}</p><a href='/ui'>Back to panel</a></section></main></body></html>",head(false),esc(message)))).into_response()
}
fn hidden(name: &str, value: &str) -> String {
    format!(
        "<input type=hidden name='{}' value='{}'>",
        esc(name),
        esc(value)
    )
}
fn field(label: &str, name: &str, value: &str) -> String {
    format!(
        "<label>{}<input name='{}' value='{}' maxlength=4096></label>",
        esc(label),
        esc(name),
        esc(value)
    )
}
fn select(label: &str, name: &str, items: &[(&str, &str)], current: &str) -> String {
    let mut out = format!("<label>{}<select name='{}'>", esc(label), esc(name));
    for (value, title) in items {
        let selected = if *value == current { " selected" } else { "" };
        let _ = write!(
            out,
            "<option value='{}'{selected}>{}</option>",
            esc(value),
            esc(title)
        );
    }
    out.push_str("</select></label>");
    out
}
fn submit(label: &str, danger: bool) -> String {
    let class = if danger { "danger" } else { "primary" };
    format!("<button class='{class}'>{}</button></form>", esc(label))
}
struct Page<'a> {
    service: &'a Service,
    item: &'a Instance,
    root: Root,
    cfg: Server,
    tab: &'a str,
}
impl Page<'_> {
    fn form(&self, action: &str) -> String {
        self.named_form(action, "")
    }
    fn named_form(&self, action: &str, id: &str) -> String {
        let id = if id.is_empty() {
            String::new()
        } else {
            format!(" id='{}'", esc(id))
        };
        format!(
            "<form{id} method=post action='/control'>{}{}{}{}{}{}",
            hidden("csrf", &self.service.token),
            if action.is_empty() {
                String::new()
            } else {
                hidden("action", action)
            },
            hidden("instanceId", &self.item.id),
            hidden("tab", self.tab),
            hidden("contentRevision", &self.cfg.content_revision.to_string()),
            hidden("serverStamp", self.cfg.stamp.as_deref().unwrap_or_default())
        )
    }
    fn button(&self, action: &str, label: &str, danger: bool) -> String {
        self.form(action) + &submit(label, danger)
    }
    fn link(&self, tab: &str) -> String {
        format!(
            "/ui?instanceId={}&amp;tab={}",
            encode(&self.item.id),
            encode(tab)
        )
    }
}

pub(super) fn serve(service: &Service, data: &Value, post: bool, path: &str) -> Result<Response> {
    ensure!(post == (path == "/control"), "Invalid request");
    let Some(item) = service.target(path, data) else {
        return Ok(error(StatusCode::NOT_FOUND, "Server not found"));
    };
    let tab = if path == "/ui/game" {
        "dashboard"
    } else {
        data["tab"].as_str().unwrap_or("dashboard")
    };
    let root = item.root()?;
    let cfg = Server::load(&root)?;
    let page = Page {
        service,
        item: &item,
        root,
        cfg,
        tab,
    };
    if path == "/ui/live" || path == "/ui/game" {
        ensure!(data["instanceId"] == item.id, "Choose an instance");
        if path == "/ui/game" {
            return page.game_controls(data["settle"] == "true");
        }
        return page.readout();
    }
    if post {
        let operation = api::text(data, "action")?;
        let installing = matches!(
            operation,
            "mods/install" | "mods/update-all" | "mods/enable-and-update"
        );
        if installing && let Some(review) = page.install(data)? {
            return Ok(Html(review).into_response());
        }
        let review = match operation {
            "server/kill" => Some((
                "Force stop the server?",
                "Unsaved progress may be lost.",
                "Force stop",
            )),
            "server-properties/restore-default" => Some((
                "Reset server properties?",
                "This replaces your current values with defaults.",
                "Reset properties",
            )),
            "backups/restore" if data["type"] == "world" => Some((
                "Restore this world?",
                "The current world will be backed up, then replaced.",
                "Restore world",
            )),
            "backups/restore" => Some((
                "Restore this backup?",
                "Files and worlds missing from this backup will be removed. Current files are backed up first.",
                "Restore",
            )),
            "backups/delete" => Some((
                "Delete this backup?",
                "This cannot be undone.",
                "Delete backup",
            )),
            "backups/delete-selected" => Some(("Delete selected backups?", "", "Delete backups")),
            "backups/apply-retention-policy" => Some((
                "Clean up backups?",
                "The automatic backups in your review will be deleted.",
                "Delete backups",
            )),
            "mods/delete" => Some(("Delete this file?", "This cannot be undone.", "Delete file")),
            "mods/delete-selected" => Some(("Delete selected files?", "", "Delete")),
            "mods/move-file" => Some((
                "Move this file?",
                "The install location will change.",
                "Move file",
            )),
            "players/remove" => Some(match api::list(data)? {
                List::Whitelist => ("Remove from the whitelist?", "", "Remove"),
                List::Operators => ("Remove operator access?", "", "Remove"),
                List::Addresses => ("Unban this IP address?", "", "Unban"),
                List::Banned => ("Unban this player?", "", "Unban"),
            }),
            _ => None,
        };
        if let Some((title, description, action)) = review
            && data["confirm"] != "yes"
        {
            let mut html = head(false);
            let target = ["name", "ip", "fileName", "versionId"]
                .iter()
                .find_map(|key| data[*key].as_str())
                .filter(|s| !s.is_empty());
            write!(
                html,
                "<section><h2>{title}</h2><p>{}{}</p><form method=post action='/control'>",
                esc(&item.name),
                target.map(|v| format!(" · {}", esc(v))).unwrap_or_default()
            )?;
            if !description.is_empty() {
                write!(html, "<p>{description}</p>")?;
            }
            if operation == "mods/delete-selected" {
                let selected = api::selected_content(service, &page.root, data)?;
                write!(html, "<p>Selected files ({})</p><ul>", selected.len())?;
                for item in selected {
                    write!(
                        html,
                        "<li>{} · {}</li>",
                        esc(&item.file),
                        item.location.title()
                    )?;
                }
                html.push_str("</ul>");
            }
            if operation == "backups/delete-selected" {
                let selected = api::selected_backups(&page.root, data)?;
                write!(
                    html,
                    "<p>Selected backups ({}) · This cannot be undone.</p><ul>",
                    selected.len()
                )?;
                for item in selected {
                    write!(html, "<li>{}</li>", esc(&item.name))?;
                }
                html.push_str("</ul>");
            }
            for (key, value) in data.as_object().context("Invalid control")? {
                if key != "confirm" {
                    html.push_str(&hidden(key, value.as_str().unwrap_or("")));
                }
            }
            html.push_str(&hidden("confirm", "yes"));
            write!(
                html,
                "<footer><a href='{}'>Cancel</a><button class=danger>{action}</button></footer></form>",
                page.link(tab)
            )?;
            html.push_str("</section></main></body></html>");
            return Ok(Html(html).into_response());
        }
        if operation == "app-settings" {
            api::panel_settings(service, true, data)?;
        } else if !installing {
            api::mutate(service, &item, operation, data)?;
        }
        let mut target = format!(
            "/ui?instanceId={}&tab={}&contentType={}",
            encode(&item.id),
            encode(tab),
            encode(data["contentType"].as_str().unwrap_or("mods"))
        );
        if matches!(operation, "server/stop" | "server/kill" | "server/restart") {
            // The process supervisor handles queued commands asynchronously.
            target.push_str("&settle=true");
            if operation != "server/restart" {
                target.push_str("&stopping=true");
            }
        }
        if operation == "server/command" {
            target.push_str("&console=true#console");
        }
        if operation.starts_with("management/") {
            target.push_str("&sharing=true");
        }
        if operation == "backups/automation" {
            target.push_str("&schedule=true");
        }
        if operation == "backups/retention" {
            target.push_str("&cleanup=true");
        }
        if operation == "mods/dependencies" {
            target.push_str("&check=true");
        }
        if matches!(operation, "mods/ignore" | "mods/unignore") {
            target.push_str("&updates=true");
        }
        return Ok(Redirect::to(&target).into_response());
    }
    let paused = data["pause"] == "true";
    let mut html = head(tab == "logs" && !paused && service.hub.active(&item.id));
    page.header(&mut html)?;
    match tab {
        "players" => page.players(&mut html)?,
        "modpack" => page.modpack(&mut html, data)?,
        "app-settings" => page.preferences(&mut html)?,
        "mods" => page.mods(&mut html, data)?,
        "backups" => page.backups(&mut html, data)?,
        "settings" => page.settings(&mut html, data)?,
        "logs" => page.console(&mut html, paused)?,
        _ => page.dashboard(&mut html, data)?,
    }
    html.push_str("</div></main></body></html>");
    Ok(Html(html).into_response())
}
