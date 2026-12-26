use crate::{job::Job, storage::Root};
use anyhow::{Result, bail};
use serde_json::Value;

#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    pub host: String,
    pub port: u16,
    pub secret: String,
    pub pin: String,
}
mod downloads;
mod pack_delivery;
pub(crate) use pack_delivery::PackDelivery;
pub use pack_delivery::pack_download_size;
mod host;
pub(crate) mod legacy;
mod reconcile;
pub use reconcile::{Replacement, repair_copies};
mod pairing;
mod sharing;
use sharing::Routes;
#[cfg(feature = "desktop")]
pub(crate) use sharing::has_catalog_ids;
pub use sharing::server_downloads_allowed;
pub(crate) use sharing::{DownloadsDisabled, RequestSource};
pub(crate) mod tls;
const DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);
use crate::{
    auth::{protect, unprotect},
    client::Target,
    net::{
        read_transfer,
        transfer::{Transfer, from_server},
    },
    profile::CLIENT_CONFIG,
    runtime::Runtime,
    storage::{read_or_default, simple_name, write_json},
    transaction::Batch,
};
use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
pub use host::Management;
use md5::Md5;
use reqwest::{Client, Url};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
    time::Duration,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn authority(host: &str, port: u16) -> Result<String> {
    Target {
        host: host.into(),
        port,
        name: String::new(),
    }
    .address()
}

fn pin_sha(value: &str) -> Result<String> {
    let hash = if let Some(raw) = value.strip_prefix("sha256/") {
        let mut buf = raw.replace('-', "+").replace('_', "/");
        while buf.len() % 4 != 0 {
            buf.push('=');
        }
        hex::encode(STANDARD.decode(buf)?)
    } else {
        value.replace(':', "").to_lowercase()
    };
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "Ask the host for an invite with a certificate fingerprint"
    );
    Ok(hash)
}

impl Invite {
    pub fn parse(input: &str) -> Result<Self> {
        let text = input.trim();
        ensure!(text.len() <= 4096, "Invalid invite");
        let endpoint = if let Some((scheme, rest)) = text.split_once("://") {
            ensure!(
                matches!(
                    scheme.to_ascii_lowercase().as_str(),
                    "https" | "mccore" | "minecraft-core" | "mc"
                ),
                "Use an HTTPS invite"
            );
            rest
        } else {
            text
        };
        let url = Url::parse(&format!("https://{endpoint}"))?;
        ensure!(
            url.username().is_empty() && url.password().is_none() && url.path() == "/",
            "Invalid invite host"
        );
        let host = url
            .host_str()
            .context("Missing invite host")?
            .trim_matches(['[', ']'])
            .to_owned();
        let port = url.port().unwrap_or_else(|| {
            if endpoint
                .split(['/', '?', '#'])
                .next()
                .is_some_and(|s| s.ends_with(":443"))
            {
                443
            } else {
                8080
            }
        });
        authority(&host, port)?;
        let mut secret = String::new();
        let mut pin = String::new();
        let fragment = url::form_urlencoded::parse(url.fragment().unwrap_or_default().as_bytes());
        for (k, v) in fragment.chain(url.query_pairs()) {
            match k.as_ref() {
                "secret" | "s" => {
                    ensure!(secret.is_empty(), "Ambiguous invite");
                    secret = v.into_owned();
                }
                "fp" | "fingerprint" => {
                    ensure!(pin.is_empty(), "Ambiguous fingerprint");
                    pin = pin_sha(&v)?;
                }
                _ => {}
            }
        }
        ensure!(
            !secret.is_empty() && secret.len() <= 512 && !secret.chars().any(char::is_control),
            "Missing invite secret"
        );
        ensure!(
            !pin.is_empty(),
            "A new invite with a certificate fingerprint is required"
        );
        Ok(Self {
            host,
            port,
            secret,
            pin,
        })
    }
    /// Check the pinned public endpoint. This request carries neither an
    /// invite secret nor a client identity and never creates a session.
    pub fn test_connection(&self, job: &Job) -> Result<Value> {
        job.check()?;
        let origin = authority(&self.host, self.port)?;
        let web = tls::transfer_client(&self.pin)?;
        read_response(
            from_server(
                web.get(format!("https://{origin}/api/test"))
                    .timeout(Duration::from_secs(10)),
                job,
            )
            .context("Check the management server and invite certificate")?,
        )
    }

