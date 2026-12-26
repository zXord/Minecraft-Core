//! Re-resolve provider identities before using a release asset.
mod eligibility;
mod groups;
use super::input::Bundle;
use crate::{
    job::Job,
    net::{Artifact, Web},
    profile::Kind,
    runtime::Runtime,
};
use anyhow::Result;
pub use eligibility::{FileRole, FileRole as ServerFile};
pub use groups::AssetGroup;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(
    tag = "provider",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Identity {
    Github {
        repository_id: String,
        github_owner: String,
        github_repo: String,
        release_id: String,
        selected_asset_ids: Vec<String>,
        artifact_set_digest: String,
    },
    Modrinth {
        project_id: String,
        version_id: String,
        artifact_set_digest: String,
    },
    Local {
        import_id: String,
        artifact_sha256: String,
    },
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub title: String,
    pub version: String,
    #[serde(flatten)]
    pub identity: Identity,
    #[serde(flatten)]
    pub meta: BTreeMap<String, Value>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(
    tag = "provider",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Companion {
    Github {
        repository_id: String,
        github_owner: String,
        github_repo: String,
        release_id: String,
        asset_id: String,
    },
    Modrinth {
        project_id: String,
        version_id: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Github {
    pub owner: String,
    pub repo: String,
    pub tag: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub id: String,
    pub owner: String,
    pub repo: String,
}
#[derive(Clone, Debug)]
pub struct Asset {
    pub id: String,
    pub file: String,
    pub created: Option<String>,
    pub modified: String,
    pub artifact: Artifact,
}
#[derive(Clone, Debug)]
pub struct Release {
    pub repository: Repository,
    pub id: String,
    pub tag: String,
    pub title: String,
    pub published: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
    pub notes: String,
}

pub struct Selected {
    pub source: Source,
    pub bundle: Bundle,
}

use crate::{
    catalog,
    net::{provider_url, segment},
    storage::{Root, simple_name},
};
use anyhow::{Context, bail, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};
use uuid::Uuid;

fn decimal(id: &str) -> Result<&str> {
    ensure!(
        !id.is_empty()
            && id.len() <= 32
            && !id.starts_with('0')
            && id.bytes().all(|b| b.is_ascii_digit()),
        "Invalid GitHub ID"
    );
    Ok(id)
}
fn id_field(row: &Value) -> Result<String> {
    let result = row["id"].as_u64().context("Missing ID")?.to_string();
    decimal(&result)?;
    Ok(result)
}
pub(crate) fn digest(value: &str) -> Result<()> {
    ensure!(
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid SHA-256"
    );
    Ok(())
}
fn repo_path(owner: &str, repo: &str) -> Result<String> {
    ensure!(
        !owner.is_empty()
            && owner.len() <= 39
            && !owner.starts_with('-')
            && !owner.ends_with('-')
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Invalid GitHub owner"
    );
    ensure!(
        repo.len() <= 100 && !repo.to_lowercase().ends_with(".git") && !repo.contains('+'),
        "Invalid GitHub repository"
    );
    Ok(format!("{owner}/{}", segment(repo)?))
}
fn validate_tag(tag: &str) -> Result<&str> {
    ensure!(
        tag.len() <= 255
            && tag
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+!-".contains(&b)),
        "Unsupported GitHub release tag"
    );
    Ok(tag)
}
fn string<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    row[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key} in release"))
}
fn when(row: &Value, key: &str) -> Result<String> {
    let dt = chrono::DateTime::parse_from_rfc3339(string(row, key)?)?.to_utc();
    Ok(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

impl Github {
    pub fn parse(input: &str) -> Result<Self> {
        ensure!(
            input.len() <= 2048
                && input == input.trim()
                && !input.contains(['\\', '%', '?', '#', '@'])
                && input.to_lowercase().starts_with("https://github.com/"),
            "Use the public HTTPS GitHub repository or release URL"
        );
        let parts = input[19..]
            .strip_suffix('/')
            .unwrap_or(&input[19..])
            .split('/')
            .collect::<Vec<_>>();
        let (owner, repo, tag) = match parts.as_slice() {
            [owner, repo] | [owner, repo, "releases"] => (*owner, *repo, None),
            [owner, repo, "releases", "tag", tag] => {
                (*owner, *repo, Some(validate_tag(tag)?.to_owned()))
            }
            _ => bail!("Use a GitHub repository or release page"),
        };
        repo_path(owner, repo)?;
        Ok(Self {
            owner: owner.into(),
            repo: repo.into(),
            tag,
        })
    }
    fn repository(&self, web: &Web) -> Result<Repository> {
        let slug = repo_path(&self.owner, &self.repo)?;
        let data = web.json(&format!("https://api.github.com/repos/{slug}"))?;
        ensure!(
            data["private"] == false && string(&data, "full_name")?.eq_ignore_ascii_case(&slug),
            "GitHub repository identity changed"
        );
        Ok(Repository {
            id: id_field(&data)?,
            owner: string(&data["owner"], "login")?.into(),
            repo: string(&data, "name")?.into(),
        })
    }
    pub fn releases(&self, web: &Web, page: usize) -> Result<Vec<Release>> {
        ensure!((1..=100).contains(&page), "Invalid release page");
        let repo = self.repository(web)?;
        let base = format!(
            "https://api.github.com/repos/{}/releases",
            repo_path(&repo.owner, &repo.repo)?
        );
        let rows = if let Some(tag) = &self.tag {
            vec![web.json(&format!("{base}/tags/{}", validate_tag(tag)?))?]
        } else {
            let data = web.json(&format!("{base}?per_page=30&page={page}"))?;
            data.as_array().context("Invalid release list")?.clone()
        };
        rows.iter()
            .filter(|row| {
                row["draft"] == false
                    && row["tag_name"]
                        .as_str()
                        .is_some_and(|s| validate_tag(s).is_ok())
            })
            .map(|row| Release::parse(&repo, row))
            .collect()
    }
    pub(crate) fn exact(
        &self,
        web: &Web,
        repository_id: &str,
        release_id: &str,
    ) -> Result<Release> {
        let repo = self.repository(web)?;
        ensure!(
            repo.id == repository_id,
            "GitHub repository identity changed"
        );
        let data = web.json(&format!(
            "https://api.github.com/repos/{}/releases/{}",
            repo_path(&repo.owner, &repo.repo)?,
            decimal(release_id)?
        ))?;
        let release = Release::parse(&repo, &data)?;
        ensure!(release.id == release_id, "GitHub release identity changed");
        Ok(release)
    }
}

fn multipart(file: &str) -> Option<(String, usize)> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(.*?)(?:\.part(\d+)\.rar|\.r(\d{2})|\.(\d{3,}))$").unwrap()
    });
    let parts = RE.captures(file)?;
    let base = parts.get(1)?.as_str().to_lowercase();
    for (group, key, start) in [(2, "part", 0), (3, "rxx", 2), (4, "num", 0)] {
        if let Some(s) = parts.get(group) {
            let idx = s.as_str().parse::<usize>().ok()?.checked_add(start)?;
            return Some((format!("{key}:{base}"), idx));
        }
    }
    None
}
pub(super) fn accepted(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".zip")
        || lower.ends_with(".mrpack")
        || lower.ends_with(".rar")
        || multipart(&lower).is_some()
}
impl Release {
    pub fn parse(repo: &Repository, data: &Value) -> Result<Self> {
        decimal(&repo.id)?;
        let slug = repo_path(&repo.owner, &repo.repo)?;
        let tag = validate_tag(string(data, "tag_name")?)?;
        ensure!(data["draft"] == false, "Cannot install a draft");
        let mut assets = vec![];
        let (mut names, mut ids) = (HashSet::new(), HashSet::new());
        for asset in data["assets"]
            .as_array()
            .context("Missing release assets")?
        {
            if asset["state"] != "uploaded" {
                continue;
            }
            let name = string(asset, "name")?;
            if !accepted(name) {
                continue;
            }
            simple_name(name)?;
            let id = id_field(asset)?;
            ensure!(
                names.insert(name.to_lowercase()) && ids.insert(id.clone()),
                "Duplicate GitHub asset"
            );
            let url = provider_url(string(asset, "browser_download_url")?)?;
            let path = percent_encoding::percent_decode_str(url.path()).decode_utf8()?;
            ensure!(
                url.host_str() == Some("github.com")
                    && url.query().is_none()
                    && path.as_ref() == format!("/{slug}/releases/download/{tag}/{name}"),
                "GitHub download location does not match the release"
            );
            let mut artifact = Artifact::new(url.as_str());
            artifact.size = asset["size"].as_u64().filter(|&n| n > 0);
            ensure!(artifact.size.is_some(), "Empty GitHub asset");
            if let Some(value) = asset["digest"].as_str() {
                artifact.sha256 = Some(
                    value
                        .strip_prefix("sha256:")
                        .context("Unknown GitHub hash format")?
                        .into(),
                );
            }
            artifact.validate()?;
            assets.push(Asset {
                id,
                file: name.into(),
                created: when(asset, "created_at").ok(),
                modified: when(asset, "updated_at")?,
                artifact,
            });
        }
        Ok(Self {
            repository: repo.clone(),
            id: id_field(data)?,
            tag: tag.into(),
            title: data["name"]
                .as_str()
                .filter(|x| !x.trim().is_empty())
                .unwrap_or(tag)
                .into(),
            published: when(data, "published_at")?,
            prerelease: data["prerelease"]
                .as_bool()
                .context("Missing release channel")?,
            notes: data["body"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(65536)
                .collect(),
            assets,
        })
    }
    pub fn parts(&self, id: &str) -> Result<Vec<Asset>> {
        let group = self
            .groups()
            .into_iter()
            .find(|g| g.parts.iter().any(|part| part.id == id))
            .context("The selected release file is no longer available")?;
        ensure!(group.complete, "RAR volumes are missing or duplicated");
        Ok(group.parts.into_iter().cloned().collect())
    }
    pub fn resolve(&self, web: &Web, id: &str, side: Kind, job: &Job) -> Result<Selected> {
        let parts = self.parts(id)?;
        ensure!(
            side == Kind::Server || parts.len() == 1,
            "Choose a single client archive"
        );
        let repo = &self.repository;
        let (bundle, set_hash) = download(web, &parts, side, job)?;
        let identity = Identity::Github {
            repository_id: repo.id.clone(),
            github_owner: repo.owner.clone(),
            github_repo: repo.repo.clone(),
            release_id: self.id.clone(),
            selected_asset_ids: parts.iter().map(|p| p.id.clone()).collect(),
            artifact_set_digest: set_hash,
        };
        let source = Source {
            identity,
            title: clean_label(self.pack_title()),
            version: clean_version(&self.tag),
            meta: metadata(
                if self.prerelease {
                    "prerelease"
                } else {
                    "release"
                },
                &self.published,
            ),
        };
        Ok(Selected { source, bundle })
    }
}

fn metadata(channel: &str, published: &str) -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("channel".into(), json!(channel)),
        ("publishedAt".into(), json!(published)),
        ("prerelease".into(), json!(channel != "release")),
    ])
}
fn clean_label(label: &str) -> String {
    let value = label
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\'))
        .take(128)
        .collect::<String>();
    if value.trim().is_empty() {
        "Modpack".into()
    } else {
        value
    }
}
fn clean_version(text: &str) -> String {
    let mut value: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "._+-".contains(*c))
        .skip_while(|c| !c.is_ascii_alphanumeric())
        .take(128)
        .collect();
    if value.is_empty() {
        value = "local".into();
    }
    value
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Part<'a> {
    part_id: String,
    provider_asset_id: Option<&'a str>,
    file_name: &'a str,
    size: String,
    updated_at: &'a str,
    provider_digest: Option<Value>,
    calculated_digests: Value,
}

