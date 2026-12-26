//! Worker output is bounded by both file count and bytes. Only the owner
//! writes the final ZIP and reports progress, in the original sorted order.
use super::*;
use crate::archive::{BUFFER, MAX_FILES};
use std::{
    collections::HashSet,
    io::{self, BufWriter, Cursor, Read, Seek, SeekFrom, Write},
    ops::Range,
    sync::mpsc,
    thread,
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const GROUP_BYTES: u64 = 1024 * 1024;
const GROUP_FILES: usize = 32;
const DIRECT: u64 = 16 * GROUP_BYTES;
const MAX_WORKERS: usize = 10;

type Block = ZipArchive<Cursor<Vec<u8>>>;

// ZIP queries the stream position before and after every local header.
// BufWriter seeks (and flushes) for each query. Track the logical position
// instead, leaving header patching and all real seeks to BufWriter.
pub(super) struct Buffered<'a> {
    inner: BufWriter<&'a mut File>,
    position: u64,
}
pub(super) fn buffered(file: &mut File) -> io::Result<Buffered<'_>> {
    Ok(Buffered {
        position: file.stream_position()?,
        inner: BufWriter::with_capacity(GROUP_BYTES as usize, file),
    })
}
impl Write for Buffered<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(bytes)?;
        self.position += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
impl Seek for Buffered<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        if from != SeekFrom::Current(0) {
            self.position = self.inner.seek(from)?;
        }
        Ok(self.position)
    }
}

impl Sources {
    fn groups(&self) -> Vec<Range<usize>> {
        let mut groups = vec![];
        let mut start = 0;
        let mut bytes = 0;
        for (index, item) in self.items.iter().enumerate() {
            if index > start && (bytes + item.size > GROUP_BYTES || index - start == GROUP_FILES) {
                groups.push(start..index);
                start = index;
                bytes = 0;
            }
            bytes += item.size;
        }
        if start < self.len() {
            groups.push(start..self.len());
        }
        groups
    }

    pub(crate) fn write(
        &self,
        file: &mut File,
        level: i64,
        job: &Job,
        include_parents: bool,
    ) -> Result<()> {
        ensure!(self.len() > 0, "No files to back up");
        job.check()?;
        let mut output = Output {
            job,
            sources: self,
            zip: ZipWriter::new(buffered(file)?),
            parents: include_parents.then(HashSet::new),
            written: 0,
            files: 0,
            last: Instant::now(),
        };
        output.report(0);
        let groups = self.groups();
        let workers = thread::available_parallelism()
            .map_or(4, usize::from)
            .min(MAX_WORKERS)
            .min(groups.len());
        if workers > 1 {
            thread::scope(|scope| -> Result<()> {
                let mut readers = Vec::with_capacity(workers);
                for lane in 0..workers {
                    // A rendezvous channel limits each worker to a single ready
                    // block. Dropping the receivers releases every waiting sender.
                    let (tx, rx) = mpsc::sync_channel(0);
                    readers.push(rx);
                    let work = groups.iter().skip(lane).step_by(workers);
                    thread::Builder::new().spawn_scoped(scope, move || {
                        let mut buffer = vec![0; BUFFER];
                        for range in work {
                            let items = &self.items[range.clone()];
                            if items[0].size > DIRECT {
                                continue;
                            }
                            let block = prepare(items, level, job, &mut buffer);
                            let failed = block.is_err();
                            if tx.send(block).is_err() || failed {
                                break;
                            }
                        }
                    })?;
                }
                for (index, range) in groups.iter().enumerate() {
                    job.check()?;
                    let items = &self.items[range.clone()];
                    if items[0].size > DIRECT {
                        output.direct(&items[0], level)?;
                    } else {
                        let block = readers[index % workers]
                            .recv()
                            .context("Backup worker stopped")??;
                        output.append(items, block)?;
                    }
                }
                Ok(())
            })?;
        } else {
            for item in &self.items {
                output.direct(item, level)?;
            }
        }
        job.check()?;
        ensure!(
            output.files == self.len() && output.written == self.bytes,
            "Incomplete backup"
        );
        job.backup_step(BackupStep::Seal, 0, 0);
        output.zip.finish()?.flush()?;
        job.check()
    }
}

fn prepare(items: &[Source], level: i64, job: &Job, buffer: &mut [u8]) -> Result<Block> {
    let bytes = items.iter().map(|v| v.size as usize).sum::<usize>();
    let mut zip = ZipWriter::new(Cursor::new(Vec::with_capacity(
        bytes + items.len() * 256 + 4096,
    )));
    for item in items {
        item.encode(&mut zip, level, job, buffer, |_| {})?;
    }
    Ok(zip.finish_into_readable()?)
}

struct Output<'a> {
    job: &'a Job,
    sources: &'a Sources,
    zip: ZipWriter<Buffered<'a>>,
    parents: Option<HashSet<String>>,
    written: u64,
    files: usize,
    last: Instant,
}

