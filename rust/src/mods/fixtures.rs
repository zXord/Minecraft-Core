use super::*;
use crate::storage::write_json;
use sha2::{Digest, Sha512};
use std::io::Write;
mod pins;
/// Local performance test. Source files are only read, all changes are
/// inside the temporary host and the checks never start Java.
#[cfg(feature = "desktop")]
#[test]
#[ignore = "Compare repeated mod reviews using a local JAR corpus"]
fn repeated_review_timings() -> Result<()> {
    use std::time::Instant;
    let jars = std::env::var_os("MC_QA_BENCH_JARS").context("Set MC_QA_BENCH_JARS")?;
    let mut sources = Vec::new();
    for entry in fs::read_dir(jars)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|x| x == "jar") {
            sources.push(entry.path());
        }
    }
    sources.sort();
    sources.truncate(400);
    ensure!(!sources.is_empty());
    for (count, runs) in [(sources.len(), 40), (400, 12)] {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let mods = root.dir("mods")?;
        for i in 0..count {
            let path = mods.child(&format!("item-{i}.jar"))?;
            fs::copy(&sources[i % sources.len()], &path)?;
            if i >= sources.len() {
                // Force distinct hashes even for repeated examples.
                fs::OpenOptions::new()
                    .append(true)
                    .open(path)?
                    .write_all(&i.to_le_bytes())?;
            }
        }
        let job = Job::observed();
        let store = Store::new(&root, Kind::Server);
        let before = store.list(Location::Mods, &job)?;
        ensure!(before.len() == count);
        for pass in 0..runs {
            for cached in [pass % 2 == 1, pass % 2 == 0] {
                let t = Instant::now();
                let parsed = cached.then(|| ReviewJars::from_listing(&before));
                let prep = t.elapsed().as_micros();
                let current = if let Some(parsed) = &parsed {
                    Store::new(&root, Kind::Server)
                        .for_review(parsed)
                        .list(Location::Mods, &job)?
                } else {
                    store.list(Location::Mods, &job)?
                };
                let us = t.elapsed().as_micros();
                ensure!(current.len() == count);
                for (a, b) in current.iter().zip(&before) {
                    ensure!(a.sha256 == b.sha256 && a.name == b.name && a.file == b.file);
                    ensure!(a.info.id == b.info.id && a.info.version == b.info.version);
                    ensure!(
                        a.info.provides == b.info.provides && a.info.required == b.info.required
                    );
                    ensure!(
                        a.info.optional == b.info.optional
                            && a.info.fabric_rules == b.info.fabric_rules
                    );
                    ensure!(a.mod_icon().is_some() == b.mod_icon().is_some());
                }
                println!("REVIEW,{count},{pass},{cached},{prep},{us}");
            }
        }
    }
    Ok(())
}

#[cfg(feature = "desktop")]
#[test]
fn review_reuses_only_matching_jar_details_and_always_reads_new_state() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let dir = root.dir("mods")?;
    let path = dir.child("first.jar")?;
    let write = |id: &str| -> Result<()> {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path)?);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("fabric.mod.json", options)?;
        zip.write_all(
            serde_json::to_string(&json!({"id":id,"name":id,"version":"1.0","icon":"art.png"}))?
                .as_bytes(),
        )?;
        zip.start_file("art.png", options)?;
        zip.write_all(b"icon")?;
        zip.finish()?;
        Ok(())
    };
    write("original")?;
    let job = Job::observed();
    let list = Store::new(&root, Kind::Server);
    let mut before = list.list(Location::Mods, &job)?;
    // A marker confined to the earlier in-memory parse lets this test
    // distinguish an actual hit from a second identical archive read.
    before[0].info.name = "cached".into();
    let mut locked = before.clone();
    locked[0].managed = true;
    let unverified = ReviewJars::from_listing(&locked);
    let actual = Store::new(&root, Kind::Server)
        .for_review(&unverified)
        .list(Location::Mods, &job)?;
    assert_eq!(
        actual[0].info.name, "original",
        "Pack display hashes may be provisional"
    );
    let parsed = ReviewJars::from_listing(&before);
    let review = Store::new(&root, Kind::Server).for_review(&parsed);
    let metadata = root
        .dir("minecraft-core-manifests")?
        .child("first.jar.json")?;
    write_json(
        &metadata,
        &json!({"name":"renamed","projectId":"p","sha256":before[0].sha256}),
    )?;
    let disabled = dir.child("first.jar.disabled")?;
    fs::rename(&path, &disabled)?;
    let item = review.list(Location::Mods, &job)?.remove(0);
    assert_eq!(item.info.name, "cached");
    assert_eq!(item.name, "renamed");
    assert!(!item.enabled);
    assert_eq!(item.project_id, "p");
    assert_eq!(item.mod_icon().unwrap().read().unwrap(), b"icon");
    fs::rename(&disabled, &path)?;
    write("replaced")?;
    let replaced = review.list(Location::Mods, &job)?.remove(0);
    assert_eq!(item.bytes, replaced.bytes);
    assert_ne!(item.sha256, replaced.sha256);
    assert_eq!(replaced.info.id, "replaced");
    assert!(replaced.project_id.is_empty());
    assert!(replaced.enabled);
    fs::remove_file(&path)?;
    assert!(review.list(Location::Mods, &job)?.is_empty());
    Ok(())
}

