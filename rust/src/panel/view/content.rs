use super::*;

const LOCATIONS: [(&str, &str); 4] = [
    ("server-only", "Server Only"),
    ("client-only", "Client Only"),
    ("both", "Client & Server"),
    ("unassigned", "Select location"),
];

fn tab(yes: bool) -> &'static str {
    if yes { " aria-current=page" } else { "" }
}

fn content_type(location: Location) -> &'static str {
    match location {
        Location::Mods => "mods",
        Location::Shared => "client",
        Location::Unassigned => "unassigned",
        Location::Resources => "resourcepacks",
        Location::Shaders => "shaders",
    }
}

#[cfg(test)]
#[test]
#[ignore = "Real catalog and files, isolated server, no browser listener"]
fn panel_linked_update_keeps_filtered_peers_and_requires_confirmation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let root = base.dir("server")?;
    Server {
        version: Some("26.1.2".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.19.3".into()),
        ..Default::default()
    }
    .save(&root)?;
    let item = Instance::new(Kind::Server, "Host", root.path())?;
    let service = Service {
        hub: Hub::new(&base.dir("profile")?, std::slice::from_ref(&item))?,
        cfg: Config::default(),
        token: String::new(),
        digest: [0; 32],
        failed: Default::default(),
        job: Job::default(),
        active: Default::default(),
        pending_settings: Default::default(),
    };
    let offers = mods::fixtures::seed_linked_updates(&root, &service.hub.web)?;
    let page = Page {
        service: &service,
        item: &item,
        cfg: Server::load(&root)?,
        root,
        tab: "mods",
    };
    let mut html = String::new();
    page.mods(
        &mut html,
        &json!({"updates":"true", "filter":offers[0].0.name}),
    )?;
    let fields = |html: &str| -> Result<Value> {
        let form = html
            .split("<form")
            .filter_map(|piece| piece.split_once("</form>"))
            .map(|(form, _)| form)
            .find(|form| form.contains("name='linked'"))
            .context("No linked update form")?;
        let mut data = json!({});
        for input in form.split("<input type=hidden name='").skip(1) {
            let (name, value) = input.split_once("' value='").context("Missing input")?;
            data[name] = json!(value.split_once('\'').context("Missing value")?.0);
        }
        Ok(data)
    };
    let data = fields(&html)?;
    ensure!(api::selected_content(&service, &page.root, &data)?.len() == 2);
    let review = page.install(&data)?.context("No review")?;
    ensure!(review.contains("Update together") && review.contains("Linked updates"));
    let mut confirm = fields(&review)?;
    ensure!(api::selected_content(&service, &page.root, &confirm)?.len() == 2);
    let mut stale = confirm.clone();
    stale["pick.1"] = json!("changed");
    stale["confirm"] = json!("yes");
    ensure!(page.install(&stale).is_err());
    let store = Store::new(&page.root, Kind::Server);
    let before = store.list(Location::Shared, &service.job)?;
    ensure!(
        offers
            .iter()
            .all(|(m, _)| before.iter().any(|i| mods::rows::same(i, m)))
    );
    confirm["confirm"] = json!("yes");
    ensure!(page.install(&confirm)?.is_none());
    let after = store.list(Location::Shared, &service.job)?;
    ensure!(
        after.len() == 5
            && offers
                .iter()
                .all(|(_, r)| after.iter().any(|i| i.version_id == r.id))
    );
    Ok(())
}

