//! Shared files have two possible origins. Check the complete local selection
//! first, then fetch only missing bytes and publish everything in one journal.
use super::{Batch, Job, Root, Session, SharedDownload, check_content, hashes_with, text};
use crate::{
    control::Source,
    job::downloads::{Origin, Stage},
    net::Artifact,
    storage::optional_meta,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
};

pub(super) struct Offer<'a> {
    pub name: &'a str,
    path: String,
    size: u64,
    md5: &'a str,
    sha: Option<&'a str>,
    row: &'a Value,
}

impl<'a> Offer<'a> {
    pub(super) fn new(kind: &str, row: &'a Value) -> Result<Self> {
        let name = text(row, "fileName")?;
        check_content(kind, name)?;
        let size = row["size"]
            .as_u64()
            .filter(|n| *n <= 2 << 30)
            .context("Invalid host file size")?;
        let md5 = text(row, "checksum")?;
        let sha = row["sha256"].as_str();
        ensure!(
            md5.len() == 32
                && md5.bytes().all(|b| b.is_ascii_hexdigit())
                && sha.is_none_or(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "Invalid host checksum for {name}"
        );
        Ok(Self {
            name,
            path: format!("{kind}/{name}"),
            size,
            md5,
            sha,
            row,
        })
    }

    fn matches(&self, size: u64, (md5, sha): &(String, String)) -> bool {
        self.size == size
            && md5.eq_ignore_ascii_case(self.md5)
            && self.sha.is_none_or(|s| sha.eq_ignore_ascii_case(s))
    }

    fn version(&self) -> Result<&str> {
        text(self.row, "versionId")
            .with_context(|| format!("{} does not have a Modrinth version", self.name))
    }
    fn project(&self) -> Result<&str> {
        text(self.row, "projectId")
            .with_context(|| format!("{} does not have a Modrinth project", self.name))
    }

    fn review(&self, root: &Root, kind: &str, owned: Option<&String>, job: &Job) -> Result<Plan> {
        let name = self.name;
        let target = root.child(&self.path)?;
        let original = optional_meta(&target)?;
        let hidden = root.child(&format!("{}.disabled", self.path))?;
        if let Some(meta) = optional_meta(&hidden)? {
            ensure!(
                kind == "mods" && original.is_none() && meta.is_file() && owned.is_some(),
                "A disabled copy of {name} already exists"
            );
            let digests = hashes_with(&hidden, Some(job))?;
            ensure!(
                Some(&digests.1) == owned,
                "The disabled copy of {name} was modified. Move it before syncing."
            );
            return if self.matches(meta.len(), &digests) {
                Ok(Plan::Enable(digests.1))
            } else {
                Ok(Plan::Download {
                    before: None,
                    disabled: Some(digests.1),
                })
            };
        }
        let before = if let Some(meta) = original {
            ensure!(meta.is_file(), "Expected a file for {name}");
            let digests = hashes_with(&target, Some(job))?;
            if self.matches(meta.len(), &digests) {
                return Ok(Plan::Current);
            }
            ensure!(
                Some(&digests.1) == owned,
                "{name} has been modified. Keep or move it before syncing."
            );
            Some(digests.1)
        } else {
            None
        };
        Ok(Plan::Download {
            before,
            disabled: None,
        })
    }
}

enum Plan {
    Current,
    Enable(String),
    Download {
        before: Option<String>,
        disabled: Option<String>,
    },
}

struct Pending<'a> {
    file: &'a Offer<'a>,
    source: Source,
    before: Option<String>,
    disabled: Option<String>,
}

pub(super) struct Transfer<'a> {
    pub session: &'a Session,
    pub root: &'a Root,
    pub kind: &'a str,
    pub routes: super::Routes<'a>,
}

