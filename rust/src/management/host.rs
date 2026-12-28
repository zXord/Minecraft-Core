use super::{Invite, VERSION, authority, check_content, hashes, tls};
use crate::{
    install,
    process::Process,
    profile::Server,
    properties::Properties,
    storage::{Root, read_or_default},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio_util::io::ReaderStream;
mod listing;
#[cfg(test)]
mod pack_tests;
mod packs;
use listing::Listing;

struct Peer {
    id: String,
    name: String,
    registered: DateTime<Utc>,
    seen: Instant,
}

impl Peer {
    fn connected(&self) -> bool {
        self.seen.elapsed() < Duration::from_secs(120)
    }
}

struct Service {
    root: Root,
    profile: Root,
    id: String,
    secret: String,
    peers: Mutex<HashMap<String, Peer>>,
    rates: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    process: Mutex<Option<Process>>,
    // Bound total disk work even when several players connect together.
    // Only keep identities for the latest set of verified content hashes.
    content_scan: Mutex<HashMap<String, (String, String)>>,
    // Each route has distinct fields and must only share its own response.
    server_info: Listing,
    mods: Listing,
    resources: Listing,
    required_assets: Listing,
    shaders: Listing,
    pack_files: Mutex<Option<packs::Index>>,
    pack_reads: Arc<tokio::sync::Semaphore>,
}
type Shared = Arc<Service>;

impl Service {
    fn status(&self) -> Value {
        let live = self
            .process
            .lock()
            .unwrap()
            .as_ref()
            .map(Process::snapshot)
            .unwrap_or_default();
        let running = live.state == crate::process::State::Running;
        json!({"success":true,"isRunning":running,"status":live.state.label(),"players":{"names":live.players,"count":live.players.len()},
            "uptimeMs":live.uptime().as_millis(),"cpuPct":live.cpu,"memUsedMB":live.memory/(1<<20),"playerCount":live.players.len()})
    }
    fn content(&self, kind: &str, direct: bool) -> Result<Vec<Value>> {
        self.scan_content(kind, direct, false)
    }

    fn scan_content(&self, kind: &str, direct: bool, required_only: bool) -> Result<Vec<Value>> {
        let location = crate::mods::Location::shared_folder(kind)?;
        let store = crate::mods::Store::new(&self.root, crate::profile::Kind::Server);
        let mut identities = self.content_scan.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.root.child(&format!("client/{kind}"))?;
        if !dir.try_exists()? {
            return Ok(vec![]);
        }
        let categories: Vec<Value> = if kind == "mods" {
            read_or_default(&self.profile.child("config/mod-categories.json")?)?
        } else {
            Vec::new()
        };
        let mut required_by_name = HashMap::new();
        for category in &categories {
            if let Some(name) = category["modId"].as_str() {
                required_by_name
                    .entry(name)
                    .or_insert(category["required"] != false);
            }
        }
        let mut names = vec![];
        for item in store.visible_entries(&format!("client/{kind}"))? {
            let name = item.file_name().to_string_lossy().to_string();
            if check_content(kind, &name).is_ok() {
                names.push(name);
                ensure!(names.len() <= 10_000, "Too many shared files");
            }
        }
        names.sort_unstable();
        let next = Mutex::new(HashMap::new());
        let rows = crate::job::Job::default().map_files(names.len(), "Reading shared files", |i| {
            let name = names[i].as_str();
            let path = self.root.child(&format!("client/{kind}/{name}"))?;
            if !path.is_file() {
                return Ok(None);
            }
            let data: Value = read_or_default(&self.root.child(&store.manifest(location, name)?)?)?;
            let required = if kind == "mods" {
                required_by_name.get(name).copied().unwrap_or(true)
            } else {
                data["required"] == true
            };
            if required_only && !required {
                return Ok(None);
            }
            let meta = path.metadata()?;
            let (checksum, sha) = hashes(&path)?;
            let data = if data["sha256"].as_str().is_some_and(|hash| !hash.is_empty() && !hash.eq_ignore_ascii_case(&sha)) {
                Value::Null
            } else { data };
            let (title, primary) = if kind == "mods" {
                let identity = identities.get(&sha).cloned().unwrap_or_else(|| {
                    let info = crate::mods::primary(&path).unwrap_or_default();
                    let title = crate::mods::mod_title(&info).filter(|s|s.len()<=256).unwrap_or_default().to_owned();
                    let id = if info.id.len() <= 128 {info.id} else {String::new()};
                    (id,title)
                });
                let title = crate::mods::shared_title(&data, &identity.1, name);
                let id = (!identity.0.is_empty()).then(||identity.0.clone());
                next.lock().unwrap().insert(sha.clone(),identity);
                (title,id)
            } else {
                (json!(crate::mods::version::asset_name(&data,name)),None)
            };
            let after = path.metadata()?;
            ensure!(meta.len() == after.len() && meta.modified()? == after.modified()?, "Shared content changed during inspection");
            let route = direct.then(|| {
                let encoded = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC);
                if kind == "mods" {
                    format!("/api/mods/download/{encoded}?location=client")
                } else {
                    format!("/api/assets/download/{kind}/{encoded}")
                }
            });
            Ok(Some(json!({"fileName":name,"location":"client","size":meta.len(),"checksum":checksum,"sha256":sha,
                "lastModified":DateTime::<Utc>::from(meta.modified()?).to_rfc3339(),"required":required,"downloadUrl":route,
                "primaryModId":primary,"projectId":data["projectId"],"versionId":data["versionId"],"versionNumber":data["versionNumber"],"name":title})))
        })?;
        if kind == "mods" {
            *identities = next.into_inner().unwrap();
        }
        Ok(rows.into_iter().flatten().collect())
    }
    fn companion(&self) -> Result<(Value, Option<String>)> {
        use crate::{packs::state, profile::Kind, transaction};
        ensure!(
            !transaction::needs_recovery(&self.root)?,
            "The server pack is changing"
        );
        let Some(pack) = state::read(&self.root, Kind::Server)? else {
            return Ok((Value::Null, None));
        };
        let descriptor = pack.advertised(&self.profile, &self.id)?;
        let mut title = None;
        if descriptor.status == "ready" {
            let _scan = self.content_scan.lock().unwrap_or_else(|e| e.into_inner());
            state::verify_mods(&self.root, &pack, &crate::job::Job::default())?;
            title = pack
                .source
                .as_ref()
                .and_then(|s| s.public_title())
                .map(str::to_owned);
        }
        ensure!(
            !transaction::needs_recovery(&self.root)?
                && state::read(&self.root, Kind::Server)?
                    .is_some_and(|v| v.manifest == pack.manifest),
            "Stale server pack"
        );
        Ok((serde_json::to_value(&descriptor)?, title))
    }
    fn info(&self) -> Result<Value> {
        let config = Server::load(&self.root)?;
        let properties = Properties::load(&self.root)?;
        let port = properties
            .get("server-port")
            .map(str::to_owned)
            .unwrap_or_else(|| config.port.to_string());
        let public: HashMap<_, _> = [
            "motd",
            "max-players",
            "online-mode",
            "gamemode",
            "difficulty",
            "server-port",
            "white-list",
        ]
        .into_iter()
        .filter_map(|key| Some((key, properties.get(key)?)))
        .collect();
        let direct = config.stamp.is_some() && !config.damaged && config.allow_server_downloads;
        let mods = self.content("mods", direct)?;
        let required: Vec<_> = mods.iter().filter(|v| v["required"] == true).collect();
        let version = config
            .version
            .clone()
            .or_else(|| install::server_version(&self.root).ok().flatten());
        let mut live = self.status();
        live["allowServerDownloads"] = direct.into();
        let online = if live["isRunning"] == true {
            "running"
        } else {
            "stopped"
        };
        let mut info = json!({"success":true,"instanceId":self.id,"serverProperties":public,"minecraftPort":port,
            "minecraftServerStatus":online,"liveStatus":live,"allowServerDownloads":direct,
            "minecraftVersion":version,"loaderType":config.loader_name(),"loaderVersion":config.loader_version,"requiredMods":required,"allClientMods":mods,
            "appVersion":VERSION,"serverInfo":{"name":properties.get("motd").unwrap_or("Minecraft Server"),
            "maxPlayers":properties.get("max-players").and_then(|s|s.parse::<u32>().ok()).unwrap_or(20),
            "gamemode":properties.get("gamemode").unwrap_or("survival"),"difficulty":properties.get("difficulty").unwrap_or("normal")},
            "clientModpack":null});
        match self.companion() {
            Ok((descriptor, title)) => {
                // The descriptor is compared exactly to verify the pairing.
                // Older launchers ignore optional server display metadata.
                if descriptor["status"] == "ready" {
                    info["clientPackDownload"] = if direct {
                        packs::offer(&self.profile, &descriptor).unwrap_or_default()
                    } else {
                        Value::Null
                    };
                }
                info["clientModpack"] = descriptor;
                if let Some(title) = title {
                    info["serverInfo"]["packTitle"] = title.into();
                }
            }
            Err(_) => {
                info["clientModpackError"] = json!({"code":"CLIENT_PACK_UNAVAILABLE","message":"Verify the host pack before matching the client."})
            }
        }
        Ok(info)
    }
}

