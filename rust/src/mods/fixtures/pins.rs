use super::*;

fn edge(project: &str, version: &str) -> catalog::Dependency {
    catalog::Dependency {
        dependency_type: "required".into(),
        project_id: (!project.is_empty()).then(|| project.into()),
        version_id: (!version.is_empty()).then(|| version.into()),
        ..Default::default()
    }
}

fn release(base: &Release, project: &str, id: &str, number: &str) -> Release {
    Release {
        project: project.into(),
        id: id.into(),
        name: format!("{project} {number}"),
        file: format!("{project}-{number}.jar"),
        number: number.into(),
        ..base.clone()
    }
}

fn ask(r: &Release, side: Location) -> Request {
    Request {
        release: r.clone(),
        mc: "1.21.1".into(),
        loader: "fabric".into(),
        target: vec![side],
        optional: vec![],
    }
}

#[test]
fn a_paired_client_reuses_a_required_library_by_verified_bytes_even_when_renamed() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let job = Job::default();
    let web = Web::new(&root)?;
    let store = Store::new(&root, Kind::Client);
    let mut addon = cached(&root)?;
    let mut library = release(&addon, "support", "supportV2", "2.0");
    let bytes = b"library from the pack";
    library.artifact.sha512 = Some(hex::encode(Sha512::digest(bytes)));
    library.artifact.size = Some(bytes.len() as u64);
    library.dependencies = vec![edge("suppliedByPack", "v3")];
    addon.dependencies = vec![edge("support", "supportV2")];
    let file = root.dir("mods")?.child("renamed.jar")?;
    fs::write(&file, bytes)?;
    let mut items = store.list(Location::Mods, &job)?;
    items[0].managed = true;
    let request = ask(&addon, Location::Mods);
    let plan = |items: Vec<Item>, dependency: &Release| {
        let mut installed = std::collections::HashMap::from([(Location::Mods, items)]);
        store.propose_from(
            &web,
            &request,
            &job,
            &mut installed,
            std::slice::from_ref(dependency),
            |_, _| true,
        )
    };
    let mut plain = library.clone();
    plain.dependencies.clear();
    let valid = plan(items.clone(), &plain)?;
    assert_eq!(
        valid.groups[0].files.len(),
        1,
        "the pack already supplies the library"
    );
    assert_eq!(plan(items.clone(), &library)?.groups[0].files.len(), 1);
    let mut disabled = items.clone();
    disabled[0].enabled = false;
    assert_eq!(plan(disabled, &plain)?.groups[0].files.len(), 2);
    fs::write(&file, vec![b'x'; bytes.len()])?;
    assert_eq!(
        plan(items, &plain)?.groups[0].files.len(),
        2,
        "size alone is not proof"
    );
    assert!(store.apply(&web, &valid, &job).is_err());
    assert!(!root.child("mods/new.jar")?.exists());
    fs::write(&file, bytes)?;
    store.apply(&web, &valid, &job)?;
    assert_eq!(fs::read(&file)?, bytes);
    assert_eq!(store.list(Location::Mods, &job)?.len(), 2);
    Ok(())
}

fn shared_scan(
    root: &Root,
    items: &[Item],
    second_has_update: bool,
) -> Result<Vec<(Item, Release)>> {
    let base = cached(root)?;
    let mut fetched = std::collections::HashSet::new();
    updates_with(root, items, &Job::default(), |project, _| {
        assert!(fetched.insert(project.to_owned()), "repeated lookup");
        let build = |id: &str, pin: &str| {
            let mut r = release(&base, project, id, id);
            if !pin.is_empty() {
                r.dependencies = vec![edge(if project == "alpha" { "library" } else { "" }, pin)];
            }
            r
        };
        let old = build("previous", "lib1");
        Ok(match project {
            "alpha" => vec![
                build("a3", "lib3"),
                build("a2", "lib2"),
                old,
                build("a0", "lib1"),
            ],
            "bravo" if second_has_update => vec![build("b2", "lib2"), old],
            "bravo" => vec![old],
            "library" => ["lib4", "lib3", "lib2", "lib1"]
                .map(|id| build(id, ""))
                .to_vec(),
            _ => vec![build("new", "")],
        })
    })
}

