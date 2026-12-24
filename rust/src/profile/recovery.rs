//! Read-only startup check for operations owned by the previous launcher.
use super::*;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

pub(crate) const BLOCK: &str = "Finish the interrupted modpack operation in the Core Launcher version that started it, then reopen this copy.";

/// A registry entry can only exclude a server. Never resolve an untrusted
/// path from a record, or consume, repair or retire a foreign journal.
#[derive(Default)]
pub(super) struct Gate {
    all: bool,
    ids: HashSet<String>,
    paths: HashSet<String>,
}
fn path_hash(path: &Path) -> String {
    let name = path
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .nfc()
        .collect::<String>()
        .to_lowercase();
    hex::encode(Sha256::digest(name.nfc().collect::<String>().as_bytes()))
}
fn record(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&crate::storage::bytes(
        path,
        1024 * 1024,
    )?)?)
}

impl Gate {
    pub(super) fn inspect(root: &Root) -> Self {
        Self::scan(root).unwrap_or_else(|_| Self {
            all: true,
            ..Default::default()
        })
    }
    fn scan(root: &Root) -> Result<Self> {
        let mut guard = Self::default();
        let folder = root.child("modpack-lifecycle/active")?;
        if !folder.try_exists()? {
            return Ok(guard);
        }
        let dir = Root::open(&folder)?;
        for entry in fs::read_dir(folder)? {
            let file = entry?
                .file_name()
                .into_string()
                .ok()
                .context("Invalid operation filename")?;
            let stem = file
                .strip_suffix(".json")
                .context("Unknown recovery data")?;
            let job = stem.strip_suffix(".target").unwrap_or(stem);
            ensure!(
                !job.is_empty()
                    && job.len() <= 128
                    && job
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                "Invalid job id"
            );
            let entry = record(&dir.child(&file)?)?;
            ensure!(entry["jobId"] == job, "Inconsistent recovery data");
            let (id, path) = if stem != job {
                let digest = entry["targetPathHash"]
                    .as_str()
                    .context("Unknown recovery target")?;
                ensure!(
                    entry["schemaVersion"] == 1
                        && digest.len() == 64
                        && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid target"
                );
                (
                    entry["stableServerId"].as_str(),
                    digest.to_ascii_lowercase(),
                )
            } else {
                let target = &entry["target"];
                let path = Path::new(target["path"].as_str().context("Missing recovery target")?);
                ensure!(
                    matches!(entry["schemaVersion"].as_u64(), Some(1 | 2))
                        && path.is_absolute()
                        && path.parent().is_some(),
                    "Invalid recovery data"
                );
                (target["stableServerId"].as_str(), path_hash(path))
            };
            if let Some(id) = id.filter(|s| !s.is_empty()) {
                guard.ids.insert(id.to_owned());
            }
            guard.paths.insert(path);
        }
        Ok(guard)
    }
    pub(super) fn blocked(&self, path: &Path, kind: Kind, id: Option<&str>) -> bool {
        kind == Kind::Server && (self.all || id.is_some_and(|s| self.ids.contains(s)))
            || !self.paths.is_empty()
                && path.ancestors().any(|p| self.paths.contains(&path_hash(p)))
    }
    pub(super) fn apply(&self, data: &mut Data) {
        for item in &mut data.instances {
            item.blocked |= self.blocked(&item.path, item.kind, Some(&item.id));
        }
    }
}

/// Check a selected copy even when the original application's profile is
/// elsewhere. A published candidate awaiting validation isn't a clean server.
pub(super) fn check_journals(root: &Root) -> Result<()> {
    let folder = root.child(".minecraft-core-state/operations")?;
    if !folder.try_exists()? {
        return Ok(());
    }
    for op in fs::read_dir(folder)? {
        let job = op?.file_name().into_string().ok().context(BLOCK)?;
        let path = root.child(&format!(
            ".minecraft-core-state/operations/{job}/journal.json"
        ))?;
        let data = record(&path).context(BLOCK)?;
        ensure!(
            data["type"] == "minecraft-core-operation-journal"
                && data["schemaVersion"] == 1
                && data["jobId"] == job
                && data["phase"] == "completed"
                && data["swapStep"] == "cleanup-complete",
            "{BLOCK}"
        );
    }
    Ok(())
}

