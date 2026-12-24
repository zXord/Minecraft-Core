use super::*;
use crate::storage::write_json;
use sha2::{Digest, Sha512};
use std::io::Write;
pub(in crate::mods) fn seed(root: &Root, file: &str, id: &str) -> Result<()> {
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

pub(in crate::mods) fn cached(web_profile: &Root) -> Result<Release> {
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
