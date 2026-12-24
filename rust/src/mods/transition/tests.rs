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
