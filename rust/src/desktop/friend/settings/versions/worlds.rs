//! Check world headers once, off the UI thread, when a player asks to switch.
//! The launcher never rewrites a world or starts Minecraft to convert it.
use super::*;
use crate::{
    desktop::Confirmation,
    job::Job,
    storage::{Root, bytes, optional_meta},
};
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::{fs, io::Read, path::Path};

const MCREGION: i32 = 19132;
const BRIDGE: [u32; 3] = [1, 6, 4];

fn release(text: &str) -> Option<[u32; 3]> {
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
struct Header {
    version: Option<i32>,
    #[serde(rename = "Version")]
    game: Option<Game>,
}

#[derive(Deserialize)]
struct Game {
    #[serde(rename = "Name")]
    name: Option<String>,
}

fn header(path: &Path) -> Result<Header> {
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

#[derive(Default)]
struct Worlds {
    found: bool,
    legacy: bool,
    newest: Option<[u32; 3]>,
    unknown: bool,
}

impl Worlds {
    fn inspect(root: &Root, job: &Job) -> Result<Self> {
        let mut result = Self::default();
        for entry in fs::read_dir(root.child("saves")?)? {
            job.check()?;
            let path = entry?.path();
            if !optional_meta(&path)?.is_some_and(|m| m.is_dir()) {
                continue;
            }
            let file = Root::open(&path)?.child("level.dat")?;
            if !file.try_exists()? {
                continue;
            }
            result.found = true;
            let Ok(meta) = header(&file) else {
                result.unknown = true;
                continue;
            };
            result.legacy |= meta.version == Some(MCREGION);
            if let Some(name) = meta.game.and_then(|v| v.name) {
                result.newest = result.newest.max(release(&name));
            }
        }
        job.check()?;
        Ok(result)
    }
}

enum Advice {
    Ready,
    Legacy { offer_bridge: bool },
    Downgrade,
    EnableMods,
    Mods,
    Unknown,
}

impl Worlds {
    fn advice(
        &self,
        current: &Runtime,
        target: &Runtime,
        pack: bool,
        releases: &[String],
    ) -> Advice {
        if !self.found {
            return Advice::Ready;
        }
        // Prefer the official release order. A pack or a saved version can
        // be selected before the picker has downloaded that list.
        let from = &current.minecraft_version;
        let to = &target.minecraft_version;
        let rank = |mc: &str| releases.iter().position(|v| v == mc);
        let older = rank(from)
            .zip(rank(to))
            .map(|(a, b)| a < b)
            .or_else(|| release(from).zip(release(to)).map(|(a, b)| a > b));
        if older == Some(true)
            || self
                .newest
                .zip(release(to))
                .is_some_and(|(world, mc)| world > mc)
        {
            return Advice::Downgrade;
        }

        let legacy = self.legacy || (self.unknown && release(from).is_some_and(|v| v < [1, 2, 0]));
        if legacy
            && !pack
            && current.loader_family == "vanilla"
            && release(to).is_some_and(|v| v > BRIDGE)
        {
            // Never automatically suggest opening a newer or modded world
            // in an old vanilla runtime.
            return Advice::Legacy {
                offer_bridge: release(from).is_some_and(|v| v < BRIDGE)
                    && self.newest.is_none_or(|v| v <= BRIDGE),
            };
        }
        if !pack && current.loader_family == "vanilla" && target.loader_family != "vanilla" {
            Advice::EnableMods
        } else if pack || current.loader_family != "vanilla" || target.loader_family != "vanilla" {
            Advice::Mods
        } else if self.unknown || older.is_none() {
            Advice::Unknown
        } else {
            Advice::Ready
        }
    }
}

impl Desktop {
    pub(in crate::desktop) fn review_worlds(
        &mut self,
        target: Runtime,
        installing: bool,
        apply: impl FnOnce(&mut Self) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let item = self.selected()?;
        ensure!(
            item.is_standalone() && !self.hub.active(&item.id),
            "Close Minecraft before switching versions."
        );
        let Some(source) = item.worlds()? else {
            return apply(self);
        };
        let current = match source.previous {
            Some(version) => version.runtime,
            None => self.friend.config.local_runtime(item)?,
        };
        let id = item.id.clone();
        let pack = self.friend.config.personal_pack.is_some();
        let page = self.page;
        let epoch = self.epoch;
        let finish = move |app: &mut Self, bridge: bool| {
            ensure!(
                app.id() == id && app.page == page && app.epoch == epoch && !app.hub.active(&id),
                "Review the version again."
            );
            if bridge {
                app.use_runtime(Runtime::new("1.6.4", "vanilla", "")?)
            } else {
                apply(app)
            }
        };
        self.run(
            "Checking saved worlds",
            move |_, job| Worlds::inspect(&source.game, &job),
            move |app, worlds| {
                ensure!(app.page == page, "Review the version again.");
                let advice = worlds.advice(&current, &target, pack, &app.setup.releases);
                app.world_advice(advice, &target.minecraft_version, pack, installing, finish)
            },
        );
        Ok(())
    }

    fn world_advice(
        &mut self,
        advice: Advice,
        to: &str,
        pack: bool,
        installing: bool,
        finish: impl FnOnce(&mut Self, bool) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let (title, mut message, action) = match advice {
            Advice::Ready => return finish(self, false),
            Advice::Legacy { offer_bridge } => {
                let body = format!(
                    "For a world from before Minecraft 1.2, open it in 1.6.4 and choose Save and Quit. Then switch to {to}. Keep newer worlds closed in 1.6.4."
                );
                if offer_bridge {
                    self.confirm_with_option(
                        "Upgrade older worlds",
                        body,
                        "Continue",
                        "Use 1.6.4 first",
                        finish,
                    );
                } else {
                    self.confirm(
                        Confirmation::Standard,
                        "Older worlds need 1.6.4",
                        body,
                        "Switch anyway",
                        move |app| finish(app, false),
                    );
                }
                return Ok(());
            }
            Advice::Downgrade => (
                "Switch to an older version?",
                format!("Opening a newer world in Minecraft {to} can damage it."),
                "Switch anyway",
            ),
            Advice::EnableMods => (
                "Use your worlds with mods?",
                "Back up any worlds you care about before opening them with mods. Removing mods later can remove blocks and items.".to_owned(),
                "Enable mods",
            ),
            Advice::Mods => (
                "Check your mods first",
                "Changed or missing mods can remove blocks and items from a world.".to_owned(),
                "Switch version",
            ),
            Advice::Unknown => (
                "Check your worlds first",
                "Core couldn't verify every world's version.".to_owned(),
                "Switch anyway",
            ),
        };
        if pack {
            message.push_str(" Check the pack author's instructions before opening a world.");
        }
        message.push_str(" Core uses the same saves and makes no backup.");
        let kind = if matches!(advice, Advice::Downgrade) {
            Confirmation::Protected
        } else {
            Confirmation::Standard
        };
        self.confirm(
            kind,
            title,
            message,
            if installing {
                "Install & switch"
            } else {
                action
            },
            move |app| finish(app, false),
        );
        Ok(())
    }
}
