use super::*;

fn line(ui: &mut Ui, h: f32) -> Rect {
    let r = row(ui, h);
    surface(ui, r, 0, PANEL, Stroke::NONE);
    rule(ui, r.left() + 1., r.bottom() - 1., r.width() - 2., BORDER);
    r
}
fn toggle(ui: &mut Ui, r: Rect, collapsed: &mut bool) {
    if ActionStyle::Secondary.button(
        ui,
        r,
        None,
        if *collapsed { "Show list" } else { "Hide list" },
        true,
        14.,
    ) {
        *collapsed = !*collapsed;
    }
}
mod shared_table;
use management::{SharedAction, SharedRequest};

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Installed,
    Missing,
    Disabled,
    Update,
    Withdrawn,
    Needed,
    Previous,
}

struct EntryRow {
    file: String,
    title: String,
    version: String,
    state: State,
    owned: bool,
    catalog: bool,
    restore: bool,
    dependency: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Required,
    Optional,
    Unshared,
}

#[derive(Default)]
struct Group {
    items: Vec<EntryRow>,
    missing: usize,
    updates: usize,
    requests: Vec<String>,
    server_only: usize,
    local: usize,
}
#[derive(Default)]
pub(super) struct Table {
    pub(super) offered: Vec<Value>,
    groups: [Group; 3],
    repairs: Option<Changes>,
    restore: BTreeSet<String>,
    // Local files that already appear under Required. A matching import
    // remains under the user's control, even when hidden from My Mods.
    required_local: BTreeSet<usize>,
}

impl Table {
    pub(super) fn new(offered: Vec<Value>, items: &[Item], changes: &Changes) -> Self {
        let mut groups: [Group; 3] = Default::default();
        let mut by_name = BTreeMap::new();
        let mut required_local = BTreeSet::new();
        for (i, item) in items.iter().enumerate() {
            let key = item.file.to_lowercase();
            if item.enabled || !by_name.contains_key(&key) {
                by_name.insert(key, i);
            }
        }
        let mut seen = BTreeSet::new();
        let changed = changes
            .changed
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let dependencies = changes.keep.iter().collect::<BTreeSet<_>>();
        let previous = changes.previous.iter().collect::<BTreeSet<_>>();
        for data in &offered {
            let Some(name) = data["fileName"].as_str() else {
                continue;
            };
            let key = name.to_lowercase();
            let index = by_name.get(&key).copied();
            let local = index.map(|i| &items[i]);
            let is_mod = key.ends_with(".jar");
            let optional = !management::required_download(data, is_mod);
            seen.insert(key);
            let section = if optional {
                Section::Optional
            } else {
                Section::Required
            };
            let group = &mut groups[section as usize];
            let state = match local {
                Some(item) if !item.enabled && optional => State::Disabled,
                Some(item) if !item.enabled || changed.contains(name) => {
                    group.updates += 1;
                    group.requests.push(name.into());
                    State::Update
                }
                None => {
                    group.missing += 1;
                    group.requests.push(name.into());
                    State::Missing
                }
                _ => State::Installed,
            };
            let same_jar = index.filter(|&i| {
                items[i].location == Location::Mods
                    && data["sha256"].as_str().is_some_and(|sha| {
                        sha.len() == 64 && sha.eq_ignore_ascii_case(&items[i].sha256)
                    })
            });
            if !optional
                && state == State::Installed
                && let Some(i) = same_jar
                && !items[i].managed
            {
                required_local.insert(i);
            }
            let catalog = friend::has_catalog_ids(data);
            let restore = changes.restore.contains(name);
            if matches!(state, State::Update | State::Missing) {
                if restore {
                    group.local += 1;
                } else if !catalog {
                    group.server_only += 1;
                }
            }
            // Older hosts sent the catalog's release label as the title.
            // Reuse local metadata only when the host advertises those exact bytes.
            let advertised = if is_mod {
                data["name"].as_str().filter(|s| !s.is_empty())
            } else {
                mods::version::asset_name(data, name)
            };
            let title = same_jar
                .filter(|_| {
                    catalog || advertised.is_none() || data["name"] == data["versionNumber"]
                })
                .and_then(|i| mods::mod_title(&items[i].info))
                .or(advertised)
                .unwrap_or(name)
                .to_owned();
            let version = crate::mods::version::recorded(data)
                .or_else(|| {
                    local
                        .filter(|_| state == State::Installed)
                        .map(|item| item.version.as_str())
                        .filter(|v| !v.is_empty())
                })
                .unwrap_or("—")
                .to_owned();
            group.items.push(EntryRow {
                file: name.into(),
                title,
                version,
                state,
                owned: local.is_some_and(|v| v.managed),
                catalog,
                restore,
                dependency: None,
            });
        }
        for item in items.iter().filter(|v| {
            v.managed
                && (v.enabled || v.location == Location::Mods)
                && !seen.contains(&v.file.to_lowercase())
                && !changes.replaced.contains_key(&v.file)
        }) {
            let dependency = dependencies
                .contains(&item.file)
                .then(|| "Required as a dependency".into());
            groups[Section::Unshared as usize].items.push(EntryRow {
                file: item.file.clone(),
                title: item.name.clone(),
                version: item.version.clone(),
                state: if !item.enabled {
                    State::Disabled
                } else if dependency.is_some() {
                    State::Needed
                } else if previous.contains(&item.file) {
                    State::Previous
                } else {
                    State::Withdrawn
                },
                owned: true,
                catalog: false,
                restore: false,
                dependency,
            });
        }
        for group in &mut groups {
            group.items.sort_by_cached_key(|v| {
                let name = if v.file.ends_with(".zip") {
                    &v.file
                } else {
                    &v.title
                };
                (v.state == State::Disabled, name.to_lowercase())
            });
        }
        Self {
            offered,
            groups,
            restore: changes.restore.clone(),
            repairs: (changes.repairs() > 0).then(|| changes.clone()),
            required_local,
        }
    }
}