fn download(web: &Web, assets: &[Asset], side: Kind, job: &Job) -> Result<(Bundle, String)> {
    let first = assets.first().context("Select a release asset")?;
    let mut size = 0u64;
    #[cfg(feature = "desktop")]
    let tmp = if side == Kind::Server {
        super::retained::stage(&web.profile)?
    } else {
        tempfile::tempdir()?
    };
    #[cfg(not(feature = "desktop"))]
    let tmp = tempfile::tempdir()?;
    let stage = Root::open(tmp.path())?;
    let mut requests = vec![];
    for asset in assets {
        size = size
            .checked_add(asset.artifact.size.context("Missing asset size")?)
            .context("Archive is too large")?;
        ensure!(size <= 16 << 30, "Archive is too large");
        requests.push((
            simple_name(&asset.file)?.to_string(),
            asset.artifact.clone(),
        ));
    }
    job.pack_step(crate::job::PackStep::Asset);
    web.download_many(&stage, &requests, job)?;
    let bundle = super::input::guided(&stage.child(&first.file)?, side, None, job)?;
    ensure!(
        bundle.parts.len() == assets.len(),
        "The selected volumes do not match the archive"
    );
    let mut parts = vec![];
    for asset in assets {
        let part = bundle
            .parts
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&asset.file))
            .context("Missing selected release volume")?;
        ensure!(
            Some(part.size) == asset.artifact.size,
            "Release asset length changed"
        );
        ensure!(
            asset
                .artifact
                .sha256
                .as_ref()
                .is_none_or(|h| h.eq_ignore_ascii_case(&part.sha256))
                && asset
                    .artifact
                    .sha512
                    .as_ref()
                    .is_none_or(|h| h.eq_ignore_ascii_case(&part.sha512)),
            "Release digest changed"
        );
        let provider_digest = if let Some(hash) = &asset.artifact.sha512 {
            Some(json!({"algorithm":"sha512","value":hash}))
        } else {
            asset
                .artifact
                .sha256
                .as_ref()
                .map(|hash| json!({"algorithm":"sha256","value":hash}))
        };
        let github = !asset.id.starts_with("file-");
        parts.push(Part {
            part_id: if github {
                format!("asset-{}", asset.id)
            } else {
                asset.id.clone()
            },
            provider_asset_id: github.then_some(&asset.id),
            file_name: &asset.file,
            size: part.size.to_string(),
            updated_at: &asset.modified,
            provider_digest,
            calculated_digests: json!({"sha256":part.sha256,"sha512":part.sha512}),
        });
    }
    let hash = hex::encode(Sha256::digest(serde_json::to_vec(&parts)?));
    if side == Kind::Client && assets.len() == 1 {
        if let Some(key) = &first.artifact.sha512 {
            // The cache is optional. A read-only cache cannot invalidate
            // a provider download which already passed all integrity checks.
            let _ = super::companion::remember_archive(
                &web.profile,
                &bundle.sha256,
                &key.to_ascii_lowercase(),
            );
        } else if first.artifact.sha256.is_none() {
            // Some releases do not supply a SHA-256. Preserve this exact
            // inspected copy for the host before the temporary file goes away.
            let pinned = crate::net::Artifact {
                sha256: Some(bundle.sha256.clone()),
                size: first.artifact.size,
                ..Default::default()
            };
            let target = web
                .profile
                .child(&format!("cache/objects/{}", bundle.sha256))?;
            if !target.try_exists()? {
                let _ = pinned.store(
                    std::fs::File::open(stage.child(&first.file)?)?,
                    &target,
                    job,
                );
                job.check()?;
            }
        }
    }
    #[cfg(feature = "desktop")]
    let bundle = {
        let mut inspected = bundle;
        if side == Kind::Server {
            inspected.download = Some(std::sync::Arc::new(tmp));
        }
        inspected
    };
    Ok((bundle, hash))
}

