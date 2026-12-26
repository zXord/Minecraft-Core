//! Make the player's saved preference effective only while the current host
//! permits it. Switching hosts or changing a setting never grants permission
//! to download an unreviewed file.
use super::*;
use crate::{
    management::{DownloadsDisabled, RequestSource, server_downloads_allowed},
    net::Web,
};
pub(in crate::desktop) use management::has_catalog_ids;
use std::collections::BTreeSet;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) struct Files {
    pub catalog: usize,
    pub direct: usize,
}

impl Files {
    pub fn selected<'a>(offered: &[Value], names: impl Iterator<Item = &'a String>) -> Self {
        let selected = names.map(String::as_str).collect::<BTreeSet<_>>();
        let catalog = offered
            .iter()
            .filter(|item| {
                item["fileName"]
                    .as_str()
                    .is_some_and(|name| selected.contains(name))
                    && has_catalog_ids(item)
            })
            .count();
        Self {
            catalog,
            direct: selected.len().saturating_sub(catalog),
        }
    }
    pub fn changes(offered: &[Value], changes: &Changes) -> Self {
        Self::selected(
            offered,
            changes
                .missing
                .iter()
                .filter(|name| !changes.restore.contains(*name))
                .chain(&changes.changed),
        )
    }
    pub fn total(self) -> usize {
        self.catalog + self.direct
    }
    pub fn needs_consent(self, source: Source) -> bool {
        source == Source::Modrinth && self.direct > 0
    }
    pub fn note(self) -> String {
        match (self.direct, self.catalog) {
            (1, 0) => {
                "This file has no Modrinth match. Download it from your server just this once?"
                    .into()
            }
            (n, 0) => format!(
                "These {n} files have no Modrinth match. Download them from your server just this once?"
            ),
            _ => self.origin(Source::Modrinth, true),
        }
    }
    pub fn origin(self, source: Source, direct_allowed: bool) -> String {
        if self.direct > 0 && !direct_allowed {
            if self.catalog == 0 {
                "Ask the host to allow direct downloads.".into()
            } else {
                format!(
                    "{} on Modrinth  ·  {} unavailable",
                    self.catalog, self.direct
                )
            }
        } else if source == Source::Server {
            "Downloads from your server".into()
        } else if self.direct == 0 {
            "Downloads from Modrinth".into()
        } else if self.catalog == 0 {
            "Only available from your server".into()
        } else {
            format!(
                "{} from Modrinth  ·  {} from your server",
                self.catalog, self.direct
            )
        }
    }
}

pub(in crate::desktop) fn switch_label(current: Source) -> &'static str {
    match current {
        Source::Modrinth => "Switch to server",
        Source::Server => "Switch to Modrinth",
    }
}

pub(in crate::desktop) fn request_source(
    source: Source,
    approved: bool,
    web: &Web,
) -> RequestSource<'_> {
    match source {
        Source::Server => RequestSource::Server,
        Source::Modrinth if approved => RequestSource::Mixed(web),
        Source::Modrinth => RequestSource::Modrinth(web),
    }
}

impl Friend {
    pub(in crate::desktop) fn direct_allowed(&self) -> bool {
        self.session.is_some()
            && server_downloads_allowed(&self.info)
            && (!self.matching() || management::pack_download_size(&self.info).is_some())
    }
    pub(in crate::desktop) fn publisher(&self) -> &'static str {
        if self.info["clientModpack"]["source"]["provider"] == "github" {
            "GitHub"
        } else {
            "Modrinth"
        }
    }
    pub(in crate::desktop) fn switch_label(&self) -> &'static str {
        if self.source() == Source::Server && self.publisher() == "GitHub" {
            "Switch to GitHub"
        } else {
            switch_label(self.source())
        }
    }
    pub(in crate::desktop) fn source(&self) -> Source {
        if self.direct_allowed() {
            self.config.download_preferences.primary_source
        } else {
            Source::Modrinth
        }
    }
    pub(in crate::desktop) fn require_allowed(&self, source: Source, files: Files) -> Result<()> {
        if !self.direct_allowed()
            && files.total() > 0
            && (files.direct > 0 || source == Source::Server)
        {
            return Err(DownloadsDisabled.into());
        }
        Ok(())
    }
}