    pub fn link(&self) -> String {
        let address = authority(&self.host, self.port).unwrap_or_default();
        let fragment = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("secret", &self.secret)
            .append_pair("fp", &self.pin)
            .finish();
        format!("https://{address}/#{fragment}")
    }
}

#[derive(Clone)]
pub struct Session {
    pub invite: Invite,
    pub client_id: String,
    pub name: String,
    origin: String,
    web: Client,
    // Clones share the active token. A one-off pairing test has no authority
    // to register again until it is explicitly associated with saved settings.
    token: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    saved: Option<Root>,
    backup: Option<pairing::SavedInvite>,
}

fn text<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key} in server response"))
}
fn port(v: &Value) -> Result<u16> {
    let n = v
        .as_str()
        .and_then(|s| s.parse::<u16>().ok())
        .or_else(|| v.as_u64()?.try_into().ok());
    n.filter(|n| *n != 0).context("Invalid port")
}
fn read_response(response: Transfer) -> Result<Value> {
    if response.status().as_u16() == 401 {
        bail!("Invite rejected or session expired. Reconnect to the host.");
    }
    let v: Value = serde_json::from_slice(&read_transfer(response, 16 << 20)?)?;
    ensure!(v["success"] == true, "The host refused the request");
    Ok(v)
}

pub fn endpoint(data: &Value, host: &str) -> Result<Target> {
    let target = Target {
        host: host.into(),
        port: port(&data["minecraftPort"])?,
        name: data["serverInfo"]["name"]
            .as_str()
            .unwrap_or("Minecraft Server")
            .into(),
    };
    target.address()?;
    Ok(target)
}

pub fn required_runtime(data: &Value) -> Result<Runtime> {
    ensure!(
        data["appVersion"] == VERSION,
        "Host update required. Both applications must use version {VERSION}."
    );
    reported_runtime(data)
}

pub(crate) fn reported_runtime(data: &Value) -> Result<Runtime> {
    ensure!(
        data.get("clientModpack").is_some() && data["clientModpackError"].is_null(),
        "Could not read the host's client pack requirement"
    );
    ensure!(
        data["runtimeIncomplete"] != true,
        "The host needs to repair the server runtime"
    );
    if !data["clientModpack"].is_null() {
        let descriptor: crate::packs::companion::Descriptor =
            serde_json::from_value(data["clientModpack"].clone())?;
        descriptor.validate()?;
        return descriptor
            .runtime
            .context("The server has no paired client pack");
    }
    let mc = text(data, "minecraftVersion")?;
    let loader = data["loaderType"].as_str().unwrap_or("vanilla");
    Runtime::new(
        mc,
        loader,
        data["loaderVersion"].as_str().unwrap_or_default(),
    )
}

// The existing management protocol returns a string in /info and
// { count, names } in /status. Keep that wire format, with one typed
// representation of a live server at the point of consumption.
fn live_status(mut status: Value) -> Result<Value> {
    if let Some(state) = status.as_str() {
        status = json!({"isRunning":state=="running","status":state,"players":[]});
    }
    ensure!(
        status.is_object() && status["isRunning"].is_boolean(),
        "Invalid server status"
    );
    if status["players"].is_object() {
        status["playerCount"] = status["players"]["count"].take();
        status["players"] = status["players"]["names"].take();
    }
    if !status["players"].is_array() {
        status["players"] = json!([]);
    }
    if !status["playerCount"].is_u64() {
        status["playerCount"] = json!(status["players"].as_array().unwrap().len());
    }
    if !status["status"].is_string() {
        status["status"] = json!(if status["isRunning"] == true {
            "Running"
        } else {
            "Stopped"
        });
    }
    Ok(status)
}

