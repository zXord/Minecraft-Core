use super::*;
use crate::{
    auth::Account,
    panel::{Config, Panel},
};
use std::path::PathBuf;
mod logger;

const DELETE_FILES: &str = "Also permanently delete game files";

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum SettingsTab {
    #[default]
    General,
    Appearance,
    Updates,
    Panel,
    Diagnostics,
    About,
}

impl SettingsTab {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Updates,
        Self::Panel,
        Self::Diagnostics,
        Self::About,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Updates => "Updates",
            Self::Panel => "Web panel",
            Self::Diagnostics => "Diagnostics",
            Self::About => "About",
        }
    }
}

#[derive(Default)]
pub(super) struct Preferences {
    pub open: bool,
    pub(super) tab: SettingsTab,
    sky_preview: Option<Instant>,
    panel: Config,
    saved_panel: Config,
    password: String,
    show_password: bool,
    show_panel_setup: bool,
    logger: Option<logger::Window>,
    cache: Option<u64>,
    pub(super) delete_files: bool,
    pub(super) size: Option<(String, u64)>,
    pub(super) measuring: Option<String>,
    invalid_panel: bool,
}
#[cfg(windows)]
fn set_startup(profile: &Path, enabled: bool) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
    };
    ensure!(
        crate::update::installed(profile),
        "Only the installed app can change Windows startup"
    );
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = wide(native::PROFILE);
    let code = if enabled {
        let exe = std::env::current_exe()?;
        let command = wide(&format!(
            "\"{}\" --profile \"{}\" {}",
            exe.display(),
            profile.display(),
            native::WINDOWS_STARTUP
        ));
        ensure!(
            command.len() <= 260,
            "The app and profile paths are too long for Windows startup"
        );
        // SAFETY: the UTF-16 strings and value buffers live across this call.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        }
    } else {
        // SAFETY: only the installed native application's own entry is selected.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    };
    if code != 0 && (enabled || code != ERROR_FILE_NOT_FOUND) {
        return Err(std::io::Error::from_raw_os_error(code as i32).into());
    }
    Ok(())
}
#[cfg(not(windows))]
fn set_startup(_: &Path, enabled: bool) -> Result<()> {
    ensure!(!enabled, "Startup requires Windows");
    Ok(())
}

pub(super) fn open_folder(path: &Path) -> Result<()> {
    let folder = Root::open(path)?;
    #[cfg(windows)]
    let explorer = PathBuf::from(std::env::var_os("WINDIR").context("Missing Windows directory")?)
        .join("explorer.exe");
    #[cfg(not(windows))]
    let explorer = PathBuf::from("xdg-open");
    std::process::Command::new(explorer)
        .arg(folder.path())
        .spawn()?;
    Ok(())
}
impl Desktop {
    pub(super) fn profile_tabs<const N: usize>(
        &mut self,
        ui: &mut Ui,
        options: [(ProfileTab, &str); N],
    ) {
        let before = options
            .iter()
            .position(|(tab, _)| *tab == self.profile_tab)
            .unwrap_or_default();
        let next = tabs(ui, &options.map(|(_, name)| name), before, !self.busy());
        if self.profile_tab != options[next].0 {
            self.preferences.delete_files = false;
            self.profile_tab = options[next].0;
        }
        row(ui, 16.);
    }

