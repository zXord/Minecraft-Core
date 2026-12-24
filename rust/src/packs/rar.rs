use crate::{job::Job, storage::Root};
use anyhow::Result;
use std::path::Path;

use anyhow::{Context, ensure};
use rars::{ArchiveReadOptions, ArchiveReader, AttrSource};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
};

const MAX_SINGLE: u64 = 16 << 30;
const MAX_TOTAL: u64 = 64 << 30;
fn limits() -> ArchiveReadOptions<'static> {
    ArchiveReadOptions::new()
        .with_max_header_count(250_000)
        .with_max_header_bytes(64 << 20)
        .with_max_member_output_bytes(MAX_SINGLE)
        .with_max_total_output_bytes(MAX_TOTAL)
        .with_max_reader_workspace_bytes(1 << 30)
        .with_max_rar50_dictionary_bytes(512 << 20)
        .with_max_rar50_buffered_member_bytes(512 << 20)
}

fn next_path(first: &Path, archive: &rars::Archive, index: usize) -> Result<PathBuf> {
    let extension = first
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if extension.len() >= 3 && extension.bytes().all(|b| b.is_ascii_digit()) {
        ensure!(extension.parse::<usize>()? == 1, "Choose the first volume");
        return Ok(first.with_extension(format!("{:0width$}", index + 1, width = extension.len())));
    }
    archive
        .volume_path(first, index)
        .context("Cannot identify the next RAR volume")
}

struct Sink {
    file: File,
    remaining: u64,
    job: Job,
}
impl Write for Sink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.job.check().map_err(io::Error::other)?;
        if data.len() as u64 > self.remaining {
            return Err(io::Error::other("Exceeded declared file size"));
        }
        let n = self.file.write(data)?;
        self.remaining -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn normalized(name: &[u8]) -> Result<String> {
    let name = std::str::from_utf8(name)?.replace('\\', "/");
    let path = name.strip_suffix('/').unwrap_or(&name);
    Ok(crate::storage::relative(path)?.to_owned())
}

/// Read-only volumes are selected by the first filename. The decoder is
/// given writers for validated relative regular files only. It never creates
/// symlinks, executes scripts or decides where to extract.
pub fn extract(path: &Path, target: &Root, job: &Job) -> Result<Vec<String>> {
    Ok(extract_parts(path, target, job)?.0)
}

pub(super) fn extract_parts(
    path: &Path,
    target: &Root,
    job: &Job,
) -> Result<(Vec<String>, Vec<super::volumes::Part>)> {
    let mut parts = vec![];
    let mut handles = vec![];
    ensure!(
        target.path().read_dir()?.next().is_none(),
        "RAR staging folder must be empty"
    );
    let parent = Root::open(path.parent().context("Select an archive file")?)?;
    let mut path_next = path.to_path_buf();
    let mut archives = vec![];
    let mut size = 0u64;
    loop {
        job.check()?;
        let name = path_next
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid volume name")?;
        let part = parent.child(name)?;
        ensure!(part.is_file(), "Missing RAR volume {name}");
        size = size
            .checked_add(part.metadata()?.len())
            .context("RAR size overflow")?;
        ensure!(
            size <= MAX_SINGLE && archives.len() < 1024,
            "RAR volumes exceed the archive limits"
        );
        let (evidence, file) = super::volumes::Part::read(&part, job)?;
        let archive = ArchiveReader::read_reader_with_options(file.try_clone()?, limits())?;
        handles.push(file);
        parts.push(evidence);
        ensure!(
            archive.sfx_offset() == 0 && !archive.has_encrypted_headers(),
            "Executable and encrypted archives are unsupported"
        );
        if archives.is_empty() {
            ensure!(
                archive.is_first_volume() != Some(false),
                "Select the first volume"
            );
        }
        let more = archive.has_next_volume() == Some(true)
            || archive
                .member_refs()
                .last()
                .is_some_and(|m| m.is_split_after());
        archives.push(archive);
        if !more {
            break;
        }
        path_next = next_path(path, &archives[0], archives.len())?;
    }
    let members = rars::volume_members(&archives)?;
    ensure!(
        !members.is_empty() && members.len() <= 250_000,
        "Invalid RAR member count"
    );
    let mut names = HashSet::new();
    let mut files = HashMap::new();
    let mut total = 0u64;
    for entry in members {
        job.check()?;
        let m = entry.meta;
        let name = normalized(&m.name)?;
        ensure!(names.insert(name.to_lowercase()), "Duplicate RAR entry");
        ensure!(
            !m.is_encrypted && !m.is_redirection,
            "Unsupported RAR encryption or link"
        );
        match m.attr_source() {
            AttrSource::Dos => ensure!(m.file_attr & 0x400 == 0, "RAR link is unsupported"),
            AttrSource::Unix => ensure!(
                matches!(m.file_attr & 0o170000, 0 | 0o100000 | 0o040000),
                "Unsupported RAR file type"
            ),
            _ => {}
        }
        if m.is_directory {
            continue;
        }
        ensure!(m.unpacked_size <= MAX_SINGLE, "RAR member is too large");
        ensure!(
            m.unpacked_size < 64 << 20 || m.unpacked_size <= m.packed_size.saturating_mul(1000),
            "Excessive RAR compression ratio"
        );
        total = total
            .checked_add(m.unpacked_size)
            .context("RAR size overflow")?;
        ensure!(total <= MAX_TOTAL, "RAR expansion exceeds limit");
        files.insert(name, m.unpacked_size);
    }
    ensure!(
        total < 256 << 20 || total <= size.saturating_mul(1000),
        "Excessive RAR compression ratio"
    );
    let mut written = vec![];
    rars::extract_volumes_to_with_options(&archives, limits(), |meta| {
        let open = || -> Result<Box<dyn Write>> {
            job.check()?;
            let name = normalized(&meta.name)?;
            if meta.is_directory {
                return Ok(Box::new(io::sink()));
            }
            let remaining = *files.get(&name).context("Unlisted archive entry")?;
            if let Some((dir, _)) = name.rsplit_once('/') {
                target.dir(dir)?;
            }
            job.report(
                format!("Extracting {name}"),
                written.len() as u64,
                files.len() as u64,
            );
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target.child(&name)?)?;
            written.push(name);
            Ok(Box::new(Sink {
                file,
                remaining,
                job: job.clone(),
            }))
        };
        let mut open = open;
        open().map_err(|error| io::Error::other(error).into())
    })?;
    ensure!(written.len() == files.len(), "Incomplete RAR archive");
    for (name, size) in files {
        ensure!(
            fs::metadata(target.child(&name)?)?.len() == size,
            "Invalid expanded size for {name}"
        );
    }
    for part in &parts {
        part.verify(&parent.child(&part.name)?)?;
    }
    drop(handles);
    Ok((written, parts))
}
