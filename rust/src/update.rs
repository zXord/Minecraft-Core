//! GitHub releases may also have Electron compatibility metadata. Rust
//! selects only the native installer using the release API and its digest.
use crate::{
    job::Job,
    net::{Artifact, Web},
    storage::Root,
};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde_json::Value;
use std::path::PathBuf;

const REPOSITORY: &str = "zXord/Minecraft-Core";
const LIMIT: u64 = 300 << 20;
pub const fn enabled() -> bool {
    cfg!(all(
        feature = "distribution",
        windows,
        not(debug_assertions)
    ))
}

#[derive(Clone, Debug)]
pub struct Release {
    version: Version,
    tag: String,
    name: String,
    artifact: Artifact,
}
impl Release {
    pub fn is_older_than(&self, current: &str) -> bool {
        stable(current).is_ok_and(|v| self.version < v)
    }
    pub fn version(&self) -> String {
        self.version.to_string()
    }
    pub fn notes(&self) -> String {
        format!("https://github.com/{REPOSITORY}/releases/tag/{}", self.tag)
    }
    pub fn size(&self) -> u64 {
        self.artifact.size.unwrap_or_default()
    }
    fn path(&self, profile: &Root) -> Result<PathBuf> {
        profile.child(&format!("updates/{}", self.name))
    }
    pub fn verified(&self, profile: &Root, job: &Job) -> Result<bool> {
        self.artifact.matches_with_job(&self.path(profile)?, job)
    }
    pub fn download(&self, profile: &Root, web: &Web, job: &Job) -> Result<()> {
        ensure!(enabled(), "Updates are disabled for preview builds");
        job.check()?;
        let path = profile.dir("updates")?.child(&self.name)?;
        job.report(format!("Downloading Core Launcher {}", self.version), 0, 1);
        web.fetch(&self.artifact, &path, job)?;
        ensure!(
            self.verified(profile, job)?,
            "The downloaded update could not be verified"
        );
        Ok(())
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn prepare(&self, profile: &Root, job: &Job) -> Result<Installer> {
        ensure!(
            installed(profile.path()),
            "Updates are disabled for preview builds"
        );
        let path = self.path(profile)?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
            options.share_mode(FILE_SHARE_READ);
        }
        // Deny writes and deletion between the final digest check and launch.
        let lease = options
            .open(&path)
            .context("Download the installer again.")?;
        ensure!(
            self.verified(profile, job)?,
            "The downloaded update changed. Download it again."
        );
        Ok(Installer {
            path,
            _lease: lease,
        })
    }
}

/// Keep the verified file pinned while the user’s games finish saving.
#[cfg(feature = "desktop")]
pub(crate) struct Installer {
    path: PathBuf,
    _lease: std::fs::File,
}

#[cfg(feature = "desktop")]
impl Installer {
    pub(crate) fn start(self, profile: &Root) -> Result<()> {
        std::process::Command::new(&self.path)
            .current_dir(profile.path())
            .arg(format!("/WAITPID={}", std::process::id()))
            .spawn()
            .context("Could not start the Core Launcher installer")?;
        Ok(())
    }
}

/// The desktop version protocol predates the native release channel.
/// Match the former JavaScript safe-integer bounds, including prereleases.
pub fn compare_versions(client: &str, host: &str) -> Option<std::cmp::Ordering> {
    fn parse(value: &str) -> Option<Version> {
        if value.len() > 256 {
            return None;
        }
        let result = Version::parse(value).ok()?;
        if !result.build.is_empty()
            || [result.major, result.minor, result.patch]
                .iter()
                .any(|n| *n > 9_007_199_254_740_991)
        {
            return None;
        }
        Some(result)
    }
    Some(parse(client)?.cmp(&parse(host)?))
}

fn stable(text: &str) -> Result<Version> {
    let input = text.strip_prefix('v').unwrap_or(text);
    ensure!(
        compare_versions(input, input).is_some(),
        "Enter a stable version number"
    );
    let version = Version::parse(input)?;
    ensure!(
        version.pre.is_empty()
            && version.build.is_empty()
            && (text == version.to_string() || text == format!("v{version}")),
        "Enter a stable version number"
    );
    Ok(version)
}

