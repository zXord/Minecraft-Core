//! Item and section actions from the client Mods tab. Unlike a full Play
//! sync, a request can only touch the files explicitly selected in that tab.
use super::*;
use crate::{control::Client as Settings, net::Web, storage::fingerprint};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SharedAction {
    Download,
    Update,
    DownloadOrUpdate,
    Enable,
    Disable,
    Remove,
    Keep,
}

pub struct SharedRequest<'a> {
    pub kind: &'a str,
    pub action: SharedAction,
    pub names: &'a [String],
    pub offered: &'a [Value],
}

pub(super) fn commit(
    root: &Root,
    mut batch: Batch,
    settings: Option<&Settings>,
    job: &Job,
) -> Result<()> {
    if let Some(config) = settings {
        let _settings_guard = root.guard(".minecraft-core-settings.lock")?;
        let next = config.revised(root)?;
        batch.json(CLIENT_CONFIG, &next)?;
        batch.commit(job)
    } else {
        batch.commit(job)
    }
}

fn index<'a>(kind: &str, rows: &'a [Value]) -> Result<BTreeMap<String, &'a Value>> {
    ensure!(rows.len() <= 10_000, "Too many host files");
    let mut names = BTreeMap::new();
    for row in rows {
        let name = text(row, "fileName")?;
        check_content(kind, name)?;
        ensure!(
            names.insert(name.to_lowercase(), row).is_none(),
            "Duplicate content name"
        );
    }
    Ok(names)
}

fn same_offer(a: Option<&&Value>, b: Option<&&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => [
            "fileName",
            "size",
            "checksum",
            "sha256",
            "projectId",
            "primaryModId",
            "versionId",
            "required",
        ]
        .into_iter()
        .all(|field| a[field] == b[field]),
        _ => false,
    }
}

impl Session {
    pub fn apply_shared(
        &self,
        root: &Root,
        request: SharedRequest<'_>,
        provider: Option<&Web>,
        job: &Job,
    ) -> Result<usize> {
        self.apply_selection(root, request, provider.into(), None, job)
    }

    /// One transfer per asset type. Preserve the distinction between new
    /// and existing files, even when they share a download queue.
    #[cfg(feature = "desktop")]
    pub(crate) fn apply_asset_downloads(
        &self,
        root: &Root,
        kind: &str,
        changes: &Changes,
        offered: &[Value],
        source: RequestSource<'_>,
        job: &Job,
    ) -> Result<usize> {
        ensure!(
            matches!(kind, "shaderpacks" | "resourcepacks"),
            "Invalid asset type"
        );
        let names = changes
            .missing
            .iter()
            .chain(&changes.changed)
            .cloned()
            .collect::<Vec<_>>();
        let request = SharedRequest {
            kind,
            action: SharedAction::DownloadOrUpdate,
            names: &names,
            offered,
        };
        self.apply_selection(root, request, source, Some(changes.missing.len()), job)
    }

