//! Bounded, line-oriented local diagnostic history. Never retain a credential
//! field or log the contents of sign-in dialogs, forms and invites.
use crate::storage::{Root, atomic};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

mod details;
pub use details::Details;
mod settings;
pub use settings::{Filter, Format, Level, Settings};
mod export;
#[cfg(feature = "desktop")]
mod writer;
#[cfg(all(test, feature = "desktop"))]
mod writer_tests;
// Each free-text field can contain 4,096 four-byte characters. Keep room
// for all five, structured context, and metadata written by record_details.
const MAX_LINE: usize = 128 * 1024;
const STARTUP_LIMIT: u64 = 32 << 20;
const FILE: &str = "application.jsonl";
fn scope_or_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(alias = "timestamp")]
    pub at: String,
    #[serde(default)]
    pub error: bool,
    #[serde(alias = "message")]
    pub text: String,
    #[serde(default)]
    pub level: Level,
    #[serde(default, alias = "instanceId", deserialize_with = "scope_or_empty")]
    pub instance: String,
    #[serde(default)]
    pub category: String,
    #[serde(flatten)]
    pub details: Details,
}
#[derive(Default)]
pub struct Log {
    folder: Option<Root>,
    entries: VecDeque<Entry>,
    file: LogFile,
    #[cfg(feature = "desktop")]
    writer: Option<writer::Writer>,
    // Retain a bounded tail in order while the folder is unavailable.
    pending: usize,
    last_id: u64,
    settings: Settings,
}
#[derive(Clone, Copy, Default)]
struct LogFile {
    size: u64,
    needs_separator: bool,
}
pub fn scrub(text: &str) -> String {
    // Also cover header syntax and diagnostic values printed with spaces
    // around the separator. A private line stays private in every export.
    static PRIVATE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)\b(?:[a-z0-9_-]*(?:token|secret|password|credential)|api[-_]?key|authorization|set-cookie|cookie|session[-_]?id|user[-_]?code|device[-_]?code|code[-_]?(?:verifier|challenge)|oauth[-_]?state|rps[-_]?ticket|invite[-_]?key|authorization[-_]?code)["']?\s*(?:[=:]|%3d)|(?:[?&#]|%3f|%26|%23)(?:code|state|sig|key|assertion)(?:=|%3d)|https?://[^/\s]+:[^/\s]+@"#).unwrap()
    });
    let flat = text.to_ascii_lowercase();
    if [
        "--accesstoken",
        "--clientid",
        "access_token",
        "access token",
        "refreshtoken",
        "refresh_token",
        "authorization:",
        "x-session-token",
        "x-invite-secret",
        "#secret=",
        "secret=",
        "bearer ",
        "sessiontoken",
        "session_token",
        "invite_secret",
        "invitesecret",
        "dpapi:1:",
        "password=",
        "password\":",
        "client_secret",
        "user_code",
        "device_code",
        "?token=",
        "&token=",
        "accesstoken\":",
        "--session ",
        "identitytoken",
        "xbl3.0 ",
    ]
    .iter()
    .any(|key| flat.contains(key))
        || PRIVATE.is_match(text)
    {
        return "[Private sign-in data omitted]".into();
    }
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n'))
        .take(4096)
        .collect()
}

fn expired(when: SystemTime, settings: &Settings) -> bool {
    when.elapsed()
        .is_ok_and(|age| age >= Duration::from_secs(settings.retention_days * 86400))
}

/// Count only archives created by this logger. Other logs and user exports in
/// the directory are never part of rotation, cleanup, or Clear.
fn archives(dir: &Root) -> Result<Vec<(SystemTime, PathBuf)>> {
    let mut owned = Vec::new();
    for entry in fs::read_dir(dir.path())? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(file) = name.to_str() else { continue };
        let Some(id) = file
            .strip_prefix("application-")
            .and_then(|n| n.strip_suffix(".jsonl"))
        else {
            continue;
        };
        if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let path = dir.child(file)?;
        if path.is_file() {
            owned.push((path.metadata()?.modified()?, path));
        }
    }
    owned.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    Ok(owned)
}
fn retain(dir: &Root, settings: &Settings) -> Result<Vec<PathBuf>> {
    let mut kept = Vec::new();
    for (when, path) in archives(dir)? {
        if kept.len() + 1 >= settings.max_files || expired(when, settings) {
            fs::remove_file(path)?;
        } else {
            kept.push(path);
        }
    }
    Ok(kept)
}