pub(crate) fn seed(root: &Root, file: &str, id: &str) -> Result<()> {
    root.dir("mods")?;
    root.dir("minecraft-core-manifests")?;
    fs::write(root.child(&format!("mods/{file}"))?, file.as_bytes())?;
    write_json(
        &root.child(&format!(
            "minecraft-core-manifests/{}.json",
            file.trim_end_matches(".disabled")
        ))?,
        &json!({"name":file,"versionNumber":"1","projectId":id,"versionId":if id.is_empty(){""}else{"previous"}}),
    )
}

pub(crate) fn duplicate_fixture(root: &Root, file: &str, version: &str) -> Result<()> {
    seed(root, file, "widget-project")?;
    let path = root.child(&format!("mods/{file}"))?;
    let mut z = zip::ZipWriter::new(fs::File::create(&path)?);
    z.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    write!(
        z,
        "{}",
        json!({"id":"widget","version":version,"name":"Widget"})
    )?;
    z.finish()?;
    write_json(
        &root.child(&format!("minecraft-core-manifests/{file}.json"))?,
        &json!({"name":"Widget","projectId":"widget-project","versionId":version,"versionNumber":version,"sha256":sha256(&path)?}),
    )
}

pub(crate) fn cached(web_profile: &Root) -> Result<Release> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(br#"{"id":"update","version":"2","name":"Example"}"#)?;
    let bytes = zip.finish()?.into_inner();
    let hash = hex::encode(Sha512::digest(&bytes));
    fs::write(web_profile.dir("cache/objects")?.child(&hash)?, &bytes)?;
    Release::parse(
        &json!({"id":"new","project_id":"update","name":"Example","version_number":"2","version_type":"release",
        "game_versions":["1.21.1"],"loaders":["fabric"],"files":[{"filename":"new.jar","url":"https://cdn.modrinth.com/new.jar",
        "size":bytes.len(),"hashes":{"sha512":hash}}]}),
        "mod",
    )
}

#[test]
fn empty_catalog_results_are_distinct_from_confirmed_current_releases() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let job = Job::default();
    let profile = root.dir("profile")?;
    let host = root.dir("host")?;
    seed(&host, "current.jar", "update")?;
    seed(&host, "missing.jar.disabled", "missing")?;
    seed(&host.dir("client")?, "other.jar.disabled", "missing")?;
    let store = Store::new(&host, Kind::Server);
    let mut items = store.list(Location::Mods, &job)?;
    items.extend(store.list(Location::Shared, &job)?);
    let mut seen = Vec::new();
    let check = check_catalog(&host, &items, &job, |id, _| {
        seen.push(id.to_string());
        if id == "missing" {
            return Ok(Vec::new());
        }
        let mut release = cached(&profile)?;
        release.id = "previous".into();
        Ok(vec![release])
    })?;
    assert_eq!(seen, ["missing", "update"]);
    assert!(check.offers.is_empty());
    assert_eq!(
        check.unavailable.into_iter().collect::<Vec<_>>(),
        ["missing"]
    );
    assert!(check_catalog(&host, &items, &job, |_, _| anyhow::bail!("No network")).is_err());
    Ok(())
}

#[test]
fn restored_disabled_mod_remains_disabled_across_updates_and_explicit_edits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let job = Job::default();
    let web = Web::new(&root)?;
    let store = Store::new(&root, Kind::Server);
    let client = root.dir("client")?;
    seed(&client, "old.jar.disabled", "update")?;
    let active = client.child("mods/old.jar")?;
    let disabled = client.child("mods/old.jar.disabled")?;
    fs::copy(&disabled, &active)?;
    let rows = store.list(Location::Shared, &job)?;
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].enabled);
    store.install(
        &[Location::Shared],
        &web,
        &cached(&root)?,
        Some(&rows[0]),
        &job,
    )?;
    assert!(!active.exists() && !disabled.exists());
    let active = client.child("mods/new.jar")?;
    let disabled = client.child("mods/new.jar.disabled")?;
    assert!(!active.exists() && disabled.is_file());
    fs::copy(&disabled, &active)?;
    store.save_disabled(&[json!("new.jar")], &job)?;
    assert!(!active.exists() && disabled.is_file());
    fs::copy(&disabled, &active)?;
    let disabled_row = store.list(Location::Shared, &job)?.remove(0);
    fs::write(&active, b"another file")?;
    assert!(store.edit(&disabled_row, Edit::Delete, &job).is_err());
    assert!(disabled.is_file() && fs::read(&active)? == b"another file");
    fs::copy(&disabled, &active)?;
    store.edit(&disabled_row, Edit::Delete, &job)?;
    assert!(!active.exists() && !disabled.exists());
    Ok(())
}