    // Large modpacks can contain thousands of files. A path lookup stays
    // cheap and the folder walk only runs when the user requests a size.
    pub(super) fn instance_folder(&mut self, ui: &mut Ui, item: &Instance) {
        let server = item.kind == Kind::Server;
        let compact = !server && ui.ctx().content_rect().height() < 640.;
        let inline = server || compact;
        let r = row(ui, if inline { 94. } else { 126. });
        surface(ui, r, 11, PANEL, egui::Stroke::new(1_f32, BORDER));
        let x = r.left() + 18.;
        let right = r.right() - 17.;
        let path = item.game_path().map_or_else(
            |_| "Unavailable".to_owned(),
            |path| path.display().to_string(),
        );
        let measured = self
            .preferences
            .size
            .as_ref()
            .filter(|(id, _)| id == &item.id)
            .map(|(_, n)| human_bytes(*n));
        let measuring = self.preferences.measuring.as_deref() == Some(&item.id);
        let size = if measuring {
            "Calculating…".to_string()
        } else {
            measured.unwrap_or_else(|| "Folder size".to_string())
        };
        truncate(
            ui,
            at(x, r.top() + 8., r.width() - 239., 34.),
            &item.name,
            bold(19.),
            WHITE,
            Align::Min,
        );
        end(
            ui,
            egui::pos2(right - 46., r.top() + 26.),
            size,
            regular(15.),
            DIM,
        );
        let line = if inline {
            at(
                x,
                r.top() + 47.,
                r.width() - if compact { 440. } else { 279. },
                34.,
            )
        } else {
            at(x, r.top() + 39., r.width() - 38., 32.)
        };
        path_label(ui, line, &path, 15., MUTED);
        ui.interact(line, ui.id().with("folder-path"), egui::Sense::hover())
            .on_hover_text(&path);
        let buttons = r.bottom() - 48.;
        let actions = if compact { right - 393. } else { x };
        if !server
            && ActionStyle::Secondary.button(
                ui,
                at(actions, buttons, 155., 37.),
                Some(Icon::Folder),
                "Move folder…",
                !self.busy() && !measuring && !self.hub.active(&item.id),
                15.,
            )
        {
            self.choose_directory(picker::Purpose::Move);
        }
        if ActionStyle::Quiet.button(
            ui,
            at(
                if server { right - 230. } else { actions + 163. },
                buttons,
                145.,
                37.,
            ),
            Some(Icon::Download),
            "Import data…",
            !self.busy(),
            15.,
        ) {
            self.open_data_import();
        }
        for (i, label, icon) in [
            (0, "Calculate folder size", Icon::RefreshCw),
            (1, "Copy path", Icon::Copy),
            (
                2,
                if server {
                    "Open server folder"
                } else if item.is_standalone() {
                    "Open profile folder"
                } else {
                    "Open client folder"
                },
                Icon::FolderOpen,
            ),
        ] {
            let area = at(
                right - if i == 1 { 78. } else { 36. },
                if i == 0 { r.top() + 8. } else { buttons + 2. },
                36.,
                34.,
            );
            let available = i != 0 || !measuring;
            let btn = hit(ui, area, label, available).on_hover_text(label);
            surface(ui, area, 8, tint(BUTTON, &btn), egui::Stroke::NONE);
            glyph(
                ui,
                area.center(),
                icon,
                18.,
                if available { DIM } else { BORDER },
            );
            focus(ui, &btn);
            if btn.clicked() && available {
                match i {
                    0 => self.measure_folder(item),
                    1 => {
                        ui.ctx().copy_text(path.clone());
                        self.notify("Path copied.");
                    }
                    _ => self.handle(item.root().and_then(|root| open_folder(root.path()))),
                }
            }
        }
    }

    pub(super) fn measure_folder(&mut self, item: &Instance) {
        if self.preferences.measuring.as_deref() == Some(&item.id) {
            return;
        }
        self.preferences.measuring = Some(item.id.clone());
        let (tx, ctx, item) = (self.sender.clone(), self.repaint.clone(), item.clone());
        std::thread::spawn(move || {
            let size = item
                .root()
                .and_then(|root| crate::backup::folder_size(root.path()));
            let _ = tx.send(Event::FolderSize(item.id, size));
            ctx.request_repaint();
        });
    }
    pub(super) fn remove_options(&mut self, ui: &mut Ui, item: &Instance, enabled: bool) {
        let r = row(ui, 187.);
        surface(ui, r, 11, PANEL, egui::Stroke::new(1_f32, BORDER));
        let a = r.shrink(18.);
        let kind = if item.kind == Kind::Server {
            "server"
        } else {
            "client"
        };
        truncate(
            ui,
            at(a.left(), a.top(), a.width(), 26.),
            &format!("Remove {}", item.name),
            bold(18.),
            WHITE,
            Align::Min,
        );
        let path = at(a.left(), a.top() + 29., a.width(), 24.);
        let name = item.path.display().to_string();
        path_label(ui, path, &name, 14., MUTED);
        ui.interact(path, ui.id().with("remove-path"), egui::Sense::hover())
            .on_hover_text(name);
        let owned = item.has_receipt() && !item.blocked;
        if !enabled || !owned {
            self.preferences.delete_files = false;
        }
        check(
            ui,
            at(a.left(), a.top() + 61., a.width().min(350.), 30.),
            &mut self.preferences.delete_files,
            DELETE_FILES,
            enabled && owned,
            16.,
        );
        let hint = if !enabled {
            if item.is_standalone() {
                "Close Minecraft before removing this profile.".into()
            } else {
                format!("Stop the {kind} and its services first.")
            }
        } else if !owned {
            "Only folders created by Core can be deleted.".into()
        } else if self.preferences.delete_files {
            "Includes all worlds, versions and backups here.".into()
        } else {
            "Your files will stay where they are.".into()
        };
        let warning = at(a.left(), a.bottom() - 42., a.width() - 192., 42.);
        paragraph(
            ui,
            warning,
            &hint,
            regular(15.),
            if self.preferences.delete_files {
                WARN
            } else {
                DIM
            },
            20.,
            false,
        );
        if ActionStyle::Stop.button(
            ui,
            at(a.right() - 182., a.bottom() - 42., 182., 42.),
            None,
            if self.preferences.delete_files {
                "Review deletion"
            } else if item.is_standalone() {
                "Remove profile"
            } else if item.kind == Kind::Client {
                "Remove client"
            } else {
                "Remove server"
            },
            enabled,
            16.,
        ) {
            self.remove_instance(item);
        }
    }
    pub(super) fn remove_instance(&mut self, item: &Instance) {
        if std::mem::take(&mut self.preferences.delete_files) {
            let result = self.review_file_deletion(item);
            self.handle(result);
        } else {
            self.remove_prompt(item, false);
        }
    }

