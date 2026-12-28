use super::*;
use crate::{
    catalog::{self, Release},
    control::{self, Source},
    management::{self, Changes},
    mods::{self, Edit, Item, Location, Proposal, Request, Store, Watch},
    packs::state,
    profile::Server,
    runtime::Runtime,
};
use egui::{Rect, Stroke, pos2};
use market::{Picker, Route};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
mod browser;
mod checks;
mod pending;
#[cfg(test)]
mod response;
pub(super) use pending::{Pending, Recent};
mod client;
mod dependencies;
mod installed;
mod library;
mod manager;
mod sync;
pub(super) use sync::Snapshot;
mod matching;
mod watches;
pub(super) use watches::Alerts;
mod review;
pub(super) use manager::counter;
use manager::{drop_zone, empty_library};

const EDGE: Color32 = LINE;
const STEEL: Color32 = MUTED;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Installed,
    Browse,
    Updates,
    Watch,
}
enum Loaded {
    Local(Listing),
    Client(Snapshot),
}

#[derive(Default)]
struct Listing {
    items: Vec<Item>,
    unmatched: BTreeSet<usize>,
    show_unmatched: bool,
    // A newly read inventory replaces the whole listing, including the index.
    index: std::sync::OnceLock<installed::Index>,
    row_warnings: BTreeMap<usize, String>,
    libraries: mods::LoaderLibraries,
    required: BTreeMap<String, bool>,
    coverage: super::packs::coverage::Coverage,
    managed: bool,
    rt: Option<Runtime>,
    watches: Vec<Watch>,
    history: Vec<Value>,
    ignored: BTreeMap<String, Value>,
    remote: client::Table,
    unavailable: Option<String>,
}

impl Listing {
    // Called in the inventory worker. Reuse the small runtime snapshot when
    // a single update changes the list instead of reading a JAR on the UI thread.
    fn check_dependencies(&mut self, root: &Root, kind: Kind, location: Location) {
        if location == Location::Mods {
            let previous = (kind == Kind::Client && self.rt.is_none())
                .then(|| crate::client::last_runtime(root))
                .flatten();
            self.libraries = self
                .rt
                .as_ref()
                .or(previous.as_ref())
                .map(|rt| mods::LoaderLibraries::read(root, kind, rt))
                .unwrap_or_default();
        }
        self.recheck_dependencies();
    }

    fn recheck_dependencies(&mut self) {
        let mut by_file = BTreeMap::<usize, Vec<String>>::new();
        mods::visit_issues(
            &self.items,
            self.rt.as_ref().map_or("", |r| r.loader_family.as_str()),
            &self.libraries,
            |i, text| by_file.entry(i).or_default().push(text),
        );
        self.row_warnings.clear();
        if by_file.is_empty() {
            return;
        }
        // Match the real members of each row once, before rendering. Identical
        // client and server warnings should appear just once in the tooltip.
        self.row_warnings = self
            .index()
            .rows
            .iter()
            .filter_map(|row| {
                let warnings = row
                    .members
                    .iter()
                    .filter_map(|i| by_file.remove(i))
                    .flatten()
                    .collect::<BTreeSet<_>>();
                (!warnings.is_empty()).then(|| {
                    (
                        row.index,
                        warnings.into_iter().collect::<Vec<_>>().join("\n"),
                    )
                })
            })
            .collect();
    }
}

#[test]
fn library_warnings_belong_to_exact_files_and_merge_shared_reasons() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    mods::fixtures::seed(&root, "example.jar", "")?;
    let mut listing = Listing::local(&root, Kind::Server, Location::Mods, &Job::default())?;
    let mut item = listing.items[0].clone();
    item.name = "Example Plus".into();
    item.info.required = vec!["utility".into()];
    let mut shared = item.clone();
    shared.location = Location::Shared;
    let mut similar = item.clone();
    similar.file = "sample.jar".into();
    similar.name = "Example".into();
    similar.info.required.clear();
    let mut disabled = item.clone();
    disabled.enabled = false;
    listing.items = vec![similar, item, disabled, shared];
    listing.recheck_dependencies();
    assert_eq!(
        listing.row_warnings,
        BTreeMap::from([(1, "Example Plus needs utility".into())])
    );

    listing.items[0].info.id = "utility".into();
    listing.recheck_dependencies();
    assert_eq!(
        listing.row_warnings.len(),
        1,
        "the client still needs the file"
    );
    listing.items[3].info.required.clear();
    listing.recheck_dependencies();
    assert!(listing.row_warnings.is_empty());
    listing.items[1].info.id = "utility".into();
    listing.recheck_dependencies();
    assert_eq!(
        listing.row_warnings.keys().copied().collect::<Vec<_>>(),
        [0, 1]
    );
    Ok(())
}

struct InstallReview {
    request: Request,
    plan: Proposal,
    copies: mods::Copies,
    guide: review::Guide,
    // A row action is bound to that copy, including its side and enabled
    // state, even when another copy has the exact same provider version.
    selected: Option<Item>,
}

impl Request {
    fn trace(&self, job: &Job, step: &'static str) {
        job.annotate(serde_json::json!({
            "provider":"Modrinth","step":step,"projectId":crate::net::segment(&self.release.project).ok(),
            "versionId":crate::net::segment(&self.release.id).ok(),"kind":self.release.kind,
            "minecraft":crate::net::segment(&self.mc).ok(),"loader":crate::net::segment(&self.loader).ok(),
            "targets":self.target.iter().map(|l|l.title()).collect::<Vec<_>>()
        }));
    }
}