impl Desktop {
    pub(in crate::desktop) fn switch_source(&mut self) -> Result<()> {
        ensure!(
            self.friend.direct_allowed() && !self.busy(),
            "Check the server's download settings first."
        );
        // The archive is bound to one exact pairing. Ordinary file sharing
        // can use the smaller live status response.
        let host = self.friend.host()?;
        let source = self.friend.source().other();
        let pair = self
            .friend
            .matching()
            .then(|| self.friend.info["clientModpack"].clone());
        let packed = pair.is_some();
        self.run(
            "Checking download access",
            move |_, job| {
                if packed {
                    host.info_with(&job)
                } else {
                    host.status_with(&job)
                }
            },
            move |app, mut status| {
                let direct = server_downloads_allowed(&status);
                app.update_download_access(direct);
                if let Some(expected) = pair {
                    ensure!(
                        expected == status["clientModpack"]
                            && expected == app.friend.info["clientModpack"],
                        "The host changed the pack. Refresh first."
                    );
                    if let Some(download) = status.get("clientPackDownload") {
                        app.friend.info["clientPackDownload"] = download.clone();
                    } else if let Some(map) = app.friend.info.as_object_mut() {
                        map.remove("clientPackDownload");
                    }
                    status = status["minecraftServerStatus"].take();
                }
                app.friend.info["minecraftServerStatus"] = status;
                app.friend.last_status = Some(Instant::now());
                if !direct || !app.friend.direct_allowed() {
                    return Ok(());
                }
                let mut next = app.friend.config.clone();
                next.download_preferences.choose(source);
                next.save(&app.root()?)?;
                app.friend.config = next;
                app.clear_download_retry();
                Ok(())
            },
        );
        Ok(())
    }

    fn clear_download_retry(&mut self) {
        self.friend.fallback = None;
        self.content.clear_download_retry();
    }

    pub(in crate::desktop) fn connect_peer(&mut self, session: Session, info: Value) {
        if !server_downloads_allowed(&info) {
            self.downloads.forget_server_retry();
            self.content.clear_download_retry();
        }
        self.friend.connected(session, info);
    }

    pub(in crate::desktop) fn update_download_access(&mut self, direct: bool) {
        if self.friend.info.is_object() && server_downloads_allowed(&self.friend.info) != direct {
            self.friend.info["allowServerDownloads"] = direct.into();
            if !direct {
                self.downloads.forget_server_retry();
            }
            self.clear_download_retry();
        }
    }

    pub(in crate::desktop) fn offer_server_copy(
        &mut self,
        files: Files,
        action: impl FnOnce(&mut Self) -> Result<()> + Send + 'static,
    ) {
        let id = self.id();
        self.confirm(
            crate::desktop::Confirmation::Standard,
            if files.catalog > 0 {
                "Download from both sources?"
            } else {
                "Download from your server?"
            },
            files.note(),
            if files.catalog > 0 {
                "Use both"
            } else {
                "Use server"
            },
            move |app| {
                ensure!(
                    app.id() == id,
                    "The selected profile changed. Review the files again."
                );
                app.friend.require_allowed(Source::Server, files)?;
                action(app)
            },
        )
    }
}

pub(in crate::desktop) fn alternative(
    error: &anyhow::Error,
    server_only: bool,
    direct_allowed: bool,
) -> Option<Source> {
    let failed = error.downcast_ref::<management::SharedDownload>()?.0;
    match failed {
        Source::Modrinth if direct_allowed => Some(Source::Server),
        Source::Server if !server_only => Some(Source::Modrinth),
        _ => None,
    }
}