    pub(super) fn remove_prompt(&mut self, item: &Instance, offer_files: bool) {
        self.preferences.delete_files = false;
        let title = if item.is_standalone() {
            "Remove this profile?"
        } else if item.kind == Kind::Client {
            "Remove this client?"
        } else {
            "Remove this server?"
        };
        let item = item.clone();
        let name = format!("“{}”\n{}", item.name, item.path.display());
        if offer_files && self.profile.review_deletion(&item).is_ok() {
            self.confirm = Some(Confirm {
                kind: Confirmation::Protected,
                title: title.into(),
                body: format!(
                    "{name}\n\nRemove the entry to keep your files. Deleting the folder also erases worlds and backups inside it."
                ),
                button: "Remove entry".into(),
                focus_before: None,
                opened: false,
                action: ConfirmAction::WithOption {
                    label: DELETE_FILES,
                    checked: false,
                    checked_button: Some("Review deletion"),
                    apply: Box::new(move |app, files| {
                        if files {
                            app.review_file_deletion(&item)
                        } else {
                            app.finish_removal(&item, false)
                        }
                    }),
                },
            });
        } else {
            self.confirm(
                Confirmation::Protected,
                title,
                format!(
                    "Remove “{}” from Core Launcher? Its files will stay where they are.",
                    item.name
                ),
                "Remove entry",
                move |app| app.finish_removal(&item, false),
            );
        }
    }

    fn review_file_deletion(&mut self, item: &Instance) -> Result<()> {
        let deletion = self.profile.review_deletion(item)?;
        let item = item.clone();
        self.confirm(
            Confirmation::Protected,
            "Permanently delete this folder?",
            format!(
                "“{}”\n{}\n\nThis erases the entire folder, including all saved worlds, mods, versions and backups inside it. You can’t undo this.",
                item.name, item.path.display()
            ),
            "Delete permanently",
            move |app| {
                ensure!(!app.busy(), "Finish the current task first.");
                app.sidebar = false;
                app.run("Removing game files",
                    move |hub, job| deletion.delete(&hub, &job),
                    move |app, ()| app.finish_removal(&item, true)
                );
                Ok(())
            },
        );
        Ok(())
    }

