use super::*;
use std::io::{self, Seek};

#[test]
fn large_inventory_keeps_exclusions_order_and_link_checks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let job = Job::observed();
    let mut expected = Vec::new();
    let files = root.dir("config/blocks")?;
    for i in (0..512).rev() {
        let name = format!("tile-{i:04}");
        let file = files.child(&name)?;
        fs::write(&file, name.as_bytes())?;
        expected.push((format!("config/blocks/{name}"), file));
    }
    expected.reverse();
    let list = |job: &Job| super::super::files(&root, |n| n != "backups", job);
    let excluded = root.dir("backups")?;
    let original = excluded.child("a")?;
    fs::write(&original, b"skip")?;
    fs::hard_link(&original, excluded.child("b")?)?;
    assert_eq!(list(&job)?, expected);
    fs::hard_link(&original, files.child("linked")?)?;
    assert!(list(&job).is_err());
    fs::remove_file(files.path().join("linked"))?;
    assert_eq!(list(&job)?, expected);
    let stop = Job::default();
    assert!(
        super::super::files(
            &root,
            |name| {
                if name.contains("tile") {
                    stop.cancel();
                }
                true
            },
            &stop
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn restore_progress_counts_only_selected_bytes_and_keeps_empty_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let world = root.dir("world")?;
    File::create(world.child("empty")?)?;
    File::create(world.child("level.dat")?)?.set_len(113)?;
    File::create(world.child("large.mca")?)?.set_len(3 << 20)?;
    File::create(root.child("other")?)?.set_len(6 << 20)?;
    let job = Job::observed();
    let files = Sources::scan(&root, |_| true, &job)?;
    let zip = root.child("test.zip")?;
    files.write(&mut File::create(&zip)?, 1, &job, true)?;
    let target = root.dir("stage")?;
    let selected = super::super::extract_matching(
        &zip,
        &target,
        &job,
        super::super::Extraction::Restore,
        |path| Ok(path.starts_with("world/")),
    )?;
    assert_eq!(selected.len(), 3);
    assert!(target.child("world/empty")?.is_file());
    assert!(!target.child("other")?.exists());
    let p = job.progress();
    let size = (3 << 20) + 113;
    assert_eq!((p.completed, p.total), (size, size));
    assert_eq!(p.label, "Extracting backup");
    assert!(p.backup.is_some());
    Ok(())
}

#[test]
fn restore_point_checks_count_bytes_across_entries_including_empty_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    File::create(root.child("empty")?)?;
    File::create(root.child("map.bin")?)?.set_len(17)?;
    File::create(root.child("region.bin")?)?.set_len(3 << 20)?;
    let job = Job::default();
    let files = Sources::scan(&root, |_| true, &job)?;
    let output = root.child("temporary.zip")?;
    files.write(&mut File::create(&output)?, 1, &job, true)?;
    let items = super::super::verified_entries(&output, &job)?;
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|(_, digest)| digest.is_some()));
    let p = job.progress();
    let size = (3 << 20) + 17;
    assert_eq!((p.completed, p.total), (size, size));
    assert_eq!(p.label, "Checking backup files");
    assert!(p.backup.is_some());
    job.cancel();
    assert!(super::super::verified_entries(&output, &job).is_err());
    Ok(())
}

#[test]
fn zip_positions_keep_small_writes_buffered_until_a_real_seek() -> Result<()> {
    use std::io::{Read, SeekFrom, Write};
    let mut file = tempfile::tempfile()?;
    file.write_all(b"start")?;
    let observer = file.try_clone()?;
    {
        let mut output = super::writer::buffered(&mut file)?;
        for n in 1..=500 {
            output.write_all(b"abc")?;
            assert_eq!(output.stream_position()?, 5 + n * 3);
        }
        assert_eq!(observer.metadata()?.len(), 5);
        output.seek(SeekFrom::Start(5))?;
        output.write_all(b"new")?;
        assert_eq!(output.stream_position()?, 8);
        assert_eq!(output.seek(SeekFrom::End(0))?, 1505);
        output.write_all(b"end")?;
        output.flush()?;
    }
    let mut data = vec![];
    file.rewind()?;
    file.read_to_end(&mut data)?;
    assert_eq!(data.len(), 1508);
    assert!(data.starts_with(b"startnewabc"));
    assert!(data.ends_with(b"abcend"));
    Ok(())
}

#[test]
fn even_highly_compressible_manual_backups_can_be_read_by_restore() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    File::create(root.child("level.bin")?)?.set_len(64 << 20)?;
    let job = Job::default();
    let files = Sources::scan(&root, |_| true, &job)?;
    let output = root.child("temporary.zip")?;
    files.write(&mut File::create(&output)?, 5, &job, false)?;
    assert_eq!(super::super::inspect(&output, &job)?[0].size, 64 << 20);
    Ok(())
}

