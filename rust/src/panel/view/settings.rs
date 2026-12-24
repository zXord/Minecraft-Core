use super::shell::checkbox;
use super::*;
use crate::install;
use crate::properties::fields::{self, CATEGORIES};

fn editor(key: &str, value: &str) -> String {
    let label = fields::label(key);
    if key == "online-mode" {
        // A read-only field must not submit a disabled legacy setting when
        // the host saves another property from the same form.
        let state = if value.eq_ignore_ascii_case("true") {
            "On · Required for verified players"
        } else {
            "Back up this world first. Enable Online Mode in Core Launcher."
        };
        return format!("<label>{}<span>{state}</span></label>", esc(label));
    }
    let name = format!("property.{key}");
    if fields::boolean(key, value) && matches!(value, "true" | "false") {
        return checkbox(label, &name, value == "true");
    }
    let choices = fields::choices(key);
    if !choices.is_empty() && choices.contains(&value) {
        return select(
            label,
            &name,
            &choices.iter().map(|&s| (s, s)).collect::<Vec<_>>(),
            value,
        );
    }
    if let Some(range) = fields::range(key)
        && value.parse::<i32>().is_ok_and(|n| range.contains(&n))
    {
        return format!(
            "<label>{}<input name='{}' type=number min={} max={} value='{}'></label>",
            esc(label),
            esc(&name),
            range.start(),
            range.end(),
            esc(value)
        );
    }
    field(label, &name, value)
}

impl Page<'_> {
    pub(super) fn settings(&self, html: &mut String, data: &Value) -> Result<()> {
        let cfg = &self.cfg;
        let link = self.link("settings");
        html.push_str("<h2>Server settings</h2><section class=overview><h3>Server overview</h3>");
        let size = if data["measure"] == "true" {
            super::size(backup::folder_size(self.root.path())?)
        } else {
            "—".into()
        };
        let rt = control::runtime(&self.root, cfg).ok();
        let java = if let Some(rt) = &rt {
            let found = install::available_java(&self.root, rt.java_major)?.is_some();
            format!(
                "Java {}{}",
                rt.java_major,
                if found { "" } else { " missing" }
            )
        } else {
            "Unknown".into()
        };
        let path = self.root.path().to_string_lossy();
        for (label, value) in [
            ("Name", self.item.name.as_str()),
            ("Server folder", path.as_ref()),
            ("Folder size", &size),
            ("Minecraft", cfg.version.as_deref().unwrap_or("Unknown")),
            ("Loader", cfg.loader_name()),
            ("Java", &java),
        ] {
            let content = esc(value);
            write!(html, "<div class=info><span>{label}</span>")?;
            if label == "Server folder" {
                write!(html, "<code>{content}</code>")?;
            } else if label == "Folder size" {
                write!(
                    html,
                    "<b>{content} <a class=btn aria-label='Measure folder size' href='{link}&amp;measure=true'><i class='icon refresh'></i></a></b>"
                )?;
            } else {
                write!(html, "<b>{content}</b>")?;
            }
            html.push_str("</div>");
        }
        html.push_str("</section>");
        write!(
            html,
            "<section id=connection><h3>Connection and memory</h3>{}<div class=controls>{}{}{}{}{}<button>Save changes</button></div></form></section>",
            self.form("settings"),
            field("Minecraft port", "port", &cfg.port.to_string()),
            field(
                "Invite port",
                "managementPort",
                &cfg.management_port.to_string()
            ),
            field("Memory (GB)", "maxRam", &cfg.max_ram.to_string()),
            checkbox(
                "Auto-start server",
                "autoStartMinecraft",
                cfg.auto_start_minecraft
            ),
            checkbox(
                "Share invites on startup",
                "autoStartManagement",
                cfg.auto_start_management
            )
        )?;
        write!(
            html,
            "<section id=downloads><h3>Player downloads</h3>{}<div class=controls>{}<button>Save</button></div></form><p>{}</p></section>",
            self.form("settings"),
            checkbox(
                "Allow downloads from this server",
                "allowServerDownloads",
                cfg.allow_server_downloads
            ),
            if cfg.allow_server_downloads {
                "Invited players can download shared mods, shaders and resource packs here."
            } else {
                "Players need a Modrinth match or a local copy. Modpack downloads stay separate."
            }
        )?;
        let restart = &cfg.auto_restart;
        write!(
            html,
            "<section><h3>Crash recovery</h3>{}<div class=controls>{}{}{}<button>Save</button></div></form></section>",
            self.form("auto-restart"),
            checkbox("Restart automatically", "enabled", restart.enabled),
            field("Delay in seconds", "delay", &restart.delay.to_string()),
            field(
                "Maximum crashes",
                "maxCrashes",
                &restart.max_crashes.to_string()
            )
        )?;
        if let Some(rt) = rt {
            write!(
                html,
                "<section><h3>Java {}</h3>{}</section>",
                rt.java_major,
                self.button("java/ensure", "Check and install Java", false)
            )?;
        }
        self.property_editor(html, data)
    }

    fn property_editor(&self, html: &mut String, data: &Value) -> Result<()> {
        let filter = data["filter"].as_str().unwrap_or("").trim();
        let stamp = fingerprint(&self.root.child("server.properties")?)?.unwrap_or_default();
        let properties = Properties::load(&self.root)?;
        write!(
            html,
            "<section class=properties><h3>Server properties</h3><form method=get action=/ui#properties class=filter>{}{}<input type=search name=filter value='{}' placeholder='Search properties...' aria-label='Search properties'><button>Search</button></form>",
            hidden("tab", "settings"),
            hidden("instanceId", &self.item.id),
            esc(filter)
        )?;
        write!(
            html,
            "<div class=toolbar><a class=btn href='{}'>Reload</a>{}<button type=submit class=primary form=properties>Save changes</button></div>",
            self.link("settings"),
            self.form("server-properties/restore-default")
                + &hidden("stamp", &stamp)
                + "<button>Defaults</button></form>"
        )?;
        write!(
            html,
            "<form id=properties method=post action='/control'>{}{}{}{}{}",
            hidden("action", "server-properties/write"),
            hidden("instanceId", &self.item.id),
            hidden("tab", "settings"),
            hidden("csrf", &self.service.token),
            hidden("stamp", &stamp)
        )?;
        for (index, keys) in fields::rows(&properties, &filter.to_lowercase()) {
            let public = keys
                .iter()
                .filter(|k| {
                    api::public(k)
                        && !matches!(k.as_str(), "server-ip" | "server-port" | "level-name")
                })
                .collect::<Vec<_>>();
            if public.is_empty() {
                continue;
            }
            write!(
                html,
                "<details{}><summary>{}</summary><div>",
                if filter.is_empty() { "" } else { " open" },
                CATEGORIES[index].0
            )?;
            for key in public {
                if let Some(value) = properties.get(key) {
                    write!(
                        html,
                        "<div title='{}'>{}</div>",
                        esc(key),
                        editor(key, value)
                    )?;
                }
            }
            html.push_str("</div></details>");
        }
        html.push_str("</form></section>");
        Ok(())
    }
}
