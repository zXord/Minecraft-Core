//! Browser controls for visible server instances. The panel has a separate TLS
//! identity and credentials from the player-facing management endpoint.
mod api;
mod view;

use crate::{
    auth,
    control::Hub,
    job::Job,
    management::tls,
    profile::{Instance, Kind, Settings},
    storage::read_or_default,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub enabled: bool,
    pub auto_start: bool,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub instance_visibility: BTreeMap<String, bool>,
    pub local_only: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_start: false,
            port: 8081,
            username: String::new(),
            password: String::new(),
            local_only: true,
            instance_visibility: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}
impl Config {
    pub fn load(settings: &Settings) -> Result<Self> {
        match settings.extra.get("browserPanel") {
            Some(value) if !value.is_null() => Ok(serde_json::from_value(value.clone())?),
            _ => Ok(Self::default()),
        }
    }
    pub fn save(&self, settings: &mut Settings) -> Result<()> {
        if self.enabled {
            self.credentials()?;
        }
        ensure!(self.port != 0, "Invalid browser panel port");
        let mut config = self.clone();
        if !config.password.starts_with("dpapi:1:") {
            config.password.clear();
        }
        settings
            .extra
            .insert("browserPanel".into(), serde_json::to_value(config)?);
        Ok(())
    }
    pub fn set_password(&mut self, password: &str) -> Result<()> {
        ensure!(
            !password.trim().is_empty()
                && password.len() <= 1024
                && !password.chars().any(char::is_control),
            "Enter a new browser panel password"
        );
        ensure!(
            !(self.username == "user" && password == "password"),
            "Choose unique panel credentials"
        );
        self.password = auth::protect(password)?;
        Ok(())
    }
    fn credentials(&self) -> Result<[u8; 32]> {
        let name = self.username.trim();
        ensure!(
            !name.is_empty()
                && !name.contains(':')
                && !name.chars().any(char::is_control)
                && name.len() <= 128,
            "Enter a browser panel username"
        );
        let password =
            auth::unprotect(&self.password).context("Set a new browser panel password")?;
        ensure!(
            !password.is_empty() && !(name == "user" && password == "password"),
            "Choose unique panel credentials"
        );
        Ok(Sha256::digest(format!("{name}:{password}")).into())
    }
    pub fn visible(&self, item: &Instance) -> bool {
        !item.blocked
            && item.kind == Kind::Server
            && self.instance_visibility.get(&item.id) != Some(&false)
    }
    pub fn address(&self) -> SocketAddr {
        SocketAddr::from((
            if self.local_only {
                Ipv4Addr::LOCALHOST
            } else {
                Ipv4Addr::UNSPECIFIED
            },
            self.port,
        ))
    }
}

struct Attempt {
    since: Instant,
    count: u8,
    locked: Option<Instant>,
}
struct Service {
    hub: Hub,
    cfg: Config,
    token: String,
    digest: [u8; 32],
    failed: Mutex<HashMap<IpAddr, Attempt>>,
    job: Job,
    active: Mutex<Option<String>>,
    pending_settings: Mutex<Option<Settings>>,
}
type Shared = Arc<Service>;
pub struct Panel {
    listener: Option<tls::Listener>,
    service: Shared,
    pub pin: String,
}
impl Panel {
    pub fn start(hub: &Hub, config: &Config) -> Result<Self> {
        ensure!(
            config.enabled && config.port != 0,
            "Enable the browser panel and set its port first"
        );
        let digest = config.credentials()?;
        let visible = hub
            .instances()
            .into_iter()
            .filter(|item| config.visible(item))
            .collect::<Vec<_>>();
        ensure!(!visible.is_empty(), "Choose at least one visible server");
        let identity = tls::Identity::open(&hub.profile, "browser-panel", false)?;
        let mut cfg = config.clone();
        cfg.password.clear();
        cfg.extra.clear();
        let job = Job::default();
        let service = Arc::new(Service {
            hub: hub.for_job(&job),
            cfg,
            token: tls::token(),
            digest,
            failed: Default::default(),
            job,
            active: Mutex::new(Some(visible[0].id.clone())),
            pending_settings: Default::default(),
        });
        let router = Router::new().fallback(handle).with_state(service.clone());
        let listener = tls::Listener::bind(config.address(), identity.config, router)?;
        Ok(Self {
            listener: Some(listener),
            service,
            pin: identity.pin,
        })
    }
    pub fn address(&self) -> SocketAddr {
        self.service.cfg.address()
    }
    pub fn pinned_client(&self) -> Result<reqwest::blocking::Client> {
        tls::client(&self.pin)
    }
    pub fn take_settings(&self) -> Option<Settings> {
        self.service.pending_settings.lock().unwrap().take()
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.service.job.cancel();
        drop(self.listener.take());
    }
}