#[test]
fn release_labels_do_not_replace_the_mod_name_in_receipts_or_on_disk() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let job = Job::default();
    let web = Web::new(&root)?;
    let store = Store::new(&root, Kind::Server);
    let mut release = cached(&root)?;
    release.name = "[Fabric 1.21.1] v2".into();
    for side in [&root, &root.dir("client")?] {
        seed(side, "old.jar", "update")?;
    }
    let plan = store.propose(
        &web,
        &Request {
            release: release.clone(),
            target: vec![Location::Mods, Location::Shared],
            mc: "1.21.1".into(),
            loader: "fabric".into(),
            optional: vec![],
        },
        &job,
    )?;
    let receipt = store.apply_review(&web, &plan, &job, false)?;
    assert_eq!(receipt.len(), 2);
    for change in receipt {
        let item = change.installed;
        assert_eq!(item.name, "Example");
        assert_eq!(item.version, "2");
        let path = root.child(&store.manifest(item.location, "new.jar")?)?;
        let meta: Value = crate::storage::read_json(&path)?;
        assert_eq!(meta["name"], "Example");
        assert_eq!(meta["versionNumber"], "2");
        assert_eq!(store.list(item.location, &job)?[0].name, "Example");
    }
    let client = root.dir("personal")?;
    let standalone = Store::new(&client, Kind::Client);
    release.name = "2".into();
    standalone.install(&[Location::Mods], &web, &release, None, &job)?;
    let first = standalone.list(Location::Mods, &job)?.remove(0);
    assert_eq!(first.name, "Example");
    standalone.associate(&first, &release, &job)?;
    let linked = standalone.list(Location::Mods, &job)?.remove(0);
    assert_eq!(linked.name, "Example");
    standalone.reset_matches(&[linked], &job)?;
    assert_eq!(standalone.list(Location::Mods, &job)?[0].name, "Example");
    Ok(())
}

#[test]
fn pack_titles_follow_the_installed_version_in_the_library_and_host_offer() -> Result<()> {
    use crate::management::{Management, Session};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let host = root.dir("host")?;
    let profile = root.dir("profile")?;
    crate::profile::Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        ..Default::default()
    }
    .save(&host)?;
    let store = Store::new(&host, Kind::Server);
    let service = Management::start(&profile, &host, "test", "127.0.0.1:0".parse()?)?;
    let peer = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
    for (location, old, current, number, title) in [
        (
            Location::Resources,
            "Sample 64x - Release 3",
            "Sample 64x - Release 8.zip",
            "Release-8-Winter",
            "Sample 64x",
        ),
        (
            Location::Shaders,
            "Sample Sky v2.1",
            "Sample Sky v2.2.zip",
            "2.2",
            "Sample Sky",
        ),
    ] {
        let name = location.folder();
        let zip = host.dir(&format!("client/{name}"))?.child(current)?;
        fs::write(&zip, b"test pack")?;
        let digest = sha256(&zip)?;
        host.dir("client/minecraft-core-manifests")?;
        let receipt = host.child(&store.manifest(location, current)?)?;
        let record = json!({"source":"modrinth","projectId":"project","versionId":"current","name":old,
            "versionNumber":number,"releaseName":"Winter update","fileName":current,"required":true,"sha256":digest});
        write_json(&receipt, &record)?;
        let before = fs::read(&receipt)?;
        let row = store.list(location, &Job::default())?.remove(0);
        let offers = peer.assets(name)?;
        let release = Release {
            project: "project".into(),
            id: "current".into(),
            file: current.into(),
            name: "Winter update".into(),
            number: number.into(),
            kind: location.kind().into(),
            ..Default::default()
        };
        let mut updated = json!({});
        apply_match(&mut updated, &release, Some(old));
        assert_eq!(row.name, title);
        assert_eq!(updated["name"], title);
        assert_eq!(row.version, number);
        assert_eq!(offers[0]["name"], title);
        assert_eq!(offers[0]["versionNumber"], number);
        assert_eq!(offers[0]["required"], true);
        assert_eq!(fs::read(&receipt)?, before);
        assert_eq!(sha256(&zip)?, digest);
    }
    service.stop();
    Ok(())
}

