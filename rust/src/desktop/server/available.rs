//! A server's overview and version picker share one read of the game and
//! loader catalogs. Only the picker can start an install or compatibility check.
use super::*;
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

const FRESH: Duration = Duration::from_secs(60 * 60);
const RETRY: Duration = Duration::from_secs(10 * 60);
const HIDDEN: &str = "hiddenServerReleases";

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) mc: String,
    pub(super) family: String,
}

impl Key {
    fn for_server(server: &ServerView) -> Option<Self> {
        if server.managed {
            return None;
        }
        let mc = server.config.version.as_deref().filter(|s| !s.is_empty())?;
        Some(Self {
            mc: mc.into(),
            family: server.config.loader_name().into(),
        })
    }
}

#[derive(Clone)]
pub(in crate::desktop) struct VersionChoices {
    pub(super) key: Key,
    pub(super) releases: Result<Vec<String>, String>,
    pub(super) loaders: Result<(Vec<String>, Option<String>), String>,
}

impl VersionChoices {
    fn fetch(web: &crate::net::Web, key: Key, recent: Option<Vec<String>>) -> Self {
        let releases = match recent {
            Some(releases) => Ok(releases),
            None => install::versions(web, false).map_err(|e| e.to_string()),
        };
        let loaders = if key.mc.is_empty() || key.family == "vanilla" {
            Ok((vec![], None))
        } else {
            install::loader_catalog(web, &key.family, &key.mc).map_err(|e| e.to_string())
        };
        Self {
            key,
            releases,
            loaders,
        }
    }

    fn complete(&self) -> bool {
        self.releases.is_ok() && self.loaders.is_ok()
    }

    fn recommended_loader<'a>(&'a self, server: &Server) -> Option<&'a str> {
        let current = server.loader_version.as_deref()?;
        let (builds, release) = self.loaders.as_ref().ok()?;
        let stable = release.as_ref()?;
        (self.key.family != "vanilla" && builds.contains(stable) && newer(stable, current))
            .then_some(stable)
    }

    fn changes(&self, server: &Server) -> Option<Notice> {
        let mc = &self.key.mc;
        let family = &self.key.family;
        let mut rows = vec![];
        if let Some(current) = server.loader_version.as_deref()
            && let Some(build) = self.recommended_loader(server)
        {
            let label = match family.as_str() {
                "fabric" => "Fabric Loader",
                "quilt" => "Quilt Loader",
                "forge" => "Forge",
                "neoforge" => "NeoForge",
                _ => return None,
            };
            rows.push((label, format!("{current} → {build}")));
        }
        // No downgrade prompts for snapshots, custom builds or a stale feed.
        if let Ok(releases) = &self.releases
            && let Some(latest) = releases.first()
            && latest != mc
            && releases.contains(mc)
            && newer(latest, mc)
        {
            rows.push(("Minecraft", format!("{mc} → {latest}")));
        }
        if rows.is_empty() {
            return None;
        }
        let stamp = serde_json::json!({"mc":mc,"family":family,"updates":rows});
        Some(Notice { stamp, rows })
    }
}

fn newer(candidate: &str, installed: &str) -> bool {
    fn parts(value: &str) -> Option<Vec<u32>> {
        if value.is_empty() || value.len() > 48 {
            return None;
        }
        let mut list = value
            .split('.')
            .map(|v| {
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                v.parse::<u32>().ok()
            })
            .collect::<Option<Vec<_>>>()?;
        while list.last() == Some(&0) {
            list.pop();
        }
        Some(list)
    }
    matches!((parts(candidate),parts(installed)),(Some(a),Some(b)) if a>b)
}

// This card is drawn every animation frame. Prepare its labels and stable
// dismissal values only once per catalog and installed loader version.
struct Rendered {
    key: Key,
    installed: Option<String>,
    notice: Option<Arc<Notice>>,
}

#[derive(Default)]
pub(in crate::desktop) struct Catalog {
    rendered: Option<Rendered>,
    pending: HashSet<Key>,
    entries: VecDeque<(Instant, VersionChoices)>,
}

