//! Release metadata checks are advisory. Only an explicit new review may
//! resolve files and start a pack change. Notifications never supply paths,
//! executable links or installation instructions to the worker.
use super::{
    remote::{self, Identity, Source},
    state,
};
use crate::{
    catalog,
    job::Job,
    net::Web,
    profile::{Instance, Kind},
    storage::{Root, read_or_default, write_json},
    transaction,
};
use anyhow::{Context, Result, ensure};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub struct Release {
    pub id: String,
    pub version: String,
    pub published: i64,
    pub preview: bool,
    pub assets: Option<String>,
    pub complete: bool,
}

#[derive(Clone)]
pub struct Watch {
    pub server: String,
    pub identity: String,
    pub installed: Release,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Change {
    Update,
    Prerelease,
    SelectAsset,
    Changed,
}
impl Change {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Update => "Modpack update available",
            Self::Prerelease => "Modpack prerelease available",
            Self::Changed => "Modpack release source changed",
            Self::SelectAsset => "Choose a GitHub download",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Notice {
    pub id: String,
    pub server: String,
    pub identity: String,
    pub release: Release,
    pub change: Change,
    pub time: i64,
    pub read: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Last {
    identity: String,
    seen: Release,
    checked: Option<i64>,
    next: i64,
    failures: u8,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    last: BTreeMap<String, Last>,
    notices: VecDeque<Notice>,
}

#[derive(Clone)]
pub struct Inbox {
    profile: Root,
    state: Arc<Mutex<Saved>>,
}
const PATH: &str = "config/rust-release-notices.json";
const INTERVAL: i64 = 12 * 3600;

impl Inbox {
    pub fn open(profile: &Root) -> Result<Self> {
        let data: Saved = read_or_default(&profile.child(PATH)?)?;
        ensure!(
            data.last.len() <= 1000 && data.notices.len() <= 1000,
            "Too many notification records"
        );
        Ok(Self {
            profile: profile.clone(),
            state: Arc::new(Mutex::new(data)),
        })
    }
    fn edit<T>(&self, action: impl FnOnce(&mut Saved) -> Result<T>) -> Result<T> {
        let mut lock = self.state.lock().unwrap();
        let mut next = lock.clone();
        let result = action(&mut next)?;
        ensure!(next.last.len() <= 1000, "Too many tracked servers");
        self.profile.dir("config")?;
        write_json(&self.profile.child(PATH)?, &next)?;
        *lock = next;
        Ok(result)
    }
    pub fn unread_for(&self, id: &str) -> usize {
        self.unread_matching(id, None)
    }
    pub(crate) fn unread_matching(&self, id: &str, identity: Option<&str>) -> usize {
        self.state
            .lock()
            .unwrap()
            .notices
            .iter()
            .filter(|n| !n.read && n.server == id && identity.is_none_or(|key| n.identity == key))
            .count()
    }
    /// Only a release observed for this exact installation can appear on
    /// the overview. Reading its notification does not install the update.
    #[cfg(feature = "desktop")]
    pub(crate) fn newer_for(&self, watch: &Watch) -> Option<Release> {
        let saved = self.state.lock().unwrap();
        let last = saved.last.get(&watch.server)?;
        (last.identity == watch.identity
            && last.seen.id != watch.installed.id
            && last.seen.published > watch.installed.published
            && (!last.seen.preview || watch.installed.preview)
            && saved.notices.iter().any(|n| {
                n.server == watch.server && n.identity == watch.identity && n.release == last.seen
            }))
        .then(|| last.seen.clone())
    }
    pub fn list_for(&self, id: &str) -> Vec<Notice> {
        self.state
            .lock()
            .unwrap()
            .notices
            .iter()
            .filter(|n| n.server == id)
            .cloned()
            .collect()
    }
    pub fn list(&self) -> Vec<Notice> {
        self.state.lock().unwrap().notices.iter().cloned().collect()
    }
    pub fn is_empty(&self) -> bool {
        self.state.lock().unwrap().notices.is_empty()
    }
    pub fn unread(&self) -> usize {
        self.state
            .lock()
            .unwrap()
            .notices
            .iter()
            .filter(|n| !n.read)
            .count()
    }
    pub fn read(&self, id: &str) -> Result<()> {
        self.edit(|state| {
            state
                .notices
                .iter_mut()
                .find(|n| n.id == id)
                .context("Notification expired")?
                .read = true;
            Ok(())
        })
    }
    pub fn due(&self, watch: &Watch, now: i64) -> bool {
        self.state
            .lock()
            .unwrap()
            .last
            .get(&watch.server)
            .is_none_or(|record| {
                record.identity != watch.identity
                    || record.checked.is_some_and(|check| now < check)
                    || now >= record.next
            })
    }
    pub fn failed(&self, watch: &Watch, now: i64) -> Result<()> {
        self.edit(|state| {
            let last = state.entry(watch);
            last.failures = last.failures.saturating_add(1);
            let backoff = (900i64 << last.failures.saturating_sub(1).min(6)).min(INTERVAL);
            last.next = now.saturating_add(backoff);
            Ok(())
        })
    }
    pub fn record(&self, watch: &Watch, next: Option<Release>, now: i64) -> Result<Option<Notice>> {
        self.record_check(watch, next, now, false)
    }
    /// A manual check may find an update already in history. Reopen that result
    /// without emitting another notification or marking it unread.
    fn record_check(
        &self,
        watch: &Watch,
        next: Option<Release>,
        now: i64,
        manual: bool,
    ) -> Result<Option<Notice>> {
        self.edit(|state| {
            let last = state.entry(watch);
            let initial = last.checked.is_none();
            last.checked = Some(now);
            last.next = now.saturating_add(INTERVAL);
            last.failures = 0;
            let Some(candidate) = next else {
                return Ok(None);
            };
            if candidate.preview && !watch.installed.preview {
                return Ok(None);
            }
            let same = candidate.id == last.seen.id;
            if !same && candidate.published <= last.seen.published {
                return Ok(None);
            }
            let prior = std::mem::replace(&mut last.seen, candidate.clone());
            let change = if same {
                if initial || prior == candidate {
                    return Ok(if manual && !initial {
                        state
                            .notices
                            .iter()
                            .find(|n| {
                                n.server == watch.server
                                    && n.identity == watch.identity
                                    && n.release == candidate
                            })
                            .cloned()
                    } else {
                        None
                    });
                }
                Change::Changed
            } else if candidate.preview {
                Change::Prerelease
            } else if !candidate.complete {
                Change::SelectAsset
            } else {
                Change::Update
            };
            if state.notices.iter().any(|n| {
                n.server == watch.server
                    && n.identity == watch.identity
                    && n.release == candidate
                    && n.change == change
            }) {
                return Ok(None);
            }
            let note = Notice {
                id: Uuid::new_v4().to_string(),
                server: watch.server.clone(),
                identity: watch.identity.clone(),
                release: candidate,
                time: now,
                read: false,
                change,
            };
            state.notices.push_front(note.clone());
            state.notices.truncate(1000);
            Ok(Some(note))
        })
    }

    /// Only the registered instance owns the observation. A response arriving
    /// after a switch, detach or interrupted transaction is discarded.
    pub fn check(&self, item: &Instance, web: &Web, job: &Job) -> Result<Option<Notice>> {
        self.check_release(item, web, job, false)
    }
    pub fn check_now(&self, item: &Instance, web: &Web, job: &Job) -> Result<Option<Notice>> {
        self.check_release(item, web, job, true)
    }
    fn check_release(
        &self,
        item: &Instance,
        web: &Web,
        job: &Job,
        force: bool,
    ) -> Result<Option<Notice>> {
        if item.kind != Kind::Server {
            return Ok(None);
        }
        let root = item.root()?;
        job.check()?;
        if transaction::needs_recovery(&root)? {
            return Ok(None);
        }
        let Some(pack) = state::read(&root, Kind::Server)? else {
            return Ok(None);
        };
        let Some(source) = &pack.source else {
            return Ok(None);
        };
        let Some(watch) = Watch::new(&item.id, source, &pack.fingerprint()?)? else {
            return Ok(None);
        };
        let now = chrono::Utc::now().timestamp();
        if !force && !self.due(&watch, now) {
            return Ok(None);
        }
        let remote = latest(web, source, watch.installed.preview);
        job.check()?;
        if transaction::needs_recovery(&root)? {
            return Ok(None);
        }
        let Some(current) = state::read(&root, Kind::Server)? else {
            return Ok(None);
        };
        if watch.identity != current.fingerprint()? {
            return Ok(None);
        }
        match remote {
            Ok(value) => self.record_check(&watch, value, now, force),
            Err(error) => {
                self.failed(&watch, now)?;
                Err(error)
            }
        }
    }
    pub fn retain(&self, servers: &[Instance]) -> Result<()> {
        let keep = |id: &str| servers.iter().any(|i| i.kind == Kind::Server && i.id == id);
        if self.state.lock().unwrap().last.keys().all(|id| keep(id)) {
            return Ok(());
        }
        self.edit(|state| {
            state.last.retain(|id, _| keep(id));
            state.notices.retain(|n| keep(&n.server));
            Ok(())
        })
    }
}

impl Saved {
    fn entry(&mut self, watch: &Watch) -> &mut Last {
        let fresh = || Last {
            identity: watch.identity.clone(),
            seen: watch.installed.clone(),
            checked: None,
            next: 0,
            failures: 0,
        };
        let record = self.last.entry(watch.server.clone()).or_insert_with(fresh);
        if record.identity != watch.identity {
            *record = fresh();
        }
        record
    }
}

fn timestamp(iso: &str) -> Result<i64> {
    Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis())
}

impl Watch {
    /// The dashboard already reads this small header. Don't hash every
    /// managed file or query a provider to draw an update card.
    #[cfg(feature = "desktop")]
    pub(crate) fn from_header(server: &str, header: &serde_json::Value) -> Option<Self> {
        if header["schemaVersion"] != 1 || header["modpackManaged"] != true {
            return None;
        }
        let source: Source = serde_json::from_value(header["source"].clone()).ok()?;
        let runtime = serde_json::from_value(header["runtime"].clone()).ok()?;
        let options: Vec<String> =
            serde_json::from_value(header["selectedOptionalFiles"].clone()).ok()?;
        let identity = source.fingerprint(&runtime, &options).ok()?;
        Self::new(server, &source, &identity).ok().flatten()
    }

