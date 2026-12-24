use super::*;
use crate::{job::PackStep, packs::volumes::Part};

#[derive(Debug)]
pub(super) enum Source {
    Zip(BTreeMap<String, archive::Member>),
    Loose {
        _temp: tempfile::TempDir,
        root: Root,
    },
}

impl Source {
    pub(super) fn open(path: &Path, job: &Job) -> Result<(Self, Vec<String>, Vec<Part>)> {
        let mut magic = [0u8; 8];
        fs::File::open(path)?.read_exact(&mut magic)?;
        if magic.starts_with(b"PK") {
            job.pack_step(PackStep::Verify);
            let (part, lock) = Part::read(path, job)?;
            job.pack_step(PackStep::Archive);
            let entries = archive::snapshot(lock.try_clone()?, job)?;
            part.verify(path)?;
            let names = entries.iter().map(|(name, _)| name.clone()).collect();
            Ok((Self::Zip(entries.into_iter().collect()), names, vec![part]))
        } else if magic.starts_with(b"Rar!\x1a\x07") {
            let temp = tempfile::tempdir()?;
            let root = Root::open(temp.path())?;
            job.pack_step(PackStep::Archive);
            let (files, parts) = crate::packs::rar::extract_parts(path, &root, job)?;
            Ok((Self::Loose { _temp: temp, root }, files, parts))
        } else {
            bail!("Unsupported archive type")
        }
    }
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Zip(_) => "ZIP",
            Self::Loose { .. } => "RAR",
        }
    }
    pub(super) fn size(&self, name: &str) -> Result<u64> {
        match self {
            Self::Zip(files) => Ok(files.get(name).context("Missing archive member")?.size),
            Self::Loose { root, .. } => Ok(root.child(name)?.metadata()?.len()),
        }
    }
    pub(super) fn bytes(&self, name: &str, limit: u64) -> Result<Vec<u8>> {
        match self {
            Self::Zip(files) => files
                .get(name)
                .context("Missing archive member")?
                .bytes(limit),
            Self::Loose { root, .. } => storage::bytes(&root.child(name)?, limit),
        }
    }
    pub(super) fn version(&self, jar: &str) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Zip(files) => files
                .get(jar)
                .context("Missing server JAR")?
                .nested("version.json", 1 << 20),
            Self::Loose { root, .. } => archive::member(&root.child(jar)?, "version.json", 1 << 20),
        }
    }
}
