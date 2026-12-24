//! One-time replacement of the per-user Electron installation. The old
//! uninstaller can recursively remove its whole directory, so never launch
//! it or trust its uninstall command. Keep profiles and updater data separate.
mod files;
mod registry;

use crate::{
    desktop::notifications::{Apartment, known_folder, points_to},
    storage::{self, Root, same_path},
};
use anyhow::{Context, Result, ensure};
use files::Batch;
use registry::{CurrentUser, Registration};
use std::{
    fs,
    path::{Path, PathBuf},
};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs};

const LEGACY: &str = r"Software\ade4bf3b-9814-5be8-858f-034b41fd69d2";
const REMOVE: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ade4bf3b-9814-5be8-858f-034b41fd69d2";
const NATIVE: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MinecraftCoreRust";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const EXE: &str = "Minecraft Core.exe";
const UNINSTALL: &str = "Uninstall Minecraft Core.exe";
const MANIFEST: &str = include_str!("../../../windows/legacy-files.tsv");

pub(in crate::desktop) fn replace(stage: &Path, location: &Path) -> Result<()> {
    let _apt = Apartment::start()?;
    let start = known_folder(&FOLDERID_Programs)?;
    let desktop = known_folder(&FOLDERID_Desktop)?;
    let mut keys = CurrentUser;
    let plan = Plan::prepare(&keys, location, MANIFEST)?;
    super::handoff::apply(stage, None, Default::default())?;
    plan.finish(&mut keys, &stage.join("CoreSetup.exe"), &start, &desktop)
        .context("Core Launcher was installed. Close both apps and run setup again to finish replacing Minecraft Core.")
}

#[derive(PartialEq)]
struct Original {
    root: Root,
    version: String,
}

impl Original {
    fn read(keys: &impl Registration) -> Result<Self> {
        let path = PathBuf::from(keys.read(LEGACY, "InstallLocation")?);
        let root = Root::open(&path)?;
        let uninstall = format!("\"{}\" /currentuser", path.join(UNINSTALL).display());
        ensure!(
            same_path(&path, root.path())
                && keys.read(REMOVE, "DisplayName")? == "Minecraft Core"
                && keys.read(REMOVE, "Publisher")? == "zXord"
                && keys.read(REMOVE, "UninstallString")? == uninstall,
            "Windows could not verify the original Minecraft Core installation."
        );
        Ok(Self {
            root,
            version: keys.read(REMOVE, "DisplayVersion")?,
        })
    }
}

fn verify_native(keys: &impl Registration, exe: &Path) -> Result<()> {
    let path = PathBuf::from(keys.read(NATIVE, "InstallLocation")?);
    let root = Root::open(&path)?;
    let uninstall = root.child("Uninstall.exe")?;
    ensure!(
        same_path(&path, root.path())
            && same_path(exe, &root.child("minecraft-core.exe")?)
            && exe.is_file()
            && keys.read(NATIVE, "DisplayName")? == "Core Launcher"
            && keys.read(NATIVE, "DisplayVersion")? == env!("CARGO_PKG_VERSION")
            && keys.read(NATIVE, "UninstallString")? == format!("\"{}\"", uninstall.display())
            && uninstall.is_file()
            && uninstall.metadata()?.len() > 0,
        "Windows did not finish registering Core Launcher."
    );
    Ok(())
}

pub(in crate::desktop) fn registered_executable() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    verify_native(&CurrentUser, &exe)?;
    Ok(exe)
}

struct Plan {
    old: Original,
    location: PathBuf,
    files: Batch,
}

impl Plan {
    fn prepare(keys: &impl Registration, location: &Path, manifest: &str) -> Result<Self> {
        let old = Original::read(keys)?;
        let folder = old.root.path();
        ensure!(
            location.is_absolute()
                && location.parent().is_some()
                && !location.starts_with(folder)
                && !folder.starts_with(location)
                && !same_path(location, folder),
            "Choose a separate program folder for Core Launcher."
        );
        let files = Batch::inspect(&old.root, &old.version, manifest)?;
        Ok(Self {
            old,
            location: location.to_owned(),
            files,
        })
    }