#[derive(Default)]
pub(super) struct Content {
    pub picker: Picker,
    pub(super) pack_tab: bool,
    show_pack_files: bool,
    pack_filter: String,
    location: Location,
    mode: Mode,
    data: Listing,
    filter: String,
    destination: usize,
    selected: BTreeSet<String>,
    expanded: BTreeSet<String>,
    collapsed: [bool; 3],
    library: library::View,
    shared_views: [library::View; 3],
    personal_collapsed: bool,
    show_required_local: bool,
    drop_closed: bool,
    inspection: Option<mods::dependencies::Report>,
    recheck: bool,
    last_sync: String,
    update_scan: Option<checks::Scan>,
    checked_at: Option<Instant>,
    hide_installed: bool,
    filters_open: bool,
    focus_search: bool,
    groups: BTreeSet<String>,
    changelog: Option<String>,
    locations: Vec<Location>,
    imports: Vec<PathBuf>,
    proposal: Option<InstallReview>,
    extra_open: bool,
    updates: Option<Vec<(Item, Release)>>,
    unavailable: BTreeSet<String>,
    local_versions: BTreeMap<String, Vec<Release>>,
    fallback: Option<client::Transfer>,
    manual: Option<matching::Manual>,
    suggestions: BTreeMap<String, matching::Candidate>,
    import_matches: matching::ImportMatches,
    allow_incompatible: bool,
    checked: bool,
    target_mc: String,
    target_loader: String,
    target_version: String,
    watch_options: Option<mods::WatchOptions>,
    watch_project: Option<String>,
    show_history: bool,
    watch_picker: bool,
}
fn folder_name(location: Location, server: bool) -> &'static str {
    if location == Location::Mods && server {
        "Server Mods"
    } else {
        location.title()
    }
}
impl Content {
    pub(super) fn has_download_retry(&self) -> bool {
        self.fallback.is_some()
    }
    pub(super) fn clear_download_retry(&mut self) {
        self.fallback = None;
    }
    pub(super) fn set_client_updates(&mut self, review: &mods::compatibility::Review) {
        if self.location == Location::Mods && self.data.rt.as_ref() == Some(&review.target) {
            self.updates = Some(review.updates.clone());
            self.unavailable = review
                .incompatible
                .iter()
                .map(|item| item.project_id.clone())
                .collect();
            self.checked_at = Some(Instant::now());
        }
    }
    fn destinations(&self) -> Vec<Location> {
        if !self.locations.is_empty() {
            return self.locations.clone();
        }
        if self.location != Location::Mods {
            return vec![self.location];
        }
        match self.destination {
            0 => vec![Location::Mods],
            1 => vec![Location::Shared],
            2 => vec![Location::Mods, Location::Shared],
            _ => vec![Location::Unassigned],
        }
    }
    // Every shortcut into a library tab resets transient editors in the
    // same way as clicking the tab itself.
    fn select_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.focus_search = mode == Mode::Browse;
        self.watch_options = None;
        self.watch_picker = false;
        self.proposal = None;
        self.manual = None;
        self.locations.clear();
    }

    fn project_shortcut(&mut self, ui: &mut Ui, area: Rect, enabled: bool) {
        let empty = self.data.items.is_empty();
        if pack_button(
            ui,
            at(area.right() - 189., area.center().y - 20., 173., 40.),
            if empty {
                "Browse Modrinth"
            } else {
                "Open library"
            },
            false,
            enabled,
        ) {
            self.select_mode(if empty { Mode::Browse } else { Mode::Installed });
        }
    }

    fn begin_watch(&mut self, project: Option<String>) {
        self.watch_picker = true;
        self.watch_options = None;
        self.watch_project = project;
        self.target_mc.clear();
        self.target_loader.clear();
        self.target_version.clear();
        if let Some(rt) = &self.data.rt {
            self.target_mc = rt.minecraft_version.clone();
            if rt.loader_family != "vanilla" {
                self.target_loader = rt.loader_family.clone();
                self.target_version = rt.loader_version.clone();
            }
        }
    }
    fn reset_picker(&mut self, server: bool, standalone: bool) {
        self.watch_options = None;
        self.watch_picker = false;
        self.watch_project = None;
        self.picker = Picker::new(self.location.kind());
        if let Some(rt) = &self.data.rt {
            self.picker.filter.mc = rt.minecraft_version.clone();
            if self.location.kind() == "mod" && (!standalone || rt.loader_family != "vanilla") {
                self.picker.filter.loader = rt.loader_family.clone();
            }
        }
        self.picker.filter.side = if self.location == Location::Mods && !standalone {
            "all"
        } else {
            "client"
        }
        .into();
        if !server && !standalone {
            self.picker.filter.mc.clear();
        }
        self.groups.clear();
        self.changelog = None;
    }
}

use mods::rows::{key as item_key, same as same_entry};

