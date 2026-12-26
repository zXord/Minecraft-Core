//! Opt-in end-to-end measurement with a read-only source. No server lock,
//! backup directory, metadata sidecar or launcher profile is created.
use super::*;
use std::{io::Seek, time::Instant};

// Run alone. Windows reports application read bytes for the entire process,
// including reads served from the file cache. The old transaction reread each
// archive during staging, preflight, commit, after the rename and at cleanup.
#[cfg(windows)]
#[test]
#[ignore = "Isolated Windows process I/O measurement. Use --test-threads=1"]
fn cleanup_reads_metadata_instead_of_streaming_legacy_archives() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let backups = root.dir("backups")?;
    fs::write(backups.child("keep.zip")?, b"manual")?;
    let size = if cfg!(debug_assertions) {
        16 << 20
    } else {
        256 << 20
    };
    let mut worst = 0;
    for round in 1..=3 {
        let old = backups.child("old.zip")?;
        let meta = backups.child("old.json")?;
        fs::File::create_new(&old)?.set_len(size)?;
        fs::write(
            &meta,
            br#"{"trigger":"auto","type":"world","automated":true}"#,
        )?;
        let inventory = list(&root)?;
        let before = crate::test_io_counters()?.ReadTransferCount;
        let start = Instant::now();
        prune(&root, &inventory, &["old.zip".to_string()], &Job::default())?;
        let elapsed = start.elapsed();
        let read = crate::test_io_counters()?.ReadTransferCount - before;
        println!(
            "PRUNE round={round} zip_bytes={size} read_bytes={read} elapsed_ms={:.3}",
            elapsed.as_secs_f64() * 1000.
        );
        worst = worst.max(read);
        assert!(!old.exists() && !meta.exists());
        assert_eq!(fs::read(backups.child("keep.zip")?)?, b"manual");
        assert_eq!(storage_saved(&root)?, size * round);
        assert!(!transaction::needs_recovery(&root)?);
    }
    assert!(worst < 1 << 20, "Cleaning one archive read {worst} bytes");
    Ok(())
}

#[test]
#[ignore = "Creates an isolated 96 MiB world with compressible and precompressed blocks"]
fn measure_world_creation_and_round_trip() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let region = root.dir("world/region")?;
    let mut chunk = vec![0; 2 << 20];
    let mut state = 310979u64;
    for n in 0..48 {
        for sector in chunk[8192..].chunks_mut(8192) {
            for byte in &mut sector[..6144] {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *byte = state as u8;
            }
        }
        fs::write(region.child(&format!("r.{n}.0.mca"))?, &chunk)?;
    }
    let job = Job::default();
    let sources = backup_files(&root, Scope::World, &job)?;
    for round in 1..=3 {
        let start = Instant::now();
        let backup = create(&root, Scope::World, "auto", &job)?;
        let elapsed = start.elapsed();
        let mut file = fs::File::open(root.child(&paths(&backup.name)?.0)?)?;
        assert_eq!(sources.verify_archive(&mut file, &job)?, 96 << 20);
        println!(
            "CREATE round={round} input_mib=96 zip_bytes={} elapsed_ms={:.3} contents=verified",
            backup.size,
            elapsed.as_secs_f64() * 1000.
        );
    }
    Ok(())
}

#[test]
#[ignore = "Reads MC_QA_BACKUP_SOURCE and writes one auto-removed ZIP in MC_QA_BACKUP_SCRATCH"]
fn measure_full_backup_and_compare_every_entry() -> Result<()> {
    let root = Root::open(Path::new(&std::env::var("MC_QA_BACKUP_SOURCE")?))?;
    let scratch = Root::open(Path::new(&std::env::var("MC_QA_BACKUP_SCRATCH")?))?;
    ensure!(
        !crate::storage::overlaps(root.path(), scratch.path()),
        "Use independent folders"
    );
    ensure!(
        fs::read_dir(scratch.path())?.next().is_none(),
        "Use an empty scratch folder"
    );
    let job = Job::default();
    let start = Instant::now();
    let files = backup_files(&root, Scope::Full, &job)?;
    let scanned = start.elapsed();
    println!(
        "SCAN files={} seconds={:.3}",
        files.len(),
        scanned.as_secs_f64()
    );
    let mut temp = tempfile::tempfile_in(scratch.path())?;
    let write = Instant::now();
    std::thread::scope(|scope| -> Result<()> {
        let (sentinel, rx) = std::sync::mpsc::channel::<()>();
        let progress = &job;
        scope.spawn(move || {
            while matches!(
                rx.recv_timeout(std::time::Duration::from_millis(500)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                let p = progress.progress();
                if p.total > 0 {
                    println!(
                        "WRITE elapsed={:.3} bytes={} total={}",
                        write.elapsed().as_secs_f64(),
                        p.completed,
                        p.total
                    );
                }
            }
        });
        let result = files.write(&mut temp, 1, &job, false);
        drop(sentinel);
        result
    })?;
    temp.sync_all()?;
    let done = write.elapsed();
    let seal = Instant::now();
    let digest = archive_digest(&mut temp, &job)?;
    let verification = seal.elapsed();
    let elapsed = start.elapsed();
    let size = temp.metadata()?.len();
    println!(
        "BACKUP scan={:.3} write={:.3} checksum={:.3} total={:.3} zip_bytes={size}",
        scanned.as_secs_f64(),
        done.as_secs_f64(),
        verification.as_secs_f64(),
        elapsed.as_secs_f64()
    );
    let check = Instant::now();
    let bytes = files.verify_archive(&mut temp, &job)?;
    temp.rewind()?;
    ensure!(
        archive_digest(&mut temp, &job)? == digest,
        "Archive digest changed"
    );
    drop(temp);
    ensure!(
        fs::read_dir(scratch.path())?.next().is_none(),
        "The test ZIP was not removed"
    );
    println!(
        "CHECK files={} bytes={} seconds={:.3} CRC and SHA-256 agree, scratch empty",
        files.len(),
        bytes,
        check.elapsed().as_secs_f64()
    );
    Ok(())
}
