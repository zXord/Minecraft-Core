use super::*;
use windows::{Win32::System::Com::STGM_READ, core::BSTR};

#[test]
fn uninstall_only_removes_shortcuts_for_this_executable() -> Result<()> {
    let _apt = Apartment::start()?;
    let dir = tempfile::tempdir()?;
    let exe = std::env::current_exe()?;
    let other = dir.path().join("other.exe");
    std::fs::write(&other, "other")?;
    let link = dir.path().join("Core Launcher.lnk");
    make_link(&exe, &link)?;
    remove_owned_shortcut(dir.path(), &other)?;
    assert!(link.is_file());
    remove_owned_shortcut(dir.path(), &exe)?;
    assert!(!link.exists());
    remove_owned_shortcut(dir.path(), &exe)?;
    Ok(())
}

#[test]
fn shortcut_carries_application_identity_and_cannot_be_registered_by_preview() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("Core Launcher.lnk");
    let exe = std::env::current_exe()?;
    assert!(!crate::update::installed(folder.path()));
    let _apt = Apartment::start()?;
    make_link(&exe, &path)?;
    let wide = HSTRING::from(path.as_os_str());
    // SAFETY: All COM objects belong to this test's initialized thread.
    let value = unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&wide, STGM_READ)?;
        link.cast::<IPropertyStore>()?
            .GetValue(&PKEY_AppUserModel_ID)?
    };
    assert_eq!(BSTR::try_from(&value)?.to_string(), APP_ID);
    Ok(())
}

#[test]
fn notification_uses_literal_untrusted_titles_and_is_silent() -> Result<()> {
    let _apt = Apartment::start()?;
    let message = "Test <b> & </text><image src='x'/>";
    let toast = payload(message)?;
    let xml = toast.Content()?.GetXml()?.to_string();
    assert!(
        xml.contains("&lt;b&gt;") && xml.contains("&amp;") && xml.contains("silent=\"true\""),
        "{xml}"
    );
    assert!(!xml.contains("<image"));
    Ok(())
}
