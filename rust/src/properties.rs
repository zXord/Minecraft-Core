//! Lossless Java properties editor. Only changed logical lines are rewritten.
use crate::storage::{Root, bytes, write_bytes};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

const LIMIT: u64 = 1024 * 1024;
const SPACE: [char; 3] = [' ', '\t', '\x0c'];

#[derive(Clone)]
pub struct Properties {
    lines: Vec<Line>,
    values: BTreeMap<String, String>,
    changes: BTreeMap<String, String>,
    newline: Vec<u8>,
}

impl Default for Properties {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            values: BTreeMap::new(),
            changes: BTreeMap::new(),
            newline: vec![b'\n'],
        }
    }
}

#[derive(Clone)]
struct Line {
    key: Option<String>,
    raw: Vec<u8>,
    ending: Vec<u8>,
}

fn decode(text: &str) -> Result<String> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            continue;
        }
        let Some(next) = chars.next() else { break };
        if next == 'u' {
            let mut word = 0u16;
            for _ in 0..4 {
                word = word * 16
                    + chars
                        .next()
                        .and_then(|c| c.to_digit(16))
                        .context("Invalid Unicode property escape")? as u16;
            }
            out.push(word);
        } else {
            let c = match next {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'f' => '\x0c',
                v => v,
            };
            out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
    }
    Ok(String::from_utf16(&out)?)
}

fn encode(text: &str) -> String {
    let mut escaped = String::new();
    for (i, ch) in text.encode_utf16().enumerate() {
        match ch {
            92 => escaped.push_str("\\\\"),
            32 if i == 0 => escaped.push_str("\\ "),
            32..=126 => escaped.push(ch as u8 as char),
            _ => escaped.push_str(&format!("\\u{ch:04X}")),
        }
    }
    escaped
}

fn entry(text: &str) -> Result<Option<(String, String)>> {
    let text = text.trim_start_matches(SPACE);
    if text.is_empty() || text.starts_with(['#', '!']) {
        return Ok(None);
    }
    let mut escaped = false;
    let mut at = text.len();
    for (i, c) in text.char_indices() {
        if !escaped && (SPACE.contains(&c) || c == '=' || c == ':') {
            at = i;
            break;
        }
        escaped = !escaped && c == '\\';
    }
    let (key, tail) = text.split_at(at);
    let tail = tail.trim_start_matches(SPACE);
    let value = tail
        .strip_prefix(['=', ':'])
        .unwrap_or(tail)
        .trim_start_matches(SPACE);
    Ok(Some((decode(key)?, decode(value)?)))
}