impl Catalog {
    fn get(&self, key: &Key) -> Option<&VersionChoices> {
        self.entries
            .iter()
            .find(|(_, v)| &v.key == key)
            .and_then(|(when, v)| {
                let ttl = if v.complete() { FRESH } else { RETRY };
                (when.elapsed() < ttl).then_some(v)
            })
    }
    fn notice(&mut self, key: &Key, server: &Server) -> Option<Arc<Notice>> {
        let data = self.get(key)?;
        if let Some(last) = &self.rendered
            && last.key == *key
            && last.installed == server.loader_version
        {
            return last.notice.clone();
        }
        let notice = data.changes(server).map(Arc::new);
        self.rendered = Some(Rendered {
            key: key.clone(),
            installed: server.loader_version.clone(),
            notice: notice.clone(),
        });
        notice
    }
    fn remember(&mut self, data: VersionChoices) {
        self.rendered = None;
        self.pending.remove(&data.key);
        self.entries.retain(|(_, v)| v.key != data.key);
        self.entries.push_front((Instant::now(), data));
        self.entries.truncate(8);
    }
}

pub(super) struct Notice {
    pub(super) rows: Vec<(&'static str, String)>,
    pub(super) stamp: Value,
}

impl Desktop {
    pub(in crate::desktop) fn catalog_arrived(&mut self, data: VersionChoices) {
        if self.page == Page::Settings
            && self.kind() == Some(Kind::Server)
            && self.server.awaiting_versions()
            && data.key.mc == self.setup.mc
            && data.key.family == self.setup.loader
        {
            self.server.version_choices(&data, &mut self.setup);
        }
        if self.server.manual_check.as_ref() == Some(&data.key) {
            self.server.manual_check = None;
            if Key::for_server(&self.server).as_ref() == Some(&data.key) {
                self.server.version_notice = Some(
                    if let Some(errors) = data
                        .releases
                        .as_ref()
                        .err()
                        .or_else(|| data.loaders.as_ref().err())
                    {
                        errors.clone()
                    } else if let Some(notice) = data.changes(&self.server.config) {
                        notice
                            .rows
                            .iter()
                            .map(|(label, versions)| format!("{label} {versions}"))
                            .collect::<Vec<_>>()
                            .join("  ·  ")
                    } else {
                        "No newer releases found.".into()
                    },
                );
            }
        }
        self.server_catalog.remember(data);
    }

    pub(super) fn check_versions(&mut self) {
        let Some(key) = Key::for_server(&self.server) else {
            self.notify("Installed runtime unavailable");
            return;
        };
        self.server.manual_check = Some(key.clone());
        self.server.version_notice = Some("Checking for updates…".into());
        self.lookup_server_versions(key, true);
    }

    fn lookup_server_versions(&mut self, key: Key, explicit: bool) {
        if !self.server_catalog.pending.insert(key.clone()) {
            return;
        }
        let recent = if explicit {
            None
        } else {
            self.setup_versions
                .as_ref()
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(600))
                .map(|(_, list)| list.clone())
                .or_else(|| {
                    self.server_catalog.entries.iter().find_map(|(at, v)| {
                        (at.elapsed() < RETRY)
                            .then(|| v.releases.as_ref().ok().cloned())
                            .flatten()
                    })
                })
        };
        let (tx, ctx, web) = (
            self.sender.clone(),
            self.repaint.clone(),
            self.hub.web.clone(),
        );
        std::thread::spawn(move || {
            let result = VersionChoices::fetch(&web, key, recent);
            let _ = tx.send(Event::MinecraftVersions(result));
            ctx.request_repaint();
        });
    }

    pub(super) fn version_picker_catalog(&mut self) {
        let key = Key {
            mc: self.setup.mc.clone(),
            family: self.setup.loader.clone(),
        };
        if let Some(data) = self.server_catalog.get(&key).filter(|v| v.complete()) {
            self.server.version_choices(data, &mut self.setup);
        } else if self.worker.is_some() {
            self.lookup_server_versions(key, false);
        } else {
            self.server.finish_picker_request();
        }
    }

