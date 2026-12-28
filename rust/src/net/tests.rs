use super::*;
use crate::job::downloads::{Origin, Tracker};

#[test]
fn provider_fragments_share_one_write_per_block_and_never_overread_a_size_limit() -> Result<()> {
    struct Source(usize);
    impl Read for Source {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(4096).min(self.0);
            self.0 -= n;
            buf[..n].fill(9);
            Ok(n)
        }
    }
    #[derive(Default)]
    struct Sink(Vec<usize>);
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            assert!(buf.iter().all(|v| *v == 9));
            self.0.push(buf.len());
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let job = Job::observed();
    let n = 2 * (128 << 10) + 17;
    let mut spec = Artifact {
        sha256: Some(hex::encode(Sha256::digest(vec![9; n]))),
        size: Some(n as u64),
        ..Default::default()
    };
    for size in [Some(n as u64), None] {
        spec.size = size;
        let mut sink = Sink::default();
        assert!(spec.stream(Source(n), &mut sink, &job)?);
        assert_eq!(sink.0, [128 << 10, 128 << 10, 17]);
        assert!(!spec.stream(Source(n - 1), io::sink(), &job)?);
    }
    let mut excess = Source(8192);
    spec.size = Some(7);
    assert!(!spec.stream(&mut excess, io::sink(), &job)?);
    assert_eq!(excess.0, 8192 - 8);
    Ok(())
}

#[test]
#[ignore = "Local cache benchmark. CORE_REVIEW_LENGTHS is a JSON array of byte counts only."]
fn timed_batch_from_verified_local_cache() -> Result<()> {
    let raw =
        fs::read(std::env::var_os("CORE_REVIEW_LENGTHS").context("Missing length distribution")?)?;
    let sizes: Vec<usize> = serde_json::from_slice(&raw)?;
    ensure!(sizes.len() <= 10_000 && sizes.iter().all(|v| (8..=64 << 20).contains(v)));
    ensure!(sizes.iter().sum::<usize>() <= 2 << 30);
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let web = Web::new(&root)?;
    let mut files = Vec::new();
    for (i, size) in sizes.iter().enumerate() {
        let mut synthetic = vec![i as u8; *size];
        synthetic[..8].copy_from_slice(&(i as u64).to_le_bytes());
        let hash = hex::encode(Sha1::digest(&synthetic));
        fs::write(web.cache.child(&hash)?, &synthetic)?;
        let key = format!("{}/{hash}", &hash[..2]);
        files.push((
            format!("assets/objects/{key}"),
            Artifact {
                urls: vec![format!("https://resources.download.minecraft.net/{key}")],
                size: Some(*size as u64),
                sha1: Some(hash),
                ..Default::default()
            },
        ));
    }
    for pass in 0..3 {
        let dest = root.dir(&format!("dest-{pass}"))?;
        let job = Job::observed();
        let start = std::time::Instant::now();
        web.download_many(&dest, &files, &job)?;
        let copy = start.elapsed();
        assert_eq!(job.traffic().received, 0);
        let start = std::time::Instant::now();
        web.download_many(&dest, &files, &job)?;
        let verify = start.elapsed();
        assert_eq!(job.traffic().received, 0);
        eprintln!(
            "Pass {} / {} objects, {} bytes / copy {copy:?}, recheck {verify:?}",
            pass + 1,
            files.len(),
            sizes.iter().sum::<usize>()
        );
        for (name, artifact) in &files {
            assert!(artifact.matches(&dest.child(name)?)?);
        }
    }
    Ok(())
}

#[cfg(all(windows, feature = "distribution", not(debug_assertions)))]
mod updates;

#[test]
fn queued_github_files_are_not_reported_as_modrinth() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let web = Web::new(&root)?;
    let tracker = Tracker::default();
    let mut job = Job::observed();
    job.watch_downloads(tracker.clone());
    // Block preparation before any HTTP request. Origin is available even while queued.
    fs::write(root.child("blocked")?, "file")?;
    let files = [(
        "blocked/pack.zip".into(),
        Artifact::new("https://github.com/owner/pack"),
    )];
    assert!(web.download_many(&root, &files, &job).is_err());
    let rows = tracker.entries();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].origin, Origin::Provider("GitHub"));
    Ok(())
}

#[test]
fn duplicate_destination_requires_all_checksums_and_length_to_agree() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let web = Web::new(&root)?;
    let job = Job::observed();
    let path = root.child("one.jar")?;
    fs::write(&path, b"abc")?;
    let original = Artifact {
        sha512: Some(hex::encode(Sha512::digest(b"abc"))),
        sha1: Some(hex::encode(Sha1::digest(b"abc"))),
        size: Some(3),
        ..Default::default()
    };
    let run = |second: Artifact| {
        web.download_many(
            &root,
            &[
                ("one.jar".into(), original.clone()),
                ("ONE.jar".into(), second),
            ],
            &job,
        )
    };
    run(original.clone())?;
    assert!(
        run(Artifact {
            size: Some(4),
            ..original.clone()
        })
        .is_err()
    );
    assert!(
        run(Artifact {
            sha1: Some(hex::encode(Sha1::digest(b"bad"))),
            ..original.clone()
        })
        .is_err()
    );
    assert_eq!(fs::read(path)?, b"abc");
    Ok(())
}