#[test]
fn existing_release_labels_are_repaired_without_changing_user_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let root = base.dir("host")?;
    let job = Job::default();
    let web = Web::new(&base)?;
    let store = Store::new(&root, Kind::Server);
    let release = cached(&base)?;
    store.install(&[Location::Shared], &web, &release, None, &job)?;
    let index = root.child("client/minecraft-core-manifests/new.jar.json")?;
    let jar = root.child("client/mods/new.jar")?;
    let digest = sha256(&jar)?;
    for label in ["2", "2-fabric", "[Fabric 1.21.1] v2", "Example 1.21.1-2"] {
        write_json(
            &index,
            &json!({"name":label, "versionNumber":"2", "fileName":"new.jar", "source":"modrinth",
                                  "projectId":"update", "versionId":"new", "datePublished":"", "sha256":digest}),
        )?;
        let before = fs::read(&index)?;
        let item = store.list(Location::Shared, &job)?.remove(0);
        assert_eq!(item.name, "Example", "{label}");
        assert_eq!(item.version, "2");
        assert_eq!(fs::read(&index)?, before);
        assert_eq!(sha256(&jar)?, digest);
    }
    write_json(
        &index,
        &json!({"name":"new","source":"modrinth","fileName":"new.jar","versionNumber":"2"}),
    )?;
    assert_eq!(store.list(Location::Shared, &job)?[0].name, "Example");
    // Legacy project titles and custom records must still win over a JAR alias.
    for source in ["modrinth", "manual"] {
        write_json(
            &index,
            &json!({"name":"Original project", "source":source, "versionNumber":"2"}),
        )?;
        assert_eq!(
            store.list(Location::Shared, &job)?[0].name,
            "Original project"
        );
    }
    Ok(())
}

#[test]
fn a_shared_mod_with_an_old_release_label_advertises_the_jar_title() -> Result<()> {
    use crate::management::{Management, Session, offered_mods};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("server")?;
    let profile = base.dir("launcher")?;
    crate::profile::Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&host)?;
    let store = Store::new(&host, Kind::Server);
    store.install(
        &[Location::Shared],
        &Web::new(&profile)?,
        &cached(&profile)?,
        None,
        &Job::default(),
    )?;
    let index = host.child("client/minecraft-core-manifests/new.jar.json")?;
    let digest = sha256(&host.child("client/mods/new.jar")?)?;
    write_json(
        &index,
        &json!({"fileName":"new.jar","name":"[Fabric 1.21.1] v2", "versionNumber":"2", "source":"modrinth",
                                  "projectId":"update", "versionId":"new", "datePublished":"", "sha256":digest}),
    )?;
    let before = fs::read(&index)?;
    let service = Management::start(&profile, &host, "test", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
    let info = session.info()?;
    service.stop();
    let offered = offered_mods(&info)?;
    assert_eq!(offered[0]["name"], "Example");
    assert_eq!(offered[0]["versionNumber"], "2");
    assert_eq!(fs::read(index)?, before);
    Ok(())
}

#[test]
#[ignore = "Downloads four Modrinth releases with misleading release labels into an isolated library"]
fn real_mod_titles_survive_an_update_and_reloading_older_records() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root.dir("profile")?)?;
    let game = root.dir("game")?;
    let store = Store::new(&game, Kind::Server);
    let job = Job::default();
    for (id, title) in [
        ("a0AceKdM", "BlueMap"),
        ("RSbNgLMV", "Architectury"),
        ("sJqLDx6z", "Balm"),
        ("aH9GKnoY", "Litematica"),
    ] {
        let release = catalog::by_id(&web, id, "mod")?;
        seed(&game, "prior.jar", &release.project)?;
        let prior = store
            .list(Location::Mods, &job)?
            .into_iter()
            .find(|v| v.file == "prior.jar")
            .unwrap();
        store.install(&[Location::Mods], &web, &release, Some(&prior), &job)?;
        let path = game.child(&store.manifest(Location::Mods, &release.file)?)?;
        let mut data: Value = crate::storage::read_json(&path)?;
        assert_eq!(data["name"], title);
        assert_eq!(data["versionNumber"], release.number);
        data.as_object_mut().unwrap().remove("releaseName");
        data["name"] = json!(release.name);
        write_json(&path, &data)?;
        let before = fs::read(&path)?;
        let reopened = store
            .list(Location::Mods, &job)?
            .into_iter()
            .find(|v| v.version_id == id)
            .unwrap();
        assert_eq!(reopened.name, title);
        assert_eq!(reopened.version, release.number);
        assert_eq!(fs::read(&path)?, before);
        eprintln!(
            "{} => {} (version {})",
            release.name, reopened.name, reopened.version
        );
    }
    Ok(())
}

