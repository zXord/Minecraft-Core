//! Default update choices and reviewed alternatives. A pack may change its
//! gameplay defaults. It must not take over an unrelated local file.
use super::*;

fn protected(key: &str) -> bool {
    key.split('/').any(|s| {
        matches!(
            s,
            "secrets" | "certificates" | "credentials" | "private" | "tokens"
        ) || s.ends_with(".pem")
            || s.ends_with(".key")
            || s.ends_with(".p12")
            || s.starts_with(".env")
            || s.contains("password")
            || s.contains("secret")
            || s.contains("token")
    })
}

fn gameplay_setting(key: &str) -> bool {
    let Some(("config" | "defaultconfigs", rest)) = key.split_once('/') else {
        return false;
    };
    if protected(key)
        || !matches!(
            rest.rsplit_once('.'),
            Some((
                _,
                "toml"
                    | "yaml"
                    | "yml"
                    | "json"
                    | "json5"
                    | "jsonc"
                    | "snbt"
                    | "ini"
                    | "properties"
                    | "cfg"
                    | "conf"
            ))
        )
    {
        return false;
    }
    // Client preferences are local even when the pack distributes an example.
    // Match path components and words rather than individual mod names.
    !rest
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            matches!(
                word,
                "account"
                    | "accounts"
                    | "auth"
                    | "apikey"
                    | "key"
                    | "credentials"
                    | "credential"
                    | "keys"
                    | "private"
                    | "login"
                    | "session"
                    | "webhook"
                    | "profile"
                    | "profiles"
                    | "user"
                    | "personal"
                    | "local"
                    | "preferences"
                    | "client"
                    | "layout"
                    | "controls"
                    | "controlsconfig"
                    | "options"
                    | "bindings"
                    | "graphics"
                    | "video"
                    | "display"
                    | "audio"
                    | "volumes"
                    | "volume"
                    | "minimap"
                    | "worldmap"
                    | "waypoints"
                    | "hud"
                    | "keyboard"
                    | "mouse"
            ) || word.starts_with("keybind")
                || word.ends_with("client")
        })
}

