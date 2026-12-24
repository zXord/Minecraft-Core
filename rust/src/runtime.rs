use crate::{profile::Server, storage::Root};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Runtime {
    pub minecraft_version: String,
    pub loader_family: String,
    pub loader_version: String,
    pub java_major: u8,
    pub os: String,
    pub architecture: String,
}

use crate::{net::segment, storage::relative};
use anyhow::{Context, bail, ensure};

/// Used for older manifests that have no javaVersion.majorVersion.
pub fn java_for(version: &str) -> u8 {
    let mut pieces = version
        .split(['.', '-'])
        .map(|s| s.parse::<u32>().unwrap_or(0));
    match (
        pieces.next().unwrap_or(0),
        pieces.next().unwrap_or(0),
        pieces.next().unwrap_or(0),
    ) {
        (26.., _, _) => 25,
        (1, 21.., _) | (1, 20, 5..) => 21,
        (1, 18..=20, _) => 17,
        (1, 17, _) => 16,
        _ => 8,
    }
}

impl Runtime {
    pub fn new(mc: &str, loader: &str, version: &str) -> Result<Self> {
        let mut result = Self {
            minecraft_version: mc.into(),
            loader_family: loader.to_lowercase(),
            loader_version: version.into(),
            java_major: java_for(mc),
            os: "win32".into(),
            architecture: "x64".into(),
        };
        if loader == "vanilla" && version.is_empty() {
            result.loader_version = mc.into();
        }
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<()> {
        segment(&self.minecraft_version)?;
        segment(&self.loader_version)?;
        ensure!(
            self.os == "win32" && self.architecture == "x64" && (8..=99).contains(&self.java_major),
            "Incompatible runtime"
        );
        ensure!(
            matches!(
                self.loader_family.as_str(),
                "vanilla" | "forge" | "neoforge" | "fabric" | "quilt"
            ),
            "Unsupported loader"
        );
        Ok(())
    }
    pub fn matches(&self, config: &Server) -> bool {
        self.loader_family == config.loader_name()
            && config.version.as_ref() == Some(&self.minecraft_version)
            && (self.loader_family == "vanilla"
                || config.loader_version.as_ref() == Some(&self.loader_version))
    }
    pub fn server_config(&self, server: &mut Server) {
        if server.version.as_ref() != Some(&self.minecraft_version) {
            server.extra.remove("javaComponent");
        }
        server
            .extra
            .insert("javaVersion".into(), serde_json::json!(self.java_major));
        if let Some(major) = server.extra.get_mut("javaMajor") {
            *major = serde_json::json!(self.java_major);
        }
        server.version = Some(self.minecraft_version.clone());
        server.loader = Some(self.loader_family.clone());
        server.loader_version =
            (self.loader_family != "vanilla").then(|| self.loader_version.clone());
        let fabric = if self.loader_family == "fabric" {
            serde_json::json!(self.loader_version)
        } else {
            serde_json::Value::Null
        };
        server.extra.insert("fabric".into(), fabric);
    }
}

pub fn maven(coordinate: &str) -> Result<String> {
    let (gav, extension) = coordinate.split_once('@').unwrap_or((coordinate, "jar"));
    let components: Vec<_> = gav.split(':').collect();
    ensure!(
        (3..=4).contains(&components.len()),
        "Invalid Maven coordinate"
    );
    for part in &components {
        segment(part)?;
    }
    for part in components[0].split('.') {
        segment(part)?;
    }
    segment(extension)?;
    let group = components[0].replace('.', "/");
    let (id, version) = (components[1], components[2]);
    let classifier = components
        .get(3)
        .map(|s| format!("-{s}"))
        .unwrap_or_default();
    let result = format!("{group}/{id}/{version}/{id}-{version}{classifier}.{extension}");
    relative(&result)?;
    Ok(result)
}

/// Older installations often kept the version in the server JAR name.
/// Prefer the canonical target and only look at regular top-level files.
pub(crate) fn plain_jar(root: &Root) -> Result<Option<String>> {
    let primary = root.child("server.jar")?;
    if primary.try_exists()? {
        ensure!(primary.is_file(), "server.jar is not a regular file.");
        return Ok(Some("server.jar".into()));
    }
    let mut jars = Vec::new();
    for row in std::fs::read_dir(root.path())? {
        let row = row?;
        let Ok(name) = row.file_name().into_string() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".jar")
            && lower.contains("server")
            && !["installer", "fabric", "forge", "quilt"]
                .iter()
                .any(|token| lower.contains(token))
            && row.file_type()?.is_file()
            && root.child(&name)?.is_file()
        {
            jars.push(name);
        }
    }
    jars.sort_by_cached_key(|name| name.to_ascii_lowercase());
    Ok(jars.into_iter().next())
}

pub fn server_args(root: &Root, server: &Server) -> Result<Vec<String>> {
    server.validate()?;
    let mut args = vec![format!("-Xmx{}G", server.max_ram), "-Xms1G".into()];
    let family = server.loader_name();
    let jar = match family {
        "vanilla" | "paper" | "purpur" | "spigot" | "bukkit" => Some(
            plain_jar(root)?
                .context("No valid server jar was found in the selected server folder.")?,
        ),
        "fabric" => Some("fabric-server-launch.jar".into()),
        "quilt" => Some("quilt-server-launch.jar".into()),
        "forge" | "neoforge" => {
            let mc = segment(server.version.as_deref().context("No Minecraft version")?)?;
            let loader = segment(
                server
                    .loader_version
                    .as_deref()
                    .context("Missing loader version")?,
            )?;
            let launch = if family == "forge" {
                format!("libraries/net/minecraftforge/forge/{mc}-{loader}/win_args.txt")
            } else {
                format!("libraries/net/neoforged/neoforge/{loader}/win_args.txt")
            };
            if root.child(&launch)?.is_file() {
                let user = root.child("user_jvm_args.txt")?;
                if user.try_exists()? {
                    ensure!(
                        user.is_file(),
                        "The server user_jvm_args.txt is not a regular file."
                    );
                    // The Dashboard's RAM limits take precedence over flags in this file.
                    args.insert(0, "@user_jvm_args.txt".into());
                }
                args.push(format!("@{launch}"));
                None
            } else {
                ensure!(
                    family == "forge",
                    "Loader launch files are missing. Repair this server first."
                );
                let missing =
                    "Forge launch assets are missing. Repair the server before starting it.";
                ensure!(java_for(mc) <= 8, "{missing}");
                [
                    format!("forge-{mc}-{loader}.jar"),
                    format!("forge-{mc}-{loader}-universal.jar"),
                    format!("forge-{mc}-{loader}-{mc}.jar"),
                ]
                .into_iter()
                .find(|f| root.child(f).is_ok_and(|p| p.is_file()))
                .map(Some)
                .context(missing)?
            }
        }
        _ => bail!("Unknown server loader {family}"),
    };
    if let Some(jar) = jar {
        ensure!(
            root.child(&jar)?.is_file(),
            "Missing {jar}. Repair this server first."
        );
        args.push("-jar".into());
        args.push(jar);
    }
    args.push("nogui".into());
    Ok(args)
}
