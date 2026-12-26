//! Compare what the host actually installed with the selected player export.
//! This is a compatibility warning, independent of the archive integrity checks.
use super::{Bundle, Payload, Source};
use crate::{job::Job, packs::state::Installed};
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct ModComparison {
    /// Identical names and SHA-256 digests on both sides.
    pub identical: usize,
    /// Different bytes at the same path, or a file explicitly required on
    /// both sides which cannot be present on the host, even under a new name.
    pub different: Vec<String>,
    /// Mandatory player files for local display. A remote manifest can give
    /// us a size without a SHA-256. Never treat size alone as proof of equality.
    pub(crate) client_files: std::collections::BTreeMap<String, (u64, Option<String>)>,
}

struct HostMods<'a> {
    names: HashMap<&'a str, (u64, &'a str)>,
    sizes: HashSet<u64>,
}

impl HostMods<'_> {
    fn check(
        &self,
        result: &mut ModComparison,
        path: &str,
        size: u64,
        hash: Option<&str>,
        shared: bool,
    ) {
        match self.names.get(path) {
            Some((bytes, digest)) if size != *bytes || hash.is_some_and(|h| h != *digest) => {
                result.different.push(path.to_owned());
            }
            Some(_) if hash.is_some() => result.identical += 1,
            None if shared && !self.sizes.contains(&size) => result.different.push(path.to_owned()),
            _ => {}
        }
    }
}

pub(super) fn jar(key: &str) -> bool {
    key.strip_prefix("mods/")
        .is_some_and(|name| !name.contains('/') && name.ends_with(".jar"))
}

impl Bundle {
    pub fn compare_mods(&self, host: &Installed, job: &Job) -> Result<ModComparison> {
        let names: HashMap<_, _> = host
            .entries
            .iter()
            .filter(|(key, e)| jar(key) && !e.preserve && !e.seed)
            .map(|(key, e)| (key.as_str(), (e.bytes, e.hash.as_str())))
            .collect();
        let sizes = names.values().map(|(size, _)| *size).collect();
        let omissions: HashSet<_> = host
            .optional
            .iter()
            .filter(|id| id.starts_with("omit-"))
            .collect();
        let host = HostMods { names, sizes };
        let mut result = ModComparison::default();
        for (key, entry) in &self.entries {
            job.check()?;
            if !jar(key) || entry.optional.is_some() {
                continue;
            }
            match &entry.payload {
                Payload::File(name) => {
                    if let Source::Zip(embedded) = self.source.as_ref() {
                        let file = embedded.get(name).context("Missing embedded client file")?;
                        result
                            .client_files
                            .insert(key.clone(), (file.size, Some(file.hash.clone())));
                        host.check(&mut result, key, file.size, Some(&file.hash), false);
                    }
                }
                Payload::Remote(file) => {
                    if let Some(size) = file.size {
                        result.client_files.insert(key.clone(), (size, None));
                    }
                    if !entry.shared_required {
                        continue;
                    }
                    // A Modrinth manifest declares sizes and SHA-1/SHA-512.
                    // Don't download hundreds of files to produce a preview.
                    if !omissions.is_empty()
                        && !host.names.contains_key(key.as_str())
                        && file.sha512.as_deref().is_some_and(|digest| {
                            omissions.contains(&super::server::omission(key, digest))
                        })
                    {
                        continue;
                    }
                    if let Some(size) = file.size {
                        host.check(&mut result, key, size, None, true);
                    }
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_bytes_and_do_not_treat_side_only_or_renamed_files_as_missing() {
        let host = HostMods {
            names: HashMap::from([("mods/pack.jar", (12, "a")), ("mods/test.jar", (6, "b"))]),
            sizes: HashSet::from([12, 6]),
        };
        let mut result = ModComparison::default();
        host.check(&mut result, "mods/pack.jar", 12, Some("a"), false);
        host.check(&mut result, "mods/renamed.jar", 6, None, true);
        host.check(&mut result, "mods/test.jar", 6, None, true);
        host.check(&mut result, "mods/player.jar", 20, Some("c"), false);
        assert_eq!(result.identical, 1);
        assert!(result.different.is_empty());
        host.check(&mut result, "mods/test.jar", 6, Some("d"), false);
        host.check(&mut result, "mods/older.jar", 5, None, true);
        assert_eq!(result.different, ["mods/test.jar", "mods/older.jar"]);
        assert!(!jar("mods/unused/disabled.jar"));
        assert!(!jar("config/data.jar"));
    }
}
