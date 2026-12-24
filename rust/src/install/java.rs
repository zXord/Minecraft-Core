use super::*;

fn java_home(home: &Path, major: u8) -> Result<Option<PathBuf>> {
    let launcher = home.join("bin/java.exe");
    let launcher = if launcher.is_file() {
        launcher
    } else {
        home.join("bin/javaw.exe")
    };
    let file = home.join("release");
    if !launcher.is_file() || !file.is_file() {
        return Ok(None);
    }
    let release = String::from_utf8(bytes(&file, 128 * 1024)?)?;
    let version = release
        .lines()
        .find_map(|s| s.strip_prefix("JAVA_VERSION="))
        .unwrap_or("")
        .trim_matches('"');
    let major_part = version
        .strip_prefix("1.")
        .unwrap_or(version)
        .split(['.', '-', '_'])
        .next();
    Ok((major_part.and_then(|s| s.parse::<u8>().ok()) == Some(major)).then_some(launcher))
}

/// Legacy installations kept the archive's enclosing JDK or JRE directory.
/// Search to the original depth, inside the requested major only. Prefer the
/// direct layout and never treat a nested runtime as one we can retire.
pub fn java_path(root: &Root, major: u8) -> Result<Option<PathBuf>> {
    fn find(root: &Root, rel: &str, major: u8, depth: u8) -> Result<Option<PathBuf>> {
        let folder = root.child(rel)?;
        if !folder.is_dir() {
            return Ok(None);
        }
        if root.child(&format!("{rel}/release"))?.is_file() {
            root.child(&format!("{rel}/bin/java.exe"))?;
            root.child(&format!("{rel}/bin/javaw.exe"))?;
            if let Some(java) = java_home(&folder, major)? {
                return Ok(Some(java));
            }
        }
        if depth < 5 {
            let mut subdirs = Vec::new();
            for row in fs::read_dir(folder)? {
                let row = row?;
                if row.file_type()?.is_dir()
                    && !crate::storage::linked(&row.metadata()?)
                    && let Ok(name) = row.file_name().into_string()
                {
                    subdirs.push(name);
                }
            }
            subdirs.sort_unstable();
            for name in subdirs {
                if let Some(java) = find(root, &format!("{rel}/{name}"), major, depth + 1)? {
                    return Ok(Some(java));
                }
            }
        }
        Ok(None)
    }
    find(root, &format!("java/java-{major}"), major, 0)
}

pub fn available_java(root: &Root, major: u8) -> Result<Option<PathBuf>> {
    if let Some(java) = java_path(root, major)? {
        return Ok(Some(java));
    }
    if let Some(home) = std::env::var_os("JAVA_HOME").map(PathBuf::from)
        && home.is_absolute()
    {
        return java_home(&home, major);
    }
    Ok(None)
}

pub fn ensure_java(root: &Root, major: u8, web: &Web, job: &Job) -> Result<PathBuf> {
    ensure!((8..=99).contains(&major), "Unsupported Java release");
    let _lock = root.guard(".minecraft-core-java.lock")?;
    job.check()?;
    if let Some(java) = available_java(root, major)? {
        return Ok(java);
    }
    let parent = root.dir("java")?;
    let target = parent.child(&format!("java-{major}"))?;
    ensure!(
        !target.try_exists()?,
        "The existing Java {major} folder is incomplete. Move it aside before repairing."
    );
    job.report(format!("Downloading Java {major}"), 0, 1);
    let api = format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture=x64&image_type=jre&os=windows&vendor=eclipse"
    );
    let data = web.json(&api)?;
    let pkg = &data[0]["binary"]["package"];
    let mut artifact = Artifact::new(pkg["link"].as_str().context("No Java runtime available")?);
    artifact.sha256 = Some(pkg["checksum"].as_str().context("No Java checksum")?.into());
    artifact.size = pkg["size"].as_u64();
    let tmp = Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(parent.path())?;
    let zip = tmp.path().join("runtime.zip");
    web.fetch(&artifact, &zip, job)?;
    let output = Root::create(&tmp.path().join("expanded"))?;
    archive::extract(&zip, &output, job)?;
    let dirs = fs::read_dir(output.path())?.collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        dirs.len() == 1 && java_home(&dirs[0].path(), major)?.is_some(),
        "The Java package is incomplete"
    );
    record(&Root::open(&dirs[0].path())?, job)?;
    job.check()?;
    fs::rename(dirs[0].path(), target)?;
    java_path(root, major)?.context("Java could not be installed")
}

