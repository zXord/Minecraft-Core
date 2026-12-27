use std::{ffi::c_void, mem, path::Path};
use windows_sys::Win32::{
    Foundation::FreeLibrary,
    Storage::CloudFilters::{
        CF_HARDLINK_POLICY_NONE, CF_SYNC_ROOT_INFO_STANDARD, CF_SYNC_ROOT_STANDARD_INFO,
    },
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

// Some Windows Server installations have no Cloud Files API at all. Resolve
// the read-only query from System32 only, so these systems can still start.
// Do not try making links in the world: testing brand new files on a synced
// volume says nothing about whether the provider allows linking placeholders.
fn policy(path: &Path) -> Option<i32> {
    type Query = unsafe extern "system" fn(*const u16, i32, *mut c_void, u32, *mut u32) -> i32;
    let path = crate::storage::win32_file_path(path).ok()?;
    let dll = windows_sys::core::w!("cldapi.dll");
    // CF_SYNC_ROOT_STANDARD_INFO ends with a variable length identity.
    let mut data = [0u64; 1024];
    let mut written = 0u32;
    // SAFETY: the real system ABI, a NUL-terminated path and a writable,
    // aligned buffer live through the call. Release the DLL after the query.
    let result = unsafe {
        let module = LoadLibraryExW(dll, std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() {
            return None;
        }
        let query = GetProcAddress(module, c"CfGetSyncRootInfoByPath".as_ptr().cast());
        let result = query.map(|func| {
            let query: Query = mem::transmute(func);
            query(
                path.as_ptr(),
                CF_SYNC_ROOT_INFO_STANDARD,
                data.as_mut_ptr().cast(),
                mem::size_of_val(&data) as u32,
                &mut written,
            )
        });
        FreeLibrary(module);
        result?
    };
    if result < 0 || written as usize <= mem::offset_of!(CF_SYNC_ROOT_STANDARD_INFO, ProviderStatus)
    {
        return None;
    }
    // SAFETY: the returned structure includes HardLinkPolicy, fits in data
    // and has no alignment stricter than u64.
    Some(unsafe { (*data.as_ptr().cast::<CF_SYNC_ROOT_STANDARD_INFO>()).HardLinkPolicy })
}

pub(super) fn restricted(path: &Path) -> bool {
    policy(path) == Some(CF_HARDLINK_POLICY_NONE)
}

pub(super) fn synced(path: &Path) -> bool {
    policy(path).is_some()
}