impl Page<'_> {
    pub(super) fn content_tabs(
        &self,
        html: &mut String,
        kind: &str,
        find: bool,
        has_pack: bool,
    ) -> Result<()> {
        use crate::packs::state;
        let has_history = self.root.child(state::HISTORY)?.try_exists()?
            || self.root.child(state::AUDIT_DIRECTORY)?.try_exists()?;
        html.push_str("<nav class=content-tabs aria-label='Content'>");
        if has_pack || has_history {
            write!(
                html,
                "<a href='{}'{}><i class='icon box'></i>Modpack</a>",
                self.link("modpack"),
                tab(kind == "modpack")
            )?;
        }
        let link = self.link("mods");
        for (name, icon, loc) in [
            ("Mods", "blocks", Location::Mods),
            ("Shaders", "sparkles", Location::Shaders),
            ("Resource Packs", "palette", Location::Resources),
        ] {
            write!(
                html,
                "<a href='{link}&amp;contentType={}&amp;find={find}'{}><i class='icon {icon}'></i>{name}</a>",
                content_type(loc),
                tab(kind == loc.kind())
            )?;
        }
        html.push_str("</nav>");
        Ok(())
    }

    pub(super) fn mods(&self, html: &mut String, data: &Value) -> Result<()> {
        let location = api::location(data)?;
        let kind = location.kind();
        let title = if kind == "mod" {
            "Mods"
        } else {
            location.title()
        };
        let category = if data["contentType"] == "both" {
            "both"
        } else {
            content_type(location)
        };
        let query = data["query"].as_str().unwrap_or("").trim();
        let find = data["find"] == "true" || !query.is_empty() || data["projectId"].is_string();
        let has_pack = crate::packs::state::active(&self.root, Kind::Server)?;
        let managed = has_pack && kind == "mod";
        let link = self.link("mods");
        self.content_tabs(html, kind, find, has_pack)?;
        let items = api::content_items(self.service, &self.root, location)?;
        let mut rows = mods::rows::library(&items);
        if !find && rows.is_empty() {
            let lower = title.to_lowercase();
            if managed {
                write!(
                    html,
                    "<div class=empty><h3>No {lower} installed</h3><p>The modpack manages this library.</p><a href='{}'>View modpack</a><a href='{link}&amp;contentType={category}&amp;find=true'>Browse Modrinth</a></div>",
                    self.link("modpack")
                )?;
            } else {
                write!(
                    html,
                    "<div class=empty><h3>No {lower} installed</h3><a class=btn href='{link}&amp;contentType={category}&amp;find=true'>Find {title} on Modrinth</a></div>"
                )?;
            }
            return Ok(());
        }
        write!(
            html,
            "<nav class=content-tabs aria-label='Library'><a href='{link}&amp;contentType={category}'{}>Installed {title} <span>({})</span></a><a href='{link}&amp;contentType={category}&amp;find=true'{}>Find {title}</a></nav>",
            tab(!find),
            rows.len(),
            tab(find)
        )?;
        if managed {
            html.push_str("<p>The modpack manages these files.</p>");
        }
        if find {
            return self.catalog(html, data, managed, location, category, &items);
        }
        if !has_pack && !self.cfg.allow_server_downloads {
            let missing = mods::unmatched_shared_file_indices(&items)
                .map(|i| &items[i].file)
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                write!(
                    html,
                    "<section><strong>{}</strong><p>Players need local copies or direct downloads.</p><details><summary>View files</summary><ul>",
                    mods::shared_file_warning(missing.len())
                )?;
                for name in &missing {
                    write!(html, "<li>{}</li>", esc(name))?;
                }
                write!(
                    html,
                    "</ul></details><a class=btn href='{}#downloads'>Player downloads</a></section>",
                    self.link("settings")
                )?;
            }
        }
        let filter = data["filter"].as_str().unwrap_or("");
        let base = hidden("tab", "mods")
            + &hidden("instanceId", &self.item.id)
            + &hidden("contentType", category);
        let can_update = !managed
            && items
                .iter()
                .any(|item| !item.managed && !item.project_id.is_empty());
        let can_check = kind == "mod" && items.iter().any(|item| item.enabled);
        let many = rows.len() > 5 || !filter.is_empty();
        if many || can_update || can_check {
            write!(html, "<form class=toolbar method=get action=/ui>{base}")?;
            if many {
                write!(
                    html,
                    "<input type=search name=filter value='{}' aria-label='Filter installed' placeholder='Search {}' accesskey='/'><button>Search</button>",
                    esc(filter),
                    title.to_lowercase()
                )?;
            }
            if can_update {
                html.push_str("<button name=updates value=true>Check for updates</button>");
            }
            if can_check {
                html.push_str("<button name=check value=true>Check compatibility</button>");
            }
            html.push_str("</form>");
        }
        if kind == "mod" && data["check"] == "true" {
            self.compatibility(html, !managed && !self.service.hub.active(&self.item.id))?;
        }
        let active = self.service.hub.active(&self.item.id);
        let ignored = mods::ignored(&self.root)?;
        let updates = if !managed && data["updates"] == "true" {
            let found = self.updates(&items)?;
            if found.is_empty() {
                html.push_str(if can_update {
                    "<p class=toolbar>No updates for matched files.</p>"
                } else {
                    "<p class=toolbar>Match files in the host app to check for updates.</p>"
                });
            } else {
                write!(
                    html,
                    "{}{}<button class=primary>Update All ({})</button></form>",
                    self.named_form("mods/update-all", "update-all"),
                    hidden("contentType", category),
                    found.len()
                )?;
            }
            found
        } else {
            Vec::new()
        };
        let linked = mods::rows::linked_groups(&self.service.hub.web, &items, &updates);
        let duplicates = mods::duplicates(&items);
        // Collect peers before the search filter hides any of them. Only
        // these rows need fresh catalog histories during review and submit.
        let mut peers = BTreeMap::<usize, String>::new();
        for (n, row) in rows.iter().enumerate() {
            if let Some(&group) = linked.get(&row.key) {
                peers
                    .entry(group)
                    .or_default()
                    .push_str(&hidden(&format!("pick.{n}"), &row.review(&items)?));
            }
        }
        let all = data["select"] == "all";
        let next = if all { "none" } else { "all" };
        let pick = if all { "Clear selection" } else { "Select all" };
        let href = format!(
            "{link}&amp;contentType={category}&amp;filter={}&amp;select={next}#installed",
            encode(filter)
        );
        let filter = filter.to_lowercase();
        rows.retain(|r| {
            let item = &items[r.index];
            item.name.to_lowercase().contains(&filter) || item.file.to_lowercase().contains(&filter)
        });
        if !managed && !rows.is_empty() {
            write!(
                html,
                "{}{}<button name=action value='mods/delete-selected' class=danger>Delete Selected</button><button name=action value='mods/disable-selected' class=turn-off>Disable Selected</button><button name=action value='mods/enable-selected' class=turn-on>Enable Selected</button></form>",
                self.named_form("", "bulk-mods"),
                hidden("contentType", category)
            )?;
        }
        let categories = mods::categories(&self.service.hub.profile)?;
        let label = match kind {
            "mod" => "Mod",
            "shader" => "Shader",
            _ => "Resource Pack",
        };
        let select_all = if !managed && !rows.is_empty() {
            format!(
                "<a href='{href}' aria-label='{pick}' title='{pick}'>{}</a> ",
                if all { "☑" } else { "☐" }
            )
        } else {
            String::new()
        };
        let mut fill = String::new();
        if kind == "mod" && !managed {
            let suggestions = rows
                .iter()
                .filter(|r| r.category == 3 && items[r.index].info.suggested_location.is_some())
                .collect::<Vec<_>>();
            if !suggestions.is_empty() && !active {
                fill.push_str(&self.form("mods/fill-empty"));
                for (n, row) in suggestions.iter().enumerate() {
                    fill.push_str(&hidden(&format!("pick.{n}"), &row.review(&items)?));
                }
                write!(
                    fill,
                    "<button>Fill Empty ({})</button></form>",
                    suggestions.len()
                )?;
            }
        }
        write!(
            html,
            "<div class=table-wrap id=installed><table><thead><tr><th>{select_all}{label} Name</th><th>Location{fill}</th><th>Current</th><th>Status</th><th>Update</th><th>Actions</th></tr></thead><tbody>"
        )?;
        if rows.is_empty() {
            write!(
                html,
                "<tr><td colspan=6>No matching files. <a href='{link}&amp;contentType={category}'>Clear search</a></td></tr>"
            )?;
        }
        let split = if kind == "mod" {
            rows.partition_point(|r| items[r.index].enabled)
        } else {
            rows.len()
        };
        for (index, row) in rows.iter().enumerate() {
            if index == split {
                write!(
                    html,
                    "</tbody><tbody aria-label='Disabled mods'><tr><td colspan=6><strong>Disabled mods ({})</strong></td></tr>",
                    rows.len() - split
                )?;
            }
            let item = &items[row.index];
            let category = if row.category == 2 {
                "both"
            } else {
                content_type(item.location)
            };
            let editable = !managed
                && (!active
                    || row
                        .members
                        .iter()
                        .all(|&i| items[i].location != Location::Mods));
            let review = row.review(&items)?;
            let fields = hidden("fileName", &item.file)
                + &hidden("contentType", category)
                + &hidden("sha256", &item.sha256)
                + &hidden("enabled", &item.enabled.to_string());
            let (status, c) = if item.enabled {
                ("Enabled", "on")
            } else {
                ("Disabled", "off")
            };
            let name = item
                .name
                .strip_suffix(".jar")
                .or_else(|| item.name.strip_suffix(".zip"))
                .unwrap_or(&item.name);
            write!(html, "<tr><td title='{}'>", esc(&item.file))?;
            if editable {
                write!(
                    html,
                    "<input form=bulk-mods type=checkbox name='pick.{index}' value='{review}' aria-label='Select {}' class='pick-{c}'{}> ",
                    esc(&item.file),
                    if all { " checked" } else { "" }
                )?;
            }
            write!(html, "<strong>{}</strong></td><td>", esc(name))?;
            if kind == "mod" {
                let location = row.category;
                if !managed && !active && item.enabled {
                    write!(
                        html,
                        "{}{}{}<button>Move</button></form>",
                        self.form("mods/move-file"),
                        fields,
                        select("", "newCategory", &LOCATIONS, LOCATIONS[location].0)
                    )?;
                } else {
                    html.push_str(&esc(LOCATIONS[location].1));
                }
                if matches!(location, 1 | 2) && item.enabled {
                    write!(
                        html,
                        "{}{}{}<button>Save</button></form>",
                        self.form("mods/categories"),
                        fields,
                        super::shell::checkbox(
                            "required",
                            "required",
                            categories.get(&item.file).copied().unwrap_or(true)
                        )
                    )?;
                }
            } else {
                html.push_str("Client Only");
                if editable && item.enabled {
                    write!(
                        html,
                        "{}{}{}<button>Save</button></form>",
                        self.form("mods/categories"),
                        fields,
                        super::shell::checkbox(
                            "Required download",
                            "required",
                            item.installation.required_asset
                        )
                    )?;
                }
            }
            let version = if item.version.is_empty() && item.project_id.is_empty() {
                "Unmatched"
            } else if item.version.is_empty() {
                "Unknown"
            } else {
                &item.version
            };
            write!(
                html,
                "</td><td>{}</td><td><span class='{c}'>{status}</span></td><td>",
                esc(version)
            )?;
            let selection = hidden("contentType", category) + &hidden("pick.0", &review);
            if row
                .members
                .iter()
                .any(|index| duplicates.contains_key(index))
            {
                html.push_str(
                    "<span class=warning>Duplicate · Choose a copy in Core Launcher</span>",
                );
            } else if let Some((_, release)) =
                updates.iter().find(|(v, _)| mods::rows::same(v, item))
            {
                let version = hidden("versionId", &release.id);
                if editable {
                    let enable = !item.enabled && item.location.kind() == "mod";
                    let (action, label, anchor) = if let Some(group) = linked.get(&row.key) {
                        (
                            "mods/update-all",
                            "Update together",
                            hidden("linked", &review) + &peers[group],
                        )
                    } else if enable {
                        ("mods/enable-and-update", "Enable and update", String::new())
                    } else {
                        ("mods/install", "Update", String::new())
                    };
                    write!(
                        html,
                        "{}{anchor}{}{}<button class=primary>{label} {}</button></form>",
                        self.form(action),
                        hidden("contentType", category),
                        version,
                        esc(&release.number)
                    )?;
                } else {
                    write!(html, "<span>{}</span>", esc(&release.number))?;
                }
                write!(
                    html,
                    "{}{}{}<button>Ignore this version</button></form>",
                    self.form("mods/ignore"),
                    selection,
                    version
                )?;
            } else if !managed && ignored.contains_key(&item.file) {
                write!(
                    html,
                    "{}{}<button>Unignore</button></form>",
                    self.form("mods/unignore"),
                    selection
                )?;
            }
            if !item.project_id.is_empty() {
                write!(
                    html,
                    "<a href='{link}&amp;contentType={category}&amp;projectId={}'>Versions</a>",
                    encode(&item.project_id)
                )?;
            }
            html.push_str("</td><td>");
            if editable {
                write!(
                    html,
                    "{}{}{}{}{}{}",
                    self.form(if item.enabled {
                        "mods/disable-selected"
                    } else {
                        "mods/enable-selected"
                    }),
                    selection,
                    submit(if item.enabled { "Disable" } else { "Enable" }, false),
                    self.form("mods/delete-selected"),
                    selection,
                    submit("Delete", true)
                )?;
            }
            html.push_str("</td></tr>");
        }
        html.push_str("</tbody></table></div>");
        Ok(())
    }

    fn compatibility(&self, html: &mut String, writable: bool) -> Result<()> {
        let report = mods::dependencies::Report::inspect(
            &self.root,
            &self.service.hub.web,
            &self.service.job,
        )?;
        if report.checked == 0 {
            html.push_str("<p>No enabled mods with project information found</p>");
            return Ok(());
        }
        write!(
            html,
            "<section class=compatibility><a class=close href='{}' aria-label='Close compatibility results'>×</a><h3>Compatibility Check Results</h3><p><strong>{}</strong> mods checked &nbsp; <strong>{}</strong> issues found &nbsp; <strong>{}</strong> mods affected</p>",
            self.link("mods"),
            report.checked,
            report.count,
            report.affected
        )?;
        let review = report.review()?;
        let download = |group: &str, label: &str| {
            if writable {
                self.form("mods/dependencies")
                    + &hidden("review", &review)
                    + &hidden("group", group)
                    + &submit(label, false)
            } else {
                format!("<button disabled>{}</button>", esc(label))
            }
        };
        let missing = report
            .groups
            .iter()
            .filter(|g| g.download.is_some())
            .count();
        if missing > 1 {
            html.push_str(&download(
                "all",
                &format!("📦 Download All Dependencies ({missing})"),
            ));
        }
        if report.groups.is_empty() {
            html.push_str("<p class=on>All checked mods are compatible.</p>");
        }
        for (i, issue) in report.groups.iter().enumerate() {
            write!(
                html,
                "<article><strong>{}</strong> {} ",
                issue.problem.label(),
                esc(&issue.name)
            )?;
            if issue.download.is_some() {
                html.push_str(&download(&i.to_string(), "Download"));
            } else if !issue.versions.is_empty() {
                write!(html, "({})", esc(&issue.versions))?;
            }
            write!(
                html,
                "<p>Required by: {}</p><em>{}</em></article>",
                esc(&issue.affected.join(", ")),
                esc(&issue.message)
            )?;
        }
        html.push_str("</section>");
        Ok(())
    }

    fn updates(&self, items: &[mods::Item]) -> Result<Vec<(mods::Item, catalog::Release)>> {
        if !items.iter().any(|m| !m.managed && !m.project_id.is_empty()) {
            return Ok(vec![]);
        }
        let rt = control::runtime(&self.root, &self.cfg)?;
        mods::updates_for(
            &self.root,
            &self.service.hub.web,
            items,
            &rt.minecraft_version,
            &rt.loader_family,
            Some(&rt),
            &self.service.job,
        )
        .map(|check| check.offers)
    }

    fn propose_all(&self, data: &Value) -> Result<(mods::Request, mods::Proposal)> {
        api::check_revision(data, &self.cfg)?;
        let linked = data.get("linked").is_some();
        let items = if linked {
            api::selected_content(self.service, &self.root, data)?
        } else {
            api::content_items(self.service, &self.root, api::location(data)?)?
        };
        let mut updates = self.updates(&items)?;
        if linked {
            updates = mods::rows::review_linked(
                &self.service.hub.web,
                &items,
                &updates,
                api::text(data, "linked")?,
                api::text(data, "versionId")?,
            )?;
            ensure!(
                updates.len() == mods::rows::group(&items).len(),
                "Linked updates changed. Check for updates again."
            );
        }
        let rt = control::runtime(&self.root, &self.cfg)?;
        let requests =
            mods::rows::update_requests(&items, &updates, &rt.minecraft_version, &rt.loader_family);
        let first = requests.first().context("No updates available")?;
        let plan = Store::new(&self.root, Kind::Server).propose_updates(
            &self.service.hub.web,
            &requests,
            &self.service.job,
        )?;
        ensure!(
            !plan.conflicts.is_empty()
                || updates
                    .iter()
                    .zip(&requests)
                    .all(|((item, _), request)| plan.covers_update(item, request)),
            "The mod list changed. Check for updates again."
        );
        Ok((first.clone(), plan))
    }

    /// The same Rust plan drives the desktop and panel. Resolve it again on
    /// submission so optional changes or a different file require fresh consent.
    pub(super) fn install(&self, data: &Value) -> Result<Option<String>> {
        let action = api::text(data, "action")?;
        let all = action == "mods/update-all";
        let enable = action == "mods/enable-and-update";
        let (request, plan) = if all {
            self.propose_all(data)?
        } else {
            api::install_proposal(self.service, &self.root, data)?
        };
        let review = api::install_review(action, &request, &plan)?;
        let active = self.service.hub.active(&self.item.id)
            && plan.groups.iter().any(|g| g.location == Location::Mods);
        if data["confirm"] == "yes"
            && data["review"] == review
            && plan.conflicts.is_empty()
            && !active
        {
            ensure!(
                self.service.cfg.visible(self.item)
                    && self.service.hub.find(&self.item.id)?.path == self.item.path,
                "Server is no longer shared"
            );
            let cfg = Server::load(&self.root)?;
            api::check_revision(data, &cfg)?;
            let store = Store::new(&self.root, Kind::Server);
            if enable {
                store.enable_and_update(&self.service.hub.web, &plan, &self.service.job)?;
            } else {
                store.apply(&self.service.hub.web, &plan, &self.service.job)?;
            }
            return Ok(None);
        }
        let mut html = head(false);
        self.header(&mut html)?;
        let linked = data["linked"].as_str().filter(|_| all);
        let title = if linked.is_some() {
            "Linked updates".into()
        } else if all {
            "Update All".into()
        } else {
            format!(
                "{} · {}",
                esc(&request.release.name),
                esc(&request.release.number)
            )
        };
        let heading = if enable {
            "Enable and update"
        } else {
            "Confirm installation"
        };
        write!(
            html,
            "<section class='catalog install-review'><h2>{heading}</h2><h3>{title}</h3><p>{} · Minecraft {} · {}</p>{}{}{}{}",
            esc(&self.item.name),
            esc(&request.mc),
            esc(&request.loader),
            self.form(action),
            hidden("versionId", &request.release.id),
            hidden(
                "contentType",
                data["contentType"].as_str().unwrap_or("mods")
            ),
            hidden("review", &review)
        )?;
        if let Some(token) = linked {
            html.push_str(&hidden("linked", token));
            for (name, value) in data.as_object().context("Invalid selection")? {
                if name.starts_with("pick.") {
                    html.push_str(&hidden(name, value.as_str().context("Invalid row")?));
                }
            }
            html.push_str("<p>These mods need the same library. Review the changes together.</p>");
        }
        if data["confirm"] == "yes" && data["review"] != review {
            html.push_str("<p class=warning>The file list changed. Check the updated list before installing.</p>");
        }
        for group in &plan.groups {
            write!(html, "<h4>{}</h4>", group.location.title())?;
            if let Some(old) = &group.replace {
                write!(html, "<p>Replaces {}</p>", esc(&old.file))?;
            }
            for (i, item) in group.files.iter().enumerate() {
                if i == 1 {
                    html.push_str("<h4>Required dependencies</h4>");
                }
                if let Some(old) = plan.dependency_replacement(group.location, &item.project) {
                    let change = if old.enabled {
                        "Update"
                    } else {
                        "Update and enable"
                    };
                    write!(
                        html,
                        "<p class=warning>{change} {} ({} → {})</p>",
                        esc(&old.file),
                        esc(&old.version),
                        esc(&item.number)
                    )?;
                }
                write!(
                    html,
                    "<div class=row><span>{}</span><small>{}</small></div>",
                    esc(&item.file),
                    esc(&item.number)
                )?;
            }
        }
        for conflict in &plan.conflicts {
            write!(html, "<p class=warning>{}</p>", esc(conflict))?;
        }
        if !plan.optional.is_empty() {
            html.push_str("<h4>Optional Updates</h4>");
            for dep in &plan.optional {
                let Some(label) = dep
                    .file_name
                    .as_ref()
                    .or(dep.project_id.as_ref())
                    .or(dep.version_id.as_ref())
                else {
                    continue;
                };
                let key = api::optional_key(dep);
                html.push_str(&super::shell::checkbox(
                    label,
                    &key,
                    request
                        .optional
                        .iter()
                        .any(|item| api::optional_key(item) == key),
                ));
            }
            html.push_str("<button>Review changes</button>");
        }
        if active {
            html.push_str(
                "<p class=warning>Stop the running instance before changing these files.</p>",
            );
        }
        write!(html, "<footer><a href='{}'>Cancel</a>", self.link("mods"))?;
        if plan.conflicts.is_empty() && !active {
            let label = if linked.is_some() {
                "Update together"
            } else {
                "Confirm"
            };
            write!(
                html,
                "<button class=primary name=confirm value=yes>{label}</button>"
            )?;
        }
        html.push_str("</footer></form></section></div></main></body></html>");
        Ok(Some(html))
    }
}
