use super::*;
use crate::{
    control, install,
    players::List,
    process::{Process, State},
    profile::Server,
    properties::Properties,
    schedule::Schedule,
    storage::fingerprint,
};
use serde_json::Value;
mod available;
mod console;
mod dashboard;
mod invites;
mod players;
mod settings;
pub(super) use available::{Catalog, VersionChoices};

struct InviteState {
    checked: Instant,
    port: u16,
    exists: bool,
    link: Option<String>,
}

#[derive(Default)]
pub(super) struct ServerView {
    pub config: Server,
    pub pending: content::Pending,
    pub managed: bool,
    pub pack_watch: Option<crate::packs::notices::Watch>,
    pack_label: Option<String>,
    props: Properties,
    stamp: Option<String>,
    dashboard_dirty: bool,
    pub tools_tab: usize,
    invite: Option<InviteState>,
    copied: Option<Instant>,
    maintenance: bool,
    version_notice: Option<String>,
    manual_check: Option<available::Key>,
    issues: Vec<String>,
    pub invite_settings: bool,
    accepted: bool,
    accept: bool,
    eula_stamp: Option<String>,
    java: Option<(u8, Option<std::path::PathBuf>)>,
    command: String,
    console: console::Console,
    host: String,
    drafts: [String; 4],
    lists_checked: Option<Instant>,
    lists: Vec<(List, Vec<Value>)>,
    property_filter: String,
    editor: settings::Editor,
    versions: settings::Versions,
    health: Option<String>,
    pub clock: Schedule,
}
fn pack_label(header: &Value) -> Option<String> {
    let source = &header["source"];
    packs::pack_label(&source["title"], &source["githubRepo"], &source["version"])
}

impl ServerView {
    pub fn load(&mut self, item: &Instance) -> Result<()> {
        let root = item.root()?;
        let managed = std::mem::replace(&mut self.managed, true);
        self.pack_label = None;
        self.pack_watch = None;
        let header = crate::packs::state::active_server_header(&root)?;
        self.managed = header.is_some();
        self.pack_label = header.as_ref().and_then(pack_label);
        self.pack_watch = header
            .as_ref()
            .and_then(|value| crate::packs::notices::Watch::from_header(&item.id, value));
        let next = Server::load(&root)?;
        // Port, RAM and backup edits also increment the settings revision.
        // Content refreshes validate each actual row in Pending::adopt_updates.
        if managed != self.managed
            || next.version != self.config.version
            || next.loader != self.config.loader
            || next.loader_version != self.config.loader_version
        {
            self.pending = Default::default();
            self.manual_check = None;
            self.version_notice = None;
        }
        self.config = next;
        self.dashboard_dirty = false;
        self.invite = None;
        self.accepted = install::eula_accepted(&root)?;
        self.accept = false;
        self.eula_stamp = fingerprint(&root.child("eula.txt")?)?;
        self.java = self
            .config
            .version
            .as_deref()
            .map(|mc| {
                let major = install::server_java(&root, mc)?;
                install::available_java(&root, major).map(|path| (major, path))
            })
            .transpose()?;
        self.host = self.config.management_invite_host.clone();
        self.props = Properties::load(&root)?;
        self.editor.reload(&self.props);
        self.stamp = fingerprint(&root.child("server.properties")?)?;
        self.clock = Schedule::read(&self.config)?;
        self.read_players(&root)
    }
    fn read_players(&mut self, root: &Root) -> Result<()> {
        self.lists_checked = Some(Instant::now());
        let mut lists = vec![];
        for list in [
            List::Whitelist,
            List::Operators,
            List::Banned,
            List::Addresses,
        ] {
            lists.push((list, list.read(root)?));
        }
        self.lists = lists;
        Ok(())
    }
}

impl Desktop {
    pub(super) fn server_ui(&mut self, ui: &mut Ui) -> Result<()> {
        match self.page {
            Page::Dashboard => self.dashboard(ui),
            Page::Players => self.players_ui(ui),
            _ => self.server_settings(ui),
        }
    }

    fn persist_dashboard(&mut self) -> Result<()> {
        let id = self.id();
        let root = self.hub.server(&id)?;
        let view = &mut self.server;
        let mut stored = Server::load(&root)?;
        ensure!(
            stored.stamp == view.config.stamp,
            "Server settings changed. Reload before saving."
        );
        let port_changed = stored.port != view.config.port;
        let props_path = root.child("server.properties")?;
        let unchanged = port_changed && fingerprint(&props_path)? == view.stamp;
        // Auto-save just the dashboard fields. Leave drafts in the properties,
        // static host, EULA and restart editors untouched.
        stored.port = view.config.port;
        stored.management_port = view.config.management_port;
        stored.max_ram = view.config.max_ram;
        stored.auto_start_minecraft = view.config.auto_start_minecraft;
        stored.auto_start_management = view.config.auto_start_management;
        let next = self.hub.save(&id, &stored, None)?;
        view.config.stamp = next.stamp;
        view.config.content_revision = next.content_revision;
        view.config.damaged = false;
        view.dashboard_dirty = false;
        if unchanged {
            view.props
                .network(next.port, next.network_access == "loopback")?;
            view.stamp = fingerprint(&props_path)?;
        }
        Ok(())
    }
    fn save_server(&mut self, props: bool) -> Result<()> {
        self.server.config.management_invite_host = self.server.host.trim().into();
        let data = props.then(|| (&self.server.props, self.server.stamp.clone()));
        self.hub.save(&self.id(), &self.server.config, data)?;
        self.refresh();
        self.notify("Server settings saved.");
        Ok(())
    }
}
fn finished_edit(response: &egui::Response) -> bool {
    response.drag_stopped()
        || response.lost_focus()
        || response.changed()
            && (response.clicked() || !response.dragged() && !response.has_focus())
}
#[cfg(test)]
impl ServerView {
    pub(super) fn fixture_maintenance(&mut self) {
        self.maintenance = true;
    }
}