#[test]
fn duplicate_releases_in_one_folder_are_not_an_update_to_an_installed_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let client = root.dir("client")?;
    seed(&client, "old.jar", "update")?;
    seed(&client, "new.jar", "update")?;
    let job = Job::default();
    let store = Store::new(&root, Kind::Server);
    let mut rows = store.list(Location::Shared, &job)?;
    for item in &mut rows {
        item.info.id = "real_mod".into();
        if item.file == "new.jar" {
            item.version_id = "new".into();
        }
    }
    let latest = cached(&root)?;
    let check = |items: &[Item]| updates_with(&root, items, &job, |_, _| Ok(vec![latest.clone()]));
    assert!(check(&rows)?.is_empty());
    rows.reverse();
    assert!(check(&rows)?.is_empty());
    // The server copy and the player copy are intentionally independent.
    rows[0].location = Location::Mods;
    assert_eq!(check(&rows)?.len(), 1);
    Ok(())
}

#[test]
fn update_scan_queries_each_project_once_but_compares_each_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    seed(&root, "old.jar", "same")?;
    seed(&root, "current.jar", "same")?;
    seed(&root, "other.jar", "no-updates")?;
    seed(&root, "another.jar", "no-updates")?;
    let job = Job::default();
    let mut rows = Store::new(&root, Kind::Server).list(Location::Mods, &job)?;
    let current = rows.iter_mut().find(|v| v.file == "current.jar").unwrap();
    current.version_id = "new".into();
    current.location = Location::Shared;
    let mut calls = Vec::new();
    for _ in 0..2 {
        let offers = updates_with(&root, &rows, &job, |id, kind| {
            calls.push((id.to_string(), kind.to_string()));
            Ok(if id == "same" {
                vec![Release {
                    id: "new".into(),
                    ..Default::default()
                }]
            } else {
                vec![]
            })
        })?;
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].0.file, "old.jar");
        assert_eq!(calls.len(), 2);
        calls.clear();
    }
    Ok(())
}

#[test]
fn disabled_dependency_replacement_is_scoped_and_rechecks_the_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let side = root.dir("client")?;
    let job = Job::default();
    let web = Web::new(&root)?;
    let store = Store::new(&root, Kind::Server);
    seed(&root, "lib.jar.disabled", "library")?;
    seed(&side, "lib.jar.disabled", "library")?;
    seed(&side, "old.jar", "update")?;
    let items = store.list(Location::Shared, &job)?;
    let parent = cached(&root)?;
    let library = Release {
        project: "library".into(),
        file: "lib.jar".into(),
        id: "lib2".into(),
        ..parent.clone()
    };
    let group = Group {
        location: Location::Shared,
        replace: items.iter().find(|m| m.project_id == "update").cloned(),
        files: vec![parent, library],
    };
    let review = |files: &[Item]| {
        let mut plan = Proposal::default();
        plan.review_group(group.clone(), files);
        plan
    };
    let pos = items.iter().position(|v| v.file == "lib.jar").unwrap();
    for issue in ["unknown", "different", "managed", "enabled", "ambiguous"] {
        let mut others = items.clone();
        match issue {
            "unknown" => others[pos].project_id.clear(),
            "different" => others[pos].project_id = "other".into(),
            "managed" => others[pos].managed = true,
            "enabled" => others[pos].enabled = true,
            _ => others.push(items[pos].clone()),
        }
        let rejected = review(&others);
        assert!(
            !rejected.conflicts.is_empty() && rejected.dependency_replacements.is_empty(),
            "{issue}"
        );
    }
    let plan = review(&items);
    assert!(plan.conflicts.is_empty());
    assert_eq!(plan.dependency_replacements.len(), 1);
    let before = side.child("mods/lib.jar.disabled")?;
    let original = fs::read(&before)?;
    fs::write(&before, b"edited")?;
    assert!(store.apply(&web, &plan, &job).is_err());
    assert_eq!(fs::read(&before)?, b"edited");
    fs::write(&before, original)?;
    let manifest = side.child("minecraft-core-manifests/lib.jar.json")?;
    let old = fs::read(&manifest)?;
    write_json(
        &manifest,
        &json!({"projectId":"another","versionId":"previous"}),
    )?;
    assert!(store.apply(&web, &plan, &job).is_err());
    assert!(side.child("mods/old.jar")?.is_file());
    assert!(!side.child("mods/new.jar")?.exists());
    fs::write(manifest, old)?;
    store.apply(&web, &plan, &job)?;
    assert!(!before.exists());
    assert!(side.child("mods/lib.jar")?.is_file());
    assert!(side.child("mods/new.jar")?.is_file());
    assert!(root.child("mods/lib.jar.disabled")?.is_file());
    assert_eq!(store.disabled()?, [json!("lib.jar")]);
    Ok(())
}

