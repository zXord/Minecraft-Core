//! Loopback HTTPS fixture for the installed channel. No DNS changes, external
//! requests, on-disk keys, installer execution, or global trust settings.
use super::*;
use crate::update;
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use serde_json::json;
use std::{io::BufRead, net::TcpListener, sync::Arc, thread, time::Instant};

#[test]
fn distribution_checks_github_and_rechecks_download_after_restart() -> Result<()> {
    exercise_update(b"not executable, fixture bytes")
}

#[test]
#[ignore = "Requires the verified, staged Windows installer"]
fn distribution_transfers_staged_installer() -> Result<()> {
    let path = std::env::var_os("MC_QA_RELEASE_FILE").context("Missing staged installer")?;
    let path = Path::new(&path);
    let expected = format!("Core-Launcher-Setup-{}.exe", env!("CARGO_PKG_VERSION"));
    ensure!(path.file_name().and_then(|s| s.to_str()) == Some(expected.as_str()));
    ensure!(path.metadata()?.len() <= 300 << 20);
    let payload = fs::read(path)?;
    ensure!(payload.starts_with(b"MZ"));
    println!("Testing {} bytes of {expected}", payload.len());
    // Only the loopback feed's version is advanced so the running build can
    // see its own exact installer as a future update. Never execute it.
    exercise_update(&payload)
}

fn exercise_update(payload: &[u8]) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = Root::open(folder.path())?;
    let mut web = Web::new(&root)?;
    let hosts = [
        "api.github.com",
        "github.com",
        "release-assets.githubusercontent.com",
    ];
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let key = rcgen::generate_simple_self_signed(hosts.map(String::from).to_vec())?;
    let mut builder = Web::client_builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(key.cert.der())?);
    for name in hosts {
        builder = builder.resolve(name, addr);
    }
    web.client = builder.build()?;
    let config = Arc::new(
        ServerConfig::builder_with_provider(tls_provider())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![key.cert.der().clone()],
                PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
            )?,
    );
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
    let next = format!("{}.{}.{}", current.major, current.minor, current.patch + 1);
    let file = format!("Core-Launcher-Setup-{next}.exe");
    let path = root.child(&format!("updates/{file}"))?;
    let download = format!("/zXord/Minecraft-Core/releases/download/v{next}/{file}");
    let api = "/repos/zXord/Minecraft-Core/releases?per_page=100";
    let digest = hex::encode(Sha256::digest(payload));
    let response = serde_json::to_vec(&json!([{
        "tag_name": format!("v{next}"),"draft":false,"prerelease":false,
        "assets":[{"name":"latest.yml"},{"name":file,"state":"uploaded","size":payload.len(),
            "digest":format!("sha256:{digest}"),"browser_download_url":format!("https://github.com{download}")}]
    }]))?;
    let calls = [api, &download, "/asset", api, api, &download, "/changed"];
    thread::scope(|scope| -> Result<()> {
        let server = scope.spawn(|| -> Result<()> {
            let until = Instant::now() + Duration::from_secs(55);
            for expected in calls {
                let socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => return Err(e.into()),
                    }
                };
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                socket.set_write_timeout(Some(Duration::from_secs(15)))?;
                let mut stream = StreamOwned::new(ServerConnection::new(config.clone())?, socket);
                let mut reader = io::BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line)?;
                assert_eq!(line.trim(), format!("GET {expected} HTTP/1.1"));
                loop {
                    line.clear();
                    if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                        break;
                    }
                }
                if expected == download {
                    let end = if path.exists() { "changed" } else { "asset" };
                    write!(stream, "HTTP/1.1 302 Found\r\nLocation: https://release-assets.githubusercontent.com/{end}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")?;
                } else {
                    let bytes = if expected == api { &response[..] } else { payload };
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len())?;
                    if expected == "/changed" {
                        stream.write_all(&[bytes[0] ^ 1])?;
                        stream.write_all(&bytes[1..])?;
                    } else {
                        stream.write_all(bytes)?;
                    }
                }
                stream.flush()?;
            }
            Ok(())
        });
        let job = Job::observed();
        let release = update::check(&web, None)?.context("Missing test update")?;
        assert_eq!(release.version(), next);
        release.download(&root, &web, &job)?;
        assert_eq!(fs::read(&path)?, payload);
        assert!(update::staged(&root, &web, &next, &job)?.is_some());
        fs::write(&path, b"changed after exit")?;
        assert!(update::staged(&root, &web, &next, &job)?.is_none());
        web.clear_cache()?;
        assert!(release.download(&root, &web, &job).is_err());
        assert!(!release.verified(&root, &job)?);
        assert!(!web.cache.child(&digest)?.exists());
        server.join().unwrap()?;
        Ok(())
    })
}