#[derive(Clone)]
pub(super) struct Transfer {
    action: SharedAction,
    names: Vec<String>,
    source: Source,
    files: friend::Files,
    approved: bool,
    location: Location,
    offered: Vec<Value>,
}

enum Event {
    Refresh,
    Repair,
    Switch,
    Retry,
    Apply(SharedAction, Vec<String>),
}

impl Desktop {
    fn transfer_content(&mut self, request: Transfer) -> Result<()> {
        let session = self.friend.host()?;
        let instance = self.selected()?.clone();
        let downloads = matches!(
            request.action,
            SharedAction::Download | SharedAction::DownloadOrUpdate | SharedAction::Update
        );
        self.content.fallback = None;
        let files = request.files;
        if downloads {
            self.friend.require_allowed(request.source, files)?;
            if files.needs_consent(request.source) && !request.approved {
                self.offer_server_copy(files, move |app| {
                    app.transfer_content(Transfer {
                        approved: true,
                        ..request
                    })
                });
                return Ok(());
            }
        }
        self.run_download(
            if downloads {
                "Downloading client files"
            } else {
                "Updating client files"
            },
            move |hub, job| {
                let root = instance.root()?;
                let result = session.apply_selection(
                    &root,
                    SharedRequest {
                        kind: request.location.folder(),
                        action: request.action,
                        names: &request.names,
                        offered: &request.offered,
                    },
                    friend::request_source(request.source, request.approved, &hub.web),
                    None,
                    &job,
                );
                match result {
                    Ok(_) => Ok(Ok(control::Client::load(&root)?)),
                    Err(e) => {
                        job.check()?;
                        Ok(Err((e, request)))
                    }
                }
            },
            move |app, result| match result {
                Ok(config) => {
                    app.friend.set_config(config);
                    app.refresh_content();
                    Ok(())
                }
                Err((e, mut request)) => {
                    if downloads
                        && let Some(source) =
                            friend::alternative(&e, files.direct > 0, app.friend.direct_allowed())
                    {
                        request.approved = false;
                        request.source = source;
                        app.content.fallback = Some(request);
                    }
                    Err(e)
                }
            },
        );
        Ok(())
    }

