//! ZIP/MRPACK I/O shared by the installer, mod inspection, and backups.
use crate::{
    job::{BackupStep, Job},
    storage::{Root, linked, portable, relative},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zip::ZipArchive;

mod backup;
pub(crate) use backup::Sources;
mod snapshot;
pub(crate) use snapshot::{Member, copy_verified, snapshot};

const GIB: u64 = 1 << 30;
pub(crate) const MAX_FILES: usize = 250_000;
const MAX_TOTAL: u64 = 64 * GIB;
const MAX_ONE: u64 = 16 * GIB;
const BUFFER: usize = 128 * 1024;

pub fn copy_bounded(input: impl Read, output: impl Write, limit: u64, job: &Job) -> Result<u64> {
    copy_progress(input, output, limit, job, None)
}

/// Report payload bytes across an entire operation, including progress
/// inside a single large file. Do not lock the UI meter on each map tile.
pub(crate) struct BackupBytes {
    step: BackupStep,
    done: u64,
    total: u64,
    last: Instant,
}

impl BackupBytes {
    pub(crate) fn new(job: &Job, step: BackupStep, total: u64) -> Self {
        job.backup_step(step, 0, total);
        Self {
            step,
            done: 0,
            total,
            last: Instant::now(),
        }
    }

    pub(crate) fn add(&mut self, job: &Job, n: usize) {
        self.done += n as u64;
        if self.done == self.total || self.last.elapsed() >= Duration::from_millis(75) {
            job.backup_step(self.step, self.done, self.total);
            self.last = Instant::now();
        }
    }
}

pub(crate) fn copy_progress(
    input: impl Read,
    mut output: impl Write,
    limit: u64,
    job: &Job,
    mut progress: Option<&mut BackupBytes>,
) -> Result<u64> {
    let bound = limit.saturating_add(1);
    let mut buf = vec![0; bound.min(BUFFER as u64) as usize];
    let mut input = input.take(bound);
    let mut size = 0;
    loop {
        job.check()?;
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ensure!(size <= limit, "Expanded file exceeds declared size");
        output.write_all(&buf[..n])?;
        if let Some(meter) = progress.as_deref_mut() {
            meter.add(job, n);
        }
    }
    Ok(size)
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: String,
    pub size: u64,
    pub dir: bool,
}

fn inventory(archive: &mut ZipArchive<BufReader<File>>, job: &Job) -> Result<Vec<Item>> {
    ensure!(
        !archive.is_empty() && archive.len() <= MAX_FILES,
        "Invalid archive entry count"
    );
    // Comparing every pair takes billions of comparisons on large server
    // backups. Sorted spans only need to be checked against their neighbours.
    let mut spans = Vec::with_capacity(archive.len());
    let mut names = HashMap::new();
    let mut parents = HashSet::new();
    let mut items = Vec::new();
    let (mut total, mut compressed) = (0u64, 0u64);
    for i in 0..archive.len() {
        job.check()?;
        let entry = archive.by_index(i)?;
        if entry.compressed_size() != 0 {
            let start = entry.data_start();
            let end = start
                .checked_add(entry.compressed_size())
                .context("Archive range overflow")?;
            spans.push((start, end));
        }
        ensure!(
            !entry.is_symlink() && !entry.encrypted(),
            "Unsupported link or encrypted archive entry"
        );
        let dir = entry.is_dir();
        if let Some(mode) = entry.unix_mode() {
            ensure!(
                matches!(mode & 0o170000, 0 | 0o040000 | 0o100000),
                "Unsupported file type"
            );
        }
        let name = entry.name().strip_suffix('/').unwrap_or(entry.name());
        relative(name)?;
        let key = name.to_lowercase();
        ensure!(
            names.insert(key.clone(), dir).is_none(),
            "Duplicate archive entry {name}"
        );
        ensure!(dir || !parents.contains(&key), "Conflicting archive entry");
        for (pos, _) in key.match_indices('/') {
            let parent = &key[..pos];
            ensure!(names.get(parent) != Some(&false), "File used as a folder");
            parents.insert(parent.to_string());
        }
        let size = entry.size();
        ensure!(
            size <= MAX_ONE && (!dir || size == 0),
            "Invalid expanded file size"
        );
        total = total.checked_add(size).context("Expanded size overflow")?;
        compressed = compressed
            .checked_add(entry.compressed_size())
            .context("Archive size overflow")?;
        ensure!(total <= MAX_TOTAL, "Archive is too large");
        ensure!(
            size < 64 << 20 || size <= entry.compressed_size().saturating_mul(1000),
            "Excessive compression ratio"
        );
        items.push(Item {
            path: name.into(),
            size,
            dir,
        });
    }
    spans.sort_unstable();
    ensure!(
        spans.windows(2).all(|pair| pair[0].1 < pair[1].0),
        "Overlapping archive entries"
    );
    ensure!(
        total < 256 << 20 || total <= compressed.saturating_mul(1000),
        "Excessive total compression ratio"
    );
    Ok(items)
}

pub fn inspect(path: &Path, job: &Job) -> Result<Vec<Item>> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
    inventory(&mut zip, job)
}

