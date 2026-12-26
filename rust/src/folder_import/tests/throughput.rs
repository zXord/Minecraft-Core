//! Opt-in generated fixtures. All timings use the ordinary import code and a
//! real filesystem. Only setup and independent verification sit outside them.
use super::*;
use std::{io::Write, time::Instant};

fn elapsed(start: Instant) -> u128 {
    start.elapsed().as_millis()
}
fn finish(f: Fixture) -> Result<()> {
    let path = f._tmp.path().to_owned();
    drop(f.hub);
    f._tmp.close()?;
    ensure!(!path.try_exists()?, "Test folder is still in use");
    Ok(())
}
fn client_folder() -> Result<()> {
    let f = Fixture::new(false, true)?;
    let source = f.source.dir("minecraft")?;
    write(
        &f.source,
        "instance.json",
        br#"{"id":"1.21.1","launcher":{"loaderVersion":{"type":"Fabric","version":"0.17.0"}}}"#,
    )?;
    write(&f.source, "accounts.json", b"must stay out")?;
    write(&source, "options.txt", b"music:0.25")?;
    write(&source, "servers.dat", b"server list stays out")?;
    let block = payload(512 * 1024);
    let src = source.dir("mods")?;
    let dst = f.target.dir("mods")?;
    for i in 0..400 {
        let name = format!("Mod {i}.jar");
        let mut zip = zip::ZipWriter::new(File::create_new(src.child(&name)?)?);
        let opt = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("fabric.mod.json", opt)?;
        write!(
            zip,
            "{}",
            serde_json::json!({"schemaVersion":1,"id":format!("sample_{i}"),"name":format!("Example {i}"),"version":"1.0.0"})
        )?;
        zip.start_file("example.dat", opt)?;
        zip.write_all(&block)?;
        drop(zip.finish()?);
        if i < 350 {
            let current = if i < 170 {
                format!("Renamed {i}.jar")
            } else {
                name.clone()
            };
            fs::copy(src.child(&name)?, dst.child(&current)?)?;
        }
    }
    let maps = source.dir("XaeroWorldMap/Multiplayer/region")?;
    let old = source.dir("config")?;
    let current = f.target.dir("config")?;
    for i in 0..2048 {
        fs::write(maps.child(&format!("{i}.dat"))?, &block[..16 * 1024])?;
    }
    for i in 0..800 {
        let name = format!("option-{i}.json");
        fs::write(old.child(&name)?, b"{}")?;
        if i < 600 {
            fs::write(current.child(&name)?, b"{}")?;
        }
    }
    let clock = Instant::now();
    let mut r = f.read()?;
    let review = elapsed(clock);
    assert_eq!(group(&mut r, Group::Mods).rows.len(), 50);
    let matching = r.matching;
    assert_eq!(matching, 780);
    let skipped = group(&mut r, Group::Skipped).rows.len();
    assert_eq!(skipped, 171);
    group(&mut r, Group::Mods).select_all(true);
    let t = r.totals();
    assert_eq!(t.files, 2048 + 200 + 1 + 50);
    let clock = Instant::now();
    f.apply(r)?;
    let apply = elapsed(clock);
    let clock = Instant::now();
    let repeated = f.read()?;
    let retry = elapsed(clock);
    assert_eq!(repeated.totals(), Totals::default());
    assert_eq!(repeated.matching, matching + t.files);
    assert_eq!(fs::read_dir(dst.path())?.count(), 400);
    assert!(!f.target.child("servers.dat")?.exists());
    assert!(!f.target.child("accounts.json")?.exists());
    assert_eq!(
        storage::sha256(&src.child("Mod 399.jar")?)?,
        storage::sha256(&dst.child("Mod 399.jar")?)?
    );
    finish(f)?;
    println!(
        "BENCH_CLIENT mods=400 files={} bytes={} matching={matching} protected={skipped} preview_ms={review} apply_ms={apply} repeat_ms={retry} repeat_files=0 removed=true",
        t.files, t.bytes
    );
    Ok(())
}

fn payload(n: usize) -> Vec<u8> {
    // Deterministic non-zero data to exercise physical writes and hashing.
    let mut seed = 17u32;
    (0..n)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        })
        .collect()
}

