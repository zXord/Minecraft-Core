use super::*;

#[test]
fn an_unpinned_dependency_can_use_a_compatible_release_already_in_the_pack() -> Result<()> {
    let new = Release {
        id: "latest".into(),
        ..Default::default()
    };
    let old = Release {
        id: "bundled".into(),
        ..Default::default()
    };
    let choices = vec![new.clone(), old];
    let mut matches = |f: &Release| Ok(f.id == "bundled");
    let mut installed = Installed::WithPack(&[], &mut matches);
    let (selected, found) = installed.select(choices.clone())?.unwrap();
    assert_eq!(selected.id, "bundled");
    assert!(found);
    let (exact, found) = installed.select(vec![new])?.unwrap();
    assert_eq!(exact.id, "latest");
    assert!(!found);
    assert_eq!(
        Installed::Review(&[]).select(choices)?.unwrap().0.id,
        "latest"
    );
    Ok(())
}

fn entry(id: &str, mc: &str) -> Value {
    json!({"project_id":"Project1","version_number":"1.2.3","name":"Example","id":id,
       "game_versions":[mc],"loaders":["fabric"],"version_type":"release",
       "files":[{"filename":"example.jar","url":"https://cdn.modrinth.com/data/Project1/versions/demo/example.jar",
       "size":42,"primary":true,"hashes":{"sha512":"a".repeat(128)}}]})
}

fn cached_jar(root: &crate::storage::Root, id: &str, meta: Value) -> Result<Value> {
    use std::io::{Cursor, Write};
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(&serde_json::to_vec(&meta)?)?;
    let bytes = zip.finish()?.into_inner();
    let hash = format!("{:x}", sha2::Sha512::digest(&bytes));
    std::fs::write(root.dir("cache/objects")?.child(&hash)?, &bytes)?;
    let mut row = entry(id, "1.21");
    row["files"][0]["hashes"]["sha512"] = json!(hash);
    row["files"][0]["size"] = json!(bytes.len());
    Ok(row)
}

#[test]
fn fabric_patch_checks_verified_metadata_without_widening_exact_releases() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = crate::storage::Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let meta = json!({"schemaVersion":1, "id":"example", "version":"2.0",
        "depends":{"minecraft":["1.20.4",">=1.21 <1.21.4"],"fabricloader":">=0.16.1","java":">=21"},
        "breaks":{"minecraft":"1.21.3"}});
    let row = cached_jar(&root, "range", meta)?;
    let check = |data: Value, mc: &str, loader: &str| -> Result<Vec<Release>> {
        Ok(target_history(&web, &data, "mod", mc, loader)?.releases)
    };
    let releases = check(json!([row]), "1.21.2", "fabric")?;
    assert_eq!(releases.len(), 1);
    let found = &releases[0];
    assert!(found.supports("1.21.2", "fabric"));
    let mut rt = crate::runtime::Runtime::new("1.21.2", "fabric", "0.16.1")?;
    assert!(found.supports_runtime(&rt));
    rt.java_major = 17;
    assert!(!found.supports_runtime(&rt));
    rt.java_major = 21;
    rt.loader_version = "0.16.0".into();
    assert!(!found.supports_runtime(&rt));
    let mut changed_file = found.clone();
    changed_file.artifact.sha512 = Some("f".repeat(128));
    assert!(!changed_file.supports("1.21.2", "fabric"));
    assert!(!found.supports("1.21.3", "fabric"));
    assert_eq!(found.mc, ["1.21"]);
    let serialized: Release = serde_json::from_value(serde_json::to_value(found)?)?;
    assert!(!serialized.supports("1.21.2", "fabric"));
    for mc in ["1.21.3", "1.21.4", "1.21.2-rc1", "1.20.4", "1.21.1.2"] {
        assert!(check(json!([row]), mc, "fabric")?.is_empty(), "{mc}");
    }
    assert!(check(json!([row]), "1.21.2", "quilt")?.is_empty());
    let exact = entry("exact", "1.21.2");
    let chosen = check(
        json!([entry("unavailable", "1.21"), exact]),
        "1.21.2",
        "fabric",
    )?;
    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0].id, "exact");
    Ok(())
}

