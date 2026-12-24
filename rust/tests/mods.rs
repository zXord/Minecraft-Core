use anyhow::Result;
use minecraft_core::{
    catalog::{self, Filter, Release},
    job::Job,
    mods::{self, Edit, Location, Store},
    net::Web,
    profile::Kind,
    storage::{Root, write_json},
};
use serde_json::json;
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

fn jar(at: &Path, member: &str, contents: &str) -> Result<()> {
    let mut zip = zip::ZipWriter::new(File::create(at)?);
    zip.start_file(member, zip::write::SimpleFileOptions::default())?;
    zip.write_all(contents.as_bytes())?;
    zip.finish()?;
    Ok(())
}

fn forge_mod(file: &Path, loader: &str, version: &str, manifest: Option<&[u8]>) -> Result<()> {
    let mut zip = zip::ZipWriter::new(File::create(file)?);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file(format!("META-INF/{loader}mods.toml"), options)?;
    writeln!(
        zip,
        "[[mods]]\nmodId=\"pine\"\ndisplayName=\"Pine\"\nversion=\"{version}\""
    )?;
    if let Some(bytes) = manifest {
        zip.start_file("META-INF/MANIFEST.MF", options)?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    Ok(())
}

#[test]
fn forge_versions_use_the_main_manifest_and_preserve_explicit_releases() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("pine.jar");
    let manifest = b"Manifest-Version: 1.0\r\nimplementation-version: 1.0.\r\n 2+mc1.20\r\n\r\nName: bundled.jar\r\nImplementation-Version: wrong\r\n";
    for loader in ["", "neoforge."] {
        forge_mod(&path, loader, "${file.jarVersion}", Some(manifest))?;
        assert_eq!(mods::inspect_jar(&path)?.version, "1.0.2+mc1.20");
        forge_mod(&path, loader, "1.2", Some(manifest))?;
        assert_eq!(mods::inspect_jar(&path)?.version, "1.2");
    }
    for invalid in [
        None,
        Some(&b"Manifest-Version: 1.0\n\nName: bundled.jar\nImplementation-Version: 9.0\n"[..]),
        Some(b"Implementation-Version: \xff\n"),
        Some(b"Implementation-Version: ${file.jarVersion}\n"),
        Some(b"Implementation-Version: \x00\n"),
    ] {
        forge_mod(&path, "", "${file.jarVersion}", invalid)?;
        let data = mods::inspect_jar(&path)?;
        assert_eq!((data.name.as_str(), data.version.as_str()), ("Pine", ""));
    }
    Ok(())
}

#[test]
fn forge_versions_replace_stale_import_placeholders_without_editing_the_index() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let game = Root::create(&tmp.path().join("server"))?;
    let path = tmp.path().join("pine.jar");
    let job = Job::default();
    let store = Store::new(&game, Kind::Server);
    forge_mod(
        &path,
        "",
        "${file.jarVersion}",
        Some(b"Implementation-Version: 2.4\n"),
    )?;
    store.import(&[Location::Mods], &path, None, &job)?;
    let index = game.child("minecraft-core-manifests/pine.jar.json")?;
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&index)?)?;
    assert_eq!(data["versionNumber"], "2.4");
    for (stored, shown) in [
        ("${file.jarVersion}", "2.4"),
        ("v2.4+release", "v2.4+release"),
    ] {
        data["versionNumber"] = json!(stored);
        write_json(&index, &data)?;
        let before = fs::read(&index)?;
        let items = store.list(Location::Mods, &job)?;
        assert_eq!(items[0].version, shown);
        assert_eq!(fs::read(&index)?, before);
    }
    Ok(())
}

