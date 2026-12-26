//! The invite pins the exact server certificate. All TLS handshake signatures
//! are verified by rustls. The client never follows redirects with credentials.
use crate::{
    auth::{protect, unprotect},
    storage::{Root, read_json, write_json},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use reqwest::blocking::Client;
use rustls::{
    DigitallySignedStruct, Error, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    net::{SocketAddr, TcpListener},
    sync::Arc,
    thread,
    time::Duration,
};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

#[cfg(all(windows, test))]
mod tests;

pub fn token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

#[derive(Serialize, Deserialize)]
struct Stored {
    cert: String,
    key: String,
    invite: String,
}

pub struct Identity {
    pub secret: String,
    pub pin: String,
    pub config: Arc<rustls::ServerConfig>,
}
impl Identity {
    pub fn exists(profile: &Root, id: &str) -> Result<bool> {
        let hash = hex::encode(Sha256::digest(id.as_bytes()));
        Ok(profile
            .child(&format!("identities/{hash}.json"))?
            .try_exists()?)
    }

    pub fn open(profile: &Root, id: &str, rotate: bool) -> Result<Self> {
        let dir = profile.dir("identities")?;
        let hash = hex::encode(Sha256::digest(id.as_bytes()));
        let _lock = dir.guard(&format!("{hash}.lock"))?;
        let path = dir.child(&format!("{hash}.json"))?;
        let mut stored: Stored = if path.try_exists()? {
            read_json(&path)?
        } else {
            let key = rcgen::generate_simple_self_signed(vec![
                "localhost".into(),
                "127.0.0.1".into(),
                "::1".into(),
            ])?;
            let stored = Stored {
                cert: STANDARD.encode(key.cert.der()),
                key: protect(&STANDARD.encode(key.signing_key.serialize_der()))?,
                invite: protect(&token())?,
            };
            write_json(&path, &stored)?;
            stored
        };
        if rotate {
            stored.invite = protect(&token())?;
            write_json(&path, &stored)?;
        }
        let secret = unprotect(&stored.invite)?;
        let der = STANDARD.decode(stored.cert)?;
        let pin = hex::encode(Sha256::digest(&der));
        let private = PrivatePkcs8KeyDer::from(STANDARD.decode(unprotect(&stored.key)?)?);
        let mut config = rustls::ServerConfig::builder_with_provider(crate::net::tls_provider())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(der)], private.into())?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            secret,
            pin,
            config: Arc::new(config),
        })
    }
}