impl Service {
    fn authenticate(&self, ip: IpAddr, headers: &HeaderMap) -> std::result::Result<(), StatusCode> {
        let mut entries = self.failed.lock().unwrap();
        let now = Instant::now();
        entries.retain(|_, e| {
            e.locked
                .map_or(e.since.elapsed() < Duration::from_secs(600), |until| {
                    now < until
                })
        });
        if entries.get(&ip).is_some_and(|e| e.locked.is_some()) {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let Some(input) = headers.get(header::AUTHORIZATION) else {
            return Err(StatusCode::UNAUTHORIZED);
        };
        let auth = input
            .to_str()
            .ok()
            .and_then(|s| s.split_once(' '))
            .filter(|(kind, data)| kind.eq_ignore_ascii_case("Basic") && data.len() <= 4096)
            .and_then(|(_, data)| STANDARD.decode(data).ok());
        if auth.is_some_and(|data| bool::from(Sha256::digest(data).as_slice().ct_eq(&self.digest)))
        {
            entries.remove(&ip);
            Ok(())
        } else {
            if entries.len() < 4096 {
                let current = entries.entry(ip).or_insert(Attempt {
                    since: now,
                    count: 0,
                    locked: None,
                });
                current.count += 1;
                if current.count >= 6 {
                    current.locked = Some(now + Duration::from_secs(900));
                }
            }
            Err(StatusCode::UNAUTHORIZED)
        }
    }
    fn visible(&self) -> Vec<Instance> {
        self.hub
            .instances()
            .into_iter()
            .filter(|item| self.cfg.visible(item))
            .collect()
    }
    fn target(&self, route: &str, data: &Value) -> Option<Instance> {
        let selected = self.active.lock().unwrap().clone();
        let route_id = route
            .strip_prefix("/api/instances/")
            .and_then(|v| v.split_once('/'))
            .map(|(id, _)| id);
        let ids = [
            route_id,
            data["instanceId"].as_str(),
            data["id"]
                .as_str()
                .filter(|_| route.starts_with("/api/instances/")),
        ];
        let paths = ["serverPath", "targetPath", "path"]
            .map(|key| data[key].as_str().filter(|s| !s.is_empty()));
        let explicit = paths.iter().chain(ids.iter()).any(Option::is_some);
        let instances = self.visible();
        if !explicit {
            return instances
                .iter()
                .find(|i| Some(&i.id) == selected.as_ref())
                .or_else(|| instances.first())
                .cloned();
        }
        instances.into_iter().find(|item| {
            ids.iter().flatten().all(|id| *id == item.id)
                && paths
                    .iter()
                    .flatten()
                    .all(|p| std::path::Path::new(*p) == item.path)
        })
    }
    fn settings(&self) -> Result<Settings> {
        let data: crate::profile::Data = read_or_default(
            &self
                .hub
                .profile
                .child("config/minecraft-core-config.json")?,
        )?;
        Ok(data.settings)
    }
}
fn parameters(raw: &[u8]) -> Value {
    let mut data = json!({});
    for (key, value) in url::form_urlencoded::parse(raw) {
        data[key.as_ref()] = Value::String(value.into_owned());
    }
    data
}
#[derive(Clone)]
struct LiveReadout;
#[derive(Clone)]
struct GameControls;
#[derive(Clone, Copy)]
struct PanelArtwork;

fn secure(mut response: Response, service: Option<&Service>) -> Response {
    let read_only = response.extensions().get::<LiveReadout>().is_some();
    let controls = response.extensions().get::<GameControls>().is_some();
    // Only the two bundled PNGs can be reused between navigations. Their
    // responses contain no profile, form token or other session data.
    let artwork = response.extensions().get::<PanelArtwork>().is_some();
    let headers = response.headers_mut();
    let cache = if artwork {
        "private, max-age=3600"
    } else {
        "no-store"
    };
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    // Only the two authenticated dashboard components may be framed,
    // exclusively by this origin. They cannot contain any further frames.
    if read_only {
        headers.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        headers.insert("content-security-policy",HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'self'; form-action 'none'"));
    } else if controls {
        headers.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        headers.insert("content-security-policy",HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'self'; form-action 'self'"));
    } else {
        headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
        headers.insert("content-security-policy",HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; frame-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"));
    }
    // Chromium sends Origin: null on a form POST with no-referrer. Keep
    // same-site form origins verifiable without sending referrers off-site.
    headers.insert("referrer-policy", HeaderValue::from_static("same-origin"));
    if !artwork
        && !read_only
        && let Some(service) = service
    {
        headers.insert(
            "x-minecraft-core-csrf",
            HeaderValue::from_str(&service.token).expect("hex token"),
        );
    }
    response
}
fn error(code: StatusCode, message: &str) -> Response {
    (code, Json(json!({"success":false,"error":message}))).into_response()
}
async fn handle(
    State(service): State<Shared>,
    Extension(peer): Extension<SocketAddr>,
    request: Request,
) -> Response {
    if let Err(code) = service.authenticate(peer.ip(), request.headers()) {
        let mut response = error(
            code,
            if code == StatusCode::UNAUTHORIZED {
                "Authentication required"
            } else {
                "Too many sign-in attempts"
            },
        );
        if code == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"Core Launcher\", charset=\"UTF-8\""),
            );
        } else {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("900"));
        }
        return secure(response, None);
    }
    let result = dispatch(service.clone(), request).await;
    secure(result, Some(&service))
}