#[test]
fn modrinth_filters_and_artifacts_validate_versions_hashes_and_dependencies() -> Result<()> {
    let query = Filter {
        kind: "mod".into(),
        mc: "1.21.1".into(),
        loader: "fabric".into(),
        side: "both".into(),
        search: "hello & world".into(),
        page: 3,
        ..Default::default()
    };
    let url = query.url()?;
    let params = url
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    assert_eq!(params["query"], "hello & world");
    assert_eq!(params["offset"], "40");
    let facets: Vec<Vec<String>> = serde_json::from_str(&params["facets"])?;
    assert!(facets.iter().flatten().any(|s| s == "client_side:required"));
    assert!(facets.iter().flatten().any(|s| s == "server_side:optional"));
    let row = json!({"id":"v001","project_id":"p001","version_number":"1.4.5","name":"Example","game_versions":["1.21.1"],"loaders":["fabric"],
        "dependencies":[{"project_id":"required","dependency_type":"required"},{"project_id":"opt","dependency_type":"optional"}],
        "files":[{"filename":"wrong.txt","url":"https://cdn.modrinth.com/wrong.txt","hashes":{}},
        {"filename":"right.jar","primary":true,"size":1,"url":"https://cdn.modrinth.com/test.jar","hashes":{"sha512":"ab".repeat(64)}}]});
    let mut release = Release::parse(&row, "mod")?;
    assert_eq!(release.file, "right.jar");
    assert_eq!(release.dependencies.len(), 2);
    assert!(release.supports("1.21.1", "fabric") && !release.supports("1.21.1", "forge"));
    release.artifact.sha512 = None;
    assert!(release.validate().is_err());
    let mut bad = row;
    bad["files"][1]["filename"] = json!("../else.jar");
    assert!(Release::parse(&bad, "mod").is_err());
    Ok(())
}

#[test]
fn jar_metadata_and_install_to_both_sides_preserve_manual_files_and_manifest() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::create(&temp.path().join("instance"))?;
    let file = temp.path().join("abc.jar");
    jar(
        &file,
        "fabric.mod.json",
        r#"{"schemaVersion":1,"id":"abc","name":"ABC Mod","depends":{"fabricloader":">=0.15.0","minecraft":"*","lib":"*"},"version":"2.1"}"#,
    )?;
    let info = mods::inspect_jar(&file)?;
    assert_eq!(
        (
            info.loader.as_str(),
            info.name.as_str(),
            info.version.as_str()
        ),
        ("fabric", "ABC Mod", "2.1")
    );
    assert_eq!(info.required, ["lib"]);
    let job = Job::default();
    let mods = Store::new(&root, Kind::Server);
    let dirs = [Location::Mods, Location::Shared];
    mods.import(&dirs, &file, None, &job)?;
    for dir in dirs {
        let installed = mods.list(dir, &job)?;
        assert_eq!(installed[0].name, "ABC Mod");
        assert!(installed[0].enabled);
        assert!(mods.import(&[dir], &file, None, &job).is_err());
    }
    let row = mods.list(Location::Shared, &job)?.remove(0);
    mods.edit(&row, Edit::Toggle, &job)?;
    assert!(root.child("client/mods/abc.jar.disabled")?.is_file());
    assert!(root.child("mods/abc.jar")?.is_file());
    assert!(mods.edit(&row, Edit::Delete, &job).is_err());
    let row = mods.list(Location::Shared, &job)?.remove(0);
    mods.edit(&row, Edit::Delete, &job)?;
    assert!(mods.list(Location::Shared, &job)?.is_empty());
    let row = mods.list(Location::Mods, &job)?.remove(0);
    fs::write(root.child("mods/abc.jar")?, b"user edit")?;
    assert!(mods.edit(&row, Edit::Delete, &job).is_err());
    assert_eq!(fs::read(root.child("mods/abc.jar")?)?, b"user edit");
    Ok(())
}

#[test]
fn neoforge_metadata_and_client_protections() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::create(&temp.path().join("client"))?;
    let file = temp.path().join("abc.jar");
    jar(
        &file,
        "META-INF/neoforge.mods.toml",
        r#"[[mods]]
modId="abc"
displayName="Neo Example"
version="1.8"
[[dependencies.abc]]
modId="api"
type="required"
[[dependencies.abc]]
modId="opt"
type="optional"
"#,
    )?;
    let info = mods::inspect_jar(&file)?;
    assert_eq!(info.required, ["api"]);
    let client = Store::new(&root, Kind::Client);
    let job = Job::default();
    assert!(
        client
            .import(&[Location::Shared], &file, None, &job)
            .is_err()
    );
    client.import(&[Location::Mods], &file, None, &job)?;
    let row = client.list(Location::Mods, &job)?.remove(0);
    write_json(
        &root.child(".minecraft-core-synced-mods.json")?,
        &json!({"abc.jar":row.sha256}),
    )?;
    assert!(client.edit(&row, Edit::Delete, &job).is_err());
    write_json(&root.child(".minecraft-core-client-pack.json")?, &json!({}))?;
    let new = temp.path().join("new.jar");
    fs::copy(&file, &new)?;
    assert!(client.import(&[Location::Mods], &new, None, &job).is_err());
    Ok(())
}