/// Hash the bytes stored in the ZIP, including every file's CRC check.
/// This is used to verify a restore point without expanding it on disk.
pub(crate) fn verified_entries(path: &Path, job: &Job) -> Result<Vec<(Item, Option<String>)>> {
    snapshot::verify_backup(File::open(path)?, job)
}

/// Read bounded metadata without repeatedly scanning a large JAR's directory.
pub(crate) struct Metadata<R: Read + io::Seek = BufReader<File>>(ZipArchive<R>);
impl Metadata {
    pub fn open(path: &Path) -> Result<Self> {
        Self::read(BufReader::new(File::open(path)?))
    }
}
impl<R: Read + io::Seek> Metadata<R> {
    pub fn read(input: R) -> Result<Self> {
        let zip = ZipArchive::new(input)?;
        ensure!(zip.len() <= MAX_FILES, "Too many archive entries");
        Ok(Self(zip))
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.file_names()
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn member_size(&mut self, name: &str) -> Option<u64> {
        let index = self.0.index_for_name(name)?;
        let entry = self.0.by_index_raw(index).ok()?;
        (entry.is_file() && !entry.is_symlink()).then(|| entry.size())
    }
    pub fn member(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let Some(i) = self.0.index_for_name(name) else {
            return Ok(None);
        };
        let mut entry = self.0.by_index(i)?;
        ensure!(
            !entry.is_symlink() && !entry.is_dir() && entry.size() <= limit,
            "Invalid metadata entry"
        );
        let mut out = Vec::new();
        copy_bounded(&mut entry, &mut out, limit, &Job::default())?;
        ensure!(out.len() as u64 == entry.size(), "Truncated metadata");
        Ok(Some(out))
    }
}

pub fn member(path: &Path, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    Metadata::open(path)?.member(name, limit)
}

/// Always extract into a private, empty staging folder, never a live instance.
pub fn extract(path: &Path, out: &Root, job: &Job) -> Result<Vec<String>> {
    extract_matching(path, out, job, Extraction::All, |_| Ok(true))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Extraction {
    All,
    Restore,
    Rollback,
}

/// Validate the whole directory before creating anything. A partial restore
/// keeps the original indices and expands only the requested members.
pub(crate) fn extract_matching(
    path: &Path,
    out: &Root,
    job: &Job,
    purpose: Extraction,
    include: impl Fn(&str) -> Result<bool>,
) -> Result<Vec<String>> {
    let plan = Selection::open(path, job, include)?;
    Ok(plan
        .extract(
            out,
            job,
            purpose,
            |_| None,
            |_| anyhow::bail!("Unexpected backup replacement"),
        )?
        .files)
}

/// Validate every member before spending time on a safety copy. Keep the
/// same archive handle for extraction, even if a directory entry changes.
pub(crate) struct Selection {
    zip: ZipArchive<BufReader<File>>,
    selected: Vec<(usize, Item)>,
}

/// One existing file whose verified archive bytes differ from the safety copy.
pub(crate) struct Replacement<'a> {
    pub path: &'a str,
    pub bytes: &'a [u8],
    pub before: &'a str,
    pub after: String,
}

#[derive(Default)]
pub(crate) struct Extracted {
    pub files: Vec<String>,
    pub reused: Vec<(String, String)>,
}

impl Selection {
    pub(crate) fn open(
        path: &Path,
        job: &Job,
        include: impl Fn(&str) -> Result<bool>,
    ) -> Result<Self> {
        let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
        let mut selected = Vec::new();
        for (i, item) in inventory(&mut zip, job)?.into_iter().enumerate() {
            job.check()?;
            if include(&item.path)? {
                selected.push((i, item));
            }
        }
        Ok(Self { zip, selected })
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.selected
            .iter()
            .filter(|(_, item)| !item.dir)
            .map(|(_, item)| item.path.as_str())
    }

    #[cfg(windows)]
    pub(crate) fn expanded_bytes(&self) -> u64 {
        self.selected.iter().map(|(_, item)| item.size).sum()
    }