    fn finish(
        mut self,
        keys: &mut impl Registration,
        staged: &Path,
        programs: &Path,
        desktop: &Path,
    ) -> Result<()> {
        ensure!(
            Original::read(keys)? == self.old,
            "The original installation changed."
        );
        let native = Root::open(&self.location)?;
        let exe = native.child("minecraft-core.exe")?;
        verify_native(keys, &exe)?;
        let start = Root::open(programs)?;
        let shortcut = start.child("Core Launcher.lnk")?;
        ensure!(
            same_path(native.path(), &self.location)
                && native.child("Third-party notices.txt")?.is_file()
                && storage::sha256(&exe)? == storage::sha256(staged)?
                && points_to(&shortcut, &exe)?,
            "Windows did not finish registering Core Launcher."
        );

        let dir = self.old.root.path();
        let old_exe = dir.join(EXE);
        hold_shortcut(&mut self.files, &start, "Minecraft Core.lnk", &old_exe)?;
        let mut created = Batch::default();
        let startup = keys.get(RUN, "Minecraft Core")?;
        if desktop.is_dir() {
            let desktop = Root::open(desktop)?;
            if hold_shortcut(&mut self.files, &desktop, "Minecraft Core.lnk", &old_exe)? {
                // Never create a desktop shortcut if the user removed the old
                // one. An unrelated link already using the new name wins.
                let target = desktop.child("Core Launcher.lnk")?;
                if !target.try_exists()? {
                    let mut copy = tempfile::NamedTempFile::new_in(desktop.path())?;
                    std::io::copy(&mut fs::File::open(&shortcut)?, &mut copy)?;
                    let hash = storage::sha256(copy.path())?;
                    drop(copy.persist_noclobber(&target)?);
                    created.retain(&target, &hash)?;
                }
            }
        }

        let command = format!("\"{}\"", old_exe.display());
        let remove_startup = startup
            .as_ref()
            .is_some_and(|s| s == &command || s == &format!("{command} --start-minimized"));
        if let Err(error) = self.files.retire(|| keys.delete_key(REMOVE)) {
            created.retire(|| Ok(()))?;
            return Err(error);
        }
        // At this point the program is gone. These two remnants are optional
        // bookkeeping and cannot cause another Installed Apps entry.
        if remove_startup && keys.get(RUN, "Minecraft Core").ok() == Some(startup) {
            let _ = keys.delete_value(RUN, "Minecraft Core");
        }
        if keys
            .get(LEGACY, "InstallLocation")
            .ok()
            .flatten()
            .is_some_and(|path| same_path(Path::new(&path), dir))
        {
            let _ = keys.delete_key(LEGACY);
        }
        // Never traverse or recursively delete the install folder.
        for name in ["locales", "resources"] {
            let _ = fs::remove_dir(dir.join(name));
        }
        let _ = fs::remove_dir(dir);
        Ok(())
    }
}

pub(in crate::desktop) fn remove_owned_shortcut(folder: &Path, target: &Path) -> Result<()> {
    if folder.is_dir() {
        let mut files = Batch::default();
        hold_shortcut(
            &mut files,
            &Root::open(folder)?,
            "Core Launcher.lnk",
            target,
        )?;
        files.retire(|| Ok(()))?;
    }
    Ok(())
}

fn hold_shortcut(files: &mut Batch, folder: &Root, name: &str, target: &Path) -> Result<bool> {
    let path = folder.child(name)?;
    if !path.is_file() {
        return Ok(false);
    }
    let hash = storage::sha256(&path)?;
    if !points_to(&path, target).unwrap_or(false) {
        return Ok(false);
    }
    ensure!(
        files.retain(&path, &hash)?,
        "A shortcut changed during setup."
    );
    Ok(true)
}

#[cfg(test)]
mod tests;
