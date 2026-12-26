//! The previous launcher recorded expected filenames and an individual
//! receipt per JAR. A filename, project ID or mod ID alone never grants
//! ownership of an imported file.
use super::*;
use crate::storage::bytes;

const EXPECTED: &str = "minecraft-core-state/expected-mods.json";
pub(crate) fn receipt(name: &str) -> String {
    format!("minecraft-core-manifests/{name}.json")
}

fn metadata(root: &Root, relative: &str, limit: u64) -> Option<(Value, String)> {
    let bytes = bytes(&root.child(relative).ok()?, limit).ok()?;
    let value =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()?;
    Some((value, hex::encode(Sha256::digest(&bytes))))
}

#[derive(Debug)]
pub(crate) struct Receipt {
    pub(crate) digest: String,
    pub(super) project: Option<String>,
    pub(super) manifest: String,
}

fn expected_names(root: &Root) -> HashSet<String> {
    let Some((data, _)) = metadata(root, EXPECTED, 2 << 20) else {
        return HashSet::new();
    };
    let names = ["requiredMods", "optionalMods"]
        .iter()
        .filter_map(|&key| data[key].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| check_content("mods", name).is_ok())
        .map(str::to_lowercase)
        .collect::<HashSet<_>>();
    if names.len() > 10_000 {
        return HashSet::new();
    }
    names
}

fn verify(root: &Root, name: &str, path: &std::path::Path, job: &Job) -> Result<Option<Receipt>> {
    let Some((data, stamp)) = metadata(root, &receipt(name), 128 << 10) else {
        return Ok(None);
    };
    if data["source"] != "server"
        || !data["fileName"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
        || !path.is_file()
        || path.metadata()?.len() > 2 << 30
    {
        return Ok(None);
    }
    let Some(expected) = data["checksum"].as_str() else {
        return Ok(None);
    };
    let (md5, digest) = hashes_with(path, Some(job))?;
    let hash = match data["checksumAlgorithm"].as_str() {
        Some(s) if s.eq_ignore_ascii_case("md5") => &md5,
        Some(s) if s.eq_ignore_ascii_case("sha256") => &digest,
        _ => return Ok(None),
    };
    if !hash.eq_ignore_ascii_case(expected)
        || data["sha256"]
            .as_str()
            .is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case(&digest))
    {
        return Ok(None);
    }
    let project = data["projectId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(Some(Receipt {
        digest,
        project,
        manifest: stamp,
    }))
}

// A stale personal-library action may race an import. Recheck only its
// target, not every imported file, before moving or replacing the JAR.
pub(crate) fn owns(root: &Root, name: &str) -> Result<bool> {
    if !expected_names(root).contains(&name.to_lowercase()) {
        return Ok(false);
    }
    let file = root.child(&format!("mods/{name}"))?;
    Ok(verify(root, name, &file, &Job::default())?.is_some())
}

pub(crate) fn imports(
    root: &Root,
    owned: &BTreeMap<String, String>,
    job: &Job,
) -> Result<BTreeMap<String, Receipt>> {
    let mut expected = expected_names(root);
    for name in owned.keys() {
        expected.remove(&name.to_lowercase());
    }
    if expected.is_empty() {
        return Ok(BTreeMap::new());
    }
    let folder = root.child("mods")?;
    if !folder.is_dir() {
        return Ok(BTreeMap::new());
    }
    let mut candidates = vec![];
    for entry in folder.read_dir()? {
        let Ok(name) = entry?.file_name().into_string() else {
            continue;
        };
        if expected.contains(&name.to_lowercase()) && check_content("mods", &name).is_ok() {
            candidates.push(name);
        }
    }
    if candidates.is_empty() {
        return Ok(BTreeMap::new());
    }
    let entries = job.map_files(candidates.len(), "Checking imported mods", |i| {
        let name = &candidates[i];
        if root.child(&format!("mods/{name}.disabled"))?.try_exists()? {
            return Ok(None);
        }
        let path = root.child(&format!("mods/{name}"))?;
        Ok(verify(root, name, &path, job)?.map(|record| (name.clone(), record)))
    })?;
    Ok(entries.into_iter().flatten().collect())
}

pub(super) fn keep(
    root: &Root,
    batch: &mut Batch,
    name: &str,
    src: &std::path::Path,
    job: &Job,
) -> Result<()> {
    // A legacy receipt can outlive adoption into the native ledger. An
    // explicit Keep must release both records, including for a disabled file.
    if !expected_names(root).contains(&name.to_lowercase()) {
        return Ok(());
    }
    let Some(imported) = verify(root, name, src, job)? else {
        return Ok(());
    };
    let path = receipt(name);
    let (mut data, _) = metadata(root, &path, 128 << 10)
        .context("The previous mod record changed. Refresh first.")?;
    data["source"] = json!("local");
    data["sha256"] = json!(imported.digest);
    batch.put_checked(
        &path,
        &serde_json::to_vec_pretty(&data)?,
        Some(&imported.manifest),
    )
}