    pub(crate) fn apply_selection(
        &self,
        root: &Root,
        request: SharedRequest<'_>,
        source: RequestSource<'_>,
        new_files: Option<usize>,
        job: &Job,
    ) -> Result<usize> {
        let SharedRequest {
            kind,
            action,
            names,
            offered,
        } = request;
        ensure!(!names.is_empty() && names.len() <= 10_000, "Select a file");
        let info = self.info_with(job)?;
        required_runtime(&info)?;
        ensure!(
            info["clientModpack"].is_null()
                && info["clientModpackError"].is_null()
                && !root
                    .child(".minecraft-core-client-pack.json")?
                    .try_exists()?,
            "Use the matching client pack"
        );
        let assets;
        let (current, routes) = if kind == "mods" {
            (offered_mods(&info)?, source.reviewed(&info))
        } else {
            let listing;
            (listing, assets) = self.asset_listing(kind, job)?;
            (
                assets.as_slice(),
                source.reviewed(&info).with_listing(&listing),
            )
        };
        let was = index(kind, offered)?;
        let live = index(kind, current)?;
        let mut config = Settings::load(root)?;
        if let Some(client_id) = config.extra.get("clientId").and_then(Value::as_str) {
            ensure!(
                client_id == self.client_id,
                "The client connection changed. Reconnect first."
            );
        }
        let mut chosen = config.selection(kind)?;
        let mut downloads = Vec::new();
        let mut seen = HashSet::new();
        for (index, name) in names.iter().enumerate() {
            job.check()?;
            let action = match new_files {
                Some(n) if index < n => SharedAction::Download,
                Some(_) => SharedAction::Update,
                None => action,
            };
            check_content(kind, name)?;
            let key = name.to_lowercase();
            ensure!(seen.insert(key.clone()), "Duplicate selection");
            let row = live.get(&key);
            ensure!(
                same_offer(was.get(&key), row),
                "The host changed {name}. Refresh and review the changes again."
            );
            let required = row.is_some_and(|r| required_download(r, kind == "mods"));
            chosen.retain(|s| !s.eq_ignore_ascii_case(name));
            match action {
                SharedAction::Download | SharedAction::Update | SharedAction::DownloadOrUpdate => {
                    let file = row.context("File no longer offered")?;
                    ensure!(file["fileName"] == *name, "The filename changed. Refresh.");
                    ensure!(
                        action == SharedAction::DownloadOrUpdate
                            || root.child(&format!("{kind}/{name}"))?.try_exists()?
                                == (action == SharedAction::Update),
                        "The installed file changed. Refresh."
                    );
                    if !required {
                        chosen.push(name.clone());
                    }
                    downloads.push((*file).clone());
                }
                SharedAction::Enable => {
                    ensure!(
                        kind == "mods" && row.is_some(),
                        "This mod is no longer offered"
                    );
                    if !required {
                        chosen.push(name.clone());
                    }
                }
                SharedAction::Disable => {
                    ensure!(
                        kind == "mods" && row.is_some() && !required,
                        "Required mods cannot be disabled"
                    );
                }
                SharedAction::Remove => ensure!(!required, "This file is required by the server"),
                SharedAction::Keep => ensure!(
                    kind == "mods" && row.is_none(),
                    "Only withdrawn mods can be kept"
                ),
            }
        }
        if kind == "mods" && (!downloads.is_empty() || action == SharedAction::Enable) {
            reconcile::check_selection(current, &chosen, reconcile::Selection::Install)?;
        }
        config.set_selection(kind, &chosen)?;
        if !downloads.is_empty() {
            return self.sync_files(
                root,
                kind,
                &downloads,
                routes,
                ContentScope {
                    removals: Some(&[]),
                    config: Some(config),
                    host_mods: (kind == "mods").then_some(current),
                    ..Default::default()
                },
                job,
            );
        }
        let mut batch = Batch::start(root)?;
        ensure!(
            !crate::packs::state::active(root, crate::profile::Kind::Client)?,
            "Use the matching client pack"
        );
        let manifest = format!(".minecraft-core-synced-{kind}.json");
        let mut owned: BTreeMap<String, String> = read_or_default(&root.child(&manifest)?)?;
        let original = owned.clone();
        let imported = if kind == "mods" {
            legacy::imports(root, &owned, job)?
        } else {
            BTreeMap::new()
        };
        for name in names {
            if let Some(record) = imported.get(name) {
                owned.insert(name.clone(), record.digest.clone());
            }
            job.check()?;
            let digest = owned
                .get(name)
                .context("This file is managed by you, not the server")?;
            let plain = format!("{kind}/{name}");
            let disabled = format!("{plain}.disabled");
            let on = root.child(&plain)?;
            let off = root.child(&disabled)?;
            let enabled = on.try_exists()?;
            ensure!(
                enabled != off.try_exists()?,
                "Refresh the installed files first"
            );
            let (from, src, dest) = if enabled {
                (&plain, &on, &disabled)
            } else {
                (&disabled, &off, &plain)
            };
            ensure!(
                fingerprint(src)?.as_ref() == Some(digest),
                "{name} was modified. Move it before syncing."
            );
            if matches!(action, SharedAction::Remove | SharedAction::Keep) {
                owned.remove(name);
                if action == SharedAction::Keep {
                    legacy::keep(root, &mut batch, name, src, job)?;
                    continue;
                }
            } else {
                ensure!(
                    enabled == (action == SharedAction::Disable),
                    "The mod state changed. Refresh."
                );
                batch.copy(dest, src)?;
            }
            batch.remove(from)?;
        }
        if owned != original {
            batch.json(&manifest, &owned)?;
        }
        commit(root, batch, Some(&config), job)?;
        Ok(names.len())
    }
}

