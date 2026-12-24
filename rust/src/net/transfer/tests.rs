//! Local fixture deliberately stalls before headers or part way through a
//! response. No third-party server or generous request timeout is required.
use super::*;
use anyhow::Result;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn stalled(body: bool) -> Result<()> {
    crate::net::tls_provider();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let (stop, shutdown) = mpsc::channel();
    let (ready, seen) = mpsc::channel();
    let server = thread::spawn(move || -> Result<()> {
        let (mut socket, _) = listener.accept()?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        assert_ne!(socket.read(&mut [0; 1024])?, 0);
        if body {
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n\r\nfirst bytes")?;
        }
        ready.send(())?;
        let _ = shutdown.recv_timeout(Duration::from_secs(3));
        Ok(())
    });
    let job = Job::default();
    let other = job.clone();
    let worker = thread::spawn(move || -> Result<()> {
        let client = reqwest::Client::builder().no_proxy().build()?;
        let request = client.get(format!("http://{addr}/stalled"));
        let mut transfer = send(request, &other)?;
        let mut result = vec![];
        transfer.read_to_end(&mut result)?;
        Ok(())
    });
    seen.recv_timeout(Duration::from_secs(6))?;
    thread::sleep(Duration::from_millis(100));
    let start = Instant::now();
    job.cancel();
    let err = worker
        .join()
        .unwrap()
        .expect_err("stalled transfer must be cancelled");
    let elapsed = start.elapsed();
    let _ = stop.send(());
    server.join().unwrap()?;
    assert!(elapsed < Duration::from_secs(1), "Cancel took {elapsed:?}");
    assert!(
        format!("{err:#}").to_lowercase().contains("cancel"),
        "{err:#}"
    );
    Ok(())
}

#[test]
fn source_labels_follow_cdn_domains_without_disclosing_urls() {
    for (host, name) in [
        ("release-assets.githubusercontent.com", "GitHub"),
        ("cdn.modrinth.com", "Modrinth"),
        ("resources.download.minecraft.net", "Mojang"),
        ("badmodrinth.com", "External host"),
        ("cdn.modrinth.com.evil.invalid", "External host"),
        ("127.0.0.1", "External host"),
    ] {
        assert_eq!(super::provider(host), name);
    }
}
#[test]
fn cancellation_interrupts_response_header_wait() -> Result<()> {
    stalled(false)
}
#[test]
fn cancellation_interrupts_stalled_file_body() -> Result<()> {
    stalled(true)
}

#[test]
fn a_partial_download_reports_bytes_and_dropping_it_releases_the_remaining_size() -> Result<()> {
    crate::net::tls_provider();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let server = thread::spawn(move || -> Result<()> {
        let (mut stream, _) = listener.accept()?;
        assert!(stream.read(&mut [0; 1024])? > 0);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n01234567890123456789")?;
        Ok(())
    });
    let job = Job::observed();
    let mut download = send(
        reqwest::Client::builder()
            .no_proxy()
            .build()?
            .get(format!("http://{addr}/fixture")),
        &job,
    )?;
    let mut buf = [0; 8];
    download.read_exact(&mut buf)?;
    let stats = job.traffic();
    assert_eq!(stats.received, 8);
    assert_eq!(stats.remaining, 12);
    assert_eq!(stats.active, 1);
    drop(download);
    assert_eq!(job.traffic().remaining, 0);
    assert_eq!(job.traffic().active, 0);
    server.join().unwrap()?;
    Ok(())
}

#[test]
fn metadata_preserves_status_and_retry_after_without_reading_error_bodies() -> Result<()> {
    crate::net::tls_provider();
    let server = TcpListener::bind("127.0.0.1:0")?;
    let addr = server.local_addr()?;
    let handle = thread::spawn(move || -> Result<()> {
        let (mut socket, _) = server.accept()?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        assert_ne!(socket.read(&mut [0; 1024])?, 0);
        socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 17\r\nContent-Length: 15\r\n\r\nnon-public info")?;
        Ok(())
    });
    let request = reqwest::Client::builder()
        .no_proxy()
        .build()?
        .get(format!("http://{addr}/query"));
    let reply = send(request, &Job::default())?;
    let error = crate::net::read_transfer(reply, 500).unwrap_err();
    let cause = error.downcast_ref::<crate::net::ProviderStatus>().unwrap();
    assert_eq!(cause.code.as_u16(), 429);
    assert_eq!(cause.retry_after, Some(Duration::from_secs(17)));
    assert!(!error.to_string().contains("non-public"));
    handle.join().unwrap()?;
    Ok(())
}

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnew";
const PARTIAL: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nold";
const RESET: &[u8] = b"";

/// An empty response means a hard connection reset before the headers.
fn run_script<T>(
    replies: &[&[u8]],
    request: impl FnOnce(&reqwest::Client, reqwest::Url) -> Result<T>,
) -> Result<(usize, Result<T>)> {
    crate::net::tls_provider();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let client = reqwest::Client::builder().no_proxy().build()?;
    let url = reqwest::Url::parse(&format!("http://{addr}/metadata?private=fixture"))?;
    let (done, stop) = mpsc::channel();
    thread::scope(|scope| {
        let server = scope.spawn(move || -> Result<usize> {
            let started = Instant::now();
            let mut count = 0;
            while count < replies.len() && started.elapsed() < Duration::from_secs(8) {
                let (mut socket, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        match stop.recv_timeout(Duration::from_millis(5)) {
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            _ => break,
                        }
                    }
                    Err(error) => return Err(error.into()),
                };
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                assert_ne!(socket.read(&mut [0; 4096])?, 0);
                let bytes = replies[count];
                if bytes.is_empty() {
                    socket2::SockRef::from(&socket).set_linger(Some(Duration::ZERO))?;
                } else {
                    socket.write_all(bytes)?;
                }
                count += 1;
            }
            Ok(count)
        });
        let result = request(&client, url);
        let _ = done.send(());
        Ok((server.join().unwrap()?, result))
    })
}

