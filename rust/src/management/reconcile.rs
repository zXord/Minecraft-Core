//! A host changing a filename must not leave the previous version active.
//! Only a previously owned JAR can be retired. We compare the real primary
//! mod IDs again once the new file is available, before publishing anything.
use super::*;
use crate::{mods, storage::fingerprint};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    pub current: String,
    pub installed: bool,
    id: String,
    digest: String,
    next: String,
    manifest: Option<String>,
}

type Imports = BTreeMap<String, legacy::Receipt>;
type Ledger = BTreeMap<String, String>;

fn field<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    row[key].as_str().filter(|v| !v.is_empty())
}

pub(super) fn plan(
    root: &Root,
    offers: &[Value],
    selected: &HashSet<String>,
    owned: &Ledger,
    imports: &Imports,
    job: &Job,
) -> Result<BTreeMap<String, Replacement>> {
    let mut retired = Vec::new();
    let mut by_id = BTreeMap::new();
    let mut by_project = BTreeMap::new();
    let mut offered = HashSet::new();
    for row in offers {
        let name = text(row, "fileName")?;
        offered.insert(name.to_lowercase());
        for (map, key) in [(&mut by_id, "primaryModId"), (&mut by_project, "projectId")] {
            if let Some(id) = field(row, key) {
                // Never choose between two active releases of a project.
                map.entry(id).and_modify(|v| *v = None).or_insert(Some(row));
            }
        }
    }
    for (name, hash) in owned {
        if !offered.contains(&name.to_lowercase()) {
            check_content("mods", name)?;
            if root.child(&format!("mods/{name}"))?.is_file() {
                retired.push((name, hash));
            }
        }
    }
    if retired.is_empty() {
        return Ok(BTreeMap::new());
    }
    let pairs = job.map_files(retired.len(), "Checking renamed mods", |i| {
        let (name, hash) = retired[i];
        let old = root.child(&format!("mods/{name}"))?;
        let Some(id) = mods::primary(&old)
            .ok()
            .map(|m| m.id)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let imported = imports.get(name);
        let project = imported.and_then(|r| r.project.as_deref());
        let Some(row) = project
            .and_then(|s| by_project.get(s))
            .or_else(|| by_id.get(id.as_str()))
            .copied()
            .flatten()
        else {
            return Ok(None);
        };
        if let (Some(a), Some(b)) = (project, field(row, "projectId"))
            && a != b
        {
            return Ok(None);
        }
        if field(row, "primaryModId").is_some_and(|v| v != id) {
            return Ok(None);
        }
        let Some(next) = field(row, "sha256")
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            return Ok(None);
        };
        let current = text(row, "fileName")?;
        if !selected.contains(&current.to_lowercase()) {
            return Ok(None);
        }
        check_content("mods", current)?;
        let path = root.child(&format!("mods/{current}"))?;
        let installed = fingerprint(&path)?.is_some_and(|sha| sha.eq_ignore_ascii_case(next));
        if installed && !mods::primary(&path).is_ok_and(|m| m.id == id) {
            return Ok(None);
        }
        if imported.is_none() && fingerprint(&old)?.as_ref() != Some(hash) {
            return Ok(None);
        }
        Ok(Some((
            name.clone(),
            Replacement {
                current: current.into(),
                installed,
                id,
                digest: hash.clone(),
                next: next.to_ascii_lowercase(),
                manifest: imported.map(|r| r.manifest.clone()),
            },
        )))
    })?;
    Ok(pairs.into_iter().flatten().collect())
}

pub(super) fn extend(owned: &mut Ledger, imported: &Imports) {
    for (name, receipt) in imported {
        owned.insert(name.clone(), receipt.digest.clone());
    }
}

fn preserve(root: &Root, batch: &mut Batch, path: &str, digest: &str, target: &str) -> Result<()> {
    match fingerprint(&root.child(target)?)? {
        None => batch.copy_checked(target, &root.child(path)?, None, digest)?,
        Some(existing) => {
            ensure!(
                existing == digest,
                "A saved copy of {path} is different. Check the recovery folder."
            );
            batch.verified_input(target, digest)?;
        }
    }
    batch.remove_checked(path, digest)
}

pub(super) fn stage(
    root: &Root,
    batch: &mut Batch,
    owned: &mut Ledger,
    pairs: &BTreeMap<String, Replacement>,
    job: &Job,
) -> Result<()> {
    for (name, pair) in pairs {
        job.check()?;
        let file = format!("mods/{}", pair.current);
        let actual = batch.verified_input(&file, &pair.next)?;
        ensure!(
            mods::primary(&actual).is_ok_and(|m| m.id == pair.id),
            "{} does not replace {name}. Refresh the server files.",
            pair.current
        );
        let old = format!("mods/{name}");
        ensure!(
            owned.get(name) == Some(&pair.digest),
            "The old copy of {name} changed. Refresh first."
        );
        if pair.manifest.is_some() || pair.installed {
            // Imported installations may predate the native recovery ledger.
            // Keep exactly one inactive, content-addressed copy and receipt.
            let archive = format!("minecraft-core-state/replaced-mods/{}/{name}", pair.digest);
            preserve(root, batch, &old, &pair.digest, &archive)?;
            if let Some(stamp) = &pair.manifest {
                preserve(
                    root,
                    batch,
                    &legacy::receipt(name),
                    stamp,
                    &format!("{archive}.json"),
                )?;
            }
        } else {
            batch.remove_checked(&old, &pair.digest)?;
        }
        owned.remove(name);
    }
    Ok(())
}

#[cfg(all(test, feature = "desktop"))]
impl Replacement {
    pub(crate) fn fixture(current: String) -> Self {
        Self {
            current,
            installed: true,
            id: String::new(),
            digest: String::new(),
            next: String::new(),
            manifest: Some(String::new()),
        }
    }
}

/// Apply only already-installed pairs. Content can repair these without
/// another download, changing other selections, or touching the host.
pub fn repair_copies(root: &Root, changes: &Changes, job: &Job) -> Result<usize> {
    let mut batch = Batch::start(root)?;
    ensure!(
        !crate::packs::state::active(root, crate::profile::Kind::Client)?,
        "Use the matching client pack"
    );
    let manifest = ".minecraft-core-synced-mods.json";
    let mut owned: Ledger = read_or_default(&root.child(manifest)?)?;
    let original = owned.clone();
    let imports = legacy::imports(root, &owned, job)?;
    let mut pairs = BTreeMap::new();
    for (name, pair) in changes.replaced.iter().filter(|(_, p)| p.installed) {
        if let Some(stamp) = &pair.manifest {
            let record = imports
                .get(name)
                .context("The previous mod record changed. Refresh first.")?;
            ensure!(
                &record.manifest == stamp && record.digest == pair.digest,
                "The previous mod changed. Refresh first."
            );
            owned.insert(name.clone(), record.digest.clone());
        }
        ensure!(
            owned.get(name) == Some(&pair.digest),
            "The old copy of {name} changed. Refresh first."
        );
        pairs.insert(name.clone(), pair.clone());
    }
    ensure!(!pairs.is_empty(), "No duplicate server copies to repair");
    stage(root, &mut batch, &mut owned, &pairs, job)?;
    if owned != original {
        batch.json(manifest, &owned)?;
    }
    batch.commit(job)?;
    Ok(pairs.len())
}
