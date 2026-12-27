//! The browser API and desktop use the same project catalog. Translate
//! provider fields at the HTTP boundary, keeping verified artifacts private.
use super::*;

fn stable_versions(values: &[String]) -> Vec<String> {
    if values.is_empty() {
        return vec!["Unknown".into()];
    }
    let mut versions = values
        .iter()
        .filter_map(|s| {
            let order = s
                .split('.')
                .map(str::parse::<u32>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .ok()?;
            Some((order, s))
        })
        .collect::<Vec<_>>();
    if versions.is_empty() {
        return vec!["No stable releases".into()];
    }
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    let mut sample = versions
        .iter()
        .take(3)
        .map(|(_, s)| (*s).clone())
        .collect::<Vec<_>>();
    if versions.len() > 3 {
        sample.push(format!("+{} more", versions.len() - 3));
    }
    sample
}

fn hit(item: &catalog::Hit) -> Value {
    let supported = |side: &str| matches!(side, "required" | "optional");
    json!({
        "id":item.project_id,"slug":item.slug,"name":item.title,"description":item.description,
        "thumbnail":item.icon_url,"iconUrl":item.icon_url,"downloads":item.downloads,
        "followers":item.follows,"categories":item.categories,"author":item.author,
        "clientSide":supported(&item.client_side),"serverSide":supported(&item.server_side),
        "lastUpdated":item.date_modified,"source":"modrinth","downloadUrl":item.project_id,
        "versions":stable_versions(&item.versions)
    })
}

pub(super) fn page(page: catalog::Page, number: usize) -> Value {
    let mapped = page.hits.iter().map(hit).collect::<Vec<_>>();
    json!({"mods":mapped,"pagination":{"currentPage":number,
        "totalPages":page.total_hits.div_ceil(catalog::PAGE_SIZE),"totalResults":page.total_hits}})
}

fn version(item: &catalog::Release) -> Value {
    json!({"id":item.id,"name":item.name,"versionNumber":item.number,
        "versionType":item.channel,"gameVersions":item.mc,"loaders":item.loaders,
        "dependencies":item.dependencies,"datePublished":item.published,"isStable":item.channel=="release",
        "fileSize":item.artifact.size,"downloads":item.downloads})
}
pub(super) fn versions(rows: &[catalog::Release], latest: bool) -> Value {
    if latest {
        let item = rows
            .iter()
            .find(|r| r.channel == "release")
            .or_else(|| rows.first());
        Value::Array(item.into_iter().map(version).collect())
    } else {
        Value::Array(rows.iter().map(version).collect())
    }
}

pub(super) fn updates(
    disabled: &[mods::Item],
    changes: &[(mods::Item, catalog::Release)],
) -> Value {
    let by_file = changes
        .iter()
        .map(|(item, release)| (&item.file, release))
        .collect::<BTreeMap<_, _>>();
    Value::Array(disabled.iter().map(|item|{
        let latest=by_file.get(&item.file);
        json!({"fileName":item.file,"projectId":item.project_id,"name":item.name,
            "currentVersion":item.version,"hasUpdate":latest.is_some(),"updateAvailable":latest.is_some(),
            "latestVersion":latest.map(|r|&r.number),"latestVersionId":latest.map(|r|&r.id)})
    }).collect())
}

// Original panel requests wrap the project in contentData. The id there is a
// project id, while the Rust forms post the selected version id directly.
pub(super) fn install_release(
    service: &Service,
    data: &Value,
    loc: Location,
    mc: &str,
    loader: &str,
) -> Result<catalog::Release> {
    let web = &service.hub.web;
    let args = data.get("contentData").unwrap_or(data);
    let legacy = data.get("contentData").is_some();
    let key = |name| text(args, name).ok();
    let project = key("projectId")
        .or_else(|| key("modId"))
        .or_else(|| legacy.then(|| key("id")).flatten());
    let version = key("selectedVersionId")
        .or_else(|| key("targetVersionId"))
        .or_else(|| key("versionId"))
        .or_else(|| {
            if legacy || project.is_some() {
                None
            } else {
                key("id")
            }
        });
    let release = if let Some(version) = version {
        catalog::by_id_for(web, version, loc.kind(), mc, loader)?
    } else {
        let releases = catalog::versions(
            web,
            project.context("Missing project")?,
            loc.kind(),
            mc,
            loader,
        )?;
        releases
            .iter()
            .find(|r| r.channel == "release")
            .or_else(|| releases.first())
            .cloned()
            .context("No compatible release")?
    };
    ensure!(
        project.is_none_or(|p| p == release.project),
        "Selected version is for a different project"
    );
    ensure!(release.supports(mc, loader), "Choose a compatible version");
    Ok(release)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popular_cards_sort_game_releases_by_number_and_exclude_snapshots() {
        let values = ["1.9", "1.21.4-rc1", "1.10", "23w12a", "1.13.1", "1.13.3"].map(String::from);
        assert_eq!(
            stable_versions(&values),
            ["1.13.3", "1.13.1", "1.10", "+1 more"]
        );
        let rc = catalog::Release {
            channel: "beta".into(),
            id: "beta".into(),
            ..Default::default()
        };
        let stable = catalog::Release {
            channel: "release".into(),
            id: "stable".into(),
            ..Default::default()
        };
        assert_eq!(versions(&[rc, stable], true)[0]["id"], "stable");
        assert_eq!(versions(&[], true), json!([]));
    }
}
