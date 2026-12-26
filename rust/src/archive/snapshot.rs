//! Inspect once into one private, automatically deleted file. A reviewed member
//! stays usable if the user moves the original ZIP or closes the source screen.
use super::{BackupBytes, Item, Metadata, copy_bounded, copy_progress, inventory};
use crate::job::{BackupStep, Job};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex},
};
use zip::ZipArchive;

struct Hashed<'a, W>(&'a mut W, Sha256);

impl<W: Write> Write for Hashed<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1.update(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub(super) fn verify_backup(file: File, job: &Job) -> Result<Vec<(Item, Option<String>)>> {
    job.backup_step(BackupStep::Contents, 0, 0);
    verify(file, None, job)
}

/// Inventory before writing any payload. Even skipped members must pass
/// length, decompression and ZIP CRC checks. Only packs need a private copy.
fn verify(
    file: File,
    mut snapshot: Option<&mut BufWriter<File>>,
    job: &Job,
) -> Result<Vec<(Item, Option<String>)>> {
    let mut zip = ZipArchive::new(BufReader::new(file))?;
    let list = inventory(&mut zip, job)?;
    let count = list.len() as u64;
    let mut checked = snapshot.is_none().then(|| {
        BackupBytes::new(
            job,
            BackupStep::Contents,
            list.iter().map(|item| item.size).sum(),
        )
    });
    let mut discard = io::sink();
    list.into_iter()
        .enumerate()
        .map(|(i, item)| {
            job.check()?;
            if item.dir {
                return Ok((item, None));
            }
            let mut output: &mut dyn Write = match snapshot.as_deref_mut() {
                Some(file) => {
                    job.report(format!("Checking {}", item.path), i as u64, count);
                    file
                }
                None => &mut discard,
            };
            let mut sink = Hashed(&mut output, Sha256::new());
            let n = copy_progress(
                zip.by_index(i)?,
                &mut sink,
                item.size,
                job,
                checked.as_mut(),
            )?;
            ensure!(n == item.size, "Truncated archive entry {}", item.path);
            Ok((item, Some(hex::encode(sink.1.finalize()))))
        })
        .collect()
}

#[derive(Clone, Debug)]
pub(crate) struct Member {
    data: Arc<Mutex<File>>,
    offset: u64,
    pub(crate) size: u64,
    pub(crate) hash: String,
}

pub(crate) fn snapshot(file: File, job: &Job) -> Result<Vec<(String, Member)>> {
    let mut output = BufWriter::with_capacity(256 << 10, tempfile::tempfile()?);
    let items = verify(file, Some(&mut output), job)?;
    let data = Arc::new(Mutex::new(output.into_inner().map_err(|e| e.into_error())?));
    let mut offset = 0;
    let mut files = Vec::with_capacity(items.len());
    for (item, hash) in items {
        if let Some(hash) = hash {
            files.push((
                item.path,
                Member {
                    data: data.clone(),
                    offset,
                    size: item.size,
                    hash,
                },
            ));
            offset += item.size;
        }
    }
    Ok(files)
}

impl Member {
    fn reader(&self) -> Region<'_> {
        Region {
            file: &self.data,
            start: self.offset,
            size: self.size,
            pos: 0,
        }
    }
    pub(crate) fn bytes(&self, limit: u64) -> Result<Vec<u8>> {
        ensure!(self.size <= limit, "Pack metadata is too large");
        let mut data = vec![0; usize::try_from(self.size)?];
        self.reader().read_exact(&mut data)?;
        ensure!(
            hex::encode(Sha256::digest(&data)) == self.hash,
            "Pack metadata changed"
        );
        Ok(data)
    }
    pub(crate) fn nested(&self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        Metadata::read(BufReader::new(self.reader()))?.member(name, limit)
    }
    pub(crate) fn copy(&self, output: &mut File, job: &Job) -> Result<()> {
        copy_verified(self.reader(), output, self.size, &self.hash, job)
    }
}

