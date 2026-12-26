use anyhow::Result;
use minecraft_core::{
    backup::{self, Scope},
    job::Job,
    storage::{Root, read_json, sha256},
};
use std::{fs, io::Read};
use zip::{CompressionMethod, ZipArchive};

#[test]
#[cfg(windows)]
fn restoring_a_deep_world_keeps_windows_long_paths_intact() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let name = "nested".repeat(12);
    let parent = format!("world/{name}/{name}/{name}/{name}");
    let tree = root.path().join(&parent);
    fs::create_dir_all(&tree)?;
    let file = tree.join("region.bin");
    fs::write(&file, b"region")?;
    assert!(minecraft_core::storage::overlaps(root.path(), &file));
    let point = backup::create(&root, Scope::World, "manual", &Job::default())?;
    fs::remove_file(&file)?;
    backup::restore(&root, &point.name, Scope::World, &Job::default())?;
    assert_eq!(fs::read(&file)?, b"region");
    Ok(())
}

#[test]
fn restore_point_reports_the_scan_and_bytes_and_round_trips_precompressed_data() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let job = Job::observed();
    fs::write(root.child("server.properties")?, b"level-name=world\n")?;
    let world = root.dir("world")?;
    let region = world.dir("region")?.child("r.0.0.mca")?;
    let content = vec![13u8; 2_000_000];
    fs::write(&region, &content)?;
    let dir = root.dir("renderer")?.dir("nested")?;
    let tile = dir.child("tile.gz")?;
    let mut gzip = flate2::read::GzEncoder::new(content.as_slice(), flate2::Compression::fast());
    let mut expected = Vec::new();
    gzip.read_to_end(&mut expected)?;
    fs::write(&tile, &expected)?;
    fs::write(world.child("session.lock")?, b"")?;
    fs::write(root.dir("backups")?.child("stray.txt")?, b"do not include")?;
    let point = backup::create(&root, Scope::Full, "before-version-change", &job)?;
    let labels = job.take_steps();
    assert!(labels.iter().any(|s| s.contains("Scanning")), "{labels:?}");
    assert!(
        labels.iter().any(|s| s.contains("Creating restore point")),
        "{labels:?}"
    );
    let end = job.progress();
    assert!(end.total > 0 && end.completed == end.total, "{end:?}");
    let path = root.child(&format!("backups/{}", point.name))?;
    let meta: serde_json::Value = read_json(&path.with_extension("json"))?;
    assert_eq!(meta["sha256"], sha256(&path)?);
    {
        let mut zip = ZipArchive::new(fs::File::open(&path)?)?;
        assert_eq!(zip.len(), 3);
        assert_eq!(
            zip.by_name("renderer/nested/tile.gz")?.compression(),
            CompressionMethod::Stored
        );
        assert_eq!(
            zip.by_name("world/region/r.0.0.mca")?.compression(),
            CompressionMethod::Deflated
        );
    }
    fs::write(&region, b"later")?;
    fs::remove_file(&tile)?;
    backup::restore(&root, &point.name, Scope::Full, &Job::default())?;
    assert_eq!(fs::read(region)?, content);
    assert_eq!(fs::read(tile)?, expected);
    Ok(())
}

#[test]
fn archive_inventory_rejects_two_names_sharing_the_same_data() -> Result<()> {
    use std::io::Write;
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("overlap.zip");
    let mut archive = zip::ZipWriter::new(fs::File::create(&path)?);
    archive.start_file("first.txt", zip::write::SimpleFileOptions::default())?;
    archive.write_all(b"example")?;
    archive.shallow_copy_file("first.txt", "second.txt")?;
    archive.finish()?;
    let error = minecraft_core::archive::inspect(&path, &Job::default()).unwrap_err();
    assert!(error.to_string().contains("Overlapping"), "{error:#}");
    Ok(())
}

#[test]
fn hard_links_cannot_enter_a_backup_and_failure_never_publishes_a_zip() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::create(&temp.path().join("game"))?;
    let other = temp.path().join("outside");
    fs::write(&other, b"other")?;
    fs::hard_link(&other, root.dir("world")?.child("alias")?)?;
    assert!(backup::create(&root, Scope::World, "manual", &Job::default()).is_err());
    assert!(backup::list(&root)?.is_empty());
    let dir = root.child("backups")?;
    assert!(!dir.exists() || fs::read_dir(dir)?.next().is_none());
    Ok(())
}

