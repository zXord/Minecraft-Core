//! Stream HTTPS responses into the same bounded file and metadata readers used
//! for local data. A single lazy runtime serves the whole application. The
//! request and every body read race the job's own cancellation signal.
use crate::job::Job;
use anyhow::{Context, Result};
use futures_util::TryStreamExt;
use reqwest::{RequestBuilder, StatusCode};
use std::{
    io::{self, Read},
    pin::Pin,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    runtime::{Builder, Runtime},
};
use tokio_util::io::StreamReader;

/// Fill one bounded block or stop at EOF. HTTP reads can return a few KiB
/// at a time. Progress and cancellation still run on every input fragment.
pub(crate) fn read_block(source: &mut impl Read, buf: &mut [u8], job: &Job) -> Result<usize> {
    let mut used = 0;
    while used < buf.len() {
        job.check()?;
        match source.read(&mut buf[used..]) {
            Ok(0) => break,
            Ok(n) => used += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    job.check()?;
    Ok(used)
}

fn runtime() -> Result<&'static Runtime> {
    static NETWORK: OnceLock<io::Result<Runtime>> = OnceLock::new();
    NETWORK
        .get_or_init(|| {
            Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .thread_name("Minecraft transfers")
                .build()
        })
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))
        .context("Could not start downloads")
}

pub(crate) struct Transfer {
    progress: Option<crate::job::ResponseProgress>,
    status: StatusCode,
    pub(super) retry_after: Option<std::time::Duration>,
    size: Option<u64>,
    job: Job,
    body: Pin<Box<dyn AsyncRead + Send>>,
    pool: &'static Runtime,
}
impl Transfer {
    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }
    pub(crate) fn content_length(&self) -> Option<u64> {
        self.size
    }
}

const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(400), Duration::from_millis(800)];

/// send() returns a reqwest error directly. A broken HTTP body wraps
/// that same error in io::Error, unlike local disk reads and writes.
pub(crate) fn request_error(error: &anyhow::Error) -> bool {
    error.is::<reqwest::Error>()
        || error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .is_some_and(|cause| cause.is::<reqwest::Error>())
}

fn interrupted(error: &anyhow::Error) -> bool {
    if !request_error(error) {
        return false;
    }
    error.chain().any(|cause| {
        if let Some(request) = cause.downcast_ref::<reqwest::Error>() {
            return request.is_timeout() || request.is_body();
        }
        cause.downcast_ref::<io::Error>().is_some_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::TimedOut
            )
        })
    })
}

fn pause(job: &Job, delay: Duration) -> Result<()> {
    runtime()?.block_on(async {
        tokio::select! {
            biased;
            _ = job.cancelled() => anyhow::bail!("Operation cancelled"),
            _ = tokio::time::sleep(delay) => Ok(()),
        }
    })
}

/// Retry only an interrupted provider GET. Each attempt owns its own buffer
/// and all three attempts share the original 45 second request budget.
pub(super) fn metadata(
    client: &reqwest::Client,
    target: reqwest::Url,
    limit: u64,
    job: &Job,
) -> Result<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut delays = RETRY_DELAYS.into_iter();
    loop {
        let timeout = deadline.saturating_duration_since(Instant::now());
        anyhow::ensure!(!timeout.is_zero(), "Metadata request timed out");
        let request = client.get(target.clone()).timeout(timeout);
        let result = send(request, job).and_then(|response| super::read_transfer(response, limit));
        let Err(error) = result else { return result };
        job.check()?;
        let Some(delay) = delays.next().filter(|delay| {
            interrupted(&error) && deadline.saturating_duration_since(Instant::now()) > *delay
        }) else {
            return Err(error);
        };
        pause(job, delay)?;
    }
}

