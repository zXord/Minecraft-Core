//! Exercise the boundary between an idle keep-alive socket and a new GET.
use super::*;
use crate::management::{Invite, Session};
use rustls::{ServerConnection, StreamOwned};
use std::{
    io::{self, BufRead, Read, Write},
    sync::Mutex,
    time::Instant,
};

#[test]
#[ignore = "Process-wide Windows handle measurement. Run this loopback test alone."]
fn short_lived_client_checks_release_their_windows_handles() -> Result<()> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    fn handles() -> io::Result<u32> {
        let mut count = 0;
        // SAFETY: count lives throughout the call and we query only this process.
        if unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(count)
    }

    let folder = tempfile::tempdir()?;
    let root = Root::open(folder.path())?;
    let host = crate::management::Management::start(
        &root.dir("profile")?,
        &root.dir("host")?,
        "local",
        "127.0.0.1:0".parse()?,
    )?;
    let invite = host.invite("127.0.0.1")?;
    // Each check has its own short-lived worker and needs a new TLS connection.
    // Reusing a single worker or a warm socket hides the growth.
    let check = || -> Result<()> {
        let client = Session::register(&invite, "worker", "Reader")?;
        client.status()?;
        client.disconnect()?;
        Ok(())
    };
    let sample = |calls| -> Result<u32> {
        for _ in 0..calls {
            thread::scope(|scope| scope.spawn(check).join().unwrap())?;
        }
        thread::sleep(Duration::from_millis(300));
        Ok(handles()?)
    };
    let warm = sample(8)?;
    let end = sample(36)?;
    host.stop();
    println!("Windows handles after warmup: {warm}, after 36 fresh sessions: {end}");
    assert!(
        end <= warm + 16,
        "Handles kept growing from {warm} to {end}"
    );
    Ok(())
}

#[test]
fn only_an_interrupted_get_before_headers_can_reconnect_once() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let identity = Identity::open(&Root::open(tmp.path())?, "fixture", false)?;
    for (first, second, expected, count) in [
        ("idle", "ok", Some(200), 2),
        ("reset", "ok", Some(200), 2),
        ("idle", "idle", None, 2),
        ("denied", "ok", Some(403), 1),
        ("expired", "ok", Some(401), 1),
        ("busy", "ok", Some(503), 1),
        ("partial", "ok", None, 1),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let config = identity.config.clone();
        let client = Session {
            invite: Invite {
                host: "127.0.0.1".into(),
                port: addr.port(),
                secret: "fixture".into(),
                pin: identity.pin.clone(),
            },
            origin: format!("https://{addr}"),
            web: transfer_client(&identity.pin)?,
            client_id: "test".into(),
            name: "local".into(),
            token: Arc::new(Mutex::new(Some("test-session".into()))),
            saved: None,
            backup: None,
        };
        let (done, stop) = std::sync::mpsc::channel::<()>();
        let server = thread::spawn(move || -> Result<usize> {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut calls = 0;
            for reply in [first, second, "ok"] {
                let socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e)
                            if e.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =
                                stop.recv_timeout(Duration::from_millis(2))
                            {
                                return Ok(calls);
                            }
                        }
                        Err(error) => return Err(error.into()),
                    }
                };
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(Duration::from_secs(4)))?;
                socket.set_write_timeout(Some(Duration::from_secs(4)))?;
                let mut stream = StreamOwned::new(ServerConnection::new(config.clone())?, socket);
                let mut reader = io::BufReader::new(&mut stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    ensure!(
                        headers.len() < 4096 && reader.read_line(&mut headers)? > 0,
                        "Bad test request"
                    );
                }
                assert!(headers.starts_with("GET /api/server/status HTTP/1.1\r\n"));
                assert!(
                    headers
                        .to_lowercase()
                        .contains("x-session-token: test-session\r\n")
                );
                calls += 1;
                if reply == "reset" {
                    continue;
                }
                if reply != "idle" {
                    let status = match reply {
                        "denied" => "403 Forbidden",
                        "expired" => "401 Unauthorized",
                        "busy" => "503 Service Unavailable",
                        _ => "200 OK",
                    };
                    let len = if reply == "partial" { 8 } else { 2 };
                    write!(
                        stream,
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {len}\r\n\r\n{{}}"
                    )?;
                    stream.flush()?;
                }
                stream.conn.send_close_notify();
                stream.flush()?;
            }
            Ok(calls)
        });
        let result = client
            .get("/api/server/status", &crate::job::Job::observed())
            .and_then(|mut response| {
                let mut bytes = Vec::new();
                response.read_to_end(&mut bytes)?;
                Ok(response.status().as_u16())
            });
        drop(done);
        let calls = server.join().unwrap()?;
        assert_eq!(result.ok(), expected, "{first}, {second}, {calls} calls");
        assert_eq!(calls, count, "{first}, {second}");
    }
    Ok(())
}
