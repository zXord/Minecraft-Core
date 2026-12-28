use crate::job::Job;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Artifact {
    pub urls: Vec<String>,
    pub size: Option<u64>,
    pub sha1: Option<String>,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
}
use crate::storage::{JSON_LIMIT, Root, atomic};
use anyhow::{Context, bail, ensure};
use reqwest::{Client, Url, redirect::Policy};
use serde_json::Value;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs::{self, File},
    io::{self, Write},
    time::Duration,
};

pub const USER_AGENT: &str = concat!(
    "zXord/Minecraft-Core/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/zXord/Minecraft-Core)"
);
const MAX_ARTIFACT: u64 = 16 << 30;
const ALLOWED: &[&str] = &[
    "api.modrinth.com",
    "cdn.modrinth.com",
    "api.github.com",
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
    "gitlab.com",
    "piston-meta.mojang.com",
    "piston-data.mojang.com",
    "launcher.mojang.com",
    "launchermeta.mojang.com",
    "resources.download.minecraft.net",
    "libraries.minecraft.net",
    "api.azul.com",
    "cdn.azul.com",
    "api.bell-sw.com",
    "meta.fabricmc.net",
    "maven.fabricmc.net",
    "meta.quiltmc.org",
    "maven.quiltmc.org",
    "maven.minecraftforge.net",
    "files.minecraftforge.net",
    "maven.neoforged.net",
    "repo.maven.apache.org",
    "repo1.maven.org",
    "api.minecraftservices.com",
    "api.mojang.com",
    "sessionserver.mojang.com",
    "maven.creeperhost.net",
    "maven.parchmentmc.org",
    "maven.su5ed.dev",
];

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|h| ALLOWED.contains(&h))
}
pub fn provider_url(input: &str) -> Result<Url> {
    ensure!(
        input.len() <= 8192 && !input.chars().any(char::is_control),
        "Invalid remote URL"
    );
    let url = Url::parse(input)?;
    ensure!(allowed(&url), "Untrusted provider URL");
    Ok(url)
}
pub fn segment(input: &str) -> Result<&str> {
    ensure!(
        !input.is_empty()
            && input.len() <= 160
            && input != "."
            && input != ".."
            && input
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c)),
        "Invalid version or project identifier"
    );
    Ok(input)
}