#[cfg(test)]
mod tests;

// Older clients also used java/java-N for manually supplied runtimes. Only
// mark a fresh, checksum-verified download and never infer ownership from the
// directory name. User changes to a runtime invalidate the receipt.
const RECEIPT: &str = ".minecraft-core-jre.sha256";

fn contents(home: &Root, job: &Job) -> Result<String> {
    let mut digest = Sha256::new();
    for (name, path) in archive::files(home, |n| n != RECEIPT, job)? {
        job.check()?;
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(crate::storage::sha256(&path)?.as_bytes());
    }
    Ok(hex::encode(digest.finalize()))
}
fn record(folder: &Root, job: &Job) -> Result<()> {
    write_bytes(&folder.child(RECEIPT)?, contents(folder, job)?.as_bytes())
}

fn version(folder: &Path) -> Option<u8> {
    let name = folder.file_name()?.to_str()?;
    let major = name.strip_prefix("java-")?.parse::<u8>().ok()?;
    ((8..=99).contains(&major) && name == format!("java-{major}")).then_some(major)
}

fn retire(root: &Root, major: u8, job: &Job) -> Result<()> {
    let dir = root.child(&format!("java/java-{major}"))?;
    let home = Root::open(&dir)?;
    let stamp = home.child(RECEIPT)?;
    if !stamp.is_file() || java_path(root, major)?.is_none() {
        return Ok(());
    }
    if std::env::var_os("JAVA_HOME").is_some_and(|p| crate::storage::overlaps(&dir, Path::new(&p)))
    {
        return Ok(());
    }
    if std::env::var_os("PATH").is_some_and(|s| {
        std::env::split_paths(&s).any(|p| p.is_absolute() && crate::storage::overlaps(&dir, &p))
    }) {
        return Ok(());
    }
    let expected = bytes(&stamp, 64)?;
    if expected != contents(&home, job)?.as_bytes() {
        return Ok(());
    }
    job.check()?;
    // Retire the whole directory before deleting its files. A running JVM on
    // Windows can prevent the move. Leave its complete installation alone.
    let parked = Builder::new()
        .prefix(".minecraft-core-stage-")
        .tempdir_in(root.path())?;
    fs::rename(dir, parked.path().join("retired"))?;
    parked.close()?;
    Ok(())
}

fn prune(root: &Root, active: &Path, job: &Job) -> Result<()> {
    job.check()?;
    let Some(major) = active.parent().and_then(Path::parent).and_then(version) else {
        return Ok(());
    };
    let _runtime = root.guard(".minecraft-core-runtime.lock")?;
    let _java = root.guard(".minecraft-core-java.lock")?;
    crate::transaction::ensure_ready(root)?;
    if java_path(root, major)?.as_deref() != Some(active) {
        return Ok(());
    }
    for entry in fs::read_dir(root.child("java")?)? {
        job.check()?;
        if let Some(other) = version(&entry?.path())
            && major != other
        {
            // Locked, unreadable and linked images do not block the active JVM.
            let _ = retire(root, other, job);
        }
    }
    Ok(())
}

/// Optional maintenance after a successful installation. A busy instance or
/// incomplete transaction must never lose the runtime it may need to recover.
pub(crate) fn finish_java(root: &Root, active: &Path, job: &Job) {
    let _ = prune(root, active, job);
}
