//! Shared folders are sometimes restored one file at a time, after an
//! update has committed. Remember the two exact payloads in the same batch
//! as the update. Never infer a replacement from a filename or a timestamp.
use super::*;

const PATH: &str = "minecraft-core-configs/replaced-shared-files.json";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Retired {
    sha256: String,
    successor: String,
    digest: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct History(BTreeMap<String, Retired>);

fn key(location: Location, file: &str) -> String {
    format!("{}/{}", location.folder(), file.to_lowercase())
}

impl History {
    pub(super) fn read(root: &Root) -> Result<Self> {
        read_or_default(&root.child(PATH)?)
    }

    /// Ordinary folders use one small read per listing. Only a reappearing
    /// filename can cause extra hashing, and both ends must still match.
    pub(super) fn hides(&self, root: &Root, location: Location, file: &str) -> Result<bool> {
        if self.0.is_empty() || location.validate(file).is_err() {
            return Ok(false);
        }
        let Some(r) = self.0.get(&key(location, file)) else {
            return Ok(false);
        };
        location.validate(&r.successor)?;
        if r.successor.eq_ignore_ascii_case(file) {
            return Ok(false);
        }
        let dir = format!("client/{}", location.folder());
        let old = root.child(&format!("{dir}/{file}"))?;
        if fingerprint(&old)?.as_ref() != Some(&r.sha256) {
            return Ok(false);
        }
        for suffix in ["", ".disabled"] {
            let path = root.child(&format!("{dir}/{}{suffix}", r.successor))?;
            if let Some(current) = fingerprint(&path)? {
                return Ok(current == r.digest);
            }
        }
        Ok(false)
    }
}

/// A verified downgrade may land on an exact file restored by folder sync.
/// The selected release, both payloads and any restored receipt must match.
pub(super) fn rollback(
    root: &Root,
    previous: &Item,
    release: &Release,
    digest: &str,
    receipt: &str,
) -> Result<Option<String>> {
    let location = previous.location;
    let history = History::read(root)?;
    let prior = history
        .0
        .get(&key(location, &release.file))
        .context("A file already uses this name. Review it in Content.")?;
    ensure!(
        matches!(
            location,
            Location::Shared | Location::Shaders | Location::Resources
        ) && previous.file.eq_ignore_ascii_case(&prior.successor)
            && previous.sha256 == prior.digest
            && prior.sha256 == digest
            && !release.project.is_empty()
            && previous.project_id == release.project,
        "The returned file does not match this release. Review it in Content."
    );
    let path = root.child(receipt)?;
    let stamp = fingerprint(&path)?;
    if stamp.is_some() {
        let meta: Value = crate::storage::read_json(&path)?;
        ensure!(
            meta["projectId"] == release.project
                && meta["versionId"] == release.id
                && meta["sha256"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(digest)),
            "The previous file details changed. Check the match in Content."
        );
    }
    Ok(stamp)
}

/// Accumulate every change before writing the single receipt. A later
/// upgrade of B to C carries verified A → B records forward to C as well.
#[derive(Default)]
pub(super) struct Replacements(BTreeMap<String, Retired>);

impl Replacements {
    pub(super) fn record(&mut self, previous: &Item, current: &Item) {
        if !matches!(
            current.location,
            Location::Shared | Location::Resources | Location::Shaders
        ) || previous.location != current.location
        {
            return;
        }
        self.0.insert(
            key(previous.location, &previous.file),
            Retired {
                sha256: previous.sha256.clone(),
                successor: current.file.clone(),
                digest: current.sha256.clone(),
            },
        );
    }

    pub(super) fn stage(self, root: &Root, batch: &mut Batch) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let path = root.child(PATH)?;
        let before = fingerprint(&path)?;
        let mut history = History::read(root)?;
        for (name, prior) in &mut history.0 {
            let Some((folder, _)) = name.split_once('/') else {
                continue;
            };
            let next = format!("{folder}/{}", prior.successor.to_lowercase());
            if let Some(change) = self.0.get(&next)
                && prior.digest == change.sha256
            {
                prior.successor.clone_from(&change.successor);
                prior.digest.clone_from(&change.digest);
            }
        }
        for (name, change) in self.0 {
            history.0.insert(name, change);
        }
        // A deliberate rollback can make a previous name current again.
        history.0.retain(|name, r| {
            name.split_once('/')
                .is_some_and(|(_, file)| file != r.successor.to_lowercase())
        });
        let data = serde_json::to_vec(&history)?;
        ensure!(
            data.len() as u64 <= crate::storage::JSON_LIMIT,
            "Replacement history exceeds the file size limit"
        );
        batch.put_checked(PATH, &data, before.as_deref())
    }
}

impl Store<'_> {
    pub(crate) fn replaced_share(&self, kind: &str, file: &str) -> Result<bool> {
        let location = Location::shared_folder(kind)?;
        History::read(self.root)?.hides(self.root, location, file)
    }
}