impl Artifact {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            urls: vec![url.into()],
            ..Default::default()
        }
    }
    pub fn mojang(data: &Value) -> Result<Self> {
        let mut artifact = Self::new(data["url"].as_str().context("Missing download URL")?);
        artifact.sha1 = data["sha1"].as_str().map(String::from);
        artifact.size = data["size"].as_u64();
        artifact.validate()?;
        Ok(artifact)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.size.is_none_or(|n| n <= MAX_ARTIFACT),
            "Artifact is too large"
        );
        for (hash, len) in [(&self.sha1, 40), (&self.sha256, 64), (&self.sha512, 128)] {
            if let Some(hash) = hash {
                ensure!(
                    hash.len() == len && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid checksum"
                );
            }
        }
        ensure!(self.urls.len() <= 16, "Too many download mirrors");
        for url in &self.urls {
            provider_url(url)?;
        }
        Ok(())
    }
    pub fn digest(&self) -> Option<&str> {
        self.sha512
            .as_deref()
            .or(self.sha256.as_deref())
            .or(self.sha1.as_deref())
    }
    fn stream(&self, mut source: impl Read, mut out: impl Write, job: &Job) -> Result<bool> {
        self.validate()?;
        let mut a = self.sha1.as_ref().map(|_| Sha1::new());
        let mut b = self.sha256.as_ref().map(|_| Sha256::new());
        let mut c = self.sha512.as_ref().map(|_| Sha512::new());
        let mut size = 0u64;
        // Zulu's catalog reports an approximate length. Cap the actual
        // stream even when the server omits a Content-Length header.
        let max_size = if self
            .urls
            .iter()
            .any(|url| url.starts_with("https://cdn.azul.com/zulu/bin/"))
        {
            256 << 20
        } else {
            MAX_ARTIFACT
        };
        let limit = self.size.unwrap_or(max_size).min(max_size);
        // Allow one byte beyond the declared length to detect an oversized
        // response, even for a zero-byte file or an exact block boundary.
        let mut buf = vec![0; (limit + 1).min(128 << 10) as usize];
        loop {
            let count = (limit - size + 1).min(buf.len() as u64) as usize;
            let used = transfer::read_block(&mut source, &mut buf[..count], job)?;
            if used == 0 {
                break;
            }
            size += used as u64;
            if size > limit {
                return Ok(false);
            }
            let bytes = &buf[..used];
            if let Some(h) = &mut a {
                h.update(bytes);
            }
            if let Some(h) = &mut b {
                h.update(bytes);
            }
            if let Some(h) = &mut c {
                h.update(bytes);
            }
            out.write_all(bytes)?;
            if used < count {
                break;
            }
        }
        job.check()?;
        if self.size.is_some_and(|expect| size != expect) {
            return Ok(false);
        }
        if let (Some(hash), Some(expect)) = (a, &self.sha1)
            && !hex::encode(hash.finalize()).eq_ignore_ascii_case(expect)
        {
            return Ok(false);
        }
        if let (Some(hash), Some(expect)) = (b, &self.sha256)
            && !hex::encode(hash.finalize()).eq_ignore_ascii_case(expect)
        {
            return Ok(false);
        }
        if let (Some(hash), Some(expect)) = (c, &self.sha512)
            && !hex::encode(hash.finalize()).eq_ignore_ascii_case(expect)
        {
            return Ok(false);
        }
        Ok(size > 0 || self.size == Some(0))
    }
    pub fn store(&self, input: impl Read, dest: &Path, job: &Job) -> Result<()> {
        atomic(dest, |out| {
            ensure!(
                self.stream(input, out, job)?,
                "Size or checksum mismatch for {}",
                dest.file_name().unwrap_or_default().to_string_lossy()
            );
            Ok(())
        })
    }
    fn restore(&self, cached: &Path, path: &Path, job: &Job) -> Result<bool> {
        let file = match File::open(cached) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            other => other?,
        };
        let size = file.metadata()?.len();
        if self.size.is_some_and(|expected| size != expected) {
            return Ok(false);
        }
        // Check every requested checksum while copying. Only publish a match.
        let _write = job.placing_file();
        crate::storage::atomic_if(path, |out| {
            self.stream(job.read_cached(file, size), out, job)
        })
    }
    pub(crate) fn same_content(&self, other: &Self) -> bool {
        let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, None) => true,
            _ => false,
        };
        self.size == other.size
            && same(&self.sha1, &other.sha1)
            && same(&self.sha256, &other.sha256)
            && same(&self.sha512, &other.sha512)
            && (self.digest().is_some() || self.urls == other.urls)
    }
    fn origin(&self) -> crate::job::downloads::Origin {
        use crate::job::downloads::Origin;
        self.urls
            .first()
            .and_then(|url| Url::parse(url).ok())
            .and_then(|url| url.host_str().map(transfer::provider))
            .map_or(Origin::Cache, Origin::Provider)
    }
    pub fn matches(&self, path: &Path) -> Result<bool> {
        self.matches_with_job(path, &Job::default())
    }
    pub fn matches_with_job(&self, path: &Path, job: &Job) -> Result<bool> {
        if self.digest().is_none() || !path.try_exists()? {
            return Ok(false);
        }
        let file = File::open(path)?;
        if let Some(size) = self.size
            && size != file.metadata()?.len()
        {
            return Ok(false);
        }
        self.stream(file, io::sink(), job)
    }
}

#[derive(Debug)]
pub(crate) struct ProviderStatus {
    pub code: reqwest::StatusCode,
    pub retry_after: Option<Duration>,
}
impl std::fmt::Display for ProviderStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Provider returned HTTP {}", self.code)?;
        if let Some(wait) = self.retry_after {
            write!(f, ". Retry after {} seconds", wait.as_secs())?;
        }
        Ok(())
    }
}
impl std::error::Error for ProviderStatus {}