pub fn modrinth(web: &Web, release: &catalog::Release, side: Kind, job: &Job) -> Result<Selected> {
    select_modrinth(web, release, side, job)?.with_server_options(web, None, job)
}

fn select_modrinth(
    web: &Web,
    release: &catalog::Release,
    side: Kind,
    job: &Job,
) -> Result<Selected> {
    release.validate()?;
    ensure!(release.kind == "modpack", "Not a Modrinth pack");
    let time = chrono::DateTime::parse_from_rfc3339(&release.published)?
        .to_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let assets = [Asset {
        id: format!(
            "file-{}",
            release.artifact.sha1.as_ref().context("Missing SHA-1")?
        ),
        file: release.file.clone(),
        created: Some(time.clone()),
        modified: time.clone(),
        artifact: release.artifact.clone(),
    }];
    let (bundle, hash) = download(web, &assets, side, job)?;
    ensure!(
        bundle.format == super::input::Format::Mrpack,
        "Expected a Modrinth archive"
    );
    let identity = Identity::Modrinth {
        project_id: release.project.clone(),
        version_id: release.id.clone(),
        artifact_set_digest: hash,
    };
    let source = Source {
        identity,
        title: clean_label(&bundle.title),
        version: clean_version(&release.number),
        meta: metadata(&release.channel, &time),
    };
    Ok(Selected { source, bundle })
}