#[derive(Debug)]
struct Pinned([u8; 32], Arc<crypto::CryptoProvider>);
impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        let actual: [u8; 32] = Sha256::digest(cert.as_ref()).into();
        if self.0 != actual {
            return Err(Error::General(
                "Invite certificate fingerprint mismatch".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls12_signature(msg, cert, dss, &self.1.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls13_signature(msg, cert, dss, &self.1.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

fn pinned(pin: &str) -> Result<rustls::ClientConfig> {
    let bytes: [u8; 32] = hex::decode(pin)?
        .try_into()
        .ok()
        .context("Invalid invite fingerprint")?;
    let builder = rustls::ClientConfig::builder_with_provider(crate::net::tls_provider())
        .with_safe_default_protocol_versions()?;
    let verifier = Pinned(bytes, builder.crypto_provider().clone());
    Ok(builder
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}
pub fn transfer_client(pin: &str) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .use_preconfigured_tls(pinned(pin)?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(45))
        // Reuse sockets in a download burst. Return idle host slots before
        // the next periodic client status check.
        .pool_idle_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .user_agent(crate::net::USER_AGENT)
        .build()?)
}
pub fn client(pin: &str) -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .use_preconfigured_tls(pinned(pin)?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .user_agent(crate::net::USER_AGENT)
        .build()?)
}

pub struct Listener {
    pub address: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

async fn serve_peer(
    acceptor: tokio_rustls::TlsAcceptor,
    socket: tokio::net::TcpStream,
    service: axum::Router,
    age: Duration,
) {
    let Ok(Ok(tls)) = timeout(Duration::from_secs(10), acceptor.accept(socket)).await else {
        return;
    };
    let builder = Builder::new(TokioExecutor::new());
    let connection = builder.serve_connection(TokioIo::new(tls), TowerToHyperService::new(service));
    tokio::pin!(connection);
    if timeout(age, &mut connection).await.is_err() {
        // Stop taking new requests, send a clean TLS close on idle sockets
        // and let a response already in flight finish within its own budget.
        connection.as_mut().graceful_shutdown();
        let _ = timeout(super::DOWNLOAD_TIMEOUT, connection).await;
    }
}

impl Listener {
    pub fn bind(
        address: SocketAddr,
        config: Arc<rustls::ServerConfig>,
        router: axum::Router,
    ) -> Result<Self> {
        // Keep the 15-minute hard cap, including a download that starts
        // immediately before we retire this pooled connection.
        let age = Duration::from_secs(900) - super::DOWNLOAD_TIMEOUT;
        Self::bind_for(address, config, router, age)
    }
    fn bind_for(
        address: SocketAddr,
        config: Arc<rustls::ServerConfig>,
        router: axum::Router,
        age: Duration,
    ) -> Result<Self> {
        ensure!(!address.ip().is_multicast(), "Invalid listen address");
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .max_blocking_threads(8)
            .build()?;
        let (shutdown, mut signal) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("Minecraft HTTPS".into())
            .spawn(move || {
                rt.block_on(async move {
                    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                        return;
                    };
                    let acceptor = tokio_rustls::TlsAcceptor::from(config);
                    let permits = Arc::new(tokio::sync::Semaphore::new(64));
                    loop {
                        let accepted = tokio::select! {
                            _ = &mut signal => break,
                            accepted = listener.accept() => accepted,
                        };
                        let Ok((socket, peer)) = accepted else { break };
                        let Ok(permit) = permits.clone().try_acquire_owned() else {
                            continue;
                        };
                        let tls = acceptor.clone();
                        let service = router.clone().layer(axum::Extension(peer));
                        tokio::spawn(async move {
                            let _permit = permit;
                            serve_peer(tls, socket, service, age).await;
                        });
                    }
                });
                rt.shutdown_timeout(Duration::from_secs(2));
            })?;
        Ok(Self {
            address,
            shutdown: Some(shutdown),
            worker: Some(worker),
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(signal) = self.shutdown.take() {
            let _ = signal.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(all(windows, test))]
#[test]
fn retiring_a_connection_finishes_its_response_then_accepts_the_next_check() -> Result<()> {
    use axum::{Extension, Router, routing::get};
    let tmp = tempfile::tempdir()?;
    let identity = Identity::open(&Root::open(tmp.path())?, "local", false)?;
    let router = Router::new()
        .route(
            "/active",
            get(|Extension(addr): Extension<SocketAddr>| async move {
                tokio::time::sleep(Duration::from_millis(850)).await;
                addr.to_string()
            }),
        )
        .route(
            "/status",
            get(|Extension(addr): Extension<SocketAddr>| async move { addr.to_string() }),
        );
    let server = Listener::bind_for(
        "127.0.0.1:0".parse()?,
        identity.config,
        router,
        Duration::from_millis(450),
    )?;
    let web = client(&identity.pin)?;
    let call = |path: &str| -> Result<SocketAddr> {
        let response = web
            .get(format!("https://{}/{path}", server.address))
            .timeout(Duration::from_secs(5))
            .send()?
            .error_for_status()?;
        Ok(response.text()?.parse()?)
    };
    let first = call("active")?;
    let next = call("status")?;
    assert_ne!(first, next, "the old connection should have drained");
    thread::sleep(Duration::from_millis(800));
    assert_ne!(
        call("status")?,
        next,
        "an idle connection should retire too"
    );
    Ok(())
}
