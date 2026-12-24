//! Only the current user's registrations. No shell commands, elevation,
//! recursive key deletion or registry paths supplied by the old launcher.
use anyhow::{Context, Result, ensure};
use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteKeyW, RegGetValueW,
    },
};

pub(super) trait Registration {
    fn get(&self, key: &str, name: &str) -> Result<Option<String>>;
    fn delete_key(&mut self, key: &str) -> Result<()>;
    fn delete_value(&mut self, key: &str, name: &str) -> Result<()>;

    fn read(&self, key: &str, name: &str) -> Result<String> {
        self.get(key, name)?
            .context("Incomplete Windows registration.")
    }
}

pub(super) struct CurrentUser;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn status(code: u32) -> Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32).into())
    }
}

impl Registration for CurrentUser {
    fn get(&self, key: &str, name: &str) -> Result<Option<String>> {
        let mut buf = vec![0u16; 32768];
        let mut size = std::mem::size_of_val(buf.as_slice()) as u32;
        // SAFETY: the inputs are NUL-terminated and the byte capacity is that
        // of the live writable buffer. REG_SZ does not expand variables.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        status(code)?;
        ensure!(
            size >= 2 && size.is_multiple_of(2),
            "Invalid registry value."
        );
        let s = &buf[..size as usize / 2];
        ensure!(
            s.last() == Some(&0) && !s[..s.len() - 1].contains(&0),
            "Invalid registry value."
        );
        Ok(Some(String::from_utf16(&s[..s.len() - 1])?))
    }

    fn delete_key(&mut self, key: &str) -> Result<()> {
        // SAFETY: the fixed key name is NUL-terminated for this call.
        status(unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(key).as_ptr()) })
    }

    fn delete_value(&mut self, key: &str, name: &str) -> Result<()> {
        // SAFETY: both strings live through the call. Only this value is removed.
        status(unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr())
        })
    }
}
