use super::*;

#[derive(Clone, Copy, Default, Debug)]
pub struct Space {
    /// Additional bytes needed on the destination drive from review onwards.
    pub staged: u64,
    pub backup: u64,
    pub candidate: u64,
    pub reserve: u64,
    pub available: Option<u64>,
}
impl Space {
    /// A stopped file-only update journals changed paths in place. Only
    /// running Java needs a separate tree to isolate arbitrary mod writes.
    pub fn for_start(self, options: Start) -> Self {
        if options.running || options.test_before_update {
            return self;
        }
        Self {
            candidate: 0,
            reserve: 0,
            ..self
        }
        .with_reserve()
    }
    pub fn required(&self) -> u64 {
        self.staged
            .saturating_add(self.backup)
            .saturating_add(self.candidate)
            .saturating_add(self.reserve)
    }
    pub fn check(&self) -> Result<()> {
        if let Some(free) = self.available {
            ensure!(
                free >= self.required(),
                "Not enough free space. {} MiB required, {} MiB available.",
                self.required().div_ceil(1 << 20),
                free >> 20
            );
        }
        Ok(())
    }
    fn with_reserve(mut self) -> Self {
        // Same minimum and proportional operating reserve as the existing launcher.
        self.reserve = self.required().div_ceil(10).max(2 << 30);
        self
    }
    pub(in crate::packs) fn estimate(
        root: &Root,
        staged: u64,
        copy: bool,
        job: &Job,
    ) -> Result<Self> {
        let mut result = Self {
            staged,
            ..Default::default()
        };
        for (name, path) in archive::files(
            root,
            |name| {
                !transaction::internal(name)
                    && !name
                        .split('/')
                        .next()
                        .is_some_and(|n| n.eq_ignore_ascii_case("backups"))
            },
            job,
        )? {
            job.check()?;
            let size = path.metadata()?.len();
            if !name.ends_with("/session.lock") {
                result.backup = result.backup.saturating_add(size);
            }
            if copy
                && !name
                    .split('/')
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case("java"))
            {
                result.candidate = result.candidate.saturating_add(size);
            }
        }
        result.available = Self::free_at(root)?;
        Ok(result.with_reserve())
    }
    pub(crate) fn free_at(_root: &Root) -> Result<Option<u64>> {
        #[cfg(windows)]
        {
            let root = _root;
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
            let path = root
                .path()
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>();
            let mut free = 0;
            // SAFETY: the directory is NUL terminated and the output remains valid.
            if unsafe {
                GetDiskFreeSpaceExW(
                    path.as_ptr(),
                    &mut free,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error())
                    .context("Could not check available disk space");
            }
            Ok(Some(free))
        }
        #[cfg(not(windows))]
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destination_budget_uses_larger_of_two_gib_and_ten_percent() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        fs::write(root.dir("backups")?.child("other")?, b"ignored")?;
        fs::write(root.dir("java")?.child("release")?, b"java")?;
        fs::write(root.dir("world")?.child("level.dat")?, b"saved")?;
        let mut space = Space::estimate(&root, 10, true, &Job::default())?;
        assert_eq!(space.backup, 9);
        assert_eq!(space.candidate, 5);
        assert_eq!(space.required(), (2 << 30) + 24);
        space.available = Some(space.required() - 1);
        assert!(space.check().is_err());
        assert_eq!(
            Space {
                staged: 30_000_000_001,
                ..Default::default()
            }
            .with_reserve()
            .reserve,
            3_000_000_001
        );
        Ok(())
    }
}