enum RowAction {
    Assign(String, String),
    Edit(Item, Edit),
    Keep(Vec<mods::KeepCopy>),
    Required(String, bool),
    AssetRequired(Item, bool),
    Identify(Item),
    ResetMatch(Item),
    Match(Item),
    Versions(Item),
    Watch(Item),
    Unignore(String),
    Ignore(String, String, String),
}
impl Desktop {
    pub(super) fn stop_mod_check(&mut self) {
        self.content.update_scan = None;
        self.content.import_matches = Default::default();
        self.content.manual = None;
    }
    fn vanilla_profile(&self) -> bool {
        self.standalone()
            && self
                .friend
                .config
                .standalone_runtime
                .as_ref()
                .is_some_and(|r| r.loader_family == "vanilla")
    }
    pub(super) fn refresh_content(&mut self) {
        if self.vanilla_profile() && self.content.location != Location::Resources {
            self.content = Content {
                location: Location::Resources,
                ..Default::default()
            };
        }
        self.refresh_imports(BTreeSet::new());
    }
    fn refresh_imports(&mut self, imports: BTreeSet<String>) {
        self.read_inventory(imports, false);
    }
    fn read_inventory(&mut self, imports: BTreeSet<String>, keep_search: bool) {
        let Some(item) = self.instance.clone() else {
            return;
        };
        let location = self.content.location;
        let previous_target = self.content.current_target();
        let server = item.kind == Kind::Server;
        let standalone = item.is_standalone();
        if !server && !standalone && self.friend.name().is_none() {
            return;
        }
        let session = self.friend.session.clone();
        let paired = self.friend.paired();
        let local_pack = !server && !standalone && self.friend.managed;
        if !server && location == Location::Mods {
            self.reset_client_checks();
        }
        self.content.checked = false;
        self.content.selected.clear();
        self.content.expanded.clear();
        self.content.locations.clear();
        self.content.destination = 0;
        self.content.update_scan = None;
        self.content.checked_at = None;
        self.content.inspection = None;
        self.content.recheck = false;
        self.content.updates = None;
        self.content.local_versions.clear();
        self.content.imports.clear();
        self.content.proposal = None;
        self.content.fallback = None;
        self.content.suggestions.clear();
        self.content.import_matches = Default::default();
        self.content.manual = None;
        self.run(
            "Reading installed content",
            move |hub, job| {
                let root = item.root()?;
                let loaded = if server || standalone || local_pack {
                    let mut data = if local_pack {
                        Listing::paired(&root, location, &job)?
                    } else if standalone {
                        let rt = control::Client::load(&root)?.local_runtime(&item)?;
                        let mut list = Listing::local(&root, Kind::Client, location, &job)?;
                        list.rt = Some(rt);
                        list
                    } else {
                        Listing::server(&root, location, &job)?
                    };
                    if server && location == Location::Mods {
                        data.required = mods::categories(&hub.profile)?;
                        if data.managed {
                            data.coverage =
                                super::packs::coverage::Coverage::load(&hub.profile, &item, &root)
                                    .unwrap_or_default();
                        }
                    }
                    data.check_dependencies(&root, item.kind, location);
                    data.index();
                    Loaded::Local(data)
                } else {
                    Loaded::Client(Snapshot::read(
                        &root,
                        location,
                        session,
                        paired.then_some(&item),
                        &job,
                    )?)
                };
                job.check()?;
                let data = match &loaded {
                    Loaded::Local(data) => data,
                    Loaded::Client(snapshot) => &snapshot.data,
                };
                let pending = matching::read_pending(&hub.profile, &item.id, location, &data.items);
                Ok((loaded, pending))
            },
            move |app, (loaded, pending)| {
                match pending {
                    Ok(matches) => app.content.suggestions = matches,
                    Err(e) => app.log(format!("Cannot read pending mod suggestions. {e}"), true),
                }
                app.content.checked = true;
                match loaded {
                    Loaded::Local(data) => {
                        if server && location == Location::Mods && !data.managed {
                            app.content.import_matches.queue(&imports, &data.items);
                        }
                        app.content.last_sync =
                            chrono::Local::now().format("%-I:%M:%S %p").to_string();
                        if !data.items.is_empty() {
                            app.content.drop_closed = true;
                        }
                        app.content.data = data;
                        app.adopt_updates()?;
                    }
                    Loaded::Client(snapshot) => app.apply_sync(snapshot, false),
                }
                if !keep_search
                    || location != app.content.location
                    || previous_target != app.content.current_target()
                {
                    app.content
                        .reset_picker(server, standalone || !server && app.friend.managed);
                } else if app.content.hide_installed
                    && app.content.picker.project.as_ref().is_some_and(|(hit, _)| {
                        app.content
                            .data
                            .items
                            .iter()
                            .any(|m| m.project_id == hit.project_id)
                    })
                {
                    app.content.picker.project = None;
                    app.content.groups.clear();
                    app.content.changelog = None;
                }
                if server && location == Location::Mods && std::mem::take(&mut app.content.recheck)
                {
                    app.check_mod_requirements()?;
                }
                if !server
                    && location == Location::Mods
                    && !app.content.data.managed
                    // A personal pack can pin hundreds of versions. Leave the
                    // full catalog scan to the player's Check for updates action.
                    && !(app.standalone() && app.friend.config.personal_pack.is_some())
                    && app.worker.is_some()
                    && app.content.data.rt.is_some()
                    && app
                        .content
                        .data
                        .items
                        .iter()
                        .any(|v| v.enabled && !v.managed)
                {
                    app.check_client_updates(false)?;
                }
                Ok(())
            },
        );
    }
    fn edit_item(&mut self, item: Item, edit: Edit) -> Result<()> {
        let items = self.content.related(&item);
        self.edit_items(items, edit)
    }
    fn edit_items(&mut self, items: Vec<Item>, edit: Edit) -> Result<()> {
        let target = self.selected()?.clone();
        let perform = move |app: &mut Self| {
            app.run(
                "Updating files",
                move |_, job| {
                    Store::new(&target.root()?, target.kind).edit_many(&items, edit, &job)
                },
                |app, ()| {
                    app.refresh_content();
                    Ok(())
                },
            );
            Ok(())
        };
        perform(self)
    }
    fn warn_before_removal(&mut self, item: &Item, edit: Edit) -> bool {
        if !(self.standalone() || self.friend.managed)
            || !item.enabled
            || item.location != Location::Mods
        {
            return false;
        }
        let dependents = mods::dependencies::dependents(
            &self.content.data.items,
            item,
            &self.content.data.libraries,
        );
        let detail = match dependents.as_slice() {
            [] => return false,
            [one] => format!("{one} needs this mod and may fail to load without it."),
            [one, two] => format!("{one} and {two} need this mod and may fail to load without it."),
            [first, ..] => format!(
                "{} mods depend on this file, including {first}. Minecraft may fail to start without it.",
                dependents.len()
            ),
        };
        let (action, kind) = match edit {
            Edit::Toggle => ("Disable", Confirmation::Standard),
            Edit::Delete => ("Delete", Confirmation::Destructive),
        };
        let (title, detail) = if item.name.chars().count() > 64 || item.name.contains(['\n', '\r'])
        {
            (
                format!("{action} this mod?"),
                format!("{}\n\n{detail}", item.file),
            )
        } else {
            (format!("{action} {}?", item.name), detail)
        };
        let selected = item.clone();
        self.confirm(kind, &title, detail, action, move |app| {
            app.edit_item(selected, edit)
        });
        true
    }

