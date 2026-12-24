//! Resolve exact Modrinth versions for shared JARs or ZIPs in small batches.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn version_query(ids: &[&str]) -> Result<Url> {
    let mut url = Url::parse(&format!("{API}/versions"))?;
    url.query_pairs_mut()
        .append_pair("ids", &serde_json::to_string(ids)?);
    Ok(url)
}

/// Optional public metadata for a batch of exact pack versions. Never use
/// these results as download instructions or substitute newer versions.
pub(crate) fn pack_versions(web: &Web, ids: &[&str], job: &Job) -> Result<Vec<Release>> {
    let url = version_query(ids)?;
    let rows: Vec<Value> = serde_json::from_slice(&web.advisory(url.as_str(), job)?)?;
    ensure!(rows.len() <= ids.len(), "Unexpected number of versions");
    Ok(rows
        .iter()
        .filter_map(|row| Release::parse(row, "mod").ok())
        .collect())
}

pub(crate) fn shared_files(
    kind: &str,
    web: &Web,
    versions: BTreeSet<&str>,
    job: &Job,
) -> Result<BTreeMap<String, (String, Artifact)>> {
    let web = web.for_job(job);
    resolve(kind, versions, job, |url| web.json(url.as_str()))
}

fn resolve(
    kind: &str,
    versions: BTreeSet<&str>,
    job: &Job,
    mut load: impl FnMut(&Url) -> Result<Value>,
) -> Result<BTreeMap<String, (String, Artifact)>> {
    let ids = versions
        .into_iter()
        .map(segment)
        .collect::<Result<Vec<_>>>()?;
    let mut result = BTreeMap::new();
    // Even maximally long version identifiers fit the provider URL budget.
    for chunk in ids.chunks(32) {
        job.check()?;
        let response = load(&version_query(chunk)?)?;
        let rows = response.as_array().context("Expected Modrinth versions")?;
        ensure!(
            rows.len() == chunk.len(),
            "Some shared versions are unavailable on Modrinth"
        );
        for row in rows {
            job.check()?;
            let release = Release::parse(row, kind)?;
            ensure!(
                chunk.contains(&release.id.as_str()),
                "Unexpected Modrinth version"
            );
            ensure!(
                result
                    .insert(release.id, (release.project, release.artifact))
                    .is_none(),
                "Repeated Modrinth version"
            );
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(id: &str) -> Value {
        json!({
            "id": id, "project_id": format!("p{id}"), "name":"Oak", "version_number":"2",
            "game_versions":["1.21.1"], "loaders":["fabric"],
            "files":[{"filename":"oak.jar","url":"https://cdn.modrinth.com/data/abc/oak.jar",
                "primary":true, "size":300, "hashes":{"sha512":"a".repeat(128)}}]
        })
    }

    #[test]
    fn four_hundred_requested_versions_take_thirteen_queries_even_if_reordered() -> Result<()> {
        let ids: Vec<_> = (0..400).map(|i| format!("oak{i:05}")).collect();
        let mut calls = 0;
        let files = resolve(
            "mod",
            ids.iter().map(String::as_str).collect(),
            &Job::default(),
            |url| {
                assert_eq!(url.path(), "/v2/versions");
                let (key, data) = url.query_pairs().next().unwrap();
                assert_eq!(key, "ids");
                let selected: Vec<String> = serde_json::from_str(&data)?;
                calls += 1;
                Ok(Value::Array(
                    selected.iter().rev().map(|s| release(s)).collect(),
                ))
            },
        )?;
        assert_eq!(calls, 13);
        assert_eq!(files.len(), 400);
        assert!(ids.iter().all(|id| files[id].0 == format!("p{id}")));
        Ok(())
    }

    #[test]
    fn partial_duplicate_unrequested_and_bad_files_fail_before_downloading() {
        let mut bad = release("first");
        bad["files"][0]["hashes"]["sha512"] = json!("missing");
        for answer in [
            json!([release("first")]),
            json!([release("first"), release("first")]),
            json!([release("first"), release("third")]),
            json!([bad, release("second")]),
        ] {
            assert!(
                resolve(
                    "mod",
                    BTreeSet::from(["first", "second"]),
                    &Job::default(),
                    |_| Ok(answer.clone())
                )
                .is_err()
            );
        }
        assert!(
            resolve(
                "mod",
                BTreeSet::from(["../bad"]),
                &Job::default(),
                |_| unreachable!()
            )
            .is_err()
        );
    }
}