#[test]
fn cancelling_a_backup_never_publishes_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let job = Job::default();
    fs::write(root.child("server.properties")?, b"level-name=world\n")?;
    let dir = root.dir("backups")?;
    assert!(job.request_cancel());
    let error = backup::create(&root, Scope::Full, "before-version-change", &job).unwrap_err();
    assert!(error.to_string().contains("cancelled"), "{error:#}");
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
#[ignore = "Downloads two Fabric runtimes. Needs a donor server with an already accepted EULA. Does not launch Minecraft."]
fn real_loader_update_and_rollback_with_a_full_restore_point() -> Result<()> {
    use minecraft_core::{
        install, mods::transition::Transition, net::Web, profile::Server, runtime::Runtime,
    };
    let temp = tempfile::tempdir()?;
    let lab = Root::open(temp.path())?;
    let donor = Root::open(std::path::Path::new(&std::env::var(
        "MC_QA_ACCEPTED_SERVER",
    )?))?;
    anyhow::ensure!(!minecraft_core::storage::overlaps(lab.path(), donor.path()));
    anyhow::ensure!(install::eula_accepted(&donor)?);
    let game = lab.dir("game")?;
    fs::copy(donor.child("eula.txt")?, game.child("eula.txt")?)?;
    let web = Web::new(&lab.dir("profile")?)?;
    let old = Runtime::new("26.1.2", "fabric", "0.19.3")?;
    let new = Runtime::new("26.1.2", "fabric", "0.20.1")?;
    let config = Server {
        network_access: "loopback".into(),
        ..Default::default()
    };
    let server = install::install_server(&game, &web, &config, &old, false, &Job::default())?;
    assert_eq!(
        install::verify_runtime(&game, &Job::default())?,
        Some(old.clone())
    );
    let level = game.dir("world")?.child("level.dat")?;
    let tile = game.dir("map")?.dir("example")?.child("tile.bin")?;
    fs::write(&level, b"World before update")?;
    fs::write(&tile, b"Map before update")?;
    let review = Transition::review(&game, &new, &web, &Job::default())?;
    let job = Job::observed();
    let updated = install::update_reviewed_server(&game, &web, &server, &new, &review, true, &job)?;
    assert!(
        job.committing(),
        "Final version publication must lock the Cancel action"
    );
    assert!(!job.request_cancel());
    assert_eq!(updated.network_access, "loopback");
    assert_eq!(install::verify_runtime(&game, &Job::default())?, Some(new));
    assert_eq!(fs::read(&level)?, b"World before update");
    let copies = backup::list(&game)?;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].scope, Scope::Full);
    assert_eq!(copies[0].trigger, "before-version-change");
    println!(
        "Installed Fabric 0.19.3 then 0.20.1 on 26.1.2. Full backup {} bytes.",
        copies[0].size
    );
    fs::write(&level, b"World after update")?;
    fs::remove_file(&tile)?;
    let previous = backup::restore(&game, &copies[0].name, Scope::Full, &Job::default())?;
    assert!(previous.is_some());
    assert_eq!(install::verify_runtime(&game, &Job::default())?, Some(old));
    assert_eq!(
        Server::load(&game)?.loader_version.as_deref(),
        Some("0.19.3")
    );
    assert_eq!(fs::read(level)?, b"World before update");
    assert_eq!(fs::read(tile)?, b"Map before update");
    println!("Restored Fabric 0.19.3, previous world and missing map, and verified the runtime.");
    Ok(())
}

#[test]
#[ignore = "Creates a temporary ZIP64 backup with more than 4 GiB and 65,535 files"]
fn large_backup_keeps_offsets_and_counts_across_both_zip64_boundaries() -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let big = base.child("source.bin")?;
    let length = (1u64 << 32) + 8192;
    let mut source = fs::File::create(&big)?;
    source.write_all(b"\x1f\x8b\x08")?;
    source.seek(SeekFrom::Start(length - 4))?;
    source.write_all(b"tail")?;
    drop(source);
    let tail = base.child("small.txt")?;
    fs::write(&tail, b"small file")?;
    let mut paths = vec![("world/large.bin".to_owned(), big)];
    for i in 0..65537 {
        paths.push((format!("tiles/{i}.txt"), tail.clone()));
    }
    let job = Job::default();
    let dest = base.child("review.zip")?;
    let mut out = fs::File::create(&dest)?;
    minecraft_core::archive::compress(&mut out, &paths, 1, &job)?;
    out.sync_all()?;
    drop(out);
    let index = minecraft_core::archive::inspect(&dest, &job)?;
    assert_eq!(index.len(), paths.len());
    assert_eq!(index[0].size, length);
    let mut zip = ZipArchive::new(std::io::BufReader::new(fs::File::open(&dest)?))?;
    assert_eq!(zip.len(), paths.len());
    let mut last = String::new();
    zip.by_name("tiles/65536.txt")?.read_to_string(&mut last)?;
    assert_eq!(last, "small file");
    let mut data = zip.by_name("world/large.bin")?;
    let mut buf = vec![0; 1 << 20];
    let mut total = 0;
    let mut end = [0; 4];
    loop {
        let n = data.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if n >= 4 {
            end.copy_from_slice(&buf[n - 4..n]);
        }
        total += n as u64;
    }
    assert_eq!(total, length);
    assert_eq!(&end, b"tail");
    println!(
        "Verified {total} bytes and {} entries across both ZIP64 limits",
        index.len()
    );
    Ok(())
}