    pub(crate) fn extract<'a>(
        self,
        out: &Root,
        job: &Job,
        purpose: Extraction,
        saved: impl Fn(&str) -> Option<&'a str>,
        mut replace: impl FnMut(Replacement<'_>) -> Result<()>,
    ) -> Result<Extracted> {
        use sha2::{Digest, Sha256};
        ensure!(
            fs::read_dir(out.path())?.next().is_none(),
            "Staging folder must be empty"
        );
        let Self { mut zip, selected } = self;
        let mut result = Extracted::default();
        let mut candidate = Vec::new();
        let mut directories = HashSet::new();
        let mut progress = (purpose != Extraction::All).then(|| {
            let total = selected.iter().map(|(_, item)| item.size).sum();
            BackupBytes::new(job, BackupStep::Extract, total)
        });
        for (position, (index, item)) in selected.iter().enumerate() {
            job.check()?;
            if item.dir {
                // Ordinary restores publish files and their parents only.
                // Empty directories cannot be verified in a file journal.
                if purpose != Extraction::Restore && directories.insert(item.path.as_str()) {
                    out.dir(&item.path)?;
                }
                continue;
            }
            // Buffer at most one ordinary region. Changed bytes can go
            // straight into a private journal slot, without first creating
            // and then copying a second temporary file. Larger entries stream.
            let entry = zip.by_index(*index)?;
            if item.size <= 16 << 20
                && let Some(before) = saved(&item.path)
            {
                candidate.clear();
                let written =
                    copy_progress(entry, &mut candidate, item.size, job, progress.as_mut())?;
                ensure!(written == item.size, "Truncated file {}", item.path);
                let after = hex::encode(Sha256::digest(&candidate));
                if after == before {
                    result.reused.push((item.path.clone(), after));
                } else {
                    replace(Replacement {
                        path: &item.path,
                        bytes: &candidate,
                        before,
                        after,
                    })?;
                }
                continue;
            }
            if let Some((parent, _)) = item.path.rsplit_once('/')
                && directories.insert(parent)
            {
                out.dir(parent)?;
            }
            // Only creation is cached. Check the destination and all its parents
            // for links on every write, including for siblings in the same folder.
            let dest = out.child(&item.path)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)?;
            if purpose == Extraction::All {
                job.report(
                    format!("Extracting {}", item.path),
                    position as u64,
                    selected.len() as u64,
                );
            }
            let written = copy_progress(entry, &mut file, item.size, job, progress.as_mut())?;
            ensure!(written == item.size, "Truncated file {}", item.path);
            result.files.push(item.path.clone());
        }
        Ok(result)
    }
}

/// Directory entries already carry size, type and modification time on
/// Windows. Check each parent again on descent. The consumer must still
/// validate the actual file (including hard links) before using its bytes.
pub(crate) fn walk(
    root: &Root,
    include: impl Fn(&str) -> bool,
    job: &Job,
    mut visit: impl FnMut(String, PathBuf, &fs::Metadata) -> Result<()>,
) -> Result<()> {
    job.check()?;
    let mut folders = vec![String::new()];
    while let Some(parent) = folders.pop() {
        job.check()?;
        let dir = if parent.is_empty() {
            root.path().to_owned()
        } else {
            root.child(&parent)?
        };
        for item in fs::read_dir(&dir).with_context(|| format!("Cannot list {}", dir.display()))? {
            job.check()?;
            let entry = item?;
            let path = entry.path();
            let name = portable(path.strip_prefix(root.path())?)?;
            if !include(&name) {
                continue;
            }
            let meta = entry.metadata()?;
            ensure!(!linked(&meta), "Linked content at {name}");
            ensure!(meta.is_dir() || meta.is_file(), "Unsupported item {name}");
            if meta.is_dir() {
                folders.push(name.clone());
            }
            visit(name, path, &meta)?;
        }
    }
    job.check()
}

pub fn files(
    root: &Root,
    include: impl Fn(&str) -> bool,
    job: &Job,
) -> Result<Vec<(String, PathBuf)>> {
    let mut list = Vec::new();
    walk(root, include, job, |name, path, meta| {
        if meta.is_file() {
            ensure!(list.len() < MAX_FILES, "Too many files");
            list.push((name, path));
        }
        Ok(())
    })?;
    list.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    job.map_files(list.len(), "Checking files", |i| {
        let (name, path) = &list[i];
        ensure!(root.child(name)? == *path, "File changed during scan");
        Ok(())
    })?;
    Ok(list)
}

pub fn compress(file: &mut File, items: &[(String, PathBuf)], level: i64, job: &Job) -> Result<()> {
    Sources::from_paths(items, job)?.write(file, level, job, false)
}
