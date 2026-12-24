//! The client picks a route only for the files that actually need bytes.
//! Permissions are checked again by the host on every direct HTTP request.
use crate::{
    control::Source,
    net::{Web, segment},
};
use anyhow::Result;
use serde_json::Value;

/// Older management servers predate the switch and always serve shared files.
/// A missing connection or an invalid advertised value is not a grant.
pub fn server_downloads_allowed(info: &Value) -> bool {
    info.is_object() && info.get("allowServerDownloads").is_none_or(|v| v == true)
}

pub(crate) fn has_catalog_ids(row: &Value) -> bool {
    ["projectId", "versionId"]
        .into_iter()
        .all(|k| row[k].as_str().is_some_and(|s| segment(s).is_ok()))
}

#[derive(Debug)]
pub(crate) struct DownloadsDisabled;

impl std::fmt::Display for DownloadsDisabled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "The host disabled direct downloads. Refresh to see which files are on Modrinth.",
        )
    }
}
impl std::error::Error for DownloadsDisabled {}

#[derive(Clone, Copy)]
pub(crate) enum RequestSource<'a> {
    Server,
    Modrinth(&'a Web),
    /// The player approved server copies for files missing a catalog match.
    #[cfg(feature = "desktop")]
    Mixed(&'a Web),
}

impl<'a> From<Option<&'a Web>> for RequestSource<'a> {
    fn from(web: Option<&'a Web>) -> Self {
        web.map_or(Self::Server, Self::Modrinth)
    }
}

impl<'a> RequestSource<'a> {
    pub(super) fn reviewed(self, listing: &Value) -> Routes<'a> {
        Routes {
            request: self,
            allowed: server_downloads_allowed(listing),
        }
    }
}

pub(super) struct Routes<'a> {
    request: RequestSource<'a>,
    allowed: bool,
}

impl<'a> Routes<'a> {
    // Assets arrive in a separate response. A legacy list without the flag
    // cannot override an explicit denial from the connection, or vice versa.
    pub(super) fn with_listing(mut self, listing: &Value) -> Self {
        self.allowed &= server_downloads_allowed(listing);
        self
    }

    pub(super) fn web(&self) -> Option<&'a Web> {
        match self.request {
            RequestSource::Server => None,
            RequestSource::Modrinth(web) => Some(web),
            #[cfg(feature = "desktop")]
            RequestSource::Mixed(web) => Some(web),
        }
    }
    pub(super) fn resolve(&self, row: &Value) -> Result<Source> {
        let catalog = has_catalog_ids(row);
        if !self.allowed && (!catalog || matches!(self.request, RequestSource::Server)) {
            return Err(DownloadsDisabled.into());
        }
        Ok(match self.request {
            RequestSource::Server => Source::Server,
            RequestSource::Modrinth(_) => Source::Modrinth,
            #[cfg(feature = "desktop")]
            RequestSource::Mixed(_) if !catalog => Source::Server,
            #[cfg(feature = "desktop")]
            RequestSource::Mixed(_) => Source::Modrinth,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_asset_needs_permission_from_both_the_connection_and_its_listing() {
        let denied = json!({"allowServerDownloads":false});
        let legacy = json!({"items":[]});
        let allowed = json!({"allowServerDownloads":true});
        for (info, listing) in [
            (&denied, &legacy),
            (&legacy, &denied),
            (&allowed, &denied),
            (&denied, &allowed),
        ] {
            let err = RequestSource::Server
                .reviewed(info)
                .with_listing(listing)
                .resolve(&json!({}))
                .unwrap_err();
            assert!(err.is::<DownloadsDisabled>());
        }
        assert_eq!(
            RequestSource::Server
                .reviewed(&legacy)
                .with_listing(&allowed)
                .resolve(&json!({}))
                .unwrap(),
            Source::Server
        );
    }

    #[test]
    fn only_a_legacy_listing_or_an_explicit_grant_allows_direct_downloads() {
        for info in [
            json!(null),
            json!({"allowServerDownloads":false}),
            json!({"allowServerDownloads":null}),
            json!({"allowServerDownloads":1}),
            json!({"allowServerDownloads":"true"}),
        ] {
            assert!(!server_downloads_allowed(&info));
        }
        assert!(server_downloads_allowed(&json!({"requiredMods":[]})));
        assert!(server_downloads_allowed(
            &json!({"allowServerDownloads":true})
        ));
    }
}