impl Output<'_> {
    fn directories(&mut self, item: &Source) -> Result<()> {
        if let Some(parents) = &mut self.parents {
            for (index, _) in item.name.match_indices('/') {
                let dir = &item.name[..=index];
                if !parents.contains(dir) {
                    ensure!(
                        parents.len() + self.sources.len() < MAX_FILES,
                        "Too many files"
                    );
                    parents.insert(dir.to_owned());
                    self.zip.add_directory(dir, SimpleFileOptions::default())?;
                }
            }
        }
        Ok(())
    }

    fn report(&mut self, extra: u64) {
        self.job.backup_step(
            BackupStep::Write {
                files: self.files,
                count: self.sources.len(),
            },
            self.written + extra,
            self.sources.bytes,
        );
        self.last = Instant::now();
    }

    fn advance(&mut self, item: &Source) {
        self.files += 1;
        self.written += item.size;
        if self.last.elapsed() >= Duration::from_millis(75) || self.files == self.sources.len() {
            self.report(0);
        }
    }

    fn append(&mut self, items: &[Source], mut block: Block) -> Result<()> {
        ensure!(block.len() == items.len(), "Incomplete backup block");
        for (index, item) in items.iter().enumerate() {
            self.job.check()?;
            self.directories(item)?;
            let input = block.by_index_raw(index)?;
            ensure!(
                input.name() == item.name && input.size() == item.size,
                "Unexpected backup entry"
            );
            // Each member needs its final ZIP64 offset after the first 4 GiB.
            // raw_copy_file rewrites that header without recompressing the member.
            self.zip.raw_copy_file(input)?;
            self.advance(item);
        }
        Ok(())
    }

    fn direct(&mut self, item: &Source, level: i64) -> Result<()> {
        self.directories(item)?;
        let step = BackupStep::Write {
            files: self.files,
            count: self.sources.len(),
        };
        let mut buffer = vec![0; BUFFER];
        item.encode(&mut self.zip, level, self.job, &mut buffer, |bytes| {
            if self.last.elapsed() >= Duration::from_millis(75) {
                self.job
                    .backup_step(step, self.written + bytes, self.sources.bytes);
                self.last = Instant::now();
            }
        })?;
        self.advance(item);
        Ok(())
    }
}

// Use signatures, so this also works for custom names and imported servers.
// Storing the original bytes retains ZIP CRC protection.
fn packed(data: &[u8]) -> bool {
    data.starts_with(b"\x1f\x8b\x08")
        || data.starts_with(b"PK\x03\x04")
        || data.starts_with(b"\x89PNG\r\n\x1a\n")
        || data.starts_with(b"\xff\xd8\xff")
        || data.starts_with(b"OggS")
        || data.starts_with(b"\x28\xb5\x2f\xfd")
        || data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP")
}

impl Source {
    fn encode<W: Write + Seek>(
        &self,
        zip: &mut ZipWriter<W>,
        level: i64,
        job: &Job,
        buf: &mut [u8],
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        job.check()?;
        use sha2::{Digest, Sha256};
        let mut file = self.open()?;
        let mut digest = self.saved.as_ref().map(|_| Sha256::new());
        let mut len = file.read(buf)?;
        let mut options = SimpleFileOptions::default().large_file(self.size >= u32::MAX as u64);
        // A region is mostly individually compressed chunks. Keep deflating
        // padding, without deep match searches inside compressed chunk data.
        let region = self
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mca") || ext.eq_ignore_ascii_case("mcr"));
        // Level 2 retains the long zero runs between chunks without making
        // short-lived, speed-first restore points pay for more compression.
        let level = if region { level.min(2) } else { level };
        let store = packed(&buf[..len]);
        if store {
            options = options.compression_method(CompressionMethod::Stored);
        } else {
            options = options.compression_level(Some(level));
        }
        zip.start_file(&self.name, options)?;
        let mut read = 0;
        while len > 0 {
            job.check()?;
            read += len as u64;
            ensure!(
                read <= self.size,
                "{} grew while being backed up",
                self.name
            );
            zip.write_all(&buf[..len])?;
            if let Some(digest) = &mut digest {
                digest.update(&buf[..len]);
            }
            // A long run of zeros at the manual compression level can exceed
            // the restore reader's 1000:1 bound. Sync the deflater per 128 KiB
            // block in that mode. Keep the same limits for imported archives.
            if !store && level > 1 && read < self.size {
                zip.flush()?;
            }
            progress(read);
            job.check()?;
            len = file.read(buf)?;
        }
        ensure!(
            read == self.size,
            "{} changed while being backed up",
            self.name
        );
        self.unchanged(&file.metadata()?)?;
        if let (Some(saved), Some(digest)) = (&self.saved, digest) {
            ensure!(
                saved.set(digest.finalize().into()).is_ok(),
                "Repeated safety copy member"
            );
        }
        Ok(())
    }
}

#[test]
fn cancellation_stops_a_streamed_member_between_chunks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = crate::storage::Root::open(tmp.path())?;
    File::create(root.child("region")?)?.set_len(DIRECT + 16)?;
    let job = Job::default();
    let files = Sources::scan(&root, |_| true, &job)?;
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    let mut buffer = vec![0; BUFFER];
    let mut processed = 0;
    let result = files.items[0].encode(&mut zip, 1, &job, &mut buffer, |n| {
        processed = n;
        assert!(job.request_cancel());
    });
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert!(processed > 0 && processed <= BUFFER as u64);
    Ok(())
}