#[test]
fn cache_copy_checks_bytes_and_keeps_the_old_file_on_failure() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let web = Web::new(&root)?;
    let job = Job::observed();
    let path = root.child("a.jar")?;
    fs::write(&path, b"old")?;
    let hash = hex::encode(Sha256::digest(b"new"));
    let cached = web.cache.child(&hash)?;
    let asset = Artifact {
        sha256: Some(hash),
        size: Some(3),
        ..Default::default()
    };
    for invalid in [&b"bad"[..], b"x", b"longer"] {
        fs::write(&cached, invalid)?;
        assert!(web.fetch(&asset, &path, &job).is_err());
        assert_eq!(fs::read(&path)?, b"old");
    }
    fs::write(&cached, b"new")?;
    web.fetch(&asset, &path, &job)?;
    assert_eq!(fs::read(&path)?, b"new");
    assert_eq!(job.traffic().received, 0);
    Ok(())
}

#[test]
fn concurrent_destinations_wait_for_one_verified_cache_entry() -> Result<()> {
    use std::sync::mpsc;
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let web = Web::new(&root)?;
    let job = Job::observed();
    let hash = hex::encode(Sha1::digest(b"icon"));
    let cached = web.cache.child(&hash)?;
    let icon = Artifact {
        sha1: Some(hash.to_ascii_uppercase()),
        size: Some(4),
        ..Default::default()
    };
    // Simulate the first worker still downloading. Other jobs have no URL
    // and can succeed only by waiting for the new cache entry.
    let writer = cache::Slot::acquire(&cached, &job)?;
    let files = (0..12)
        .map(|i| (format!("icons/{i}.png"), icon.clone()))
        .collect::<Vec<_>>();
    let (send, recv) = mpsc::channel();
    std::thread::scope(|s| -> Result<()> {
        s.spawn(|| send.send(web.download_many(&root, &files, &job)).unwrap());
        assert!(matches!(
            recv.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        icon.store(&b"icon"[..], &cached, &job)?;
        drop(writer);
        recv.recv_timeout(Duration::from_secs(5))??;
        Ok(())
    })?;
    assert_eq!(job.traffic().received, 0);
    for (name, _) in files {
        assert_eq!(fs::read(root.child(&name)?)?, b"icon");
    }
    Ok(())
}

#[test]
fn cancelling_a_waiter_leaves_the_producer_and_other_cache_entries_alone() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cached = temp.path().join("shared");
    let producer = Job::default();
    let writer = cache::Slot::acquire(&cached, &producer)?;
    let waiter = Job::default();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| -> Result<()> {
        s.spawn(|| {
            tx.send(cache::Slot::acquire(&cached, &waiter).err())
                .unwrap();
        });
        waiter.cancel();
        let error = rx.recv_timeout(Duration::from_secs(2));
        drop(writer);
        assert_eq!(error?.unwrap().to_string(), "Operation cancelled");
        Ok(())
    })?;
    producer.check()?;
    let _first = cache::Slot::acquire(&cached, &producer)?;
    let other = temp.path().join("independent");
    let _second = cache::Slot::acquire(&other, &producer)?;
    Ok(())
}

#[test]
fn only_large_batches_of_minecraft_asset_objects_get_more_connections() {
    let hash = "01".repeat(20);
    let url = format!("https://resources.download.minecraft.net/01/{hash}");
    let object = Artifact {
        urls: vec![url.clone()],
        sha1: Some(hash.clone()),
        ..Default::default()
    };
    let name = format!("assets/objects/01/{hash}");
    let work = vec![(&name, &object); 3890];
    assert_eq!(download_workers(&work), 32);
    assert_eq!(download_workers(&work[..2048]), 32);
    assert_eq!(download_workers(&work[..2047]), 16);
    assert_eq!(download_workers(&work[..512]), 16);
    assert_eq!(download_workers(&work[..511]), 8);
    assert_eq!(download_workers(&work[..30]), 8);
    assert_eq!(download_workers(&work[..2]), 2);
    for other in [
        Artifact::new("https://cdn.modrinth.com/something"),
        Artifact::new(&url),
        Artifact {
            urls: vec![url.clone(), "https://github.com/file".into()],
            ..object.clone()
        },
        Artifact {
            urls: vec![url.replace(".net/", ".net.example/")],
            ..object.clone()
        },
    ] {
        let mut files = work.clone();
        files.push((&name, &other));
        assert_eq!(download_workers(&files), 8);
    }
}