    fn client_action(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Switch => self.switch_source()?,
            Event::Repair => {
                let changes = self
                    .content
                    .data
                    .remote
                    .repairs
                    .clone()
                    .context("Refresh the client files first.")?;
                let target = self.selected()?.clone();
                let mut body = "The current server files are installed. Older copies will be saved outside the mods folder.\n".to_owned();
                for (name, pair) in changes.replaced.iter().filter(|(_, pair)| pair.installed) {
                    body.push_str(&format!("\n{name} → {}", pair.current));
                }
                self.confirm(
                    crate::desktop::Confirmation::Standard,
                    "Repair duplicate mods",
                    body,
                    "Repair mods",
                    move |app| {
                        ensure!(
                            app.id() == target.id
                                && app.content.data.remote.repairs.as_ref() == Some(&changes),
                            "Refresh the client files first."
                        );
                        app.run(
                            "Repairing mods",
                            move |_, job| {
                                crate::management::repair_copies(&target.root()?, &changes, &job)
                            },
                            |app, _| {
                                app.reset_client_checks();
                                app.refresh_content();
                                app.notify("Current server mods kept. Older copies saved.");
                                Ok(())
                            },
                        );
                        Ok(())
                    },
                );
            }
            Event::Refresh => {
                self.refresh_content();
            }
            Event::Retry => {
                if let Some(request) = self.content.fallback.take() {
                    self.transfer_content(request)?;
                }
            }
            Event::Apply(action, names) => {
                let table = &self.content.data.remote;
                let request = Transfer {
                    files: friend::Files::selected(
                        &table.offered,
                        names.iter().filter(|name| !table.restore.contains(*name)),
                    ),
                    approved: false,
                    action,
                    names,
                    location: self.content.location,
                    offered: self.content.data.remote.offered.clone(),
                    source: self.friend.source(),
                };
                if action == SharedAction::Remove {
                    self.confirm(
                        crate::desktop::Confirmation::Destructive,
                        "Remove file",
                        format!("Remove {}?", request.names[0]),
                        "Remove",
                        move |app| app.transfer_content(request),
                    );
                } else {
                    self.transfer_content(request)?;
                }
            }
        }
        Ok(())
    }

    fn pack_contents(&mut self, ui: &mut Ui, count: usize) {
        let r = row(ui, 50.);
        let response = hit(ui, r, "Included in modpack", true);
        surface(
            ui,
            r,
            10,
            if response.hovered() { BUTTON } else { PANEL },
            Stroke::NONE,
        );
        glyph(
            ui,
            r.left_center() + vec2(25., 0.),
            Icon::LockKeyhole,
            17.,
            LIGHT,
        );
        let label = left(
            ui,
            r.left_center() + vec2(45., 0.),
            "Included in modpack",
            medium(16.),
            WHITE,
        );
        left(
            ui,
            label.right_center() + vec2(12., 0.),
            count.to_string(),
            regular(15.),
            DIM,
        );
        glyph(
            ui,
            r.right_center() - vec2(25., 0.),
            if self.content.show_pack_files {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            17.,
            LIGHT,
        );
        focus(ui, &response);
        if response.clicked() {
            self.content.show_pack_files ^= true;
            if self.content.show_pack_files {
                ui.scroll_to_rect(r, Some(Align::Min));
            }
        }
        if !self.content.show_pack_files {
            return;
        }
        row(ui, 8.);
        let field = row(ui, 38.);
        Entry {
            px: 15.,
            ..Default::default()
        }
        .search(
            ui,
            field,
            &mut self.content.pack_filter,
            "Search pack files",
        );
        row(ui, 6.);
        let data = &self.content.data;
        let mut files = data.index().matching(&self.content.pack_filter);
        files.retain(|row| data.items[row.index].managed);
        if files.is_empty() {
            let r = row(ui, 42.);
            mid(ui, r.center(), "No matching files", regular(15.), DIM);
        } else {
            // The outer page also scrolls. Reserve five complete rows here
            // even when the list starts below the fold, then shrink short lists.
            const ROW_HEIGHT: f32 = 42.;
            egui::ScrollArea::vertical()
                .id_salt(("pack-files", self.content.location))
                .min_scrolled_height(5. * ROW_HEIGHT)
                .max_height(5. * ROW_HEIGHT)
                .auto_shrink([false, true])
                .show_rows(ui, ROW_HEIGHT, files.len(), |ui, range| {
                    for i in range {
                        let item = &data.items[files[i].index];
                        let r = line(ui, ROW_HEIGHT).shrink2(vec2(15., 0.));
                        let label = if item.enabled {
                            &item.version
                        } else {
                            "Disabled"
                        };
                        let version = if label.is_empty() {
                            0.
                        } else {
                            r.width().min(540.) * 0.33
                        };
                        truncate(
                            ui,
                            at(r.left(), r.top(), r.width() - version, r.height()),
                            &item.name,
                            medium(15.),
                            WHITE,
                            Align::Min,
                        );
                        if version > 0. {
                            truncate(
                                ui,
                                at(r.right() - version + 8., r.top(), version - 8., r.height()),
                                label,
                                regular(14.),
                                MUTED,
                                Align::Max,
                            );
                        }
                        ui.interact(r, ui.id().with(("file", i)), egui::Sense::hover())
                            .on_hover_text(&item.file);
                    }
                });
        }
    }

    pub(super) fn client_installed(&mut self, ui: &mut Ui, writable: bool) -> Result<()> {
        let location = self.content.location;
        if self.standalone() || self.friend.managed {
            if location == Location::Shaders {
                let info = row(ui, 38.);
                truncate(
                    ui,
                    info,
                    if self.friend.managed {
                        "Shader packs need a compatible shader mod."
                    } else {
                        "Shader packs need a compatible shader mod. Install one from the Mods tab."
                    },
                    regular(15.),
                    LIGHT,
                    egui::Align::Min,
                );
            }
            let included = self
                .content
                .data
                .items
                .iter()
                .filter(|item| item.managed)
                .count();
            if included == self.content.data.items.len() {
                let (browse, files) = empty_library(ui, location, writable, self.friend.managed);
                if browse {
                    self.content.select_mode(Mode::Browse);
                }
                if files {
                    self.import_picker();
                }
            } else {
                self.local_table(ui, writable)?;
            }
            if self.friend.managed && included > 0 {
                row(ui, 14.);
                self.pack_contents(ui, included);
            }
            return Ok(());
        }
        let mods = location == Location::Mods;
        let enabled = !self.busy();
        let data = &self.content.data;
        let connected = self.friend.session.is_some();
        let direct = self.friend.direct_allowed();
        let retry = self
            .content
            .fallback
            .as_ref()
            .map(|r| r.source)
            .filter(|s| direct || *s == Source::Modrinth);
        let controls = shared_table::Controls {
            connected,
            enabled,
            writable: writable && data.unavailable.is_none(),
            location,
            retry,
            last: &self.content.last_sync,
            managed: data.managed,
            source: self.friend.source(),
            direct,
        };
        if mods
            && !connected
            && self
                .task
                .as_ref()
                .is_some_and(|t| t.label == "Reading installed content")
        {
            shared_table::connection_message(ui, true, enabled);
            return Ok(());
        }
        if let Some(event) = data.remote.show(
            ui,
            controls,
            &mut self.content.collapsed,
            &mut self.content.shared_views,
            data.unavailable.as_deref(),
        ) {
            self.client_action(event)?;
            return Ok(());
        }
        if mods && !connected && data.items.is_empty() {
            return Ok(());
        }
        self.local_table(ui, writable)?;
        row(ui, 16.);
        if writable && drop_zone(ui, false, location, &mut self.content.drop_closed, writable) {
            self.import_picker();
        }
        Ok(())
    }
}

