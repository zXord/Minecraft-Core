//! Match files by bytes, and extra mods by their actual mod identities.
//! A world (including a server's separate dimensions) is one decision.
use super::*;
use crate::mods;
use layout::Layout;
use scan::{Candidate, Found, Inventory};
use sha2::{Digest, Sha256};

fn checked(root: &Root, f: &Found, job: &Job) -> Result<Checked> {
    job.check()?;
    let file = File::open(root.child(&f.name)?)?;
    f.verify(&file.metadata()?)?;
    let mut hash = Sha256::new();
    ensure!(
        archive::copy_bounded(&file, &mut hash, f.size, job)? == f.size,
        "{CHANGED}"
    );
    f.verify(&file.metadata()?)?;
    Ok(Checked {
        name: f.name.clone(),
        size: f.size,
        hash: hex::encode(hash.finalize()),
    })
}

type Rows = BTreeMap<Group, Vec<Row>>;
fn skip(rows: &mut Rows, name: &str, detail: &str) {
    rows.entry(Group::Skipped).or_default().push(Row {
        name: name.into(),
        detail: detail.into(),
        totals: Totals::default(),
        parts: vec![],
        selected: false,
    });
}

fn row_for(rows: &mut Rows, kind: Group, name: String, detail: String, parts: Vec<Change>) {
    let mut totals = Totals::default();
    for change in &parts {
        totals.add(change.totals());
    }
    rows.entry(kind).or_default().push(Row {
        name,
        detail,
        totals,
        parts,
        selected: false,
    });
}
fn mod_file(name: &str) -> &str {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.strip_suffix(".disabled").unwrap_or(file)
}
#[derive(Default)]
struct Mods {
    names: BTreeSet<String>,
    duplicate_names: BTreeSet<String>,
    ids: BTreeSet<String>,
    copies: BTreeMap<String, usize>,
    metadata: BTreeMap<String, mods::Metadata>,
}
impl Mods {
    fn read(layout: &Layout, target: &Target, inventory: &Inventory, job: &Job) -> Result<Self> {
        let mut result = Self::default();
        let requested: Vec<_> = inventory
            .incoming
            .iter()
            .filter(|(_, item)| item.group == Group::Mods)
            .collect();
        if requested.is_empty() {
            return Ok(result);
        }
        let installed: Vec<_> = inventory
            .current
            .iter()
            .filter(|(key, _)| {
                key.starts_with("mods/")
                    || key.starts_with("mods_disabled/")
                    || key.starts_with("disabledmods/")
            })
            .collect();
        // Keep an unrecognized installed JAR by its filename. Never guess its identity.
        let current = job.map_files(installed.len(), "Reading installed mods", |i| {
            let path = target.root.child(&installed[i].1.name)?;
            Ok(mods::primary(&path).unwrap_or_default())
        })?;
        for ((key, _), m) in installed.into_iter().zip(current) {
            result.names.insert(mod_file(key).into());
            result.ids.extend(m.ids().map(|v| v.to_lowercase()));
        }
        let incoming = job.map_files(requested.len(), "Reading previous mods", |i| {
            let path = layout.root.child(&requested[i].1.from.name)?;
            Ok(mods::primary(&path).unwrap_or_default())
        })?;
        let mut seen = BTreeSet::new();
        for ((key, _), m) in requested.into_iter().zip(incoming) {
            let name = mod_file(key);
            if !seen.insert(name) {
                result.duplicate_names.insert(name.into());
            }
            for ident in m.ids().map(|s| s.to_lowercase()).collect::<BTreeSet<_>>() {
                *result.copies.entry(ident).or_default() += 1;
            }
            result.metadata.insert(key.clone(), m);
        }
        Ok(result)
    }

    fn reason(&self, key: &str, target: &Target) -> Option<&'static str> {
        let m = &self.metadata[key];
        if self.names.contains(mod_file(key))
            || m.ids().any(|id| self.ids.contains(&id.to_lowercase()))
        {
            return Some("Already installed in Core");
        }
        if m.id.is_empty() {
            return Some("Unrecognized mod");
        }
        if self.duplicate_names.contains(mod_file(key))
            || m.ids()
                .any(|id| self.copies.get(&id.to_lowercase()).is_some_and(|n| *n > 1))
        {
            return Some("Multiple previous versions");
        }
        if target.runtime.loader_family != m.loader {
            return Some("Different mod loader");
        }
        if matches!(
            (target.kind, m.suggested_location),
            (Kind::Client, Some("server-only")) | (Kind::Server, Some("client-only"))
        ) {
            return Some("For the other side");
        }
        None
    }
}