pub(crate) fn read_transfer(response: transfer::Transfer, max: u64) -> Result<Vec<u8>> {
    if !response.status().is_success() {
        return Err(ProviderStatus {
            code: response.status(),
            retry_after: response.retry_after,
        }
        .into());
    }
    ensure!(
        response.content_length().is_none_or(|n| n <= max),
        "Response is too large"
    );
    let mut data = Vec::new();
    response
        .take(max.saturating_add(1))
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "Response exceeds size limit");
    Ok(data)
}
/// reqwest and the two pinned local services use the same TLS provider.
pub(crate) fn tls_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    use rustls::crypto::{CryptoProvider, aws_lc_rs};
    if CryptoProvider::get_default().is_none() {
        let _ = aws_lc_rs::default_provider().install_default();
    }
    CryptoProvider::get_default()
        .expect("TLS provider installed")
        .clone()
}

#[derive(Clone)]
pub struct Web {
    client: Client,
    pub(crate) requirements: crate::catalog::Requirements,
    cache: Root,
    pub(crate) profile: Root,
    job: Job,
}

fn download_workers(work: &[(&String, &Artifact)]) -> usize {
    // The asset index contains thousands of independent small objects,
    // mostly waiting on network latency. Restrict the larger window to
    // Minecraft's own content-addressed CDN. Mixed queues and mirrors keep
    // the standard bound, even when the pack includes thousands of mods.
    if work.len() >= 512
        && work.iter().all(|(name, file)| {
            let (Some(suffix), [url]) =
                (name.strip_prefix("assets/objects/"), file.urls.as_slice())
            else {
                return false;
            };
            url.strip_prefix("https://resources.download.minecraft.net/") == Some(suffix)
                && suffix.split_once('/').is_some_and(|(prefix, hash)| {
                    prefix.len() == 2
                        && hash.starts_with(prefix)
                        && Some(hash) == file.sha1.as_deref()
                })
        })
    {
        if work.len() >= 2048 { 32 } else { 16 }
    } else {
        8.min(work.len())
    }
}

