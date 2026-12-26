use super::*;
use crate::{
    backup::{self, Backup, Scope},
    profile::Server,
    schedule::{FREQUENCIES, Schedule},
};
use chrono::{DateTime, Local};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Copies {
    tab: usize,
    items: Vec<Backup>,
    reading: Option<Job>,
    selected: BTreeSet<String>,
    rename: Option<Rename>,
    status: Option<(String, Instant)>,
    stats: bool,
    saved: u64,
    optimize: bool,
    limits: Limits,
    full: bool,
    loaded: bool,
    managed: bool,
    preview: Option<Vec<String>>,
}
impl Copies {
    pub(super) fn cancel_read(&self) {
        if let Some(reader) = &self.reading {
            reader.cancel();
        }
    }

    pub(super) fn stop_reading(&mut self) {
        self.cancel_read();
        self.reading = None;
    }

    fn clear_history(&mut self) {
        self.stop_reading();
        self.preview = None;
        self.rename = None;
        self.selected.clear();
        self.items.clear();
        self.saved = 0;
        self.stats = false;
    }
}
struct Rename {
    name: String,
    draft: String,
    focus: bool,
}
impl Rename {
    fn for_backup(backup: &Backup) -> Self {
        Self {
            name: backup.name.clone(),
            draft: backup
                .name
                .strip_suffix(".zip")
                .unwrap_or(&backup.name)
                .to_owned(),
            focus: true,
        }
    }
}

enum Action {
    Restore(Backup, Scope),
    Export(String),
    Delete(String),
    DeleteSelected,
    Rename(String, String),
}

fn label(kind: Scope) -> &'static str {
    if kind == Scope::World {
        "World"
    } else {
        "Full"
    }
}

mod automation;
mod dialogs;
mod policy;
mod table;
#[cfg(test)]
use crate::backup::Retention;
use crate::schedule::limits::Limits;
use egui::{Rect, Stroke, pos2};

const TILE: Color32 = PANEL;
const AREA: Color32 = DARK;
const EDGE: Color32 = BORDER;
const HINT: Color32 = DIM;
const SKY: Color32 = LIGHT;
const GREEN: Color32 = GOOD;

fn timestamp(stamp: i64) -> String {
    DateTime::from_timestamp_millis(stamp)
        .map(|d| {
            d.with_timezone(&Local)
                .format("%-m/%-d/%Y, %-I:%M:%S %p")
                .to_string()
        })
        .unwrap_or_default()
}
fn bytes(size: u64) -> String {
    if size < 1024 {
        return format!("{size} B");
    }
    let mut v = size as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        v /= 1024.;
        if v < 1024. {
            return format!("{v:.2} {unit}");
        }
    }
    human_bytes(size)
}
fn total(items: &[Backup]) -> u64 {
    items.iter().fold(0u64, |n, b| n.saturating_add(b.size))
}
fn tile(ui: &mut Ui, height: f32) -> Rect {
    let r = row(ui, height);
    surface(ui, r, 8, TILE, Stroke::new(1_f32, EDGE));
    r.shrink2(vec2(21., 17.))
}
fn box_input(enabled: bool, px: f32) -> Entry {
    Entry {
        fill: AREA,
        border: EDGE,
        padding: 5.,
        centered: true,
        enabled,
        px,
        ..Default::default()
    }
}
fn dropdown(
    ui: &mut Ui,
    r: Rect,
    current: &str,
    options: &[&str],
    enabled: bool,
    px: f32,
) -> Option<usize> {
    let res = hit(ui, r, current, enabled);
    let small = r.height() < 30.;
    let fill = if r.height() > 36. { AREA } else { TILE };
    let c = if enabled { WHITE } else { DULL };
    surface(
        ui,
        r,
        4,
        tint(fill, &res),
        Stroke::new(1_f32, if enabled { BORDER } else { EDGE }),
    );
    let padding = if small {
        6.
    } else if r.height() > 36. {
        21.
    } else {
        17.
    };
    truncate(
        ui,
        at(
            r.left() + padding,
            r.top(),
            (r.width() - padding - 17.).max(1.),
            r.height(),
        ),
        current,
        regular(px),
        c,
        Align::Min,
    );
    if small {
        let p = r.right_center() - vec2(10., 0.);
        ui.painter().add(egui::Shape::line(
            vec![p - vec2(4., 2.), p + vec2(0., 2.), p + vec2(4., -2.)],
            Stroke::new(1.8_f32, c),
        ));
    } else {
        mid(ui, r.right_center() - vec2(15., 0.), "▼", regular(14.), DIM);
    }
    focus(ui, &res);
    if !enabled {
        return None;
    }
    option_menu(ui, r, current, options, px, &res)
}
fn square(ui: &Ui, center: egui::Pos2, checked: bool) {
    check_mark(
        ui,
        Rect::from_center_size(center, vec2(18., 18.)),
        checked,
        true,
        false,
    );
}
fn toggle(ui: &mut Ui, r: Rect, label: &str, v: &mut bool, enabled: bool, px: f32) -> bool {
    let response = hit(ui, r, label, enabled);
    if enabled && response.clicked() {
        *v = !*v;
    }
    square(ui, r.left_center() + vec2(10., 0.), *v);
    if !label.is_empty() {
        let heading = px >= 16.;
        left(
            ui,
            r.left_center() + vec2(if heading { 35.8 } else { 30. }, 0.),
            label,
            if heading { medium(px) } else { regular(px) },
            if heading { HINT } else { TEXT },
        );
    }
    focus(ui, &response);
    enabled && response.clicked()
}

