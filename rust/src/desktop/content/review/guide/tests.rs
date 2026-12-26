use super::*;

fn sample(sides: &[Location]) -> (Request, Proposal, Projects) {
    let release = |id: &str| Release {
        kind: "mod".into(),
        project: id.into(),
        id: format!("{id}1"),
        file: format!("{id}.jar"),
        ..Default::default()
    };
    let request = Request {
        release: release("main"),
        mc: "1.21.1".into(),
        loader: "fabric".into(),
        optional: vec![],
        target: sides.to_vec(),
    };
    let plan = Proposal {
        groups: sides
            .iter()
            .map(|&location| mods::Group {
                location,
                files: vec![request.release.clone(), release("library")],
                replace: None,
            })
            .collect(),
        ..Default::default()
    };
    let projects = ["main", "library"]
        .map(|id| {
            (
                id.to_owned(),
                Project {
                    id: id.into(),
                    project_type: "mod".into(),
                    title: id.into(),
                    client_side: "required".into(),
                    server_side: "required".into(),
                },
            )
        })
        .into();
    (request, plan, projects)
}

#[test]
fn only_two_sided_libraries_on_a_single_host_target_offer_an_extra_copy() {
    for (side, label) in [
        (Location::Mods, Side::Server),
        (Location::Shared, Side::Client),
    ] {
        let (request, plan, mut projects) = sample(&[side]);
        let host = Guide::build(&plan, &request, Kind::Server, projects.clone());
        assert_eq!(host.rows[0].choice, None);
        assert_eq!(host.rows[1].choice, Some(label));
        let player = Guide::build(&plan, &request, Kind::Client, projects.clone());
        assert!(player.rows.iter().all(|r| r.choice.is_none()));
        projects.get_mut("library").unwrap().client_side = "unsupported".into();
        let one = Guide::build(&plan, &request, Kind::Server, projects.clone());
        assert!(one.rows.iter().all(|r| r.choice.is_none()));
        projects.remove("library");
        let unknown = Guide::build(&plan, &request, Kind::Server, projects);
        assert!(unknown.rows.iter().all(|r| r.choice.is_none()));
    }
    let (request, plan, projects) = sample(&[Location::Unassigned]);
    let stored = Guide::build(&plan, &request, Kind::Server, projects);
    assert!(stored.rows.iter().all(|r| r.choice.is_none()));
}

#[test]
fn both_is_one_requirement_even_if_installed_in_two_places() {
    let (request, mut plan, projects) = sample(&[Location::Mods, Location::Shared]);
    let guide = Guide::build(&plan, &request, Kind::Server, projects.clone());
    assert_eq!(guide.rows.len(), 2);
    assert_eq!(guide.required, 1);
    assert_eq!(guide.suggestion, Some(Side::Both));
    assert!(
        guide
            .rows
            .iter()
            .all(|r| r.target == Side::Both && r.choice.is_none())
    );
    // The server already has this dependency, so only the player copy is pending.
    plan.groups[0].files.truncate(1);
    let guide = Guide::build(&plan, &request, Kind::Server, projects);
    assert_eq!(guide.rows[0].target, Side::Both);
    assert_eq!(guide.rows[1].support, Some(Side::Both));
    assert_eq!(guide.rows[1].target, Side::Client);
    assert!(guide.warning.is_none());
}

#[test]
fn a_missing_listing_does_not_claim_support_or_recommend_a_location() {
    let (request, plan, mut projects) = sample(&[Location::Mods]);
    projects.remove("library");
    let guide = Guide::build(&plan, &request, Kind::Client, projects);
    assert_eq!(guide.rows[1].title, "library.jar");
    assert_eq!(guide.rows[1].support, None);
    assert_eq!(guide.rows[1].target, Side::Client);
    assert_eq!(guide.suggestion, None);
    assert!(guide.warning.is_none());
}

#[test]
fn a_side_specific_library_warns_on_the_wrong_side_and_leaves_storage_alone() {
    let (request, mut plan, mut projects) = sample(&[Location::Mods]);
    let parent = projects.get_mut("main").unwrap();
    parent.server_side = "optional".into();
    parent.client_side = "optional".into();
    projects.get_mut("library").unwrap().server_side = "unsupported".into();
    let guide = Guide::build(&plan, &request, Kind::Server, projects.clone());
    assert!(guide.warning.is_some());
    assert_eq!(guide.rows[1].target, Side::Server);
    assert_eq!(guide.suggestion, Some(Side::Client));
    plan.groups[0].location = Location::Unassigned;
    let guide = Guide::build(&plan, &request, Kind::Server, projects.clone());
    assert!(guide.warning.is_none());
    assert_eq!(guide.rows[1].target, Side::Unassigned);
    assert_eq!(guide.suggestion, Some(Side::Client));
    projects.get_mut("main").unwrap().server_side = "required".into();
    let guide = Guide::build(&plan, &request, Kind::Server, projects);
    assert_eq!(
        guide.suggestion, None,
        "No common location meets both requirements"
    );
}

#[test]
fn an_optional_choice_becomes_required_only_when_another_file_needs_it() {
    let (mut request, mut plan, projects) = sample(&[Location::Shared]);
    request.optional.push(catalog::Dependency {
        project_id: Some("library".into()),
        dependency_type: "optional".into(),
        ..Default::default()
    });
    let guide = Guide::build(&plan, &request, Kind::Server, projects.clone());
    assert_eq!(guide.required, 0);
    assert_eq!(guide.rows[1].role, Role::Optional);
    plan.groups[0].files[0]
        .dependencies
        .push(catalog::Dependency {
            version_id: Some("library1".into()),
            dependency_type: "required".into(),
            ..Default::default()
        });
    let guide = Guide::build(&plan, &request, Kind::Server, projects);
    assert_eq!(guide.required, 1);
    assert_eq!(guide.rows[1].role, Role::Required);
}

