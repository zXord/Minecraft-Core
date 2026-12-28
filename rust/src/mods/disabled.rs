//! Compatibility with the server-wide disabled list and older disabled folder.
//! Reading is side-effect free. Only an explicit bulk save touches both sides.
use super::*;

const DISABLED: &str = "minecraft-core-configs/disabled-mods.json";
type Names = BTreeMap<String, String>;

fn names(rows: &[Value]) -> Result<Names> {
    ensure!(rows.len() <= 10000, "Too many disabled mods");
    let mut result = Names::new();
    for row in rows {
        let name = row.as_str().context("Expected a mod filename")?;
        Location::Mods.validate(name)?;
        result.insert(name.to_lowercase(), name.into());
    }
    Ok(result)
}

impl Store<'_> {
    // A folder sync can recreate the old active name beside a disabled JAR.
    // The old disabled list spans both sides, so it cannot decide whether
    // the client copy is enabled. Only an identical sibling is conclusive.
    pub(crate) fn restored_shared_mod(&self, name: &str) -> Result<bool> {
        Location::Shared.validate(name)?;
        let dir = self.dir(Location::Shared)?;
        let off = self.root.child(&format!("{dir}/{name}.disabled"))?;
        if !off.try_exists()? {
            return Ok(false);
        }
        let on = self.root.child(&format!("{dir}/{name}"))?;
        Ok(on.try_exists()?
            && on.metadata()?.len() == off.metadata()?.len()
            && sha256(&on)? == sha256(&off)?)
    }

    /// Only check hashes for names which have a disabled counterpart.
    /// Listing a folder must never clean it up or change its timestamps.
    pub(crate) fn visible_entries(&self, dir: &str) -> Result<Vec<fs::DirEntry>> {
        let mut entries =
            fs::read_dir(self.root.child(dir)?)?.collect::<std::io::Result<Vec<_>>>()?;
        if self.kind == Kind::Server
            && let Some(kind) = dir.strip_prefix("client/")
        {
            let location = Location::shared_folder(kind)?;
            let history = replacements::History::read(self.root)?;
            let mut visible = Vec::with_capacity(entries.len());
            for entry in entries {
                if !history.hides(self.root, location, &entry.file_name().to_string_lossy())? {
                    visible.push(entry);
                }
            }
            entries = visible;
        }
        if self.kind != Kind::Server || dir != "client/mods" {
            return Ok(entries);
        }
        let mut restored = std::collections::HashSet::new();
        for entry in &entries {
            let file = entry.file_name();
            if let Some(name) = file.to_str().and_then(|n| n.strip_suffix(".disabled"))
                && Location::Shared.validate(name).is_ok()
                && self.restored_shared_mod(name)?
            {
                restored.insert(name.to_lowercase());
            }
        }
        if restored.is_empty() {
            return Ok(entries);
        }
        Ok(entries
            .into_iter()
            .filter(|entry| !restored.contains(&entry.file_name().to_string_lossy().to_lowercase()))
            .collect())
    }

    pub(crate) fn jar_paths(&self, dir: &str) -> Result<Vec<(String, bool)>> {
        self.jar_entries(dir, true)
    }
    fn jar_entries(&self, dir: &str, visible: bool) -> Result<Vec<(String, bool)>> {
        let mut result = Vec::new();
        let directory = self.root.child(dir)?;
        if !directory.try_exists()? {
            return Ok(result);
        }
        let entries = if visible {
            self.visible_entries(dir)?
        } else {
            fs::read_dir(directory)?.collect::<std::io::Result<Vec<_>>>()?
        };
        for entry in entries {
            let file = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid mod filename"))?;
            let name = file.strip_suffix(".disabled").unwrap_or(&file);
            if Location::Mods.validate(name).is_ok()
                && self.root.child(&format!("{dir}/{file}"))?.is_file()
            {
                result.push((name.to_owned(), name != file));
            }
        }
        Ok(result)
    }
    fn disabled_names(&self) -> Result<Names> {
        ensure!(self.kind == Kind::Server, "Select a server");
        let (rows, _) = crate::storage::legacy_settings::<Vec<Value>>(&self.root.child(DISABLED)?)?;
        let mut set = names(&rows)?;
        for dir in ["mods", "client/mods", "mods_disabled"] {
            for (name, disabled) in self.jar_entries(dir, false)? {
                if disabled || dir == "mods_disabled" {
                    set.insert(name.to_lowercase(), name);
                }
            }
        }
        Ok(set)
    }
    pub fn disabled(&self) -> Result<Vec<Value>> {
        Ok(self
            .disabled_names()?
            .into_values()
            .map(Value::String)
            .collect())
    }
    fn write_disabled(&self, batch: &mut Batch, set: Names) -> Result<()> {
        ensure!(set.len() <= 10000, "Too many disabled mods");
        let path = self.root.child(DISABLED)?;
        let prior = fingerprint(&path)?;
        let (_, damaged) = crate::storage::legacy_settings::<Vec<Value>>(&path)?;
        if damaged {
            crate::storage::preserve_unreadable(self.root, DISABLED, prior.as_deref())?;
        }
        batch.json(DISABLED, &set.into_values().collect::<Vec<_>>())
    }
    pub(super) fn extend_disabled(&self, batch: &mut Batch, more: &[String]) -> Result<()> {
        if more.is_empty() {
            return Ok(());
        }
        let mut set = self.disabled_names()?;
        for name in more {
            Location::Mods.validate(name)?;
            set.insert(name.to_lowercase(), name.clone());
        }
        self.write_disabled(batch, set)
    }
    pub(super) fn stage_disabled(
        &self,
        batch: &mut Batch,
        items: &[Item],
        action: Edit,
    ) -> Result<()> {
        self.stage_disabled_changes(
            batch,
            items.iter().map(|item| {
                (
                    item.location,
                    item.file.as_str(),
                    action == Edit::Toggle && item.enabled,
                )
            }),
        )
    }

    // For an update both the previous filename and the replacement matter.
    // Keep a disabled copy on the other side (or in mods_disabled) registered.
    pub(super) fn stage_disabled_changes<'a>(
        &self,
        batch: &mut Batch,
        changes: impl IntoIterator<Item = (Location, &'a str, bool)>,
    ) -> Result<()> {
        let mut states = BTreeMap::new();
        for (location, file, disabled) in changes {
            if !matches!(location, Location::Mods | Location::Shared) {
                continue;
            }
            let (name, states) = states
                .entry(file.to_lowercase())
                .or_insert((file, [None; 2]));
            *name = file;
            states[usize::from(location == Location::Shared)] = Some(disabled);
        }
        if states.is_empty() {
            return Ok(());
        }
        let mut set = self.disabled_names()?;
        let before = set.clone();
        for (key, (name, sides)) in states {
            let mut disabled = sides[0].is_none()
                && (self
                    .root
                    .child(&format!("mods_disabled/{name}"))?
                    .try_exists()?
                    || self
                        .root
                        .child(&format!("mods_disabled/{name}.disabled"))?
                        .try_exists()?);
            for (folder, planned) in ["mods", "client/mods"].into_iter().zip(sides) {
                disabled |= match planned {
                    Some(value) => value,
                    None => self
                        .root
                        .child(&format!("{folder}/{name}.disabled"))?
                        .try_exists()?,
                };
            }
            if disabled {
                set.insert(key, name.to_owned());
            } else {
                set.remove(&key);
            }
        }
        if set != before {
            self.write_disabled(batch, set)?;
        }
        Ok(())
    }
    pub(super) fn assigned_disabled(
        &self,
        batch: &mut Batch,
        changes: &[(String, String)],
    ) -> Result<()> {
        let mut set = self.disabled_names()?;
        let before = set.clone();
        for (name, category) in changes {
            if category == "disabled" {
                set.insert(name.to_lowercase(), name.clone());
            } else {
                set.remove(&name.to_lowercase());
            }
        }
        if before != set {
            self.write_disabled(batch, set)?;
        }
        Ok(())
    }
    pub fn save_disabled(&self, rows: &[Value], job: &Job) -> Result<()> {
        ensure!(self.kind == Kind::Server, "Select a server");
        let mut set = names(rows)?;
        let mut batch = self.batch()?;
        ensure!(
            !crate::packs::state::active(self.root, self.kind)?,
            "Use Modpack"
        );
        // Migrate older entries without ever overwriting a more recent copy.
        for (file, disabled) in self.jar_paths("mods_disabled")? {
            job.check()?;
            let suffix = if disabled { ".disabled" } else { "" };
            let old = format!("mods_disabled/{file}{suffix}");
            let new = format!("mods/{file}.disabled");
            ensure!(
                !self.root.child(&new)?.try_exists()?
                    && !self.root.child(&format!("mods/{file}"))?.try_exists()?,
                "Multiple copies of {file} need attention"
            );
            batch.copy(&new, &self.root.child(&old)?)?;
            batch.remove(&old)?;
            set.insert(file.to_lowercase(), file);
        }
        for dir in ["mods", "client/mods"] {
            for (name, disabled) in self.jar_entries(dir, false)? {
                job.check()?;
                if disabled == set.contains_key(&name.to_lowercase()) {
                    continue;
                }
                let plain = format!("{dir}/{name}");
                let off = format!("{plain}.disabled");
                let (source, dest) = if disabled { (off, plain) } else { (plain, off) };
                if dir == "client/mods" && self.restored_shared_mod(&name)? {
                    let digest = sha256(&self.root.child(&source)?)?;
                    batch.copy_checked(
                        &dest,
                        &self.root.child(&source)?,
                        Some(&digest),
                        &digest,
                    )?;
                    batch.remove_checked(&source, &digest)?;
                    continue;
                }
                ensure!(
                    !self.root.child(&dest)?.try_exists()?,
                    "Multiple copies of {name} need attention"
                );
                batch.copy(&dest, &self.root.child(&source)?)?;
                batch.remove(&source)?;
            }
        }
        self.write_disabled(&mut batch, set)?;
        batch.commit(job)
    }
}
