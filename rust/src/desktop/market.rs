//! The Modrinth chooser is shared by the mod manager and modpack setup.
use super::*;
use crate::catalog::{self, Filter, Hit, Release};

mod search;
pub(super) use search::Cache;
pub(super) const SEARCH: &str = "Searching Modrinth";

// Record public catalog identifiers only, never a player's free-text query.
pub(super) fn lookup(job: &Job, hit: &Hit, kind: &str, mc: &str, loader: &str) {
    job.annotate(serde_json::json!({
        "provider":"Modrinth","step":"versions",
        "projectId":crate::net::segment(&hit.project_id).ok(),
        "project":crate::net::segment(&hit.slug).ok(),
        "kind":kind,"minecraft":crate::net::segment(mc).ok(),
        "loader":crate::net::segment(loader).ok(),
    }));
}

pub(super) fn checked_history(
    job: &Job,
    project: &str,
    history: catalog::History,
) -> Result<Vec<Release>> {
    job.check()?;
    ensure!(
        history.releases.iter().all(|r| r.project == project),
        "Unexpected Modrinth project"
    );
    job.annotate(serde_json::json!({
        "accepted":history.releases.len(),"rejected":history.rejected,"firstRejectedId":history.first_rejected
    }));
    Ok(history.releases)
}

#[derive(Default)]
pub(super) struct Picker {
    pub filter: Filter,
    pub result: Option<catalog::Page>,
    pub project: Option<(Hit, Vec<Release>)>,
    pub attempted: bool,
    pub filters_open: bool,
    pub queued: bool,
    pub details: Option<Result<catalog::PackDetails>>,
    pub error: Option<String>,
    pub rate_limit: Option<(Instant, Duration)>,
}

impl Picker {
    pub(super) fn remaining(&self) -> Duration {
        self.rate_limit.map_or(Duration::ZERO, |(when, delay)| {
            delay.saturating_sub(when.elapsed())
        })
    }
    pub fn modpacks(side: Kind) -> Self {
        let mut picker = Self::new("modpack");
        if side == Kind::Client {
            picker.filter.side = "client".into();
        }
        picker
    }
    pub fn new(kind: &str) -> Self {
        let mut filter = Filter {
            kind: kind.into(),
            ..Default::default()
        };
        if kind == "modpack" {
            filter.side = "server".into();
            filter.sort = "updated".into();
        }
        Self {
            filter,
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Route {
    Content,
    Pack,
}
impl Desktop {
    fn picker(&mut self, route: Route) -> &mut Picker {
        match route {
            Route::Content => &mut self.content.picker,
            Route::Pack => &mut self.pack.picker,
        }
    }
    pub(super) fn market_page(&mut self, route: Route, page: usize) {
        self.search_page(route, page, Duration::ZERO)
    }
    pub(super) fn search_page(&mut self, route: Route, page: usize, delay: Duration) {
        if self.busy() || self.quit {
            return;
        }
        let content = matches!(route, Route::Content);
        let picker = self.picker(route);
        let remaining = picker.remaining();
        // Leave the view responsive while a provider is throttling requests.
        // A manual retry may wait for the last two seconds of the cooldown.
        if remaining > delay || delay > Duration::from_secs(2) {
            return;
        }
        picker.attempted = true;
        picker.error = None;
        picker.rate_limit = None;
        picker.project = None;
        picker.result = None;
        picker.filter.page = page;
        let filters = picker.filter.clone();
        if let Some(data) = self.searches.find(&filters, Instant::now()) {
            self.picker(route).result = Some(data);
            return;
        }
        self.run(
            SEARCH,
            move |hub, job| {
                job.annotate(serde_json::json!({
                    "provider":"Modrinth","step":"search","page":filters.page,
                    "kind":filters.kind,"minecraft":crate::net::segment(&filters.mc).ok(),
                    "loader":crate::net::segment(&filters.loader).ok()
                }));
                let result = if content {
                    search::load(&hub.web, &filters, &job, delay)
                } else {
                    catalog::search(&hub.web, &filters)
                };
                job.check()?;
                match &result {
                    Ok(page) => job.annotate(
                        serde_json::json!({"hits":page.hits.len(),"total":page.total_hits}),
                    ),
                    Err(e) => job.note_failure(e),
                }
                Ok((filters, result))
            },
            move |app, (filters, result)| {
                if app.picker(route).filter != filters {
                    return Ok(());
                }
                match result {
                    Ok(data) => {
                        app.searches.save(filters, Instant::now(), &data);
                        app.picker(route).result = Some(data);
                    }
                    Err(error) => {
                        let picker = app.picker(route);
                        if let Some(status) = error.downcast_ref::<crate::net::ProviderStatus>()
                            && status.code.as_u16() == 429
                        {
                            picker.rate_limit =
                                Some((Instant::now(), status.retry_after.unwrap_or_default()));
                        }
                        picker.error = Some(crate::diagnostics::scrub(&format!("{error:#}")));
                    }
                }
                Ok(())
            },
        );
    }
    pub(super) fn market_versions(&mut self, route: Route, hit: Hit) {
        let f = self.picker(route).filter.clone();
        self.picker(route).error = None;
        self.run(
            "Loading versions",
            move |hub, job| {
                // A new personal installation follows the player's filters.
                // The host lifecycle still needs the full version history.
                let pack = matches!(route, Route::Pack);
                let personal = pack && f.side == "client";
                lookup(&job, &hit, &f.kind, &f.mc, &f.loader);
                let versions = catalog::history(
                    &hub.web,
                    &hit.project_id,
                    &f.kind,
                    if personal { &f.mc } else { "" },
                    if pack && !personal { "" } else { &f.loader },
                )
                .and_then(|mut history| {
                    history.check_patches(&hub.web, &f.kind, &f.mc, &f.loader)?;
                    checked_history(&job, &hit.project_id, history)
                });
                if let Err(e) = &versions {
                    job.note_failure(e);
                }
                job.check()?;
                let details = pack.then(|| catalog::pack_details(&hub.web, &hit.project_id));
                job.check()?;
                Ok((hit, versions, details))
            },
            move |app, (hit, versions, details)| {
                let picker = app.picker(route);
                picker.details = details;
                let versions = match versions {
                    Ok(versions) => versions,
                    Err(error) if matches!(route, Route::Pack) => {
                        picker.error = Some(format!("{error:#}"));
                        vec![]
                    }
                    Err(error) => return Err(error),
                };
                picker.project = Some((hit, versions));
                Ok(())
            },
        );
    }
}
