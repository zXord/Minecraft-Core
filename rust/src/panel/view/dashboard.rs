use super::*;

fn disabled(blocked: bool) -> &'static str {
    if blocked { " disabled" } else { "" }
}
fn indicator(running: bool, label: &str) -> String {
    format!(
        "<span class=status><b class='{}'>{}</b></span>",
        if running { "up" } else { "down" },
        esc(label)
    )
}

impl Page<'_> {
    /// Refresh only the game controls during a transition so the command
    /// field and other open sections keep their state.
    pub(super) fn game_controls(&self, settle: bool) -> Result<Response> {
        use crate::process::State;
        let snapshot = self
            .service
            .hub
            .process(&self.item.id)
            .map(|p| p.snapshot())
            .unwrap_or_default();
        let state = snapshot.state;
        let running = state.active();
        let pending = matches!(state, State::Starting | State::Stopping | State::Restarting);
        let refresh = if pending || settle {
            format!(
                "<meta http-equiv=refresh content='1;url=/ui/game?instanceId={}'>",
                encode(&self.item.id)
            )
        } else {
            String::new()
        };
        let mut doc = format!(
            "<!doctype html><html lang=en><head><meta charset=utf-8><base target=_top>{refresh}<title>Minecraft Server</title><style>{}</style></head><body class=control-panel>",
            include_str!("../panel.css")
        );
        let html = &mut doc;
        html.push_str("<section class=game aria-label='Minecraft Server'>");
        if snapshot.shutdown_failed {
            write!(
                html,
                "<h4 class=stop-error><span class=off role=alert>Changes may not have saved</span><a href='{}'>View log</a></h4>",
                self.link("logs")
            )?;
        } else if let Some(failure) = &snapshot.server_failure {
            write!(
                html,
                "<h4 class=stop-error><span class=off role=alert>{}</span><a href='{}'>View log</a></h4><p class=warning>{} {}</p>",
                esc(failure.title()),
                self.link("logs"),
                esc(&failure.reason),
                esc(failure.hint)
            )?;
        } else {
            let version = self.cfg.version.as_deref().unwrap_or("Server");
            write!(
                html,
                "<h4>Minecraft {}{}</h4>",
                esc(version),
                indicator(running, state.label())
            )?;
        }
        html.push_str("<div class=commands>");
        if running {
            write!(
                html,
                "{}<button class=stop{}>{}</button></form>",
                self.form("server/stop"),
                disabled(state == State::Stopping),
                if state == State::Stopping {
                    "Stopping…"
                } else {
                    "Stop server"
                }
            )?;
            if state == State::Running {
                write!(
                    html,
                    "{}<button>Restart</button></form>",
                    self.form("server/restart")
                )?;
            }
        } else {
            let accepted = crate::install::eula_accepted(&self.root)?;
            write!(
                html,
                "{}<button class=start name=action value='server/start'{}>Start server</button></form>",
                self.form(""),
                disabled(!accepted)
            )?;
        }
        html.push_str("</div></section></body></html>");
        let mut response = Html(doc).into_response();
        response.extensions_mut().insert(GameControls);
        Ok(response)
    }
    pub(super) fn dashboard(&self, html: &mut String, data: &Value) -> Result<()> {
        let live = api::status(self.service, &self.item.id);
        let running = live["isRunning"] == true && data["stopping"] != "true";
        let hosting = live["managementRunning"] == true;
        let cfg = &self.cfg;
        write!(
            html,
            "<section class=control-panel aria-label='Server Dashboard'><div class=bar><span>Server · Port {}</span><h2>{}</h2></div>",
            cfg.port,
            esc(&self.item.name)
        )?;
        if !running && !crate::install::eula_accepted(&self.root)? {
            html.push_str("<p class=warning>Accept the Minecraft EULA in the host app to start this server.</p>");
        }
        let settling = if data["settle"] == "true" {
            "&amp;settle=true"
        } else {
            ""
        };
        write!(
            html,
            "<iframe class=game-controls title='Minecraft Server' src='/ui/game?instanceId={}{settling}'></iframe>",
            encode(&self.item.id)
        )?;
        write!(
            html,
            "<details class=management aria-label='Invite sharing'{}><summary>Invite sharing{}</summary><div class=commands><span>Port {}</span>{}",
            if data["sharing"] == "true" {
                " open"
            } else {
                ""
            },
            indicator(hosting, if hosting { "On" } else { "Off" }),
            cfg.management_port,
            if hosting {
                self.form("management/stop") + "<button class=stop>Stop sharing</button></form>"
            } else {
                self.button("management/start", "Start sharing", false)
            }
        )?;
        html.push_str("</div>");
        if hosting {
            write!(
                html,
                "<p>Connected clients: {}</p>",
                live["connectedClients"]
            )?;
        }
        // Pairing secrets and invite creation belong to the host desktop.
        html.push_str("<div class=invite-help>Copy invite links in the host app.</div><details><summary>Custom address</summary>");
        write!(
            html,
            "<div class=invite>{}<label>Host name<input name=host placeholder='mc.example.com' value='{}' maxlength=253></label><button class=save>Save</button></form></div></details></details>",
            self.form("management/set-external-host"),
            esc(&cfg.management_invite_host)
        )?;
        html.push_str("<section class=maintenance><details><summary>Server maintenance</summary>");
        if let Ok(rt) = control::runtime(&self.root, cfg) {
            write!(
                html,
                "<div class=row><span>Minecraft {} · {} {}</span><span>Java {}</span>{}</div>",
                esc(&rt.minecraft_version),
                esc(&rt.loader_family),
                esc(&rt.loader_version),
                rt.java_major,
                self.button("java/ensure", "Check and install Java", false)
            )?;
        } else {
            html.push_str("<p>Installed runtime unavailable</p>");
        }
        if running {
            write!(
                html,
                "{}<button class=kill>Force stop</button></form>",
                self.form("server/kill")
            )?;
        }
        html.push_str("</details></section>");
        if running {
            write!(
                html,
                "<section class=online><strong>Online players ({})</strong>",
                live["playerCount"]
            )?;
            if let Some(players) = live["players"].as_array()
                && !players.is_empty()
            {
                use crate::players::{PlayerAction, actions};
                let lists = [List::Operators, List::Whitelist, List::Banned]
                    .map(|kind| kind.read(&self.root));
                let [ops, whitelist, bans] = lists;
                let (ops, whitelist, bans) = (ops?, whitelist?, bans?);
                for who in players.iter().filter_map(Value::as_str) {
                    let present = |entries: &[Value]| {
                        entries.iter().any(|entry| {
                            List::Operators
                                .entry(entry)
                                .is_some_and(|name| name.eq_ignore_ascii_case(who))
                        })
                    };
                    write!(
                        html,
                        "<details class=player><summary>{}</summary><div>",
                        esc(who)
                    )?;
                    for (label, action) in
                        actions(present(&ops), present(&whitelist), present(&bans))
                    {
                        let form = match action {
                            PlayerAction::Kick => self.form("players/kick") + &hidden("name", who),
                            PlayerAction::Change(kind, add) => {
                                self.form(if add { "players/add" } else { "players/remove" })
                                    + &hidden("listName", kind.file())
                                    + &hidden(
                                        if kind == List::Addresses {
                                            "ip"
                                        } else {
                                            "name"
                                        },
                                        who,
                                    )
                            }
                        };
                        write!(html, "{form}<button>{label}</button></form>")?;
                    }
                    html.push_str("</div></details>");
                }
            }
            html.push_str("</section>");
        }

        let size = if running { "live" } else { "history" };
        let open = if data["console"] == "true" {
            " open"
        } else {
            ""
        };
        write!(
            html,
            "</section><details class=console id=console{open}><summary>Console</summary><iframe class={size} loading=lazy title='Server metrics and console' src='/ui/live?instanceId={}'></iframe>",
            encode(&self.item.id)
        )?;
        if running {
            write!(
                html,
                "{}<input aria-label=Command name=command placeholder='Enter server command' required><button class=primary>Send</button></form>",
                self.form("server/command")
            )?;
        }
        write!(
            html,
            "<a class=log-link href='{}'>Open server log</a></details>",
            self.link("logs")
        )?;
        Ok(())
    }

    pub(super) fn console(&self, html: &mut String, paused: bool) -> Result<()> {
        let snap = self
            .service
            .hub
            .process(&self.item.id)
            .map(|p| p.snapshot())
            .unwrap_or_default();
        write!(
            html,
            "<section class=console><div class=bar><h2>Server log</h2><div class=controls><a href='{}&amp;console=true#console'>Back to console</a>",
            self.link("dashboard")
        )?;
        if snap.state.active() {
            let (param, label) = if paused {
                ("", "Resume live log")
            } else {
                ("&amp;pause=true", "Pause")
            };
            write!(
                html,
                "<a class=btn href='{}{param}'>{label}</a>",
                self.link("logs")
            )?;
        }
        html.push_str("</div></div>");
        if snap.shutdown_failed {
            write!(
                html,
                "<p class=warning>{}</p>",
                esc(crate::process::STOP_ERROR)
            )?;
        } else if let Some(failure) = &snap.server_failure {
            write!(html, "<p class=warning>{}</p>", esc(&failure.summary()))?;
        }
        if snap.lines.is_empty() {
            html.push_str("<p>No console output yet.</p>");
        } else {
            html.push_str("<pre><span>");
            for line in snap.lines.iter().skip(snap.lines.len().saturating_sub(800)) {
                writeln!(html, "{}", esc(line))?;
            }
            html.push_str("</span></pre>");
        }
        html.push_str("</section>");
        Ok(())
    }

    pub(super) fn players(&self, html: &mut String) -> Result<()> {
        html.push_str("<h2>Players</h2>");
        for (kind, label) in [
            (List::Whitelist, "Whitelist"),
            (List::Operators, "Operators"),
            (List::Banned, "Banned Players"),
            (List::Addresses, "IP Bans"),
        ] {
            let list = kind.file().trim_end_matches(".json");
            let key = if kind == List::Addresses {
                "ip"
            } else {
                "name"
            };
            let placeholder = if key == "ip" {
                "IP address"
            } else {
                "Username"
            };
            let entries = kind.read(&self.root)?;
            write!(
                html,
                "<section id='{list}'><h3>{label}<small>{}</small></h3>{}{}<input name='{key}' aria-label='{label}' placeholder='{placeholder}' required><button aria-label='Add to {label}'>+</button>",
                entries.len(),
                self.form("players/add"),
                hidden("listName", list)
            )?;
            if matches!(kind, List::Banned | List::Addresses) {
                html.push_str("<label class=reason><input placeholder='Reason (optional)' name=reason aria-label='Reason'></label>");
            }
            html.push_str("</form>");
            for entry in entries {
                let who = kind.entry(&entry).unwrap_or_default();
                let reason = entry["reason"].as_str().unwrap_or("");
                let label = if kind == List::Addresses {
                    format!(
                        "<br><em>Player: {}</em>",
                        esc(crate::players::address_player(&entry).unwrap_or("Unknown"))
                    )
                } else {
                    String::new()
                };
                write!(
                    html,
                    "<div class=row title='{}'><span>{}{label}</span>{}{}{}<button aria-label='Remove {}'>×</button></form></div>",
                    esc(reason),
                    esc(who),
                    self.form("players/remove"),
                    hidden("listName", list),
                    hidden(key, who),
                    esc(who)
                )?;
            }
            html.push_str("</section>");
        }
        Ok(())
    }
}