impl Properties {
    pub fn load(root: &Root) -> Result<Self> {
        let path = root.child("server.properties")?;
        if path.try_exists()? {
            Self::parse(&bytes(&path, LIMIT)?)
        } else {
            Self::parse(&[])
        }
    }
    pub fn parse(input: &[u8]) -> Result<Self> {
        ensure!(
            input.len() as u64 <= LIMIT,
            "server.properties exceeds 1 MiB"
        );
        let mut result = Self::default();
        let utf8 = std::str::from_utf8(input).is_ok();
        let mut pos = 0;
        while pos < input.len() {
            let start = pos;
            let mut logical = String::new();
            let ending = loop {
                let begin = pos;
                while pos < input.len() && !matches!(input[pos], b'\r' | b'\n') {
                    pos += 1;
                }
                let end = pos;
                if input.get(pos) == Some(&b'\r') {
                    pos += 1;
                }
                if input.get(pos) == Some(&b'\n') {
                    pos += 1;
                }
                let endline = &input[end..pos];
                if begin == 0 && !endline.is_empty() {
                    result.newline = endline.into();
                }
                let raw = &input[begin..end];
                let text = if utf8 {
                    std::str::from_utf8(raw)?.to_owned()
                } else {
                    raw.iter().map(|&b| b as char).collect()
                };
                let comment =
                    start == begin && text.trim_start_matches(SPACE).starts_with(['#', '!']);
                logical.push_str(text.trim_start_matches(SPACE));
                let continuation =
                    !comment && raw.iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1;
                if !continuation || pos == input.len() {
                    break endline.to_vec();
                }
                logical.pop();
            };
            let key = if let Some((key, value)) = entry(&logical)? {
                result.values.insert(key.clone(), value);
                Some(key)
            } else {
                None
            };
            result.lines.push(Line {
                key,
                raw: input[start..pos].to_vec(),
                ending,
            });
        }
        Ok(result)
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }
    pub fn entries(&self) -> &BTreeMap<String, String> {
        &self.values
    }
    pub(crate) fn require_authentication(&self) -> Result<()> {
        // Java defaults to online mode when the key is absent. An existing
        // offline world may use different player IDs, so never convert it silently.
        ensure!(
            self.get("online-mode")
                .is_none_or(|value| value.eq_ignore_ascii_case("true")),
            "Online Mode is required. Back up this world before enabling it in Properties. Existing players may have different IDs."
        );
        Ok(())
    }
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        ensure!(
            name != "online-mode" || value.eq_ignore_ascii_case("true"),
            "Online Mode is required for verified players."
        );
        self.record(name, value)
    }
    fn record(&mut self, name: &str, value: &str) -> Result<()> {
        ensure!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)),
            "Invalid property name"
        );
        ensure!(
            !value.chars().any(char::is_control),
            "Enter a single line of text"
        );
        self.values.insert(name.into(), value.into());
        self.changes
            .insert(name.into(), format!("{name}={}", encode(value)));
        Ok(())
    }
    pub fn network(&mut self, port: u16, loopback: bool) -> Result<()> {
        ensure!(port != 0, "Invalid server port");
        self.set("server-port", &port.to_string())?;
        if loopback {
            self.set("server-ip", "127.0.0.1")?;
        }
        Ok(())
    }
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut remaining = self.changes.clone();
        for line in &self.lines {
            if let Some(key) = &line.key
                && self.changes.contains_key(key)
            {
                if let Some(replacement) = remaining.remove(key) {
                    out.extend_from_slice(replacement.as_bytes());
                    out.extend_from_slice(&line.ending);
                }
            } else {
                out.extend_from_slice(&line.raw);
            }
        }
        if !remaining.is_empty() && !out.is_empty() {
            if !matches!(out.last(), Some(b'\n' | b'\r')) {
                out.extend_from_slice(&self.newline);
            }
            if out
                .iter()
                .rev()
                .skip_while(|&&b| matches!(b, b'\r' | b'\n'))
                .take_while(|&&b| b == b'\\')
                .count()
                % 2
                == 1
            {
                out.extend_from_slice(&self.newline);
            }
        }
        for line in remaining.into_values() {
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(&self.newline);
        }
        out
    }
    pub fn save(&self, root: &Root) -> Result<()> {
        let data = self.bytes();
        ensure!(data.len() as u64 <= LIMIT, "File is too large");
        write_bytes(&root.child("server.properties")?, &data)
    }
}

pub fn public(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ![
        "password",
        "secret",
        "key",
        "token",
        "rcon",
        "management-server",
        "resource-pack",
        "url",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

impl Properties {
    /// Restore the instance's original document, including its comments and
    /// mod-specific properties. Never resurrect stale credentials, switch worlds
    /// or change access policy as a side effect of a gameplay reset.
    pub fn restored_defaults(&self, root: &Root) -> Result<Self> {
        let path = root.child("server.properties.default")?;
        ensure!(
            path.try_exists()?,
            "No default backup found. Save server properties first."
        );
        let mut next = Self::parse(&bytes(&path, LIMIT)?)
            .context("Cannot read the default properties backup")?;
        let protected = |key: &str| {
            !public(key)
                || matches!(
                    key,
                    "level-name"
                        | "server-ip"
                        | "server-port"
                        | "online-mode"
                        | "white-list"
                        | "enforce-whitelist"
                        | "enforce-secure-profile"
                        | "prevent-proxy-connections"
                        | "enable-query"
                        | "query.port"
                        | "enable-jmx-monitoring"
                )
        };
        next.lines
            .retain(|line| line.key.as_deref().is_none_or(|k| !protected(k)));
        next.values.retain(|k, _| !protected(k));
        for (key, value) in self.entries() {
            if protected(key) {
                // Keep protected values from the current world verbatim.
                // Restoring unrelated defaults must not change player IDs.
                next.record(key, value)?;
            }
        }
        Ok(next)
    }

    /// Only explicit edits create the original and rolling backups. Startup
    /// port synchronization must not replace a user's restore point.
    pub(crate) fn stage_edit(
        &self,
        root: &Root,
        batch: &mut crate::transaction::Batch,
        stamp: Option<&str>,
    ) -> Result<()> {
        let data = self.bytes();
        ensure!(data.len() as u64 <= LIMIT, "File is too large");
        if stamp.is_some() {
            let prior = bytes(&root.child("server.properties")?, LIMIT)?;
            if prior != data {
                if !root.child("server.properties.default")?.try_exists()? {
                    batch.put_checked("server.properties.default", &prior, None)?;
                }
                batch.put("server.properties.bak", &prior)?;
            }
        }
        batch.put_checked("server.properties", &data, stamp)
    }
}

pub(crate) mod fields;
