//! The refresh button and the periodic client check share the same read.
//! A failed connection must not leave an old offer usable on the Mods tab.
use super::*;
use crate::management::Session;

pub(in crate::desktop) struct Snapshot {
    pub(super) data: Listing,
    location: Location,
    local_pack: bool,
    peer: Option<Box<(Session, Value)>>,
}

// Reuse local digests only inside this one display refresh.
struct Offers {
    files: Vec<Value>,
    changes: Changes,
    verified: BTreeMap<String, String>,
}

impl Offers {
    fn check(root: &Root, location: Location, files: Vec<Value>, job: &Job) -> Result<Self> {
        let selected = files
            .iter()
            .filter_map(|row| row["fileName"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let mut verified = BTreeMap::new();
        let changes = management::inspect_changes(
            root,
            location.folder(),
            &files,
            &selected,
            job,
            |name, hash| {
                verified.insert(name.to_owned(), hash);
            },
        )?;
        Ok(Self {
            files,
            changes,
            verified,
        })
    }

    fn attach(self, data: &mut Listing, root: &Root, location: Location, job: &Job) -> Result<()> {
        data.items = Store::new(root, Kind::Client).list_with(location, job, |file, path| {
            // Use the exact on-disk name so a disabled or personal file always
            // gets its own digest. An edit still checks the file again.
            match self.verified.get(file) {
                Some(hash) => Ok(hash.clone()),
                None => crate::storage::sha256(path),
            }
        })?;
        data.remote = client::Table::new(self.files, &data.items, &self.changes);
        Ok(())
    }
}

impl Listing {
    pub(super) fn local(root: &Root, kind: Kind, location: Location, job: &Job) -> Result<Self> {
        Ok(Self {
            items: Store::new(root, kind).list(location, job)?,
            ..Self::settings(root, kind)?
        })
    }
    fn settings(root: &Root, kind: Kind) -> Result<Self> {
        Ok(Self {
            managed: state::active(root, kind)?,
            watches: mods::watches(root)?,
            history: mods::history(root)?,
            ignored: mods::ignored(root)?,
            ..Default::default()
        })
    }
}

impl Snapshot {
    pub(in crate::desktop) fn read(
        root: &Root,
        location: Location,
        session: Option<Session>,
        paired: Option<&Instance>,
        job: &Job,
    ) -> Result<Self> {
        let data = Listing::settings(root, Kind::Client)?;
        let mut snap = Self {
            local_pack: data.managed,
            data,
            location,
            peer: None,
        };
        let offers = snap.connect(root, session, paired, job);
        job.check()?;
        let data = &mut snap.data;
        match offers {
            Ok(Some(offers)) => offers.attach(data, root, location, job)?,
            other => {
                if let Err(error) = other {
                    data.unavailable = Some(crate::diagnostics::scrub(&format!("{error:#}")));
                }
                data.items = Store::new(root, Kind::Client).list(location, job)?;
            }
        }
        data.issues = mods::issues(
            &data.items,
            data.rt.as_ref().map_or("", |r| r.loader_family.as_str()),
        );
        job.check()?;
        Ok(snap)
    }

    fn connect(
        &mut self,
        root: &Root,
        session: Option<Session>,
        paired: Option<&Instance>,
        job: &Job,
    ) -> Result<Option<Offers>> {
        let session = match session {
            Some(s) => s,
            None if paired.is_some() => Session::reconnect_from(root, paired, job)?,
            None => anyhow::bail!("Connect to your host to check for required files."),
        };
        let info = session.info_with(job)?;
        self.peer = Some(Box::new((session, info)));
        let (session, info) = self.peer.as_deref().unwrap();
        self.data.managed |=
            !info["clientModpack"].is_null() || !info["clientModpackError"].is_null();
        if self.data.managed {
            return Ok(None);
        }
        self.data.rt = Some(management::required_runtime(info)?);
        let location = self.location;
        let offered = if location == Location::Mods {
            management::offered_mods(info)?.to_vec()
        } else {
            session.assets_with(location.folder(), job)?
        };
        Offers::check(root, location, offered, job).map(Some)
    }
}

impl Content {
    pub(in crate::desktop) fn clear_offers(&mut self) {
        self.data.remote = client::Table::default();
        self.data.unavailable = Some("Connect to your host to check for required files.".into());
        self.fallback = None;
    }
    pub(in crate::desktop) fn sync_location(&self) -> Option<Location> {
        (self.mode == Mode::Installed
            && self.checked
            && self.manual.is_none()
            && self.imports.is_empty()
            && self.proposal.is_none()
            && self.fallback.is_none())
        .then_some(self.location)
    }
}

impl Desktop {
    pub(in crate::desktop) fn apply_sync(&mut self, mut snapshot: Snapshot, background: bool) {
        if self.page != Page::Mods
            || self.content.location != snapshot.location
            || (background && self.content.sync_location() != Some(snapshot.location))
        {
            return;
        }
        self.friend.managed = snapshot.local_pack;
        if let Some((session, info)) = snapshot.peer.map(|pair| *pair) {
            let changed = self.friend.info["clientModpack"] != info["clientModpack"]
                || self.friend.info["clientModpackError"] != info["clientModpackError"];
            if changed {
                self.discard_client_review();
                self.friend.verified = false;
                self.reset_client_checks();
            }
            self.connect_peer(session, info);
            if changed && self.friend.matching() {
                self.refresh_pack();
            }
            if snapshot.data.unavailable.is_none() {
                self.content.last_sync = chrono::Local::now().format("%-I:%M:%S %p").to_string();
            }
        } else {
            snapshot.data.managed |= self.friend.matching();
            self.client_disconnected();
            if !background
                && self.friend.paired()
                && let Some(error) = &snapshot.data.unavailable
            {
                self.log(format!("Failed to connect to server: {error}"), true);
            }
        }
        if background && self.content.data.rt != snapshot.data.rt {
            self.content.updates = None;
            self.content.local_versions.clear();
            self.reset_client_checks();
        }
        self.content.data = snapshot.data;
    }
}

#[test]
fn only_current_verified_files_supply_digests_for_the_same_client_view() -> Result<()> {
    use crate::storage::sha256;
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let folder = root.dir("mods")?;
    let file = folder.child("local.jar")?;
    fs::write(&file, b"abc")?;
    fs::write(folder.child("local.jar.disabled")?, b"def")?;
    let original = sha256(&file)?;
    let offer = serde_json::json!({
        "fileName":"local.jar", "size":3, "required":false,
        "checksum":"900150983CD24FB0D6963F7D28E17F72",
        "sha256":original.to_uppercase()
    });
    let read = |offer| Offers::check(&root, Location::Mods, vec![offer], &Job::default());
    let first = read(offer.clone())?;
    assert!(first.changes.ready());
    // The normalized digest comes from the local read. A disabled copy is independent.
    assert_eq!(first.verified.get("local.jar"), Some(&original));
    assert!(!first.verified.contains_key("local.jar.disabled"));
    let mut view = Listing::default();
    first.attach(&mut view, &root, Location::Mods, &Job::default())?;
    assert_eq!(view.items.len(), 2);
    for item in &view.items {
        let name = if item.enabled {
            "local.jar"
        } else {
            "local.jar.disabled"
        };
        assert_eq!(item.sha256, sha256(&folder.child(name)?)?);
    }
    for field in ["checksum", "sha256"] {
        let mut bad = offer.clone();
        bad[field] = "0000".into();
        let invalid = read(bad)?;
        assert_eq!(invalid.changes.changed, ["local.jar"]);
        assert!(invalid.verified.is_empty());
    }
    let timestamp = fs::metadata(&file)?.modified()?;
    fs::write(&file, b"xyz")?;
    fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(timestamp)?;
    let updated = read(offer.clone())?;
    assert_eq!(updated.changes.changed, ["local.jar"]);
    assert!(updated.verified.is_empty());
    fs::remove_file(&file)?;
    let missing = read(offer)?;
    assert_eq!(missing.changes.missing, ["local.jar"]);
    assert!(missing.verified.is_empty());
    Ok(())
}
