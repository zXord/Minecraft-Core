//! Large Windows classpaths can exceed the CreateProcess command-line limit.
//! Never serialize game arguments (including account data) alongside the paths.
use super::*;
use crate::storage::{bytes, portable};
use std::path::Path;
use tempfile::{Builder, NamedTempFile};

fn legacy_path_jar(root: &Root, paths: &[String]) -> Result<NamedTempFile> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let mut output = Builder::new()
        .prefix(".minecraft-core-classpath-")
        .suffix(".jar")
        .tempfile_in(root.path())?;
    let mut writer = ZipWriter::new(output.as_file_mut());
    writer.start_file("META-INF/MANIFEST.MF", SimpleFileOptions::default())?;
    writer.write_all(b"Manifest-Version: 1.0\r\n")?;
    let mut line = String::from("Class-Path:");
    for path in paths {
        line.push(' ');
        for (index, segment) in path.split('/').enumerate() {
            if index != 0 {
                line.push('/');
            }
            line.push_str(
                &percent_encoding::utf8_percent_encode(segment, percent_encoding::NON_ALPHANUMERIC)
                    .to_string(),
            );
        }
    }
    for (index, chunk) in line.as_bytes().chunks(68).enumerate() {
        if index != 0 {
            writer.write_all(b" ")?;
        }
        writer.write_all(chunk)?;
        writer.write_all(b"\r\n")?;
    }
    writer.write_all(b"\r\n")?;
    writer.finish()?;
    Ok(output)
}

fn is_java_8(java: &Path) -> Result<bool> {
    let Some(home) = java.parent().and_then(Path::parent) else {
        return Ok(false);
    };
    let release = home.join("release");
    if !release.try_exists()? {
        return Ok(false);
    }
    let text = String::from_utf8(bytes(&release, 128 * 1024)?)?;
    Ok(text.lines().any(|line| {
        line.starts_with("JAVA_VERSION=\"1.8.") || line.starts_with("JAVA_VERSION=\"8.")
    }))
}

pub(super) fn configure(command: &mut Command, launch: &Launch) -> Result<Option<NamedTempFile>> {
    let args = &launch.args;
    let size = args
        .iter()
        .map(|s| s.encode_utf16().count() + 3)
        .sum::<usize>()
        + launch.java.as_os_str().len();
    if size < 28_000 || launch.kind != Kind::Client {
        command.args(args);
        return Ok(None);
    }
    let i = args
        .iter()
        .position(|s| matches!(s.as_str(), "-cp" | "-classpath" | "--class-path"))
        .context("Launch options are too long and have no classpath")?;
    let cp = args.get(i + 1).context("Missing Java classpath")?;
    let mut paths = Vec::new();
    for path in std::env::split_paths(cp) {
        let relative = portable(
            path.strip_prefix(launch.root.path())
                .context("Classpath entry outside this client")?,
        )?;
        ensure!(
            relative.ends_with(".jar")
                && (relative.starts_with("libraries/") || relative.starts_with("versions/")),
            "Unexpected classpath entry"
        );
        paths.push(relative);
    }
    ensure!(!paths.is_empty(), "Missing classpath entries");
    command.args(&args[..i]);
    let file = if is_java_8(&launch.java)? {
        let file = legacy_path_jar(&launch.root, &paths)?;
        command.arg("-cp").arg(file.path().file_name().unwrap());
        file
    } else {
        let mut file = Builder::new()
            .prefix(".minecraft-core-classpath-")
            .suffix(".txt")
            .tempfile_in(launch.root.path())?;
        let classpath = std::env::join_paths(paths)?
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid classpath"))?;
        writeln!(file, "-cp \"{classpath}\"")?;
        file.flush()?;
        command.arg(format!(
            "@{}",
            file.path().file_name().unwrap().to_string_lossy()
        ));
        file
    };
    command.args(&args[i + 2..]);
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_jar_paths_go_to_disk_and_legacy_manifests_have_continuation_lines() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let java = root.dir("java/bin")?.child("java.exe")?;
        let cp = std::env::join_paths((0..800).map(|i| {
            root.path()
                .join(format!("libraries/org/example/test lib-{i}.jar"))
        }))?
        .into_string()
        .unwrap();
        let args = vec![
            "-Xmx2G".into(),
            "-cp".into(),
            cp,
            "Main".into(),
            "--accessToken".into(),
            "private-value".into(),
        ];
        let spec = Launch {
            root: root.clone(),
            kind: Kind::Client,
            java,
            args,
            restart: Restart::default(),
        };
        let mut cmd = Command::new(&spec.java);
        let file = configure(&mut cmd, &spec)?.unwrap();
        let text = std::fs::read_to_string(file.path())?;
        assert!(!text.contains("private-value"));
        assert!(text.contains("libraries/org/example/test lib-799.jar"));
        assert_eq!(cmd.get_args().last().unwrap(), "private-value");
        std::fs::write(root.child("java/release")?, "JAVA_VERSION=\"1.8.0_420\"")?;
        let mut cmd = Command::new(&spec.java);
        let file = configure(&mut cmd, &spec)?.unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(file.path())?)?;
        let mut manifest = String::new();
        zip.by_name("META-INF/MANIFEST.MF")?
            .read_to_string(&mut manifest)?;
        assert!(manifest.lines().all(|s| s.len() <= 70));
        assert!(!manifest.contains("private-value"));
        assert!(
            manifest
                .replace("\r\n ", "")
                .contains("test%20lib%2D799%2Ejar")
        );
        assert_eq!(cmd.get_args().last().unwrap(), "private-value");
        Ok(())
    }
}