async fn dispatch(service: Shared, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let post = parts.method == Method::POST;
    if !post && parts.method != Method::GET {
        return error(StatusCode::METHOD_NOT_ALLOWED, "Use GET or POST");
    }
    let path = parts.uri.path().to_owned();
    let get = |key: &str| {
        parts
            .headers
            .get(key)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    if parts.headers.contains_key("origin")
        && !get("origin").eq_ignore_ascii_case(&format!("https://{}", get("host")))
    {
        return error(StatusCode::FORBIDDEN, "Invalid origin");
    }
    if get("sec-fetch-site") == "cross-site" {
        return error(StatusCode::FORBIDDEN, "Cross-site requests are disabled");
    }
    if !post {
        let image: Option<&'static [u8]> = match path.as_str() {
            "/ui/art/alpenglow.png" => Some(include_bytes!("../assets/alpenglow.png")),
            "/ui/art/lucide.png" => Some(include_bytes!("../assets/lucide.png")),
            _ => None,
        };
        if let Some(bytes) = image {
            let mut response = ([(header::CONTENT_TYPE, "image/png")], bytes).into_response();
            response.extensions_mut().insert(PanelArtwork);
            return response;
        }
    }
    let mut data = parameters(parts.uri.query().unwrap_or("").as_bytes());
    if post {
        let Ok(body) = to_bytes(body, 2 << 20).await else {
            return error(StatusCode::PAYLOAD_TOO_LARGE, "Request too large");
        };
        let payload = if path == "/control"
            && get("content-type").starts_with("application/x-www-form-urlencoded")
        {
            parameters(&body)
        } else if get("content-type").starts_with("application/json") {
            match serde_json::from_slice::<Value>(&body) {
                Ok(v) if v.is_object() => v,
                _ => return error(StatusCode::BAD_REQUEST, "Expected a JSON object"),
            }
        } else {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Use a form or JSON");
        };
        let csrf = if path == "/control" {
            payload["csrf"].as_str().unwrap_or_default()
        } else {
            get("x-minecraft-core-csrf")
        };
        if !bool::from(service.token.as_bytes().ct_eq(csrf.as_bytes())) {
            return error(
                StatusCode::FORBIDDEN,
                "Refresh the control panel and try again",
            );
        }
        data = payload;
    }
    if path == "/api/events" && !post {
        return api::events(service);
    }
    tokio::task::spawn_blocking(move || {
        let is_page = matches!(
            path.as_str(),
            "/" | "/ui" | "/ui/" | "/control" | "/ui/live" | "/ui/game"
        );
        let result = if is_page {
            view::serve(&service, &data, post, &path)
        } else {
            api::serve(&service, &path, &data, post)
        };
        match result {
            Ok(response) => response,
            Err(e) if is_page => view::failure(&format!("{e:#}")),
            Err(e) => error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
        }
    })
    .await
    .unwrap_or_else(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Panel request failed"))
}
