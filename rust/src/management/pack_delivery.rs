//! A per-review transport for the signed-in player's selected pack.
//! Only the approved archive and client entries in its verified index use the
//! invite. No saved URL, path or credential enters the pack manifest.
use super::{DownloadsDisabled, Session, read_response};
use crate::{
    job::Job,
    net::{Artifact, Web},
    packs::{
        companion::Descriptor,
        input,
        remote::{self, Companion, Identity, Selected, Source},
    },
    profile::Kind,
    storage::Root,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::HashSet,
    fmt,
    io::{self, Read},
    path::Path,
    sync::Arc,
};

/// A server connection has a fixed lifetime. Slow transfers can outlive it.
/// Continue the same verified stream, without a second file on disk or a
/// restart from byte zero. Give up if a new connection makes no progress.
pub(super) fn resuming<R: Read, F: FnMut(u64) -> Result<R>>(
    size: u64,
    mut open: F,
) -> Result<impl Read> {
    struct Body<R, F> {
        stream: R,
        open: F,
        size: u64,
        pos: u64,
        start: u64,
        resumes: u8,
    }
    impl<R: Read, F: FnMut(u64) -> Result<R>> Read for Body<R, F> {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            if data.is_empty() || self.pos == self.size {
                return Ok(0);
            }
            loop {
                let error = match self.stream.read(data) {
                    Ok(0) => io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "The server stopped sending the pack.",
                    ),
                    Ok(n) => {
                        self.pos += n as u64;
                        return Ok(n);
                    }
                    Err(e) => e,
                };
                if self.pos <= self.start || self.pos >= self.size || self.resumes >= 8 {
                    return Err(error);
                }
                self.start = self.pos;
                self.resumes += 1;
                self.stream = (self.open)(self.pos).map_err(io::Error::other)?;
            }
        }
    }
    Ok(Body {
        stream: open(0)?,
        open,
        size,
        pos: 0,
        start: 0,
        resumes: 0,
    })
}

pub fn pack_download_size(info: &Value) -> Option<u64> {
    let descriptor = &info["clientModpack"];
    let offer = &info["clientPackDownload"];
    let hash = offer["sha256"].as_str()?;
    remote::digest(hash).ok()?;
    let n = offer["size"].as_u64()?;
    (info["allowServerDownloads"] == true
        && descriptor["status"] == "ready"
        && descriptor["artifactSha256"] == hash
        && (1..=16 << 30).contains(&n))
    .then_some(n)
}

pub(crate) struct PackDelivery {
    session: Session,
    archive: String,
    objects: HashSet<String>,
}
impl fmt::Debug for PackDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PackDelivery")
            .field("files", &self.objects.len())
            .finish_non_exhaustive()
    }
}

impl PackDelivery {
    fn archive_request(&self, file: &Artifact) -> bool {
        file.urls.is_empty()
            && file.sha256.as_deref() == Some(self.archive.as_str())
            && file.sha512.is_none()
    }
    pub(crate) fn provides(&self, file: &Artifact) -> bool {
        self.archive_request(file)
            || file
                .sha512
                .as_ref()
                .is_some_and(|k| self.objects.contains(k))
    }
    pub(crate) fn fetch(&self, file: &Artifact, target: &Path, job: &Job) -> Result<()> {
        let mut route = format!("/api/client-pack/download/{}", self.archive);
        if !self.archive_request(file) {
            let key = file
                .sha512
                .as_ref()
                .filter(|h| self.objects.contains(*h))
                .context("Unknown client file")?;
            route.push('/');
            route.push_str(key);
        }
        let size = file.size.context("Missing server file size")?;
        let mut disabled = false;
        let body = resuming(size, |start| {
            job.check()?;
            let response = self.session.get_from(&route, start, job)?;
            if response.status() == reqwest::StatusCode::FORBIDDEN {
                disabled = true;
                return Err(DownloadsDisabled.into());
            }
            let status = if start == 0 {
                reqwest::StatusCode::OK
            } else {
                reqwest::StatusCode::PARTIAL_CONTENT
            };
            ensure!(
                response.status() == status,
                "The server no longer has that copy. Refresh or choose the original source."
            );
            ensure!(
                response.content_length() == Some(size - start),
                "The server copy changed size. Refresh before installing."
            );
            Ok(response)
        })?;
        // store hashes the entire reassembled file before publication.
        let result = file.store(body, target, job);
        if disabled {
            return Err(DownloadsDisabled.into());
        }
        result
    }
}

