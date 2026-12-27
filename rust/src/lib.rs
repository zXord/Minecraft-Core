//! Core Launcher desktop services.
pub mod archive;
pub mod auth;
pub mod backup;
pub mod catalog;
pub mod client;
pub mod control;
#[cfg(feature = "desktop")]
pub mod desktop;
pub mod diagnostics;
#[cfg(feature = "desktop")]
mod folder_import;
pub mod install;
pub mod job;
pub mod management;
pub mod mods;
pub mod net;
pub mod packs;
pub mod panel;
pub mod players;
pub mod process;
pub mod profile;
pub mod properties;
pub mod runtime;
pub mod schedule;
pub mod storage;
pub mod transaction;
pub mod update;
#[cfg(windows)]
mod world_upgrade;

/// For isolated I/O regression tests run with a single test thread.
#[cfg(all(test, windows))]
pub(crate) fn test_io_counters()
-> std::io::Result<windows_sys::Win32::System::Threading::IO_COUNTERS> {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS,
    };
    let mut counters = IO_COUNTERS::default();
    // SAFETY: the current-process pseudo-handle is valid and the output is writable.
    if unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(counters)
}