#[test]
fn linked_scan_chooses_the_newest_common_upgrade_in_either_order_and_stops_afterwards() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    for project in ["alpha", "bravo", "library", "unrelated"] {
        seed(&root, &format!("{project}.jar"), project)?;
    }
    let mut items = Store::new(&root, Kind::Server).list(Location::Mods, &Job::default())?;
    let ids = |items: &[Item], other| -> Result<Vec<String>> {
        let mut found = shared_scan(&root, items, other)?
            .into_iter()
            .map(|(_, v)| v.id)
            .collect::<Vec<_>>();
        found.sort();
        Ok(found)
    };
    for _ in 0..2 {
        assert_eq!(ids(&items, true)?, ["a2", "b2", "new"]);
        assert_eq!(
            ids(&items, false)?,
            ["new"],
            "never go back to a0 or break the other mod"
        );
        items.reverse();
    }
    ignore(&root, "alpha.jar", Some(("a2", "a2")))?;
    assert_eq!(ids(&items, true)?, ["new"]);
    ignore(&root, "alpha.jar", None)?;
    for item in &mut items {
        item.version_id = match item.project_id.as_str() {
            "alpha" => "a2",
            "bravo" => "b2",
            "library" => "lib2",
            _ => "previous",
        }
        .into();
    }
    assert_eq!(
        ids(&items, true)?,
        ["new"],
        "the unworkable newest release must not keep coming back"
    );
    Ok(())
}

#[test]
fn linked_scan_never_couples_unrelated_sides_or_disabled_peers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let client = root.dir("client")?;
    seed(&root, "alpha.jar", "alpha")?;
    seed(&client, "bravo.jar", "bravo")?;
    seed(&client, "library.jar", "library")?;
    let store = Store::new(&root, Kind::Server);
    let mut items = store.list(Location::Mods, &Job::default())?;
    items.extend(store.list(Location::Shared, &Job::default())?);
    let alpha = |items: &[Item]| -> Result<String> {
        Ok(shared_scan(&root, items, true)?
            .into_iter()
            .find(|(m, _)| m.project_id == "alpha")
            .unwrap()
            .1
            .id)
    };
    assert_eq!(alpha(&items)?, "a3");
    items[0].location = Location::Shared;
    assert_eq!(alpha(&items)?, "a2");
    items
        .iter_mut()
        .find(|m| m.project_id == "bravo")
        .unwrap()
        .enabled = false;
    assert_eq!(alpha(&items)?, "a3");
    Ok(())
}

#[test]
fn linked_changes_follow_a_shared_chain_but_leave_unrelated_mods_and_sides_out() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let web = Web::new(&root)?;
    let store = Store::new(&root, Kind::Server);
    for id in ["alpha", "beta", "gamma", "other", "fixed", "unrelated"] {
        seed(&root, &format!("{id}.jar"), id)?;
    }
    seed(&root.dir("client")?, "outside.jar", "outside")?;
    let mut items = store.list(Location::Mods, &Job::default())?;
    items.extend(store.list(Location::Shared, &Job::default())?);
    let base = cached(&root)?;
    let offers = items
        .iter()
        .map(|item| {
            let id = &item.project_id;
            let mut current = release(&base, id, "previous", "1");
            let mut next = release(&base, id, &format!("{id}2"), "2");
            match id.as_str() {
                "alpha" | "outside" => next.dependencies = vec![edge("left", "l2")],
                "beta" => next.dependencies = vec![edge("left", "l2"), edge("right", "r2")],
                "gamma" => next.dependencies = vec![edge("right", "r2")],
                "other" => next.dependencies = vec![edge("left", "")],
                "fixed" => {
                    current.dependencies = vec![catalog::Dependency {
                        dependency_type: "incompatible".into(),
                        ..edge("left", "l2")
                    }]
                }
                _ => {}
            }
            web.requirements.remember(&current);
            (item.clone(), next)
        })
        .collect::<Vec<_>>();
    let groups = rows::linked_groups(&web, &items, &offers);
    assert_eq!(groups.len(), 4);
    for row in rows::group(&items) {
        let item = &items[row.index];
        let token = row.review(&items)?;
        let version = &offers[row.index].1.id;
        let linked = rows::review_linked(&web, &items, &offers, &token, version);
        if matches!(
            item.project_id.as_str(),
            "alpha" | "beta" | "gamma" | "fixed"
        ) {
            let changes = linked?;
            assert_eq!(changes.len(), 4);
            assert_eq!(changes[0].0.project_id, item.project_id);
            assert!(
                changes
                    .iter()
                    .all(|(m, _)| groups.contains_key(&rows::key(m)))
            );
        } else {
            assert!(linked.is_err());
        }
        assert!(rows::review_linked(&web, &items, &offers, &token, "stale").is_err());
        let mut changed = items.clone();
        changed[row.index].enabled = false;
        assert!(rows::review_linked(&web, &changed, &offers, &token, version).is_err());
    }
    for start in ["alpha", "beta", "gamma", "fixed", "other", "outside"] {
        let first = offers
            .iter()
            .find(|(m, _)| m.project_id == start)
            .unwrap()
            .clone();
        let linked = rows::linked_updates(&web, &items, &offers, first);
        let mut ids = linked
            .iter()
            .map(|(item, _)| item.project_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids[0], start);
        ids.sort();
        if matches!(start, "other" | "outside") {
            assert_eq!(ids, [start]);
        } else {
            assert_eq!(ids, ["alpha", "beta", "fixed", "gamma"]);
        }
    }
    Ok(())
}