    pub(super) fn newer_loader(&self) -> Option<String> {
        if !self.auto_updates() {
            return None;
        }
        let key = Key::for_server(&self.server)?;
        self.server_catalog
            .get(&key)?
            .recommended_loader(&self.server.config)
            .map(String::from)
    }

    fn pack_update(&self) -> Option<Arc<Notice>> {
        let watch = self.server.pack_watch.as_ref()?;
        let latest = self.inbox.as_ref()?.newer_for(watch)?;
        let title = if latest.preview { "Preview" } else { "Modpack" };
        let rows = vec![(
            title,
            format!("{} → {}", watch.installed.version, latest.version),
        )];
        let stamp = serde_json::json!({"pack":watch.identity, "release":latest.id, "updates":rows});
        Some(Arc::new(Notice { rows, stamp }))
    }
    pub(super) fn version_notice(&mut self) -> Option<Arc<Notice>> {
        if !self.auto_updates() || self.recovery.is_some() || self.folder_unavailable() {
            return None;
        }
        if self.server.managed {
            return self.pack_update().filter(|n| !self.notice_hidden(n));
        }
        let key = Key::for_server(&self.server)?;
        if self.server_catalog.get(&key).is_some() {
            let notice = self.server_catalog.notice(&key, &self.server.config)?;
            return (!self.notice_hidden(&notice)).then_some(notice);
        }
        if self.worker.is_some() && !self.busy() && !self.quit {
            self.lookup_server_versions(key, false);
        }
        None
    }