fn local_identity(bundle: &Bundle) -> Result<String> {
    let mut order = bundle
        .parts
        .iter()
        .map(|p| p.name.to_lowercase())
        .collect::<Vec<_>>();
    order.sort();
    let mut parts = Vec::new();
    for part in bundle.parts.iter() {
        let index = order
            .binary_search(&part.name.to_lowercase())
            .map_err(|_| anyhow::anyhow!("Invalid archive order"))?
            + 1;
        parts.push(Part {
            part_id: format!("local-{index:04}"),
            provider_asset_id: None,
            file_name: &part.name,
            size: part.size.to_string(),
            updated_at: &part.updated,
            provider_digest: None,
            calculated_digests: json!({"sha256":part.sha256,"sha512":part.sha512}),
        });
    }
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&parts)?)))
}

pub fn local(path: &Path, job: &Job) -> Result<Selected> {
    local_for(path, Kind::Server, job)
}

pub fn local_for(path: &Path, side: Kind, job: &Job) -> Result<Selected> {
    let bundle = super::input::guided(path, side, None, job)?;
    let source = Source {
        title: clean_label(&bundle.title),
        version: clean_version(&bundle.version),
        identity: Identity::Local {
            import_id: Uuid::new_v4().to_string(),
            artifact_sha256: local_identity(&bundle)?,
        },
        meta: BTreeMap::new(),
    };
    Ok(Selected { source, bundle })
}
impl Selected {
    /// Use the same pack-side recommendations for every install source.
    /// Local inspection alone stays offline. Repair replays the saved choices.
    pub(crate) fn with_server_options(
        mut self,
        web: &Web,
        saved: Option<&[String]>,
        job: &Job,
    ) -> Result<Self> {
        self.bundle.server_options(web, saved, job)?;
        Ok(self)
    }