#[test]
fn linked_changes_recheck_the_parent_match_before_committing_any_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let web = Web::new(&root)?;
    let job = Job::default();
    let store = Store::new(&root, Kind::Server);
    let base = cached(&root)?;
    seed(&root, "First.jar", "one")?;
    seed(&root, "Second.jar", "two")?;
    let requests =
        ["one", "two"].map(|id| ask(&release(&base, id, &format!("{id}2"), "2"), Location::Mods));
    let plan = store.propose_updates(&web, &requests, &job)?;
    ensure!(plan.conflicts.is_empty());
    write_json(
        &root.child("minecraft-core-manifests/Second.jar.json")?,
        &json!({"projectId":"reassigned","versionId":"previous"}),
    )?;
    assert!(store.apply(&web, &plan, &job).is_err());
    for file in ["First.jar", "Second.jar"] {
        assert_eq!(
            fs::read(root.child(&format!("mods/{file}"))?)?,
            file.as_bytes()
        );
    }
    for file in ["one-2.jar", "two-2.jar"] {
        assert!(!root.child(&format!("mods/{file}"))?.exists());
    }
    Ok(())
}

#[test]
fn exact_requirements_are_scoped_transitive_and_fail_closed_on_conflicting_requests() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let job = Job::default();
    let base = cached(&root)?;
    let mut app = release(&base, "widget", "w2", "2.0");
    let mut lib = release(&base, "library", "lib2", "2.1");
    let util = release(&base, "util", "util2", "2.0");
    let mut extra = release(&base, "other", "other2", "2.0");
    let installed = vec![
        ("library".into(), "lib1".into()),
        ("util".into(), "util1".into()),
    ];
    let solve = |roots: &[&Release], reviewed: &[Release], present| {
        catalog::dependencies_for(&web, roots, reviewed, present, "1.21.1", "fabric", &job)
    };
    let present = || catalog::Installed::Review(&installed);
    for dep in [
        edge("library", ""),
        edge("library", "lib1"),
        edge("", "lib1"),
    ] {
        app.dependencies = vec![dep];
        let plan = solve(&[&app], &[], present())?;
        assert!(plan.required.is_empty() && plan.conflicts.is_empty());
    }
    app.dependencies = vec![edge("library", "lib2")];
    let blocked = solve(&[&app], &[], catalog::Installed::Fixed(&installed))?;
    assert_eq!(blocked.conflicts.len(), 1);
    assert!(blocked.required.is_empty());
    lib.dependencies = vec![edge("", "util2")];
    let known = [lib.clone(), util.clone()];
    let tree = solve(&[&app], &known, present())?;
    assert_eq!(
        tree.required
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["lib2", "util2"]
    );
    assert!(tree.conflicts.is_empty());
    let mut bad = lib.clone();
    bad.project = "different".into();
    assert!(solve(&[&app], &[bad], present()).is_err());
    let mut bad = lib.clone();
    bad.loaders = vec!["forge".into()];
    assert!(solve(&[&app], &[bad], present()).is_err());
    extra.dependencies = vec![edge("library", "lib1")];
    for roots in [[&app, &extra], [&extra, &app]] {
        let conflict = solve(&roots, &known, present())?;
        assert!(
            !conflict.conflicts.is_empty(),
            "A satisfied old pin was lost"
        );
        assert!(!conflict.conflicts.join(" ").contains("lib1"));
    }
    Ok(())
}