fn parse_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("x-session-token")
        .or_else(|| headers.get("x-auth-token"))
        .and_then(|s| s.to_str().ok())
        .or_else(|| {
            headers
                .get("authorization")?
                .to_str()
                .ok()?
                .strip_prefix("Bearer ")
        })
}

async fn authenticate(State(service): State<Shared>, mut request: Request, next: Next) -> Response {
    let Some(token) = parse_token(request.headers()).map(String::from) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    {
        let mut peers = service.peers.lock().unwrap();
        peers.retain(|_, p| p.seen.elapsed() < Duration::from_secs(3600));
        let Some(peer) = peers.get_mut(&token) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        peer.seen = Instant::now();
    }
    request.extensions_mut().insert(token);
    next.run(request).await
}

async fn register(
    State(service): State<Shared>,
    Extension(peer): Extension<SocketAddr>,
    Json(data): Json<Value>,
) -> Response {
    let mut rates = service.rates.lock().unwrap();
    rates.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(60));
    let rate = rates.entry(peer.ip()).or_insert((Instant::now(), 0));
    rate.1 += 1;
    if rate.1 > 60 {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let secret = data["secret"].as_str().unwrap_or_default();
    if !bool::from(service.secret.as_bytes().ct_eq(secret.as_bytes())) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let id = data["clientId"].as_str().unwrap_or_default();
    let name = data["name"].as_str().unwrap_or_default().trim();
    if id.is_empty()
        || id.len() > 128
        || name.is_empty()
        || name.len() > 128
        || name.chars().any(char::is_control)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let token = tls::token();
    let mut peers = service.peers.lock().unwrap();
    peers.retain(|_, p| p.id != id && p.seen.elapsed() < Duration::from_secs(3600));
    if peers.len() >= 1024 {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    peers.insert(
        token.clone(),
        Peer {
            id: id.into(),
            name: name.into(),
            registered: Utc::now(),
            seen: Instant::now(),
        },
    );
    Json(json!({"success":true,"token":token,"serverInfo":{"hasServer":true,"appVersion":VERSION}}))
        .into_response()
}

async fn disconnect(
    State(service): State<Shared>,
    Extension(token): Extension<String>,
) -> Json<Value> {
    service.peers.lock().unwrap().remove(&token);
    Json(json!({"success":true}))
}

async fn clients(State(service): State<Shared>) -> Json<Value> {
    let peers = service.peers.lock().unwrap();
    let clients:Vec<_>=peers.values().filter(|p|p.connected()).map(|p|json!({"id":p.id,"name":p.name,"registeredAt":p.registered,"lastSeen":Utc::now()-p.seen.elapsed()})).collect();
    Json(json!({"success":true,"clients":clients,"count":clients.len()}))
}

async fn content_response(action: impl FnOnce() -> Result<Value> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(action).await {
        Ok(Ok(data)) => Json(data).into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn server_info(State(service): State<Shared>) -> Response {
    let reader = service.clone();
    service.server_info.read(move || reader.info()).await
}
async fn mods(State(service): State<Shared>) -> Response {
    let s = service.clone();
    service.mods.read(move || {
        let direct = Server::downloads_enabled(&s.root);
        let client = s.content("mods", direct)?;
        Ok(json!({"success":true,"allowServerDownloads":direct,"mods":{"server":[],"client":client,"both":[],"total":client.len()}}))
    }).await
}
// The final launch check needs both lists together. Skip hashing optional
// ZIPs altogether so large artwork will not delay every launch.
async fn required_assets(State(service): State<Shared>) -> Response {
    let s = service.clone();
    service
        .required_assets
        .read(move || {
            Ok(json!({"success":true,
            "shaderpacks":s.scan_content("shaderpacks",false,true)?,
            "resourcepacks":s.scan_content("resourcepacks",false,true)?}))
        })
        .await
}
async fn assets(State(service): State<Shared>, Path(kind): Path<String>) -> Response {
    let listing = match kind.as_str() {
        "shaderpacks" => &service.shaders,
        "resourcepacks" => &service.resources,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let s = service.clone();
    listing.read(move || {
        let direct = Server::downloads_enabled(&s.root);
        Ok(json!({"success":true,"type":kind,"allowServerDownloads":direct,"items":s.content(&kind,direct)?}))
    }).await
}
async fn download(service: Shared, kind: &str, name: &str) -> Response {
    // Never authorize a file from the state at registration or from a URL
    // in an older listing. A player may have saved either for later.
    if check_content(kind, name).is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = format!("client/{kind}/{name}");
    let kind = kind.to_owned();
    let name = name.to_owned();
    // Root::child validates the parent chain and opens existing files. Keep
    // these checks and the actual open off both network event-loop threads.
    let opened = tokio::task::spawn_blocking(move || {
        if !Server::downloads_enabled(&service.root) {
            return Err(StatusCode::FORBIDDEN);
        }
        let store = crate::mods::Store::new(&service.root, crate::profile::Kind::Server);
        if store.replaced_share(&kind, &name).unwrap_or(true)
            || (kind == "mods" && store.restored_shared_mod(&name).unwrap_or(true))
        {
            return Err(StatusCode::NOT_FOUND);
        }
        let path = service
            .root
            .child(&path)
            .map_err(|_| StatusCode::NOT_FOUND)?;
        let file = fs::File::open(path).map_err(|_| StatusCode::NOT_FOUND)?;
        let meta = file.metadata().map_err(|_| StatusCode::NOT_FOUND)?;
        if !meta.is_file() {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok((file, meta.len()))
    })
    .await
    .unwrap_or(Err(StatusCode::FORBIDDEN));
    let (file, size) = match opened {
        Ok(pair) => pair,
        Err(status) => return status.into_response(),
    };
    let file = tokio::fs::File::from_std(file);
    Response::builder()
        .header("content-length", size)
        .header("content-type", "application/octet-stream")
        // Match client-pack delivery. A 4 KiB read schedules a blocking disk
        // task for every small fragment, even on a loopback connection.
        .body(Body::from_stream(ReaderStream::with_capacity(
            file,
            128 << 10,
        )))
        .unwrap()
}
async fn mod_file(State(s): State<Shared>, Path(name): Path<String>) -> Response {
    download(s, "mods", &name).await
}
async fn asset_file(
    State(s): State<Shared>,
    Path((kind, name)): Path<(String, String)>,
) -> Response {
    download(s, &kind, &name).await
}
async fn test_connection(State(service): State<Shared>) -> Json<Value> {
    let clients = service
        .peers
        .lock()
        .unwrap()
        .values()
        .filter(|peer| peer.connected())
        .count();
    Json(
        json!({"success":true,"message":"Management server is running","timestamp":Utc::now(),"clients":clients}),
    )
}

async fn health() -> Json<Value> {
    Json(
        json!({"status":"ok","success":true,"server":"minecraft-core-management","appVersion":VERSION,"version":VERSION}),
    )
}
async fn status(State(s): State<Shared>) -> Response {
    content_response(move || {
        let mut status = s.status();
        status["allowServerDownloads"] = Server::downloads_enabled(&s.root).into();
        Ok(status)
    })
    .await
}

fn app(service: Shared) -> Router {
    let authorized = Router::new()
        .route("/api/client/ping", post(health))
        .route("/api/client/disconnect", post(disconnect))
        .route("/api/clients", get(clients))
        .route("/api/app/version", get(health))
        .route("/api/server/info", get(server_info))
        .route("/api/server/status", get(status))
        .route(
            "/api/server/version",
            get(|State(s): State<Shared>| async move {
                content_response(move || {
                    Ok(json!({"success":true,"version":Server::load(&s.root)?.version}))
                })
                .await
            }),
        )
        .route("/api/mods/list", get(mods))
        .route("/api/mods/download/{name}", get(mod_file))
        .route("/api/assets/required", get(required_assets))
        .route("/api/assets/list/{kind}", get(assets))
        .route("/api/assets/download/{kind}/{name}", get(asset_file))
        .route("/api/client-pack/download/{archive}", get(packs::archive))
        .route("/api/client-pack/files/{archive}", get(packs::files))
        .route(
            "/api/client-pack/download/{archive}/{object}",
            get(packs::file),
        )
        .route_layer(middleware::from_fn_with_state(
            service.clone(),
            authenticate,
        ));
    Router::new()
        .route("/health", get(health))
        .route("/api/test", get(test_connection))
        .route("/api/client/register", post(register))
        .merge(authorized)
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(service)
}

pub struct Management {
    listener: tls::Listener,
    service: Shared,
    pin: String,
}
impl Management {
    pub fn start(profile: &Root, root: &Root, id: &str, bind: SocketAddr) -> Result<Self> {
        ensure!(!id.trim().is_empty(), "A registered server is required");
        let identity = tls::Identity::open(profile, id, false)?;
        let service = Arc::new(Service {
            profile: profile.clone(),
            root: root.clone(),
            id: id.into(),
            secret: identity.secret,
            peers: Mutex::new(HashMap::new()),
            rates: Mutex::new(HashMap::new()),
            process: Mutex::new(None),
            content_scan: Mutex::default(),
            server_info: Listing::default(),
            mods: Listing::default(),
            resources: Listing::default(),
            required_assets: Listing::default(),
            shaders: Listing::default(),
            pack_files: Mutex::default(),
            pack_reads: Arc::new(tokio::sync::Semaphore::new(3)),
        });
        let listener = tls::Listener::bind(bind, identity.config, app(service.clone()))
            .context("Cannot start the management server")?;
        Ok(Self {
            listener,
            service,
            pin: identity.pin,
        })
    }
    pub fn address(&self) -> SocketAddr {
        self.listener.address
    }
    pub fn count(&self) -> usize {
        self.service
            .peers
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.connected())
            .count()
    }
    pub fn invite(&self, host: &str) -> Result<Invite> {
        let port = self.listener.address.port();
        authority(host, port)?;
        Ok(Invite {
            host: host.into(),
            port,
            secret: self.service.secret.clone(),
            pin: self.pin.clone(),
        })
    }
    pub(crate) fn saved_invite(profile: &Root, id: &str, host: &str, port: u16) -> Result<Invite> {
        authority(host, port)?;
        anyhow::ensure!(
            tls::Identity::exists(profile, id)?,
            "Invite link not set up"
        );
        let identity = tls::Identity::open(profile, id, false)?;
        Ok(Invite {
            host: host.into(),
            port,
            secret: identity.secret,
            pin: identity.pin,
        })
    }
    pub fn attach(&self, process: Option<Process>) {
        *self.service.process.lock().unwrap() = process;
    }

    pub fn rotate(profile: &Root, id: &str) -> Result<()> {
        tls::Identity::open(profile, id, true)?;
        Ok(())
    }
    pub fn stop(self) {
        drop(self);
    }
}

#[cfg(all(test, windows))]
#[test]
fn stale_clients_are_not_reported_as_currently_connected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let host = Management::start(
        &base.dir("host")?,
        &base.dir("server")?,
        "qa",
        "127.0.0.1:0".parse()?,
    )?;
    let invite = host.invite("127.0.0.1")?;
    let session = super::Session::register(&invite, "alpha", "Alpha")?;
    assert_eq!(host.count(), 1);
    host.service
        .peers
        .lock()
        .unwrap()
        .values_mut()
        .next()
        .unwrap()
        .seen -= Duration::from_secs(121);
    assert_eq!(host.count(), 0);
    let _ = session.status()?;
    assert_eq!(host.count(), 1);
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn saved_sessions_recover_once_after_expiry_without_reusing_a_changed_invite() -> Result<()> {
    use super::Session;
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let server = base.dir("server")?;
    let client = base.dir("client")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let host = Management::start(&base.dir("host")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    Session::register(&invite, "alpha", "Alpha")?.save(&client)?;
    let live = Session::reconnect(&client)?;
    let clone = live.clone();
    host.service.peers.lock().unwrap().clear();
    let (info, status) = std::thread::scope(|threads| {
        let pending = threads.spawn(|| live.info());
        let current = clone.status();
        (pending.join().unwrap(), current)
    });
    assert_eq!(info?["minecraftVersion"], "1.21.1");
    assert!(status?["isRunning"].is_boolean());
    assert_eq!(
        host.service
            .rates
            .lock()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .1,
        3,
        "Only one registration should renew both readers"
    );
    live.disconnect()?;
    assert!(
        clone.info().is_err(),
        "Disconnect was undone by a cloned session"
    );
    assert_eq!(host.count(), 0);
    let live = Session::reconnect(&client)?;
    host.service.peers.lock().unwrap().clear();
    Session::register(&invite, "bravo", "Bravo")?.save(&client)?;
    assert!(
        live.info().is_err(),
        "A previously selected client reclaimed a new invite"
    );
    assert_eq!(host.count(), 1);
    Ok(())
}