pub(crate) fn copy_verified(
    input: impl Read,
    output: &mut File,
    size: u64,
    hash: &str,
    job: &Job,
) -> Result<()> {
    let mut sink = Hashed(output, Sha256::new());
    let n = copy_bounded(input, &mut sink, size, job)?;
    ensure!(
        n == size && hex::encode(sink.1.finalize()) == hash,
        "Reviewed file changed during installation"
    );
    Ok(())
}

// A JAR nested in the pack is seekable, but cannot address adjacent members.
struct Region<'a> {
    file: &'a Mutex<File>,
    start: u64,
    size: u64,
    pos: u64,
}
impl Read for Region<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = (self.size - self.pos).min(buffer.len() as u64) as usize;
        if n == 0 {
            return Ok(0);
        }
        // The file cursor is shared. Hold it only over the seek/read pair,
        // never during hashing, destination writes or nested JAR parsing.
        let mut file = self
            .file
            .lock()
            .map_err(|_| io::Error::other("Archive reader is unavailable"))?;
        file.seek(SeekFrom::Start(self.start + self.pos))?;
        let read = file.read(&mut buffer[..n])?;
        self.pos += read as u64;
        Ok(read)
    }
}
impl Seek for Region<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let pos = match from {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => self.size.checked_add_signed(delta),
        }
        .filter(|p| *p <= self.size)
        .ok_or(io::ErrorKind::InvalidInput)?;
        self.pos = pos;
        Ok(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};
    fn fixture() -> Result<Vec<(String, Member)>> {
        let mut zip = ZipWriter::new(tempfile::tempfile()?);
        for (path, bytes) in [("one", "first"), ("empty", ""), ("two", "second")] {
            zip.start_file(path, SimpleFileOptions::default())?;
            zip.write_all(bytes.as_bytes())?;
        }
        snapshot(zip.finish()?, &Job::default())
    }

    #[test]
    fn a_slow_destination_does_not_hold_up_other_zip_readers() -> Result<()> {
        let store = fixture()?;
        let mut slow = store[0].1.reader();
        let mut first = [0; 2];
        slow.read_exact(&mut first)?;
        assert_eq!(&first, b"fi");
        assert!(
            store[0].1.data.try_lock().is_ok(),
            "Reader held the entire snapshot while not reading"
        );
        let mut second = store[2].1.reader();
        second.seek(SeekFrom::End(-2))?;
        let mut a = Vec::new();
        let mut b = Vec::new();
        slow.read_to_end(&mut a)?;
        second.read_to_end(&mut b)?;
        assert_eq!(a, b"rst");
        assert_eq!(b, b"nd");
        Ok(())
    }

    #[test]
    fn member_reads_cannot_escape_their_range() -> Result<()> {
        let store = fixture()?;
        assert!(store[2].1.bytes(5).is_err());
        assert_eq!(store[2].1.bytes(6)?, b"second");
        assert_eq!(store[1].1.bytes(0)?, b"");
        let mut read = store[0].1.reader();
        assert!(read.seek(SeekFrom::End(1)).is_err());
        assert!(read.seek(SeekFrom::Current(-1)).is_err());
        assert!(read.seek(SeekFrom::Start(u64::MAX)).is_err());
        assert_eq!(read.seek(SeekFrom::End(-3))?, 2);
        let mut tail = Vec::new();
        read.read_to_end(&mut tail)?;
        assert_eq!(tail, b"rst");
        Ok(())
    }

    #[test]
    fn changed_snapshot_or_cancelled_job_cannot_supply_approved_bytes() -> Result<()> {
        let store = fixture()?;
        let member = &store[2].1;
        let job = Job::default();
        let mut output = tempfile::tempfile()?;
        {
            let mut file = member.data.lock().unwrap();
            file.seek(SeekFrom::Start(member.offset))?;
            file.write_all(b"broken")?;
        }
        assert!(member.copy(&mut output, &job).is_err());
        assert!(member.bytes(1024).is_err());
        assert_eq!(store[0].1.bytes(5)?, b"first");
        job.cancel();
        assert!(store[0].1.copy(&mut output, &job).is_err());
        Ok(())
    }
}