#[test]
fn unassigned_and_server_copies_do_not_turn_into_a_client_install() {
    let (request, plan, projects) = sample(&[Location::Mods, Location::Unassigned]);
    let guide = Guide::build(&plan, &request, Kind::Server, projects);
    assert_eq!(guide.required, 1);
    assert!(guide.rows.iter().any(|r| r.target == Side::Server));
    assert!(guide.rows.iter().any(|r| r.target == Side::Unassigned));
    assert!(guide.rows.iter().all(|r| r.target != Side::Both));
}

#[test]
fn no_catalog_work_for_single_files_or_when_switching_back_to_a_previous_target() -> Result<()> {
    let (request, plan, projects) = sample(&[Location::Mods, Location::Shared]);
    let mut single = plan.clone();
    for group in &mut single.groups {
        group.files.truncate(1);
    }
    let job = Job::default();
    let never = |_: &[&str]| -> Result<Vec<Project>> { panic!("Unnecessary lookup") };
    let direct = Guide::with_metadata(
        &mods::Copies::default(),
        &single,
        &request,
        Kind::Server,
        Projects::new(),
        &job,
        never,
    )?;
    assert!(direct.rows.is_empty());
    let cached = Guide::with_metadata(
        &mods::Copies::default(),
        &single,
        &request,
        Kind::Server,
        projects,
        &job,
        never,
    )?;
    let back = Guide::with_metadata(
        &mods::Copies::default(),
        &plan,
        &request,
        Kind::Server,
        cached.projects,
        &job,
        never,
    )?;
    assert_eq!(back.suggestion, Some(Side::Both));
    Ok(())
}

#[test]
fn optional_names_share_the_dependency_lookup_even_without_other_files() -> Result<()> {
    let (request, mut plan, _) = sample(&[Location::Shared]);
    plan.groups[0].files.truncate(1);
    plan.optional.push(catalog::Dependency {
        project_id: Some("extra".into()),
        dependency_type: "optional".into(),
        ..Default::default()
    });
    let guide = Guide::with_metadata(
        &mods::Copies::default(),
        &plan,
        &request,
        Kind::Server,
        Projects::new(),
        &Job::default(),
        |ids| {
            assert_eq!(ids, ["extra"]);
            Ok(vec![Project {
                id: "extra".into(),
                title: "Optional Library".into(),
                project_type: "mod".into(),
                ..Default::default()
            }])
        },
    )?;
    assert_eq!(
        guide.projects.get("extra").map(|p| p.title.as_str()),
        Some("Optional Library")
    );
    assert!(guide.rows.is_empty());
    Ok(())
}

#[test]
fn a_failed_or_unrelated_catalog_response_cannot_change_the_install_plan() -> Result<()> {
    let (request, plan, mut projects) = sample(&[Location::Shared]);
    projects.remove("library");
    for offline in [true, false] {
        let guide = Guide::with_metadata(
            &mods::Copies::default(),
            &plan,
            &request,
            Kind::Server,
            projects.clone(),
            &Job::default(),
            |ids| {
                assert_eq!(ids, ["library"]);
                if offline {
                    anyhow::bail!("catalog offline");
                }
                Ok(vec![
                    Project {
                        id: "other".into(),
                        project_type: "mod".into(),
                        ..Default::default()
                    },
                    Project {
                        id: "library".into(),
                        project_type: "modpack".into(),
                        ..Default::default()
                    },
                ])
            },
        )?;
        assert_eq!(guide.rows[1].title, "library.jar");
        assert_eq!(guide.rows[1].target, Side::Client);
        assert_eq!(guide.rows[1].support, None);
        assert_eq!(guide.projects.len(), 1);
        assert_eq!(guide.required, 1);
    }
    Ok(())
}

#[test]
fn a_large_review_batches_unique_project_ids_and_handles_cancellation() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (request, mut plan, projects) = sample(&[Location::Mods, Location::Shared]);
    let count = catalog::PROJECT_BATCH_SIZE + 1;
    for group in &mut plan.groups {
        group.files.extend((0..count).map(|i| Release {
            project: format!("mod{i}"),
            id: format!("release{i}"),
            ..Default::default()
        }));
    }
    let calls = AtomicUsize::new(0);
    let job = Job::default();
    let guide = Guide::with_metadata(
        &mods::Copies::default(),
        &plan,
        &request,
        Kind::Server,
        projects.clone(),
        &job,
        |ids| {
            calls.fetch_add(1, Ordering::Relaxed);
            assert!(ids.len() <= catalog::PROJECT_BATCH_SIZE);
            assert!(!ids.contains(&"main") && !ids.contains(&"library"));
            Ok(ids
                .iter()
                .map(|id| Project {
                    id: (*id).into(),
                    ..projects["library"].clone()
                })
                .collect())
        },
    )?;
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert_eq!(guide.required, count + 1);
    assert!(guide.rows.iter().all(|r| r.support == Some(Side::Both)));
    job.cancel();
    assert!(
        Guide::with_metadata(
            &mods::Copies::default(),
            &plan,
            &request,
            Kind::Server,
            projects,
            &job,
            |_| panic!("Cancelled")
        )
        .is_err()
    );
    Ok(())
}
