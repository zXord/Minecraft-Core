use super::*;
use crate::{packs::state, profile::Kind, transaction::Batch};

#[derive(Default, Debug)]
pub struct FileCheck {
    pub checked: usize,
    pub missing: Vec<String>,
    pub damaged: Vec<String>,
    pub incomplete: bool,
}
impl FileCheck {
    pub fn ready(&self) -> bool {
        self.checked > 0 && !self.incomplete && self.missing.is_empty() && self.damaged.is_empty()
    }

    fn inspect(
        &mut self,
        root: &Root,
        name: &str,
        item: Option<&Artifact>,
        job: &Job,
    ) -> Result<bool> {
        job.check()?;
        let file = root.child(name)?;
        self.checked += 1;
        if !file.is_file() {
            self.missing.push(name.into());
            return Ok(false);
        }
        let size = file.metadata()?.len();
        let ok = match item {
            Some(a) if a.digest().is_some() => a.matches_with_job(&file, job)?,
            Some(a) => a.size.map_or(size > 0, |expected| expected == size),
            None => size > 0,
        };
        if !ok {
            self.damaged.push(name.into());
        }
        Ok(ok)
    }
}

/// Explicit, read-only verification of the installed profile. Files generated
/// by loader installers without a digest are checked for presence and size.
pub fn check_files(root: &Root, rt: &Runtime, job: &Job) -> Result<FileCheck> {
    job.check()?;
    rt.validate()?;
    let mut report = FileCheck::default();
    let Some((_, version)) = detected_version(root, rt)? else {
        report.incomplete = true;
        return Ok(report);
    };
    let mc = &rt.minecraft_version;
    let jar = Artifact::mojang(&version["downloads"]["client"])?;
    report.inspect(root, &format!("versions/{mc}/{mc}.jar"), Some(&jar), job)?;
    let log = &version["logging"]["client"]["file"];
    if !log.is_null() {
        let name = simple_name(field(log, "id")?)?;
        report.inspect(
            root,
            &format!("assets/log_configs/{name}"),
            Some(&Artifact::mojang(log)?),
            job,
        )?;
    }
    let mut seen = HashSet::new();
    let libs = libraries(&version)?;
    for (i, library) in libs.iter().enumerate() {
        if seen.insert(library.path.to_lowercase()) {
            job.report("Checking libraries", i as u64, libs.len() as u64);
            report.inspect(root, &library.path, library.download.as_ref(), job)?;
        }
    }
    let asset = &version["assetIndex"];
    let id = segment(field(asset, "id")?)?;
    let path = format!("assets/indexes/{id}.json");
    if report.inspect(root, &path, Some(&Artifact::mojang(asset)?), job)? {
        let files = asset_downloads(&root.child(&path)?, id, job)?;
        for (i, (name, item)) in files.iter().enumerate() {
            if seen.insert(name.to_lowercase()) {
                job.report("Checking Minecraft assets", i as u64, files.len() as u64);
                report.inspect(root, name, Some(item), job)?;
            }
        }
    }
    Ok(report)
}

/// Rebuild the target runtime in an empty folder. Keep unrelated versions,
/// worlds, user preferences, packs, account files and mods out of the batch.
pub fn redownload(root: &Root, rt: &Runtime, web: &Web, job: &Job) -> Result<String> {
    rt.validate()?;
    job.check()?;
    let batch = Batch::start(root)?;
    ensure!(
        !state::active(root, Kind::Client)?,
        "Use Matching client pack for this installation"
    );
    let mc = &rt.minecraft_version;
    let version = install::version_data(web, mc)?;
    let temp = tempfile::Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(root.path())?;
    let stage = Root::open(temp.path())?;
    let (id, java) = install_files(&stage, rt, web, job, root, &version)?;
    ensure!(
        !state::active(root, Kind::Client)?,
        "Matching client pack changed during installation"
    );
    publish(batch, root, &stage, mc, &id, job)?;
    install::finish_java(root, &java, job);
    Ok(id)
}

