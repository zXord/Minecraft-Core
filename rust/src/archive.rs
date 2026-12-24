//! ZIP/MRPACK I/O shared by the installer, mod inspection, and backups.
use crate::{
    job::Job,
    storage::{Root, linked, portable, relative},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use walkdir::WalkDir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

mod snapshot;
pub(crate) use snapshot::{Member, copy_verified, snapshot};

const GIB: u64 = 1 << 30;
const MAX_FILES: usize = 250_000;
const MAX_TOTAL: u64 = 64 * GIB;
const MAX_ONE: u64 = 16 * GIB;
const BUFFER: usize = 128 * 1024;

pub fn copy_bounded(
    input: impl Read,
    mut output: impl Write,
    limit: u64,
    job: &Job,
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
    ensure!(
        !archive.has_overlapping_files()?,
        "Overlapping archive entries"
    );
    let mut names = HashMap::new();
    let mut parents = HashSet::new();
    let mut items = Vec::new();
    let (mut total, mut compressed) = (0u64, 0u64);
    for i in 0..archive.len() {
        job.check()?;
        let entry = archive.by_index(i)?;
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
    snapshot::verify(File::open(path)?, io::sink(), job)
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
    ensure!(
        fs::read_dir(out.path())?.next().is_none(),
        "Staging folder must be empty"
    );
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
    let items = inventory(&mut zip, job)?;
    let mut files = Vec::new();
    for (i, item) in items.iter().enumerate() {
        job.check()?;
        if item.dir {
            out.dir(&item.path)?;
            continue;
        }
        if let Some((parent, _)) = item.path.rsplit_once('/') {
            out.dir(parent)?;
        }
        let dest = out.child(&item.path)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)?;
        let entry = zip.by_index(i)?;
        job.report(
            format!("Extracting {}", item.path),
            i as u64,
            items.len() as u64,
        );
        let written = copy_bounded(entry, &mut file, item.size, job)?;
        ensure!(written == item.size, "Truncated file {}", item.path);
        files.push(item.path.clone());
    }
    Ok(files)
}

pub fn files(
    root: &Root,
    include: impl Fn(&str) -> bool,
    job: &Job,
) -> Result<Vec<(String, PathBuf)>> {
    let mut list = vec![];
    let mut entries = WalkDir::new(root.path())
        .follow_links(false)
        .min_depth(1)
        .into_iter();
    while let Some(entry) = entries.next() {
        job.check()?;
        let entry = entry?;
        let name = portable(entry.path().strip_prefix(root.path())?)?;
        if !include(&name) {
            if entry.file_type().is_dir() {
                entries.skip_current_dir();
            }
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        ensure!(!linked(&meta), "Linked content at {name}");
        if meta.is_dir() {
            continue;
        }
        ensure!(meta.is_file(), "Unsupported item {name}");
        let file = root.child(&name)?;
        list.push((name, file));
        ensure!(list.len() <= MAX_FILES, "Too many files");
    }
    list.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(list)
}

pub fn compress(file: &mut File, items: &[(String, PathBuf)], level: i64, job: &Job) -> Result<()> {
    write_zip(file, items, level, job, false)
}

pub(crate) fn write_zip(
    file: &mut File,
    items: &[(String, PathBuf)],
    level: i64,
    job: &Job,
    include_parents: bool,
) -> Result<()> {
    ensure!(!items.is_empty(), "No files to back up");
    let mut parents = HashSet::new();
    let mut zip = ZipWriter::new(io::BufWriter::new(file));
    let mut total = 0;
    for (i, (name, path)) in items.iter().enumerate() {
        job.check()?;
        relative(name)?;
        if include_parents {
            for (index, _) in name.match_indices('/') {
                let directory = &name[..=index];
                if parents.insert(directory) {
                    zip.add_directory(directory, SimpleFileOptions::default())?;
                }
            }
        }
        job.report(format!("Backing up {name}"), i as u64, items.len() as u64);
        let src = File::open(path)?;
        let size = src.metadata()?.len();
        ensure!(
            size <= MAX_ONE && size <= MAX_TOTAL - total,
            "Backup exceeds archive limits"
        );
        total += size;
        let options = SimpleFileOptions::default()
            .large_file(size >= (1u64 << 32))
            .compression_level(Some(level));
        zip.start_file(name, options)?;
        ensure!(
            copy_bounded(src, &mut zip, size, job)? == size,
            "{name} changed while being backed up"
        );
    }
    zip.finish()?.flush()?;
    Ok(())
}
