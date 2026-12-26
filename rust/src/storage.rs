//! All relative paths (including names received from hosts and archives) pass
//! through this boundary. Never use a manifest field as an absolute write path.
mod settings;
use anyhow::{Context, Result, bail, ensure};
use serde::{Serialize, de::DeserializeOwned};
pub(crate) use settings::Settings;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use unicode_normalization::is_nfc;

pub const JSON_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root(PathBuf);

/// Mark an already inspected Windows handle for deletion, or undo that
/// decision before closing it. This must never reopen a path by name.
#[cfg(windows)]
pub(crate) fn set_delete_on_close(file: &File, remove: bool) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: remove };
    // SAFETY: this owned handle was opened with DELETE. The disposition
    // structure and its exact byte count stay valid through the call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

pub fn simple_name(name: &str) -> Result<&str> {
    let invalid = name.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || name.encode_utf16().count() > 255
        || !is_nfc(name);
    ensure!(!invalid, "Invalid filename {name:?}");
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    ensure!(
        !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
        ),
        "Reserved filename"
    );
    for device in ["COM", "LPT"] {
        if let Some(digit) = stem.strip_prefix(device) {
            ensure!(
                !(digit.chars().count() == 1 && "0123456789¹²³".contains(digit)),
                "Reserved device"
            );
        }
    }
    Ok(name)
}

pub fn relative(name: &str) -> Result<&str> {
    ensure!(
        name.len() <= 4096 && name.encode_utf16().count() <= 1024 && name.split('/').count() <= 64,
        "Path too long"
    );
    for component in name.split('/') {
        simple_name(component)?;
    }
    Ok(name)
}

pub fn portable(path: &Path) -> Result<String> {
    let s = path
        .to_str()
        .context("Filename is not Unicode")?
        .replace(std::path::MAIN_SEPARATOR, "/");
    relative(&s)?;
    Ok(s)
}

pub fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Direct Win32 copy and move calls don't get std::fs's long-path handling.
/// Rebuild an already checked absolute path without resolving a new target.
/// Even a short root may have descendants past MAX_PATH in the staging tree.
#[cfg(windows)]
fn extended_path(path: &Path) -> Result<PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        bail!("Expected an absolute Windows path");
    };
    ensure!(
        parts.next() == Some(Component::RootDir),
        "Expected an absolute Windows path"
    );
    let mut out = OsString::from(r"\\?\");
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            out.push(format!("{}:", char::from(letter)))
        }
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
            out.push(r"UNC\");
            out.push(host);
            out.push(r"\");
            out.push(share);
        }
        _ => bail!("Unsupported Windows file path"),
    }
    for part in parts {
        let Component::Normal(name) = part else {
            bail!("Expected a normalized Windows file path");
        };
        out.push(r"\");
        out.push(name);
    }
    ensure!(
        !out.encode_wide().any(|c| c == 0),
        "Invalid Windows file path"
    );
    Ok(PathBuf::from(out))
}

#[cfg(windows)]
pub(crate) fn win32_file_path(path: &Path) -> Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    Ok(extended_path(path)?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect())
}

// tempfile calls SetFileAttributesW on its own name, then MoveFileExW on
// both names. Extend the directory before creating the temporary file too.
// Leave short paths alone, allowing room for the generated .tmp name.
fn temp_path(path: &Path) -> io::Result<std::borrow::Cow<'_, Path>> {
    #[cfg(windows)]
    if path.is_absolute() && path.as_os_str().len() >= 240 {
        return extended_path(path)
            .map(std::borrow::Cow::Owned)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e));
    }
    Ok(std::borrow::Cow::Borrowed(path))
}

pub(crate) fn temp_file_in(dir: &Path) -> io::Result<NamedTempFile> {
    NamedTempFile::new_in(temp_path(dir)?)
}

pub(crate) fn publish_new(temp: NamedTempFile, path: &Path) -> io::Result<File> {
    temp.persist_noclobber(temp_path(path)?)
        .map_err(|e| e.error)
}

