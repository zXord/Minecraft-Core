//! Use independent runtime catalogs. A provider outage can be retried
//! elsewhere, but a corrupt archive or a local write failure must stop setup.
use super::*;
use crate::net::{ProviderStatus, transfer};

fn package(url: String, checksum: &str, size: Option<u64>) -> Result<Artifact> {
    let mut file = Artifact::new(url);
    file.sha256 = Some(checksum.into());
    file.size = size;
    file.validate()?;
    Ok(file)
}

fn zulu(major: u8, read: &impl Fn(&str) -> Result<Value>) -> Result<Artifact> {
    let list = read(&format!(
        "https://api.azul.com/metadata/v1/zulu/packages/?java_version={major}&os=windows&arch=x86_64&java_package_type=jre&javafx_bundled=false&archive_type=zip&latest=true&release_status=ga&availability_types=CA&features=none&include_fields=sha256_hash,size,os,arch,hw_bitness,archive_type,release_status,java_package_type"
    ))?;
    let row = list
        .as_array()
        .and_then(|list| {
            list.iter().find(|v| {
                v["product"] == "zulu"
                    && v["java_version"][0] == major
                    && v["os"] == "windows"
                    && v["arch"] == "x86"
                    && v["hw_bitness"] == 64
                    && v["java_package_type"] == "jre"
                    && v["archive_type"] == "zip"
                    && v["availability_type"] == "CA"
                    && v["release_status"] == "ga"
                    && v["latest"] == true
            })
        })
        .context("No Windows x64 runtime in the Azul catalog")?;
    let name = segment(row["name"].as_str().context("Missing Azul filename")?)?;
    let url = format!("https://cdn.azul.com/zulu/bin/{name}");
    ensure!(
        name.starts_with(&format!("zulu{major}."))
            && name.contains(&format!("-ca-jre{major}."))
            && name.ends_with("-win_x64.zip")
            && row["download_url"] == url
            && row["size"]
                .as_u64()
                .is_some_and(|size| (1..=256 << 20).contains(&size)),
        "Unexpected Azul runtime package"
    );
    // Azul rounds the catalog size (e.g. 49379100 for 49379113 bytes).
    // Compare the full archive against its exact SHA-256, never a rounded size.
    package(
        url,
        row["sha256_hash"]
            .as_str()
            .context("Missing Azul SHA-256")?,
        None,
    )
}

fn liberica(major: u8, read: &impl Fn(&str) -> Result<Value>) -> Result<Artifact> {
    let list = read(&format!(
        "https://api.bell-sw.com/v1/liberica/releases?version-feature={major}&bitness=64&arch=x86&os=windows&package-type=zip&bundle-type=jre&release-type=all&version-modifier=latest"
    ))?;
    let row = list
        .as_array()
        .and_then(|list| {
            list.iter().find(|v| {
                v["featureVersion"] == major
                    && v["bitness"] == 64
                    && v["architecture"] == "x86"
                    && v["os"] == "windows"
                    && v["bundleType"] == "jre"
                    && v["packageType"] == "zip"
                    && v["latestInFeatureVersion"] == true
                    && v["GA"] == true
            })
        })
        .context("No Windows x64 runtime in the BellSoft catalog")?;
    let version = segment(
        row["version"]
            .as_str()
            .context("Missing BellSoft version")?,
    )?;
    let name = format!("bellsoft-jre{version}-windows-amd64.zip");
    ensure!(row["filename"] == name, "Unexpected BellSoft package");
    // The discovery API only advertises SHA-1. Require the GitHub release
    // digest and independently construct the exact vendor download path.
    let tag = version.replace('+', "%2B");
    let release = read(&format!(
        "https://api.github.com/repos/bell-sw/Liberica/releases/tags/{tag}"
    ))?;
    ensure!(
        release["tag_name"] == version
            && release["draft"] == false
            && release["prerelease"] == false,
        "Unexpected BellSoft release"
    );
    let asset = release["assets"]
        .as_array()
        .and_then(|list| list.iter().find(|v| v["name"] == name))
        .context("Missing BellSoft runtime")?;
    let url = format!(
        "https://github.com/bell-sw/Liberica/releases/download/{tag}/{}",
        name.replace('+', "%2B")
    );
    let size = asset["size"]
        .as_u64()
        .context("Missing BellSoft runtime size")?;
    ensure!(
        row["size"] == size
            && (1..=256 << 20).contains(&size)
            && asset["browser_download_url"] == url,
        "Unexpected BellSoft download"
    );
    let checksum = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .context("Missing BellSoft SHA-256")?;
    package(url, checksum, Some(size))
}

pub(super) fn download(
    major: u8,
    job: &Job,
    read: impl Fn(&str) -> Result<Value>,
    fetch: impl Fn(&Artifact) -> Result<()>,
) -> Result<()> {
    let get = |url: &str| {
        job.check()?;
        read(url)
    };
    let save = |file: &Artifact| {
        job.check()?;
        fetch(file)
    };
    job.report(format!("Downloading Java {major} · Azul"), 0, 1);
    let first = match zulu(major, &get) {
        Ok(file) => match save(&file) {
            Err(e) if e.is::<ProviderStatus>() || transfer::request_error(&e) => e,
            result => return result,
        },
        Err(e) => e,
    };
    job.check()?;
    job.report(format!("Downloading Java {major} · BellSoft"), 0, 1);
    let result = liberica(major, &get).and_then(|file| save(&file));
    job.check()?;
    result.with_context(|| format!("Java {major} unavailable. Azul: {first:#}. BellSoft"))
}

#[cfg(test)]
mod tests;