impl Web {
    fn client_builder() -> reqwest::ClientBuilder {
        tls_provider();
        Client::builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(45))
            .timeout(Duration::from_secs(600))
            .redirect(Policy::custom(|a| {
                if a.previous().len() >= 8 || !allowed(a.url()) {
                    a.error("Unexpected redirect")
                } else {
                    a.follow()
                }
            }))
    }
    pub fn new(profile: &Root) -> Result<Self> {
        let client = Self::client_builder().build()?;
        Ok(Self {
            client,
            cache: profile.dir("cache/objects")?,
            requirements: Default::default(),
            profile: profile.clone(),
            job: Job::default(),
        })
    }
    pub(crate) fn for_job(&self, job: &Job) -> Self {
        Self {
            job: job.clone(),
            ..self.clone()
        }
    }
    pub fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        let target = provider_url(url)?;
        let host = target.host_str().unwrap_or_default().to_owned();
        transfer::metadata(&self.client, target, limit, &self.job)
            .with_context(|| format!("Could not read metadata from {host}"))
    }
    pub fn json(&self, url: &str) -> Result<Value> {
        Ok(serde_json::from_slice(&self.get(url, JSON_LIMIT)?)?)
    }
    /// Optional catalog hints must not block a pack install on long retries.
    pub(crate) fn advisory(&self, url: &str, job: &Job) -> Result<Vec<u8>> {
        let request = self
            .client
            .get(provider_url(url)?)
            .timeout(Duration::from_secs(6));
        read_transfer(transfer::send(request, job)?, 6 << 20)
    }
    pub fn text(&self, url: &str) -> Result<String> {
        Ok(String::from_utf8(self.get(url, JSON_LIMIT)?)?)
    }
    fn remote(&self, artifact: &Artifact, path: &Path, job: &Job) -> Result<()> {
        let mut last = None;
        for url in &artifact.urls {
            let target = provider_url(url)?;
            match transfer::download(&self.client, target, artifact, path, job) {
                Ok(()) => return Ok(()),
                Err(error) => last = Some(error),
            }
            job.check()?;
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("No download source")))
    }
    pub fn fetch(&self, artifact: &Artifact, path: &Path, job: &Job) -> Result<()> {
        self.fetch_from(artifact, path, job, None)
    }
    /// Read metadata from the same verified object an install will use.
    /// Keep the cache slot until the member is read, without extracting the JAR.
    pub(crate) fn verified_member(
        &self,
        artifact: &Artifact,
        name: &str,
        limit: u64,
    ) -> Result<Option<Vec<u8>>> {
        self.job.check()?;
        artifact.validate()?;
        let hash = artifact.sha512.as_ref().context("Missing SHA-512")?;
        let cache = self.cache.child(&hash.to_lowercase())?;
        let _slot = cache::Slot::acquire(&cache, &self.job)?;
        if !artifact.matches_with_job(&cache, &self.job)? {
            self.remote(artifact, &cache, &self.job)?;
        }
        self.job.check()?;
        crate::archive::member(&cache, name, limit)
    }
    fn fetch_from(
        &self,
        artifact: &Artifact,
        path: &Path,
        job: &Job,
        delivery: Option<&crate::management::PackDelivery>,
    ) -> Result<()> {
        job.check()?;
        artifact.validate()?;
        if artifact.matches_with_job(path, job)? {
            job.cached();
            return Ok(());
        }
        if let Some(hash) = artifact.digest() {
            let cache = self.cache.child(&hash.to_lowercase())?;
            // A legacy asset can have several destinations but only one cache file.
            // Recheck the cache after the previous writer has published its copy.
            let _slot = cache::Slot::acquire(&cache, job)?;
            if artifact.restore(&cache, path, job)? {
                return Ok(());
            }
            if let Some(peer) = delivery.filter(|p| p.provides(artifact)) {
                peer.fetch(artifact, &cache, job)?;
            } else {
                self.remote(artifact, &cache, job)?;
            }
            job.stage_file(crate::job::downloads::Stage::Verifying);
            let _write = job.placing_file();
            artifact.store(File::open(&cache)?, path, job)
        } else {
            self.remote(artifact, path, job)
        }
    }
    pub fn download_many(
        &self,
        root: &Root,
        files: &[(String, Artifact)],
        job: &Job,
    ) -> Result<()> {
        self.download_from(root, files, job, None)
    }
    pub(crate) fn download_from(
        &self,
        root: &Root,
        files: &[(String, Artifact)],
        job: &Job,
        delivery: Option<&crate::management::PackDelivery>,
    ) -> Result<()> {
        let mut names = std::collections::HashMap::new();
        let mut work = Vec::new();
        for (name, artifact) in files {
            job.check()?;
            crate::storage::relative(name)?;
            artifact.validate()?;
            if let Some(prev) = names.insert(name.to_lowercase(), artifact) {
                ensure!(
                    artifact.same_content(prev),
                    "Conflicting downloads for {name}"
                );
            } else {
                work.push((name, artifact));
            }
        }
        let queue = job.schedule(work.len(), |i| {
            let (name, artifact) = work[i];
            let source = if delivery.is_some_and(|p| p.provides(artifact)) {
                crate::job::downloads::Origin::Server
            } else {
                artifact.origin()
            };
            (name.as_str(), source, artifact.size)
        });
        let mut directories = std::collections::HashSet::new();
        for (name, _) in &work {
            if let Some((dir, _)) = name.rsplit_once('/')
                && directories.insert(dir)
            {
                job.check()?;
                root.dir(dir)?;
            }
        }
        queue.run(
            download_workers(&work),
            |i| work[i].0.as_str(),
            |index, worker| {
                let (name, file) = work[index];
                self.fetch_from(file, &root.child(name)?, worker, delivery)
                    .with_context(|| format!("Could not install {name}"))
            },
        )?;
        Ok(())
    }
    pub fn cache_usage(&self) -> Result<u64> {
        crate::backup::folder_size(self.cache.path())
    }
    pub fn clear_cache(&self) -> Result<u64> {
        let mut released = 0;
        for entry in fs::read_dir(self.cache.path())? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if !matches!(name.len(), 40 | 64 | 128) || !name.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let path = self.cache.child(&name)?;
            if !path.is_file() {
                bail!("Unexpected item in cache");
            }
            let size = path.metadata()?.len();
            fs::remove_file(path)?;
            released += size;
        }
        Ok(released)
    }
}

mod cache;
#[cfg(test)]
mod tests;
pub(crate) mod transfer;