    pub fn choose_root(&self, folder: &str, job: &Job) -> Result<Self> {
        let bundle = self.bundle.choose_root(folder, job)?;
        let mut source = self.source.clone();
        if matches!(source.identity, Identity::Local { .. }) {
            source.title = clean_label(&bundle.title);
            source.version = clean_version(&bundle.version);
        }
        Ok(Self { source, bundle })
    }
}
impl Source {
    /// This optional label is only for display. Never advertise a local
    /// archive's name, a path, or the rest of the host's metadata.
    pub(crate) fn public_title(&self) -> Option<&str> {
        let title = self.title.trim();
        (!matches!(self.identity, Identity::Local { .. })
            && !title.is_empty()
            && title != self.version
            && title.len() <= 512
            && !title.contains(['/', '\\'])
            && !title.contains(char::is_control))
        .then_some(title)
    }

    pub fn fingerprint(&self, rt: &Runtime, choices: &[String]) -> Result<String> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Canonical<'a> {
            schema_version: u8,
            source: Identity,
            runtime: &'a Runtime,
            selected_optional_files: Vec<String>,
        }
        rt.validate()?;
        let mut source = self.identity.clone();
        match &mut source {
            Identity::Github {
                repository_id,
                github_owner,
                github_repo,
                release_id,
                selected_asset_ids,
                artifact_set_digest,
            } => {
                decimal(repository_id)?;
                decimal(release_id)?;
                repo_path(github_owner, github_repo)?;
                digest(artifact_set_digest)?;
                ensure!(
                    !selected_asset_ids.is_empty() && selected_asset_ids.len() <= 1024,
                    "Invalid asset count"
                );
                for id in selected_asset_ids.iter() {
                    decimal(id)?;
                }
                selected_asset_ids.sort();
                ensure!(
                    !selected_asset_ids.windows(2).any(|pair| pair[0] == pair[1]),
                    "Duplicate assets"
                );
            }
            Identity::Modrinth {
                project_id,
                version_id,
                artifact_set_digest,
            } => {
                segment(project_id)?;
                segment(version_id)?;
                digest(artifact_set_digest)?;
            }
            Identity::Local {
                import_id,
                artifact_sha256,
            } => {
                identifier(import_id)?;
                digest(artifact_sha256)?;
            }
        }
        ensure!(choices.len() <= 10_000, "Too many optional entries");
        let mut sorted = choices.to_vec();
        for choice in &sorted {
            identifier(choice)?;
        }
        sorted.sort();
        ensure!(
            !sorted.windows(2).any(|p| p[0] == p[1]),
            "Duplicate choices"
        );
        let identity = Canonical {
            schema_version: 1,
            source,
            runtime: rt,
            selected_optional_files: sorted,
        };
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&identity)?)))
    }
    pub fn accepts(&self, source: &Companion) -> bool {
        match (&self.identity, source) {
            (
                Identity::Github {
                    repository_id,
                    github_owner,
                    github_repo,
                    release_id,
                    ..
                },
                Companion::Github {
                    repository_id: id,
                    github_owner: owner,
                    github_repo: repo,
                    release_id: rel,
                    ..
                },
            ) => {
                repository_id == id
                    && release_id == rel
                    && github_owner == owner
                    && github_repo == repo
            }
            (
                Identity::Modrinth {
                    project_id,
                    version_id,
                    ..
                },
                Companion::Modrinth {
                    project_id: p,
                    version_id: v,
                },
            ) => project_id == p && version_id == v,
            _ => false,
        }
    }
    pub fn companion(&self, asset: Option<&str>) -> Result<Companion> {
        let result = match &self.identity {
            Identity::Github {
                repository_id,
                github_owner,
                github_repo,
                release_id,
                ..
            } => Companion::Github {
                repository_id: repository_id.clone(),
                github_owner: github_owner.clone(),
                github_repo: github_repo.clone(),
                release_id: release_id.clone(),
                asset_id: asset.context("Choose a client archive")?.to_owned(),
            },
            Identity::Modrinth {
                project_id,
                version_id,
                ..
            } => Companion::Modrinth {
                project_id: project_id.clone(),
                version_id: version_id.clone(),
            },
            Identity::Local { .. } => bail!("A local server archive has no public client release"),
        };
        result.validate()?;
        Ok(result)
    }
    pub fn github_release(&self, web: &Web) -> Result<Release> {
        let Identity::Github {
            repository_id,
            github_owner,
            github_repo,
            release_id,
            ..
        } = &self.identity
        else {
            bail!("This pack is not from GitHub")
        };
        Github {
            owner: github_owner.clone(),
            repo: github_repo.clone(),
            tag: None,
        }
        .exact(web, repository_id, release_id)
    }
    pub fn repair(&self, web: &Web, local_file: Option<&Path>, job: &Job) -> Result<Selected> {
        self.reopen(web, local_file, None, job)
    }

    pub(super) fn reopen(
        &self,
        web: &Web,
        local_file: Option<&Path>,
        saved: Option<&[String]>,
        job: &Job,
    ) -> Result<Selected> {
        let mut selected = match &self.identity {
            Identity::Github {
                selected_asset_ids, ..
            } => {
                let release = self.github_release(web)?;
                let asset = selected_asset_ids.first().context("Missing archive")?;
                release.resolve(web, asset, Kind::Server, job)?
            }
            Identity::Modrinth { version_id, .. } => select_modrinth(
                web,
                &catalog::by_id(web, version_id, "modpack")?,
                Kind::Server,
                job,
            )?,
            Identity::Local {
                artifact_sha256, ..
            } => {
                let mut candidate = local(
                    local_file.context("Choose the original local archive")?,
                    job,
                )?;
                ensure!(
                    &local_identity(&candidate.bundle)? == artifact_sha256
                        || (candidate.bundle.parts.len() == 1
                            && &candidate.bundle.sha256 == artifact_sha256),
                    "The original archive has changed"
                );
                candidate.source = self.clone();
                candidate
            }
        };
        ensure!(
            selected.source.identity == self.identity,
            "The release contents have changed. Review it as a new version."
        );
        selected.source = self.clone();
        selected.with_server_options(web, saved, job)
    }
}

