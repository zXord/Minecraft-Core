//! File actions use the native Recycle Bin. Never fall back to remove_file.
use anyhow::Result;
use std::{fs::File, path::Path};

#[cfg(windows)]
pub(super) fn send(path: &Path, file: &File) -> Result<()> {
    use anyhow::{Context, ensure};
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            UI::Shell::{
                FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD,
                FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem,
                SHCreateItemFromParsingName, SHQUERYRBINFO, SHQueryRecycleBinW,
            },
        },
        core::PCWSTR,
    };
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    let drive = path.ancestors().last().context("Missing drive")?;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let drive = wide(drive);
    let name = wide(path);
    ensure!(
        drive.len() == 4 && drive[1] == b':' as u16,
        "Open this folder to delete files on a network drive"
    );
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: Created on this worker only after successful COM initialization.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: Both UTF-16 paths are NUL terminated and outlive these calls.
    // This dedicated worker drops all shell objects before the apartment.
    unsafe {
        ensure!(
            GetDriveTypeW(drive.as_ptr()) == 3,
            "Open this folder to delete files on a removable or network drive"
        );
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        SHQueryRecycleBinW(PCWSTR(drive.as_ptr()), &mut info)
            .context("The Recycle Bin is unavailable on this drive")?;
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOperationFlags(
            FOFX_RECYCLEONDELETE
                | FOFX_ADDUNDORECORD
                | FOF_NOERRORUI
                | FOFX_EARLYFAILURE
                | FOF_SILENT
                | FOF_WANTNUKEWARNING,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
        op.DeleteItem(&item, None)?;
        crate::storage::check_open_file(file, path)?;
        op.PerformOperations()?;
        ensure!(
            !op.GetAnyOperationsAborted()?.as_bool() && !path.try_exists()?,
            "Windows couldn't move this screenshot to the Recycle Bin"
        );
    }
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn send(_path: &Path, _file: &File) -> Result<()> {
    anyhow::bail!("Open the screenshots folder to move this image to the trash")
}
