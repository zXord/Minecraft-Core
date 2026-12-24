use super::*;
use catalog::Dependency;

fn library(project: &str) -> Release {
    Release {
        kind: "mod".into(),
        id: format!("{project}1"),
        project: project.into(),
        file: format!("{project}.jar"),
        mc: vec!["1.21.1".into()],
        loaders: vec!["fabric".into()],
        ..Default::default()
    }
}

fn dependency(project: &str) -> Dependency {
    Dependency {
        project_id: Some(project.into()),
        dependency_type: "required".into(),
        ..Default::default()
    }
}

fn plan(origin: Location) -> (Request, Proposal) {
    let mut parent = library("parent");
    let mut first = library("first");
    let mut second = library("second");
    parent.dependencies = vec![dependency("first"), dependency("second")];
    first.dependencies.push(dependency("common"));
    second.dependencies.push(Dependency {
        version_id: Some("common1".into()),
        dependency_type: "required".into(),
        ..Default::default()
    });
    first.dependencies.push(Dependency {
        dependency_type: "optional".into(),
        ..dependency("second")
    });
    let request = Request {
        release: parent.clone(),
        mc: "1.21.1".into(),
        loader: "fabric".into(),
        optional: vec![],
        target: vec![origin],
    };
    let plan = Proposal {
        groups: vec![Group {
            location: origin,
            files: vec![parent, first, second, library("common")],
            replace: None,
        }],
        ..Default::default()
    };
    (request, plan)
}

fn choose(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[test]
fn a_library_brings_its_own_requirements_once_on_either_side() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let job = Job::default();
    let store = Store::new(&root, Kind::Server);
    for (source, target) in [
        (Location::Shared, Location::Mods),
        (Location::Mods, Location::Shared),
    ] {
        let (request, mut plan) = plan(source);
        let one = Copies::resolve(
            &web,
            &request,
            &plan,
            choose(&["first1"]),
            Inventory::default(),
            &job,
        )?;
        let extra = one.group.unwrap();
        assert_eq!(extra.location, target);
        assert_eq!(
            extra
                .files
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["first1", "common1"]
        );
        let both = Copies::resolve(
            &web,
            &request,
            &plan,
            choose(&["first1", "second1"]),
            Inventory::default(),
            &job,
        )?;
        assert_eq!(plan.groups.len(), 1);
        both.confirm(&store, &mut plan, &job)?;
        assert_eq!(plan.groups.len(), 2);
        assert_eq!(plan.groups[0].location, source);
        assert_eq!(plan.groups[0].files.len(), 4);
        assert_eq!(plan.groups[1].location, target);
        assert_eq!(
            plan.groups[1]
                .files
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["first1", "second1", "common1"]
        );
        assert!(store.list(target, &job)?.is_empty());
    }
    Ok(())
}

#[test]
fn a_version_only_requirement_uses_the_installed_copy_and_detects_conflicts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let web = Web::new(&Root::open(tmp.path())?)?;
    let (request, mut plan) = plan(Location::Shared);
    let job = Job::default();
    let installed = Inventory(Arc::new(
        [Entry {
            project: "common".into(),
            version: "common1".into(),
            file: "common.jar".into(),
            sha256: "unchanged".into(),
            enabled: true,
        }]
        .into(),
    ));
    let copies = Copies::resolve(&web, &request, &plan, choose(&["second1"]), installed, &job)?;
    assert_eq!(copies.group.unwrap().files.len(), 1);
    let mut incompatible = library("common");
    incompatible.id = "common2".into();
    plan.groups[0].files.push(incompatible);
    plan.groups[0].files[2].dependencies[0].version_id = Some("common2".into());
    assert!(
        Copies::resolve(
            &web,
            &request,
            &plan,
            choose(&["common1", "second1"]),
            Inventory::default(),
            &job
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn a_copy_cannot_change_the_main_mod_or_override_another_copy() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let web = Web::new(&Root::open(tmp.path())?)?;
    let job = Job::default();
    let (request, mut plan) = plan(Location::Shared);
    for id in ["parent1", "not-in-review"] {
        assert!(
            Copies::resolve(
                &web,
                &request,
                &plan,
                choose(&[id]),
                Inventory::default(),
                &job
            )
            .is_err()
        );
    }
    for target in [
        vec![Location::Unassigned],
        vec![Location::Mods, Location::Shared],
    ] {
        let mut other = request.clone();
        other.target = target;
        assert!(
            Copies::resolve(
                &web,
                &other,
                &plan,
                choose(&["first1"]),
                Inventory::default(),
                &job
            )
            .is_err()
        );
    }
    for (project, file, enabled) in [
        ("first", "different.jar", true),
        ("", "FIRST.jar", true),
        ("common", "disabled.jar", false),
    ] {
        let existing = Inventory(Arc::new(
            [Entry {
                project: project.into(),
                version: "different1".into(),
                file: file.into(),
                sha256: "original".into(),
                enabled,
            }]
            .into(),
        ));
        assert!(
            Copies::resolve(&web, &request, &plan, choose(&["first1"]), existing, &job).is_err()
        );
    }
    job.cancel();
    assert!(
        Copies::resolve(
            &web,
            &request,
            &plan,
            choose(&["first1"]),
            Inventory::default(),
            &job
        )
        .is_err()
    );
    plan.groups[0].files[1]
        .dependencies
        .push(dependency("parent"));
    let err = Copies::resolve(
        &web,
        &request,
        &plan,
        choose(&["first1"]),
        Inventory::default(),
        &Job::default(),
    )
    .err()
    .unwrap();
    assert!(err.to_string().contains("main mod"), "{err}");
    Ok(())
}

#[test]
fn host_and_inventory_are_rechecked_before_changing_the_plan() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let (request, mut plan) = plan(Location::Shared);
    let job = Job::default();
    let copies = Copies::resolve(
        &web,
        &request,
        &plan,
        choose(&["first1"]),
        Inventory::default(),
        &job,
    )?;
    assert!(
        copies
            .clone()
            .confirm(&Store::new(&root, Kind::Client), &mut plan, &job)
            .is_err()
    );
    let file = root.dir("mods")?.child("added.jar")?;
    std::fs::write(&file, b"added after review")?;
    let err = copies
        .confirm(&Store::new(&root, Kind::Server), &mut plan, &job)
        .unwrap_err();
    assert!(err.to_string().contains("changed"), "{err}");
    assert_eq!(plan.groups.len(), 1);
    assert_eq!(std::fs::read(&file)?, b"added after review");
    Ok(())
}
