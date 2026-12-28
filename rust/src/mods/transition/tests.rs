use super::*;
use crate::mods::fixtures::{cached, seed};
#[test]
fn staged_update_is_atomic_and_preserves_manual_and_disabled_files() -> Result<()> {
    let t = tempfile::tempdir()?;
    let home = Root::open(t.path())?;
    let root = home.dir("server")?;
    let web = Web::new(&home)?;
    let job = Job::default();
    seed(&root, "old.jar", "update")?;
    seed(&root, "missing.jar", "missing")?;
    seed(&root, "off.jar.disabled", "off")?;
    seed(&root, "manual.jar", "")?;
    root.dir("client/mods")?;
    root.dir("client/minecraft-core-manifests")?;
    for file in ["old.jar", "missing.jar"] {
        for path in [
            format!("mods/{file}"),
            format!("minecraft-core-manifests/{file}.json"),
        ] {
            fs::copy(root.child(&path)?, root.child(&format!("client/{path}"))?)?;
        }
    }
    let rt = Runtime::new("1.21.1", "fabric", "0.16.5")?;
    let mut requests = Vec::new();
    let review = Transition::build(&root, &rt, &web, &job, |id| {
        requests.push(id.to_string());
        match id {
            "update" => Ok(vec![cached(&home)?]),
            "missing" => Ok(vec![]),
            _ => anyhow::bail!("Unexpected request for {id}"),
        }
    })?;
    assert_eq!(requests.len(), 2);
    let summary = review.summary();
    for name in ["old.jar", "new.jar", "missing.jar", "manual.jar"] {
        assert!(summary.contains(name), "{summary}");
    }
    assert!(!summary.contains("off.jar"));
    let stage = |job: &Job| -> Result<()> {
        let mut batch = Batch::start(&root)?;
        batch.put("version.txt", b"1.21.1")?;
        review.stage(&mut batch, &root, &rt, &web, job)?;
        assert!(root.child("mods/old.jar")?.is_file());
        batch.commit(job)
    };
    let cancel = Job::default();
    cancel.cancel();
    assert!(stage(&cancel).is_err());
    assert!(!root.child("version.txt")?.exists());
    assert!(
        !root
            .child("minecraft-core-configs/replaced-shared-files.json")?
            .exists()
    );
    stage(&job)?;
    for dir in ["mods", "client/mods"] {
        assert!(root.child(&format!("{dir}/new.jar"))?.is_file());
        assert!(!root.child(&format!("{dir}/old.jar"))?.exists());
        assert!(
            root.child(&format!("{dir}/missing.jar.disabled"))?
                .is_file()
        );
        assert!(!root.child(&format!("{dir}/missing.jar"))?.exists());
    }
    let store = Store::new(&root, Kind::Server);
    assert!(store.disabled()?.contains(&json!("missing.jar")));
    assert!(
        store
            .list(Location::Mods, &job)?
            .iter()
            .any(|i| i.version_id == "new" && i.enabled)
    );
    assert_eq!(fs::read(root.child("mods/manual.jar")?)?, b"manual.jar");
    assert_eq!(
        fs::read(root.child("mods/off.jar.disabled")?)?,
        b"off.jar.disabled"
    );
    assert!(root.child("version.txt")?.is_file());
    // A runtime upgrade must remember replacements just like a library update.
    // An actual server-side JAR remains visible because the loader sees it too.
    for dir in ["mods", "client/mods"] {
        fs::write(root.child(&format!("{dir}/old.jar"))?, b"old.jar")?;
    }
    assert!(
        !store
            .list(Location::Shared, &job)?
            .iter()
            .any(|i| i.file == "old.jar")
    );
    assert!(
        store
            .list(Location::Mods, &job)?
            .iter()
            .any(|i| i.file == "old.jar")
    );
    Ok(())
}

#[test]
fn incorrect_catalog_data_offline_errors_and_stale_reviews_leave_originals() -> Result<()> {
    let t = tempfile::tempdir()?;
    let home = Root::open(t.path())?;
    let root = home.dir("server")?;
    let web = Web::new(&home)?;
    let job = Job::default();
    let rt = Runtime::new("1.21.1", "fabric", "0.16.5")?;
    seed(&root, "example.jar", "missing")?;
    assert!(
        Transition::build(&root, &rt, &web, &job, |_| anyhow::bail!(
            "Provider offline"
        ))
        .is_err()
    );
    assert!(Transition::build(&root, &rt, &web, &job, |_| Ok(vec![cached(&home)?])).is_err());
    let review = Transition::build(&root, &rt, &web, &job, |_| Ok(vec![]))?;
    let mut batch = Batch::start(&root)?;
    assert!(
        review
            .stage(
                &mut batch,
                &root,
                &Runtime::new("1.20.1", "fabric", "0.16.5")?,
                &web,
                &job
            )
            .is_err()
    );
    seed(&root, "added.jar", "")?;
    assert!(review.stage(&mut batch, &root, &rt, &web, &job).is_err());
    assert_eq!(fs::read(root.child("mods/example.jar")?)?, b"example.jar");
    Ok(())
}

#[test]
fn loader_build_change_preserves_both_mod_sets_without_catalog_lookups() -> Result<()> {
    let t = tempfile::tempdir()?;
    let home = Root::open(t.path())?;
    let root = home.dir("server")?;
    let web = Web::new(&home)?;
    let job = Job::default();
    let mut server = crate::profile::Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric-loader".into()),
        loader_version: Some("0.16.5".into()),
        ..Default::default()
    };
    server.save(&root)?;
    seed(&root, "old.jar", "update")?;
    seed(&root, "manual.jar", "")?;
    seed(&root, "off.jar.disabled", "off")?;
    root.dir("client/mods")?;
    root.dir("client/minecraft-core-manifests")?;
    for path in ["mods/old.jar", "minecraft-core-manifests/old.jar.json"] {
        fs::copy(root.child(path)?, root.child(&format!("client/{path}"))?)?;
    }
    for build in ["0.16.6", "0.16.4"] {
        let target = Runtime::new("1.21.1", "fabric", build)?;
        let review = Transition::build(&root, &target, &web, &job, |id| {
            anyhow::bail!("Loader change requested a mod update for {id}")
        })?;
        assert_eq!(review.rows.len(), 3);
        assert!(
            review
                .rows
                .iter()
                .all(|row| matches!(row.decision, Decision::Keep))
        );
        assert!(review.required.is_empty());
        let mut batch = Batch::start(&root)?;
        batch.put("loader-build.txt", build.as_bytes())?;
        review.stage(&mut batch, &root, &target, &web, &job)?;
        batch.commit(&job)?;
        review.validate(&root, &target, &job)?;
    }
    for target in [
        Runtime::new("1.21.2", "fabric", "0.16.6")?,
        Runtime::new("1.21.1", "quilt", "0.27.1")?,
    ] {
        let mut checked = false;
        Transition::build(&root, &target, &web, &job, |_| {
            checked = true;
            Ok(vec![])
        })?;
        assert!(checked, "Game or loader family changes must review mods");
    }
    let target = Runtime::new("1.21.1", "fabric", "0.16.6")?;
    let review = Transition::review(&root, &target, &web, &job)?;
    fs::write(root.child("client/mods/old.jar")?, b"external edit")?;
    assert!(review.validate(&root, &target, &job).is_err());
    Ok(())
}