impl Session {
    pub fn register(invite: &Invite, id: &str, name: &str) -> Result<Self> {
        Self::register_with(invite, id, name, &Job::default())
    }
    pub fn register_with(invite: &Invite, id: &str, name: &str, job: &Job) -> Result<Self> {
        ensure!(
            !id.is_empty() && id.len() <= 128 && !name.trim().is_empty() && name.len() <= 128,
            "Enter a client name"
        );
        let origin = format!("https://{}", authority(&invite.host, invite.port)?);
        let web = tls::transfer_client(&invite.pin)?;
        let token = Self::register_token(&web, &origin, id, name, invite, job)?;
        Ok(Self {
            invite: invite.clone(),
            origin,
            web,
            client_id: id.into(),
            name: name.into(),
            token: std::sync::Arc::new(std::sync::Mutex::new(Some(token))),
            saved: None,
            backup: None,
        })
    }
    fn register_token(
        web: &Client,
        origin: &str,
        id: &str,
        name: &str,
        invite: &Invite,
        job: &Job,
    ) -> Result<String> {
        let data = read_response(
            from_server(
                web.post(format!("{origin}/api/client/register"))
                    .timeout(Duration::from_secs(10))
                    .json(&json!({
                        "clientId":id,"name":name,"secret":invite.secret
                    })),
                job,
            )
            .context("Check the management server and invite certificate")?,
        )?;
        Ok(text(&data, "token")?.into())
    }
    fn current_token(&self) -> Result<String> {
        self.token
            .lock()
            .unwrap()
            .clone()
            .context("Session has ended")
    }
    pub(crate) fn saved_at(mut self, root: &Root) -> Self {
        self.saved = Some(root.clone());
        self
    }
    pub fn save(&self, root: &Root) -> Result<()> {
        self.save_config(root, None)
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn save_setup(&self, root: &Root, expected: &Option<String>) -> Result<()> {
        self.save_config(root, Some(expected))
    }
    fn save_config(&self, root: &Root, expected: Option<&Option<String>>) -> Result<()> {
        let _write = crate::transaction::writer(root)?;
        let _lock = root.guard(".minecraft-core-settings.lock")?;
        let path = root.child(CLIENT_CONFIG)?;
        if let Some(expected) = expected {
            ensure!(
                crate::storage::fingerprint(&path)? == *expected,
                "The client configuration changed. Reopen the folder first."
            );
        }
        let mut config: serde_json::Map<String, Value> = read_or_default(&path)?;
        let revision = config
            .get("contentRevision")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let updates = json!({"serverIp":self.invite.host,"serverPort":self.invite.port.to_string(),"clientId":self.client_id,"clientName":self.name,
            "serverProtocol":"https","managementCertFingerprint":self.invite.pin,"lastConnected":chrono::Utc::now().to_rfc3339(),
            "inviteSecret":protect(&self.invite.secret)?,"sessionToken":protect(&self.current_token()?)?,"contentRevision":revision.saturating_add(1)});
        config.extend(updates.as_object().unwrap().clone());
        write_json(&path, &config)
    }
    pub fn reconnect(root: &Root) -> Result<Self> {
        Self::reconnect_with(root, &Job::default())
    }
    pub fn reconnect_with(root: &Root, job: &Job) -> Result<Self> {
        Self::reconnect_from(root, None, job)
    }
    fn renew(&self, root: &Root, previous: &str, job: &Job) -> Result<String> {
        // Only the first rejected reader registers again. Other readers use
        // its new token, and an explicit disconnect always ends the session.
        let mut slot = self.token.lock().unwrap();
        job.check()?;
        let current = slot.as_ref().context("Session has ended")?;
        if current != previous {
            return Ok(current.clone());
        }
        let (invite, id, name) = Self::stored_invite(root, self.backup.as_ref())?;
        ensure!(
            self.invite == invite && self.client_id == id && self.name == name,
            "Connection settings changed. Reconnect to the host."
        );
        let next = Self::register_token(&self.web, &self.origin, &id, &name, &invite, job)?;
        *slot = Some(next.clone());
        Ok(next)
    }
    fn get(&self, path: &str, job: &Job) -> Result<Transfer> {
        self.get_from(path, 0, job)
    }
    fn get_from(&self, path: &str, offset: u64, job: &Job) -> Result<Transfer> {
        ensure!(
            offset == 0 || path.starts_with("/api/client-pack/download/"),
            "Unexpected partial request"
        );
        let request = |token: &str| {
            // The host may need to read and index a large pack on first use.
            let budget =
                if path.contains("/download/") || path.starts_with("/api/client-pack/files/") {
                    DOWNLOAD_TIMEOUT
                } else {
                    Duration::from_secs(10)
                };
            let start = std::time::Instant::now();
            let send = |web: &Client| {
                let left = budget.saturating_sub(start.elapsed());
                ensure!(!left.is_zero(), "Server request timed out");
                let req = web
                    .get(format!("{}{path}", self.origin))
                    .header("x-session-token", token)
                    .timeout(left);
                let req = if offset == 0 {
                    req
                } else {
                    req.header(reqwest::header::RANGE, format!("bytes={offset}-"))
                };
                from_server(req, job)
            };
            // A pooled peer can close between checkout and the first header.
            // Replay one read on a new pinned connection within the original
            // budget. Never replay a POST, an HTTP status or a partial body.
            match send(&self.web) {
                Err(error)
                    if error
                        .downcast_ref::<reqwest::Error>()
                        .is_some_and(|e| e.is_request() && !e.is_connect() && !e.is_timeout()) =>
                {
                    job.check()?;
                    ensure!(
                        self.current_token()? == token,
                        "Session changed during request"
                    );
                    send(&tls::transfer_client(&self.invite.pin)?)
                }
                result => result,
            }
        };
        let token = self.current_token()?;
        let response = request(&token)?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            && let Some(root) = &self.saved
        {
            drop(response);
            return request(&self.renew(root, &token, job)?);
        }
        Ok(response)
    }
    pub fn info(&self) -> Result<Value> {
        self.info_with(&Job::default())
    }
    pub fn info_with(&self, job: &Job) -> Result<Value> {
        let mut info = read_response(self.get("/api/server/info", job)?)?;
        let status = if info["liveStatus"].is_object() {
            info["liveStatus"].take()
        } else {
            info["minecraftServerStatus"].take()
        };
        info["minecraftServerStatus"] = live_status(status)?;
        Ok(info)
    }
    pub fn status(&self) -> Result<Value> {
        self.status_with(&Job::default())
    }
    pub(crate) fn status_with(&self, job: &Job) -> Result<Value> {
        live_status(read_response(self.get("/api/server/status", job)?)?)
    }
    pub fn disconnect(&self) -> Result<()> {
        let token = self
            .token
            .lock()
            .unwrap()
            .take()
            .context("Session has ended")?;
        read_response(from_server(
            self.web
                .post(format!("{}/api/client/disconnect", self.origin))
                .header("x-session-token", token),
            &Job::default(),
        )?)?;
        Ok(())
    }
    pub fn sync_from(
        &self,
        root: &Root,
        optional: &[String],
        source: crate::control::Source,
        web: &crate::net::Web,
        job: &Job,
    ) -> Result<usize> {
        self.sync_mods(
            root,
            optional,
            (source == crate::control::Source::Modrinth).then_some(web),
            job,
        )
    }
    pub fn sync(&self, root: &Root, optional: &[String], job: &Job) -> Result<usize> {
        self.sync_mods(root, optional, None, job)
    }
    fn sync_mods(
        &self,
        root: &Root,
        optional: &[String],
        provider: Option<&crate::net::Web>,
        job: &Job,
    ) -> Result<usize> {
        let info = self.info_with(job)?;
        required_runtime(&info)?;
        ensure!(
            info["clientModpack"].is_null()
                && !root
                    .child(".minecraft-core-client-pack.json")?
                    .try_exists()?,
            "Use the matching client pack"
        );
        let files = info["allClientMods"]
            .as_array()
            .or_else(|| info["requiredMods"].as_array())
            .context("Missing mod list")?;
        let selected: Vec<_> = files
            .iter()
            .filter(|row| {
                row["required"] != false
                    || row["fileName"]
                        .as_str()
                        .is_some_and(|n| optional.iter().any(|s| s == n))
            })
            .cloned()
            .collect();
        self.sync_files(
            root,
            "mods",
            &selected,
            RequestSource::from(provider).reviewed(&info),
            ContentScope {
                host_mods: Some(files),
                ..Default::default()
            },
            job,
        )
    }
    pub fn assets(&self, kind: &str) -> Result<Vec<Value>> {
        self.assets_with(kind, &Job::default())
    }
    pub fn assets_with(&self, kind: &str, job: &Job) -> Result<Vec<Value>> {
        Ok(self.asset_listing(kind, job)?.1)
    }
    fn asset_listing(&self, kind: &str, job: &Job) -> Result<(Value, Vec<Value>)> {
        ensure!(
            matches!(kind, "shaderpacks" | "resourcepacks"),
            "Invalid asset type"
        );
        let mut listing = read_response(self.get(&format!("/api/assets/list/{kind}"), job)?)?;
        let Value::Array(items) = listing["items"].take() else {
            bail!("Missing asset list")
        };
        Ok((listing, items))
    }
    pub(crate) fn verify_required_assets(&self, root: &Root, job: &Job) -> Result<()> {
        let listing = read_response(self.get("/api/assets/required", job)?)?;
        for kind in ["shaderpacks", "resourcepacks"] {
            let required = listing[kind]
                .as_array()
                .context("Missing required files list")?;
            ensure!(
                required.iter().all(|row| row["required"] == true),
                "Invalid required files list"
            );
            if !required.is_empty() {
                let diff = changes(root, kind, required, &[], job)?;
                ensure!(
                    diff.missing.is_empty() && diff.changed.is_empty(),
                    "The server's required files changed. Refresh Play before starting Minecraft."
                );
            }
        }
        Ok(())
    }

    pub fn sync_assets(
        &self,
        root: &Root,
        kind: &str,
        chosen: &[String],
        job: &Job,
    ) -> Result<usize> {
        let (listing, assets) = self.asset_listing(kind, job)?;
        let files = assets
            .into_iter()
            .filter(|row| {
                required_download(row, false)
                    || row["fileName"]
                        .as_str()
                        .is_some_and(|s| chosen.iter().any(|name| name == s))
            })
            .collect::<Vec<_>>();
        self.sync_files(
            root,
            kind,
            &files,
            RequestSource::Server.reviewed(&listing),
            Default::default(),
            job,
        )
    }
    pub fn apply_assets(
        &self,
        root: &Root,
        kind: &str,
        selected: &[String],
        action: AssetAction,
        reviewed: &[String],
        job: &Job,
    ) -> Result<usize> {
        let info = self.info_with(job)?;
        required_runtime(&info)?;
        ensure!(
            info["clientModpack"].is_null(),
            "Use the matching client pack"
        );
        let (listing, offered) = self.asset_listing(kind, job)?;
        let changes = changes(root, kind, &offered, selected, job)?;
        let eligible = match action {
            AssetAction::Download => changes.missing,
            AssetAction::Update => changes.changed,
            AssetAction::Remove => changes.withdrawn,
        };
        ensure!(
            !reviewed.is_empty()
                && reviewed.len() <= 10000
                && reviewed.iter().all(|n| eligible.contains(n)),
            "The server or client files changed. Refresh and review the changes again."
        );
        let mut wanted = Vec::new();
        if action != AssetAction::Remove {
            for row in offered {
                if row["fileName"]
                    .as_str()
                    .is_some_and(|name| reviewed.iter().any(|n| n == name))
                {
                    wanted.push(row);
                }
            }
            ensure!(wanted.len() == reviewed.len(), "The asset list changed");
        }
        let removals = if action == AssetAction::Remove {
            reviewed
        } else {
            &[]
        };
        self.sync_files(
            root,
            kind,
            &wanted,
            RequestSource::Server.reviewed(&info).with_listing(&listing),
            ContentScope {
                removals: Some(removals),
                ..Default::default()
            },
            job,
        )
    }
    fn sync_files(
        &self,
        root: &Root,
        kind: &str,
        files: &[Value],
        routes: Routes<'_>,
        scope: ContentScope<'_>,
        job: &Job,
    ) -> Result<usize> {
        let removals = scope.removals;
        ensure!(files.len() <= 10_000, "Too many files");
        let mut batch = Batch::start(root)?;
        let manifest = format!(".minecraft-core-synced-{kind}.json");
        ensure!(
            !crate::packs::state::active(root, crate::profile::Kind::Client)?,
            "Use the matching client pack"
        );
        let mut ownership: BTreeMap<String, String> = read_or_default(&root.child(&manifest)?)?;
        let before = ownership.clone();
        let mut unique = HashSet::new();
        let mut offers = Vec::with_capacity(files.len());
        for row in files {
            job.check()?;
            let offer = downloads::Offer::new(kind, row)?;
            ensure!(
                unique.insert(offer.name.to_lowercase()),
                "Duplicate content name"
            );
            offers.push(offer);
        }
        let mut replacements = BTreeMap::new();
        if let Some(host) = scope.host_mods {
            ensure!(kind == "mods", "Only mods can have renamed releases");
            let imported = legacy::imports(root, &ownership, job)?;
            let mut selected = unique.clone();
            if let Some(review) = scope.review {
                selected.extend(review.replaced.values().map(|r| r.current.to_lowercase()));
            }
            let mut previous = ownership.clone();
            reconcile::extend(&mut previous, &imported);
            replacements = reconcile::plan(root, host, &selected, &previous, &imported, job)?;
            if let Some(review) = scope.review {
                ensure!(
                    review.replaced == replacements,
                    "The list of renamed mods changed. Refresh first."
                );
            }
            // Matching required files can join the ledger after a full
            // review. Never adopt an optional file as a side effect.
            if scope.review.is_some() {
                selected.extend(
                    host.iter()
                        .filter(|r| r["required"] != false)
                        .filter_map(|r| r["fileName"].as_str())
                        .map(str::to_lowercase),
                );
            }
            let retiring: HashSet<_> = scope
                .review
                .into_iter()
                .flat_map(Changes::to_disable)
                .collect();
            for (name, record) in imported {
                if selected.contains(&name.to_lowercase())
                    || replacements.contains_key(&name)
                    || retiring.contains(&name)
                {
                    ownership.insert(name, record.digest);
                }
            }
            // Only files proved by the local ledger or a verified old server
            // receipt may leave the active folder. Keep both bytes and ownership
            // so the same release can be enabled later without a download.
            for name in retiring {
                job.check()?;
                check_content("mods", name)?;
                let digest = ownership
                    .get(name)
                    .context("Mod history changed. Refresh first.")?;
                let path = format!("mods/{name}");
                let hidden = format!("{path}.disabled");
                batch.copy_checked(&hidden, &root.child(&path)?, None, digest)?;
                batch.remove_checked(&path, digest)?;
            }
        }
        for (name, hash) in &before {
            job.check()?;
            if unique.contains(&name.to_lowercase())
                || replacements.contains_key(name)
                || removals.is_some_and(|names| !names.contains(name))
            {
                continue;
            }
            check_content(kind, name)?;
            let relative = format!("{kind}/{name}");
            let file = root.child(&relative)?;
            if !file.try_exists()? && root.child(&format!("{relative}.disabled"))?.try_exists()? {
                // Intentionally disabled optional mods remain owned and can
                // be enabled again after an unrelated required-mod sync.
                continue;
            }
            if file.try_exists()? {
                batch.remove_checked(&relative, hash).with_context(|| {
                    format!("{name} has been modified. Move the file before syncing.")
                })?;
            }
            ownership.remove(name);
        }
        let mut count = downloads::Transfer {
            session: self,
            root,
            kind,
            routes,
        }
        .stage(&offers, &mut ownership, &mut batch, job)?;
        reconcile::stage(root, &mut batch, &mut ownership, &replacements, job)?;
        if ownership != before {
            batch.json(&manifest, &ownership)?;
        }
        if let Some((web, proposal)) = scope.local {
            ensure!(
                kind == "mods",
                "Only client mods can be installed with the server sync"
            );
            crate::mods::Store::new(root, crate::profile::Kind::Client)
                .stage(web, &proposal, &mut batch, job)?;
            count += proposal.groups.len();
        }
        shared::commit(root, batch, scope.config.as_ref(), job)?;
        Ok(count)
    }
}

/// Only a failed remote transfer offers a different download provider.
/// Stale selections, file conflicts and publication errors need their own fix.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SharedDownload(pub(crate) crate::control::Source);
impl SharedDownload {
    /// Both copy_bounded and Web::fetch may report network or local file errors.
    /// Offer another provider only when the request or its response failed.
    pub(crate) fn classify(self, error: anyhow::Error) -> anyhow::Error {
        use std::io::{Error, ErrorKind};
        if crate::net::transfer::request_error(&error) || error.is::<crate::net::ProviderStatus>() {
            return error.context(self);
        }
        let Some(io) = error.downcast_ref::<Error>() else {
            return error;
        };
        let remedy = match io.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
                "Free up disk space and try again."
            }
            ErrorKind::ResourceBusy => "Close the app using this file and try again.",
            _ if cfg!(windows) && matches!(io.raw_os_error(), Some(32 | 33)) => {
                "Close the app using this file and try again."
            }
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                "Check that you can write to this folder and try again."
            }
            _ => return error,
        };
        error.context(remedy)
    }
}
impl std::fmt::Display for SharedDownload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            crate::control::Source::Server => "Download from your server failed",
            crate::control::Source::Modrinth => "Modrinth download failed",
        })
    }
}