fn publish(
    mut batch: Batch,
    root: &Root,
    stage: &Root,
    mc: &str,
    id: &str,
    job: &Job,
) -> Result<()> {
    segment(mc)?;
    segment(id)?;
    let folders = [
        "assets".to_string(),
        "libraries".to_string(),
        format!("versions/{mc}"),
        format!("versions/{id}"),
    ];
    let managed = |name: &str| {
        name == "versions"
            || folders.iter().any(|dir| {
                name == dir
                    || name
                        .strip_prefix(dir)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
    };
    let files = archive::files(
        stage,
        |name| {
            managed(name)
                || name == COMPLETE
                || name == "resources"
                || name.starts_with("resources/")
        },
        job,
    )?;
    let paths: Vec<_> = files.iter().map(|(path, _)| path.as_str()).collect();
    let new: HashSet<_> = paths.iter().map(|path| path.to_lowercase()).collect();
    ensure!(
        new.contains(COMPLETE) && new.contains(&format!("versions/{mc}/{mc}.jar").to_lowercase()),
        "Incomplete replacement client"
    );
    // Redownload still obtains a complete clean candidate. Only publish the
    // differences, with the same final checks and rollback as a restore.
    batch.stage_differences(
        stage,
        &paths,
        job,
        "Comparing client files",
        "Preparing client files",
    )?;
    for (path, _) in archive::files(root, managed, job)? {
        if !new.contains(&path.to_lowercase()) {
            batch.remove(&path)?;
        }
    }
    if root.child(PENDING)?.try_exists()? {
        batch.remove(PENDING)?;
    }
    batch.commit(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Model a fresh download with thousands of valid assets, one changed
    // JAR and one obsolete file. Measure publication separately from the
    // network so the result does not depend on the public download servers.
    fn republish(objects: usize) -> Result<()> {
        use std::time::{Duration, Instant, SystemTime};
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let stage = root.dir(".minecraft-core-stage-verified")?;
        let library = "versions/1.21.1/1.21.1.jar";
        let stamp = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let folder = "assets/objects/ab";
        for target in [&root, &stage] {
            target.dir("versions/1.21.1")?;
            fs::write(target.child(COMPLETE)?, b"{}")?;
            let assets = target.dir(folder)?;
            for i in 0..objects {
                fs::write(assets.child(&format!("{i:040x}"))?, [i as u8; 8192])?;
            }
        }
        let first = root.child(&format!("{folder}/{:040x}", 0))?;
        fs::File::options()
            .write(true)
            .open(&first)?
            .set_modified(stamp)?;
        fs::write(root.child(library)?, b"old")?;
        fs::write(stage.child(library)?, b"new")?;
        let stray = root.dir("libraries")?.child("stray.jar")?;
        fs::write(&stray, b"obsolete")?;
        #[cfg(windows)]
        let before = crate::test_io_counters()?.WriteTransferCount;
        let started = Instant::now();
        publish(
            Batch::start(&root)?,
            &root,
            &stage,
            "1.21.1",
            "1.21.1",
            &Job::default(),
        )?;
        let elapsed = started.elapsed();
        #[cfg(windows)]
        let writes = crate::test_io_counters()?.WriteTransferCount - before;
        assert_eq!(fs::read(root.child(library)?)?, b"new");
        assert!(!stray.exists());
        let assets = root.dir(folder)?;
        for i in 0..objects {
            assert_eq!(
                fs::read(assets.child(&format!("{i:040x}"))?)?,
                [i as u8; 8192]
            );
        }
        let preserved = first.metadata()?.modified()? == stamp;
        println!(
            "REPUBLISH same={objects} changed=1 removed=1 ms={} preserved={preserved}",
            elapsed.as_millis()
        );
        assert!(preserved, "Replaced an identical client asset");
        #[cfg(windows)]
        if objects >= 4000 {
            println!("REPUBLISH write_bytes={writes}");
            assert!(writes < 1 << 20, "Staged identical files again");
        }
        Ok(())
    }

    #[test]
    fn replacing_client_files_does_not_rewrite_identical_assets() -> Result<()> {
        republish(17)
    }

    #[test]
    #[ignore = "Measure publication of 4,000 assets in isolation. Use --test-threads=1"]
    fn large_verified_client_refresh() -> Result<()> {
        republish(4000)
    }

    #[test]
    fn full_refresh_replaces_only_client_runtime_files_and_keeps_existing_data_on_cancel()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let stage = root.dir(".minecraft-core-stage-client")?;
        let protected = [
            "saves/world/level.dat",
            "mods/local.jar",
            "versions/other/other.jar",
            "config/local.txt",
            "options.txt",
            "servers.dat",
            "client-config.json",
            "resources/mine.txt",
        ];
        for path in protected {
            if let Some((dir, _)) = path.rsplit_once('/') {
                root.dir(dir)?;
            }
            fs::write(root.child(path)?, b"keep")?;
        }
        fs::write(root.dir("assets")?.child("obsolete")?, b"old")?;
        fs::write(root.dir("versions/1.21.1")?.child("1.21.1.jar")?, b"old")?;
        fs::write(root.child(PENDING)?, b"interrupted")?;
        fs::write(stage.dir("versions/1.21.1")?.child("1.21.1.jar")?, b"new")?;
        fs::write(stage.dir("libraries")?.child("demo.jar")?, b"library")?;
        fs::write(stage.child("options.txt")?, b"not managed")?;
        fs::write(stage.child(COMPLETE)?, b"{}")?;
        let cancelled = Job::default();
        cancelled.cancel();
        let apply =
            |job: &Job| publish(Batch::start(&root)?, &root, &stage, "1.21.1", "1.21.1", job);
        assert!(apply(&cancelled).is_err());
        assert_eq!(fs::read(root.child("versions/1.21.1/1.21.1.jar")?)?, b"old");
        assert!(root.child(PENDING)?.exists());
        apply(&Job::default())?;
        assert_eq!(fs::read(root.child("versions/1.21.1/1.21.1.jar")?)?, b"new");
        assert_eq!(fs::read(root.child("libraries/demo.jar")?)?, b"library");
        assert!(!root.child("assets/obsolete")?.exists());
        assert!(!root.child(PENDING)?.exists());
        for path in protected {
            assert_eq!(fs::read(root.child(path)?)?, b"keep", "{path}");
        }
        Ok(())
    }
}