#[test]
fn catalog_progress_counts_distinct_projects_and_honors_cancellation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let client = root.dir("client")?;
    for side in [&root, &client] {
        seed(side, "first.jar", "one")?;
        seed(side, "second.jar", "two")?;
        seed(side, "unmatched.jar", "")?;
    }
    let store = Store::new(&root, Kind::Server);
    let job = Job::default();
    let mut items = store.list(Location::Mods, &job)?;
    items.extend(store.list(Location::Shared, &job)?);
    let mut progress = Vec::new();
    updates_with(&root, &items, &job, |_, _| {
        let p = job.progress();
        progress.push((p.completed, p.total));
        Ok(vec![])
    })?;
    assert_eq!(progress, [(0, 2), (1, 2)]);
    let p = job.progress();
    assert_eq!((p.completed, p.total), (2, 2));
    let mut requests = 0;
    assert!(
        updates_with(&root, &items, &job, |_, _| {
            requests += 1;
            job.cancel();
            Ok(vec![])
        })
        .is_err()
    );
    assert_eq!(requests, 1);
    Ok(())
}

#[test]
fn already_installed_optional_dependencies_are_not_offered_again() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let web = Web::new(&root)?;
    let mut release = cached(&root)?;
    seed(&root, "optional.jar", "extra")?;
    for id in ["extra", "another"] {
        release.dependencies.push(catalog::Dependency {
            project_id: Some(id.into()),
            dependency_type: "optional".into(),
            ..Default::default()
        });
    }
    let request = Request {
        release,
        target: vec![Location::Mods],
        mc: "1.21.1".into(),
        loader: "fabric".into(),
        optional: vec![],
    };
    let plan = Store::new(&root, Kind::Server).propose(&web, &request, &Job::default())?;
    assert_eq!(plan.optional.len(), 1);
    assert_eq!(plan.optional[0].project_id.as_deref(), Some("another"));
    Ok(())
}

#[test]
fn optional_files_are_filtered_across_both_sides_in_either_order() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let client = root.dir("client")?;
    let web = Web::new(&root)?;
    let mut release = cached(&root)?;
    seed(&client, "client.jar", "extra")?;
    seed(&client, "sleeping.jar.disabled", "sleeping")?;
    seed(&root, "server.jar", "utility")?;
    for id in ["extra", "sleeping", "utility", "another"] {
        release.dependencies.push(catalog::Dependency {
            project_id: Some(id.into()),
            dependency_type: "optional".into(),
            ..Default::default()
        });
    }
    let mut request = Request {
        release,
        target: vec![Location::Mods, Location::Shared],
        mc: "1.21.1".into(),
        loader: "fabric".into(),
        optional: vec![],
    };
    for _ in 0..2 {
        let plan = Store::new(&root, Kind::Server).propose(&web, &request, &Job::default())?;
        assert_eq!(plan.optional.len(), 1, "{:?}", plan.optional);
        assert_eq!(plan.optional[0].project_id.as_deref(), Some("another"));
        request.target.reverse();
    }
    Ok(())
}

#[cfg(feature = "desktop")]
pub(crate) fn seed_two_sided_review(root: &Root, web: &Web, disabled: bool) -> Result<Release> {
    let client = root.dir("client")?;
    let parent = if disabled {
        ("8Q49lnaU", "Debugify.jar")
    } else {
        ("PVub6ooe", "voicechat.jar")
    };
    for side in [root, &client] {
        seed_catalog_files(side, web, &[parent, ("eWibLX0f", "fabric-api.jar")])?;
    }
    seed_catalog_files(
        &client,
        web,
        &[
            ("CKhti9T9", "Mod_Menu.jar"),
            ("jfWQXfxZ", "Sound_Physics_Remastered.jar"),
            ("FiJU8T5w", "YetAnotherConfigLib.jar"),
        ],
    )?;
    if disabled {
        let store = Store::new(root, Kind::Server);
        let job = Job::default();
        for side in [Location::Mods, Location::Shared] {
            let items = store.list(side, &job)?;
            let item = items
                .iter()
                .find(|m| m.file == parent.1)
                .context("Missing test parent")?;
            store.edit(item, Edit::Toggle, &job)?;
        }
    }
    catalog::by_id(web, if disabled { "XhYY56c0" } else { "9lI4aQ4y" }, "mod")
}

