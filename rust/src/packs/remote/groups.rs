use super::*;
use unicode_normalization::UnicodeNormalization;

/// A complete, ordered group of uploaded assets is one selectable radio row.
/// A suggestion never starts a transfer or applies an update.
#[derive(Clone, Debug)]
pub struct AssetGroup<'a> {
    pub parts: Vec<&'a Asset>,
    pub complete: bool,
    scheme: &'static str,
}

fn identity(asset: &Asset) -> (String, usize) {
    multipart(&asset.file).unwrap_or_else(|| {
        asset.file.to_lowercase().strip_suffix(".rar").map_or_else(
            || (format!("single:{}", asset.id), 1),
            |base| (format!("rxx:{base}"), 1),
        )
    })
}
impl Release {
    pub fn groups(&self) -> Vec<AssetGroup<'_>> {
        let mut keys = BTreeMap::new();
        let mut rows: Vec<Vec<(usize, &Asset)>> = Vec::new();
        for asset in &self.assets {
            let (key, index) = identity(asset);
            let row = *keys.entry(key).or_insert_with(|| {
                rows.push(Vec::new());
                rows.len() - 1
            });
            rows[row].push((index, asset));
        }
        rows.into_iter()
            .map(|mut row| {
                row.sort_by_key(|(index, _)| *index);
                let scheme = if row.len() == 1 && multipart(&row[0].1.file).is_none() {
                    "single"
                } else {
                    let key = identity(row[0].1).0;
                    if key.starts_with("rxx:") {
                        "rar-rxx"
                    } else if key.starts_with("part:") {
                        "part-number"
                    } else {
                        "numbered-volume"
                    }
                };
                let complete = row.len() <= 1000
                    && (scheme == "single" || row.len() >= 2)
                    && row
                        .iter()
                        .enumerate()
                        .all(|(idx, (index, _))| idx + 1 == *index);
                AssetGroup {
                    complete,
                    scheme,
                    parts: row.into_iter().map(|(_, a)| a).collect(),
                }
            })
            .collect()
    }

    pub fn suggested(&self, pattern: &Value) -> Option<String> {
        let matchers = pattern["filenameMatchers"].as_array()?;
        if pattern["type"] != "github-asset-pattern"
            || pattern["version"] != 1
            || matchers.is_empty()
            || matchers.len() > 1000
        {
            return None;
        }
        let groups = self.groups();
        let mut found = groups.iter().filter(|group| {
            group.complete
                && group.parts.len() == matchers.len()
                && group.structure() == pattern["multipartStructure"]
                && group
                    .parts
                    .iter()
                    .zip(matchers)
                    .all(|(part, m)| matches_name(m, &part.file))
        });
        let matched = found.next()?;
        found.next().is_none().then(|| matched.parts[0].id.clone())
    }
    pub fn asset_pattern(&self, selected: &Selected, rt: &Runtime) -> Result<Value> {
        let Identity::Github {
            repository_id,
            release_id,
            selected_asset_ids,
            ..
        } = &selected.source.identity
        else {
            bail!("Choose an uploaded GitHub asset");
        };
        ensure!(
            self.repository.id == *repository_id && self.id == *release_id,
            "The reviewed release has changed"
        );
        let group = self
            .groups()
            .into_iter()
            .find(|g| g.parts.iter().map(|p| &p.id).eq(selected_asset_ids))
            .context("Review all archive parts")?;
        let role = match selected.bundle.classification() {
            "mrpack-server" => "mrpack",
            "prepared-server-pack" => "server-pack",
            "loader-installer-bundle" => "prepared-server",
            _ => "archive",
        };
        group.pattern(&self.tag, role, &selected.bundle.layout_digest()?, rt)
    }
}
fn matcher(file: &str, version: &str) -> Value {
    let file = file.nfc().collect::<String>().to_lowercase();
    let version = version.to_lowercase();
    for token in [version.strip_prefix('v'), Some(version.as_str())]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
    {
        let mut positions = file.match_indices(token);
        if let Some((i, _)) = positions.next()
            && positions.next().is_none()
        {
            let a = &file[..i];
            let b = &file[i + token.len()..];
            let x = a.encode_utf16().count();
            let y = b.encode_utf16().count();
            if x >= 3 && y >= 3 && x + y >= 7 {
                return json!({"kind":"single-wildcard","prefix":a,"suffix":b});
            }
        }
    }
    json!({"kind":"literal","value":file})
}
fn matches_name(m: &Value, file: &str) -> bool {
    let file = file.nfc().collect::<String>().to_lowercase();
    match m["kind"].as_str() {
        Some("literal") => m["value"] == file,
        Some("single-wildcard") => {
            let (Some(a), Some(b)) = (m["prefix"].as_str(), m["suffix"].as_str()) else {
                return false;
            };
            a.encode_utf16().count() >= 3
                && b.encode_utf16().count() >= 3
                && a.len() + b.len() >= 7
                && file.len() > a.len() + b.len()
                && file.starts_with(a)
                && file.ends_with(b)
        }
        _ => false,
    }
}
impl AssetGroup<'_> {
    fn structure(&self) -> Value {
        json!({"kind":if self.parts.len()==1{"single"}else{"multipart"},"groupingScheme":self.scheme,"partCount":self.parts.len(),"primaryIndex":0})
    }
    pub fn pattern(
        &self,
        version: &str,
        role: &str,
        fingerprint: &str,
        rt: &Runtime,
    ) -> Result<Value> {
        ensure!(
            self.complete
                && matches!(
                    role,
                    "server-pack" | "mrpack" | "prepared-server" | "archive"
                ),
            "Select a complete archive"
        );
        rt.validate()?;
        digest(fingerprint)?;
        let names = self
            .parts
            .iter()
            .map(|a| matcher(&a.file, version))
            .collect::<Vec<_>>();
        let pattern = json!({"type":"github-asset-pattern","version":1,"filenameMatchers":names,
            "reviewedRole":role,"archiveRootFingerprint":fingerprint,"runtimeEvidence":rt,
            "multipartStructure":self.structure(),"userOverrides":{}});
        ensure!(
            serde_json::to_vec(&pattern)?.len() <= 64 << 10,
            "This pattern is too large to save. Clear the asset pattern option."
        );
        Ok(pattern)
    }
}