fn metadata_script(replies: &[&[u8]], limit: u64, job: &Job) -> Result<(usize, Result<Vec<u8>>)> {
    run_script(replies, |client, url| metadata(client, url, limit, job))
}

#[test]
fn an_interrupted_file_is_restarted_and_only_published_after_verification() -> Result<()> {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir()?;
    let path = root.path().join("asset.jar");
    std::fs::write(&path, "existing")?;
    let job = Job::observed();
    let artifact = crate::net::Artifact {
        size: Some(3),
        sha256: Some(hex::encode(Sha256::digest(b"new"))),
        ..Default::default()
    };
    let run = |client: &reqwest::Client, url| download(client, url, &artifact, &path, &job);
    let wrong = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad";
    let (count, result) = run_script(&[wrong, OK], run)?;
    assert!(result.unwrap_err().to_string().contains("checksum"));
    assert_eq!(count, 1);
    assert_eq!(std::fs::read(&path)?, b"existing");
    let (count, result) = run_script(&[PARTIAL, PARTIAL, PARTIAL, OK], run)?;
    assert!(result.is_err());
    assert_eq!(count, 3);
    assert_eq!(std::fs::read(&path)?, b"existing");
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    let (count, result) = run_script(&[PARTIAL, OK], run)?;
    result?;
    assert_eq!(count, 2);
    assert_eq!(std::fs::read(path)?, b"new");
    assert_eq!(job.traffic().remaining, 0);
    assert_eq!(job.traffic().active, 0);
    Ok(())
}

#[test]
fn interrupted_bodies_and_refused_files_are_identified_as_remote_failures() -> Result<()> {
    use crate::{control::Source, management::SharedDownload};
    let job = Job::observed();
    // A response stream wraps broken HTTP bodies in an I/O error too.
    let (_, partial) = run_script(&[PARTIAL], |client, url| {
        let input = from_server(client.get(url), &job)?;
        crate::archive::copy_bounded(input, io::sink(), 100, &job)
    })?;
    let error = SharedDownload(Source::Server).classify(partial.unwrap_err());
    assert_eq!(
        error.downcast_ref::<SharedDownload>().unwrap().0,
        Source::Server
    );
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("missing.jar");
    let refused = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
    let (attempts, result) = run_script(&[refused, OK], |client, url| {
        download(client, url, &crate::net::Artifact::default(), &file, &job)
    })?;
    assert_eq!(attempts, 1);
    let error = SharedDownload(Source::Modrinth).classify(result.unwrap_err());
    assert_eq!(
        error.downcast_ref::<SharedDownload>().unwrap().0,
        Source::Modrinth
    );
    assert!(!format!("{error:#}").contains("private=fixture"));
    assert!(!file.exists());
    Ok(())
}

#[test]
fn metadata_restarts_a_reset_and_a_truncated_body_without_mixing_bytes() -> Result<()> {
    let job = Job::observed();
    let (attempts, data) = metadata_script(&[RESET, PARTIAL, OK], 64, &job)?;
    assert_eq!(data?, b"new");
    assert_eq!(attempts, 3);
    assert_eq!(job.traffic().active, 0);
    assert_eq!(job.traffic().remaining, 0);
    Ok(())
}

#[test]
fn metadata_stops_after_three_interrupted_transfers() -> Result<()> {
    let (attempts, result) = metadata_script(&[PARTIAL, RESET, RESET, OK], 64, &Job::default())?;
    let error = result.unwrap_err();
    assert_eq!(attempts, 3, "{error:#}");
    assert!(!format!("{error:#}").contains("private=fixture"));
    Ok(())
}

#[test]
fn metadata_does_not_repeat_provider_refusals_or_oversized_responses() -> Result<()> {
    let refused = b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 17\r\nContent-Length: 0\r\n\r\n";
    let (attempts, result) = metadata_script(&[refused, OK], 64, &Job::default())?;
    assert_eq!(attempts, 1);
    let error = result.unwrap_err();
    let cause = error.downcast_ref::<crate::net::ProviderStatus>().unwrap();
    assert_eq!(cause.retry_after, Some(Duration::from_secs(17)));
    let (attempts, result) = metadata_script(&[PARTIAL, OK], 5, &Job::default())?;
    assert_eq!(attempts, 1);
    assert!(result.unwrap_err().to_string().contains("too large"));
    Ok(())
}

#[test]
fn cancellation_interrupts_the_wait_for_a_metadata_retry() -> Result<()> {
    let job = Job::default();
    let other = job.clone();
    let retry = thread::spawn(move || pause(&other, Duration::from_secs(4)));
    thread::sleep(Duration::from_millis(50));
    let start = Instant::now();
    job.cancel();
    let error = retry.join().unwrap().unwrap_err();
    assert!(error.to_string().contains("cancelled"));
    assert!(start.elapsed() < Duration::from_secs(1));
    Ok(())
}

#[test]
fn downloads_do_not_retry_during_a_provider_cooldown() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("demo.bin");
    let refused=b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 75\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (attempts, result) = run_script(&[refused, OK], |client, url| {
        download(
            client,
            url,
            &crate::net::Artifact::default(),
            &path,
            &Job::default(),
        )
    })?;
    assert_eq!(attempts, 1);
    assert_eq!(
        result
            .unwrap_err()
            .downcast_ref::<crate::net::ProviderStatus>()
            .unwrap()
            .retry_after,
        Some(Duration::from_secs(75))
    );
    assert!(!path.exists());
    Ok(())
}
