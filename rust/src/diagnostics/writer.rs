//! One ordered, bounded queue for the native window. If storage stalls, let
//! the viewer retain the unsaved tail rather than waiting in the event loop.
use super::{Entry, LogFile, Root, Settings};
use anyhow::{Result, anyhow};
use std::{
    sync::mpsc::{SyncSender, sync_channel},
    thread::{Builder, JoinHandle},
};

const CAPACITY: usize = 64;

#[derive(Default)]
pub(super) struct Writer(Option<Worker>);

struct Worker {
    sender: Option<SyncSender<(Entry, Settings)>>,
    handle: JoinHandle<(LogFile, u64)>,
}

impl Worker {
    fn start(
        mut file: LogFile,
        mut saved: u64,
        mut append: impl FnMut(&mut LogFile, &Entry, &Settings) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let (sender, receiver) = sync_channel::<(Entry, Settings)>(CAPACITY);
        let handle = Builder::new().name("diagnostics".into()).spawn(move || {
            for (entry, settings) in receiver {
                if append(&mut file, &entry, &settings).is_err() {
                    break;
                }
                saved = entry.details.id.unwrap_or(saved);
            }
            (file, saved)
        })?;
        Ok(Self {
            sender: Some(sender),
            handle,
        })
    }
}

impl Writer {
    pub(super) fn stopped(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|w| w.sender.is_none() || w.handle.is_finished())
    }

    pub(super) fn idle(&self) -> bool {
        self.0.as_ref().is_none_or(|w| w.handle.is_finished())
    }

    pub(super) fn queue(
        &mut self,
        dir: &Root,
        file: LogFile,
        entry: &Entry,
        settings: &Settings,
    ) -> Result<()> {
        if self.0.is_none() {
            let folder = dir.clone();
            let saved = entry.details.id.unwrap_or_default().saturating_sub(1);
            self.0 = Some(Worker::start(file, saved, move |file, row, cfg| {
                file.append(&folder, row, cfg)
            })?);
        }
        let worker = self.0.as_mut().unwrap();
        if let Some(sender) = &worker.sender
            && sender.try_send((entry.clone(), settings.clone())).is_ok()
        {
            return Ok(());
        }
        // Close the queue on saturation too. No subsequent event can jump
        // ahead of the first missing row when the viewer resumes saving.
        worker.sender = None;
        Err(anyhow!("Diagnostic file writes paused"))
    }

    pub(super) fn drain(&mut self) -> Option<(LogFile, u64)> {
        let Worker { sender, handle } = self.0.take()?;
        drop(sender);
        Some(handle.join().unwrap_or_default())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.drain();
    }
}

#[cfg(test)]
#[test]
fn stalled_writer_never_blocks_the_producer_and_retries_only_unsaved_rows() -> Result<()> {
    use super::Log;
    use std::{sync::mpsc::channel, time::Duration};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut log = Log::open(&root)?;
    let dir = root.dir("logs")?;
    let (started, check) = channel();
    let (release, gate) = channel();
    let timeout = Duration::from_secs(5);
    log.writer = Some(Writer(Some(Worker::start(
        log.file,
        0,
        move |file, row, cfg| {
            if row.details.id == Some(1) {
                started.send(())?;
                gate.recv_timeout(timeout)?;
            }
            file.append(&dir, row, cfg)
        },
    )?)));
    log.push("writing", false)?;
    check.recv_timeout(timeout)?;
    for _ in 0..CAPACITY {
        log.push("queued", false)?;
    }
    assert!(log.push("paused", false).is_err());
    assert!(log.unsaved());
    log.push("retained", false)?;
    assert!(log.retry_saving(&root, Settings::default()).is_err());
    assert_eq!(log.entries().len(), CAPACITY + 3);
    release.send(())?;
    log.drain_writer();
    assert_eq!(log.pending, 2);
    log.retry_saving(&root, Settings::default())?;
    let disk = Log::open(&root)?;
    assert!(disk.entries() == log.entries());
    assert_eq!(disk.entries().len(), CAPACITY + 3);
    assert!(
        disk.entries()
            .iter()
            .enumerate()
            .all(|(i, row)| row.details.id == Some(i as u64 + 1))
    );
    Ok(())
}