#[test]
fn both_sides_of_one_visible_row_obey_their_own_version_only_requirements() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let job = Job::default();
    let client = root.dir("client")?;
    for side in [&root, &client] {
        seed(side, "library.jar", "library")?;
    }
    seed(&client, "parent.jar", "widget")?;
    let store = Store::new(&root, Kind::Server);
    let mut rows = store.list(Location::Mods, &job)?;
    rows.extend(store.list(Location::Shared, &job)?);
    let base = cached(&root)?;
    let mut widget = release(&base, "widget", "previous", "1");
    widget.dependencies = vec![edge("", "lib2")];
    let scan = |rows: &[Item]| {
        updates_with(&root, rows, &job, |id, _| {
            Ok(if id == "widget" {
                vec![widget.clone()]
            } else {
                vec![
                    release(&base, "library", "lib3", "3"),
                    release(&base, "library", "lib2", "2"),
                ]
            })
        })
    };
    assert!(scan(&rows)?.is_empty());
    rows.reverse();
    assert!(scan(&rows)?.is_empty());
    rows.iter_mut()
        .find(|item| item.project_id == "widget")
        .unwrap()
        .enabled = false;
    let offers = scan(&rows)?;
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].1.id, "lib3");
    Ok(())
}

#[test]
fn bulk_cannot_break_an_existing_requirement_or_overwrite_another_selected_version() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let job = Job::default();
    let store = Store::new(&root, Kind::Server);
    let side = Location::Mods;
    seed(&root, "Widget.jar", "widget")?;
    seed(&root, "CoreLib.jar", "library")?;
    let base = cached(&root)?;
    let mut widget = release(&base, "widget", "w2", "2");
    let library = release(&base, "library", "lib2", "2");
    widget.dependencies = vec![edge("library", "previous")];
    for requests in [
        [ask(&widget, side), ask(&library, side)],
        [ask(&library, side), ask(&widget, side)],
    ] {
        let plan = store.propose_updates(&web, &requests, &job)?;
        assert!(
            !plan.conflicts.is_empty(),
            "Bulk replaced a version required by another selected mod"
        );
        assert!(store.apply(&web, &plan, &job).is_err());
        assert!(
            root.child("mods/Widget.jar")?.is_file() && root.child("mods/CoreLib.jar")?.is_file()
        );
    }
    Ok(())
}

#[test]
fn another_installed_mod_can_block_a_change_only_where_it_runs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let job = Job::default();
    let web = Web::new(&root)?;
    let store = Store::new(&root, Kind::Server);
    let client = root.dir("client")?;
    seed(&client, "Other.jar", "other")?;
    seed(&client, "CoreLib.jar", "library")?;
    seed(&root, "CoreLib.jar", "library")?;
    seed(&client, "Widget.jar", "widget")?;
    let base = cached(&root)?;
    let mut other = release(&base, "other", "previous", "1");
    let mut widget = release(&base, "widget", "w2", "2");
    let lib = release(&base, "library", "lib2", "2");
    widget.dependencies = vec![edge("library", "lib2")];
    for dep in [
        edge("library", "previous"),
        edge("", "previous"),
        catalog::Dependency {
            dependency_type: "incompatible".into(),
            ..edge("library", "lib2")
        },
    ] {
        other.dependencies = vec![dep];
        web.requirements.remember(&other);
        assert!(
            store
                .propose(&web, &ask(&lib, Location::Mods), &job)?
                .conflicts
                .is_empty()
        );
        let plan = store.propose(&web, &ask(&lib, Location::Shared), &job)?;
        assert!(
            plan.conflicts
                .iter()
                .any(|s| s.contains("Other") && s.contains("CoreLib"))
        );
        let plan = store.propose_updates(
            &web,
            &[ask(&widget, Location::Shared), ask(&lib, Location::Shared)],
            &job,
        )?;
        assert!(!plan.conflicts.is_empty());
        assert!(store.apply(&web, &plan, &job).is_err());
    }
    other.dependencies.clear();
    web.requirements.remember(&other);
    for requests in [
        [ask(&widget, Location::Shared), ask(&lib, Location::Shared)],
        [ask(&lib, Location::Shared), ask(&widget, Location::Shared)],
    ] {
        let plan = store.propose_updates(&web, &requests, &job)?;
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        assert_eq!(plan.groups.iter().flat_map(|g| &g.files).count(), 2);
        assert_eq!(plan.dependency_replacements.len(), 1);
        assert!(plan.dependency_replacements[0].enabled);
        let rows = store.list(Location::Shared, &job)?;
        for request in requests {
            let mut item = rows
                .iter()
                .find(|m| m.project_id == request.release.project)
                .unwrap()
                .clone();
            assert!(plan.covers_update(&item, &request));
            item.sha256.push('a');
            assert!(!plan.covers_update(&item, &request));
        }
    }
    Ok(())
}