mod shared;
pub use shared::{SharedAction, SharedRequest};
#[derive(Default)]
struct ContentScope<'a> {
    removals: Option<&'a [String]>,
    host_mods: Option<&'a [Value]>,
    review: Option<&'a Changes>,
    config: Option<crate::control::Client>,
    local: Option<(&'a crate::net::Web, crate::mods::Proposal)>,
}

pub(crate) fn check_content(kind: &str, name: &str) -> Result<()> {
    simple_name(name)?;
    let lower = name.to_lowercase();
    ensure!(
        match kind {
            "mods" => lower.ends_with(".jar"),
            "resourcepacks" | "shaderpacks" => lower.ends_with(".zip"),
            _ => false,
        },
        "Invalid shared file"
    );
    Ok(())
}

fn hashes(path: &Path) -> Result<(String, String)> {
    hashes_with(path, None)
}

fn hashes_with(path: &Path, job: Option<&Job>) -> Result<(String, String)> {
    let mut a = Md5::new();
    let mut b = Sha256::new();
    let mut data = File::open(path)?;
    let mut buf = vec![0; 128 * 1024];
    loop {
        if let Some(job) = job {
            job.check()?;
        }
        let n = data.read(&mut buf)?;
        if n == 0 {
            break;
        }
        a.update(&buf[..n]);
        b.update(&buf[..n]);
    }
    Ok((hex::encode(a.finalize()), hex::encode(b.finalize())))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetAction {
    Download,
    Update,
    Remove,
}
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    pub missing: Vec<String>,
    /// Subset of missing files with a known matching, disabled local copy.
    /// Applying the change still hashes these files before enabling them.
    pub restore: std::collections::BTreeSet<String>,
    pub changed: Vec<String>,
    pub withdrawn: Vec<String>,
    /// Old server filenames replaced by a verified release of the same mod.
    pub replaced: BTreeMap<String, Replacement>,
    pub keep: Vec<String>,
    /// An import with no proven replacement can be kept as a personal mod.
    pub previous: Vec<String>,
    pub optional: usize,
}
impl Changes {
    pub fn to_disable(&self) -> impl Iterator<Item = &String> {
        self.withdrawn.iter().chain(&self.previous)
    }
    pub fn repairs(&self) -> usize {
        self.replaced.values().filter(|r| r.installed).count()
    }
    pub fn count(&self) -> usize {
        self.missing.len()
            + self.changed.len()
            + self.withdrawn.len()
            + self.keep.len()
            + self.previous.len()
            + self.repairs()
    }
    pub fn ready(&self) -> bool {
        self.count() == 0
    }
}
/// Legacy hosts omitted this field for ZIPs. Only mods default to required.
pub(crate) fn required_download(row: &Value, is_mod: bool) -> bool {
    row["required"].as_bool().unwrap_or(is_mod)
}

