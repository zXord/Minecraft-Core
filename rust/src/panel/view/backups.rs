use super::shell::checkbox;
use super::*;
use backup::Scope;

fn amount(name: &str, n: impl std::fmt::Display) -> String {
    format!("<input type=number min=1 required name='{name}' value='{n}' aria-label='{name}'>")
}
fn toggle(label: &str, value: &str, on: bool) -> String {
    format!(
        "<label class=check><input type=radio name=type value='{value}'{}>{label}</label>",
        if on { " checked" } else { "" }
    )
}

impl Page<'_> {
    pub(super) fn backups(&self, html: &mut String, data: &Value) -> Result<()> {
        let items = backup::list(&self.root)?;
        let (schedule, limits) =
            Schedule::resolve(&self.service.hub.profile, &self.root, &self.cfg)?;
        let mode = if schedule.enabled { "On" } else { "Off" };
        let editing = if data["schedule"] == "true" {
            " open"
        } else {
            ""
        };
        let reviewing = if data["cleanup"] == "true" || data["preview"] == "true" {
            " open"
        } else {
            ""
        };
        let frequencies = FREQUENCIES
            .iter()
            .map(|(n, _)| n.to_string())
            .collect::<Vec<_>>();
        let options = FREQUENCIES
            .iter()
            .enumerate()
            .map(|(i, (_, name))| (frequencies[i].as_str(), *name))
            .collect::<Vec<_>>();
        write!(
            html,
            "<section class=bar><h2>Backups</h2>{}<select name=type aria-label='Backup type'><option value=world>World only</option><option value=full>Full server</option></select><button class=primary>Back up now</button></form></section><details class=options aria-label='Backup Automation'{editing}><summary>Schedule <small>{mode}</small></summary>{}<section class=automation>",
            self.form("backups/run-now"),
            self.form("backups/automation")
        )?;
        write!(
            html,
            "<div class=bar>{}<button class=save>Save schedule</button></div>",
            checkbox("Automatic backups", "enabled", schedule.enabled)
        )?;
        let day = select(
            "Day",
            "day",
            &[
                ("0", "Sunday"),
                ("1", "Monday"),
                ("2", "Tuesday"),
                ("3", "Wednesday"),
                ("4", "Thursday"),
                ("5", "Friday"),
                ("6", "Saturday"),
            ],
            &schedule.day.to_string(),
        );
        write!(
            html,
            "<div class=schedule>{}<div>Time (24h)<div class=controls><input type=number min=0 max=23 aria-label=Hour name=hour value='{}' required>:<input type=number min=0 max=59 aria-label=Minute name=minute value='{}' required></div></div><div>Content{} {}</div>{}{}</div>{}</section></form></details>",
            select(
                "Frequency",
                "frequency",
                &options,
                &schedule.frequency.to_string()
            ),
            schedule.hour,
            schedule.minute,
            toggle("Full server", "full", schedule.scope == Scope::Full),
            toggle("World only", "world", schedule.scope == Scope::World),
            day,
            checkbox("Run on app launch", "runOnLaunch", schedule.run_on_launch),
            checkbox(
                "Only after player activity",
                "onlyAfterPlay",
                schedule.only_after_play
            )
        )?;
        write!(
            html,
            "<details class=options aria-label='Retention Policies'{reviewing}><summary>Automatic cleanup</summary><section class=retention><div class=bar><h3>Limits</h3><a href='{}&amp;preview=true#preview' title='Preview saved policy' aria-label='Preview saved policy'>Review cleanup</a></div>{}{}",
            self.link("backups"),
            self.form("backups/retention"),
            hidden("displayLimits", "true")
        )?;
        write!(
            html,
            "<div class=limits><div>{}{}{}</div><div>{}{}{}</div><div>{}{} backups</div></div>",
            checkbox("Max size", "useSize", limits.use_size),
            amount("size", limits.size),
            select(
                "",
                "tb",
                &[("false", "GB"), ("true", "TB")],
                if limits.tb { "true" } else { "false" }
            ),
            checkbox("Max age", "useAge", limits.use_age),
            amount("age", limits.age),
            select(
                "",
                "unit",
                &[("0", "Days"), ("1", "Weeks"), ("2", "Months")],
                &limits.unit.to_string()
            ),
            checkbox("Max count", "useCount", limits.use_count),
            amount("count", limits.count)
        )?;
        write!(
            html,
            "<div class=keep>Always keep the newest {} backup{}<button>Save limits</button></div></form></section></details>",
            amount("keep", limits.keep),
            if limits.keep == 1 { "" } else { "s" }
        )?;
        if data["preview"] == "true" {
            let expired = schedule
                .policy()
                .preview(&items, chrono::Local::now().timestamp_millis())?;
            write!(
                html,
                "<section id=preview><h3>Review cleanup</h3><p>{}</p>",
                esc(&limits.description())
            )?;
            if expired.is_empty() {
                html.push_str("<p>No automatic backups would be removed.</p>");
            } else {
                html.push_str("<ul>");
                for name in &expired {
                    write!(html, "<li>{}</li>", esc(name))?;
                }
                write!(
                    html,
                    "</ul>{}{}{}{}",
                    self.form("backups/apply-retention-policy"),
                    hidden("dryRun", "false"),
                    hidden("review", &api::retention_review(&items, &expired)?),
                    submit("Apply retention policy", true)
                )?;
            }
            html.push_str("</section>");
        }
        let total = items.iter().map(|b| b.size).sum::<u64>();
        let managed = crate::packs::state::active(&self.root, Kind::Server).unwrap_or(true);
        let running = self.service.hub.active(&self.item.id);
        let all = data["select"] == "all";
        if items.is_empty() {
            html.push_str("<div class=empty><h3>No backups yet</h3><p>Choose a world or the full server above.</p></div>");
            return Ok(());
        }
        html.push_str("<div class=backup-list><div class=bar><h3>Saved backups</h3>");
        {
            let select = if all {
                "Clear selection"
            } else {
                "Select all backups"
            };
            let target = if all { "none" } else { "all" };
            let actions = self.named_form("backups/delete-selected", "selected-backups");
            write!(
                html,
                "<div class=controls><a href='{}&amp;select={target}#backup-table'>{select}</a>{actions}<button class=danger>Delete selected</button></form></div>",
                self.link("backups")
            )?;
        }
        write!(
            html,
            "</div><div class=table-wrap id=backup-table><table><thead><tr><th>Name</th><th>Type</th><th>Size<small>Total: {}</small></th><th>Created</th><th>Actions</th></tr></thead><tbody>",
            size(total)
        )?;
        for (i, item) in items.into_iter().enumerate() {
            let review = hidden("review", &item.revision);
            let label = if item.scope == Scope::Full {
                "Full"
            } else {
                "World only"
            };
            let date = chrono::DateTime::from_timestamp_millis(item.timestamp)
                .map(|v| {
                    v.with_timezone(&chrono::Local)
                        .format("%b %-d, %Y · %-I:%M %p")
                        .to_string()
                })
                .unwrap_or_default();
            let kind = if item.automatic {
                "<small>Automatic</small>"
            } else {
                ""
            };
            let point = item.scope == Scope::Full && item.trigger == "pre-update";
            write!(
                html,
                "<tr><td><label class=check><input type=checkbox form=selected-backups name='pick.{i}' value='{}'{}>{}</label></td><td>{label}{kind}</td><td>{}</td><td>{date}</td><td><div class=controls>",
                esc(&item.revision),
                if all { " checked" } else { "" },
                esc(&item.name),
                size(item.size)
            )?;
            if point {
                html.push_str("<small>Restore in the host app</small>");
            } else if !running {
                let world = item.scope == Scope::World || managed;
                write!(
                    html,
                    "{}{}{}{}",
                    self.form("backups/restore"),
                    hidden("name", &item.name) + &review,
                    if world {
                        hidden("type", "world")
                    } else {
                        String::new()
                    },
                    submit(
                        if world {
                            "Restore world"
                        } else {
                            "Restore server"
                        },
                        false
                    )
                )?;
            }
            if !item.name.starts_with("restore-point-") {
                write!(
                    html,
                    "<details><summary>Rename</summary>{}{}{}</details>",
                    self.form("backups/rename"),
                    hidden("oldName", &item.name) + &review + &field("Name", "newName", &item.name),
                    submit("Rename", false)
                )?;
            }
            write!(
                html,
                "{}{}{}</div></td></tr>",
                self.form("backups/delete"),
                hidden("name", &item.name) + &review,
                submit("Delete", true)
            )?;
        }
        html.push_str("</tbody></table></div></div>");
        Ok(())
    }
}