enum Compared {
    Same,
    Keep(&'static str),
    Copy(Change),
}
fn compare(
    (key, item): (&str, &Candidate),
    existing: Option<&Found>,
    layout: &Layout,
    target: &Target,
    mods: &Mods,
    job: &Job,
) -> Result<Compared> {
    if item.group == Group::Mods
        && existing.is_none()
        && let Some(reason) = mods.reason(key, target)
    {
        return Ok(Compared::Keep(reason));
    }
    let data = checked(&layout.root, &item.from, job)?;
    let before = existing
        .map(|f| checked(&target.root, f, job))
        .transpose()?;
    let same = before.as_ref().is_some_and(|old| old.hash == data.hash);
    if item.world.is_none() && same {
        return Ok(Compared::Same);
    }
    if !same
        && target.owns(key)
        && !state::accepts_setting(
            key,
            &layout.root.child(&item.from.name)?,
            item.from.size,
            job,
        )?
    {
        return Ok(Compared::Keep("Managed by the installed pack"));
    }
    if item.group == Group::Mods
        && let Some(reason) = mods.reason(key, target)
    {
        return Ok(Compared::Keep(reason));
    }
    if item.group == Group::Scripts
        && (existing.is_some() || target.paired || target.runtime.loader_family == "vanilla")
    {
        return Ok(Compared::Keep("Keep this setup’s scripts"));
    }
    if target.paired && (key == "servers.dat" || (existing.is_some() && item.group == Group::Packs))
    {
        return Ok(Compared::Keep("Keep the connected profile’s files"));
    }
    if target.runtime.loader_family == "vanilla" && key.starts_with("shaderpacks/") {
        return Ok(Compared::Keep("Requires a shader mod"));
    }
    if item.group == Group::Player && item.from.size == 0 {
        return Ok(Compared::Keep("Empty settings file"));
    }
    let path = existing.map_or_else(|| item.to.clone(), |f| f.name.clone());
    Ok(Compared::Copy(Change {
        path,
        before,
        after: Some(data),
    }))
}

pub(super) fn review(
    layout: &Layout,
    target: &Target,
    inventory: &Inventory,
    job: &Job,
) -> Result<(Vec<Section>, usize)> {
    let mut rows = Rows::new();
    let mut matching = 0;
    let mods = Mods::read(layout, target, inventory, job)?;
    let files: Vec<_> = inventory.incoming.iter().collect();
    let compared = job.map_files(files.len(), "Comparing files", |i| {
        let (key, item) = files[i];
        compare(
            (key, item),
            inventory.current.get(key),
            layout,
            target,
            &mods,
            job,
        )
    })?;
    let mut worlds = BTreeMap::<usize, Vec<Change>>::new();
    let mut protected = BTreeSet::new();
    for ((key, candidate), decision) in files.into_iter().zip(compared) {
        job.check()?;
        match decision {
            Compared::Same => matching += 1,
            Compared::Keep(reason) => {
                if let Some(world) = candidate.world {
                    protected.insert(world);
                }
                skip(&mut rows, &candidate.to, reason);
            }
            Compared::Copy(change) => {
                if let Some(world) = candidate.world {
                    worlds.entry(world).or_default().push(change);
                    continue;
                }
                let section = if change.before.is_some() {
                    Group::Replacements
                } else {
                    candidate.group
                };
                let (name, detail) = if let Some(m) = mods.metadata.get(key) {
                    (
                        if m.name.is_empty() {
                            candidate.to.clone()
                        } else {
                            m.name.clone()
                        },
                        format!("{} · {}", m.version, candidate.to),
                    )
                } else {
                    (candidate.to.clone(), String::new())
                };
                row_for(&mut rows, section, name, detail, vec![change]);
            }
        }
    }
    for (i, world) in layout.worlds.iter().enumerate() {
        if let Some(problem) = world.problem
            && (target.kind != Kind::Server || i == 0)
        {
            skip(&mut rows, &world.name, problem);
        }
    }
    // A different world cannot inherit region files or players from the old
    // one. Retire destination-only members only with the whole world selected,
    // in the same transaction as a verified recovery copy.
    let extras: Vec<_> = inventory
        .world_targets
        .iter()
        .filter(|(key, _)| !inventory.incoming.contains_key(*key))
        .collect();
    let old = job.map_files(extras.len(), "Reviewing existing worlds", |i| {
        if target.owns(extras[i].0) {
            return Ok(None);
        }
        checked(&target.root, &inventory.current[extras[i].0], job).map(Some)
    })?;
    for ((_, &world), file) in extras.into_iter().zip(old) {
        let Some(file) = file else {
            protected.insert(world);
            continue;
        };
        if let Some(parts) = worlds.get_mut(&world) {
            parts.push(Change {
                path: file.name.clone(),
                before: Some(file),
                after: None,
            });
        }
    }
    for (index, parts) in worlds {
        let world = &layout.worlds[index];
        let name = if world.from.is_empty() {
            layout
                .root
                .path()
                .file_name()
                .map_or_else(|| world.name.clone(), |n| n.to_string_lossy().into_owned())
        } else {
            world
                .from
                .strip_prefix("saves/")
                .unwrap_or(&world.from)
                .to_owned()
        };
        if protected.contains(&index) {
            skip(&mut rows, &name, "Pack files in this world");
            continue;
        }
        if !parts.iter().any(Change::changed) {
            matching += parts.len();
            continue;
        }
        let existing = parts.iter().any(|part| part.before.is_some());
        let kind = if existing {
            Group::ReplaceWorlds
        } else {
            Group::Worlds
        };
        let marker = layout::join(&world.to, "level.dat");
        ensure!(
            parts
                .iter()
                .any(|p| p.path.eq_ignore_ascii_case(&marker) && p.after.is_some()),
            "{CHANGED}"
        );
        if existing
            && !parts
                .iter()
                .any(|p| p.path.eq_ignore_ascii_case(&marker) && p.before.is_some())
            && parts.iter().any(|p| {
                p.before.is_some()
                    && !p
                        .path
                        .to_lowercase()
                        .starts_with(&format!("{}/datapacks/", world.to.to_lowercase()))
            })
        {
            skip(&mut rows, &name, "Destination contains other files");
            continue;
        }
        let detail = if target.kind == Kind::Server && name != world.name {
            format!("Loads as {}", world.to)
        } else {
            world.to.clone()
        };
        row_for(&mut rows, kind, name, detail, parts);
    }
    Ok((
        rows.into_iter()
            .map(|(kind, rows)| Section::from_rows(kind, rows))
            .collect(),
        matching,
    ))
}