// Walk from enabled mods that will remain installed. Starting with the files
// being withdrawn would incorrectly preserve an unused dependency cycle.
pub(super) fn classify_withdrawals(
    root: &Root,
    offered: &[Value],
    selected: &HashSet<String>,
    changes: &mut Changes,
    job: &Job,
) -> Result<()> {
    use crate::{
        mods::{Location, Store},
        profile::Kind,
    };
    let items = Store::new(root, Kind::Client).list(Location::Mods, job)?;
    // Reconciliation has already handled verified renames. If the project
    // or primary ID is still being offered, an unresolved identity conflict
    // must stay in the review instead of turning off the original copy.
    let mut projects = HashSet::new();
    let mut ids = HashSet::new();
    for row in offered {
        if selected.contains(&text(row, "fileName")?.to_lowercase()) {
            projects.extend(row["projectId"].as_str().filter(|s| !s.is_empty()));
            ids.extend(row["primaryModId"].as_str().filter(|s| !s.is_empty()));
        }
    }
    let withdrawing = std::mem::take(&mut changes.withdrawn);
    let leaving = withdrawing.iter().collect::<HashSet<_>>();
    let mut uncertain = HashSet::new();
    let mut pending = Vec::new();
    let mut libraries: BTreeMap<&String, Vec<_>> = BTreeMap::new();
    let mut supplied = HashSet::new();
    for item in items.iter().filter(|v| v.enabled) {
        if leaving.contains(&item.file) {
            if projects.contains(item.project_id.as_str()) || ids.contains(item.info.id.as_str()) {
                uncertain.insert(&item.file);
            } else {
                for id in item.info.ids() {
                    libraries.entry(id).or_default().push(item);
                }
                continue;
            }
        }
        supplied.extend(item.info.ids());
        pending.extend(&item.info.required);
    }
    let mut needed = HashSet::new();
    while let Some(id) = pending.pop() {
        job.check()?;
        // A surviving JAR may already supply an ID bundled by a retired
        // mod. Prefer a dedicated library to keeping an unrelated bundle.
        if supplied.contains(id) {
            continue;
        }
        if let Some(group) = libraries.remove(id) {
            let dedicated = group.iter().any(|item| item.info.id == *id);
            for item in group {
                if (!dedicated || item.info.id == *id) && needed.insert(item.file.clone()) {
                    supplied.extend(item.info.ids());
                    pending.extend(&item.info.required);
                }
            }
        }
    }
    for name in withdrawing {
        if uncertain.contains(&name) {
            changes.previous.push(name);
        } else if needed.contains(&name) {
            changes.keep.push(name);
        } else {
            changes.withdrawn.push(name);
        }
    }
    Ok(())
}

impl Session {
    /// The Play button is a review of this specific set of changes. A retry
    /// uses the same snapshot even if the preferred download host changes.
    pub fn sync_reviewed(
        &self,
        root: &Root,
        offered: &[Value],
        review: &Changes,
        provider: Option<&Web>,
        job: &Job,
    ) -> Result<usize> {
        self.sync_with_updates(root, offered, review, provider, None, job)
    }

    /// Updates to a player's own mods always come from the selected catalog
    /// versions. Only the host files use the preferred sync source.
    pub fn sync_with_updates(
        &self,
        root: &Root,
        offered: &[Value],
        review: &Changes,
        provider: Option<&Web>,
        updates: Option<(&Web, &crate::mods::compatibility::Review)>,
        job: &Job,
    ) -> Result<usize> {
        self.sync_selection(root, offered, review, provider.into(), updates, job)
    }

    pub(crate) fn sync_selection(
        &self,
        root: &Root,
        offered: &[Value],
        review: &Changes,
        source: RequestSource<'_>,
        updates: Option<(&Web, &crate::mods::compatibility::Review)>,
        job: &Job,
    ) -> Result<usize> {
        let info = job.measure_max("hostListingMs", || self.info_with(job))?;
        let rt = required_runtime(&info)?;
        ensure!(
            info["clientModpack"].is_null(),
            "Use the matching client pack"
        );
        let current = offered_mods(&info)?;
        let config = Settings::load(root)?;
        if let Some(client_id) = config.extra.get("clientId").and_then(Value::as_str) {
            ensure!(
                client_id == self.client_id,
                "The client connection changed. Reconnect first."
            );
        }
        let changes = job.measure_max("clientReviewMs", || {
            let selected = config.selection("mods")?;
            reconcile::check_selection(current, &selected, reconcile::Selection::Install)?;
            inspect_changes(root, "mods", current, &selected, job, |_, _| {})
        })?;
        ensure!(
            &changes == review,
            "The list of mod changes is out of date. Refresh first."
        );
        let was = index("mods", offered)?;
        let live = index("mods", current)?;
        let mut downloads = Vec::new();
        for name in changes
            .missing
            .iter()
            .chain(&changes.changed)
            .chain(changes.to_disable())
            .chain(changes.replaced.values().map(|r| &r.current))
        {
            job.check()?;
            let key = name.to_lowercase();
            let row = live.get(&key);
            ensure!(
                same_offer(was.get(&key), row),
                "The host changed {name}. Refresh and review the changes again."
            );
        }
        for name in changes.missing.iter().chain(&changes.changed) {
            downloads.push(
                (**live
                    .get(&name.to_lowercase())
                    .context("Missing host file")?)
                .clone(),
            );
        }
        let local = match updates {
            Some((web, report)) => Some((web, report.propose(root, &rt, current, web, job)?)),
            None => None,
        };
        self.sync_files(
            root,
            "mods",
            &downloads,
            source.reviewed(&info),
            ContentScope {
                // Retire verified server copies reversibly in the reviewed batch.
                removals: Some(&[]),
                host_mods: Some(current),
                review: Some(&changes),
                config: None,
                local,
            },
            job,
        )
    }
}
