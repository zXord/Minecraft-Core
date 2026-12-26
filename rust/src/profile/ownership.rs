//! Evidence written only for a new game directory after a successful setup.
//! An imported path, a copy or a replacement at the same location isn't ours.
use super::*;
use crate::storage::optional_meta;
use std::io::Write;

const RECEIPT: &str = "createdFolder";
pub(super) const MARKER: &str = ".minecraft-core-state/folder-owner";

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub(crate) struct FolderId {
    volume: u64,
    index: u64,
    created: u64,
}

impl FolderId {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        ensure!(path.parent().is_some(), "Choose a dedicated folder.");
        Self::read_parent(path)
    }

    pub(super) fn same_drive(&self, parent: &Self) -> bool {
        self.volume == parent.volume
    }

    // A drive root can be the selected parent, never the game directory.
    pub(super) fn read_parent(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "Check the folder path.");
        ensure!(
            optional_meta(path)?.is_some_and(|m| m.is_dir()),
            "Folder unavailable."
        );
        ensure!(
            crate::storage::same_path(&dunce::canonicalize(path)?, path),
            "The folder path changed."
        );
        #[cfg(windows)]
        {
            use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
            use windows_sys::Win32::Storage::FileSystem::{
                BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
                GetFileInformationByHandle,
            };
            let handle = fs::OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: handle stays open throughout and info is valid writable storage.
            if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            ensure!(
                info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                "Linked folder."
            );
            let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
            ensure!(index != 0, "This drive has no stable folder identifiers.");
            Ok(Self {
                volume: info.dwVolumeSerialNumber.into(),
                index,
                created: (u64::from(info.ftCreationTime.dwHighDateTime) << 32)
                    | u64::from(info.ftCreationTime.dwLowDateTime),
            })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = fs::symlink_metadata(path)?;
            Ok(Self {
                volume: m.dev(),
                index: m.ino(),
                created: 0,
            })
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    path: PathBuf,
    folder: FolderId,
    instance: String,
    kind: Kind,
    token: String,
}

impl Instance {
    /// Transfer an existing creation receipt, never grant one to an imported
    /// directory. The launcher marker must still belong to the same profile.
    pub(super) fn at_new_location(
        &self,
        path: PathBuf,
        from: &FolderId,
        to: &FolderId,
    ) -> Result<Self> {
        let mut next = self.clone();
        next.path = path;
        ensure!(
            FolderId::read(&next.path)? == *to,
            "The destination changed."
        );
        if let Some(value) = self.extra.get(RECEIPT) {
            let mut proof = Receipt::deserialize(value)?;
            ensure!(
                proof.path == self.path && proof.folder == *from,
                "The original folder changed."
            );
            proof.path = next.path.clone();
            proof.folder = to.clone();
            next.extra
                .insert(RECEIPT.into(), serde_json::to_value(proof)?);
            next.created_folder()?;
        }
        Ok(next)
    }

    pub(crate) fn has_receipt(&self) -> bool {
        self.extra.contains_key(RECEIPT)
    }

    /// Keep a usable game even on drives that can't provide a reliable ID.
    /// Without both pieces of evidence the uninstaller always keeps the folder.
    pub(crate) fn record_creation(&mut self, original: Option<&FolderId>) {
        if let Some(folder) = original
            && let Ok(value) = self.receipt(folder)
        {
            self.extra.insert(RECEIPT.into(), value);
        }
    }

    fn receipt(&self, original: &FolderId) -> Result<Value> {
        let root = self.base_root()?;
        let folder = FolderId::read(&self.path)?;
        ensure!(&folder == original, "The new game folder changed.");
        root.dir(".minecraft-core-state")?;
        let token = Uuid::new_v4().to_string();
        let mut file = File::create_new(root.child(MARKER)?)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        Ok(serde_json::to_value(Receipt {
            path: self.path.clone(),
            instance: self.id.clone(),
            kind: self.kind,
            folder,
            token,
        })?)
    }

    pub(crate) fn created_folder(&self) -> Result<FolderId> {
        let value = self.extra.get(RECEIPT).context("No folder receipt")?;
        let proof: Receipt = serde_json::from_value(value.clone())?;
        ensure!(
            proof.instance == self.id
                && proof.kind == self.kind
                && proof.path == self.path
                && Uuid::parse_str(&proof.token).is_ok()
                && FolderId::read(&self.path)? == proof.folder
                && crate::storage::bytes(&self.base_root()?.child(MARKER)?, 64)?
                    == proof.token.as_bytes(),
            "The game folder can no longer be verified."
        );
        Ok(proof.folder)
    }
}
