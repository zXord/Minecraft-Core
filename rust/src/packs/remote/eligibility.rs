//! Filename hints for the archive picker. They cannot authorize an install.
//! Resolution still checks the uploaded bytes and the complete archive layout.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRole {
    Server,
    Inspect,
    ClientOnly,
    Incomplete,
    Unsupported,
}
impl FileRole {
    pub fn selectable(self) -> bool {
        self.selectable_for(Kind::Server)
    }

    pub fn selectable_for(self, side: Kind) -> bool {
        matches!(
            (self, side),
            (Self::Inspect, _) | (Self::ClientOnly, Kind::Client) | (Self::Server, Kind::Server)
        )
    }
}
fn hint(file: &str) -> FileRole {
    let lower = file.to_ascii_lowercase();
    let tokens: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    let server = tokens.iter().any(|&s| {
        matches!(
            s,
            "server" | "servers" | "serveronly" | "serverpack" | "serverfiles" | "dedicatedserver"
        )
    });
    let client = tokens.iter().any(|&s| {
        matches!(
            s,
            "client"
                | "clientpack"
                | "clientfiles"
                | "clientonly"
                | "multimc"
                | "multimcpack"
                | "prismlauncher"
        )
    }) || tokens
        .windows(2)
        .any(|w| matches!(w, ["multi", "mc"] | ["prism", "launcher"]));
    // CurseForge launcher exports require a separate manifest resolver.
    // A server ZIP distributed by the same project is a different format.
    if !server
        && lower.ends_with(".zip")
        && (tokens.contains(&"curseforge") || tokens.windows(2).any(|w| w == ["curse", "forge"]))
        && !tokens
            .iter()
            .any(|t| matches!(*t, "multimc" | "multimcpack" | "prismlauncher"))
    {
        return FileRole::Unsupported;
    }
    match (server, client) {
        (true, false) => FileRole::Server,
        (false, true) => FileRole::ClientOnly,
        _ => FileRole::Inspect,
    }
}
impl Asset {
    /// An MRPACK can support both sides. An explicitly labelled server
    /// ZIP isn't a client launcher export.
    pub fn client_candidate(&self) -> bool {
        let file = self.file.to_ascii_lowercase();
        file.ends_with(".mrpack")
            || file.ends_with(".zip")
                && !matches!(hint(&file), FileRole::Server | FileRole::Unsupported)
    }
}

impl AssetGroup<'_> {
    pub fn server_file(&self) -> FileRole {
        self.role(Kind::Server)
    }

    pub fn role(&self, side: Kind) -> FileRole {
        if !self.complete || self.parts.is_empty() {
            return FileRole::Incomplete;
        }
        let asset = self.parts[0];
        if side == Kind::Client {
            if self.parts.len() != 1 {
                return FileRole::Unsupported;
            }
            // A generic MRPACK can provide both sides. Still respect an
            // explicit server label in the personal profile picker.
            if !asset.client_candidate() && hint(&asset.file) != FileRole::Server {
                return FileRole::Unsupported;
            }
        }
        hint(&asset.file)
    }
}
fn build_stem<'a>(name: &'a str, labels: &[&str]) -> Option<Vec<&'a str>> {
    let file = name.strip_suffix(".zip")?;
    let mut label = false;
    let parts = file
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| {
            if labels.contains(s) {
                label = true;
                false
            } else {
                !s.is_empty()
            }
        })
        .collect::<Vec<_>>();
    (label && !parts.is_empty()).then_some(parts)
}