pub(crate) fn seed_linked_updates(root: &Root, web: &Web) -> Result<Vec<(Item, Release)>> {
    let client = root.dir("client")?;
    seed_catalog_files(
        &client,
        web,
        &[
            ("MwcLS51S", "Iris_Shaders.jar"),
            ("eRJU33Hp", "Sodium.jar"),
            ("7RYVKQJm", "voxy.jar"),
            ("eWibLX0f", "fabric-api.jar"),
            ("CKhti9T9", "Mod_Menu.jar"),
        ],
    )?;
    let job = Job::observed();
    let items = Store::new(root, Kind::Server).list(Location::Shared, &job)?;
    let mut offers = updates(root, web, &items, "26.1.2", "fabric", &job)?;
    offers.retain(|(item, _)| {
        matches!(
            item.project_id.as_str(),
            "YL57xq9U" | "fxxUqruK" | "AANobbMI"
        )
    });
    ensure!(
        offers.len() == 2
            && ["5H9TsVy4", "Zt3LPI0b"]
                .iter()
                .all(|id| offers.iter().any(|(_, r)| r.id == *id)),
        "Unexpected offers: {:?}",
        offers
            .iter()
            .map(|(m, r)| (&m.name, &m.version_id, &r.id, &r.number))
            .collect::<Vec<_>>()
    );
    Ok(offers)
}

#[test]
#[ignore = "Real catalog histories, exact dependencies and isolated JARs"]
fn linked_catalog_uses_a_common_release_and_keeps_the_other_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let web = Web::new(&root)?;
    let offers = seed_linked_updates(&root, &web)?;
    let store = Store::new(&root, Kind::Server);
    let job = Job::observed();
    let before = store.list(Location::Shared, &job)?;
    let requests = rows::update_requests(&before, &offers, "26.1.2", "fabric");
    let plan = store.propose_updates(&web, &requests, &job)?;
    ensure!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    ensure!(plan.groups.iter().flat_map(|g| &g.files).count() == 3);
    store.apply(&web, &plan, &job)?;
    let after = store.list(Location::Shared, &job)?;
    ensure!(after.len() == 5 && after.iter().all(|m| m.enabled));
    for id in ["5H9TsVy4", "Zt3LPI0b", "vf7UgZpC", "CKhti9T9", "eWibLX0f"] {
        ensure!(
            after.iter().filter(|m| m.version_id == id).count() == 1,
            "Expected exactly one {id}"
        );
    }
    ensure!(store.list(Location::Mods, &job)?.is_empty());
    ensure!(
        !updates(&root, &web, &after, "26.1.2", "fabric", &job)?
            .iter()
            .any(|(m, _)| matches!(m.project_id.as_str(), "YL57xq9U" | "fxxUqruK" | "AANobbMI"))
    );
    eprintln!(
        "Applied joint changes: {:?}",
        after
            .iter()
            .map(|m| (&m.name, &m.version))
            .collect::<Vec<_>>()
    );
    Ok(())
}

pub(crate) fn seed_catalog_files(side: &Root, web: &Web, files: &[(&str, &str)]) -> Result<()> {
    let job = Job::observed();
    for &(id, file) in files {
        let r = catalog::by_id(web, id, "mod")?;
        web.fetch(&r.artifact, &side.dir("mods")?.child(file)?, &job)?;
        write_json(
            &side
                .dir("minecraft-core-manifests")?
                .child(&format!("{file}.json"))?,
            &json!({
                "name":file.trim_end_matches(".jar"),"fileName":file,"source":"modrinth",
                "projectId":r.project,"versionId":id,"versionNumber":r.number
            }),
        )?;
    }
    Ok(())
}

pub(crate) fn seed_pinned_pair(root: &Root, web: &Web) -> Result<Request> {
    seed_catalog_files(
        &root.dir("client")?,
        web,
        &[("MwcLS51S", "Iris_Shaders.jar"), ("eRJU33Hp", "Sodium.jar")],
    )?;
    Ok(Request {
        release: catalog::by_id(web, "sZbVsl2Q", "mod")?,
        mc: "26.1.2".into(),
        loader: "fabric".into(),
        target: vec![Location::Shared],
        optional: vec![],
    })
}