#[test]
fn watches_and_categories_survive_reopen_and_deduplicate() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let profile = Root::create(&temp.path().join("profile"))?;
    let root = Root::create(&temp.path().join("server"))?;
    let target = mods::Watch::new("abcdefgh", "My project", "1.21.1", "fabric", "0.16.0")?;
    for _ in 0..2 {
        mods::watch(&root, &target, true)?;
        mods::set_required(&profile, "test.jar", false)?;
    }
    assert_eq!(mods::watches(&root)?.len(), 1);
    assert!(!mods::required(&profile, "test.jar")?);
    mods::watch(&root, &target, false)?;
    assert!(mods::watches(&root)?.is_empty());
    assert!(mods::set_required(&profile, "../not.jar", false).is_err());
    Ok(())
}

#[test]
#[ignore = "public Modrinth catalog and signed file checksums"]
fn modrinth_round_trip() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let profile = Root::create(&temp.path().join("profile"))?;
    let root = Root::create(&temp.path().join("test"))?;
    let web = Web::new(&profile)?;
    let f = Filter {
        kind: "mod".into(),
        mc: "1.21.1".into(),
        loader: "fabric".into(),
        search: "sodium".into(),
        ..Default::default()
    };
    let page = catalog::search(&web, &f)?;
    let item = page.hits.iter().find(|s| s.slug == "sodium").unwrap();
    let release = catalog::versions(&web, &item.project_id, "mod", &f.mc, &f.loader)?.remove(0);
    let job = Job::default();
    let store = Store::new(&root, Kind::Client);
    store.install(&[Location::Mods], &web, &release, None, &job)?;
    let row = store.list(Location::Mods, &job)?.remove(0);
    assert_eq!(row.project_id, release.project);
    assert_eq!(
        catalog::identify(&web, &root.child(&format!("mods/{}", row.file))?, "mod")?.id,
        release.id
    );
    Ok(())
}

#[test]
fn multiple_dropped_files_are_reviewed_and_installed_as_one_change() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::create(&temp.path().join("game"))?;
    let store = Store::new(&root, Kind::Server);
    let a = temp.path().join("a.jar");
    let b = temp.path().join("b.jar");
    jar(
        &a,
        "fabric.mod.json",
        r#"{"id":"a","name":"A","version":"1.0","depends":{"b":"*","missing":"*","minecraft":"*","java":"*","fabricloader":"*"}} "#,
    )?;
    fs::write(&b, b"broken")?;
    let paths = vec![a, b.clone()];
    let locations = [Location::Mods, Location::Shared];
    let job = Job::default();
    assert!(store.import_files(&locations, &paths, &job).is_err());
    assert!(!root.child("mods/a.jar")?.exists());
    jar(
        &b,
        "fabric.mod.json",
        r#"{"id":"b","name":"B","version":"1.0"}"#,
    )?;
    store.import_files(&locations, &paths, &job)?;
    for location in locations {
        let entries = store.list(location, &job)?;
        assert_eq!(entries.len(), 2);
        let warnings = mods::issues(&entries, "fabric");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("missing"));
        assert!(
            mods::issues(&entries, "forge")
                .iter()
                .any(|s| s.contains("fabric"))
        );
    }
    Ok(())
}

#[test]
fn category_moves_keep_manifest_and_never_collapse_distinct_server_and_client_files() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = Root::create(&temp.path().join("game"))?;
    let file = temp.path().join("m.jar");
    jar(&file, "fabric.mod.json", r#"{"id":"demo","version":"1"}"#)?;
    let store = Store::new(&root, Kind::Server);
    let job = Job::default();
    store.import(&[Location::Mods], &file, None, &job)?;
    store.assign("m.jar", "unassigned", &job)?;
    assert!(root.child("mods_unassigned/m.jar")?.is_file());
    assert!(
        root.child("minecraft-core-manifests-unassigned/m.jar.json")?
            .is_file()
    );
    assert!(store.list(Location::Mods, &job)?.is_empty());
    store.assign("m.jar", "both", &job)?;
    assert!(root.child("client/mods/m.jar")?.is_file());
    assert!(root.child("mods/m.jar")?.is_file());
    assert!(store.list(Location::Unassigned, &job)?.is_empty());
    store.assign("m.jar", "disabled", &job)?;
    assert!(root.child("mods/m.jar.disabled")?.is_file());
    store.assign("m.jar", "client-only", &job)?;
    assert!(root.child("client/mods/m.jar")?.is_file());
    fs::write(root.child("mods/m.jar")?, b"different")?;
    assert!(store.assign("m.jar", "server-only", &job).is_err());
    assert!(root.child("client/mods/m.jar")?.is_file());
    Ok(())
}