    fn change_ignored_update(
        &mut self,
        file: String,
        version: Option<(String, String)>,
    ) -> Result<()> {
        let instance = self.selected()?.clone();
        let skipping = version.is_some();
        self.run(
            "Saving update preference",
            move |_, job| {
                let release = version
                    .as_ref()
                    .map(|(id, number)| (id.as_str(), number.as_str()));
                let ignored = mods::set_ignored(&instance.root()?, &file, release, &job)?;
                Ok((file, ignored))
            },
            move |app, (file, ignored)| {
                app.content.data.ignored = ignored;
                app.content.update_scan = None;
                let loc = app.content.location;
                let pending = if app.kind() == Some(Kind::Server) {
                    &mut app.server.pending
                } else {
                    &mut app.friend.asset_updates
                };
                if skipping {
                    pending.cancel(loc);
                    if let Some(updates) = &mut app.content.updates {
                        updates.retain(|(v, _)| v.file != file);
                    }
                    app.remember_updates()?;
                } else {
                    app.content.updates = None;
                    pending.forget(loc);
                }
                Ok(())
            },
        );
        Ok(())
    }

    fn handle_row(&mut self, request: RowAction) -> Result<()> {
        if let RowAction::Edit(item, edit) = &request
            && self.warn_before_removal(item, *edit)
        {
            return Ok(());
        }
        match request {
            RowAction::Keep(choices) => {
                let target = self.selected()?.clone();
                let describe = |item: &Item| {
                    let side = folder_name(item.location, target.kind == Kind::Server);
                    if item.version.is_empty() || item.file.contains(&item.version) {
                        format!("{side}  ·  {}", item.file)
                    } else {
                        format!("{side}  ·  {}  ·  {}", item.version, item.file)
                    }
                };
                let mut lines = vec!["Keep installed".to_string()];
                lines.extend(choices.iter().map(|c| describe(&c.keep)));
                lines.push("\nMove to recovery".to_string());
                lines.extend(choices.iter().flat_map(|c| c.others.iter()).map(describe));
                self.confirm(
                    crate::desktop::Confirmation::Standard,
                    "Keep this copy?",
                    lines.join("\n"),
                    "Keep this copy",
                    move |app| {
                        let current = app.selected()?;
                        ensure!(
                            current.id == target.id
                                && current.path == target.path
                                && current.kind == target.kind,
                            "Reopen the profile to review these files."
                        );
                        app.run(
                            "Resolving duplicate files",
                            move |_, job| {
                                Store::new(&target.root()?, target.kind).keep_copies(&choices, &job)
                            },
                            |app, _| {
                                app.refresh_content();
                                app.notify("Other copies moved to recovery.");
                                Ok(())
                            },
                        );
                        Ok(())
                    },
                );
            }
            RowAction::Assign(file, category) => {
                let target = self.selected()?.clone();
                self.run(
                    "Moving mod",
                    move |_, job| {
                        Store::new(&target.root()?, Kind::Server).assign(&file, &category, &job)
                    },
                    |app, ()| {
                        app.refresh_content();
                        Ok(())
                    },
                );
            }
            RowAction::Edit(item, Edit::Delete) => {
                self.confirm(
                    crate::desktop::Confirmation::Destructive,
                    "Delete file",
                    format!(
                        "Remove {} from {}?",
                        item.file,
                        self.content
                            .locations_for(&item)
                            .into_iter()
                            .map(|location| folder_name(
                                location,
                                self.kind() == Some(Kind::Server)
                            ))
                            .collect::<Vec<_>>()
                            .join(" and ")
                    ),
                    "Delete",
                    move |app| app.edit_item(item, Edit::Delete),
                );
            }
            RowAction::Edit(item, other) => self.edit_item(item, other)?,
            RowAction::AssetRequired(item, required) => {
                let target = self.selected()?.clone();
                self.run(
                    "Saving download requirement",
                    move |_, job| {
                        Store::new(&target.root()?, target.kind)
                            .set_asset_required(&item, required, &job)?;
                        Ok(item)
                    },
                    move |app, changed| {
                        if let Some(row) = app.content.data.items.iter_mut().find(|row| {
                            row.file == changed.file
                                && row.location == changed.location
                                && row.sha256 == changed.sha256
                        }) {
                            row.installation.required_asset = required;
                        }
                        Ok(())
                    },
                );
            }
            RowAction::Required(name, required) => {
                mods::set_required(&self.hub.profile, &name, required)?;
                self.content.data.required.insert(name, required);
            }
            RowAction::Identify(item) => self.suggest_match(item)?,
            RowAction::ResetMatch(item) => {
                let target = self.selected()?.clone();
                let copies = self
                    .content
                    .related(&item)
                    .into_iter()
                    .filter(|x| x.matched)
                    .collect::<Vec<_>>();
                self.run(
                    "Resetting Modrinth match",
                    move |_, job| {
                        Store::new(&target.root()?, target.kind).reset_matches(&copies, &job)
                    },
                    move |app, ()| {
                        app.refresh_imports(BTreeSet::from([item.file.to_lowercase()]));
                        Ok(())
                    },
                );
            }
            RowAction::Match(item) => {
                self.content.manual =
                    Some(matching::Manual::new(item, self.content.current_target().1));
            }
            RowAction::Versions(item) => {
                self.content.mode = Mode::Browse;
                self.content.locations = self.content.locations_for(&item);
                self.content.manual = None;
                self.market_versions(
                    Route::Content,
                    catalog::Hit {
                        project_id: item.project_id,
                        title: item.name,
                        ..Default::default()
                    },
                );
            }
            RowAction::Watch(item) => {
                self.content.mode = Mode::Watch;
                self.content.begin_watch(Some(item.project_id));
            }
            RowAction::Ignore(file, id, number) => {
                self.change_ignored_update(file, Some((id, number)))?;
            }
            RowAction::Unignore(file) => self.change_ignored_update(file, None)?,
        }
        Ok(())
    }

