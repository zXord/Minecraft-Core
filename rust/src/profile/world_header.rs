//! Bounded, read-only version checks shared by imports and version changes.
use crate::storage::bytes;
use anyhow::{Result, ensure};
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::{io::Read, path::Path};

#[cfg(feature = "desktop")]
pub(crate) const MCREGION: i32 = 19132;
#[cfg(feature = "desktop")]
pub(crate) const BRIDGE: [u32; 3] = [1, 6, 4];

#[cfg(feature = "desktop")]
pub(crate) fn release(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let mut number = [0; 3];
    for value in &mut number {
        let Some(part) = parts.next() else { break };
        *value = part.parse().ok()?;
    }
    parts.next().is_none().then_some(number)
}

#[derive(Deserialize)]
struct Level {
    #[serde(rename = "Data")]
    data: Header,
}

#[derive(Deserialize)]
pub(crate) struct Header {
    #[cfg(windows)]
    #[serde(rename = "DataVersion")]
    pub(crate) data_version: Option<i32>,
    #[cfg(feature = "desktop")]
    pub(crate) version: Option<i32>,
    #[cfg(feature = "desktop")]
    #[serde(rename = "Version")]
    pub(crate) game: Option<Game>,
}

#[cfg(feature = "desktop")]
#[derive(Deserialize)]
pub(crate) struct Game {
    #[serde(rename = "Name")]
    pub(crate) name: Option<String>,
}

pub(crate) fn header(path: &Path) -> Result<Header> {
    const LIMIT: u64 = 8 << 20;
    let raw = bytes(path, LIMIT)?;
    let data = if raw.starts_with(&[31, 139]) {
        let mut unpacked = Vec::new();
        GzDecoder::new(&raw[..])
            .take(LIMIT + 1)
            .read_to_end(&mut unpacked)?;
        ensure!(unpacked.len() as u64 <= LIMIT, "World header is too large");
        unpacked
    } else {
        raw
    };
    let level: Level =
        fastnbt::from_bytes_with_opts(&data, fastnbt::DeOpts::new().max_seq_len(1 << 20))?;
    Ok(level.data)
}