fn server_world(gib: usize) -> Result<()> {
    let f = Fixture::new(true, false)?;
    let replace = std::env::var("MC_QA_IMPORT_REPLACE").as_deref() == Ok("1");
    let copies = if replace { 3 } else { 2 };
    ensure!(
        Space::free_at(&f.target)?.is_some_and(|space| space > ((gib as u64 * copies + 12) << 30)),
        "Insufficient scratch space for this optional benchmark"
    );
    level(&f.source, "world", "1.21.1")?;
    let regions = f.source.dir("world/region")?;
    let mut buffer = payload(4 << 20);
    let players = f.source.dir("world/playerdata")?;
    for i in 0..gib * 256 {
        buffer[..8].copy_from_slice(&(i as u64).to_le_bytes());
        fs::write(
            regions.child(&format!("r.{}.{}.mca", i % 64, i / 64))?,
            &buffer,
        )?;
    }
    for i in 0..4096 {
        fs::write(players.child(&format!("sample{i}.dat"))?, &buffer[..4096])?;
    }
    let clock = Instant::now();
    let r = f.read()?;
    let review = elapsed(clock);
    let t = r.totals();
    assert_eq!(t.files, gib * 256 + 4096 + 1);
    assert_eq!(t.originals, 0);
    let clock = Instant::now();
    let receipt = f.apply(r)?;
    let apply = elapsed(clock);
    assert_eq!(receipt.totals, t);
    assert!(receipt.recovery.is_none());
    let clock = Instant::now();
    let repeat = f.read()?;
    let retry = elapsed(clock);
    assert!(repeat.groups.is_empty());
    assert_eq!(repeat.matching, t.files);
    assert_eq!(repeat.totals(), Totals::default());
    assert_eq!(
        storage::sha256(&regions.child("r.0.0.mca")?)?,
        storage::sha256(&f.target.child("world/region/r.0.0.mca")?)?
    );
    assert_eq!(
        fs::read(f.target.child("world/playerdata/sample4095.dat")?)?,
        &buffer[..4096]
    );
    if replace {
        // Existing servers normally have other backups. Exercise publication
        // beside an existing archive, not a fresh top-level directory.
        write(&f.target, "backups/keep.zip", b"previous archive")?;
        let player = "world/playerdata/sample0.dat";
        write(&f.source, player, b"updated")?;
        let clock = Instant::now();
        let mut changed = f.read()?;
        let preview = elapsed(clock);
        assert_eq!(changed.totals(), Totals::default());
        group(&mut changed, Group::ReplaceWorlds).select_all(true);
        let delta = changed.totals();
        assert_eq!(delta.files, 1);
        assert_eq!(delta.originals, t.files);
        assert_eq!(delta.saved, t.bytes);
        let clock = Instant::now();
        let restored = f.apply(changed)?;
        let update = elapsed(clock);
        let original = Root::open(restored.recovery.as_deref().unwrap())?;
        assert_eq!(
            fs::read(f.target.child("backups/keep.zip")?)?,
            b"previous archive"
        );
        assert_eq!(fs::read(original.child(player)?)?, &buffer[..4096]);
        assert_eq!(fs::read(f.target.child(player)?)?, b"updated");
        assert_eq!(
            storage::sha256(&regions.child("r.0.0.mca")?)?,
            storage::sha256(&original.child("world/region/r.0.0.mca")?)?
        );
        assert_eq!(
            fs::read_dir(original.child("world/region")?)?.count(),
            gib * 256
        );
        assert_eq!(
            fs::read_dir(original.child("world/playerdata")?)?.count(),
            4096
        );
        assert!(original.child("world/level.dat")?.is_file());
        println!(
            "BENCH_REPLACE changed=1 saved={} bytes={} preview_ms={preview} apply_ms={update}",
            delta.originals, delta.saved
        );
    }
    finish(f)?;
    println!(
        "BENCH_SERVER files={} bytes={} preview_ms={review} apply_ms={apply} repeat_ms={retry} repeat_files=0 removed=true",
        t.files, t.bytes
    );
    Ok(())
}

#[test]
#[ignore = "Opt-in large temporary data. Run in release mode with MC_QA_IMPORT_GIB=1..20."]
fn measure_local_folder_imports() -> Result<()> {
    let gib = std::env::var("MC_QA_IMPORT_GIB")?.parse::<usize>()?;
    ensure!(
        (1..=20).contains(&gib),
        "Set the generated region size between 1 and 20 GiB."
    );
    client_folder()?;
    server_world(gib)
}
