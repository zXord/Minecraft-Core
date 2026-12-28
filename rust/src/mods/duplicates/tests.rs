use super::*;
use crate::{mods::fixtures::duplicate_fixture, storage::write_json};

fn choice(store: &Store<'_>, location: Location, name: &str) -> Result<KeepCopy> {
    let mut items = store.list(location, &Job::default())?;
    let index = items.iter().position(|m| m.file == name).unwrap();
    Ok(KeepCopy {
        keep: items.remove(index),
        others: items,
    })
}

#[test]
fn one_decision_per_folder_and_only_for_enabled_personal_primary_ids() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let side = root.dir("client")?;
    for folder in [&root, &side] {
        duplicate_fixture(folder, "widget-a.jar", "1")?;
        duplicate_fixture(folder, "widget-b.jar", "2")?;
    }
    let job = Job::default();
    let store = Store::new(&root, Kind::Server);
    let a = choice(&store, Location::Shared, "widget-a.jar")?;
    let b = choice(&store, Location::Shared, "widget-b.jar")?;
    let host = choice(&store, Location::Mods, "widget-b.jar")?;
    let mut rows = vec![a.keep.clone(), b.keep.clone(), host.keep.clone()];
    let groups = duplicates(&rows);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[&0].as_ref(), &[0, 1]);
    rows[1].enabled = false;
    assert!(duplicates(&rows).is_empty());
    rows[1].enabled = true;
    rows[1].managed = true;
    assert!(duplicates(&rows).is_empty());
    rows[1].managed = false;
    rows[1].info.id = "independent".into();
    rows[1].info.provides.push("widget".into());
    assert!(duplicates(&rows).is_empty());
    assert!(store.keep_copies(&[a.clone(), b], &job).is_err());
    let cancelled = Job::default();
    cancelled.cancel();
    assert!(
        store
            .keep_copies(std::slice::from_ref(&a), &cancelled)
            .is_err()
    );
    assert_eq!(store.list(Location::Shared, &job)?.len(), 2);
    assert_eq!(store.keep_copies(&[a, host], &job)?, 2);
    assert_eq!(store.list(Location::Shared, &job)?[0].file, "widget-a.jar");
    assert_eq!(store.list(Location::Mods, &job)?[0].file, "widget-b.jar");
    Ok(())
}

#[test]
fn stale_reviews_never_retire_new_or_edited_or_newly_managed_files() -> Result<()> {
    for case in [
        "third",
        "swapped",
        "receipt",
        "managed",
        "collision",
        "disabled",
    ] {
        let t = tempfile::tempdir()?;
        let root = Root::open(t.path())?;
        duplicate_fixture(&root, "first.jar", "1")?;
        duplicate_fixture(&root, "last.jar", "2")?;
        let store = Store::new(&root, Kind::Client);
        let chosen = choice(&store, Location::Mods, "last.jar")?;
        let digest = &chosen.others[0].sha256;
        let saved = root.child(&format!(
            "minecraft-core-state/replaced-content/mods/{digest}/first.jar"
        ))?;
        let first = root.child("mods/first.jar")?;
        let last = root.child("mods/last.jar")?;
        match case {
            "third" => duplicate_fixture(&root, "third.jar", "3")?,
            "swapped" => duplicate_fixture(&root, "last.jar", "4")?,
            "receipt" => write_json(
                &root.child("minecraft-core-manifests/first.jar.json")?,
                &json!({"projectId":"changed"}),
            )?,
            "managed" => write_json(
                &root.child(".minecraft-core-synced-mods.json")?,
                &json!({"first.jar":digest}),
            )?,
            "collision" => {
                fs::create_dir_all(saved.parent().unwrap())?;
                fs::write(&saved, b"unique")?;
            }
            "disabled" => {
                fs::copy(&first, root.child("mods/first.jar.disabled")?)?;
            }
            _ => unreachable!(),
        }
        let snapshot = || {
            (
                fingerprint(&first).unwrap(),
                fingerprint(&last).unwrap(),
                fingerprint(&saved).unwrap(),
            )
        };
        let before = snapshot();
        assert!(
            store.keep_copies(&[chosen], &Job::default()).is_err(),
            "{case}"
        );
        assert_eq!(snapshot(), before, "{case}");
    }
    Ok(())
}