impl Log {
    pub fn open(profile: &Root) -> Result<Self> {
        Self::configured(profile, Settings::default())
    }
    pub fn configured(profile: &Root, settings: Settings) -> Result<Self> {
        settings.validate()?;
        let folder = profile.dir("logs")?;
        let path = folder.child(FILE)?;
        let mut log = Self {
            folder: Some(folder.clone()),
            settings,
            ..Default::default()
        };
        let mut budget = STARTUP_LIMIT;
        if path.try_exists()? {
            let meta = path.metadata()?;
            ensure!(
                meta.is_file(),
                "The application log path must point to a file."
            );
            if expired(meta.modified()?, &log.settings) {
                atomic(&path, |_| Ok(()))?;
            } else {
                log.file.size = meta.len();
                if log.file.size > 0 {
                    let mut file = File::open(&path)?;
                    file.seek(SeekFrom::End(-1))?;
                    let mut last = [0];
                    file.read_exact(&mut last)?;
                    log.file.needs_separator = last[0] != b'\n';
                }
                log.load_tail(&path, &mut budget)?;
            }
        }
        for archive in retain(&folder, &log.settings)? {
            if log.entries.len() >= log.settings.max_logs || budget == 0 {
                break;
            }
            log.load_tail(&archive, &mut budget)?;
        }
        Ok(log)
    }

    /// Work backwards in bounded blocks. Opening a profile with a large log
    /// should cost about as much as opening one with just the visible rows.
    fn load_tail(&mut self, path: &Path, budget: &mut u64) -> Result<()> {
        let mut file = File::open(path)?;
        let mut end = file.metadata()?.len();
        let mut buf = vec![0; MAX_LINE];
        let mut line = Vec::new();
        let mut discard = false;
        while end > 0 && *budget > 0 {
            let len = end.min(buf.len() as u64).min(*budget);
            end -= len;
            *budget -= len;
            file.seek(SeekFrom::Start(end))?;
            let bytes = &mut buf[..len as usize];
            file.read_exact(bytes)?;
            for &byte in bytes.iter().rev() {
                if byte == b'\n' {
                    if !discard && !line.is_empty() {
                        self.read_entry(&mut line);
                    }
                    if self.entries.len() >= self.settings.max_logs {
                        return Ok(());
                    }
                    line.clear();
                    discard = false;
                } else if line.len() < MAX_LINE {
                    line.push(byte);
                } else {
                    discard = true;
                }
            }
        }
        if end == 0 && !discard && !line.is_empty() {
            self.read_entry(&mut line);
        }
        Ok(())
    }