pub fn changes(
    root: &Root,
    kind: &str,
    offered: &[Value],
    selection: &[String],
    job: &Job,
) -> Result<Changes> {
    inspect_changes(root, kind, offered, selection, job, |_, _| {})
}

/// Report locally computed digests to the caller building the current view.
/// Never accept a previous inventory in place of reading the selected files.
pub(crate) fn inspect_changes(
    root: &Root,
    kind: &str,
    offered: &[Value],
    selection: &[String],
    job: &Job,
    mut matched: impl FnMut(&str, String),
) -> Result<Changes> {
    ensure!(
        matches!(kind, "mods" | "shaderpacks" | "resourcepacks"),
        "Invalid content type"
    );
    ensure!(offered.len() <= 10000, "Too many host files");
    let mut diff = Changes::default();
    let selected = selection.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut names = HashSet::new();
    let mut owned: BTreeMap<String, String> =
        read_or_default(&root.child(&format!(".minecraft-core-synced-{kind}.json"))?)?;
    let mut unselected = HashSet::new();
    let mut checks = Vec::with_capacity(offered.len());
    for row in offered {
        job.check()?;
        let name = text(row, "fileName")?;
        check_content(kind, name)?;
        if !required_download(row, kind == "mods") && !selected.contains(name) {
            unselected.insert(name.to_lowercase());
            if kind == "mods"
                && !root.child(&format!("mods/{name}"))?.try_exists()?
                && !root.child(&format!("mods/{name}.disabled"))?.try_exists()?
            {
                diff.optional += 1;
            }
            continue;
        }
        ensure!(names.insert(name.to_lowercase()), "Duplicate content name");
        let size = row["size"]
            .as_u64()
            .filter(|n| *n <= 2 << 30)
            .context("Invalid host file size")?;
        checks.push((name, size, row));
    }
    enum Checked {
        Missing,
        Restore,
        Changed,
        Match(String),
    }
    let checked = job.map_files(checks.len(), "Checking installed files", |i| {
        let (name, size, row) = checks[i];
        let file = root.child(&format!("{kind}/{name}"))?;
        if !file.try_exists()? {
            if kind == "mods"
                && let Some(saved) = owned.get(name)
                && row["sha256"]
                    .as_str()
                    .is_some_and(|sha| sha.eq_ignore_ascii_case(saved))
                && root.child(&format!("mods/{name}.disabled"))?.is_file()
            {
                return Ok(Checked::Restore);
            }
            return Ok(Checked::Missing);
        }
        let expected = text(row, "checksum")?;
        if file.metadata()?.len() != size {
            return Ok(Checked::Changed);
        }
        let (md5, sha256) = hashes_with(&file, Some(job))?;
        if !md5.eq_ignore_ascii_case(expected)
            || row["sha256"]
                .as_str()
                .is_some_and(|s| !sha256.eq_ignore_ascii_case(s))
        {
            return Ok(Checked::Changed);
        }
        Ok(Checked::Match(sha256))
    })?;
    for ((name, _, _), status) in checks.into_iter().zip(checked) {
        match status {
            Checked::Missing => diff.missing.push(name.into()),
            Checked::Restore => {
                diff.restore.insert(name.into());
                diff.missing.push(name.into());
            }
            Checked::Changed => diff.changed.push(name.into()),
            Checked::Match(hash) => matched(name, hash),
        }
    }
    let imported = if kind == "mods" {
        let imported = legacy::imports(root, &owned, job)?;
        reconcile::extend(&mut owned, &imported);
        diff.replaced = reconcile::plan(root, offered, &names, &owned, &imported, job)?;
        imported
    } else {
        BTreeMap::new()
    };
    for name in owned.keys() {
        check_content(kind, name)?;
        if !names.contains(&name.to_lowercase())
            && !diff.replaced.contains_key(name)
            && root.child(&format!("{kind}/{name}"))?.try_exists()?
        {
            if imported.contains_key(name) {
                // Never adopt an unselected optional file or discard an
                // import. A reviewed sync can disable the verified copy.
                if !unselected.contains(&name.to_lowercase()) {
                    diff.previous.push(name.clone());
                }
            } else {
                diff.withdrawn.push(name.clone());
            }
        }
    }
    if kind == "mods" && (!diff.withdrawn.is_empty() || !diff.previous.is_empty()) {
        let leaving: Vec<_> = diff.to_disable().cloned().collect();
        let needed = shared::needed_libraries(root, &leaving, job)?;
        diff.withdrawn.retain(|file| !needed.contains(file));
        diff.previous.retain(|file| !needed.contains(file));
        diff.keep = leaving
            .into_iter()
            .filter(|name| needed.contains(name))
            .collect();
    }
    Ok(diff)
}

pub fn offered_mods(info: &Value) -> Result<&[Value]> {
    Ok(info["allClientMods"]
        .as_array()
        .or_else(|| info["requiredMods"].as_array())
        .context("No client mod list from host")?)
}