impl Session {
    /// The caller supplies fresh /info from the pinned, authenticated session.
    /// Server permissions are checked again for every byte-producing request.
    pub fn download_pack(
        &self,
        pair: &Descriptor,
        info: &Value,
        web: &Web,
        job: &Job,
    ) -> Result<Selected> {
        job.check()?;
        pair.validate()?;
        if info["allowServerDownloads"] != true {
            return Err(DownloadsDisabled.into());
        }
        ensure!(
            serde_json::to_value(pair)? == info["clientModpack"],
            "The required pack changed. Refresh first."
        );
        let size = pack_download_size(info)
            .context("The host has no saved client pack. Choose the original source.")?;
        let archive = pair
            .artifact_sha256
            .as_ref()
            .context("No paired client archive")?
            .clone();
        let origin = pair.source.as_ref().context("No matching client pack")?;
        let mut direct = PackDelivery {
            session: self.clone(),
            archive: archive.clone(),
            objects: HashSet::new(),
        };
        let temporary = tempfile::tempdir()?;
        let stage = Root::open(temporary.path())?;
        let name = match origin {
            Companion::Modrinth { .. } => "client.mrpack",
            Companion::Github { .. } => "client.zip",
        };
        let request = Artifact {
            size: Some(size),
            sha256: Some(archive.clone()),
            ..Default::default()
        };
        job.pack_step(crate::job::PackStep::Asset);
        web.download_from(&stage, &[(name.to_owned(), request)], job, Some(&direct))?;
        let mut bundle = input::inspect(&stage.child(name)?, Kind::Client, job)?;
        ensure!(
            bundle.sha256 == archive && bundle.runtime == pair.runtime,
            "The server sent a different client pack. Refresh first."
        );
        if bundle.remote_files().next().is_some() {
            let response = self.get(&format!("/api/client-pack/files/{archive}"), job)?;
            if response.status() == reqwest::StatusCode::FORBIDDEN {
                return Err(DownloadsDisabled.into());
            }
            let data = read_response(response)?;
            let supplied = data["files"]
                .as_array()
                .context("Missing server file list")?;
            let available = supplied
                .iter()
                .filter_map(Value::as_str)
                .collect::<HashSet<_>>();
            // Never request a key supplied only by the host, even if it lists
            // another cached digest. The local archive defines the scope.
            direct.objects = bundle
                .remote_files()
                .filter(|(k, _)| available.contains(k))
                .map(|(k, _)| k.to_owned())
                .collect();
        }
        bundle.delivery = Some(Arc::new(direct));
        let identity = match origin.clone() {
            Companion::Github {
                repository_id,
                github_owner,
                github_repo,
                release_id,
                asset_id,
            } => Identity::Github {
                repository_id,
                github_owner,
                github_repo,
                release_id,
                selected_asset_ids: vec![asset_id],
                artifact_set_digest: archive,
            },
            Companion::Modrinth {
                project_id,
                version_id,
            } => Identity::Modrinth {
                project_id,
                version_id,
                artifact_set_digest: archive,
            },
        };
        let source = Source {
            title: bundle.title.clone(),
            version: pair.server_version.clone(),
            identity,
            meta: Default::default(),
        };
        job.check()?;
        Ok(Selected { bundle, source })
    }
}