#[cfg(all(test, windows))]
#[test]
fn win32_paths_extend_disk_and_network_names_without_resolving_parents() -> Result<()> {
    let tail = "level/".repeat(50) + "world.dat";
    for (prefix, expected) in [
        ("C:/data/", r"\\?\C:\data\"),
        (r"\\host\share\data\", r"\\?\UNC\host\share\data\"),
        (r"\\?\D:\data\", r"\\?\D:\data\"),
        (r"\\?\UNC\host\share\data\", r"\\?\UNC\host\share\data\"),
    ] {
        let suffix = tail.replace('/', r"\");
        let path = PathBuf::from(format!("{prefix}{suffix}"));
        let text = String::from_utf16(&win32_file_path(&path)?)?;
        assert_eq!(text, format!("{expected}{suffix}\0"));
    }
    for invalid in ["relative", r"C:relative", r"C:\data\..\x", "C:\\data\\x\0y"] {
        assert!(win32_file_path(Path::new(invalid)).is_err());
    }
    Ok(())
}

// GetFinalPathNameByHandleW returns a verbatim prefix, even if the input
// path was ordinary. Compare components without dropping the long-path
// prefix for actual I/O, folding case or resolving a different entry.
#[cfg(windows)]
pub(crate) fn same_windows_target(resolved: &Path, expected: &Path) -> bool {
    use std::path::{Component, Prefix};
    let (mut a, mut b) = (resolved.components(), expected.components());
    let (Some(Component::Prefix(a_root)), Some(Component::Prefix(b_root))) = (a.next(), b.next())
    else {
        return false;
    };
    let same_root = match (a_root.kind(), b_root.kind()) {
        (Prefix::VerbatimDisk(x), Prefix::Disk(y)) | (Prefix::Disk(y), Prefix::VerbatimDisk(x)) => {
            x == y
        }
        (Prefix::VerbatimUNC(host, share), Prefix::UNC(other, folder))
        | (Prefix::UNC(other, folder), Prefix::VerbatimUNC(host, share)) => {
            host == other && share == folder
        }
        (x, y) => x == y,
    };
    same_root && Iterator::eq(a, b)
}

#[cfg(windows)]
pub(crate) fn single_link(file: &File) -> Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file remains open and info is a writable structure for this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(info.nNumberOfLinks == 1)
}

#[cfg(windows)]
pub(crate) fn check_open_file(file: &File, path: &Path) -> Result<()> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

    ensure!(
        crate::storage::single_link(file)?,
        "Expected a single regular file at {}",
        path.display()
    );
    // A directory could have been replaced with a junction since enumeration.
    // Compare the resolved target of this very handle with the enumerated path.
    let mut buffer = [0u16; 512];
    let mut long = Vec::new();
    let mut wide = buffer.as_mut_slice();
    loop {
        // SAFETY: file owns a live handle and wide has the stated writable length.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                wide.as_mut_ptr(),
                wide.len() as u32,
                0,
            )
        } as usize;
        if count == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if count < wide.len() {
            let resolved = PathBuf::from(OsString::from_wide(&wide[..count]));
            ensure!(
                same_windows_target(&resolved, path),
                "File moved: {}",
                path.display()
            );
            return Ok(());
        }
        ensure!(count <= 32768, "File path too long");
        long.resize(count + 1, 0);
        wide = &mut long;
    }
}

#[cfg(not(windows))]
pub(crate) fn check_open_file(file: &File, path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let handle = file.metadata()?;
    let entry = fs::symlink_metadata(path)?;
    ensure!(
        handle.nlink() == 1
            && (entry.dev(), entry.ino()) == (handle.dev(), handle.ino())
            && fs::canonicalize(path)? == path,
        "File changed or linked: {}",
        path.display()
    );
    Ok(())
}

fn unique_file(path: &Path) -> Result<bool> {
    #[cfg(windows)]
    {
        single_link(&File::open(path)?)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(path.metadata()?.nlink() == 1)
    }
}

pub fn optional_meta(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(!linked(&meta), "Linked path is unsafe: {}", path.display());
            Ok(Some(meta))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Cannot inspect {}", path.display())),
    }
}

