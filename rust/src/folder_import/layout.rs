//! Recognize existing game folders without running their launcher or following
//! paths from external manifests. The profile always owns the destination.
use super::*;
use crate::profile::world_header::{self, BRIDGE, MCREGION};
use serde_json::Value;

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct Version {
    game: Option<String>,
    loader: Option<String>,
    build: Option<String>,
    pack: Option<String>,
}
fn text(value: &Value) -> Option<String> {
    let v = value.as_str()?.trim();
    (!v.is_empty() && v.len() <= 128 && !v.chars().any(char::is_control)).then(|| v.to_owned())
}
fn json(root: &Root, name: &str) -> Result<Option<Value>> {
    let path = root.child(name)?;
    if !path.is_file() {
        return Ok(None);
    }
    // Launcher metadata is only a hint and never a source of installation paths.
    Ok(storage::read_json(&path).ok())
}
impl Version {
    fn read(picked: &Root, root: &Root, server: bool) -> Result<Self> {
        let mut found = Self::default();
        if let Some(doc) = json(picked, "instance.json")?
            && doc["launcher"].is_object()
        {
            found.game = text(&doc["id"]);
            let desc = &doc["launcher"];
            found.pack = text(&desc["version"]);
            found.loader = text(&desc["loaderVersion"]["type"]);
            found.build = text(&desc["loaderVersion"]["version"]);
        }
        if let Some(doc) = json(picked, "mmc-pack.json")?
            && let Some(list) = doc["components"].as_array()
        {
            for entry in list.iter().filter(|c| c["disabled"] != true) {
                let version = text(&entry["version"]);
                let family = match entry["uid"].as_str().unwrap_or_default() {
                    "net.minecraft" => {
                        found.game = version;
                        continue;
                    }
                    "net.fabricmc.fabric-loader" => "fabric",
                    "net.minecraftforge" => "forge",
                    "net.neoforged" => "neoforge",
                    "org.quiltmc.quilt-loader" => "quilt",
                    _ => continue,
                };
                found.loader = Some(family.into());
                found.build = version;
            }
        }
        if let Some(doc) = json(picked, "minecraftinstance.json")? {
            found.game = found.game.or_else(|| text(&doc["gameVersion"]));
            found.loader = found.loader.or_else(|| {
                text(&doc["baseModLoader"]["type"]).filter(|v| v.chars().all(char::is_alphabetic))
            });
            if let Some(loader) = text(&doc["baseModLoader"]["name"])
                && let Some((family, b)) = loader.split_once('-')
            {
                found.loader = Some(family.into());
                found.build = Some(b.into());
            }
        }
        if let Some(doc) = json(root, "modrinth.index.json")? {
            let deps = &doc["dependencies"];
            found.game = text(&deps["minecraft"]).or(found.game);
            found.pack = text(&doc["versionId"]).or(found.pack);
            for (key, name) in [
                ("fabric-loader", "fabric"),
                ("forge", "forge"),
                ("neoforge", "neoforge"),
                ("quilt-loader", "quilt"),
            ] {
                if let Some(version) = text(&deps[key]) {
                    found.loader = Some(name.into());
                    found.build = Some(version);
                    break;
                }
            }
        }
        if let Some(doc) = json(root, "manifest.json")?
            && let Some(mc) = text(&doc["minecraft"]["version"])
        {
            found.game = Some(mc);
            found.pack = text(&doc["version"]).or(found.pack);
            if let Some(id) = text(&doc["minecraft"]["modLoaders"][0]["id"])
                && let Some((name, b)) = id.split_once('-')
            {
                found.loader = Some(name.into());
                found.build = Some(b.into());
            }
        }
        if server && let Ok(config) = Server::load(root) {
            // Discovery already checks runtime records and game archives. The
            // file selector never needs to open a large server JAR a second time.
            found.game = config.version.or(found.game);
            if config.loader.is_some() {
                found.loader = config.loader;
                found.build = config.loader_version;
            }
        }
        if let Some(loader) = &mut found.loader {
            *loader = loader
                .to_ascii_lowercase()
                .trim_end_matches("loader")
                .trim_end_matches(['-', '_', ' '])
                .to_owned();
            if !matches!(
                loader.as_str(),
                "forge" | "fabric" | "neoforge" | "quilt" | "vanilla"
            ) {
                found.loader = None;
            }
        }
        Ok(found)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct World {
    pub from: String,
    pub to: String,
    pub name: String,
    pub problem: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub picked: Root,
    pub root: Root,
    identity: FolderId,
    pub worlds: Vec<World>,
    pub direct: bool,
    version: Version,
}
pub(super) fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.into()
    } else {
        format!("{dir}/{file}")
    }
}
fn world_issue(path: &Path, target: &Runtime) -> Option<&'static str> {
    let Ok(meta) = world_header::header(path) else {
        return Some("World data is unreadable");
    };
    let wanted = world_header::release(&target.minecraft_version)?;
    if meta.version == Some(MCREGION) && wanted > BRIDGE {
        return Some("Open this legacy save in 1.6.4 first");
    }
    let name = meta.game?.name?;
    if world_header::release(&name).is_some_and(|old| old > wanted) {
        return Some("Saved by a newer Minecraft version");
    }
    None
}

