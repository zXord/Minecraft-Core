//! Gather the game data we know how to move. Never enumerate launcher caches,
//! game runtimes, account stores, logs or old backups just to show a preview.
use super::*;
use layout::{Layout, join};
use std::time::SystemTime;

#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) struct Found {
    pub name: String,
    pub size: u64,
    pub modified: SystemTime,
    created: Option<SystemTime>,
}
impl Found {
    fn from(name: String, meta: &fs::Metadata) -> Result<Self> {
        Ok(Self {
            name,
            size: meta.len(),
            modified: meta.modified()?,
            created: meta.created().ok(),
        })
    }
    pub fn verify(&self, meta: &fs::Metadata) -> Result<()> {
        ensure!(
            meta.is_file()
                && meta.len() == self.size
                && meta.modified()? == self.modified
                && meta.created().ok() == self.created,
            "{CHANGED}"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) struct Candidate {
    pub group: Group,
    pub to: String,
    pub from: Found,
    pub world: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Inventory {
    pub incoming: BTreeMap<String, Candidate>,
    pub current: BTreeMap<String, Found>,
    pub world_targets: BTreeMap<String, usize>,
}

fn category(name: &str, server: bool) -> Option<Group> {
    let top = name.split('/').next()?;
    match top {
        "config" | "defaultconfigs" => Some(Group::Config),
        "mods" | "mods_disabled" | "disabledmods" => Some(Group::Mods),
        "kubejs" | "scripts" | "crafttweaker" | "global_packs" | "globalpacks" | "openloader" => {
            Some(Group::Scripts)
        }
        "options.txt" | "optionsof.txt" | "optionsshaders.txt" | "optionsfabric.txt"
        | "servers.dat"
            if !server =>
        {
            Some(Group::Player)
        }
        "journeymap" | "xaero" | "xaerowaypoints" | "xaeroworldmap" | "voxelmap" | "mapwriter"
        | "maps" | "waypoints" | "schematics"
            if !server =>
        {
            Some(Group::Maps)
        }
        "screenshots" if !server => Some(Group::Screenshots),
        "resourcepacks" | "shaderpacks" | "texturepacks" if !server => Some(Group::Packs),
        _ => None,
    }
}

fn private(name: &str, group: Group) -> bool {
    // A JAR's file name and a map's server name are not credential fields.
    // Keep the stricter substring checks for configuration and script data.
    let sensitive_names = matches!(group, Group::Config | Group::Scripts);
    name.split('/').any(|s| {
        s.starts_with('.')
            || matches!(
                s,
                "session.lock"
                    | "uid.dat.lock"
                    | "cache"
                    | "logs"
                    | "backups"
                    | "crash-reports"
                    | "accounts"
                    | "accounts.json"
                    | "launcher_accounts.json"
                    | "launcher_profiles.json"
                    | "launcher_settings.json"
                    | "usercache.json"
                    | "client-config.json"
                    | "server.properties"
                    | "ops.json"
                    | "whitelist.json"
                    | "eula.txt"
                    | "minecraft-core-configs"
            )
            || sensitive_names
                && [
                    "secret",
                    "password",
                    "credentials",
                    "token",
                    "oauth",
                    "apikey",
                    "api_key",
                    "api-key",
                    "api.key",
                    "authlib",
                ]
                .iter()
                .any(|part| s.contains(part))
            || ["account", "auth", "keys", "sessions"]
                .contains(&s.split('.').next().unwrap_or_default())
    })
}
fn unsafe_type(name: &str) -> bool {
    matches!(
        name.rsplit('.').next().unwrap_or_default(),
        "exe"
            | "dll"
            | "sys"
            | "msi"
            | "com"
            | "bat"
            | "cmd"
            | "ps1"
            | "reg"
            | "scr"
            | "sh"
            | "bash"
            | "vbs"
            | "lnk"
            | "url"
            | "hta"
            | "cpl"
            | "pfx"
            | "pem"
            | "crt"
            | "der"
            | "keystore"
            | "jks"
            | "key"
            | "p12"
            | "node"
            | "so"
            | "dylib"
            | "class"
            | "war"
            | "appx"
            | "jar"
            | "jmod"
            | "py"
            | "pyw"
            | "vbe"
            | "wsf"
            | "scf"
            | "desktop"
            | "command"
            | "js"
            | "mjs"
            | "cjs"
            | "zs"
            | "lua"
            | "groovy"
            | "kts"
    )
}
fn eligible(name: &str, group: Group) -> bool {
    if private(name, group) {
        return false;
    }
    if group == Group::Player {
        return !name.contains('/');
    }
    if !name.contains('/') {
        return false;
    }
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    match group {
        Group::Mods => {
            name.matches('/').count() == 1
                && (name.ends_with(".jar") || name.ends_with(".jar.disabled"))
        }
        Group::Screenshots => matches!(ext, "png" | "jpg" | "jpeg" | "webp"),
        Group::Scripts => matches!(
            ext,
            "js" | "zs"
                | "json"
                | "json5"
                | "toml"
                | "mcmeta"
                | "properties"
                | "png"
                | "snbt"
                | "nbt"
                | "txt"
                | "lang"
                | "zip"
        ),
        Group::Config | Group::Maps | Group::Packs => {
            !unsafe_type(name) && !name.ends_with(".jar.disabled") && !name.ends_with(".lock")
        }
        _ => false,
    }
}
fn destination(name: &str, group: Group) -> String {
    if group == Group::Mods
        && let Some((dir, file)) = name.split_once('/')
        && !dir.eq_ignore_ascii_case("mods")
    {
        return if file.to_ascii_lowercase().ends_with(".disabled") {
            format!("mods/{file}")
        } else {
            format!("mods/{file}.disabled")
        };
    }
    name.into()
}

fn ordinary(
    root: &Root,
    target: &Target,
    wanted: Option<&BTreeSet<Group>>,
    job: &Job,
    mut visit: impl FnMut(Found, Group) -> Result<()>,
) -> Result<()> {
    let server = target.kind == Kind::Server;
    archive::walk(
        root,
        |name| {
            let key = name.to_lowercase();
            // A mods folder can contain caches and unrelated mod-owned files.
            category(&key, server).is_some_and(|group| {
                wanted.is_none_or(|groups| groups.contains(&group))
                    && !private(&key, group)
                    && (group != Group::Mods || !key.contains('/') || eligible(&key, group))
            })
        },
        job,
        |name, _, meta| {
            if meta.is_file() {
                let key = name.to_lowercase();
                if let Some(g) = category(&key, server)
                    && eligible(&key, g)
                {
                    visit(Found::from(name, meta)?, g)?;
                }
            }
            Ok(())
        },
    )
}

fn world_tree(
    root: &Root,
    base: &str,
    job: &Job,
    mut visit: impl FnMut(Found, &str) -> Result<()>,
) -> Result<()> {
    let folder = if base.is_empty() {
        root.clone()
    } else {
        let p = root.child(base)?;
        if !p.try_exists()? {
            return Ok(());
        }
        Root::open(&p)?
    };
    archive::walk(
        &folder,
        |name| !name.eq_ignore_ascii_case("session.lock"),
        job,
        |name, _, meta| {
            if meta.is_file() {
                let key = name.to_ascii_lowercase();
                ensure!(
                    !unsafe_type(&key)
                        && !key.ends_with(".jar.disabled")
                        && !key
                            .split('/')
                            .any(|part| part.starts_with(".minecraft-core")
                                || matches!(
                                    part,
                                    "launcher_accounts.json"
                                        | "client-config.json"
                                        | "accounts.json"
                                        | "server.properties"
                                        | "eula.txt"
                                        | "session.lock"
                                )),
                    "A world contains unrelated program or launcher files. Choose a clean world folder."
                );
                visit(Found::from(join(base, &name), meta)?, &name)?;
            }
            Ok(())
        },
    )
}

impl Inventory {
    pub fn read(layout: &Layout, target: &Target, job: &Job) -> Result<Self> {
        let mut incoming = BTreeMap::new();
        let mut current = BTreeMap::new();
        let mut world_targets = BTreeMap::new();
        let mut add = |group, from: Found, to: String, world| -> Result<()> {
            job.check()?;
            storage::relative(&to)?;
            ensure!(
                incoming.len() < archive::MAX_FILES,
                "Import fewer files at once."
            );
            ensure!(
                incoming
                    .insert(
                        to.to_lowercase(),
                        Candidate {
                            group,
                            to,
                            from,
                            world
                        }
                    )
                    .is_none(),
                "Two files would have the same name. Resolve the duplicates in the old folder."
            );
            Ok(())
        };
        if !layout.direct {
            ordinary(&layout.root, target, None, job, |f, g| {
                let path = destination(&f.name, g);
                add(g, f, path, None)
            })?;
        }
        for (i, world) in layout.worlds.iter().enumerate() {
            if world.problem.is_some() {
                continue;
            }
            let key = if target.kind == Kind::Server { 0 } else { i };
            if !layout.direct || i == 0 {
                world_tree(&layout.root, &world.from, job, |f, rest| {
                    add(Group::Worlds, f, join(&world.to, rest), Some(key))
                })?;
            }
            world_tree(&target.root, &world.to, job, |f, _| {
                let path = f.name.to_lowercase();
                ensure!(
                    world_targets.insert(path.clone(), key).is_none()
                        && current.insert(path, f).is_none(),
                    "Two current world files use the same name."
                );
                ensure!(current.len() <= archive::MAX_FILES, "Too many world files.");
                Ok(())
            })?;
        }
        let groups: BTreeSet<_> = incoming
            .values()
            .filter(|f| f.world.is_none())
            .map(|f| f.group)
            .collect();
        if !groups.is_empty() {
            // Importing options or a world should not also enumerate the
            // target's entire mod library, screenshots and map caches.
            ordinary(&target.root, target, Some(&groups), job, |f, g| {
                let key = f.name.to_lowercase();
                if g == Group::Mods || incoming.contains_key(&key) {
                    ensure!(
                        current.insert(key, f).is_none(),
                        "Two current files use the same name."
                    );
                    ensure!(
                        current.len() <= archive::MAX_FILES,
                        "Too many current files."
                    );
                }
                Ok(())
            })?;
        }
        job.check()?;
        Ok(Self {
            incoming,
            current,
            world_targets,
        })
    }
}