#[test]
fn only_fabric_mod_queries_look_up_stable_patch_families() -> Result<()> {
    for (kind, loader, mc, base) in [
        ("mod", "fabric", "1.21.3", true),
        ("mod", "fabric", "26.2.1", true),
        ("mod", "quilt", "1.21.3", false),
        ("mod", "neoforge", "1.21.3", false),
        ("modpack", "fabric", "1.21.3", false),
        ("mod", "fabric", "1.21.3-pre1", false),
        ("mod", "fabric", "1.21", false),
        ("mod", "fabric", "1.21.0", false),
    ] {
        let url = history_url("example", kind, mc, loader)?;
        let versions: Vec<String> = serde_json::from_str(
            &url.query_pairs()
                .find(|(k, _)| k == "game_versions")
                .unwrap()
                .1,
        )?;
        let mut expected = vec![mc];
        if base {
            expected.push(mc.rsplit_once('.').unwrap().0);
        }
        assert_eq!(versions, expected);
        let url = Filter {
            kind: kind.into(),
            loader: loader.into(),
            mc: mc.into(),
            ..Default::default()
        }
        .url()?;
        let facets: Vec<Vec<String>> =
            serde_json::from_str(&url.query_pairs().find(|(k, _)| k == "facets").unwrap().1)?;
        assert!(facets.contains(&expected.iter().map(|v| format!("versions:{v}")).collect()));
    }
    Ok(())
}

#[test]
fn fabric_patch_skips_invalid_candidates_and_honors_cancellation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = crate::storage::Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let row = cached_jar(
        &root,
        "valid",
        json!({"schemaVersion":1,"id":"example","version":"1",
        "depends":{"minecraft":"1.21.X"}}),
    )?;
    let invalid = cached_jar(
        &root,
        "invalid",
        json!({"schemaVersion":1,"id":"other","version":"1",
        "depends":{"minecraft":"1.21.*"},"breaks":{"minecraft":[">1.21.1","1.21"]}}),
    )?;
    let history = target_history(&web, &json!([invalid, row]), "mod", "1.21.2", "fabric")?;
    assert_eq!(history.releases.len(), 1);
    assert_eq!(history.releases[0].id, "valid");
    let job = Job::default();
    job.cancel();
    assert!(target_history(&web.for_job(&job), &json!([row]), "mod", "1.21.2", "fabric").is_err());
    let mut too_big = entry("large", "1.21");
    too_big["files"][0]["size"] = json!(128 << 20);
    assert!(
        target_history(&web, &json!([too_big]), "mod", "1.21.2", "fabric")?
            .releases
            .is_empty()
    );
    Ok(())
}

#[test]
fn fabric_patch_needs_positive_evidence_and_rejects_ambiguous_requirements() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = crate::storage::Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    for (rule, expected) in [
        (json!("1.21.x"), true),
        (json!("~1.21"), true),
        (json!(">=1.21.0"), true),
        (json!("1.21"), false),
        (json!("1.21.1"), false),
        (json!("*"), false),
        (json!("1.21.2-or-later"), false),
        (json!(">=1.21 <1.21.2"), false),
        (json!(null), false),
        (json!([]), false),
        (json!([42]), false),
    ] {
        let row = cached_jar(
            &root,
            "candidate",
            json!({"schemaVersion":1,"id":"example",
            "version":"1","depends":{"minecraft":rule}}),
        )?;
        let history = target_history(&web, &json!([row]), "mod", "1.21.2", "fabric")?;
        assert_eq!(!history.releases.is_empty(), expected, "{rule}");
    }
    Ok(())
}

#[test]
fn history_ignores_bad_entries_but_never_installs_them() -> Result<()> {
    let mut old = entry("old", "1.16");
    old["files"][0]["size"] = json!(0);
    let mut unhashed = entry("bad", "1.21");
    unhashed["files"][0]["hashes"] = Value::Null;
    let mut outside = entry("other", "1.21");
    outside["files"][0]["url"] = json!("https://example.org/other.jar");
    let mut bad_primary = entry("mixed", "1.21");
    bad_primary["files"][0]["hashes"]["sha512"] = json!("?");
    let mut secondary = entry("mixed", "1.21")["files"][0].clone();
    secondary["primary"] = json!(false);
    bad_primary["files"].as_array_mut().unwrap().push(secondary);
    for invalid in [&old, &unhashed, &outside, &bad_primary] {
        assert!(Release::parse(invalid, "mod").is_err());
    }
    let data = json!([old, unhashed, entry("good", "1.21"), outside, bad_primary]);
    let history = parse_versions(&data, "mod", "", "fabric")?;
    assert_eq!(history.rejected, 4);
    assert_eq!(history.first_rejected.as_deref(), Some("old"));
    let releases = history.releases;
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0].id, "good");
    releases[0].validate()?;
    Ok(())
}

#[test]
fn invalid_history_is_not_a_successful_empty_search() -> Result<()> {
    let mut old = entry("bad", "1.16");
    old["files"][0]["size"] = json!(0);
    assert!(parse_versions(&json!([old]), "mod", "", "fabric").is_err());
    assert!(
        parse_versions(&json!([]), "mod", "", "fabric")?
            .releases
            .is_empty()
    );
    assert!(
        parse_versions(&json!([entry("other", "1.20")]), "mod", "1.21", "fabric")?
            .releases
            .is_empty()
    );
    Ok(())
}