#[test]
fn saving_disabled_mods_renames_both_sides_and_migrates_legacy_files_in_one_change() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let job = Job::default();
    let store = Store::new(&root, Kind::Server);
    for dir in ["mods", "client/mods", "mods_disabled"] {
        root.dir(dir)?;
    }
    fs::write(root.child("mods/a.jar")?, b"server")?;
    fs::write(root.child("client/mods/a.jar")?, b"client")?;
    fs::write(root.child("mods_disabled/old.jar")?, b"old")?;
    fs::write(root.child("client/mods/other.jar.disabled")?, b"other")?;
    let listed = store.disabled()?;
    assert!(listed.contains(&json!("old.jar")) && listed.contains(&json!("other.jar")));
    assert!(
        root.child("mods_disabled/old.jar")?.is_file(),
        "listing is read only"
    );
    store.save_disabled(&[json!("a.jar"), json!("a.jar")], &job)?;
    assert_eq!(fs::read(root.child("mods/a.jar.disabled")?)?, b"server");
    assert_eq!(
        fs::read(root.child("client/mods/a.jar.disabled")?)?,
        b"client"
    );
    assert_eq!(fs::read(root.child("client/mods/other.jar")?)?, b"other");
    assert_eq!(fs::read(root.child("mods/old.jar.disabled")?)?, b"old");
    assert!(!root.child("mods_disabled/old.jar")?.exists());
    assert_eq!(store.disabled()?, vec![json!("a.jar"), json!("old.jar")]);
    store.save_disabled(&[], &job)?;
    assert!(store.disabled()?.is_empty());
    assert!(root.child("mods/a.jar")?.is_file());
    let item = store.list(Location::Mods, &job)?.remove(0);
    store.edit(&item, Edit::Toggle, &job)?;
    assert_eq!(store.disabled()?, [json!("a.jar")]);
    assert!(
        root.child("client/mods/a.jar")?.is_file(),
        "a single-side edit is local"
    );
    let item = store.list(Location::Mods, &job)?.remove(0);
    store.edit(&item, Edit::Toggle, &job)?;
    assert!(store.disabled()?.is_empty());
    Ok(())
}

#[test]
fn disabled_mod_changes_never_overwrite_a_second_copy_or_take_paths() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let job = Job::default();
    let store = Store::new(&root, Kind::Server);
    root.dir("mods")?;
    fs::write(root.child("mods/a.jar")?, b"on")?;
    fs::write(root.child("mods/a.jar.disabled")?, b"off")?;
    for invalid in [json!("a.jar"), json!("../a.jar"), json!("a.txt"), json!(3)] {
        assert!(store.save_disabled(&[invalid], &job).is_err());
    }
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"on");
    assert_eq!(fs::read(root.child("mods/a.jar.disabled")?)?, b"off");
    assert!(
        !root
            .child("minecraft-core-configs/disabled-mods.json")?
            .exists()
    );
    Ok(())
}

#[test]
fn mod_watch_preferences_support_the_reference_intervals_and_keep_unknown_fields() -> Result<()> {
    let mut settings = minecraft_core::profile::Settings::default();
    let mut options = mods::WatchOptions::read(&settings);
    assert_eq!(options.hours, 12);
    assert!(!options.windows);
    settings.extra.insert(
        "modWatch".into(),
        json!({"showWindowsNotifications":true,"intervalHours":24,"keep":7}),
    );
    options = mods::WatchOptions::read(&settings);
    assert!(options.windows);
    assert_eq!(options.hours, 24);
    options.hours = 6;
    assert!(options.save(&mut settings).is_err());
    assert_eq!(settings.extra["modWatch"]["intervalHours"], 24);
    options.hours = 12;
    options.save(&mut settings)?;
    assert_eq!(
        settings.extra["modWatch"],
        json!({"showWindowsNotifications":true,"intervalHours":12,"keep":7})
    );
    Ok(())
}
#[test]
fn mod_watch_deadlines_follow_saved_settings_and_history_is_cleared_independently() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let config = root.dir("minecraft-core-configs")?;
    let now = chrono::Utc::now();
    let last = (now - chrono::Duration::hours(13)).to_rfc3339();
    let future = (now + chrono::Duration::hours(11)).to_rfc3339();
    let target = mods::Watch::new("abcdefgh", "My project", "1.21.1", "fabric", "0.16.0")?;
    let original = json!({"watches":[target],"lastCheck":last,"nextCheck":future,"keep":true});
    let path = config.child("mod-availability-watches.json")?;
    write_json(&path, &original)?;
    write_json(
        &config.child("mod-availability-history.json")?,
        &json!([{"projectId":"other","modName":"Other","versionFound":"2","foundAt":last}]),
    )?;
    assert!(!mods::watch_due(&root, 24)?);
    assert!(mods::watch_due(&root, 12)?);
    assert_eq!(mods::history(&root)?[0]["foundAt"], last);
    mods::clear_watch_history(&root)?;
    assert!(mods::history(&root)?.is_empty());
    assert_eq!(
        minecraft_core::storage::read_json::<serde_json::Value>(&path)?,
        original
    );
    mods::clear_watches(&root)?;
    assert!(mods::watches(&root)?.is_empty());
    assert!(!mods::watch_due(&root, 12)?);
    assert_eq!(
        minecraft_core::storage::read_json::<serde_json::Value>(&path)?["keep"],
        true
    );
    mods::watch(&root, &target, true)?;
    let stored = minecraft_core::storage::read_json::<serde_json::Value>(&path)?;
    assert!(stored["watches"][0]["addedAt"].is_string());
    Ok(())
}