impl Root {
    pub fn open(dir: &Path) -> Result<Self> {
        ensure!(dir.is_absolute(), "Select an absolute folder");
        let root =
            dunce::canonicalize(dir).with_context(|| format!("Cannot open {}", dir.display()))?;
        ensure!(
            root.parent().is_some() && root.is_dir(),
            "Select a subfolder"
        );
        Ok(Self(root))
    }
    pub fn create(dir: &Path) -> Result<Self> {
        ensure!(
            dir.is_absolute() && dir.parent().is_some(),
            "Select a subfolder"
        );
        fs::create_dir_all(dir)?;
        Self::open(dir)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn child(&self, name: &str) -> Result<PathBuf> {
        relative(name)?;
        let mut path = self.0.clone();
        let mut parts = name.split('/').peekable();
        while let Some(part) = parts.next() {
            path.push(part);
            if let Some(meta) = optional_meta(&path)? {
                if meta.is_file() {
                    ensure!(
                        parts.peek().is_none() && unique_file(&path)?,
                        "Expected a single regular file at {}",
                        path.display()
                    );
                } else {
                    ensure!(meta.is_dir(), "Unsupported file type");
                }
            }
        }
        Ok(path)
    }
    pub fn dir(&self, name: &str) -> Result<Self> {
        let path = self.child(name)?;
        fs::create_dir_all(&path)?;
        let actual = Self::open(&self.child(name)?)?;
        let inside = actual.path().starts_with(self.path());
        #[cfg(windows)]
        let inside = inside || same_windows_target(actual.path(), &path);
        ensure!(inside, "Folder escaped its parent");
        Ok(actual)
    }
    pub fn guard(&self, name: &str) -> Result<File> {
        let path = self.child(name)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .truncate(false)
            .create(true)
            .open(&path)?;
        file.try_lock()
            .map_err(|_| anyhow::anyhow!("{} is already in use", self.path().display()))?;
        Ok(file)
    }
}

pub fn bytes(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let file = File::open(path).with_context(|| format!("Cannot read {}", path.display()))?;
    ensure!(
        file.metadata()?.len() <= limit,
        "File too large: {}",
        path.display()
    );
    file.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "File grew beyond limit");
    Ok(data)
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let data = bytes(path, JSON_LIMIT)?;
    serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data))
        .with_context(|| format!("Invalid JSON in {}", path.display()))
}

pub fn read_or_default<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    if optional_meta(path)?.is_none() {
        Ok(T::default())
    } else {
        read_json(path)
    }
}

pub fn atomic(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    atomic_if(path, |file| {
        write(file)?;
        Ok(true)
    })?;
    Ok(())
}

/// Returning false discards the partial file without publishing it. A cache
/// miss can then fall back to the provider without masking a real I/O error.
pub(crate) fn atomic_if(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<bool>,
) -> Result<bool> {
    if let Some(meta) = optional_meta(path)? {
        ensure!(
            meta.is_file() && !meta.permissions().readonly() && unique_file(path)?,
            "Cannot overwrite {}",
            path.display()
        );
    }
    let dir = path.parent().context("No parent directory")?;
    let mut temp = temp_file_in(dir)?;
    if !write(temp.as_file_mut())? {
        return Ok(false);
    }
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    temp.persist(temp_path(path)?)
        .map_err(|e| e.error)
        .with_context(|| format!("Cannot save {}", path.display()))?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(true)
}

pub fn write_bytes(path: &Path, data: &[u8]) -> Result<()> {
    atomic(path, |f| Ok(f.write_all(data)?))
}

pub fn write_json(path: &Path, data: &impl Serialize) -> Result<()> {
    let encoded = encode_json(data)?;
    write_bytes(path, &encoded)
}

fn encode_json(data: &impl Serialize) -> Result<Vec<u8>> {
    let encoded = serde_json::to_vec_pretty(data)?;
    ensure!(
        encoded.len() as u64 <= JSON_LIMIT,
        "JSON exceeds size limit"
    );
    Ok(encoded)
}

/// The stamp belongs to the bytes we published, even when another app
/// replaces the file immediately after the atomic rename.
pub(crate) fn write_settings(path: &Path, data: &impl Serialize) -> Result<String> {
    let encoded = encode_json(data)?;
    write_bytes(path, &encoded)?;
    Ok(hex::encode(Sha256::digest(&encoded)))
}

pub fn sha256(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(hex::encode(digest.finalize()))
}

