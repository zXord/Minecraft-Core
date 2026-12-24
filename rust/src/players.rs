use crate::storage::Root;
use anyhow::Result;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Operators,
    Whitelist,
    Banned,
    Addresses,
}
use crate::{properties::Properties, storage::read_or_default, transaction::Batch};
use anyhow::{Context, ensure};
use serde_json::json;
use std::{collections::BTreeMap, net::IpAddr};
use uuid::Uuid;

impl List {
    pub fn file(self) -> &'static str {
        match self {
            Self::Operators => "ops.json",
            Self::Whitelist => "whitelist.json",
            Self::Banned => "banned-players.json",
            Self::Addresses => "banned-ips.json",
        }
    }
    fn raw(self, root: &Root) -> Result<Vec<Value>> {
        read_or_default(&root.child(self.file())?)
    }
    pub fn read(self, root: &Root) -> Result<Vec<Value>> {
        let mut rows = self.raw(root)?;
        if self == Self::Addresses && !rows.is_empty() {
            // The old app persisted labels separately because Minecraft
            // rewrites the ban list and drops non-standard fields.
            let labels = address_labels(root).unwrap_or_default();
            for row in &mut rows {
                if let Some(text) = row.as_str() {
                    let (ip, player) = legacy_address(text);
                    *row = json!({"ip":ip,"playerName":player});
                }
                if address_player(row).is_none()
                    && let Some(ip) = self.entry(row)
                    && let Some(name) = labels.get(ip).filter(|name| valid_name(name))
                {
                    row["playerName"] = json!(name);
                }
            }
        }
        Ok(rows)
    }
    fn key(self) -> &'static str {
        if self == Self::Addresses {
            "ip"
        } else {
            "name"
        }
    }
    pub fn entry(self, row: &Value) -> Option<&str> {
        if self == Self::Addresses
            && let Some(text) = row.as_str()
        {
            return Some(legacy_address(text).0);
        }
        row.as_str().or_else(|| row[self.key()].as_str())
    }
    fn matches(self, row: &Value, name: &str) -> bool {
        self.entry(row).is_some_and(|v| {
            v.eq_ignore_ascii_case(name)
                || (self == Self::Addresses
                    && v.parse::<IpAddr>().is_ok_and(|ip| Ok(ip) == name.parse()))
        })
    }
    pub fn contains(self, root: &Root, name: &str) -> Result<bool> {
        Ok(self.raw(root)?.iter().any(|row| self.matches(row, name)))
    }
    pub fn edit(self, root: &Root, name: &str, add: bool, reason: &str) -> Result<()> {
        self.command(name, add, reason)?;
        let mut batch = Batch::start(root)?;
        crate::backup::assert_world_idle(root)?;
        let mut list = self.raw(root)?;
        let key = self.key();
        let same = |item: &Value| self.matches(item, name);
        if !add {
            list.retain(|v| !same(v));
        } else if !list.iter().any(same) {
            let mut row = json!({key:name});
            if self != Self::Addresses {
                let cache: Vec<Value> = read_or_default(&root.child("usercache.json")?)?;
                let known = cache
                    .iter()
                    .find(|v| same(v))
                    .and_then(|p| p["uuid"].as_str())
                    .and_then(|v| Uuid::parse_str(v).ok());
                let uuid = if let Some(id) = known {
                    id
                } else if Properties::load(root)?.get("online-mode") == Some("false") {
                    legacy_list_uuid(name)?
                } else {
                    None::<Uuid>.context(
                        "Unknown online player. Use this action while the server is running.",
                    )?
                };
                row["uuid"] = json!(uuid);
            }
            if self == Self::Operators {
                row["level"] = json!(4);
                row["bypassesPlayerLimit"] = json!(false);
            }
            if matches!(self, Self::Banned | Self::Addresses) {
                row["created"] = json!(
                    chrono::Local::now()
                        .format("%Y-%m-%d %H:%M:%S %z")
                        .to_string()
                );
                row["source"] = json!("Core Launcher");
                row["expires"] = json!("forever");
                row["reason"] = json!(if reason.is_empty() {
                    "Banned by an operator."
                } else {
                    reason
                });
            }
            list.push(row);
        }
        if self == Self::Addresses && !add {
            change_label(root, &mut batch, name, None)?;
        }
        batch.json(self.file(), &list)?;
        batch.commit(&Default::default())
    }
    pub fn command(self, name: &str, add: bool, reason: &str) -> Result<String> {
        if self == Self::Addresses {
            name.parse::<IpAddr>().context("Invalid IP address")?;
        } else {
            ensure!(valid_name(name), "Invalid Minecraft player name");
        }
        ensure!(
            reason.len() <= 256 && !reason.chars().any(char::is_control),
            "Invalid reason"
        );
        let command = match (self, add) {
            (Self::Operators, true) => "op",
            (Self::Operators, false) => "deop",
            (Self::Whitelist, true) => "whitelist add",
            (Self::Whitelist, false) => "whitelist remove",
            (Self::Banned, true) => "ban",
            (Self::Banned, false) => "pardon",
            (Self::Addresses, true) => "ban-ip",
            (Self::Addresses, false) => "pardon-ip",
        };
        let mut line = format!("{command} {name}");
        if add && matches!(self, Self::Addresses | Self::Banned) && !reason.trim().is_empty() {
            line.push(' ');
            line.push_str(reason.trim());
        }
        Ok(line)
    }
}