#[test]
fn selection_checks_every_copy_before_toggling_or_deleting_across_both_sides() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let store = Store::new(&root, Kind::Server);
    let job = Job::default();
    let incoming = root.dir("inbox")?;
    for name in ["one.jar", "two.jar"] {
        let file = incoming.child(name)?;
        jar(
            &file,
            "fabric.mod.json",
            r#"{"name":"Demo","id":"demo","environment":"client"}"#,
        )?;
        store.import(&[Location::Mods, Location::Shared], &file, None, &job)?;
    }
    let list = || -> Result<Vec<mods::Item>> {
        let mut items = store.list(Location::Mods, &job)?;
        items.extend(store.list(Location::Shared, &job)?);
        Ok(items)
    };
    let current = list()?;
    assert_eq!(current.len(), 4);
    assert_eq!(current[0].info.suggested_location, Some("client-only"));
    store.edit_many(&current, Edit::Toggle, &job)?;
    assert_eq!(store.disabled()?, [json!("one.jar"), json!("two.jar")]);
    let disabled = list()?;
    assert!(disabled.iter().all(|v| !v.enabled));
    let altered = root.child("client/mods/two.jar.disabled")?;
    let initial = fs::read(&altered)?;
    fs::write(&altered, b"Different")?;
    assert!(store.edit_many(&disabled, Edit::Delete, &job).is_err());
    assert!(root.child("mods/one.jar.disabled")?.exists());
    assert_eq!(store.disabled()?.len(), 2);
    fs::write(altered, initial)?;
    store.edit_many(&disabled, Edit::Toggle, &job)?;
    assert!(store.disabled()?.is_empty());
    assert_eq!(list()?.len(), 4);
    store.edit_many(&list()?, Edit::Delete, &job)?;
    assert!(list()?.is_empty());
    Ok(())
}

#[test]
fn server_pack_search_keeps_category_unions_separate_from_loader_and_compatibility() -> Result<()> {
    let mut filter = Filter {
        kind: "modpack".into(),
        loader: "vanilla".into(),
        side: "optional".into(),
        categories: "technology, quests".into(),
        sort: "updated".into(),
        ..Default::default()
    };
    let facets = filter
        .url()?
        .query_pairs()
        .find(|(k, _)| k == "facets")
        .unwrap()
        .1
        .into_owned();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&facets)?,
        json!([
            ["project_type:modpack"],
            ["categories:technology", "categories:quests"],
            ["categories:vanilla"],
            ["server_side:optional"]
        ])
    );
    filter.categories = "quests, invalid/identifier".into();
    assert!(filter.url().is_err());
    filter.categories.clear();
    filter.side = "server".into();
    assert!(
        filter
            .url()?
            .query_pairs()
            .find(|(k, _)| k == "facets")
            .unwrap()
            .1
            .contains("server_side:required")
    );
    Ok(())
}

#[test]
fn identical_mod_ids_on_opposite_sides_are_not_duplicates_and_do_not_satisfy_each_other() {
    use minecraft_core::mods::{Item, Metadata};
    let item = |location: Location, id: &str, requires: &[&str]| Item {
        installation: Default::default(),
        matched: false,
        location,
        file: format!("{id}.jar"),
        name: id.to_owned(),
        project_id: String::new(),
        version_id: String::new(),
        version: String::new(),
        info: Metadata {
            id: id.into(),
            required: requires.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        },
        managed: false,
        enabled: true,
        sha256: String::new(),
        bytes: 1,
    };
    let items = [
        item(Location::Mods, "sky", &["core"]),
        item(Location::Shared, "sky", &["core"]),
        item(Location::Shared, "core", &[]),
        item(Location::Unassigned, "core", &[]),
    ];
    assert_eq!(mods::issues(&items, "fabric"), vec!["sky needs core"]);
}