#[cfg(test)]
impl Content {
    pub(in crate::desktop) fn fixture_server_retry(&mut self, name: &str) {
        self.fallback = Some(Transfer {
            action: SharedAction::Download,
            names: vec![name.to_owned()],
            source: Source::Server,
            files: friend::Files {
                catalog: 1,
                direct: 0,
            },
            approved: false,
            location: self.location,
            offered: self.data.remote.offered.clone(),
        });
    }
}

#[cfg(test)]
pub(super) fn fixture(data: &mut Listing, name: &str) {
    let names = if name == "client-packs-list" {
        vec!["Light Pack", "World Lights"]
    } else {
        vec!["Core Library", "Example Mod", "Optional Utilities"]
    };
    let mut offered = vec![];
    let mut changes = Changes::default();
    for (i, title) in names.into_iter().enumerate() {
        let file = if name == "client-packs-list" {
            title.replace(' ', "-") + ".zip"
        } else {
            title.replace(' ', "-") + "-1.2.jar"
        };
        offered.push(
            serde_json::json!({"fileName":file,"name":title,"versionNumber":"1.2","required":i<2}),
        );
        if name == "client-mixed" && i != 1 {
            offered[i]["projectId"] = "example1".into();
            offered[i]["versionId"] = "version1".into();
        }
        if name == "client-list" {
            data.items.push(Item {
                installation: Default::default(),
                matched: false,
                location: Location::Mods,
                file,
                sha256: String::new(),
                enabled: true,
                name: title.into(),
                version: "1.2".into(),
                project_id: String::new(),
                version_id: String::new(),
                info: Default::default(),
                managed: true,
                bytes: 55000,
            });
        } else {
            changes.missing.push(file);
        }
    }
    data.remote = Table::new(offered, &data.items, &changes);
}

