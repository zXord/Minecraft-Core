//! Private Minecraft boots can still bind Simple Voice Chat to all adapters
//! when its bind_address is blank. Scope the override to this Java child.
//! The game routinely rewrites comments and defaults while starting.
use crate::{
    properties::Properties,
    storage::{self, Root},
};
use anyhow::{Context, Result, ensure};
use std::{fs, io::Write};

const BINDING: &str = "bind_address";
const LOCAL: &str = "127.0.0.1";
const LIMIT: u64 = 1 << 20;

#[derive(Default)]
pub(super) struct LocalVoice(Vec<Override>);

struct Override {
    root: Root,
    path: &'static str,
    before: Option<Vec<u8>>,
    applied: Vec<u8>,
}

// Match the main distribution, not add-ons like voicechat-interaction.
fn voice_jar(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jar") else {
        return false;
    };
    ["voicechat", "simplevoicechat", "simple-voice-chat"]
        .iter()
        .any(|id| {
            if stem == *id {
                return true;
            }
            let Some(rest) = stem.strip_prefix(id).and_then(|v| v.strip_prefix('-')) else {
                return false;
            };
            let loader = rest.split('-').next().unwrap_or_default();
            matches!(
                loader,
                "fabric" | "forge" | "neoforge" | "quilt" | "bukkit" | "paper" | "spigot"
            ) || loader.as_bytes().first().is_some_and(u8::is_ascii_digit)
        })
}

fn installed(root: &Root, folder: &str) -> Result<bool> {
    let dir = root.child(folder)?;
    if !dir.is_dir() {
        return Ok(false);
    }
    for entry in fs::read_dir(dir)? {
        let file = entry?;
        let name = file.file_name().to_string_lossy().to_ascii_lowercase();
        if voice_jar(&name) && file.file_type()?.is_file() {
            return Ok(true);
        }
    }
    Ok(false)
}

impl LocalVoice {
    pub(super) fn prepare(root: &Root) -> Result<Self> {
        let mut settings = Self::default();
        for (folder, path) in [
            ("mods", "config/voicechat/voicechat-server.properties"),
            ("plugins", "plugins/voicechat/voicechat-server.properties"),
        ] {
            if installed(root, folder)?
                && let Some(change) = Override::apply(root, path).with_context(|| {
                    format!("Could not limit Simple Voice Chat to this PC. Check {path}")
                })?
            {
                settings.0.push(change);
            }
        }
        Ok(settings)
    }

    pub(super) fn restore(&mut self) -> Result<()> {
        while let Some(change) = self.0.last() {
            change
                .restore()
                .context("Could not restore the Simple Voice Chat address")?;
            self.0.pop();
        }
        Ok(())
    }
}

impl Drop for LocalVoice {
    fn drop(&mut self) {
        // Also cover a failed spawn or a child stopped during setup.
        for change in self.0.drain(..).rev() {
            let _ = change.restore();
        }
    }
}

impl Override {
    fn apply(root: &Root, path: &'static str) -> Result<Option<Self>> {
        let file = root.child(path)?;
        let before = file
            .try_exists()?
            .then(|| storage::bytes(&file, LIMIT))
            .transpose()?;
        let mut settings = Properties::parse(before.as_deref().unwrap_or_default())?;
        if settings.get(BINDING) == Some(LOCAL) {
            return Ok(None);
        }
        settings.set(BINDING, LOCAL)?;
        let applied = settings.bytes();
        ensure!(applied.len() as u64 <= LIMIT, "Voice settings too large");
        let change = Self {
            root: root.clone(),
            path,
            before,
            applied,
        };
        if let Some(old) = change.before.as_deref() {
            change.replace(old, &change.applied)?;
        } else {
            let parent = root.dir(path.rsplit_once('/').unwrap().0)?;
            let mut new = tempfile::NamedTempFile::new_in(parent.path())?;
            new.write_all(&change.applied)?;
            new.as_file().sync_all()?;
            new.persist_noclobber(root.child(path)?)?;
        }
        Ok(Some(change))
    }

    fn replace(&self, expected: &[u8], data: &[u8]) -> Result<()> {
        ensure!(data.len() as u64 <= LIMIT, "Voice settings too large");
        storage::atomic_if(&self.root.child(self.path)?, |f| {
            f.write_all(data)?;
            ensure!(
                storage::bytes(&self.root.child(self.path)?, LIMIT)? == expected,
                "Voice settings changed while saving"
            );
            Ok(true)
        })?;
        Ok(())
    }