pub(crate) fn seed_legacy_dependencies(root: &Root, web: &Web) -> Result<Request> {
    let side = root.dir("client")?;
    let job = Job::observed();
    let store = Store::new(root, Kind::Server);
    // Older versions kept a stable local filename instead of the published filename.
    for (id, file) in [
        ("5zga5mQt", "Inventory_Profiles_Next.jar"),
        ("ByG214OZ", "libIPN.jar"),
        ("p7gjPPpV", "Mod_Menu.jar"),
    ] {
        let release = catalog::by_id(web, id, "mod")?;
        let path = side.dir("mods")?.child(file)?;
        web.fetch(&release.artifact, &path, &job)?;
        write_json(
            &side
                .dir("minecraft-core-manifests")?
                .child(&format!("{file}.json"))?,
            &json!({"fileName":file,"projectId":release.project,"versionId":id,
                "versionNumber":release.number,"source":"modrinth"}),
        )?;
    }
    seed(&side, "api.jar", "P7dR8mSH")?;
    seed(&side, "kotlin.jar", "Ha28R6CL")?;
    let dep = store
        .list(Location::Shared, &job)?
        .into_iter()
        .find(|item| item.file == "libIPN.jar")
        .unwrap();
    store.edit(&dep, Edit::Toggle, &job)?;
    Ok(Request {
        release: catalog::by_id(web, "b3doPNaA", "mod")?,
        mc: "26.1.2".into(),
        loader: "fabric".into(),
        target: vec![Location::Shared],
        optional: vec![],
    })
}

#[test]
#[ignore = "Reads the public Modrinth releases and applies them only in a temporary host"]
fn update_with_a_disabled_legacy_dependency_and_installed_optional_mod() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let root = base.dir("server")?;
    let side = root.dir("client")?;
    let web = Web::new(&base.dir("profile")?)?;
    let job = Job::observed();
    let store = Store::new(&root, Kind::Server);
    let request = seed_legacy_dependencies(&root, &web)?;
    let plan = store.propose(&web, &request, &job)?;
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    assert!(
        plan.optional
            .iter()
            .all(|d| d.project_id.as_deref() != Some("mOgUt4GM"))
    );
    assert_eq!(plan.groups.len(), 1);
    assert_eq!(plan.groups[0].files.len(), 2);
    assert!(side.child("mods/libIPN.jar.disabled")?.is_file());
    store.apply(&web, &plan, &job)?;
    let files = store.list(Location::Shared, &job)?;
    assert_eq!(files.len(), 5);
    assert!(files.iter().all(|item| item.enabled));
    assert!(
        files
            .iter()
            .any(|v| v.project_id == "O7RBXm3n" && v.version_id == "b3doPNaA")
    );
    let lib = files.iter().find(|v| v.project_id == "onSQdWhM").unwrap();
    assert_ne!(lib.version_id, "ByG214OZ");
    assert!(
        files
            .iter()
            .any(|v| v.project_id == "mOgUt4GM" && v.version_id == "p7gjPPpV")
    );
    assert!(store.disabled()?.is_empty());
    assert!(store.list(Location::Mods, &job)?.is_empty());
    println!(
        "Verified Inventory Profiles Next 2.3.9, {} enabled, existing Mod Menu preserved",
        lib.version
    );
    Ok(())
}

#[test]
fn reset_match_restores_the_prior_record_on_both_sides_and_rejects_stale_inputs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let job = Job::default();
    let release = cached(&root)?;
    let store = Store::new(&root, Kind::Server);
    let side = root.dir("client")?;
    for folder in [&root, &side] {
        seed(folder, "local.jar", "")?;
        let name = folder.child("minecraft-core-manifests/local.jar.json")?;
        let mut data: Value = crate::storage::read_json(&name)?;
        data["legacyProperty"] = "retained".into();
        write_json(&name, &data)?;
    }
    let both = || -> Result<Vec<Item>> {
        let mut items = store.list(Location::Mods, &job)?;
        items.extend(store.list(Location::Shared, &job)?);
        Ok(items)
    };
    store.associate_many(&both()?, &release, &job)?;
    let matched = both()?;
    assert!(
        matched
            .iter()
            .all(|v| v.matched && v.project_id == "update")
    );
    let client = side.child("mods/local.jar")?;
    fs::write(&client, b"different")?;
    assert!(!both()?[1].matched && both()?[1].project_id.is_empty());
    assert!(store.reset_matches(&matched, &job).is_err());
    assert!(both()?[0].matched);
    fs::write(&client, b"local.jar")?;
    store.reset_matches(&matched, &job)?;
    for item in both()? {
        assert!(!item.matched && item.project_id.is_empty() && item.version == "1");
        let data: Value =
            crate::storage::read_json(&root.child(&store.manifest(item.location, &item.file)?)?)?;
        assert_eq!(data["legacyProperty"], "retained");
        assert!(data.get("beforeManualMatch").is_none());
        assert_eq!(fs::read(store.path(&item)?)?, b"local.jar");
    }
    Ok(())
}