#[test]
fn restored_zip_uses_exact_digests_and_never_crosses_the_other_asset_folder() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let store = Store::new(&root, Kind::Server);
    let job = Job::default();
    root.dir("client/minecraft-core-manifests")?;
    for side in [Location::Shaders, Location::Resources] {
        let dir = root.dir(&store.dir(side)?)?;
        for (file, version) in [("old.zip", "old"), ("new.zip", "new")] {
            let path = dir.child(file)?;
            fs::write(&path, version)?;
            write_json(
                &root.child(&store.manifest(side, file)?)?,
                &json!({
                    "projectId":"graphics","versionId":version,"sha256":sha256(&path)?,"required": version == "new"
                }),
            )?;
        }
    }
    for side in [Location::Shaders, Location::Resources] {
        let dir = root.dir(&store.dir(side)?)?;
        let chosen = choice(&store, side, "new.zip")?;
        assert_eq!(chosen.others.len(), 1);
        assert_eq!(store.keep_copies(&[chosen], &job)?, 1);
        let old = dir.child("old.zip")?;
        let new = dir.child("new.zip")?;
        fs::write(&old, "old")?;
        let visible = store.list(side, &job)?;
        assert_eq!(visible.len(), 1);
        assert!(visible[0].installation.required_asset);
        assert!(old.is_file());
        assert!(store.replaced_share(side.folder(), "old.zip")?);
        fs::write(&new, "changed")?;
        assert!(!store.replaced_share(side.folder(), "old.zip")?);
        assert_eq!(store.list(side, &job)?.len(), 2);
        fs::remove_file(&new)?;
        assert!(!store.replaced_share(side.folder(), "old.zip")?);
    }
    Ok(())
}

#[test]
fn a_deliberate_downgrade_can_reuse_an_exact_returned_payload_and_receipt() -> Result<()> {
    use sha2::{Digest, Sha512};
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let shared = root.dir("client")?;
    let store = Store::new(&root, Kind::Server);
    let job = Job::default();
    duplicate_fixture(&shared, "early.jar", "first")?;
    duplicate_fixture(&shared, "later.jar", "later")?;
    let old = shared.child("mods/early.jar")?;
    let receipt = shared.child("minecraft-core-manifests/early.jar.json")?;
    let payload = fs::read(&old)?;
    let meta = fs::read(&receipt)?;
    let digest = hex::encode(Sha512::digest(&payload));
    let home = root.dir("profile")?;
    fs::write(home.dir("cache/objects")?.child(&digest)?, &payload)?;
    let next = Release::parse(
        &json!({
            "id":"first","project_id":"widget-project","name":"Widget","version_number":"1",
            "version_type":"release","game_versions":["1.21.1"],"loaders":["fabric"],
            "files":[{"filename":"early.jar","url":"https://cdn.modrinth.com/early.jar",
                "size":payload.len(),"hashes":{"sha512":digest}}]
        }),
        "mod",
    )?;
    let chosen = choice(&store, Location::Shared, "later.jar")?;
    store.keep_copies(std::slice::from_ref(&chosen), &job)?;
    let web = Web::new(&home)?;
    let install = || store.install(&[Location::Shared], &web, &next, Some(&chosen.keep), &job);
    fs::write(&old, b"unrelated")?;
    assert!(install().is_err());
    assert_eq!(fs::read(&old)?, b"unrelated");
    fs::write(&old, &payload)?;
    write_json(
        &receipt,
        &json!({"projectId":"different","versionId":"first"}),
    )?;
    assert!(install().is_err());
    assert!(shared.child("mods/later.jar")?.is_file());
    fs::write(&receipt, meta)?;
    install()?;
    assert_eq!(fs::read(&old)?, payload);
    assert!(!shared.child("mods/later.jar")?.exists());
    assert!(!store.replaced_share("mods", "early.jar")?);
    assert_eq!(store.list(Location::Shared, &job)?[0].version_id, "first");
    Ok(())
}

#[test]
fn exact_replacements_follow_a_chain_even_when_the_current_copy_is_disabled() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = Root::open(t.path())?;
    let shared = root.dir("client")?;
    let store = Store::new(&root, Kind::Server);
    let job = Job::default();
    duplicate_fixture(&shared, "a.jar", "1")?;
    duplicate_fixture(&shared, "b.jar", "2")?;
    store.keep_copies(&[choice(&store, Location::Shared, "b.jar")?], &job)?;
    duplicate_fixture(&shared, "c.jar", "3")?;
    store.keep_copies(&[choice(&store, Location::Shared, "c.jar")?], &job)?;
    for name in ["a.jar", "b.jar"] {
        let folder = root.child("minecraft-core-state/replaced-content/client/mods")?;
        let copy = fs::read_dir(folder)?
            .flatten()
            .map(|e| e.path().join(name))
            .find(|p| p.is_file())
            .context("Saved file")?;
        fs::copy(copy, shared.child(&format!("mods/{name}"))?)?;
        assert!(store.replaced_share("mods", name)?);
    }
    let keep = store.list(Location::Shared, &job)?;
    assert_eq!(keep.len(), 1);
    assert_eq!(keep[0].file, "c.jar");
    store.edit(&keep[0], Edit::Toggle, &job)?;
    assert!(store.replaced_share("mods", "a.jar")?);
    assert!(store.replaced_share("mods", "b.jar")?);
    Ok(())
}