pub fn select(feed: &Value, current: &str, target: Option<&str>) -> Result<Option<Release>> {
    let current = stable(current)?;
    let target = target.map(stable).transpose()?;
    let mut best: Option<Release> = None;
    for item in feed.as_array().context("Invalid GitHub releases list")? {
        if item["draft"] != false || item["prerelease"] != false {
            continue;
        }
        let Some(tag) = item["tag_name"].as_str() else {
            continue;
        };
        let Ok(version) = stable(tag) else { continue };
        if target
            .as_ref()
            .map_or(version <= current, |v| v != &version || version == current)
        {
            continue;
        }
        if best.as_ref().is_some_and(|b| b.version >= version) {
            continue;
        }
        let name = format!("Core-Launcher-Setup-{version}.exe");
        let mut assets = item["assets"]
            .as_array()
            .context("Invalid release file list")?
            .iter()
            .filter(|a| a["name"] == name);
        let Some(asset) = assets.next() else { continue };
        ensure!(
            assets.next().is_none() && asset["state"] == "uploaded",
            "Invalid installer list"
        );
        let size = asset["size"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= LIMIT)
            .context("Invalid update size")?;
        let url = format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{name}");
        ensure!(
            asset["browser_download_url"] == url,
            "Unexpected update URL"
        );
        let hash = asset["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .context("The release has no SHA-256 digest")?;
        let artifact = Artifact {
            urls: vec![url],
            size: Some(size),
            sha256: Some(hash.to_lowercase()),
            ..Default::default()
        };
        artifact.validate()?;
        best = Some(Release {
            version,
            tag: tag.into(),
            name,
            artifact,
        });
    }
    Ok(best)
}

#[cfg(feature = "desktop")]
pub(crate) fn staged(
    profile: &Root,
    web: &Web,
    version: &str,
    job: &Job,
) -> Result<Option<Release>> {
    let expected = stable(version)?;
    let name = format!("updates/Core-Launcher-Setup-{expected}.exe");
    if !profile.child(&name)?.try_exists()? {
        return Ok(None);
    }
    // Only metadata returned by the trusted release feed authorizes reuse of
    // an installer after reopening the application. Local files are untrusted.
    if let Some(release) = check(web, Some(version))?
        && release.verified(profile, job)?
    {
        return Ok(Some(release));
    }
    Ok(None)
}

pub fn check(web: &Web, target: Option<&str>) -> Result<Option<Release>> {
    ensure!(enabled(), "Updates are disabled for preview builds");
    if let Some(version) = target {
        stable(version)?;
    }
    let feed = web.json(&format!(
        "https://api.github.com/repos/{REPOSITORY}/releases?per_page=100"
    ))?;
    select(&feed, env!("CARGO_PKG_VERSION"), target)
}

use crate::{client, profile::Instance, transaction};
use std::fs;
const COMPATIBILITY: &str = "An older version may not read this profile's modpack data safely";

/// A downgrade must prove that there are no pack records, including those
/// left by the Electron application. Missing or unreadable instances count
/// as unknown. A normal upgrade does not require every drive to be online.
pub fn check_target(
    profile: &Root,
    items: &[Instance],
    current: &str,
    target: &str,
) -> Result<bool> {
    if stable(target)? >= stable(current)? {
        return Ok(false);
    }
    for name in [
        "modpack-lifecycle/active",
        "modpack-lifecycle/history",
        "client-packs/transactions",
    ] {
        let path = profile.child(name)?;
        if path.try_exists()? {
            ensure!(
                fs::read_dir(path)?.next().transpose()?.is_none(),
                "{COMPATIBILITY} ({name})"
            );
        }
    }
    ensure!(
        !profile
            .child("client-packs/companions.json")?
            .try_exists()?,
        "{COMPATIBILITY}"
    );
    for row in items {
        let root = row
            .root()
            .with_context(|| format!("Cannot check {} before downgrading", row.name))?;
        for name in [
            ".minecraft-core-state/modpack.json",
            ".minecraft-core-state/manifests",
            ".minecraft-core-state/operations",
            ".minecraft-core-state/history",
            crate::packs::state::HISTORY,
            crate::packs::state::CLIENT,
            client::PENDING,
        ] {
            ensure!(
                !root.child(name)?.try_exists()?,
                "{COMPATIBILITY} ({})",
                row.name
            );
        }
        ensure!(
            !transaction::needs_recovery(&root)?,
            "Recover interrupted changes in {} first",
            row.name
        );
    }
    Ok(true)
}

/// Probe existing leases without creating files in registered instances.
/// The installer also waits for this process to drain its workers and exit.
pub fn install_ready(
    profile: &Root,
    items: &[Instance],
    current: &str,
    target: &str,
    busy: bool,
    running: bool,
) -> Result<()> {
    ensure!(!busy, "Finish the current task before installing");
    ensure!(!running, "Stop Minecraft before installing");
    check_target(profile, items, current, target)?;
    for row in items {
        if !row.path.try_exists()? {
            continue;
        }
        let root = row.root()?;
        for name in ["runtime", "write", "backup", "java", "settings"] {
            let lock = root.child(&format!(".minecraft-core-{name}.lock"))?;
            if lock.try_exists()? {
                let file = fs::File::open(lock)?;
                file.try_lock_shared()
                    .with_context(|| format!("{} is in use", row.name))?;
            }
        }
        ensure!(
            !transaction::needs_recovery(&root)? && !root.child(client::PENDING)?.try_exists()?,
            "Recover interrupted changes in {} first",
            row.name
        );
    }
    Ok(())
}

#[cfg(feature = "desktop")]
pub(crate) fn installed(profile: &std::path::Path) -> bool {
    if !enabled() {
        return false;
    }
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return false;
    };
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    installation_matches(
        std::path::Path::new(&local),
        std::path::Path::new(&appdata),
        &current,
        profile,
    )
}
#[cfg(feature = "desktop")]
fn installation_matches(
    local: &std::path::Path,
    appdata: &std::path::Path,
    exe: &std::path::Path,
    profile: &std::path::Path,
) -> bool {
    use crate::storage::same_path;
    same_path(profile, &appdata.join("Minecraft Core Rust"))
        && ["Core Launcher", "Minecraft Core Rust"]
            .into_iter()
            .any(|name| {
                let dir = local.join("Programs").join(name);
                same_path(exe, &dir.join("minecraft-core.exe"))
                    && exe.is_file()
                    && dir.join("Uninstall.exe").is_file()
            })
}