pub(super) fn download(
    client: &reqwest::Client,
    target: reqwest::Url,
    artifact: &super::Artifact,
    path: &std::path::Path,
    job: &Job,
) -> Result<()> {
    let host = target.host_str().unwrap_or_default();
    let mut attempt = 1;
    let mut delays = RETRY_DELAYS.into_iter();
    loop {
        job.check()?;
        job.provider(provider(host));
        job.attempt(attempt);
        let error = match send(client.get(target.clone()), job) {
            Ok(response) if response.status().is_success() => {
                match artifact.store(response, path, job) {
                    Err(error) if interrupted(&error) => error,
                    result => return result,
                }
            }
            Ok(response) => {
                let code = response.status();
                let error = anyhow::Error::new(super::ProviderStatus {
                    code,
                    retry_after: response.retry_after,
                })
                .context(format!("Could not download from {host}"));
                if !code.is_server_error() && code != StatusCode::TOO_MANY_REQUESTS {
                    return Err(error);
                }
                error
            }
            Err(error) => error.context(format!("Could not contact {host}")),
        };
        job.check()?;
        let Some(delay) = delays.next() else {
            return Err(error);
        };
        let advised = error
            .downcast_ref::<super::ProviderStatus>()
            .and_then(|status| status.retry_after)
            .unwrap_or_default();
        // Never make a request during a provider's declared cooldown. Return
        // lengthy limits directly so the queue can stop and show the reason.
        if advised > Duration::from_secs(15) {
            return Err(error);
        }
        pause(job, delay.max(advised))?;
        attempt += 1;
    }
}

pub(super) fn provider(host: &str) -> &'static str {
    // Match on DNS boundaries, including the final CDN host after redirects.
    for (domain, label) in [
        ("modrinth.com", "Modrinth"),
        ("github.com", "GitHub"),
        ("gitlab.com", "GitLab"),
        ("githubusercontent.com", "GitHub"),
        ("minecraft.net", "Mojang"),
        ("mojang.com", "Mojang"),
        ("minecraftservices.com", "Mojang"),
        ("fabricmc.net", "Fabric"),
        ("minecraftforge.net", "Forge"),
        ("neoforged.net", "NeoForge"),
        ("quiltmc.org", "Quilt"),
        ("azul.com", "Azul"),
        ("bell-sw.com", "BellSoft"),
        ("maven.org", "Maven Central"),
        ("xboxlive.com", "Microsoft"),
        ("microsoftonline.com", "Microsoft"),
    ] {
        if domain == host || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.')) {
            return label;
        }
    }
    "External host"
}

pub(crate) fn send(request: RequestBuilder, job: &Job) -> Result<Transfer> {
    send_from(request, job, None)
}
pub(crate) fn from_server(request: RequestBuilder, job: &Job) -> Result<Transfer> {
    send_from(request, job, Some("Your server"))
}
fn send_from(request: RequestBuilder, job: &Job, origin: Option<&'static str>) -> Result<Transfer> {
    job.check()?;
    let pool = runtime()?;
    // A new Windows TLS connection on a short-lived caller can retain
    // two semaphore handles past thread exit. Poll the handshake on our
    // long-lived network workers, including the cancellation branch.
    let observer = job.clone();
    let pending = pool.spawn(async move {
        tokio::select! {
            biased;
            _ = observer.cancelled() => anyhow::bail!("Operation cancelled"),
            response = request.send() => Ok(response.map_err(reqwest::Error::without_url)?)
        }
    });
    let response = pool.block_on(pending).context("Network worker stopped")??;
    let status = response.status();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| {
            let text = value.to_str().ok()?.trim();
            if let Ok(seconds) = text.parse::<u64>() {
                return Some(std::time::Duration::from_secs(seconds));
            }
            let date = chrono::DateTime::parse_from_rfc2822(text).ok()?;
            date.signed_duration_since(chrono::Utc::now()).to_std().ok()
        });
    let size = response.content_length();
    let source = origin.unwrap_or_else(|| provider(response.url().host_str().unwrap_or_default()));
    if origin.is_none() {
        job.provider(source);
    }
    let chunks = response
        .bytes_stream()
        .map_err(|e| io::Error::other(e.without_url()));
    let body = Box::pin(StreamReader::new(chunks));
    Ok(Transfer {
        progress: job.response(size, source),
        status,
        retry_after,
        size,
        body,
        job: job.clone(),
        pool,
    })
}
impl Read for Transfer {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.pool.block_on(async {
            tokio::select! {
                biased;
                _=self.job.cancelled()=>Err(io::Error::other("Operation cancelled")),
                n=self.body.read(buf)=>n
            }
        })?;
        if let Some(progress) = self.progress.as_mut() {
            progress.received(count);
        }
        self.job.file_received(count);
        Ok(count)
    }
}

#[cfg(test)]
mod tests;