    fn notice_hidden(&self, notice: &Notice) -> bool {
        let Some(hidden) = self.instance.as_ref().and_then(|i| i.extra.get(HIDDEN)) else {
            return false;
        };
        if self.server.managed {
            return hidden == &notice.stamp;
        }
        // A temporary provider outage can leave just one of two hidden rows.
        hidden["mc"] == notice.stamp["mc"]
            && hidden["family"] == notice.stamp["family"]
            && hidden["updates"].as_array().is_some_and(|seen| {
                notice.stamp["updates"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().all(|row| seen.contains(row)))
            })
    }
    pub(super) fn hidden_versions(&mut self) -> bool {
        if self.server.managed {
            return self.auto_updates()
                && self.pack_update().is_some_and(|n| self.notice_hidden(&n));
        }
        self.auto_updates()
            && Key::for_server(&self.server)
                .and_then(|key| self.server_catalog.notice(&key, &self.server.config))
                .is_some_and(|n| self.notice_hidden(&n))
    }
    pub(super) fn hide_versions(&mut self, stamp: Option<Value>) -> Result<()> {
        let id = self.id();
        let set = |item: &mut Instance| {
            if let Some(stamp) = &stamp {
                item.extra.insert(HIDDEN.into(), stamp.clone());
            } else {
                item.extra.remove(HIDDEN);
            }
        };
        self.profile.edit(|data| {
            let item = data
                .instances
                .iter_mut()
                .find(|v| v.id == id)
                .context("Server no longer registered")?;
            set(item);
            Ok(())
        })?;
        if let Some(item) = &mut self.instance {
            set(item);
        }
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_server_versions(&mut self) {
        self.server.config.version = Some("1.21.1".into());
        self.server.config.loader = Some("fabric".into());
        self.server.config.loader_version = Some("0.16.1".into());
        self.server.accepted = true;
        self.server_catalog.remember(VersionChoices {
            key: Key::for_server(&self.server).unwrap(),
            releases: Ok(vec!["1.21.3".into(), "1.21.1".into()]),
            loaders: Ok((
                vec!["0.17.2".into(), "0.16.1".into()],
                Some("0.17.2".into()),
            )),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn versions() -> VersionChoices {
        VersionChoices {
            key: Key {
                mc: "1.21.1".into(),
                family: "fabric".into(),
            },
            releases: Ok(vec!["26.4".into(), "1.21.1".into()]),
            loaders: Ok((
                vec!["0.17.2".into(), "0.16.1".into()],
                Some("0.17.2".into()),
            )),
        }
    }

    #[test]
    fn no_downgrade_previews_or_fake_release_for_unknown_builds() {
        for (next, now) in [
            ("0.9.10", "0.10.1"),
            ("0.20.0", "0.20"),
            ("26.2", "26.2-rc.4"),
            ("26.1.10", "custom"),
            ("20.0-beta", "19"),
            ("99", ""),
            ("1..9", "1.8"),
        ] {
            assert!(!newer(next, now));
        }
        assert!(newer("0.20.1", "0.19.9"));
        assert!(newer("1.21.10", "1.21.9"));
        let mut server = ServerView::default();
        server.config.version = Some("1.21.1".into());
        server.config.loader = Some("fabric".into());
        server.config.loader_version = Some("0.17.2".into());
        let mut v = versions();
        v.releases = Ok(vec!["26.4".into()]);
        assert!(v.changes(&server.config).is_none());
        v.loaders = Ok((vec!["0.21.0".into()], None));
        assert!(v.changes(&server.config).is_none());
        server.managed = true;
        assert!(Key::for_server(&server).is_none());
    }

    #[test]
    fn fresh_results_are_reused_and_transient_errors_retry_earlier() {
        let mut cache = Catalog::default();
        let mut v = versions();
        let key = v.key.clone();
        assert!(cache.pending.insert(key.clone()));
        assert!(!cache.pending.insert(key.clone()));
        cache.remember(v.clone());
        assert!(cache.pending.is_empty());
        cache.entries[0].0 = Instant::now() - RETRY;
        assert!(cache.get(&key).is_some());
        cache.entries[0].0 = Instant::now() - FRESH;
        assert!(cache.get(&key).is_none());
        v.loaders = Err("Offline".into());
        cache.remember(v);
        assert!(cache.get(&key).is_some());
        cache.entries[0].0 = Instant::now() - RETRY;
        assert!(cache.get(&key).is_none());
    }

    #[test]
    fn a_new_build_reappears_and_hidden_release_does_not_leak_between_profiles() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let mut profile = Profile::open(base.dir("launcher")?.path())?;
        for name in ["One", "Two"] {
            let world = base.dir(name)?;
            Server {
                version: Some("1.21.1".into()),
                loader: Some("fabric".into()),
                loader_version: Some("0.16.1".into()),
                ..Default::default()
            }
            .save(&world)?;
            profile.edit(|cfg| cfg.register(Instance::new(Kind::Server, name, world.path())?))?;
        }
        let mut app = Desktop::with_profile(profile, &Context::default())?;
        let mut data = versions();
        app.catalog_arrived(data.clone());
        let id = app.id();
        let other = app
            .profile
            .data
            .instances
            .iter()
            .find(|v| v.id != id)
            .unwrap()
            .id
            .clone();
        let initial = app.version_notice().unwrap();
        assert_eq!(initial.rows.len(), 2);
        app.hide_versions(Some(initial.stamp.clone()))?;
        assert!(app.version_notice().is_none());
        app.select(&other)?;
        assert!(app.version_notice().is_some());
        app.select(&id)?;
        assert!(app.version_notice().is_none());
        data.loaders = Err("Temporary error".into());
        app.catalog_arrived(data.clone());
        assert!(
            app.version_notice().is_none(),
            "partial result resurrected a hidden game update"
        );
        data.loaders = Ok((vec!["0.18.2".into()], Some("0.18.2".into())));
        app.catalog_arrived(data);
        assert!(app.version_notice().is_some());
        app.instance
            .as_mut()
            .unwrap()
            .extra
            .insert("autoUpdateChecksEnabled".into(), false.into());
        assert!(app.version_notice().is_none());
        Ok(())
    }
}
