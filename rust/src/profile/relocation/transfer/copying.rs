//! Count transferred bytes even when one large world archive dominates
//! the move. A destination file that appears mid-copy must never be replaced.
use super::*;
use std::sync::Mutex;

pub(super) struct Meter<'a> {
    job: &'a Job,
    total: u64,
    done: Mutex<u64>,
}

impl<'a> Meter<'a> {
    pub(super) fn new(job: &'a Job, total: u64) -> Self {
        let meter = Self {
            job,
            total,
            done: Mutex::new(0),
        };
        meter.advance(0);
        meter
    }

    pub(super) fn advance(&self, bytes: u64) {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        *done = done.saturating_add(bytes);
        self.job
            .report("Copying and checking files", *done, self.total);
    }

    // Preserve Windows metadata and streams. CopyFileEx reports cumulative
    // bytes for this file. Account only for new bytes in the main stream.
    #[cfg(windows)]
    pub(super) fn copy(&self, from: &Path, to: &Path, size: u64) -> Result<u64> {
        use std::{
            ffi::c_void,
            os::windows::ffi::OsStrExt,
            sync::atomic::{AtomicU64, Ordering},
        };
        use windows_sys::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                COPY_FILE_FAIL_IF_EXISTS, CopyFileExW, PROGRESS_CANCEL, PROGRESS_CONTINUE,
            },
        };

        struct FileProgress<'a> {
            meter: &'a Meter<'a>,
            reported: AtomicU64,
            size: u64,
        }
        unsafe extern "system" fn progress(
            _: i64,
            _: i64,
            _: i64,
            bytes: i64,
            stream: u32,
            _: u32,
            _: HANDLE,
            _: HANDLE,
            data: *const c_void,
        ) -> u32 {
            // SAFETY: CopyFileExW below is synchronous. The callback borrows
            // the caller's live FileProgress for this invocation only.
            let file = unsafe { &*data.cast::<FileProgress>() };
            if file.meter.job.check().is_err() {
                return PROGRESS_CANCEL;
            }
            if stream == 1 && bytes > 0 {
                let now = (bytes as u64).min(file.size);
                let previous = file.reported.fetch_max(now, Ordering::Relaxed);
                if now > previous {
                    file.meter.advance(now - previous);
                }
            }
            PROGRESS_CONTINUE
        }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let (source, dest) = (wide(from), wide(to));
        let counter = FileProgress {
            meter: self,
            reported: AtomicU64::new(0),
            size,
        };
        // Many tiny files can report as soon as they're checked. Use native
        // progress callbacks for large files so cancellation still responds.
        let mut callback: windows_sys::Win32::Storage::FileSystem::LPPROGRESS_ROUTINE = None;
        if size >= 8 * 1024 * 1024 {
            callback = Some(progress);
        }
        // SAFETY: both paths are NUL terminated, and all inputs remain
        // alive until the OS has returned and stopped calling progress.
        let copied = unsafe {
            CopyFileExW(
                source.as_ptr(),
                dest.as_ptr(),
                callback,
                std::ptr::from_ref(&counter).cast(),
                std::ptr::null_mut(),
                COPY_FILE_FAIL_IF_EXISTS,
            )
        };
        if copied == 0 {
            let error = std::io::Error::last_os_error();
            self.job.check()?;
            return Err(error.into());
        }
        Ok(counter.reported.into_inner())
    }

    #[cfg(not(windows))]
    pub(super) fn copy(&self, from: &Path, to: &Path, _: u64) -> Result<u64> {
        use std::io::Write;
        let mut source = File::open(from)?;
        let mut output = File::create_new(to)?;
        let mut chunk = vec![0u8; 128 * 1024];
        loop {
            self.job.check()?;
            let bytes = source.read(&mut chunk)?;
            if bytes == 0 {
                break;
            }
            output.write_all(&chunk[..bytes])?;
        }
        let meta = source.metadata()?;
        output.set_permissions(meta.permissions())?;
        output.set_modified(meta.modified()?)?;
        Ok(0)
    }
}