impl Review {
    /// Older clients recorded only the local digest after "Keep all". A
    /// player may since have restored a setting by hand. Only treat it as
    /// restored if the installed bytes match the exact previous archive.
    /// Never fetch an old release, or trust a local filename as a digest.
    pub(super) fn recognize_restored_settings(&mut self, web: &Web, job: &Job) -> Result<()> {
        let Some(previous) = &self.previous else {
            return Ok(());
        };
        let Some(hash) = previous
            .descriptor
            .as_ref()
            .and_then(|d| d.artifact_sha256.as_ref())
        else {
            return Ok(());
        };
        if self.descriptor().and_then(|d| d.artifact_sha256.as_ref()) == Some(hash) {
            return Ok(());
        }
        let candidates = self
            .changes
            .conflicts
            .iter()
            .filter_map(|path| {
                let key = path.to_lowercase();
                let old = previous.entries.get(&key)?;
                let observed = self.expected.get(path)?.as_ref()?;
                (old.preserve
                    && !old.seed
                    && old.kept_pack_hash.is_none()
                    && &old.hash != observed
                    && self.content.entries().contains_key(&key)
                    && gameplay_setting(&key))
                .then_some((key, observed))
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Ok(());
        }
        let saved = super::super::companion::archive_path(&web.profile, hash)
            .and_then(|path| input::inspect(&path, Kind::Client, job));
        job.check()?;
        let Ok(bundle) = saved else { return Ok(()) };
        if &bundle.sha256 == hash && bundle.runtime.as_ref() == Some(&previous.runtime) {
            let previous = self
                .previous
                .as_mut()
                .context("Missing prior client pack")?;
            for (key, observed) in candidates {
                if bundle.embedded_default(&key) == Some(observed.as_str())
                    && let Some(item) = previous.entries.get_mut(&key)
                {
                    item.kept_pack_hash = Some(observed.clone());
                }
            }
        }
        Ok(())
    }

    /// Only take a changed pack default when this path belonged to both
    /// releases. Edited removals, personal files and new collisions stay local.
    pub fn recommended_choices(&self) -> Decisions {
        if !matches!(
            self.action,
            Action::Update | Action::Downgrade | Action::Switch
        ) {
            return Decisions::new();
        }
        let same_client_archive = self.kind == Kind::Client
            && self
                .previous
                .as_ref()
                .and_then(|p| p.descriptor.as_ref())
                .and_then(|d| d.artifact_sha256.as_ref())
                .zip(self.descriptor().and_then(|d| d.artifact_sha256.as_ref()))
                .is_some_and(|(before, after)| before == after);
        self.changes
            .conflicts
            .iter()
            .map(|path| {
                let key = path.to_lowercase();
                let before = self.previous.as_ref().and_then(|p| p.entries.get(&key));
                let after = self.content.entries().get(&key);
                let changed = before
                    .and_then(Owned::pack_hash)
                    .zip(after.and_then(Owned::pack_hash))
                    .is_some_and(|(a, b)| a != b);
                // A modified mod from the identical, verified client archive
                // must be restored by Repair. Don't mark damage as an override.
                let repair = same_client_archive
                    && key.starts_with("mods/")
                    && key.ends_with(".jar")
                    && before.zip(after).is_some_and(|(a, b)| {
                        !a.preserve && !a.seed && !b.seed && a.hash == b.hash
                    });
                let choice = if repair || (changed && gameplay_setting(&key)) {
                    Decision::UsePack
                } else {
                    Decision::KeepMine
                };
                (path.clone(), choice)
            })
            .collect()
    }

    pub(super) fn approve_alternates(&mut self, job: &Job) -> Result<()> {
        if self.changes.conflicts.is_empty() || self.kind != Kind::Server {
            return Ok(());
        }
        let mut occupied = BTreeSet::new();
        for path in self.expected.keys() {
            let key = path.to_lowercase();
            for (index, _) in key.match_indices('/') {
                occupied.insert(key[..index].to_owned());
            }
            occupied.insert(key);
        }
        for path in &self.changes.conflicts {
            job.check()?;
            let key = path.to_lowercase();
            if !self.replaces(path) || protected(&key) || input::seed(self.kind, &key) {
                continue;
            }
            let extension = std::path::Path::new(path)
                .extension()
                .and_then(|v| v.to_str());
            let (stem, ext) =
                path.split_at(extension.map_or(path.len(), |s| path.len() - s.len() - 1));
            for i in 1..=100 {
                let candidate = if i == 1 {
                    format!("{stem}.pack{ext}")
                } else {
                    format!("{stem}.pack-{i}{ext}")
                };
                let Ok(k) = input::check_path(self.kind, &candidate) else {
                    continue;
                };
                if occupied.contains(&k)
                    || self
                        .root
                        .child(&candidate)
                        .and_then(|p| Ok(p.try_exists()?))
                        .unwrap_or(true)
                {
                    continue;
                }
                occupied.insert(k);
                self.alternates.insert(path.clone(), candidate);
                break;
            }
        }
        Ok(())
    }
    pub fn alternate(&self, path: &str) -> Option<&str> {
        self.alternates.get(path).map(String::as_str)
    }
    pub fn validate_choices(&self, choices: &Decisions) -> Result<()> {
        ensure!(
            self.changes.conflicts.len() == choices.len()
                && self
                    .changes
                    .conflicts
                    .iter()
                    .all(|n| choices.contains_key(n)),
            "Choose what to do with each conflicting file"
        );
        let mut entries = self.content.entries().len();
        for (path, decision) in choices {
            if *decision == Decision::KeepBoth {
                let alternative = self
                    .alternate(path)
                    .context("This file has no approved alternate")?;
                ensure!(
                    !self.root.child(alternative)?.try_exists()?,
                    "The alternate destination {alternative} changed. Review again."
                );
                entries += 1;
            }
        }
        ensure!(
            self.kind != Kind::Server || entries <= 10_000,
            "Too many server pack files"
        );
        Ok(())
    }
}