    fn restore(&self) -> Result<()> {
        let file = self.root.child(self.path)?;
        if !file.try_exists()? {
            return Ok(());
        }
        let current = storage::bytes(&file, LIMIT)?;
        if current == self.applied {
            if let Some(bytes) = &self.before {
                self.replace(&current, bytes)?;
            } else {
                fs::remove_file(file)?;
            }
            return Ok(());
        }
        // Keep generated settings and edits made during play. Only replace
        // the local binding if nobody has chosen another value in the meantime.
        let mut settings = Properties::parse(&current)?;
        if settings.get(BINDING) == Some(LOCAL) {
            let old = Properties::parse(self.before.as_deref().unwrap_or_default())?;
            settings.set(BINDING, old.get(BINDING).unwrap_or(""))?;
            self.replace(&current, &settings.bytes())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const FILE: &str = "config/voicechat/voicechat-server.properties";
    const PLUGIN: &str = "plugins/voicechat/voicechat-server.properties";
    const PACK: &[u8] = b"# Simple Voice Chat\r\nport=24454\r\nbind_address=\r\nvoice_host=\r\n";

    fn binding(root: &Root, name: &str) -> Result<String> {
        Ok(Properties::parse(&fs::read(root.child(name)?)?)?
            .get("bind_address")
            .unwrap_or_default()
            .to_owned())
    }

    #[test]
    fn private_pack_sets_an_explicit_local_address_and_restores_the_original_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        root.dir("config/voicechat")?;
        root.dir("mods")?;
        fs::write(root.child("mods/voicechat-forge-1.20.1-2.6.28.jar")?, b"")?;
        for text in [PACK, b"bind_address=*\n# host settings\n", b"port=24454\n"] {
            fs::write(root.child(FILE)?, text)?;
            let local = LocalVoice::prepare(&root)?;
            assert_eq!(binding(&root, FILE)?, "127.0.0.1");
            drop(local);
            assert_eq!(fs::read(root.child(FILE)?)?, text);
        }
        Ok(())
    }

    #[test]
    fn voice_mod_rewrites_and_host_edits_survive_shutdown() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        root.dir("config/voicechat")?;
        root.dir("mods")?;
        fs::write(root.child("mods/voicechat-fabric-1.21.1.jar")?, b"")?;
        fs::write(root.child(FILE)?, PACK)?;
        let mut local = LocalVoice::prepare(&root)?;
        assert_eq!(binding(&root, FILE)?, "127.0.0.1");
        fs::write(
            root.child(FILE)?,
            b"# updated\nport=40000\nbind_address=127.0.0.1\n",
        )?;
        local.restore()?;
        assert_eq!(
            fs::read(root.child(FILE)?)?,
            b"# updated\nport=40000\nbind_address=\n"
        );
        let mut next = LocalVoice::prepare(&root)?;
        fs::write(root.child(FILE)?, b"bind_address=::1\n")?;
        next.restore()?;
        assert_eq!(fs::read(root.child(FILE)?)?, b"bind_address=::1\n");
        Ok(())
    }

    #[test]
    fn first_boot_requires_an_active_mod_and_keeps_generated_settings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        root.dir("mods")?;
        for name in [
            "voicechat-forge.jar.disabled",
            "VoiceChatIntegration.jar",
            "voicechat-interaction-1.20.1.jar",
            "voicechat-discord.jar",
            "other.jar",
        ] {
            fs::write(root.child(&format!("mods/{name}"))?, b"")?;
        }
        let absent = LocalVoice::prepare(&root)?;
        assert!(!root.child(FILE)?.exists());
        drop(absent);
        root.dir("plugins")?;
        fs::write(root.child("plugins/voicechat-bukkit-2.6.28.jar")?, b"")?;
        let mut local = LocalVoice::prepare(&root)?;
        assert_eq!(binding(&root, PLUGIN)?, "127.0.0.1");
        fs::write(root.child(PLUGIN)?, b"bind_address=127.0.0.1\nport=23456\n")?;
        local.restore()?;
        assert_eq!(
            fs::read(root.child(PLUGIN)?)?,
            b"bind_address=\nport=23456\n"
        );
        assert!(!root.child(FILE)?.exists());
        Ok(())
    }

    #[test]
    fn invalid_voice_file_leaves_earlier_settings_and_other_files_alone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        root.dir("config/voicechat")?;
        root.dir("plugins/voicechat")?;
        root.dir("mods")?;
        fs::write(root.child("mods/voicechat-neoforge-2.6.jar")?, b"")?;
        fs::write(root.child("plugins/voicechat-bukkit-2.6.jar")?, b"")?;
        fs::write(root.child(FILE)?, PACK)?;
        fs::write(root.child(PLUGIN)?, b"bad=\\u000x\n")?;
        assert!(LocalVoice::prepare(&root).is_err());
        assert_eq!(fs::read(root.child(FILE)?)?, PACK);
        assert_eq!(fs::read(root.child(PLUGIN)?)?, b"bad=\\u000x\n");
        Ok(())
    }
}
