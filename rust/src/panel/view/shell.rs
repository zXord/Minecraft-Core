//! The panel is rendered entirely by the Rust service. The browser handles
//! links, form controls and disclosure widgets without a client-side runtime.
use super::*;
use crate::packs::state;

const TABS: [(&str, &str, &str); 4] = [
    ("dashboard", "server", "Server"),
    ("players", "players", "Players"),
    ("mods", "box", "Content"),
    ("backups", "database", "Backups"),
];

pub(super) fn checkbox(label: &str, key: &str, on: bool) -> String {
    let checked = if on { " checked" } else { "" };
    format!(
        "<label class=check>{}<input type=checkbox name='{}' value=true{checked}>{}</label>",
        hidden(key, "false"),
        esc(key),
        esc(label)
    )
}

fn active(on: bool) -> &'static str {
    if on { " aria-current=page" } else { "" }
}

impl Page<'_> {
    pub(super) fn header(&self, html: &mut String) -> Result<()> {
        write!(
            html,
            "<header><div class=title-row><h1><button class=menu popovertarget=instances aria-label='Servers' title='Switch server'><i class='icon box'></i>Core Launcher<i class='icon down'></i></button></h1><a href='{}' class=server-settings aria-label='Server settings' title='Server settings'{}><i class='icon sliders'></i><span>{}</span></a><a class=gear aria-label='App Settings' title='App Settings' href='{}'{}><i class='icon gearwheel'></i></a></div><nav aria-label='Server tools'>",
            self.link("settings"),
            active(self.tab == "settings"),
            esc(&self.item.name),
            self.link("app-settings"),
            active(self.tab == "app-settings")
        )?;
        // Content is one destination. Managed servers open their pack summary first.
        let managed = state::active(&self.root, Kind::Server).unwrap_or(true);
        for (id, icon, title) in TABS {
            let target = if id == "mods" && managed {
                "modpack"
            } else {
                id
            };
            write!(
                html,
                "<a href='{}'{}><i class='icon {icon}'></i>{title}</a>",
                self.link(target),
                active(
                    self.tab == id
                        || self.tab == "logs" && id == "dashboard"
                        || self.tab == "modpack" && id == "mods"
                )
            )?;
        }
        html.push_str("</nav></header><aside popover id=instances><div class=side-title>Servers<button aria-label=Close popovertarget=instances>×</button></div>");
        for server in self.service.visible() {
            let status = if self.service.hub.active(&server.id) {
                "Running"
            } else {
                "Stopped"
            };
            write!(
                html,
                "<a href='/ui?instanceId={}'{}><i class='icon server'></i><b>{}</b><small>{status}</small></a>",
                encode(&server.id),
                active(server.id == self.item.id),
                esc(&server.name)
            )?;
        }
        let class = match self.tab {
            "players" => "players",
            "mods" => "mods",
            "modpack" => "modpack",
            "backups" => "backups",
            "settings" => "settings",
            "logs" => "server-log",
            "app-settings" => "prefs",
            _ => "dashboard",
        };
        write!(html, "</aside><div class='page {class}'>")?;
        Ok(())
    }

    pub(super) fn preferences(&self, html: &mut String) -> Result<()> {
        let cfg = self
            .service
            .pending_settings
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(self.service.settings()?);
        write!(
            html,
            "<section><div class=bar><h2>Host app settings</h2><a class=close href='{}' aria-label=Close>×</a></div>{}<div class=controls>{}{}{}</div><h3>System tray</h3>{}{}<footer><a href='{}'>Cancel</a><button class=primary>Save changes</button></footer></form></section>",
            self.link("dashboard"),
            self.form("app-settings"),
            select(
                "Window size",
                "windowSize",
                &[
                    ("small", "Small"),
                    ("medium", "Medium"),
                    ("large", "Large"),
                    ("custom", "Custom")
                ],
                &cfg.window_size
            ),
            field("Width", "customWidth", &cfg.custom_width.to_string()),
            field("Height", "customHeight", &cfg.custom_height.to_string()),
            checkbox("Minimize to tray", "minimizeToTray", cfg.minimize_to_tray),
            checkbox(
                "Start minimized to tray",
                "startMinimized",
                cfg.start_minimized
            ),
            self.link("dashboard")
        )?;
        Ok(())
    }

    pub(super) fn modpack(&self, html: &mut String, data: &Value) -> Result<()> {
        self.content_tabs(html, "modpack", false, true)?;
        let link = self.link("modpack");
        let history = state::history(&self.root);
        let loaded = state::read(&self.root, Kind::Server);
        html.push_str("<section>");
        match loaded {
            Ok(Some(pack)) => {
                let rt = &pack.runtime;
                let managed = pack
                    .entries
                    .values()
                    .filter(|f| !f.seed && !f.preserve)
                    .count();
                write!(
                    html,
                    "<h3>{} {}</h3><p>Minecraft {} · {} {} · Java {}</p><p>{managed} managed files · Revision {}</p>",
                    esc(pack.title()),
                    esc(pack.version()),
                    esc(&rt.minecraft_version),
                    esc(&rt.loader_family),
                    esc(&rt.loader_version),
                    rt.java_major,
                    pack.revision
                )?;
                if !pack.installed_at.is_empty() {
                    write!(html, "<p>Installed {}</p>", local_date(&pack.installed_at))?;
                }
                html.push_str("<p>Manage this modpack in the host app.</p>");
            }
            Ok(None) => {
                html.push_str("<h3>No managed modpack</h3>");
                if let Ok(rt) = control::runtime(&self.root, &self.cfg) {
                    write!(
                        html,
                        "<p>Minecraft {} · {} {} · Java {}</p>",
                        esc(&rt.minecraft_version),
                        esc(&rt.loader_family),
                        esc(&rt.loader_version),
                        rt.java_major
                    )?;
                }
                html.push_str("<p>Install a modpack in the host app.</p>");
            }
            Err(_) => {
                html.push_str("<h3>Modpack unavailable</h3><p>Check recovery in the host app.</p>")
            }
        }
        html.push_str("</section>");
        let Ok(rows) = history else {
            html.push_str("<p class=warning>Open the host app to check pack history.</p>");
            return Ok(());
        };
        if !rows.is_empty() {
            html.push_str("<section id=history><h3>Pack history</h3>");
            let page = data["page"]
                .as_str()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0)
                .min(rows.len().saturating_sub(1) / 50);
            for record in rows.iter().skip(page * 50).take(50) {
                write!(
                    html,
                    "<div class=row><strong>{}</strong><span>{} {}</span><span>{}</span><time>{}</time></div>",
                    esc(record["action"].as_str().unwrap_or_default()),
                    esc(record["title"].as_str().unwrap_or_default()),
                    esc(record["version"].as_str().unwrap_or_default()),
                    esc(record["outcome"].as_str().unwrap_or_default()),
                    local_date(record["at"].as_str().unwrap_or_default())
                )?;
            }
            if page > 0 {
                write!(
                    html,
                    "<a href='{link}&amp;section=history&amp;page={}#history'>Previous</a>",
                    page - 1
                )?;
            }
            if rows.len() > (page + 1) * 50 {
                write!(
                    html,
                    "<a href='{link}&amp;section=history&amp;page={}#history'>Next</a>",
                    page + 1
                )?;
            }
            html.push_str("</section>");
        }
        Ok(())
    }
}

fn local_date(date: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(date)
        .map(|v| {
            v.with_timezone(&chrono::Local)
                .format("%b %-d, %Y · %-I:%M %p %:z")
                .to_string()
        })
        .unwrap_or_else(|_| esc(date))
}
