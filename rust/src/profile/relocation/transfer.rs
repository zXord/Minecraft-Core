//! Cross-volume moves publish a verified temporary tree. The old tree
//! stays in place until the registration is durable. Cleanup is restricted
//! to the original inventory, never a recursive delete of the selected path.
use super::*;
use crate::storage::{linked, portable};
use std::io::Read;
mod copying;

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    size: u64,
    modified: std::time::SystemTime,
}

#[derive(Default, PartialEq, Eq)]
struct Tree {
    dirs: Vec<String>,
    files: Vec<Entry>,
}

fn inspect_tree(folder: &Path, job: &Job, collect: bool) -> Result<Tree> {
    let mut tree = Tree::default();
    for entry in walkdir::WalkDir::new(folder)
        .follow_links(false)
        .follow_root_links(false)
    {
        job.check()?;
        let entry = entry?;
        let meta = entry.metadata()?;
        ensure!(
            !linked(&meta) && (meta.is_file() || meta.is_dir()),
            "A linked or unsupported file cannot be moved. Check {}.",
            entry.path().display()
        );
        if entry.depth() == 0 {
            continue;
        }
        if entry.depth() > 2
            && entry.file_name().eq_ignore_ascii_case("folder-owner")
            && entry.path().ends_with(ownership::MARKER)
        {
            anyhow::bail!("This folder contains a second Core profile. Move it separately first.");
        }
        if meta.is_file() && entry.file_name().eq_ignore_ascii_case("session.lock") {
            File::open(entry.path())?
                .try_lock_shared()
                .context("Close the open world first.")?;
        }
        if collect {
            let name = portable(entry.path().strip_prefix(folder)?)?;
            if meta.is_dir() {
                tree.dirs.push(name);
            } else {
                #[cfg(windows)]
                ensure!(
                    !meta.permissions().readonly(),
                    "{name} is read-only. Keep it on this drive or make it writable first."
                );
                tree.files.push(Entry {
                    name,
                    size: meta.len(),
                    modified: meta.modified()?,
                });
            }
        }
    }
    tree.dirs.sort_unstable();
    tree.files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(tree)
}

pub(super) fn check_tree(folder: &Path, job: &Job) -> Result<()> {
    inspect_tree(folder, job, false).map(drop)
}

fn compare(source: &File, destination: &File, entry: &Entry, job: &Job) -> Result<()> {
    let meta = source.metadata()?;
    ensure!(
        meta.len() == entry.size
            && meta.modified()? == entry.modified
            && destination.metadata()?.len() == entry.size,
        "{CHANGED}"
    );
    let (mut a, mut b) = (source, destination);
    let size = entry.size.min(128 * 1024) as usize;
    let (mut from, mut to) = (vec![0; size], vec![0; size]);
    let mut remaining = entry.size;
    while remaining != 0 {
        job.check()?;
        let n = remaining.min(size as u64) as usize;
        a.read_exact(&mut from[..n])?;
        b.read_exact(&mut to[..n])?;
        ensure!(from[..n] == to[..n], "The copy of {} differs.", entry.name);
        remaining -= n as u64;
    }
    Ok(())
}

/// TempDir normally cleans up whatever occupies the temporary path. Only
/// let it do so while it still points at the directory created by this move.
struct Scratch {
    dir: Option<tempfile::TempDir>,
    folder: FolderId,
    root: Root,
}

impl Scratch {
    fn create(parent: &Path) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(".core-move-")
            .tempdir_in(parent)?;
        let root = Root::open(dir.path())?;
        let folder = FolderId::read(root.path())?;
        Ok(Self {
            dir: Some(dir),
            folder,
            root,
        })
    }
    fn path(&self) -> &Path {
        self.root.path()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take()
            && FolderId::read(dir.path()).as_ref().ok() != Some(&self.folder)
        {
            let _ = dir.keep();
        }
    }
}

pub(super) struct Staged {
    temp: Scratch,
    tree: Tree,
}