#[test]
fn fabric_embedded_providers_are_recognized_only_from_declared_nested_jars() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let folder = root.dir("mods")?;
    let mut nested = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    nested.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    nested.write_all(br#"{"id":"part","provides":["alias"],"version":"1"}"#)?;
    let bytes = nested.finish()?.into_inner();
    let mut outer = zip::ZipWriter::new(File::create(folder.child("bundle.jar")?)?);
    outer.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    outer.write_all(br#"{"id":"parent","version":"1","provides":["alternate"],"depends":{"part":"*"},"jars":[{"file":"META-INF/jars/module.jar"}]}"#)?;
    outer.start_file(
        "META-INF/jars/module.jar",
        zip::write::SimpleFileOptions::default(),
    )?;
    outer.write_all(&bytes)?;
    outer.finish()?;
    jar(
        &folder.child("unrelated.jar")?,
        "fabric.mod.json",
        r#"{"id":"other","name":"Other","version":"1","depends":{"part":"*","alternate":"*","alias":"*","missing":"*"}}"#,
    )?;
    let store = Store::new(&root, Kind::Server);
    let list = store.list(Location::Mods, &Job::default())?;
    assert_eq!(mods::issues(&list, "fabric"), ["Other needs missing"]);
    fs::rename(
        folder.child("bundle.jar")?,
        folder.child("bundle.jar.disabled")?,
    )?;
    let list = store.list(Location::Mods, &Job::default())?;
    assert_eq!(mods::issues(&list, "fabric").len(), 4);
    Ok(())
}

#[test]
fn old_disabled_folder_is_read_only_until_explicit_enable_move_or_delete() -> Result<()> {
    for (action, target) in [
        ("enable", "mods/old.jar"),
        ("move", "client/mods/old.jar"),
        ("delete", ""),
    ] {
        for name in ["old.jar", "old.jar.disabled"] {
            let temp = tempfile::tempdir()?;
            let root = Root::open(temp.path())?;
            let old = root.dir("mods_disabled")?.child(name)?;
            fs::write(&old, b"disabled")?;
            let record = root
                .dir("minecraft-core-manifests")?
                .child("old.jar.json")?;
            minecraft_core::storage::write_json(
                &record,
                &json!({"name":"Old mod","projectId":"p","versionId":"v"}),
            )?;
            let store = Store::new(&root, Kind::Server);
            let job = Job::default();
            let mods = store.list(Location::Mods, &job)?;
            assert_eq!(mods.len(), 1);
            let item = &mods[0];
            assert!(!item.enabled);
            assert_eq!(item.project_id, "p");
            assert!(old.exists() && !root.child("mods")?.exists());
            match action {
                "enable" => store.edit(item, Edit::Toggle, &job)?,
                "move" => store.assign(&item.file, "client-only", &job)?,
                _ => store.edit(item, Edit::Delete, &job)?,
            }
            assert!(!old.exists());
            assert!(store.disabled()?.is_empty());
            if target.is_empty() {
                assert!(!record.exists());
            } else {
                assert_eq!(fs::read(root.child(target)?)?, b"disabled");
                let side = if action == "move" {
                    Location::Shared
                } else {
                    Location::Mods
                };
                assert_eq!(store.list(side, &job)?[0].project_id, "p");
            }
        }
    }
    Ok(())
}

#[test]
fn legacy_jar_conflict_does_not_overwrite_the_live_or_disabled_copy() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let store = Store::new(&root, Kind::Server);
    let old = root.dir("mods_disabled")?.child("old.jar")?;
    fs::write(&old, b"old")?;
    let job = Job::default();
    let items = store.list(Location::Mods, &job)?;
    assert_eq!(items.len(), 1);
    let live = root.dir("mods")?.child("old.jar")?;
    fs::write(&live, b"new")?;
    assert!(store.edit(&items[0], Edit::Toggle, &job).is_err());
    assert!(store.assign("old.jar", "client-only", &job).is_err());
    assert_eq!(fs::read(old)?, b"old");
    assert_eq!(fs::read(live)?, b"new");
    Ok(())
}