    fn propose_mod(&mut self, request: Request) -> Result<()> {
        self.propose_for(request, None)
    }
    fn propose_for(&mut self, request: Request, selected: Option<Item>) -> Result<()> {
        let instance = self.selected()?.clone();
        let placement = self.content.placement(&request);
        let jars = mods::ReviewJars::from_listing(&self.content.data.items);
        self.content.allow_incompatible = false;
        self.run(
            "Checking dependencies",
            move |hub, job| {
                request.trace(&job, "dependencies");
                let plan = Store::new(&instance.root()?, instance.kind)
                    .for_review(&jars)
                    .propose_scoped(&hub.web, &request, &job, |location, dep| {
                        placement.accepts(instance.kind, location, dep)
                    })?;
                if let Some(item) = &selected {
                    ensure!(
                        plan.groups.len() == request.target.len()
                            && plan.covers_update(item, &request),
                        "The mod list changed. Check updates again."
                    );
                }
                job.measure_max("reviewDetailsMs", || {
                    placement.review(request, plan, instance.kind, selected, &hub, &job)
                })
            },
            |app, plan| {
                app.content.show_review(plan);
                Ok(())
            },
        );
        Ok(())
    }
    fn release_selected(&mut self, mut release: Release) -> Result<()> {
        if let Some(hit) = self.content.browse_hit(&release.project) {
            release.project_title.clone_from(&hit.title);
        }
        let f = &self.content.picker.filter;
        let target = self.content.destinations();
        self.propose_mod(Request {
            release,
            mc: if f.mc.is_empty() {
                self.content.current_target().0
            } else {
                f.mc.clone()
            },
            loader: f.loader.clone(),
            target,
            optional: vec![],
        })
    }