#[cfg(test)]
pub(super) fn fixture_manual(content: &mut Content, name: &str) {
    let rows = if name == "manual-mods" {
        [
            ("Blue Skies", "Blue-Skies.jar", "1.2"),
            ("Iron Tools", "Iron-Tools.jar", "1.0"),
        ]
    } else {
        [
            ("Local Blue", "Local Blue.zip", "2.1"),
            ("My Pack", "My Pack.zip", ""),
        ]
    };
    for (i, (title, file, version)) in rows.into_iter().enumerate() {
        content.data.items.push(Item {
            installation: Default::default(),
            matched: false,
            location: content.location,
            file: file.into(),
            sha256: String::new(),
            enabled: i == 0 || name != "manual-mods",
            name: title.into(),
            version: version.into(),
            project_id: if i == 0 { "a1111111" } else { "" }.into(),
            version_id: String::new(),
            info: Default::default(),
            managed: false,
            bytes: 55_000,
        });
    }
    if name == "manual-versions" {
        content.expanded.insert("Local Blue.zip".into());
        content.local_versions.insert(
            "a1111111".into(),
            ["2.1", "2.0"]
                .into_iter()
                .map(|s| Release {
                    number: s.into(),
                    ..Default::default()
                })
                .collect(),
        );
    }
}

#[test]
fn local_and_required_rows_overlap_only_for_identical_enabled_unmanaged_mods() {
    let mut data = Listing::default();
    fixture(&mut data, "client-list");
    let mut offered = std::mem::take(&mut data.remote.offered);
    let hash = "ab".repeat(32);
    for (v, item) in offered.iter_mut().zip(&mut data.items) {
        v["sha256"] = hash.to_uppercase().into();
        item.managed = false;
        item.sha256 = hash.clone();
    }
    let overlap = |data: &Listing| {
        Table::new(offered.clone(), &data.items, &Changes::default()).required_local
    };
    assert_eq!(overlap(&data), BTreeSet::from([0, 1]));
    data.items[0].managed = true;
    data.items[1].enabled = false;
    assert!(overlap(&data).is_empty());
    data.items[1].enabled = true;
    data.items[1].sha256 = "ca".repeat(32);
    assert!(overlap(&data).is_empty());
    data.items[1].sha256 = hash;
    let mut disabled = data.items[1].clone();
    disabled.enabled = false;
    data.items.push(disabled);
    assert_eq!(overlap(&data), BTreeSet::from([1]));
    let mut changes = Changes::default();
    changes.changed.push(data.items[1].file.clone());
    assert!(
        Table::new(offered, &data.items, &changes)
            .required_local
            .is_empty()
    );
}

#[test]
fn shared_titles_recover_from_an_older_host_only_for_the_same_jar() {
    let mut data = Listing::default();
    fixture(&mut data, "client-list");
    let mut offered = data.remote.offered;
    for (i, (item, row)) in data.items.iter_mut().zip(&mut offered).enumerate() {
        item.sha256 = format!("{i:064x}");
        item.info.name = item.name.clone();
        row["sha256"] = item.sha256.to_uppercase().into();
        row["name"] = "[Fabric] v1.2".into();
        row["projectId"] = "example1".into();
        row["versionId"] = "version1".into();
    }
    offered[1]["sha256"] = "ca".repeat(32).into();
    offered[1]["name"] = "New host title".into();
    offered[2]["name"] = "1.2".into();
    data.items[2].enabled = false;
    let table = Table::new(offered, &data.items, &Changes::default());
    assert_eq!(table.groups[0].items[0].title, "Core Library");
    assert_eq!(table.groups[0].items[1].title, "New host title");
    assert_eq!(table.groups[1].items[0].title, "Optional Utilities");
    assert!(table.groups[1].items[0].state == State::Disabled);
}

#[test]
fn pack_titles_from_an_older_host_separate_the_release_from_the_name() {
    let offer = serde_json::json!({"fileName":"Alpine 32x - Release 14.zip","name":"Alpine 32x - Release 11",
        "versionNumber":"Release-14-Frost","projectId":"example1","versionId":"version1","required":true});
    let table = Table::new(vec![offer], &[], &Changes::default());
    assert_eq!(table.groups[0].items[0].title, "Alpine 32x");
    assert_eq!(table.groups[0].items[0].version, "Release-14-Frost");
}

#[test]
fn shared_version_only_falls_back_to_a_matching_installed_copy() {
    let mut data = Listing::default();
    fixture(&mut data, "client-list");
    let mut offered = data.remote.offered;
    for row in &mut offered {
        row["versionNumber"] = "${file.jarVersion}".into();
    }
    let mut changes = Changes::default();
    changes.changed.push(data.items[1].file.clone());
    data.items.pop();
    let table = Table::new(offered, &data.items, &changes);
    assert_eq!(table.groups[0].items[0].version, "1.2");
    assert_eq!(table.groups[0].items[1].version, "—");
    assert_eq!(table.groups[1].items[0].version, "—");
}
