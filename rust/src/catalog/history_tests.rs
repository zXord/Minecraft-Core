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