    fn finish_removal(&mut self, item: &Instance, deleted: bool) -> Result<()> {
        let actual = &self.profile.data.instances[self.profile.data.index(&item.id)?];
        ensure!(
            actual.path == item.path && actual.kind == item.kind && actual.name == item.name,
            "The profile changed. Review removal again."
        );
        let selected = self.id() == item.id;
        self.hub.forget(&mut self.profile, &item.id)?;
        self.friend.forget_account(&item.id);
        self.preferences.delete_files = false;
        self.missing_folders.remove(&item.id);
        self.rename = None;
        self.drag = None;
        if selected || self.profile.data.instances.is_empty() {
            self.reload();
        }
        Account::clear(&self.hub.profile, &item.id)?;
        self.notify(if deleted {
            "Entry and game files deleted."
        } else {
            "Entry removed. Files kept."
        });
        Ok(())
    }
    pub(super) fn open_settings(&mut self) {
        self.settings = self.profile.data.settings.clone();
        let mut prefs = Preferences {
            open: true,
            logger: self.preferences.logger.take(),
            delete_files: self.preferences.delete_files,
            size: self.preferences.size.take(),
            measuring: self.preferences.measuring.take(),
            ..Default::default()
        };
        match Config::load(&self.settings) {
            Ok(config) => {
                prefs.saved_panel = config.clone();
                prefs.panel = config;
            }
            Err(e) => {
                self.error(e);
                prefs.invalid_panel = true;
            }
        }
        self.preferences = prefs;
    }
    pub(super) fn start_panel_on_launch(&mut self) {
        let result = || -> Result<Option<Panel>> {
            let config = Config::load(&self.profile.data.settings)?;
            if !config.enabled || !config.auto_start {
                return Ok(None);
            }
            Ok(Some(Panel::start(&self.hub, &config)?))
        };
        match result() {
            Ok(panel) => self.panel = panel,
            Err(e) => self.error(e.context("Could not start the browser panel")),
        }
    }
    pub(super) fn panel_changes(&mut self) {
        if let Some(panel) = &self.panel {
            self.ctx.request_repaint_after(Duration::from_secs(2));
            if let Some(settings) = panel.take_settings() {
                let result = self.profile.edit(move |d| {
                    d.settings.window_size = settings.window_size;
                    d.settings.custom_width = settings.custom_width;
                    d.settings.custom_height = settings.custom_height;
                    d.settings.minimize_to_tray = settings.minimize_to_tray;
                    d.settings.start_minimized = settings.start_minimized;
                    Ok(())
                });
                self.handle(result);
                self.ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                    native::dimensions(self.settings()).into(),
                ));
            }
        }
    }
    // Starting or stopping the panel commits only its own preferences. Other
    // unsaved controls, including Windows startup, still belong to the dialog.
    fn save_panel(&mut self, config: Config) -> Result<()> {
        self.profile.edit(|data| config.save(&mut data.settings))?;
        let value = self
            .profile
            .data
            .settings
            .extra
            .get("browserPanel")
            .cloned()
            .context("Browser settings are missing")?;
        self.settings.extra.insert("browserPanel".into(), value);
        self.preferences.saved_panel = config.clone();
        self.preferences.panel = config;
        self.preferences.password.clear();
        Ok(())
    }
    fn start_browser_panel(&mut self) -> Result<()> {
        ensure!(
            self.panel.is_none() && !self.preferences.invalid_panel,
            "Review browser panel settings"
        );
        let mut config = self.preferences.panel.clone();
        if !self.preferences.password.is_empty() {
            config.set_password(&self.preferences.password)?;
        }
        config.enabled = true;
        let panel = Panel::start(&self.hub, &config)?;
        self.save_panel(config)?;
        self.panel = Some(panel);
        self.notify("Browser panel started.");
        Ok(())
    }
    fn stop_browser_panel(&mut self) -> Result<()> {
        self.panel = None;
        let mut config = self.preferences.panel.clone();
        config.enabled = false;
        self.preferences.panel.enabled = false;
        self.save_panel(config)
            .context("Browser panel stopped, but its startup setting could not be saved")?;
        self.notify("Browser panel stopped.");
        Ok(())
    }
    pub(super) fn settings_changed(&self) -> bool {
        let (saved, draft) = (self.settings(), &self.settings);
        saved.window_size != draft.window_size
            || saved.custom_width != draft.custom_width
            || saved.custom_height != draft.custom_height
            || saved.minimize_to_tray != draft.minimize_to_tray
            || saved.start_minimized != draft.start_minimized
            || saved.start_on_startup != draft.start_on_startup
            || scene::sky::Mode::read(saved) != scene::sky::Mode::read(draft)
            || scene::motion::Effects::read(saved) != scene::motion::Effects::read(draft)
            || self.preferences.panel != self.preferences.saved_panel
            || !self.preferences.password.is_empty()
    }
    fn save_settings(&mut self) -> Result<()> {
        use scene::sky::Mode;
        let current = self.profile.data.settings.clone();
        // An update check or a watch can change its own preferences while
        // this dialog is open. Merge only the fields edited here.
        let mut next = self.settings.clone();
        next.extra.clone_from(&current.extra);
        let mode = Mode::read(&self.settings);
        if mode != Mode::read(&current) {
            mode.save(&mut next);
        }
        let effects = scene::motion::Effects::read(&self.settings);
        if effects != scene::motion::Effects::read(&current) {
            effects.save(&mut next);
        }
        let prefs = &mut self.preferences;
        let cfg = &mut prefs.panel;
        if !prefs.invalid_panel {
            if !prefs.password.is_empty() {
                cfg.set_password(&prefs.password)?;
            }
            if !self.profile.data.instances.iter().any(|i| cfg.visible(i))
                || !cfg.password.starts_with("dpapi:1:")
            {
                cfg.enabled = false;
            }
            if cfg != &prefs.saved_panel {
                cfg.save(&mut next)?;
            }
        }
        let changed = current.extra.get("browserPanel") != next.extra.get("browserPanel");
        ensure!(
            !changed || !cfg.enabled || self.panel.is_none(),
            "Stop the browser panel before changing its settings"
        );
        if current.start_on_startup != next.start_on_startup {
            set_startup(self.profile.root.path(), next.start_on_startup)?;
        }
        if let Err(e) = self.profile.edit(|d| {
            d.settings = next.clone();
            Ok(())
        }) {
            if current.start_on_startup != next.start_on_startup {
                set_startup(self.profile.root.path(), current.start_on_startup)?;
            }
            return Err(e);
        }
        prefs.password.clear();
        if !cfg.enabled {
            self.panel = None;
        }
        if native::dimensions(&current) != native::dimensions(&next) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                native::dimensions(&next).into(),
            ));
        }
        prefs.open = false;
        self.log("Settings saved.".into(), false);
        Ok(())
    }
}
mod dialog;
#[cfg(all(test, windows))]
mod tests;