pub(crate) fn identifier(id: &str) -> Result<()> {
    ensure!(
        id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && id.len() <= 192
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b)),
        "Invalid identifier"
    );
    Ok(())
}
impl Companion {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Github {
                repository_id,
                github_owner,
                github_repo,
                release_id,
                asset_id,
            } => {
                repo_path(github_owner, github_repo)?;
                decimal(repository_id)?;
                decimal(release_id)?;
                decimal(asset_id)?;
            }
            Self::Modrinth {
                project_id,
                version_id,
            } => {
                segment(project_id)?;
                segment(version_id)?;
            }
        }
        Ok(())
    }
    pub fn resolve(&self, web: &Web, job: &Job) -> Result<Selected> {
        self.validate()?;
        let selected = match self {
            Self::Github {
                repository_id,
                github_owner,
                github_repo,
                release_id,
                asset_id,
            } => {
                let release = Github {
                    owner: github_owner.clone(),
                    repo: github_repo.clone(),
                    tag: None,
                }
                .exact(web, repository_id, release_id)?;
                release.resolve(web, asset_id, Kind::Client, job)?
            }
            Self::Modrinth { version_id, .. } => modrinth(
                web,
                &catalog::by_id(web, version_id, "modpack")?,
                Kind::Client,
                job,
            )?,
        };
        ensure!(
            selected.source.accepts(self),
            "Client release identity changed"
        );
        Ok(selected)
    }
}
