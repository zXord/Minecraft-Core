//! Advisory player-pack inventory for the host's library. Never used for
//! downloads, ownership, compatibility checks or pairing authorization.
use super::*;
use crate::{
    archive::Metadata,
    storage::{read_json, write_json},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

type Files = BTreeMap<String, (u64, Option<String>)>;

#[derive(Serialize, Deserialize)]
struct Cached {
    descriptor: Descriptor,
    files: Files,
}

fn cache_key(server: &str) -> String {
    format!(
        "cache/paired-mods/{:x}.json",
        Sha256::digest(server.as_bytes())
    )
}

pub(super) fn remember(
    profile: &Root,
    server: &str,
    descriptor: &Descriptor,
    files: Files,
) -> Result<()> {
    let cache = Cached {
        descriptor: descriptor.clone(),
        files,
    };
    profile.dir("cache/paired-mods")?;
    write_json(&profile.child(&cache_key(server))?, &cache)
}

/// Older pairings did not keep the inspection. Use just the directory and
/// lengths of embedded client mods if the original download is still cached.
/// No decompression, no network fallback, no guessing about optional files.
fn embedded(archive: &mut Metadata) -> Files {
    let roots = archive
        .names()
        .filter_map(|s| s.strip_suffix("mmc-pack.json"))
        .filter(|root| root.is_empty() || root.ends_with('/'))
        .collect::<Vec<_>>();
    let [root] = roots.as_slice() else {
        return Files::new();
    };
    let prefix = format!("{root}.minecraft/");
    let paths = archive
        .names()
        .filter_map(|path| {
            let key = path.strip_prefix(&prefix)?.to_lowercase();
            let file = key.strip_prefix("mods/")?;
            (file.ends_with(".jar") && !file.contains(['/', '\\'])).then(|| (key, path.to_owned()))
        })
        .collect::<Vec<_>>();
    paths
        .into_iter()
        .filter_map(|(key, path)| Some((key, (archive.member_size(&path)?, None))))
        .collect()
}

fn player_files(profile: &Root, server: &str, paired: &Descriptor) -> Result<Files> {
    if let Ok(cached) = read_json::<Cached>(&profile.child(&cache_key(server))?)
        && &cached.descriptor == paired
    {
        return Ok(cached.files);
    }
    let digest = paired
        .artifact_sha256
        .as_ref()
        .context("No client archive")?;
    let path = profile.child(&format!("cache/objects/{digest}"))?;
    let files = embedded(&mut Metadata::open(&path)?);
    if !files.is_empty() {
        let _ = remember(profile, server, paired, files.clone());
    }
    Ok(files)
}

#[derive(Default)]
pub(in crate::desktop) struct Coverage(Files);

impl Coverage {
    pub(in crate::desktop) fn load(profile: &Root, server: &Instance, root: &Root) -> Result<Self> {
        let header = state::active_server_header(root)?.context("No server pack")?;
        let watch = crate::packs::notices::Watch::from_header(&server.id, &header)
            .context("No remote server pack")?;
        let paired = companion::lookup(profile, &server.id, &watch.identity)?
            .context("No matching pairing")?;
        Ok(Self(player_files(profile, &server.id, &paired)?))
    }

    /// Some(true) means both packs contain this path and differ. Some(false)
    /// means the path occurs in both and we have no evidence of a difference.
    pub(in crate::desktop) fn difference(
        &self,
        file: &str,
        bytes: u64,
        sha256: &str,
    ) -> Option<bool> {
        let (size, hash) = self.0.get(&format!("mods/{}", file.to_lowercase()))?;
        Some(
            *size != bytes
                || hash
                    .as_ref()
                    .is_some_and(|h| !h.eq_ignore_ascii_case(sha256)),
        )
    }

    #[cfg(test)]
    pub(in crate::desktop) fn sample(file: &str) -> Self {
        Self(BTreeMap::from([(format!("mods/{file}"), (99, None))]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    #[ignore = "requires the paths to an existing player ZIP and server mods"]
    fn read_only_coverage_on_installed_pack() -> Result<()> {
        let zip = std::path::PathBuf::from(std::env::var_os("CORE_REVIEW_PLAYER_ZIP").unwrap());
        let mods = std::path::PathBuf::from(std::env::var_os("CORE_REVIEW_HOST_MODS").unwrap());
        let start = std::time::Instant::now();
        let files = Coverage(embedded(&mut Metadata::open(&zip)?));
        let duration = start.elapsed();
        let (mut count, mut shared, mut mismatch) = (0, 0, 0);
        for entry in std::fs::read_dir(mods)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_lowercase().ends_with(".jar") || !entry.file_type()?.is_file() {
                continue;
            }
            count += 1;
            if let Some(diff) = files.difference(&name, entry.metadata()?.len(), "") {
                shared += 1;
                mismatch += usize::from(diff);
            }
        }
        eprintln!(
            "Client entries: {}, server: {count}, shared: {shared}, size mismatch: {mismatch}, inventory time: {duration:?}",
            files.0.len()
        );
        assert!(shared > 0);
        Ok(())
    }

    #[test]
    fn older_pairings_use_embedded_client_files_and_never_claim_unrelated_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let profile = root.dir("profile")?;
        let server = root.dir("game")?;
        Server::default().save(&server)?;
        Profile::open(profile.path())?
            .edit(|data| data.register(Instance::new(Kind::Server, "Server", server.path())?))?;
        let mut app = Desktop::open(profile.path(), &Context::default())?;
        app.fixture_companion("companion-paired")?;
        let mut descriptor = app.pack.paired.clone().unwrap();
        let objects = profile.dir("cache/objects")?;
        let path = objects.child("old.zip")?;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path)?);
        for name in [
            "mmc-pack.json",
            ".minecraft/mods/Blue.jar",
            ".minecraft/mods/unused/hide.jar",
            "server-overrides/mods/host-only.jar",
            ".minecraft/config/fake.jar",
            ".minecraft/mods/stopped.jar.disabled",
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(b"pack")?;
        }
        drop(zip.finish()?);
        let hash = crate::storage::sha256(&path)?;
        std::fs::rename(path, objects.child(&hash)?)?;
        descriptor.artifact_sha256 = Some(hash.clone());
        let coverage = Coverage(player_files(&profile, &app.id(), &descriptor)?);
        assert_eq!(coverage.0.len(), 1);
        assert_eq!(coverage.difference("Blue.jar", 4, "a"), Some(false));
        assert_eq!(coverage.difference("blue.jar", 9, "b"), Some(true));
        assert_eq!(coverage.difference("host-only.jar", 4, "a"), None);
        std::fs::remove_file(objects.child(&hash)?)?;
        assert_eq!(player_files(&profile, &app.id(), &descriptor)?, coverage.0);
        let same_size = Files::from([("mods/blue.jar".into(), (4, Some("a".into())))]);
        remember(&profile, &app.id(), &descriptor, same_size)?;
        let coverage = Coverage(player_files(&profile, &app.id(), &descriptor)?);
        assert_eq!(coverage.difference("Blue.jar", 4, "b"), Some(true));
        assert_eq!(coverage.difference("Blue.jar", 4, "a"), Some(false));
        descriptor.server_fingerprint = "d".repeat(64);
        assert!(player_files(&profile, &app.id(), &descriptor).is_err());
        Ok(())
    }
}