#[cfg(all(feature = "desktop", test))]
mod identity_tests {
    use super::*;
    #[test]
    fn portable_or_test_copies_cannot_manage_startup_or_notifications() -> Result<()> {
        let root = tempfile::tempdir()?;
        let local = root.path().join("local");
        let appdata = root.path().join("roaming");
        let path = local.join("Programs").join("Minecraft Core Rust");
        let exe = path.join("minecraft-core.exe");
        let profile = appdata.join("Minecraft Core Rust");
        std::fs::create_dir_all(&path)?;
        std::fs::write(&exe, b"fixture")?;
        assert!(!installation_matches(&local, &appdata, &exe, &profile));
        std::fs::write(path.join("Uninstall.exe"), b"fixture")?;
        assert!(installation_matches(&local, &appdata, &exe, &profile));
        let current = local.join("Programs/Core Launcher");
        std::fs::create_dir_all(&current)?;
        let branded = current.join("minecraft-core.exe");
        std::fs::write(&branded, b"fixture")?;
        assert!(!installation_matches(&local, &appdata, &branded, &profile));
        std::fs::write(current.join("Uninstall.exe"), b"fixture")?;
        assert!(installation_matches(&local, &appdata, &branded, &profile));
        #[cfg(windows)]
        {
            std::fs::create_dir_all(&profile)?;
            let launched = local.join("programs/core launcher/MINECRAFT-CORE.EXE");
            let from_shell = appdata.join("minecraft core rust");
            assert!(installation_matches(
                &local,
                &appdata,
                &launched,
                &from_shell
            ));
            assert!(!installation_matches(
                &local,
                &appdata,
                &local.join("programs/another app/minecraft-core.exe"),
                &from_shell
            ));
        }
        assert!(!installation_matches(
            &local,
            &appdata,
            &exe,
            &root.path().join("qa")
        ));
        assert!(!installation_matches(
            &local,
            &appdata,
            &root.path().join("minecraft-core.exe"),
            &profile
        ));
        assert!(!installed(&profile));
        Ok(())
    }
}