impl Staged {
    pub(super) fn copy(plan: &Review, job: &Job) -> Result<Self> {
        let root = plan.item.base_root()?;
        let tree = inspect_tree(root.path(), job, true)?;
        let parent = plan.destination().parent().context(CHANGED)?;
        let temp = Scratch::create(parent)?;
        let stage = &temp.root;
        let total = tree
            .files
            .iter()
            .try_fold(0u64, |n, entry| n.checked_add(entry.size))
            .context("The client is too large to move.")?;
        if let Some(available) = crate::packs::plan::Space::free_at(stage)? {
            ensure!(
                available >= total,
                "There isn't enough free space. Choose another drive."
            );
        }
        for name in &tree.dirs {
            job.check()?;
            fs::create_dir(stage.child(name)?)?;
        }
        let progress = copying::Meter::new(job, total);
        crate::job::files::parallel(0..tree.files.len(), job, |i| {
            let entry = &tree.files[i];
            let path = root.child(&entry.name)?;
            let out = stage.child(&entry.name)?;
            ensure!(optional_meta(&out)?.is_none(), "{CHANGED}");
            let source = File::open(&path)?;
            crate::storage::check_open_file(&source, &path)?;
            let copied = progress.copy(&path, &out, entry.size).with_context(|| {
                format!(
                    "Could not copy {}. Check free space and permissions.",
                    entry.name
                )
            })?;
            job.check()?;
            let dest = File::open(&out)?;
            crate::storage::check_open_file(&dest, &out)?;
            compare(&source, &dest, entry, job)?;
            progress.advance(entry.size - copied);
            Ok(())
        })?;
        job.report("Checking original folder", 0, 0);
        ensure!(tree == inspect_tree(root.path(), job, true)?, "{CHANGED}");
        Ok(Self { temp, tree })
    }

    pub(super) fn publish(
        self,
        plan: Review,
        profile: &mut Profile,
        index: usize,
        leases: Vec<File>,
    ) -> Result<Cleanup> {
        let folder = self.temp.folder.clone();
        ensure!(FolderId::read(self.temp.path())? == folder, "{CHANGED}");
        rename(self.temp.path(), &plan.target)?;
        let result = plan
            .item
            .at_new_location(plan.target.clone(), &plan.folder, &folder)
            .and_then(|next| {
                profile.edit(|data| {
                    data.instances[index] = next;
                    Ok(())
                })
            });
        if let Err(err) = result {
            ensure!(FolderId::read(&plan.target)? == folder, "{CHANGED}");
            rename(&plan.target, self.temp.path())
                .context("The original is unchanged. The extra copy could not be removed.")?;
            return Err(err);
        }
        Ok(Cleanup {
            plan,
            target: folder,
            tree: self.tree,
            leases,
        })
    }
}

pub(crate) struct Cleanup {
    plan: Review,
    target: FolderId,
    tree: Tree,
    leases: Vec<File>,
}

impl Cleanup {
    pub(crate) fn finish(self, hub: &Hub, job: &Job) -> Result<()> {
        let item = hub.find(&self.plan.item.id)?;
        let source = self.plan.item.base_root()?;
        let dest = item.base_root()?;
        ensure!(
            self.plan.target == item.path
                && FolderId::read(dest.path())? == self.target
                && FolderId::read(source.path())? == self.plan.folder,
            "{CHANGED}"
        );
        ensure!(
            !hub.instances()
                .iter()
                .any(|i| overlaps(source.path(), &i.path)),
            "{CHANGED}"
        );
        let _target_locks = removal_guards(std::slice::from_ref(&item))?;
        ensure!(
            self.tree == inspect_tree(source.path(), job, true)?,
            "{CHANGED}"
        );
        job.begin_commit()?;
        drop(self.leases);
        job.map_files(self.tree.files.len(), "Removing original files", |i| {
            let entry = &self.tree.files[i];
            let old = source.child(&entry.name)?;
            let new = dest.child(&entry.name)?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::{
                    Foundation::GENERIC_READ,
                    Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
                };
                let open = |path: &Path, mode| {
                    File::options()
                        .access_mode(mode)
                        .share_mode(FILE_SHARE_READ)
                        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                        .open(path)
                };
                let original = open(&old, GENERIC_READ | DELETE)
                    .with_context(|| format!("Cannot retire {}", entry.name))?;
                // The destination's empty launcher lease files are already
                // held for writing by our own removal_guards above.
                let copied = if entry.size == 0
                    && new
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(".minecraft-core-") && n.ends_with(".lock"))
                {
                    File::open(&new)
                } else {
                    open(&new, GENERIC_READ)
                }
                .with_context(|| format!("Cannot verify the new {}", entry.name))?;
                for (file, path) in [(&original, &old), (&copied, &new)] {
                    ensure!(!linked(&file.metadata()?), "{CHANGED}");
                    crate::storage::check_open_file(file, path)?;
                }
                compare(&original, &copied, entry, job)?;
                crate::storage::set_delete_on_close(&original, true)?;
            }
            #[cfg(not(windows))]
            {
                let original = File::open(&old)?;
                let copied = File::open(&new)?;
                crate::storage::check_open_file(&original, &old)?;
                crate::storage::check_open_file(&copied, &new)?;
                compare(&original, &copied, entry, job)?;
                fs::remove_file(old)?;
            }
            Ok(())
        })?;
        // A late addition can only leave the old directory in place.
        for name in self.tree.dirs.iter().rev() {
            fs::remove_dir(source.child(name)?)?;
        }
        ensure!(
            FolderId::read(source.path())? == self.plan.folder,
            "{CHANGED}"
        );
        fs::remove_dir(source.path())?;
        Ok(())
    }
}
