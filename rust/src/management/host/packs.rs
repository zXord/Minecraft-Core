//! Direct delivery of the active, publicly paired client archive. Requests
//! never contain filesystem paths or general-purpose cache lookups.
use super::*;
use crate::{
    job::Job,
    packs::{
        companion::{self, Descriptor},
        input, state,
    },
    profile::Kind,
    storage::{check_open_file, optional_meta},
    transaction,
};
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::BTreeMap,
    io::{Read, Seek},
    path::PathBuf,
};

pub(super) struct Index {
    header: Value,
    pair: Descriptor,
    files: BTreeMap<String, u64>,
}

fn archive_path(profile: &Root, digest: &str) -> Result<PathBuf> {
    companion::archive_path(profile, digest)
}

fn valid(key: &str, length: usize) -> bool {
    key.len() == length
        && key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// This is a cheap availability hint, never authorization to serve a file.
pub(super) fn offer(profile: &Root, descriptor: &Value) -> Option<Value> {
    let hash = descriptor["artifactSha256"].as_str()?;
    let path = archive_path(profile, hash).ok()?;
    let meta = optional_meta(&path).ok()??;
    (meta.is_file() && (1..=16 << 30).contains(&meta.len()))
        .then(|| json!({"sha256":hash,"size":meta.len()}))
}

fn current(service: &Service, hash: &str) -> Result<Descriptor> {
    let (paired, _) = service.companion()?;
    let descriptor: Descriptor = serde_json::from_value(paired)?;
    ensure!(
        descriptor.status == "ready" && descriptor.artifact_sha256.as_deref() == Some(hash),
        "No matching client archive"
    );
    Ok(descriptor)
}

// Always hash the *open* file before exposing any bytes. Windows holds the
// read-only handle through streaming, preventing changes or a path swap.
fn checked<D: Digest>(path: PathBuf, hash: &str, size: Option<u64>) -> Result<fs::File> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
    }
    let mut file = options.open(&path)?;
    check_open_file(&file, &path)?;
    let len = file.metadata()?.len();
    ensure!(
        len <= 16 << 30 && size.is_none_or(|n| n == len),
        "Cache size changed"
    );
    let mut actual = D::new();
    let mut buffer = vec![0; 128 << 10];
    let mut left = len;
    while left > 0 {
        let n = (left as usize).min(buffer.len());
        file.read_exact(&mut buffer[..n])?;
        actual.update(&buffer[..n]);
        left -= n as u64;
    }
    ensure!(
        hex::encode(actual.finalize()) == hash,
        "Cache checksum mismatch"
    );
    file.rewind()?;
    Ok(file)
}

fn live(service: &Service, header: &Value, pair: &Descriptor) -> Result<()> {
    ensure!(
        !transaction::needs_recovery(&service.root)?
            && state::active_server_header(&service.root)?.as_ref() == Some(header)
            && companion::lookup(&service.profile, &service.id, &pair.server_fingerprint)?.as_ref()
                == Some(pair),
        "The pairing changed"
    );
    Ok(())
}

fn stream(mut file: fs::File, headers: &HeaderMap) -> Result<Response> {
    let size = file.metadata()?.len();
    let mut start = 0;
    let mut response = Response::builder().header("accept-ranges", "bytes");
    if let Some(range) = headers.get("range") {
        // Core only resumes a single open-ended range. Never interpret
        // multiple or arbitrary slices as a request for the whole archive.
        let offset = range
            .to_str()
            .ok()
            .and_then(|value| value.strip_prefix("bytes="))
            .and_then(|value| value.strip_suffix('-'))
            .filter(|v| v.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| *n < size && headers.get_all("range").iter().count() == 1);
        let Some(offset) = offset else {
            return Ok(response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("content-range", format!("bytes */{size}"))
                .body(Body::empty())?);
        };
        start = file.seek(std::io::SeekFrom::Start(offset))?;
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            "content-range",
            format!("bytes {start}-{}/{size}", size - 1),
        );
    }
    let stream = ReaderStream::with_capacity(tokio::fs::File::from_std(file), 128 << 10);
    Ok(response
        .header("content-length", size - start)
        .header("content-type", "application/octet-stream")
        .header("cache-control", "private, no-store")
        .body(Body::from_stream(stream))?)
}

async fn serve(
    service: Shared,
    hash: String,
    load: impl FnOnce(&Service, &str) -> Result<Response> + Send + 'static,
) -> Response {
    if !valid(&hash, 64) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(slot) = service.pack_reads.clone().acquire_owned().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        if !Server::downloads_enabled(&service.root) {
            return StatusCode::FORBIDDEN.into_response();
        }
        let result = load(&service, &hash);
        if !Server::downloads_enabled(&service.root) {
            return StatusCode::FORBIDDEN.into_response();
        }
        result.unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
    })
    .await
    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub(super) async fn archive(
    State(service): State<Shared>,
    Path(hash): Path<String>,
    headers: HeaderMap,
) -> Response {
    serve(service, hash, move |s, key| {
        let header = state::active_server_header(&s.root)?.context("No active pack")?;
        let pair = current(s, key)?;
        let file = checked::<Sha256>(archive_path(&s.profile, key)?, key, None)?;
        live(s, &header, &pair)?;
        stream(file, &headers)
    })
    .await
}

pub(super) async fn files(State(service): State<Shared>, Path(hash): Path<String>) -> Response {
    serve(service, hash, |s, key| {
        let header = state::active_server_header(&s.root)?.context("No active pack")?;
        let pair = current(s, key)?;
        let mut slot = s.pack_files.lock().unwrap_or_else(|e| e.into_inner());
        if !slot
            .as_ref()
            .is_some_and(|i| i.pair == pair && i.header == header)
        {
            let path = archive_path(&s.profile, key)?;
            let pack = input::inspect(&path, Kind::Client, &Job::default())?;
            ensure!(
                pack.sha256 == key && pack.runtime == pair.runtime,
                "Invalid client pack"
            );
            *slot = Some(Index {
                header: header.clone(),
                pair: pair.clone(),
                files: pack
                    .remote_files()
                    .map(|(k, n)| (k.to_owned(), n))
                    .collect(),
            });
        }
        let index = slot.as_ref().context("Missing file index")?;
        let available = index
            .files
            .iter()
            .filter_map(|(hash, size)| {
                let path = s.profile.child(&format!("cache/objects/{hash}")).ok()?;
                let meta = optional_meta(&path).ok()??;
                (meta.is_file() && meta.len() == *size).then_some(hash)
            })
            .collect::<Vec<_>>();
        live(s, &header, &pair)?;
        Ok(Json(json!({"success":true,"files":available})).into_response())
    })
    .await
}

pub(super) async fn file(
    State(service): State<Shared>,
    Path((hash, object)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !valid(&object, 128) {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve(service, hash, move |s, key| {
        let (pair, header, size) = {
            let slot = s.pack_files.lock().unwrap_or_else(|e| e.into_inner());
            let index = slot.as_ref().context("Load the active file list first")?;
            ensure!(
                index.pair.artifact_sha256.as_deref() == Some(key),
                "The archive changed"
            );
            let size = *index.files.get(&object).context("Not a client file")?;
            (index.pair.clone(), index.header.clone(), size)
        };
        live(s, &header, &pair)?;
        let path = s.profile.child(&format!("cache/objects/{object}"))?;
        let input = checked::<Sha512>(path, &object, Some(size))?;
        live(s, &header, &pair)?;
        stream(input, &headers)
    })
    .await
}