impl Profile {
    pub(crate) fn check_folder(&self, root: &Root, kind: Kind) -> Result<()> {
        ensure!(!self.gate.blocked(root.path(), kind, None), "{BLOCK}");
        if !crate::transaction::needs_recovery(root)? {
            check_journals(root)?;
        }
        Ok(())
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn startup_block(&self) -> Option<(bool, usize)> {
        let count = self
            .data
            .instances
            .iter()
            .filter(|i| i.blocked && i.kind == Kind::Server)
            .count();
        (self.gate.all
            || self.data.instances.iter().any(|i| i.blocked)
            || !self.gate.paths.is_empty())
        .then_some((self.gate.all, count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::write_json;
    use serde_json::json;

    #[test]
    fn legacy_jobs_pause_only_the_affected_server_until_the_old_launcher_finishes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let profile = base.dir("profile")?;
        let a = base.dir("a")?;
        let b = base.dir("b")?;
        let first = Instance::new(Kind::Server, "First", a.path())?;
        let second = Instance::new(Kind::Server, "Second", b.path())?;
        let client = Instance::new(Kind::Client, "Guest", base.dir("client")?.path())?;
        Profile::open(profile.path())?.edit(|data| {
            for row in [first.clone(), second, client] {
                data.register(row)?;
            }
            Ok(())
        })?;
        let dir = profile.dir("modpack-lifecycle/active")?;
        let active = dir.child("job.json")?;
        let record = json!({"jobId":"job","schemaVersion":2,"target":{"stableServerId":first.id,"path":first.path},"phase":"committing"});
        write_json(&active, &record)?;
        {
            let app = Profile::open(profile.path())?;
            assert!(app.data.instances[0].root().is_err());
            assert!(app.data.instances[1].root().is_ok());
            assert!(app.data.instances[2].root().is_ok());
            assert!(app.check_folder(&a, Kind::Server).is_err());
            assert!(app.check_folder(&b, Kind::Server).is_ok());
            assert_eq!(crate::storage::read_json::<Value>(&active)?, record);
        }
        fs::write(&active, b"{broken")?;
        {
            let app = Profile::open(profile.path())?;
            assert!(app.data.instances[0].root().is_err());
            assert!(app.data.instances[1].root().is_err());
            assert!(app.data.instances[2].root().is_ok());
        }
        fs::remove_file(&active)?;
        assert!(
            Profile::open(profile.path())?.data.instances[0]
                .root()
                .is_ok()
        );
        Ok(())
    }

    #[test]
    fn imported_server_requires_a_completed_original_publication() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let app = Profile::open(root.dir("profile")?.path())?;
        let server = root.dir("server")?;
        let path = server
            .dir(".minecraft-core-state/operations/op")?
            .child("journal.json")?;
        let mut record = json!({"jobId":"op","schemaVersion":1,"type":"minecraft-core-operation-journal","phase":"publishing","swapStep":"candidate-published"});
        write_json(&path, &record)?;
        assert!(app.check_folder(&server, Kind::Server).is_err());
        assert!(app.check_folder(&server, Kind::Client).is_err());
        record["phase"] = json!("completed");
        write_json(&path, &record)?;
        assert!(app.check_folder(&server, Kind::Server).is_err());
        record["swapStep"] = json!("cleanup-complete");
        write_json(&path, &record)?;
        app.check_folder(&server, Kind::Server)?;
        record["jobId"] = json!("someone-else");
        write_json(&path, &record)?;
        assert!(app.check_folder(&server, Kind::Server).is_err());
        Ok(())
    }
}