    fn new(server: &str, source: &Source, fingerprint: &str) -> Result<Option<Self>> {
        let id = match &source.identity {
            Identity::Modrinth { version_id, .. } => version_id,
            Identity::Github { release_id, .. } => release_id,
            Identity::Local { .. } => return Ok(None),
        };
        let preview = source
            .meta
            .get("prerelease")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let published = source
            .meta
            .get("publishedAt")
            .and_then(|v| v.as_str())
            .map(timestamp)
            .transpose()?
            .unwrap_or(0);
        let installed = Release {
            id: id.clone(),
            version: source.version.clone(),
            published,
            preview,
            assets: None,
            complete: true,
        };
        Ok(Some(Self {
            server: server.into(),
            identity: fingerprint.into(),
            installed,
        }))
    }
}
fn newest(releases: Vec<Release>, preview: bool) -> Option<Release> {
    releases
        .into_iter()
        .filter(|r| preview || !r.preview)
        .max_by(|a, b| a.published.cmp(&b.published).then_with(|| a.id.cmp(&b.id)))
}

fn github_release(row: &remote::Release, pattern: Option<&serde_json::Value>) -> Result<Release> {
    let mut parts = row
        .assets
        .iter()
        .map(|a| {
            (
                &a.id,
                &a.file,
                &a.modified,
                a.artifact.size,
                &a.artifact.sha256,
                &a.artifact.sha512,
            )
        })
        .collect::<Vec<_>>();
    parts.sort_unstable();
    let assets = hex::encode(Sha256::digest(serde_json::to_vec(&parts)?));
    let complete = if let Some(pattern) = pattern.filter(|v| !v.is_null()) {
        row.suggested(pattern).is_some()
    } else {
        row.groups().iter().any(|group| group.complete)
    };
    Ok(Release {
        id: row.id.clone(),
        version: row.tag.clone(),
        published: timestamp(&row.published)?,
        preview: row.prerelease,
        assets: Some(assets),
        complete,
    })
}

fn latest(web: &Web, source: &Source, preview: bool) -> Result<Option<Release>> {
    match &source.identity {
        Identity::Github {
            repository_id,
            github_owner,
            github_repo,
            ..
        } => {
            let git = remote::Github {
                owner: github_owner.clone(),
                repo: github_repo.clone(),
                tag: None,
            };
            let rows = git.releases(web, 1)?;
            ensure!(
                rows.iter().all(|r| r.repository.id == *repository_id),
                "The GitHub repository changed"
            );
            Ok(newest(
                rows.iter()
                    .map(|row| github_release(row, source.meta.get("assetPattern")))
                    .collect::<Result<_>>()?,
                preview,
            ))
        }
        Identity::Modrinth { project_id, .. } => {
            let rows = catalog::versions(web, project_id, "modpack", "", "")?;
            ensure!(
                rows.iter().all(|r| r.project == *project_id),
                "The Modrinth project changed"
            );
            Ok(newest(
                rows.into_iter()
                    .map(|r| {
                        Ok(Release {
                            id: r.id,
                            version: r.number,
                            published: timestamp(&r.published)?,
                            preview: r.channel != "release",
                            assets: None,
                            complete: true,
                        })
                    })
                    .collect::<Result<_>>()?,
                preview,
            ))
        }
        Identity::Local { .. } => Ok(None),
    }
}

#[test]
fn a_repeated_manual_check_returns_the_current_update_without_notifying_twice() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Inbox::open(&crate::storage::Root::open(tmp.path())?)?;
    let release = |n: i64| Release {
        id: n.to_string(),
        version: format!("1.{n}"),
        published: n,
        preview: false,
        assets: None,
        complete: true,
    };
    let mut watch = Watch {
        server: "a".into(),
        identity: "current".into(),
        installed: release(1),
    };
    let note = store.record(&watch, Some(release(2)), 10)?.unwrap();
    store.read(&note.id)?;
    assert!(store.record(&watch, Some(release(2)), 11)?.is_none());
    let again = store
        .record_check(&watch, Some(release(2)), 12, true)?
        .unwrap();
    assert_eq!(again.id, note.id);
    assert!(again.read);
    assert_eq!(store.unread(), 0);
    assert_eq!(store.list_for("a").len(), 1);
    assert!(
        store
            .record_check(&watch, Some(release(1)), 13, true)?
            .is_none()
    );
    watch.identity = "updated".into();
    watch.installed = release(2);
    assert!(
        store
            .record_check(&watch, Some(release(2)), 14, true)?
            .is_none()
    );
    Ok(())
}