#[test]
fn an_enabled_library_can_be_replaced_only_for_a_reviewed_exact_requirement() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let client = root.dir("client")?;
    let store = Store::new(&root, Kind::Server);
    let web = Web::new(&root)?;
    let job = Job::default();
    seed(&client, "Widget.jar", "widget")?;
    seed(&client, "CoreLib.jar", "library")?;
    seed(&root, "CoreLib.jar", "library")?;
    let rows = store.list(Location::Shared, &job)?;
    let base = cached(&root)?;
    let mut widget = release(&base, "widget", "w2", "2.0");
    let library = release(&base, "library", "lib2", "2.1");
    let plan = |parent: &Release, items: &[Item]| {
        let mut plan = Proposal::default();
        plan.review_group(
            Group {
                location: Location::Shared,
                files: vec![parent.clone(), library.clone()],
                replace: items.iter().find(|m| m.project_id == "widget").cloned(),
            },
            items,
        );
        plan
    };
    for dep in [
        edge("library", ""),
        edge("other", "lib2"),
        edge("library", "lib3"),
    ] {
        widget.dependencies = vec![dep];
        assert!(!plan(&widget, &rows).conflicts.is_empty());
    }
    widget.dependencies = vec![edge("library", "lib2")];
    let index = rows.iter().position(|m| m.project_id == "library").unwrap();
    for problem in [
        "duplicate",
        "managed",
        "unknown version",
        "filename collision",
    ] {
        let mut altered = rows.clone();
        match problem {
            "duplicate" => altered.push(rows[index].clone()),
            "managed" => altered[index].managed = true,
            "unknown version" => altered[index].version_id.clear(),
            _ => altered.push(Item {
                file: library.file.clone(),
                project_id: "elsewhere".into(),
                ..rows[index].clone()
            }),
        }
        assert!(!plan(&widget, &altered).conflicts.is_empty(), "{problem}");
    }
    let reviewed = plan(&widget, &rows);
    assert!(reviewed.conflicts.is_empty(), "{:?}", reviewed.conflicts);
    let old = client.child("mods/CoreLib.jar")?;
    let meta = client.child("minecraft-core-manifests/CoreLib.jar.json")?;
    let saved = fs::read(&meta)?;
    write_json(
        &meta,
        &json!({"projectId":"another","versionId":"previous"}),
    )?;
    assert!(store.apply(&web, &reviewed, &job).is_err());
    assert!(client.child("mods/Widget.jar")?.is_file() && old.is_file());
    fs::write(&meta, &saved)?;
    fs::write(&old, b"tampered")?;
    assert!(store.apply(&web, &reviewed, &job).is_err());
    assert!(!client.child("mods/widget-2.0.jar")?.exists());
    fs::write(&old, b"CoreLib.jar")?;
    let receipt = store.apply_review(&web, &reviewed, &job, false)?;
    assert_eq!(receipt.len(), 2);
    assert!(
        receipt
            .iter()
            .all(|change| change.previous.as_ref().is_some_and(|old| old.enabled))
    );
    assert!(!old.exists() && !meta.exists());
    assert!(client.child("mods/library-2.1.jar")?.is_file());
    assert_eq!(fs::read(root.child("mods/CoreLib.jar")?)?, b"CoreLib.jar");
    assert!(store.disabled()?.is_empty());
    Ok(())
}

