//! Native Windows notifications are available to the per-user installation.
//! Only the installer invokes registration. The portable binary excludes this
//! entire module and never changes shortcuts or notification registration.
use super::installer::original::{registered_executable, remove_owned_shortcut};
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
    Win32::{
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile,
                StructuredStorage::PROPVARIANT,
            },
            WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT,
            PropertiesSystem::{IPropertyStore, PSCoerceToCanonicalValue},
            SHGetKnownFolderPath, ShellLink,
        },
    },
    core::{HSTRING, Interface},
};

const APP_ID: &str = "MinecraftCore.Rust";

pub(super) struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);
impl Apartment {
    pub(super) fn start() -> Result<Self> {
        // SAFETY: Called at process initialization or on a dedicated thread.
        // Every successful initialization is balanced by Drop on that thread.
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED)?;
        }
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: PhantomData makes this guard neither Send nor Sync.
        unsafe {
            RoUninitialize();
        }
    }
}

pub(super) fn make_link(exe: &Path, path: &Path) -> Result<()> {
    let executable = HSTRING::from(exe.as_os_str());
    let directory = HSTRING::from(
        exe.parent()
            .context("Missing installation folder")?
            .as_os_str(),
    );
    let target = HSTRING::from(path.as_os_str());
    let mut id = PROPVARIANT::from(APP_ID);
    // SAFETY: COM is initialized on this thread. The wide strings and property
    // value outlive every call, and the COM interfaces never cross threads.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&executable)?;
        link.SetWorkingDirectory(&directory)?;
        link.SetIconLocation(&executable, 0)?;
        let store: IPropertyStore = link.cast()?;
        PSCoerceToCanonicalValue(&PKEY_AppUserModel_ID, &mut id)?;
        store.SetValue(&PKEY_AppUserModel_ID, &id)?;
        store.Commit()?;
        link.cast::<IPersistFile>()?.Save(&target, true)?;
    }
    Ok(())
}

pub(super) fn points_to(shortcut: &Path, exe: &Path) -> Result<bool> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::{System::Com::STGM_READ, UI::Shell::SLGP_RAWPATH};
    let mut buf = vec![0u16; 32768];
    let path = HSTRING::from(shortcut.as_os_str());
    // SAFETY: COM is initialized by the caller. Read the stored path without
    // invoking Resolve, which may search or rewrite unrelated shortcuts.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&path, STGM_READ)?;
        link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
    }
    let end = buf
        .iter()
        .position(|c| *c == 0)
        .context("Long shortcut target")?;
    let target = PathBuf::from(std::ffi::OsString::from_wide(&buf[..end]));
    Ok(crate::storage::same_path(&target, exe))
}

pub(super) fn known_folder(id: &windows::core::GUID) -> Result<PathBuf> {
    // SAFETY: The shell allocates the path. Copy it before releasing it.
    let folder = unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        PathBuf::from(path?)
    };
    Ok(folder)
}

pub fn register_installed_shortcut() -> Result<()> {
    let appdata = std::env::var_os("APPDATA").context("Missing Windows profile")?;
    ensure!(
        crate::update::installed(&PathBuf::from(appdata).join(super::native::PROFILE)),
        "Use the installed version"
    );
    let _apt = Apartment::start()?;
    let start = crate::storage::Root::open(&known_folder(&FOLDERID_Programs)?)?;
    make_link(
        &std::env::current_exe()?,
        &start.child("Core Launcher.lnk")?,
    )
}

pub fn unregister_installed_shortcuts() -> Result<()> {
    let _apt = Apartment::start()?;
    let exe = registered_executable()?;
    for id in [FOLDERID_Programs, FOLDERID_Desktop] {
        remove_owned_shortcut(&known_folder(&id)?, &exe)?;
    }
    Ok(())
}

fn payload(message: &str) -> Result<ToastNotification> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(r#"<toast><visual><binding template="ToastGeneric"><text>Mod Now Available</text><text/></binding></visual><audio silent="true"/></toast>"#))?;
    let text = message
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect::<String>();
    let node = xml.CreateTextNode(&HSTRING::from(text))?;
    xml.GetElementsByTagName(&HSTRING::from("text"))?
        .Item(1)?
        .AppendChild(&node)?;
    Ok(ToastNotification::CreateToastNotification(&xml)?)
}

pub(super) fn show(profile: &Path, message: &str) -> Result<()> {
    ensure!(
        crate::update::installed(profile),
        "Notifications need the installed app"
    );
    let _apt = Apartment::start()?;
    let toast = payload(message)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
    Ok(())
}

#[cfg(test)]
mod tests;