impl Release {
    /// Use the same readable name in the picker and the installed pack.
    /// When the release title is just a tag, all assets must agree before
    /// we infer a name. Source identity still comes from the GitHub IDs.
    pub(crate) fn pack_title(&self) -> &str {
        let tag = self.tag.trim();
        let title = self.title.trim();
        let version = tag.strip_prefix('v').unwrap_or(tag);
        if version.is_empty() || !(title.is_empty() || title == tag || title == version) {
            return title;
        }
        let separator = [' ', '-', '_', '.'];
        let prefix = self
            .assets
            .first()
            .and_then(|asset| asset.file.split_once(version))
            .map(|(name, _)| name);
        if let Some(prefix) = prefix
            && prefix.ends_with(separator)
            && !prefix.trim_end_matches(separator).is_empty()
            && self.assets.iter().all(|asset| {
                asset
                    .file
                    .strip_prefix(prefix)
                    .and_then(|tail| tail.strip_prefix(version))
                    .is_some_and(|tail| {
                        (tail.is_empty() || tail.starts_with(separator))
                            && !tail
                                .strip_prefix('.')
                                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
                    })
            })
        {
            return prefix.trim_end_matches(separator);
        }
        &self.repository.repo
    }

    /// When a release publishes both a server ZIP and a matching, self-
    /// contained launcher ZIP, prefer that pair over a separate export.
    /// This is a selection hint only. Inspection checks actual pack contents.
    pub fn matching_client(&self, server_ids: &[String]) -> Option<String> {
        let [id] = server_ids else {
            return None;
        };
        let host = self.assets.iter().find(|a| a.id == *id)?;
        let name = host.file.to_ascii_lowercase();
        if name.ends_with(".mrpack") {
            return Some(host.id.clone());
        }
        let stem = build_stem(
            &name,
            &["serverpack", "server", "serverfiles", "dedicatedserver"],
        )?;
        let mut matches = self.assets.iter().filter(|asset| {
            if !asset.client_candidate() || asset.id == host.id {
                return false;
            }
            let filename = asset.file.to_ascii_lowercase();
            build_stem(&filename, &["multimc", "multimcpack", "prismlauncher"])
                .is_some_and(|other| other == stem)
        });
        let selected = matches.next()?;
        matches.next().is_none().then(|| selected.id.clone())
    }
    /// A single unambiguous server file may be highlighted. Never guess between builds.
    pub fn suggested_server(&self) -> Option<String> {
        let groups = self.groups();
        let mut candidates = groups
            .iter()
            .filter(|g| g.server_file() == FileRole::Server);
        let first = candidates.next()?;
        candidates
            .next()
            .is_none()
            .then(|| first.parts[0].id.clone())
    }
    /// Prefer a single indexed pack, then a clearly labelled client export.
    /// An ambiguous ZIP is inspectable but never the automatic choice.
    pub fn suggested_personal(&self) -> Option<String> {
        let groups = self.groups();
        let mut indexed = groups.iter().filter(|g| {
            g.role(Kind::Client).selectable_for(Kind::Client)
                && g.parts[0].file.to_ascii_lowercase().ends_with(".mrpack")
        });
        if let Some(one) = indexed.next() {
            return indexed.next().is_none().then(|| one.parts[0].id.clone());
        }
        let mut clients = groups
            .iter()
            .filter(|g| g.role(Kind::Client) == FileRole::ClientOnly);
        let first = clients.next()?;
        clients.next().is_none().then(|| first.parts[0].id.clone())
    }
    pub fn server_choice(&self, id: &str) -> Result<()> {
        self.check_choice(id, Kind::Server)
    }
    pub fn check_choice(&self, id: &str, side: Kind) -> Result<()> {
        let group = self
            .groups()
            .into_iter()
            .find(|g| g.parts.iter().any(|a| a.id == id))
            .context("That file is no longer in this release.")?;
        let role = group.role(side);
        if role.selectable_for(side) {
            return Ok(());
        }
        match role {
            FileRole::Server => bail!("This archive is only for hosting. Choose a client pack."),
            FileRole::Unsupported if side == Kind::Client => {
                bail!("Choose a Modrinth pack or a MultiMC ZIP.")
            }
            FileRole::ClientOnly => bail!("This file is for players only. Choose a server pack."),
            FileRole::Unsupported => bail!(
                "Choose a server archive or a Modrinth pack. CurseForge launcher exports aren’t supported."
            ),
            FileRole::Incomplete => bail!("Part of this archive is missing or duplicated."),
            FileRole::Inspect => Ok(()),
        }
    }
    /// Guard the interactive path before the first request. An existing verified
    /// installation may still repair its exact pinned source under an unusual name.
    pub fn resolve_server_choice(&self, web: &Web, id: &str, job: &Job) -> Result<Selected> {
        self.server_choice(id)?;
        self.resolve(web, id, Kind::Server, job)?
            .with_server_options(web, None, job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(names: &[&str]) -> Release {
        let repo = Repository {
            id: "1".into(),
            owner: "owner".into(),
            repo: "pack".into(),
        };
        let assets:Vec<_>=names.iter().enumerate().map(|(i,name)|json!({
            "id":i+1,"name":name,"state":"uploaded","size":99,"updated_at":"2026-12-18T12:30:00Z",
            "browser_download_url":format!("https://github.com/owner/pack/releases/download/1.0/{name}")
        })).collect();
        Release::parse(&repo,&json!({"id":22,"draft":false,"prerelease":false,"published_at":"2026-12-18T12:30:00Z","tag_name":"1.0","assets":assets})).unwrap()
    }
    #[test]
    fn personal_releases_only_offer_suitable_archives_before_download() {
        let r = release(&[
            "Alps-1.0-serverpack.zip",
            "Alps-1.0-MultiMC.zip",
            "Alps-1.0-CurseForge.zip",
            "Alps-1.0.mrpack",
            "Alps-1.0.zip",
            "Alps-1.0.zip.001",
            "Alps-1.0.zip.002",
        ]);
        assert_eq!(r.suggested_personal().as_deref(), Some("4"));
        assert_eq!(r.suggested_server().as_deref(), Some("1"));
        for id in ["1", "3", "6", "7", "missing"] {
            assert!(r.check_choice(id, Kind::Client).is_err(), "accepted {id}");
        }
        for id in ["2", "4", "5"] {
            r.check_choice(id, Kind::Client).unwrap();
        }
        assert!(r.server_choice("2").is_err());
        let r = release(&["Alps-server.zip", "Alps-MultiMC.zip"]);
        assert_eq!(r.suggested_personal().as_deref(), Some("2"));
        let r = release(&[
            "Alps-server-only.mrpack",
            "Alps-Client.mrpack",
            "Alps-ServerOnly.zip",
        ]);
        assert_eq!(r.suggested_personal().as_deref(), Some("2"));
        for id in ["1", "3"] {
            assert!(r.check_choice(id, Kind::Client).is_err());
        }
        let r = release(&["Alps-Fabric.mrpack", "Alps-Forge.mrpack"]);
        assert_eq!(r.suggested_personal(), None);
        let r = release(&["Alps-server.zip", "Alps-CurseForge.zip", "Alps.rar"]);
        assert_eq!(r.suggested_personal(), None);
    }
    #[test]
    fn only_remote_pack_titles_can_be_shown_to_guests() {
        let mut source = Source {
            title: "Private archive".into(),
            version: "1.2".into(),
            identity: Identity::Local {
                import_id: "test".into(),
                artifact_sha256: "aa".repeat(32),
            },
            meta: BTreeMap::new(),
        };
        assert!(source.public_title().is_none());
        source.identity = Identity::Modrinth {
            project_id: "project".into(),
            version_id: "id".into(),
            artifact_set_digest: "ab".repeat(32),
        };
        for invalid in ["", "1.2", "/home/guest", "C:\\path", "bad\nlabel"] {
            source.title = invalid.to_owned();
            assert!(source.public_title().is_none());
        }
        source.title = "  Oak Hills  ".into();
        assert_eq!(source.public_title(), Some("Oak Hills"));
    }

    #[test]
    fn release_titles_do_not_confuse_version_prefixes() {
        let mut r = release(&["Pine-1.0-server.zip", "Pine-1.0-client.zip"]);
        assert_eq!(r.pack_title(), "Pine");
        for file in ["Pine-1.01.zip", "Pine-1.0.2.zip", "Oak-1.0-client.zip"] {
            r.assets[1].file = file.into();
            assert_eq!(r.pack_title(), "pack");
        }
        r.title = "Pine Valley 1.0".into();
        assert_eq!(r.pack_title(), "Pine Valley 1.0");
    }

    #[test]
    fn only_unambiguous_labels_are_actionable_hints() {
        for f in [
            "pine-MultiMC.zip",
            "pine_multi-MC_2.4.ZIP",
            "Client.mrpack",
            "[client]v2.zip",
            "PrismLauncher.zip",
            "x-ClientPack.rar",
        ] {
            assert_eq!(hint(f), ServerFile::ClientOnly, "{f}");
        }
        for f in [
            "Clientele.zip",
            "Observer.zip",
            "Pinevale.mrpack",
            "both-client-server.zip",
            "backup.rar",
            "Serverless.zip",
        ] {
            assert_eq!(hint(f), ServerFile::Inspect, "{f}");
        }
        for f in [
            "Server Files.zip",
            "Pack-ServerPack.zip",
            "dedicatedserver_v1.zip",
            "pack.server.mrpack",
        ] {
            assert_eq!(hint(f), ServerFile::Server, "{f}");
        }
    }
    #[test]
    fn prioritize_a_matching_distribution_over_a_different_export() {
        let release = release(&[
            "Alpine-Modern-0.13.21-curseforge.zip",
            "Alpine-Modern-0.13.21-modrinth.mrpack",
            "Alpine-Modern-0.13.21-multimc.zip",
            "Alpine-Modern-0.13.21-serverpack.zip",
            "Alpine-Modern-0.13.20-multimc.zip",
            "Other-Modern-0.13.21-serverpack.zip",
        ]);
        assert_eq!(release.matching_client(&["4".into()]).as_deref(), Some("3"));
        assert_eq!(release.matching_client(&["2".into()]).as_deref(), Some("2"));
        assert_eq!(release.matching_client(&["6".into()]), None);
        assert_eq!(release.matching_client(&["7".into()]), None);
        assert_eq!(release.matching_client(&[]), None);
    }
    #[test]
    fn four_github_assets_only_offer_server_and_unknown_archives() {
        let r = release(&[
            "Pine-MultiMC.zip",
            "Pine-Server.zip",
            "Pine.mrpack",
            "Pine-Client.mrpack",
        ]);
        assert_eq!(r.suggested_server().as_deref(), Some("2"));
        for id in ["1", "4", "100"] {
            assert!(r.server_choice(id).is_err());
        }
        for id in ["2", "3"] {
            r.server_choice(id).unwrap();
        }
        assert_eq!(r.parts("1").unwrap()[0].file, "Pine-MultiMC.zip");
    }
    #[test]
    fn a_curseforge_launcher_export_is_not_a_server_pack() {
        let r = release(&[
            "Pack-curseforge.zip",
            "Pack-CurseForge-Server.zip",
            "Forge-Client.zip",
            "Pack-Curse-Forge.zip",
        ]);
        assert!(r.server_choice("1").is_err());
        r.server_choice("2").unwrap();
        assert!(r.server_choice("3").is_err());
        assert!(r.server_choice("4").is_err());
        assert_eq!(r.suggested_server().as_deref(), Some("2"));
    }
    #[test]
    fn ambiguous_builds_and_incomplete_volumes_are_never_suggested() {
        let r = release(&["Server-Linux.zip", "Server-Windows.zip"]);
        assert!(r.suggested_server().is_none());
        let r = release(&["Server.part1.rar", "Server.part3.rar"]);
        assert!(r.suggested_server().is_none());
        assert!(r.server_choice("3").is_err());
        assert!(r.server_choice("2").is_err());
        let r = release(&["Server.part2.rar", "Server.part1.rar"]);
        assert_eq!(r.suggested_server().as_deref(), Some("2"));
        assert!(r.server_choice("1").is_ok());
    }
}
