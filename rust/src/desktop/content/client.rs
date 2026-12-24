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
    groups: [Group; 2],
    restore: BTreeSet<String>,
}

impl Table {
    pub(super) fn new(offered: Vec<Value>, items: &[Item], changes: &Changes) -> Self {
        let mut groups: [Group; 2] = Default::default();
        let by_name = items
            .iter()
            .map(|v| (v.file.to_lowercase(), v))
            .collect::<BTreeMap<_, _>>();
        let mut seen = BTreeSet::new();
        let changed = changes
            .changed
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let dependencies = changes.keep.iter().collect::<BTreeSet<_>>();
        for data in &offered {
            let Some(name) = data["fileName"].as_str() else {
                continue;
            };
            let key = name.to_lowercase();
            let local = by_name.get(&key);
            let optional = data["required"] == false || key.ends_with(".zip");
            seen.insert(key);
            let group = &mut groups[usize::from(optional)];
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
            let restore = changes.restore.contains(name);
            if matches!(state, State::Update | State::Missing) {
                if restore {
                    group.local += 1;
                } else if !friend::has_catalog_ids(data) {
                    group.server_only += 1;
                }
            }
            let title = data["name"]
                .as_str()
                .filter(|s| !s.is_empty())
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
                catalog: friend::has_catalog_ids(data),
                restore,
                dependency: None,
            });
        }
        for item in items
            .iter()
            .filter(|v| v.managed && !seen.contains(&v.file.to_lowercase()))
        {
            let dependency = dependencies
                .contains(&item.file)
                .then(|| "Required as a dependency".into());
            groups[0].items.push(EntryRow {
                file: item.file.clone(),
                title: item.name.clone(),
                version: item.version.clone(),
                state: if dependency.is_some() {
                    State::Needed
                } else {
                    State::Withdrawn
                },
                owned: true,
                catalog: false,
                restore: false,
                dependency,
            });
        }
        Self {
            offered,
            groups,
            restore: changes.restore.clone(),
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
    Switch,
    Retry,
    Apply(SharedAction, Vec<String>),
}

impl Desktop {
    fn transfer_content(&mut self, request: Transfer) -> Result<()> {
        let session = self.friend.host()?;
        let root = self.root()?;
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

    pub(super) fn client_installed(&mut self, ui: &mut Ui, writable: bool) -> Result<()> {
        let location = self.content.location;
        if self.standalone() {
            if location == Location::Shaders {
                let info = row(ui, 38.);
                truncate(
                    ui,
                    info,
                    "Shader packs need a compatible shader mod. Install one from the Mods tab.",
                    regular(15.),
                    LIGHT,
                    egui::Align::Min,
                );
            }
            if self.content.data.items.is_empty() {
                let (browse, files) = empty_library(ui, location, writable);
                if browse {
                    self.content.select_mode(Mode::Browse);
                }
                if files {
                    self.import_picker();
                }
            } else {
                self.local_table(ui, writable)?;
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