impl Transfer<'_> {
    fn catalog(
        &self,
        pending: &[Pending<'_>],
        job: &Job,
    ) -> Result<BTreeMap<String, (String, Artifact)>> {
        let mut ids = BTreeSet::new();
        let Some(web) = self.routes.web() else {
            return Ok(BTreeMap::new());
        };
        let catalog = pending.iter().filter(|p| p.source == Source::Modrinth);
        for record in catalog.clone() {
            let offer = record.file;
            offer.project()?;
            ids.insert(offer.version()?);
        }
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        job.report("Checking Modrinth versions", 0, 0);
        let kind = crate::mods::Location::shared_folder(self.kind)?.kind();
        let files = crate::catalog::shared_files(kind, web, ids, job)
            .context(SharedDownload(Source::Modrinth))?;
        for record in catalog {
            let offer = record.file;
            let (project, file) = files
                .get(offer.version()?)
                .context("Missing Modrinth release")?;
            if offer.project()? != project || file.size != Some(offer.size) {
                return Err(anyhow::anyhow!(
                    "Modrinth record differs from the host's copy of {}",
                    offer.name
                ))
                .context(SharedDownload(Source::Modrinth));
            }
        }
        Ok(files)
    }

    fn fetch_from_host(&self, offer: &Offer<'_>, stage: &Path, job: &Job) -> Result<()> {
        let safe =
            percent_encoding::utf8_percent_encode(offer.name, percent_encoding::NON_ALPHANUMERIC);
        let path = if self.kind == "mods" {
            format!("/api/mods/download/{safe}?location=client")
        } else {
            format!("/api/assets/download/{}/{safe}", self.kind)
        };
        let server = SharedDownload(Source::Server);
        let response = self
            .session
            .get(&path, job)
            .map_err(|e| server.classify(e))?;
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(super::DownloadsDisabled.into());
        }
        if !response.status().is_success() {
            return Err(anyhow::anyhow!("Host could not send {}", offer.name)).context(server);
        }
        let mut out = File::create_new(stage)?;
        crate::archive::copy_bounded(response, &mut out, offer.size, job)
            .map_err(|e| server.classify(e))?;
        out.sync_all()?;
        Ok(())
    }

    pub(super) fn stage(
        &self,
        offers: &[Offer<'_>],
        ownership: &mut BTreeMap<String, String>,
        batch: &mut Batch,
        job: &Job,
    ) -> Result<usize> {
        let plans = job.map_files(offers.len(), "Checking installed files", |i| {
            let offer = &offers[i];
            offer.review(self.root, self.kind, ownership.get(offer.name), job)
        })?;
        // Only put work that still needs a payload in the download drawer.
        // Restoring a disabled copy is a local action.
        let mut pending = Vec::new();
        for (file, plan) in offers.iter().zip(plans) {
            job.check()?;
            match plan {
                Plan::Current => {}
                Plan::Enable(sha) => {
                    let hidden = format!("{}.disabled", file.path);
                    batch.copy_checked(&file.path, &self.root.child(&hidden)?, None, &sha)?;
                    batch.remove_checked(&hidden, &sha)?;
                }
                Plan::Download { before, disabled } => pending.push(Pending {
                    source: self.routes.resolve(file.row)?,
                    file,
                    before,
                    disabled,
                }),
            }
        }
        if pending.is_empty() {
            return Ok(0);
        }
        let catalog = self.catalog(&pending, job)?;
        let queue = job.schedule(pending.len(), |i| {
            let origin = match pending[i].source {
                Source::Modrinth => Origin::Provider("Modrinth"),
                Source::Server => Origin::Server,
            };
            let file = pending[i].file;
            (file.name, origin, Some(file.size))
        });
        let temp = batch.download_workspace()?;
        let output = |i: usize| temp.path().join(i.to_string());
        // A private Minecraft host also needs headroom to run the game.
        let workers = if pending.iter().any(|p| p.source == Source::Server) {
            4
        } else {
            8
        };
        let digests = queue.run(
            workers,
            |i| pending[i].file.name,
            |i, worker| {
                worker.check()?;
                let file = pending[i].file;
                let stage = output(i);
                if pending[i].source == Source::Modrinth {
                    let web = self.routes.web().context("Missing Modrinth provider")?;
                    let (_, artifact) = catalog
                        .get(file.version()?)
                        .context("Missing Modrinth release")?;
                    web.fetch(artifact, &stage, worker)
                        .map_err(|e| SharedDownload(Source::Modrinth).classify(e))?;
                } else {
                    self.fetch_from_host(file, &stage, worker)?;
                }
                worker.stage_file(Stage::Verifying);
                let hashes = hashes_with(&stage, Some(worker))?;
                ensure!(
                    file.matches(stage.metadata()?.len(), &hashes),
                    "{} failed verification",
                    file.name
                );
                Ok(hashes.1)
            },
        )?;

        let count = pending.len();
        for (i, (record, sha)) in pending.into_iter().zip(digests).enumerate() {
            job.check()?;
            let Pending {
                file,
                before,
                disabled,
                ..
            } = record;
            let hidden = format!("{}.disabled", file.path);
            if let Some(sha) = disabled {
                batch.remove_checked(&hidden, &sha)?;
            } else {
                ensure!(
                    !self.root.child(&hidden)?.try_exists()?,
                    "A disabled copy of {} appeared during download",
                    file.name
                );
            }
            batch
                .adopt_download(&file.path, &output(i), before.as_deref(), &sha)
                .with_context(|| format!("{} changed during download", file.name))?;
            ownership.insert(file.name.into(), sha);
        }
        temp.close()?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{job::downloads::Tracker, management::Management, profile::Server};

    #[test]
    fn launch_rechecks_new_host_requirements_and_rejects_damaged_assets() -> Result<()> {
        use crate::{
            mods::{Location, Store},
            profile::Kind,
        };
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let host = base.dir("host")?;
        let player = base.dir("player")?;
        Server {
            version: Some("1.21.1".into()),
            ..Default::default()
        }
        .save(&host)?;
        let service =
            Management::start(&base.dir("profile")?, &host, "qa", "127.0.0.1:0".parse()?)?;
        let peer = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
        let job = Job::default();
        let store = Store::new(&host, Kind::Server);
        for (kind, loc) in [
            ("shaderpacks", Location::Shaders),
            ("resourcepacks", Location::Resources),
        ] {
            let dir = host.dir(&format!("client/{kind}"))?;
            std::fs::write(dir.child("optional.zip")?, b"extra")?;
            std::fs::write(dir.child("selected.zip")?, b"pack")?;
            let selected = || -> Result<_> {
                store
                    .list(loc, &job)?
                    .into_iter()
                    .find(|row| row.file == "selected.zip")
                    .context("Missing test pack")
            };
            peer.verify_required_assets(&player, &job)?;
            store.set_asset_required(&selected()?, true, &job)?;
            assert!(peer.verify_required_assets(&player, &job).is_err());
            assert_eq!(peer.sync_assets(&player, kind, &[], &job)?, 1);
            peer.verify_required_assets(&player, &job)?;
            assert!(!player.child(&format!("{kind}/optional.zip"))?.exists());
            std::fs::write(player.child(&format!("{kind}/selected.zip"))?, b"oops")?;
            assert!(peer.verify_required_assets(&player, &job).is_err());
            store.set_asset_required(&selected()?, false, &job)?;
            peer.verify_required_assets(&player, &job)?;
        }
        Ok(())
    }

    #[test]
    fn restored_disabled_client_files_stay_out_of_the_listing_and_old_download_links() -> Result<()>
    {
        use crate::mods::{Edit, Location, Store};
        use crate::profile::Kind;
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let host = base.dir("host")?;
        Server {
            version: Some("1.21.1".into()),
            ..Default::default()
        }
        .save(&host)?;
        let folder = host.dir("client/mods")?;
        let active = folder.child("shared.jar")?;
        let off = folder.child("shared.jar.disabled")?;
        std::fs::write(&active, b"first")?;
        // A file disabled on the server side only is still a valid client mod.
        std::fs::write(host.dir("mods")?.child("shared.jar.disabled")?, b"first")?;
        let profile = base.dir("profile")?;
        let manager = Management::start(&profile, &host, "qa", "127.0.0.1:0".parse()?)?;
        let peer = Session::register(&manager.invite("127.0.0.1")?, "user", "Player")?;
        let player = base.dir("client")?;
        let job = Job::default();
        let route = "/api/mods/download/shared.jar?location=client";
        let count = || -> Result<_> {
            let info = peer.info()?;
            Ok((
                info["requiredMods"].as_array().unwrap().len(),
                info["allClientMods"].as_array().unwrap().len(),
            ))
        };
        assert_eq!(count()?, (1, 1));
        assert_eq!(peer.get(route, &job)?.status().as_u16(), 200);
        let existing = base.dir("previously-synced")?;
        assert_eq!(peer.sync(&existing, &[], &job)?, 1);
        let store = Store::new(&host, Kind::Server);
        let shared = || store.list(Location::Shared, &job);
        store.edit(&shared()?[0], Edit::Toggle, &job)?;
        assert_eq!(count()?, (0, 0));
        // A folder sync restores the old active name, leaving both on disk.
        std::fs::copy(&off, &active)?;
        assert_eq!(count()?, (0, 0));
        assert_eq!(peer.get(route, &job)?.status().as_u16(), 404);
        let diff = crate::management::changes(&existing, "mods", &[], &[], &job)?;
        assert_eq!(diff.withdrawn, ["shared.jar"]);
        peer.sync_reviewed(&existing, &[], &diff, None, &job)?;
        assert!(!existing.child("mods/shared.jar")?.exists());
        assert_eq!(
            std::fs::read(existing.child("mods/shared.jar.disabled")?)?,
            b"first"
        );
        assert_eq!(
            crate::management::changes(&existing, "mods", &[], &[], &job)?.count(),
            0
        );
        crate::mods::set_required(&profile, "shared.jar", false)?;
        assert_eq!(count()?, (0, 0));
        assert_eq!(peer.sync(&player, &[], &job)?, 0);
        assert!(!player.child("mods/shared.jar")?.exists());
        let hidden = shared()?;
        assert_eq!(hidden.len(), 1);
        assert!(!hidden[0].enabled && off.exists() && active.exists());
        // Different bytes in a same-named file must never be silently merged.
        std::fs::write(&active, b"other")?;
        assert_eq!(count()?, (0, 1));
        assert_eq!(peer.get(route, &job)?.status().as_u16(), 200);
        assert_eq!(shared()?.len(), 2);
        assert!(store.edit(&hidden[0], Edit::Toggle, &job).is_err());
        assert_eq!(std::fs::read(&active)?, b"other");
        std::fs::copy(&off, &active)?;
        store.edit(&hidden[0], Edit::Toggle, &job)?;
        assert!(!off.exists());
        assert_eq!(std::fs::read(&active)?, b"first");
        assert_eq!(count()?, (0, 1));
        assert!(host.child("mods/shared.jar.disabled")?.exists());
        manager.stop();
        Ok(())
    }

    #[test]
    fn only_files_that_need_transferring_appear_in_the_queue() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let host = base.dir("host")?;
        Server {
            version: Some("1.21.1".into()),
            ..Default::default()
        }
        .save(&host)?;
        let jars = host.dir("client/mods")?;
        for name in ["first.jar", "second.jar", "third.jar"] {
            std::fs::write(jars.child(name)?, name)?;
        }
        let player = base.dir("player")?;
        let service =
            Management::start(&base.dir("profile")?, &host, "qa", "127.0.0.1:0".parse()?)?;
        let session = Session::register(&service.invite("127.0.0.1")?, "guest", "Guest")?;
        assert_eq!(session.sync(&player, &[], &Job::default())?, 3);
        std::fs::write(jars.child("second.jar")?, b"new")?;
        let mut job = Job::observed();
        let tracker = Tracker::default();
        job.watch_downloads(tracker.clone());
        assert_eq!(session.sync(&player, &[], &job)?, 1);
        let entries = tracker.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name.as_ref(), "second.jar");
        assert_eq!(entries[0].origin, Origin::Server);
        assert_eq!(entries[0].bytes, 3);
        assert_eq!(session.sync(&player, &[], &job)?, 0);
        assert_eq!(tracker.entries().len(), 1);
        service.stop();
        Ok(())
    }

    #[test]
    fn download_permission_applies_to_existing_sessions_and_all_file_routes() -> Result<()> {
        use crate::storage::write_json;
        use serde_json::json;
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let host = base.dir("host")?;
        let config = host.child(crate::profile::SERVER_CONFIG)?;
        let mut settings = json!({"version":"1.21.1"});
        write_json(&config, &settings)?;
        let manifests = host.dir("client/minecraft-core-manifests")?;
        let routes = [
            (
                "mods",
                "shared.jar",
                "/api/mods/download/shared.jar?location=client",
            ),
            (
                "shaderpacks",
                "sky.zip",
                "/api/assets/download/shaderpacks/sky.zip",
            ),
            (
                "resourcepacks",
                "sky.zip",
                "/api/assets/download/resourcepacks/sky.zip",
            ),
        ];
        for (kind, name, _) in routes {
            let dir = host.dir(&format!("client/{kind}"))?;
            std::fs::write(dir.child(name)?, kind.as_bytes())?;
            let prefix = if kind == "mods" {
                String::new()
            } else {
                format!("{kind}-")
            };
            write_json(
                &manifests.child(&format!("{prefix}{name}.json"))?,
                &json!({
                    "projectId":kind,"versionId":"exact", "sha256":crate::storage::sha256(&dir.child(name)?)?
                }),
            )?;
        }
        let manager = Management::start(
            &base.dir("profile")?,
            &host,
            "world",
            "127.0.0.1:0".parse()?,
        )?;
        let player = base.dir("player")?;
        let peer = Session::register(&manager.invite("127.0.0.1")?, "guest", "Guest")?;
        let job = Job::default();
        // Legacy host files behave as before until the owner changes the setting.
        assert!(peer.get(routes[0].2, &job)?.status().is_success());
        for allowed in [false, true, false] {
            settings["allowServerDownloads"] = allowed.into();
            write_json(&config, &settings)?;
            for (kind, name, path) in routes {
                let response = peer.get(path, &job)?;
                assert_eq!(
                    response.status().as_u16(),
                    if allowed { 200 } else { 403 },
                    "{kind}"
                );
                let rows = if kind == "mods" {
                    let listing = super::super::read_response(peer.get("/api/mods/list", &job)?)?;
                    assert_eq!(listing["allowServerDownloads"], allowed);
                    listing["mods"]["client"].as_array().unwrap().clone()
                } else {
                    peer.assets(kind)?
                };
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["fileName"], name);
                assert_eq!(rows[0]["projectId"], kind, "assets use distinct manifests");
                assert_eq!(rows[0]["downloadUrl"].is_string(), allowed);
            }
            let info = peer.info()?;
            assert_eq!(info["allowServerDownloads"], allowed);
            assert_eq!(peer.status()?["allowServerDownloads"], allowed);
            assert_eq!(info["requiredMods"][0]["versionId"], "exact");
            assert_eq!(info["allClientMods"][0]["downloadUrl"].is_string(), allowed);
            if !allowed {
                assert_eq!(
                    peer.get("/api/assets/download/mods/shared.jar", &job)?
                        .status()
                        .as_u16(),
                    403
                );
                assert_eq!(
                    peer.get("/api/mods/download/shared.jar", &job)?
                        .status()
                        .as_u16(),
                    403
                );
                let error = peer.sync(&player, &[], &job).unwrap_err();
                assert!(error.to_string().contains("disabled"), "{error:#}");
                assert!(error.downcast_ref::<SharedDownload>().is_none());
                assert!(!player.child("mods/shared.jar")?.exists());
            }
        }
        // An invalid/missing policy during recovery must not open the file routes.
        for invalid in [
            r#"{"allowServerDownloads":"false"}"#,
            "{",
            "[]",
            "null",
            r#"{"maxRam":"broken"}"#,
        ] {
            std::fs::write(&config, invalid)?;
            assert_eq!(peer.get(routes[0].2, &job)?.status().as_u16(), 403);
        }
        std::fs::remove_file(&config)?;
        assert_eq!(peer.get(routes[0].2, &job)?.status().as_u16(), 403);
        let mut recovered = crate::profile::Server::load(&host)?;
        assert!(!recovered.allow_server_downloads);
        recovered.max_ram = 5;
        recovered.save(&host)?;
        assert_eq!(peer.get(routes[0].2, &job)?.status().as_u16(), 403);
        manager.stop();
        Ok(())
    }

    #[test]
    fn download_permission_keeps_owned_local_files_and_prevents_partial_updates() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let host = base.dir("host")?;
        let player = base.dir("player")?;
        let config = host.child(crate::profile::SERVER_CONFIG)?;
        let jars = host.dir("client/mods")?;
        let assets = host.dir("client/shaderpacks")?;
        let job = Job::default();
        let save = |allow| {
            crate::storage::write_json(
                &config,
                &serde_json::json!({
                    "version":"1.21.1", "allowServerDownloads":allow
                }),
            )
        };
        save(true)?;
        std::fs::write(jars.child("old.jar")?, b"keep")?;
        std::fs::write(assets.child("one.zip")?, b"one")?;
        let manager = Management::start(
            &base.dir("profile")?,
            &host,
            "world",
            "127.0.0.1:0".parse()?,
        )?;
        let peer = Session::register(&manager.invite("127.0.0.1")?, "user", "Player")?;
        assert_eq!(peer.sync(&player, &[], &job)?, 1);
        let names = ["one.zip".into()];
        assert_eq!(peer.sync_assets(&player, "shaderpacks", &names, &job)?, 1);
        std::fs::remove_file(jars.child("old.jar")?)?;
        std::fs::write(jars.child("new.jar")?, b"need")?;
        let reviewed = peer.info()?;
        let offered = super::super::offered_mods(&reviewed)?;
        let changes = super::super::changes(&player, "mods", offered, &[], &job)?;
        save(false)?;
        let mut observed = Job::observed();
        let tracker = Tracker::default();
        observed.watch_downloads(tracker.clone());
        assert!(
            peer.sync_reviewed(&player, offered, &changes, None, &observed)
                .is_err()
        );
        assert_eq!(std::fs::read(player.child("mods/old.jar")?)?, b"keep");
        assert!(!player.child("mods/new.jar")?.exists());
        assert_eq!(
            peer.sync_assets(&player, "shaderpacks", &names, &observed)?,
            0
        );
        std::fs::write(assets.child("one.zip")?, b"two")?;
        assert!(
            peer.sync_assets(&player, "shaderpacks", &names, &observed)
                .is_err()
        );
        assert_eq!(std::fs::read(player.child("shaderpacks/one.zip")?)?, b"one");
        assert!(tracker.entries().is_empty());
        save(true)?;
        assert_eq!(
            peer.sync_reviewed(&player, offered, &changes, None, &job)?,
            1
        );
        assert!(!player.child("mods/old.jar")?.exists());
        manager.stop();
        Ok(())
    }
}