fn has(root: &Root, names: &[&str]) -> Result<bool> {
    for name in names {
        if root.child(name)?.try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}
fn game_root(picked: &Root) -> Result<Root> {
    if has(
        picked,
        &["server.properties", "level.dat", "saves", "options.txt"],
    )? {
        return Ok(picked.clone());
    }
    let mut candidate = None;
    for name in [".minecraft", "minecraft"] {
        let p = picked.child(name)?;
        if !p.is_dir() {
            continue;
        }
        let nested = Root::open(&p)?;
        if !has(
            &nested,
            &[
                "saves",
                "mods",
                "config",
                "options.txt",
                "resourcepacks",
                "screenshots",
                "server.properties",
                "shaderpacks",
            ],
        )? {
            continue;
        }
        ensure!(
            candidate.is_none(),
            "Choose the specific game folder inside this instance."
        );
        candidate = Some(nested);
    }
    Ok(candidate.unwrap_or_else(|| picked.clone()))
}
fn server_worlds(root: &Root) -> Result<[String; 3]> {
    let names = backup::world_names(root)?;
    check_world_folder(&names[0])?;
    Ok(names)
}

fn check_world_folder(name: &str) -> Result<()> {
    // level-name is user-controlled. It cannot grant permission to replace
    // a launcher, a shared-files tree or a mod's code as part of a world.
    ensure!(
        !matches!(
            name.to_ascii_lowercase().as_str(),
            "client"
                | "java"
                | "cache"
                | "minecraft-core-configs"
                | "defaultconfigs"
                | "kubejs"
                | "scripts"
                | "resourcepacks"
                | "shaderpacks"
                | "mods_unassigned"
                | "mods_disabled"
                | "disabledmods"
                | "global_packs"
                | "crafttweaker"
                | "openloader"
                | "crash-reports"
                | "screenshots"
                | "config"
                | "globalpacks"
                | "resources"
                | "datapacks"
        ),
        "Choose a separate level-name for the world before importing."
    );
    Ok(())
}

impl Layout {
    pub fn open(hub: &Hub, target: &Target, path: &Path) -> Result<Self> {
        let picked = Root::open(path)?;
        ensure!(
            storage::same_path(path, picked.path())
                && optional_meta(path)?.is_some_and(|m| m.is_dir()),
            "Choose a regular game folder without links."
        );
        let item = hub.find(&target.id)?;
        ensure!(
            !storage::overlaps(picked.path(), &item.path)
                && !storage::overlaps(picked.path(), hub.profile.path()),
            "{SEPARATE}"
        );
        let root = game_root(&picked)?;
        transaction::ensure_ready(&root)?;
        for other in hub.instances() {
            if (hub.active(&other.id) || hub.hosting(&other.id))
                && storage::overlaps(root.path(), &other.path)
            {
                bail!("Close the previous game or server before importing.");
            }
        }
        let server = target.kind == Kind::Server;
        let direct = root.child("level.dat")?.is_file();
        let server_files = has(
            &root,
            &[
                "server.properties",
                "eula.txt",
                "server.jar",
                "fabric-server-launch.jar",
                crate::profile::SERVER_CONFIG,
            ],
        )?;
        if !direct {
            if server {
                ensure!(
                    server_files
                        || !has(
                            &root,
                            &[
                                "options.txt",
                                "saves",
                                "servers.dat",
                                "instance.json",
                                crate::profile::CLIENT_CONFIG
                            ]
                        )?,
                    "This looks like a client. Choose the old server folder."
                );
            } else {
                ensure!(
                    !server_files && !root.child("world/level.dat")?.is_file(),
                    "This looks like a server. Choose the old client folder."
                );
            }
        }
        let version = if direct {
            Version::default()
        } else {
            Version::read(&picked, &root, server)?
        };
        let mut worlds = Vec::new();
        if server {
            let dest = server_worlds(&target.root)?;
            let mut from = if direct {
                ["".to_owned(), String::new(), String::new()]
            } else {
                server_worlds(&root)?
            };
            if !direct && !root.child(&join(&from[0], "level.dat"))?.is_file() {
                let mut candidates = Vec::new();
                for entry in fs::read_dir(root.path())? {
                    let entry = entry?;
                    if !entry.file_type()?.is_dir() {
                        continue;
                    }
                    let name = storage::portable(Path::new(&entry.file_name()))?;
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with("_nether")
                        || lower.ends_with("_the_end")
                        || backup::world_names_for(&name).is_err()
                        || check_world_folder(&name).is_err()
                    {
                        continue;
                    }
                    if root.child(&join(&name, "level.dat"))?.is_file() {
                        candidates.push(name);
                    }
                }
                ensure!(
                    candidates.len() <= 1,
                    "Several worlds found. Choose the world folder itself."
                );
                if let Some(name) = candidates.pop() {
                    ensure!(
                        crate::properties::Properties::load(&root)?
                            .get("level-name")
                            .is_none_or(str::is_empty),
                        "The named server world is missing. Choose its folder directly."
                    );
                    from = backup::world_names_for(&name)?;
                }
            }
            let level = root.child(&join(&from[0], "level.dat"))?;
            if level.is_file() {
                let mut problem = world_issue(&level, &target.runtime);
                if !direct && problem.is_none() {
                    for other in &from[1..] {
                        let marker = root.child(&join(other, "level.dat"))?;
                        if marker.is_file()
                            && let Some(issue) = world_issue(&marker, &target.runtime)
                        {
                            problem = Some(issue);
                            break;
                        }
                    }
                }
                // Track all three destinations even for a single-folder save.
                // An old split Nether or End cannot be joined to the new save.
                for (from, to) in from.into_iter().zip(dest) {
                    worlds.push(World {
                        name: to.clone(),
                        from,
                        to,
                        problem,
                    });
                }
            }
        } else {
            let mut save = |name: String, from: String| -> Result<()> {
                let level = root.child(&join(&from, "level.dat"))?;
                if level.is_file() {
                    worlds.push(World {
                        from,
                        to: format!("saves/{name}"),
                        name,
                        problem: world_issue(&level, &target.runtime),
                    });
                }
                Ok(())
            };
            if direct {
                save(
                    storage::portable(Path::new(
                        root.path().file_name().context("Choose a save folder.")?,
                    ))?,
                    String::new(),
                )?;
            } else if root.child("saves")?.is_dir() {
                for entry in fs::read_dir(root.child("saves")?)? {
                    let entry = entry?;
                    let name = storage::portable(Path::new(&entry.file_name()))?;
                    let folder = format!("saves/{name}");
                    if root.child(&folder)?.is_dir() {
                        save(name, folder)?;
                    }
                }
            }
            worlds.sort_by(|a, b| a.to.cmp(&b.to));
        }
        Ok(Self {
            picked,
            identity: FolderId::read(root.path())?,
            root,
            worlds,
            direct,
            version,
        })
    }

    pub fn version_note(&self, target: &Target) -> Result<Option<String>> {
        let v = &self.version;
        let rt = &target.runtime;
        if self.direct && target.kind == Kind::Server {
            return Ok(Some("Only this world folder will be imported. For separate Nether or End folders, choose the entire server folder.".into()));
        }
        if let Some(game) = &v.game {
            ensure!(
                game == &rt.minecraft_version,
                "This folder is for Minecraft {game}. Choose a {} folder or create a {game} profile.",
                rt.minecraft_version
            );
        }
        if let Some(loader) = &v.loader {
            ensure!(
                loader == &rt.loader_family,
                "This folder uses {loader}. Choose a matching {} folder.",
                rt.loader_family
            );
        }
        if let (Some(prev), Some(current)) = (&v.pack, &target.pack)
            && !prev.eq_ignore_ascii_case(current)
            && current != "local"
        {
            return Ok(Some(format!(
                "Pack versions differ: {prev} → {current}. Use matching releases."
            )));
        }
        if let Some(build) = &v.build
            && build != &rt.loader_version
        {
            return Ok(Some(format!(
                "Loader versions differ: {build} → {}.",
                rt.loader_version
            )));
        }
        if v.game.is_none() || (target.pack.is_some() && v.pack.is_none()) {
            return Ok(Some(format!(
                "Check that the previous folder matches Minecraft {} and this setup.",
                rt.minecraft_version
            )));
        }
        Ok(None)
    }

    /// Never create, truncate or repair a lock in the original instance.
    pub fn hold(&self, target: &Target) -> Result<Vec<File>> {
        let mut held = vec![];
        let mut lock = |root: &Root, name: &str| -> Result<()> {
            let path = root.child(name)?;
            if path.try_exists()? {
                let file = File::open(path).context("Close the game before importing.")?;
                file.try_lock_shared()
                    .context("Close the previous game or server before importing.")?;
                held.push(file);
            }
            Ok(())
        };
        lock(&self.root, ".minecraft-core-runtime.lock")?;
        lock(&self.root, ".minecraft-core-write.lock")?;
        for (i, world) in self.worlds.iter().enumerate() {
            if !self.direct || i == 0 {
                lock(&self.root, &join(&world.from, "session.lock"))?;
            }
            lock(&target.root, &join(&world.to, "session.lock"))?;
        }
        Ok(held)
    }
}
