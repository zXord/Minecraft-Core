//! Rust-rendered Modrinth search. Keep the chosen filters and destination
//! through result pages, version lists and the return link.
use super::*;
use crate::catalog::{ENVIRONMENTS, PAGE_SIZE, SORT_OPTIONS};
use std::collections::HashSet;

fn index(data: &Value, field: &str) -> usize {
    data[field]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0usize)
        .min(9999)
}

fn pagination(html: &mut String, base: &str, key: &str, page: usize, total: usize) -> Result<()> {
    if total < 2 {
        return Ok(());
    }
    html.push_str("<nav class=bar>");
    if page > 0 {
        write!(html, "<a href='{base}&amp;{key}={}'>Previous</a>", page - 1)?;
    }
    write!(html, "<span>Page {} of {total}</span>", page + 1)?;
    if page + 1 < total {
        write!(html, "<a href='{base}&amp;{key}={}'>Next</a>", page + 1)?;
    }
    html.push_str("</nav>");
    Ok(())
}

impl Page<'_> {
    pub(super) fn catalog(
        &self,
        html: &mut String,
        data: &Value,
        managed: bool,
        loc: Location,
        category: &str,
        items: &[mods::Item],
    ) -> Result<()> {
        let rt = control::runtime(&self.root, &self.cfg)?;
        let game = rt.minecraft_version.as_str();
        let loader = rt.loader_family.as_str();
        let mods = loc.kind() == "mod";
        let all = data["mc"] == "all";
        let hide = data["hide"] == "true";
        let page = index(data, "page");
        let f = api::search_filter(data, loc, if all { "" } else { game }, loader, page + 1)?;
        let mc = if all { "all" } else { "current" };
        let target = if mods {
            select(
                "Location",
                "contentType",
                &[
                    ("mods", "Server Only"),
                    ("client", "Client Only"),
                    ("both", "Client & Server"),
                    ("unassigned", "Unassigned"),
                ],
                category,
            )
        } else {
            hidden("contentType", category)
        };
        write!(
            html,
            "<section class=catalog><form method=get action=/ui>{}{}{}{}{target}<label>Search Modrinth<input type=search name=query value='{}' maxlength=512></label><button class=primary type=submit>Search</button><details><summary>Filters</summary><div class=filters>{}",
            hidden("tab", "mods"),
            hidden("find", "true"),
            hidden("instanceId", &self.item.id),
            hidden("browse", "true"),
            esc(&f.search),
            select("Sort by", "sort", SORT_OPTIONS, &f.sort)
        )?;
        if mods {
            html.push_str(&select("Environment", "side", ENVIRONMENTS, &f.side));
        }
        html.push_str(&select(
            "Minecraft version",
            "mc",
            &[
                ("all", "All Versions"),
                ("current", &format!("{game} (Current)")),
            ],
            mc,
        ));
        if mods {
            write!(html, "<span>Mod Loader · {}</span>", esc(loader))?;
        }
        write!(
            html,
            "<button>Apply Filters</button></div></details>{}</form>",
            super::shell::checkbox("Hide installed", "hide", hide)
        )?;

        let base = format!(
            "{}&amp;contentType={category}&amp;find=true&amp;query={}&amp;sort={}&amp;side={}&amp;mc={mc}&amp;hide={hide}",
            self.link("mods"),
            encode(&f.search),
            encode(&f.sort),
            encode(&f.side)
        );
        let browse = data["browse"] == "true" || !f.search.is_empty();
        let back = format!("{base}&amp;browse={browse}&amp;page={page}");
        if let Some(project) = data["projectId"].as_str() {
            let versions =
                catalog::versions(&self.service.hub.web, project, &f.kind, &f.mc, loader)?;
            write!(
                html,
                "<div class=bar><a href='{back}'>← Back</a><span>Minecraft {}</span></div>",
                esc(game)
            )?;
            if versions.is_empty() {
                html.push_str("<p>No compatible versions found.</p>");
            }
            let groups = catalog::release_groups(&versions, game);
            // Page by group, so a file available for multiple game versions
            // remains visible under each supported version.
            const GROUPS: usize = 10;
            let count = groups.len().div_ceil(GROUPS);
            let vp = index(data, "versions").min(count.saturating_sub(1));
            for (name, rows) in groups.into_iter().skip(vp * GROUPS).take(GROUPS) {
                write!(
                    html,
                    "<details class=versions{}><summary>Minecraft {} ({})</summary>",
                    if name == game { " open" } else { "" },
                    esc(name),
                    rows.len()
                )?;
                for release in rows {
                    write!(
                        html,
                        "<div class=row><div><strong>{}</strong><br><small>{} · {} · {} downloads</small>",
                        esc(&release.name),
                        esc(&release.channel),
                        esc(release.published.split('T').next().unwrap_or_default()),
                        release.downloads
                    )?;
                    if !release.changelog.is_empty() {
                        write!(
                            html,
                            "<details><summary>Changelog</summary><p>{}</p></details>",
                            esc(&release.changelog)
                        )?;
                    }
                    html.push_str("</div>");
                    if items.iter().any(|i| i.version_id == release.id) {
                        html.push_str("<span class=on>Installed</span>");
                    }
                    if !managed && release.supports(game, loader) {
                        write!(
                            html,
                            "{}{}{}{}",
                            self.form("mods/install"),
                            hidden("versionId", &release.id),
                            hidden("contentType", category),
                            submit("Install", false)
                        )?;
                    }
                    html.push_str("</div>");
                }
                html.push_str("</details>");
            }
            pagination(
                html,
                &format!("{back}&amp;projectId={}", encode(project)),
                "versions",
                vp,
                count,
            )?;
        } else if browse {
            let hits = catalog::search(&self.service.hub.web, &f)?;
            let ids = items
                .iter()
                .map(|item| item.project_id.as_str())
                .collect::<HashSet<_>>();
            let mut shown = 0;
            for hit in hits.hits {
                let installed = ids.contains(hit.project_id.as_str());
                if installed && hide {
                    continue;
                }
                shown += 1;
                write!(
                    html,
                    "<article><div><h4>{}</h4>{}<p>{}</p><small>{} · {} downloads</small></div><a href='{back}&amp;projectId={}'>Versions</a></article>",
                    esc(&hit.title),
                    if installed {
                        "<span class=on>Installed</span>"
                    } else {
                        ""
                    },
                    esc(&hit.description),
                    esc(&hit.author),
                    hit.downloads,
                    encode(&hit.project_id)
                )?;
            }
            if shown == 0 {
                html.push_str("<p>No results found.</p>");
            }
            pagination(
                html,
                &format!("{base}&amp;browse=true"),
                "page",
                page,
                hits.total_hits.div_ceil(PAGE_SIZE).min(10000),
            )?;
        }
        html.push_str("</section>");
        Ok(())
    }
}