#[test]
fn matching_updates_respect_the_parent_without_offering_a_conflicting_newer_library() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let client = root.dir("client")?;
    seed(&client, "parent.jar", "widget")?;
    seed(&client, "library.jar", "library")?;
    seed(&root, "server.jar", "library")?;
    let store = Store::new(&root, Kind::Server);
    let job = Job::default();
    let mut rows = store.list(Location::Shared, &job)?;
    rows.extend(store.list(Location::Mods, &job)?);
    let base = cached(&root)?;
    let mut widget = release(&base, "widget", "w2", "2");
    widget.dependencies = vec![edge("library", "lib2")];
    let lib = release(&base, "library", "lib2", "2");
    let newest = release(&base, "library", "lib3", "3");
    for fresh in [false, true] {
        if fresh {
            for item in &mut rows {
                if item.location == Location::Shared {
                    item.version_id = if item.project_id == "widget" {
                        "w2"
                    } else {
                        "lib2"
                    }
                    .into();
                }
            }
        }
        let mut calls = 0;
        let offers = updates_with(&root, &rows, &job, |id, _| {
            calls += 1;
            Ok(if id == "widget" {
                vec![widget.clone()]
            } else {
                vec![newest.clone(), lib.clone()]
            })
        })?;
        assert_eq!(calls, 2);
        assert!(
            offers
                .iter()
                .any(|(old, new)| old.location == Location::Mods && new.id == "lib3")
        );
        assert!(
            !offers
                .iter()
                .any(|(old, new)| old.location == Location::Shared && new.id == "lib3")
        );
        assert_eq!(offers.iter().any(|(_, new)| new.id == "w2"), !fresh);
        rows.reverse();
    }
    Ok(())
}

#[test]
#[ignore = "Publishes no data. Downloads four public Fabric releases into a temporary host."]
fn pinned_dependency_updates_legacy_client_pair_atomically() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let host = base.dir("host")?;
    let web = Web::new(&base.dir("profile")?)?;
    let request = super::seed_pinned_pair(&host, &web)?;
    let job = Job::observed();
    let store = Store::new(&host, Kind::Server);
    let check = |rows: &[Item]| {
        updates_with(&host, rows, &job, |project, kind| {
            let mut versions = crate::mods::pins::versions(
                &web,
                rows,
                project,
                kind,
                &request.mc,
                &request.loader,
            )?;
            // Replay the releases from the report even if newer builds have appeared.
            versions.retain(|v| {
                matches!(
                    v.id.as_str(),
                    "MwcLS51S" | "eRJU33Hp" | "sZbVsl2Q" | "tZQ3jqnf" | "PpYtWuMk"
                )
            });
            Ok(versions)
        })
    };
    let before = store.list(Location::Shared, &job)?;
    let offers = check(&before)?;
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].1.id, request.release.id);
    let plan = store.propose(&web, &request, &job)?;
    assert!(
        plan.conflicts.is_empty(),
        "Unexpected conflict: {:?}",
        plan.conflicts
    );
    let ids = plan
        .groups
        .iter()
        .flat_map(|g| g.files.iter().map(|f| f.id.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(ids, ["sZbVsl2Q", "tZQ3jqnf"]);
    let dir = host.dir("client/mods")?;
    assert!(dir.child("Iris_Shaders.jar")?.is_file() && dir.child("Sodium.jar")?.is_file());
    let changes = store.apply_review(&web, &plan, &job, false)?;
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|v| {
        v.previous
            .as_ref()
            .is_some_and(|old| old.enabled && old.location == Location::Shared)
    }));
    assert!(!dir.child("Iris_Shaders.jar")?.exists() && !dir.child("Sodium.jar")?.exists());
    let items = store.list(Location::Shared, &job)?;
    assert_eq!(items.len(), 2);
    for file in &plan.groups[0].files {
        assert!(file.artifact.matches(&dir.child(&file.file)?)?);
        assert!(items.iter().any(|m| m.version_id == file.id && m.enabled));
    }
    assert!(store.list(Location::Mods, &job)?.is_empty());
    assert!(check(&items)?.is_empty());
    let other = catalog::by_id(&web, "PpYtWuMk", "mod")?;
    let plan = store.propose(
        &web,
        &Request {
            release: other,
            ..request
        },
        &job,
    )?;
    assert!(
        plan.conflicts
            .iter()
            .any(|m| m.contains("Iris") && m.contains("Sodium"))
    );
    assert!(store.apply(&web, &plan, &job).is_err());
    eprintln!(
        "Both legacy files replaced with verified releases in Client Mods. Server Mods empty."
    );
    Ok(())
}