impl Desktop {
    pub(super) fn scheduled_backup(
        &mut self,
        id: &str,
        previous: Option<String>,
        mut saved: Server,
    ) -> Result<()> {
        if self.kind() != Some(Kind::Server) || self.id() != id || self.recovery.is_some() {
            return Ok(());
        }
        // A running editor might have a draft RAM value or schedule. Move
        // only the saved clock forward and preserve all other draft fields.
        if self.server.config.stamp == previous {
            let clock = Schedule::read(&saved)?;
            self.server.clock.last_run = clock.last_run;
            self.server.clock.player_checkpoint = clock.player_checkpoint;
            if let Some(automation) = saved.extra.remove("backupAutomation") {
                self.server
                    .config
                    .extra
                    .insert("backupAutomation".into(), automation);
            }
            self.server.config.content_revision = saved.content_revision;
            self.server.config.stamp = saved.stamp;
            self.server.config.damaged = saved.damaged;
        }
        if self.page == Page::Backups {
            self.read_history(self.root()?)?;
        }
        Ok(())
    }

    // Read ZIP metadata off the paint thread. This job never owns the schedule
    // editor, and a newer read or a profile switch supersedes it immediately.
    fn read_history(&mut self, root: Root) -> Result<()> {
        self.copies.stop_reading();
        self.copies.preview = None;
        let (tx, ctx) = (self.sender.clone(), self.repaint.clone());
        let reader = Job::default();
        let job = reader.clone();
        std::thread::Builder::new()
            .name("Backup history".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let items = backup::list_with_job(&root, &job)?;
                    let saved = backup::storage_saved(&root).unwrap_or_default();
                    Ok((items, saved))
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Could not read backups")));
                if job.check().is_ok() {
                    let _ = tx.send(Event::BackupHistory(job, result));
                    ctx.request_repaint();
                }
            })
            .inspect_err(|_| self.copies.clear_history())?;
        self.copies.reading = Some(reader);
        Ok(())
    }

    pub(super) fn finish_history(
        &mut self,
        reader: Job,
        result: Result<(Vec<Backup>, u64)>,
    ) -> Result<()> {
        if !self
            .copies
            .reading
            .as_ref()
            .is_some_and(|job| job.same_operation(&reader))
        {
            return Ok(());
        }
        self.copies.reading = None;
        let (items, saved) = result.inspect_err(|_| self.copies.clear_history())?;
        // A scheduled backup can finish while the user is choosing files.
        // Preserve selections only for exactly the same reviewed archives.
        if !self.copies.selected.is_empty() || self.copies.rename.is_some() {
            let old: std::collections::HashMap<_, _> =
                self.copies.items.iter().map(|b| (&b.name, b)).collect();
            let unchanged: BTreeSet<_> = items
                .iter()
                .filter(|b| old.get(&b.name) == Some(b))
                .map(|b| &b.name)
                .collect();
            self.copies.selected.retain(|name| unchanged.contains(name));
            self.copies.rename = self
                .copies
                .rename
                .take()
                .filter(|edit| unchanged.contains(&edit.name));
        }
        self.copies.items = items;
        self.copies.saved = saved;
        Ok(())
    }

    pub(super) fn refresh_backups(&mut self) {
        self.copies.stop_reading();
        let result = || -> Result<(Root, Server, Schedule, Limits, bool)> {
            let root = self.root()?;
            let config = Server::load(&root)?;
            let (clock, limits) = Schedule::resolve(&self.profile.root, &root, &config)?;
            let managed = crate::packs::state::active(&root, Kind::Server)?;
            Ok((root, config, clock, limits, managed))
        };
        match result() {
            Ok((root, config, clock, limits, managed)) => {
                self.copies.selected.clear();
                self.copies.rename = None;
                self.copies.preview = None;
                self.copies.managed = managed;
                if !self.copies.loaded {
                    self.copies.full = clock.scope == Scope::Full;
                }
                self.copies.loaded = true;
                self.copies.limits = limits;
                self.server.clock = clock;
                self.server.config = config;
                let result = self.read_history(root);
                self.handle(result);
            }
            Err(e) => {
                self.copies.clear_history();
                self.error(e);
            }
        }
    }
    fn create_copy(&mut self, scope: Scope, trigger: &'static str) {
        let id = self.id();
        self.run(
            "Creating backup",
            move |hub, job| hub.backup(&id, scope, trigger, &job),
            |app, b| {
                app.refresh_backups();
                app.notify(format!("Saved {}", b.name));
                Ok(())
            },
        );
    }
    fn plan_retention(&self) -> Result<Vec<String>> {
        self.server
            .clock
            .policy()
            .preview(&self.copies.items, Local::now().timestamp_millis())
    }
    fn save_schedule(&mut self) -> Result<()> {
        let mut config = self.server.config.clone();
        let schedule = &mut self.server.clock;
        if let Some(policy) = &schedule.retention {
            schedule.retention_count = policy.max_count.unwrap_or(0);
        }
        schedule.write(&mut config)?;
        self.copies.limits.store(&mut config);
        self.server.config = self.hub.save(&self.id(), &config, None)?;
        self.copies.status = Some(("Schedule saved".into(), Instant::now()));
        Ok(())
    }

    fn backup_action(&mut self, action: Action) -> Result<()> {
        let root = self.root()?;
        match action {
            Action::Restore(item, scope) => {
                if scope == Scope::Full && item.trigger == "pre-update" {
                    self.go(Page::Modpack);
                    return self.rollback_to(Some(item.name));
                }
                let id = self.id();
                let running = self.hub.active(&id);
                let effect = if scope == Scope::World {
                    "This replaces the current world."
                } else {
                    "This replaces the server and its worlds. Files and worlds missing from the backup will be removed."
                };
                let stop = if running { "Minecraft will stop. " } else { "" };
                let body = format!(
                    "{}\n\n{stop}{effect} Current files will be backed up first.",
                    item.name
                );
                self.confirm(
                    Confirmation::Destructive,
                    if scope == Scope::World {
                        "Restore world?"
                    } else {
                        "Restore server?"
                    },
                    body,
                    if running {
                        "Stop and restore"
                    } else {
                        "Restore backup"
                    },
                    move |app| {
                        app.run(
                            "Restoring backup",
                            move |hub, job| {
                                hub.stop_and_wait(&id, &job)?;
                                backup::restore_reviewed(&root, &item, scope, &job)
                            },
                            |app, copy| {
                                app.refresh();
                                app.refresh_backups();
                                app.notify(match copy {
                                    Some(copy) => {
                                        format!("Restored. Previous files: {}", copy.name)
                                    }
                                    None => "Backup restored.".to_owned(),
                                });
                                Ok(())
                            },
                        );
                        Ok(())
                    },
                );
            }
            Action::Rename(name, next) => {
                let original = self
                    .copies
                    .items
                    .iter()
                    .find(|v| v.name == name)
                    .context("Refresh the backup list")?;
                backup::rename_reviewed(&root, original, &next)?;
                self.refresh_backups();
                self.notify("Backup renamed.");
            }
            Action::Delete(_) | Action::DeleteSelected => {
                let (names, text) = if let Action::Delete(name) = action {
                    let body = format!("Permanently delete {name}?");
                    (vec![name], body)
                } else {
                    let count = self.copies.selected.len();
                    ensure!(count > 0, "Select at least one backup");
                    (
                        self.copies.selected.iter().cloned().collect(),
                        format!(
                            "Permanently delete these {count} backups?\n\n{}",
                            self.copies
                                .selected
                                .iter()
                                .cloned()
                                .collect::<Vec<_>>()
                                .join("\n")
                        ),
                    )
                };
                let reviewed = names
                    .iter()
                    .map(|name| {
                        self.copies
                            .items
                            .iter()
                            .find(|v| v.name == *name)
                            .cloned()
                            .context("Refresh the backup list")
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.confirm(
                    Confirmation::Destructive,
                    if names.len() == 1 {
                        "Delete this backup?"
                    } else {
                        "Delete selected backups?"
                    },
                    text,
                    if names.len() == 1 {
                        "Delete backup"
                    } else {
                        "Delete backups"
                    },
                    move |app| {
                        app.run(
                            "Deleting backups",
                            move |_, job| backup::delete_reviewed(&root, &reviewed, &job),
                            |app, ()| {
                                app.refresh_backups();
                                app.notify("Backups deleted.");
                                Ok(())
                            },
                        );
                        Ok(())
                    },
                );
            }
            Action::Export(name) => {
                let reviewed = self
                    .copies
                    .items
                    .iter()
                    .find(|v| v.name == name)
                    .cloned()
                    .context("Refresh the backup list")?;
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(&name)
                    .add_filter("Backup", &["zip"])
                    .save_file()
                {
                    self.run(
                        "Exporting backup",
                        move |_, job| backup::export_reviewed(&root, &reviewed, &path, &job),
                        |app, ()| {
                            app.notify("Backup exported.");
                            Ok(())
                        },
                    );
                }
            }
        }
        Ok(())
    }
    pub(super) fn backups_ui(&mut self, ui: &mut Ui) -> Result<()> {
        server_page(ui, |ui| -> Result<()> {
            self.backup_header(ui);
            self.copies.tab = tabs(
                ui,
                &["Saved backups", "Schedule", "Cleanup"],
                self.copies.tab,
                true,
            );
            row(ui, 16.);
            match self.copies.tab {
                1 => self.automation(ui),
                _ if self.copies.reading.is_some() => {
                    let r = row(ui, 112.);
                    mid(ui, r.center(), "Reading backups…", medium(17.), HINT);
                    Ok(())
                }
                2 => self.retention_ui(ui),
                _ => self.backup_list(ui),
            }
        })?;
        self.backup_dialog(ui.ctx())
    }
}

#[cfg(test)]
mod tests;