    fn read_entry(&mut self, line: &mut [u8]) {
        line.reverse();
        if let Ok(mut row) = serde_json::from_slice::<Entry>(line) {
            row.sanitize();
            self.last_id = self.last_id.max(row.details.id.unwrap_or_default());
            if row.error && row.level < Level::Error {
                row.level = Level::Error;
            }
            row.error = row.level >= Level::Error;
            self.entries.push_front(row);
        }
    }
    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    pub fn entries(&self) -> &VecDeque<Entry> {
        &self.entries
    }
    pub fn latest_id(&self) -> u64 {
        self.last_id
    }
    pub fn unsaved(&self) -> bool {
        #[cfg(feature = "desktop")]
        if self.writer.as_ref().is_some_and(writer::Writer::stopped) {
            return true;
        }
        self.folder.is_none() || self.pending != 0
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn write_in_background(&mut self) {
        self.writer.get_or_insert_default();
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn drain_writer(&mut self) {
        let Some(writer) = &mut self.writer else {
            return;
        };
        if let Some((file, saved)) = writer.drain() {
            self.file = file;
            // An error may have left more than one record in the queue.
            self.pending = self
                .entries
                .iter()
                .rev()
                .take_while(|row| row.details.id.unwrap_or_default() > saved)
                .count();
        }
    }
    /// Reopen this profile and append only the retained, unsaved records.
    /// Never renumber a live record. A pending notice may point straight at it.
    pub fn retry_saving(&mut self, profile: &Root, settings: Settings) -> Result<()> {
        if !self.unsaved() {
            return Ok(());
        }
        if let Some(folder) = &self.folder {
            ensure!(
                profile.child("logs")? == folder.path(),
                "Select the original log folder."
            );
        }
        #[cfg(feature = "desktop")]
        {
            ensure!(
                self.writer.as_ref().is_none_or(writer::Writer::idle),
                "The log is still saving. Retry in a moment."
            );
            self.drain_writer();
        }
        let mut disk = Self::configured(profile, settings)?;
        while self.pending != 0 {
            let entry = &self.entries[self.entries.len() - self.pending];
            let id = entry.details.id.unwrap_or_default();
            if id > disk.last_id {
                disk.append(entry)?;
                disk.last_id = id;
                disk.push_memory(entry.clone());
            } else {
                // A previous write might have reached disk without its final
                // newline. A different history must never be overwritten.
                ensure!(
                    disk.entries.iter().any(|e| e == entry),
                    "The saved log changed. Export the events in this window to keep both copies."
                );
            }
            self.pending -= 1;
        }
        #[cfg(feature = "desktop")]
        {
            disk.writer = self.writer.take();
        }
        *self = disk;
        Ok(())
    }
    fn push_memory(&mut self, entry: Entry) {
        if self.entries.len() >= self.settings.max_logs {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }
    pub fn push(&mut self, text: &str, error: bool) -> Result<()> {
        self.record(
            text,
            if error { Level::Error } else { Level::Info },
            "Application",
            "",
        )
    }
    pub fn record(
        &mut self,
        text: &str,
        level: Level,
        category: &str,
        instance: &str,
    ) -> Result<()> {
        self.record_details(text, level, category, instance, Details::default())
    }
    pub fn record_details(
        &mut self,
        text: &str,
        level: Level,
        category: &str,
        instance: &str,
        mut details: Details,
    ) -> Result<()> {
        // History may already exist if the log could not be opened at startup.
        // Give this session its own monotonically increasing range.
        if self.folder.is_none() && self.last_id == 0 {
            self.last_id = chrono::Utc::now().timestamp_micros().unsigned_abs();
        }
        self.last_id = self.last_id.wrapping_add(1).max(1);
        details.id = Some(self.last_id);
        details.sanitize();
        let row = Entry {
            details,
            at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            error: level >= Level::Error,
            text: scrub(text),
            level,
            category: scrub(category),
            instance: scrub(instance),
        };
        // A full or unavailable disk should not block every subsequent
        // action with another failed write. The viewer can resume logging.
        let buffered = self.unsaved();
        let result = if buffered { Ok(()) } else { self.append(&row) };
        self.push_memory(row);
        if buffered || result.is_err() {
            self.pending = (self.pending + 1).min(self.entries.len());
        }
        result
    }
    fn append(&mut self, entry: &Entry) -> Result<()> {
        if let Some(dir) = &self.folder {
            #[cfg(feature = "desktop")]
            if let Some(writer) = &mut self.writer {
                return writer.queue(dir, self.file, entry, &self.settings);
            }
            self.file.append(dir, entry, &self.settings)?;
        }
        Ok(())
    }
    /// Discard the bounded in-memory cache only. Rotation uses the file size.
    pub fn clear_memory(&mut self) {
        self.pending = 0;
        self.entries.clear();
    }
    pub fn apply_settings(&mut self, settings: Settings) -> Result<()> {
        settings.validate()?;
        let trim = self.entries.len().saturating_sub(settings.max_logs);
        self.entries.drain(..trim);
        self.pending = self.pending.min(self.entries.len());
        self.settings = settings;
        Ok(())
    }
    pub fn clear(&mut self) -> Result<()> {
        #[cfg(feature = "desktop")]
        self.drain_writer();
        if let Some(dir) = &self.folder {
            for (_, path) in archives(dir)? {
                fs::remove_file(path)?;
            }
            atomic(&dir.child(FILE)?, |_| Ok(()))?;
        }
        self.clear_memory();
        self.file = LogFile::default();
        Ok(())
    }
}

impl LogFile {
    fn append(&mut self, dir: &Root, entry: &Entry, settings: &Settings) -> Result<()> {
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let path = dir.child(FILE)?;
        if self.size + line.len() as u64 > settings.max_file_size * (1 << 20) {
            let archived = dir.child(&format!(
                "application-{}.jsonl",
                uuid::Uuid::new_v4().simple()
            ))?;
            ensure!(!archived.try_exists()?, "Log archive already exists");
            if path.try_exists()? {
                ensure!(
                    path.is_file(),
                    "The application log path must point to a file."
                );
                fs::rename(&path, archived)?;
            }
            self.size = 0;
            self.needs_separator = false;
            retain(dir, settings)?;
        }
        if self.needs_separator {
            line.insert(0, b'\n');
        }
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)?
            .write_all(&line)?;
        self.needs_separator = false;
        self.size += line.len() as u64;
        Ok(())
    }
}