pub fn fingerprint(path: &Path) -> Result<Option<String>> {
    match optional_meta(path)? {
        None => Ok(None),
        Some(m) if m.is_file() => Ok(Some(sha256(path)?)),
        Some(_) => bail!("Expected a file at {}", path.display()),
    }
}

/// Accept Windows shell paths that only differ in capitalization, and only
/// when both names really resolve to the same entry. NTFS can be case sensitive.
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let normalized = |s: &str| s.replace('/', "\\").to_lowercase();
    cfg!(windows)
        && a.to_str()
            .zip(b.to_str())
            .is_some_and(|(left, right)| normalized(left) == normalized(right))
        && matches!(
              (dunce::canonicalize(a), dunce::canonicalize(b)),
              (Ok(left), Ok(right)) if left == right
        )
}

pub fn overlaps(a: &Path, b: &Path) -> bool {
    let key = |p: &Path| {
        let path = dunce::canonicalize(p).unwrap_or_else(|_| p.into());
        if cfg!(windows) {
            PathBuf::from(path.to_string_lossy().to_lowercase())
        } else {
            path
        }
    };
    let (a, b) = (key(a), key(b));
    let contains = |outer: &Path, inner: &Path| {
        if inner.starts_with(outer) {
            return true;
        }
        #[cfg(windows)]
        {
            inner.ancestors().any(|p| same_windows_target(p, outer))
        }
        #[cfg(not(windows))]
        {
            false
        }
    };
    contains(&a, &b) || contains(&b, &a)
}

/// Some older instances contain truncated optional JSON files. Only recover
/// malformed syntax. A well-formed document with an unknown schema could
/// carry important newer settings, and must not be replaced with defaults.
pub(crate) fn legacy_settings<T: DeserializeOwned + Default>(path: &Path) -> Result<(T, bool)> {
    Settings::open(path)?.legacy()
}

pub(crate) fn preserve_unreadable(root: &Root, name: &str, expected: Option<&str>) -> Result<()> {
    let file = root.child(name)?;
    let raw = bytes(&file, JSON_LIMIT)?;
    let hash = hex::encode(Sha256::digest(&raw));
    ensure!(
        Some(hash.as_str()) == expected,
        "{name} changed while recovering settings"
    );
    if raw.is_empty() {
        return Ok(());
    }
    let path = root.child(&format!("{name}.unreadable-{}", &hash[..12]))?;
    if !path.try_exists()? {
        let mut temp = temp_file_in(path.parent().context("Missing parent")?)?;
        temp.write_all(&raw)?;
        temp.as_file().sync_all()?;
        if let Err(e) = publish_new(temp, &path)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
    }
    ensure!(
        bytes(&path, JSON_LIMIT)? == raw,
        "Cannot preserve the original {name}. The recovery filename is in use."
    );
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn long_temp_paths_support_atomic_replace_cancel_and_no_clobber() -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let deep = root.dir(&["profiles".repeat(18), "servers".repeat(19)].join("/"))?;
    for (folder, name) in [
        (&deep, "journal.json".to_owned()),
        (&root, "configuration".repeat(19) + ".toml"),
    ] {
        let file = folder.child(&name)?;
        assert!(file.as_os_str().encode_wide().count() >= 260);
        write_bytes(&file, b"old")?;
        assert!(!atomic_if(&file, |w| {
            w.write_all(b"incomplete")?;
            Ok(false)
        })?);
        assert_eq!(fs::read(&file)?, b"old");
        write_bytes(&file, b"new")?;
        let stage = temp_file_in(folder.path())?;
        assert!(temp_path(&file)?.to_string_lossy().starts_with(r"\\?\"));
        if folder == &deep {
            assert!(stage.path().to_string_lossy().starts_with(r"\\?\"));
        }
        let err = publish_new(stage, &file).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&file)?, b"new");
    }
    let extra = deep.child("new.zip")?;
    let mut stage = temp_file_in(deep.path())?;
    stage.write_all(b"complete")?;
    drop(publish_new(stage, &extra)?);
    assert_eq!(fs::read(extra)?, b"complete");
    assert_eq!(fs::read_dir(deep.path())?.count(), 2);
    Ok(())
}