impl Sources {
    /// Extra QA pass. Read back each entry using the restore reader, then
    /// reconcile its name, length and content with the still-open source tree.
    pub(crate) fn verify_archive(&self, file: &mut File, job: &Job) -> Result<u64> {
        use sha2::{Digest, Sha256};
        file.rewind()?;
        let entries = super::super::snapshot::verify_backup(file.try_clone()?, job)?;
        ensure!(entries.len() == self.len(), "Entry count changed");
        crate::job::files::parallel(0..self.len(), job, |index| {
            let src = &self.items[index];
            let (entry, digest) = &entries[index];
            ensure!(
                entry.path == src.name && !entry.dir && entry.size == src.size,
                "Entry {index} changed"
            );
            let mut input = src.open()?;
            let mut hasher = Sha256::new();
            let n = io::copy(&mut input, &mut hasher)?;
            ensure!(
                n == src.size && digest.as_ref() == Some(&hex::encode(hasher.finalize())),
                "Entry {index} differs"
            );
            Ok(())
        })?;
        Ok(self.bytes)
    }
}

#[test]
#[cfg(windows)]
fn matching_an_open_path_never_treats_other_directories_as_the_same_source() {
    use crate::storage::same_windows_target as same_target;
    use std::path::Path;
    let matches = |a: &str, b: &str| same_target(Path::new(a), Path::new(b));
    assert!(matches(r"\\?\C:\A\file", r"C:\A\file"));
    assert!(matches(
        r"\\?\UNC\host\share\A\file",
        r"\\host\share\A\file"
    ));
    assert!(!matches(r"\\?\C:\B\file", r"C:\A\file"));
    assert!(!matches(r"\\?\C:\a\file", r"C:\A\file"));
    assert!(!matches(r"\\?\D:\A\file", r"C:\A\file"));
    assert!(!matches(
        r"\\?\UNC\host\other\A\file",
        r"\\host\share\A\file"
    ));
}

#[test]
#[cfg(windows)]
fn long_windows_paths_still_match_the_file_we_opened() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let name = "nested".repeat(12);
    let nested = format!("{name}/{name}/{name}/{name}");
    let path = root.path().join(nested);
    fs::create_dir_all(&path)?;
    fs::write(path.join("data.bin"), b"world")?;
    let job = Job::default();
    let inputs = Sources::scan(&root, |_| true, &job)?;
    ensure!(inputs.len() == 1);
    let mut temp = tempfile::tempfile()?;
    inputs.write(&mut temp, 1, &job, false)?;
    assert_eq!(inputs.verify_archive(&mut temp, &job)?, 5);
    Ok(())
}

#[test]
fn a_file_changed_after_discovery_stops_the_writer_and_its_other_workers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    for i in 0..400 {
        fs::write(root.child(&format!("file-{i}"))?, b"original")?;
    }
    let job = Job::default();
    let sources = Sources::scan(&root, |_| true, &job)?;
    fs::write(root.child("file-0")?, b"replacement")?;
    let error = sources
        .write(&mut tempfile::tempfile()?, 1, &job, false)
        .unwrap_err();
    assert!(error.to_string().contains("changed"), "{error:#}");
    Ok(())
}

#[test]
fn a_link_swapped_in_after_discovery_is_rejected() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::create(&temp.path().join("game"))?;
    let path = root.child("data")?;
    fs::write(&path, b"hello")?;
    let job = Job::default();
    let sources = Sources::scan(&root, |_| true, &job)?;
    fs::hard_link(&path, temp.path().join("outside"))?;
    assert!(
        sources
            .write(&mut tempfile::tempfile()?, 1, &job, false)
            .is_err()
    );
    Ok(())
}

#[test]
fn verifying_both_worker_output_and_large_streamed_entries() -> Result<()> {
    use std::io::Write;
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    fs::write(root.child("before")?, b"small")?;
    fs::write(root.child("tail")?, b"last")?;
    let mut big = File::create(root.child("large")?)?;
    big.write_all(b"header")?;
    big.set_len(17 << 20)?;
    drop(big);
    let job = Job::default();
    let sources = Sources::scan(&root, |_| true, &job)?;
    let mut out = tempfile::tempfile()?;
    sources.write(&mut out, 1, &job, false)?;
    assert_eq!(sources.verify_archive(&mut out, &job)?, (17 << 20) + 9);
    Ok(())
}
