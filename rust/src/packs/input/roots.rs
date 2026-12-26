use super::*;
use std::collections::BTreeSet;
use unicode_normalization::UnicodeNormalization;

/// A server tree is identified by its first game directory or a root marker.
/// Folders inside mods, world and config are never alternate installations.
pub(super) fn candidates(files: &[String]) -> Result<Vec<String>> {
    let mut paths = BTreeSet::new();
    for path in files {
        let mut prefix = 0usize;
        for component in path.split('/') {
            let name = component.to_lowercase();
            let marker = matches!(
                name.as_str(),
                "mods"
                    | "config"
                    | "kubejs"
                    | "world"
                    | "world_nether"
                    | "world_the_end"
                    | "defaultconfigs"
                    | "plugins"
                    | "scripts"
                    | "resourcepacks"
                    | "server.properties"
                    | "server.jar"
                    | "modrinth.index.json"
                    | "forge-auto-install.txt"
                    | "mmc-pack.json"
                    | "instance.cfg"
            );
            if marker {
                let key = &path[..prefix.saturating_sub(1)];
                if key.is_empty() {
                    return Ok(vec![]);
                }
                paths.insert(key.to_owned());
                break;
            }
            if matches!(
                name.as_str(),
                "overrides"
                    | "client-overrides"
                    | "server-overrides"
                    | ".minecraft"
                    | "libraries"
                    | "__macosx"
            ) || reserved(&name)
            {
                break;
            }
            prefix += component.len() + 1;
        }
    }
    ensure!(paths.len() <= 512, "Too many candidate server folders");
    Ok(paths.into_iter().collect())
}
pub(super) fn features(entries: &BTreeMap<String, &str>) -> Vec<String> {
    let mut values = BTreeSet::new();
    for name in entries.keys() {
        values.insert(match name.split_once('/') {
            Some((dir, _)) => format!("directory:{}", dir.nfc().collect::<String>()),
            None => format!("file:{}", name.nfc().collect::<String>()),
        });
    }
    values.into_iter().collect()
}
impl Bundle {
    pub fn needs_root(&self) -> bool {
        !self.roots.is_empty() && self.selected_root.is_none()
    }
    pub fn choose_root(&self, folder: &str, job: &Job) -> Result<Bundle> {
        job.check()?;
        ensure!(
            self.roots.iter().any(|r| r == folder),
            "Choose one of the inspected server folders"
        );
        let mut selected = Bundle {
            source: self.source.clone(),
            delivery: self.delivery.clone(),
            #[cfg(feature = "desktop")]
            download: self.download.clone(),
            side: self.side,
            format: Format::Server,
            title: self.title.clone(),
            version: "local".into(),
            runtime: None,
            lwjgl: None,
            optional: vec![],
            server_advice: ServerAdvice::default(),
            skipped: vec![],
            sha256: self.sha256.clone(),
            parts: self.parts.clone(),
            entries: BTreeMap::new(),
            roots: self.roots.clone(),
            selected_root: None,
            expanded: self.expanded,
            archive_type: self.archive_type,
            count: self.count,
            layout: vec![],
            paths: self.paths.clone(),
            require_index: self.require_index,
        };
        let files = selected.paths.clone();
        selected.classify(&files, Some(folder))?;
        job.check()?;
        Ok(selected)
    }
    pub fn classification(&self) -> &'static str {
        if self.needs_root() {
            return "ambiguous-or-unknown";
        }
        match self.format {
            Format::Mrpack => {
                if self.side == Kind::Server {
                    "mrpack-server"
                } else {
                    "mrpack-client-only"
                }
            }
            Format::MultiMc => "multimc-client-only",
            Format::Server if self.runtime.is_none() => "ambiguous-or-unknown",
            Format::Server
                if self
                    .skipped
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("forge-auto-install.txt")) =>
            {
                "loader-installer-bundle"
            }
            Format::Server => "prepared-server-pack",
        }
    }
    pub fn layout_digest(&self) -> Result<String> {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Layout<'a> {
            classification_kind: &'a str,
            features: &'a [String],
        }
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&Layout {
            classification_kind: self.classification(),
            features: &self.layout,
        })?)))
    }
}