const IP_MAP: &str = "player-ip-map.json";

pub(crate) fn valid_name(name: &str) -> bool {
    (1..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

// Old player lists in a converted world can contain Java's name-based
// IDs. Reproduce those IDs only for list maintenance, never for signing in.
fn legacy_list_uuid(name: &str) -> Result<Uuid> {
    use md5::{Digest, Md5};
    ensure!(
        name.len() >= 3 && valid_name(name),
        "Invalid legacy player name"
    );
    let digest = Md5::digest(format!("OfflinePlayer:{name}"));
    Ok(uuid::Builder::from_md5_bytes(digest.into()).into_uuid())
}

#[test]
fn legacy_list_ids_still_match_old_worlds() -> Result<()> {
    assert_eq!(
        legacy_list_uuid("CodexGuest")?.to_string(),
        "e5d33a03-c004-3b38-a014-60cf77e91525"
    );
    for invalid in ["ab", "abc-def", "12345678901234567", " a1", "علي", "abc\n"] {
        assert!(legacy_list_uuid(invalid).is_err());
    }
    Ok(())
}

fn legacy_address(value: &str) -> (&str, Option<&str>) {
    if let Some((ip, tail)) = value.split_once(" (Player: ")
        && ip.parse::<IpAddr>().is_ok()
        && let Some(player) = tail.strip_suffix(')')
    {
        return (ip, Some(player).filter(|p| valid_name(p)));
    }
    (value, None)
}

pub fn address_player(row: &Value) -> Option<&str> {
    ["playerName", "player", "name"]
        .iter()
        .filter_map(|key| row[*key].as_str())
        .find(|value| !value.eq_ignore_ascii_case("Unknown") && valid_name(value))
}

pub(crate) fn last_banned_player(root: &Root) -> Result<Option<String>> {
    let rows = List::Addresses.read(root)?;
    Ok(rows
        .iter()
        .filter(|row| address_player(row).is_some())
        .max_by_key(|row| row["created"].as_str())
        .and_then(address_player)
        .map(str::to_owned))
}

fn address_labels(root: &Root) -> Result<BTreeMap<String, String>> {
    read_or_default(&root.child(IP_MAP)?)
}

fn change_label(root: &Root, batch: &mut Batch, ip: &str, name: Option<&str>) -> Result<()> {
    let address = ip.parse::<IpAddr>()?;
    let mut labels = match address_labels(root) {
        Ok(data) => data,
        Err(_) if name.is_none() => return Ok(()), // A damaged label file must never prevent a pardon.
        Err(e) => return Err(e),
    };
    let before = labels.len();
    labels.retain(|key, _| key.parse::<IpAddr>() != Ok(address));
    if let Some(name) = name {
        ensure!(valid_name(name), "Invalid Minecraft player name");
        labels.insert(ip.into(), name.into());
    } else if labels.len() == before {
        return Ok(());
    }
    batch.json(IP_MAP, &labels)
}

pub(crate) fn label_address(root: &Root, ip: &str, name: Option<&str>) -> Result<()> {
    let mut batch = Batch::live(root)?;
    if name.is_some() {
        ensure!(
            List::Addresses.contains(root, ip)?,
            "The address ban is no longer present"
        );
    }
    change_label(root, &mut batch, ip, name)?;
    batch.commit(&Default::default())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlayerAction {
    Change(List, bool),
    Kick,
}

pub(crate) fn actions(
    op: bool,
    whitelisted: bool,
    banned: bool,
) -> impl Iterator<Item = (&'static str, PlayerAction)> {
    use PlayerAction::{Change, Kick};
    [
        (
            !banned,
            if op { "Deop" } else { "Op" },
            Change(List::Operators, !op),
        ),
        (
            whitelisted || !banned,
            if whitelisted {
                "Remove from Whitelist"
            } else {
                "Whitelist"
            },
            Change(List::Whitelist, !whitelisted),
        ),
        (!banned, "Ban", Change(List::Banned, true)),
        (true, "Kick", Kick),
        (!banned, "Ban IP", Change(List::Addresses, true)),
    ]
    .into_iter()
    .filter_map(|(show, label, action)| show.then_some((label, action)))
}