    fn check_client_updates(&mut self, interactive: bool) -> Result<()> {
        let data = &self.content.data;
        let rt = data
            .rt
            .clone()
            .context("Connect to your host to check for compatible versions.")?;
        self.start_client_check(
            rt,
            data.remote.offered.clone(),
            Some(data.items.clone()),
            interactive,
        )?;
        self.content.updates = None;
        Ok(())
    }
    fn check_updates(&mut self) -> Result<()> {
        let instance = self.selected()?.clone();
        self.content.update_scan = None;
        self.server.pending.cancel(self.content.location);
        let list = self.content.data.items.clone();
        let (mc, loader) = self.content.current_target();
        let runtime = self.content.data.rt.clone();
        self.run(
            "Checking for updates",
            move |hub, job| {
                mods::updates_for(
                    &instance.root()?,
                    &hub.web,
                    &list,
                    &mc,
                    &loader,
                    runtime.as_ref(),
                    &job,
                )
            },
            |app, updates| {
                app.content.checked_at = Some(Instant::now());
                app.content.updates = Some(updates.offers);
                app.content.unavailable = updates.unavailable;
                app.remember_updates()
            },
        );
        Ok(())
    }
    pub(super) fn mod_availability(&mut self, id: &str, list: &[Value]) -> Result<()> {
        let Ok(item) = self.hub.find(id) else {
            return Ok(());
        };
        if self.id() == id && self.page == Page::Settings && item.kind == Kind::Server {
            self.refresh_watches()?;
        }
        if self.id() == id && self.page == Page::Mods {
            let root = item.root()?;
            self.content.data.watches = mods::watches(&root)?;
            self.content.data.history = mods::history(&root)?;
        }
        if list.is_empty() {
            self.notify("No new releases available.");
            return Ok(());
        }
        self.availability.push(list);
        #[cfg(all(windows, feature = "distribution"))]
        let message = if list.len() == 1 {
            let row = &list[0];
            format!(
                "{} · {} {} available",
                item.name,
                row["modName"].as_str().unwrap_or("Mod"),
                row["versionFound"].as_str().unwrap_or("")
            )
        } else {
            format!("{} · {} new releases available.", item.name, list.len())
        };
        #[cfg(all(windows, feature = "distribution"))]
        if !list.is_empty()
            && self.updates.enabled
            && mods::WatchOptions::read(self.settings()).windows
        {
            let profile = self.profile.root.path().to_path_buf();
            let tx = self.sender.clone();
            let toast = message.clone();
            std::thread::spawn(move || {
                if let Err(error) = super::notifications::show(&profile, &toast) {
                    let _ = tx.send(Event::Background {
                        work: "Windows notification",
                        instance: item.name,
                        result: Err(error),
                    });
                }
            });
        }
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(super) fn fixture_personal_edit(&mut self, name: &str) -> Result<()> {
        if name == "solo-pack-search-mod" {
            self.content.filter = "bridge".into();
        } else if name == "solo-pack-warning" {
            let item = self
                .content
                .data
                .items
                .first()
                .context("Missing library")?
                .clone();
            self.handle_row(RowAction::Edit(item, Edit::Delete))?;
        }
        Ok(())
    }

    pub(super) fn fixture_mods(&mut self, name: &str) -> Result<()> {
        let library_sample = matches!(
            name,
            "mods-updates"
                | "mods-update-note"
                | "mods-current"
                | "mods-unlinked"
                | "mods-empty-updates"
                | "mods-watch-empty"
                | "mods-watchlist"
                | "mods-watch-options"
                | "mods-watch-add"
                | "mods-import"
                | "mods-install"
                | "mods-dependencies"
                | "mods-conflict"
                | "mods-incompatible"
                | "mods-replace"
                | "mods-filtered"
        );
        let kind = if name.contains("shader") {
            Location::Shaders
        } else if name.contains("resource")
            || matches!(
                name,
                "client-packs-list" | "manual-packs" | "manual-versions"
            )
        {
            Location::Resources
        } else {
            Location::Mods
        };
        self.content.location = kind;
        if name.ends_with("-find") {
            self.content.mode = Mode::Browse;
        }
        if matches!(
            name,
            "manual-match"
                | "manual-pending"
                | "manual-select"
                | "manual-confirm"
                | "manual-none"
                | "auto-match"
        ) || library_sample && !matches!(name, "mods-empty-updates" | "mods-watch-empty")
            || matches!(
                name,
                "mods-installed"
                    | "mods-selected"
                    | "mods-collapsed"
                    | "mods-managed"
                    | "mods-issues"
                    | "mods-valid"
                    | "mods-one-issue"
            )
        {
            let root = self.root()?;
            for (dir, file) in [
                ("client/mods", "fixture"),
                ("client/mods", "stone"),
                ("mods", "stone"),
                ("mods_unassigned", "unknown"),
                ("mods", "other"),
            ] {
                std::fs::write(root.dir(dir)?.child(&format!("{file}.jar"))?, b"synthetic")?;
            }
            self.content.drop_closed = name != "mods-installed";
        }
        if matches!(name, "mods-duplicates" | "mods-duplicates-confirm") {
            let shared = self.root()?.dir("client")?;
            mods::fixtures::duplicate_fixture(&shared, "widget-before.jar", "1.0.0")?;
            mods::fixtures::duplicate_fixture(&shared, "widget-after.jar", "2.0.0")?;
        }
        self.go(Page::Mods);
        let now = Instant::now();
        while self.busy() && now.elapsed() < Duration::from_secs(6) {
            self.dispatch();
            std::thread::sleep(Duration::from_millis(5));
        }
        ensure!(
            self.content.checked,
            "Listing did not load: {:?}",
            self.notice
        );
        if name == "mods-installed" {
            self.content.drop_closed = false;
        }
        if name == "mods-duplicates-confirm" {
            let row = self
                .content
                .rows()
                .iter()
                .find(|row| self.content.data.items[row.index].file == "widget-after.jar")
                .context("Expected duplicate fixture")?;
            self.handle_row(self.content.data.copy_choice(row))?;
        }
        if library_sample
            || matches!(
                name,
                "mods-collapsed"
                    | "mods-managed"
                    | "mods-installed"
                    | "mods-selected"
                    | "mods-valid"
                    | "mods-issues"
                    | "mods-one-issue"
            )
        {
            self.content.fixture_tools(name)?;
        }
        if name == "mods-managed" {
            self.content.data.managed = true;
            self.content.data.coverage = super::packs::coverage::Coverage::sample("other.jar");
        }
        if matches!(name, "mods-searching" | "mods-rate-limit") {
            self.content.mode = Mode::Browse;
            if name == "mods-rate-limit" {
                self.content.picker.error = Some("HTTP 429".into());
                self.content.picker.rate_limit = Some((Instant::now(), Duration::ZERO));
            } else {
                self.task = Some(Task {
                    label: market::SEARCH.into(),
                    job: Job::default(),
                    started: Instant::now(),
                });
            }
        }
        if matches!(name, "mods-results" | "mods-versions" | "mods-groups") {
            self.content.mode = Mode::Browse;
            let picker = &mut self.content.picker;
            let hits = ["Blue Skies", "Modern Blocks", "Moving Clouds"]
                .into_iter()
                .enumerate()
                .map(|(i, name)| catalog::Hit {
                    project_id: format!("abcdefg{i}"),
                    title: name.into(),
                    author: "Example".into(),
                    downloads: 12500,
                    description: "Adds a selection of new features and improvements for Minecraft."
                        .into(),
                    client_side: if i == 1 { "unsupported" } else { "required" }.into(),
                    server_side: if i == 2 { "unsupported" } else { "required" }.into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            picker.filter.search = "Sky".into();
            if name != "mods-results" {
                picker.project = Some((
                    hits[0].clone(),
                    vec![catalog::Release {
                        id: "v1234567".into(),
                        project: "abcdefg0".into(),
                        name: "Blue Skies 1.2.0".into(),
                        number: "1.2.0".into(),
                        downloads: 9300,
                        mc: vec!["1.21.1".into()],
                        ..Default::default()
                    }],
                ));
                if name == "mods-groups" {
                    self.content.groups.insert("1.21.1".into());
                }
            }
            picker.result = Some(catalog::Page {
                hits,
                total_hits: 109,
            });
        }
        if matches!(
            name,
            "client-list" | "client-missing" | "client-mixed" | "client-packs-list"
        ) {
            client::fixture(&mut self.content.data, name);
        }
        if matches!(
            name,
            "manual-match"
                | "manual-pending"
                | "manual-select"
                | "manual-confirm"
                | "manual-none"
                | "auto-match"
        ) {
            matching::fixture(&mut self.content, name);
        } else if name.starts_with("manual-") {
            client::fixture_manual(&mut self.content, name);
        }
        if matches!(name, "mods-valid" | "mods-issues" | "mods-one-issue") {
            self.content.inspection = Some(mods::dependencies::Report::sample(name)?);
        }
        if name == "mods-selected" {
            self.content.selected = self.content.rows().iter().map(|r| r.key.clone()).collect();
        }
        Ok(())
    }
}

#[cfg(test)]
impl Content {
    pub(super) fn fixture_paired(&mut self, name: &str) -> Result<()> {
        self.checked = true;
        self.pack_tab = name == "match-ready";
        self.location = match name {
            "paired-shaders" => Location::Shaders,
            "paired-resources" => Location::Resources,
            _ => Location::Mods,
        };
        self.data.managed = true;
        self.data.rt = Some(Runtime::new("1.21.1", "fabric", "0.16.0")?);
        self.reset_picker(false, true);
        if name == "paired-browse" {
            self.mode = Mode::Browse;
        }
        let names = match self.location {
            Location::Shaders => ["Aurora", "Dusk", "Highlands"],
            Location::Resources => ["Alpine", "Rivers", "Tree lines"],
            _ => ["Core Library", "Landscape", "World Tools"],
        };
        let mut titles = names.to_vec();
        if name == "paired-extra" {
            titles.extend(["Camera Tools", "Map Notes"]);
        }
        self.data.items = titles
            .into_iter()
            .enumerate()
            .map(|(i, title)| Item {
                installation: Default::default(),
                matched: false,
                location: self.location,
                file: format!(
                    "{}-1.2.{}.{}",
                    title.replace(' ', "-"),
                    i,
                    self.location.extension()
                ),
                sha256: format!("{i:064x}"),
                enabled: true,
                name: title.into(),
                version: format!("1.2.{i}"),
                project_id: String::new(),
                version_id: String::new(),
                info: Default::default(),
                managed: i < names.len(),
                bytes: 55000,
            })
            .collect();
        self.data.index.take();
        Ok(())
    }

    fn fixture_tools(&mut self, name: &str) -> Result<()> {
        if name.starts_with("mods-watch") {
            self.mode = Mode::Watch;
        }
        if name == "mods-empty-updates" {
            self.mode = Mode::Updates;
        }
        if name == "mods-filtered" {
            self.filter = "Willow".into();
        }
        if name == "mods-unlinked" {
            self.mode = Mode::Updates;
            return Ok(());
        }
        self.data.index.take();
        let Some(first) = self.data.items.first_mut() else {
            return Ok(());
        };
        first.project_id = "blue1234".into();
        first.version_id = "Version1".into();
        first.name = "Blue Skies".into();
        first.version = "1.1.0".into();
        let item = first.clone();
        let release = catalog::Release {
            project: item.project_id.clone(),
            id: "Version2".into(),
            name: "Blue Skies 1.2.0".into(),
            number: "1.2.0".into(),
            kind: "mod".into(),
            file: "Blue-Skies-1.2.0.jar".into(),
            mc: vec![if name == "mods-incompatible" {
                "1.16.5".to_owned()
            } else {
                "1.21.1".to_owned()
            }],
            loaders: vec!["fabric".into()],
            changelog: "Adds soft clouds and fixes the night sky on multiplayer servers.".into(),
            artifact: crate::net::Artifact {
                size: Some(3521040),
                ..Default::default()
            },
            ..Default::default()
        };
        match name {
            "mods-updates" | "mods-update-note" | "mods-current" => {
                self.mode = Mode::Updates;
                if name == "mods-update-note" {
                    self.changelog = Some(release.id.clone());
                }
                self.updates = Some(if name == "mods-current" {
                    vec![]
                } else {
                    vec![(item, release)]
                });
            }
            "mods-watchlist" | "mods-watch-options" | "mods-watch-add" => {
                self.data.watches.push(Watch::new(
                    "blue1234",
                    "Blue Skies",
                    "1.22",
                    "fabric",
                    "0.16.12",
                )?);
                self.data.history.push(serde_json::json!({"modName":"Stone Tools","foundAt":"2026-12-18T11:25:00Z","versionFound":"1.2"}));
                self.watch_picker = name == "mods-watch-add";
                if self.watch_picker {
                    self.watch_project = Some(item.project_id);
                    self.target_mc = "1.21.1".into();
                    self.target_loader = "fabric".into();
                    self.target_version = "0.16.10".into();
                }
                self.show_history = name == "mods-watchlist";
                self.watch_options =
                    (name == "mods-watch-options").then(mods::WatchOptions::default);
            }
            "mods-import" => {
                self.imports = vec!["Silver-Oak.jar".into(), "Map-Tools.jar".into()];
            }
            "mods-install" | "mods-dependencies" | "mods-conflict" | "mods-incompatible"
            | "mods-replace" => {
                let mut files = vec![release.clone()];
                let mut plan = Proposal::default();
                if name == "mods-dependencies" {
                    files.push(catalog::Release {
                        project: "library1".into(),
                        id: "Library2".into(),
                        number: "2.0".into(),
                        file: "Cloud-Library-2.0.jar".into(),
                        ..release.clone()
                    });
                    plan.optional.push(catalog::Dependency {
                        file_name: Some("Cloud-Textures.jar".into()),
                        project_id: Some("cloud123".into()),
                        ..Default::default()
                    });
                }
                if name == "mods-conflict" {
                    plan.conflicts
                        .push("Disable Cloud Shader 1.0 before installing Blue Skies.".into());
                }
                let selected = (name == "mods-replace").then_some(item);
                plan.groups.push(mods::Group {
                    location: Location::Shared,
                    files,
                    replace: selected.clone(),
                });
                let request = Request {
                    release,
                    mc: "1.21.1".into(),
                    loader: "fabric".into(),
                    target: vec![Location::Shared],
                    optional: vec![],
                };
                let guide = if name == "mods-dependencies" {
                    review::Guide::sample(&plan, &request)
                } else {
                    Default::default()
                };
                self.proposal = Some(InstallReview {
                    copies: Default::default(),
                    request,
                    guide,
                    plan,
                    selected,
                });
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
impl Content {
    pub(super) fn fixture_imported_mods(&mut self, name: &str) {
        let data = &mut self.data;
        data.index.take();
        if name == "mods-folded" {
            let sample = data.items[0].clone();
            data.items = [
                ("Architectury", "20.2.21+fabric", Location::Mods, true),
                ("Balm", "26.1.2.16+fabric-26.1.2", Location::Mods, true),
                ("BlueMap", "5.30-fabric", Location::Mods, true),
                ("Litematica", "0.27.15", Location::Shared, false),
            ]
            .into_iter()
            .map(|(title, version, location, enabled)| Item {
                name: title.into(),
                file: format!("{title}-{version}.jar"),
                version: version.into(),
                location,
                enabled,
                ..sample.clone()
            })
            .collect();
            self.updates = Some(Vec::new());
            self.library.folded[1] = true;
            return;
        }
        if name == "mods-separated" {
            data.items.truncate(3);
            for (i, item) in data.items.iter_mut().enumerate() {
                item.name = ["Alpine", "Ember", "Willow"][i].into();
                item.file = format!("{}.jar", item.name);
                item.enabled = i != 0;
            }
            return;
        }
        data.items.truncate(2);
        let mut files = std::mem::take(&mut data.remote.offered);
        files.truncate(2);
        for (i, item) in data.items.iter_mut().enumerate() {
            item.managed = false;
            item.sha256 = format!("{i:064x}");
            files[i]["sha256"] = item.sha256.clone().into();
        }
        if name == "client-imported-extra" {
            self.collapsed[0] = true;
            for (title, enabled) in [("Alpine", false), ("Willow", true)] {
                data.items.push(Item {
                    file: format!("{title}.jar"),
                    name: title.into(),
                    enabled,
                    ..data.items[0].clone()
                });
            }
        }
        data.remote = client::Table::new(files, &data.items, &Changes::default());
    }

    /// Simulate a completed catalog check with offers for alternating rows.
    pub(super) fn fixture_alternating_updates(&mut self) {
        self.updates = Some(
            self.data
                .index()
                .rows
                .iter()
                .skip(1)
                .step_by(2)
                .map(|r| (self.data.items[r.index].clone(), Release::default()))
                .collect(),
        );
    }

    pub(super) fn fixture_shared_import(&mut self) {
        self.destination = 2;
    }
}
