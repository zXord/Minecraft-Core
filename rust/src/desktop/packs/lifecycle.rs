use super::*;
use egui::{Rect, Stroke};
mod overview;
pub(super) use overview::{provider, tiles};
mod operations;

pub(super) fn panel<T>(ui: &mut Ui, draw: impl FnOnce(&mut Ui) -> T) -> T {
    outlined_panel(ui, MP_BORDER, draw)
}
pub(super) fn outlined_panel<T>(
    ui: &mut Ui,
    stroke: Color32,
    draw: impl FnOnce(&mut Ui) -> T,
) -> T {
    Frame::new()
        .fill(MP_CARD)
        .stroke(Stroke::new(1_f32, stroke))
        .inner_margin(if ui.ctx().content_rect().height() < 660. {
            egui::Margin::symmetric(20, 12)
        } else {
            egui::Margin::same(20)
        })
        .corner_radius(12)
        .shadow(egui::Shadow {
            offset: [0, 8],
            blur: 26,
            spread: 0,
            color: Color32::from_black_alpha(41),
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            draw(ui)
        })
        .inner
}

pub(in crate::desktop::packs) fn title(
    ui: &mut Ui,
    tag: &str,
    heading: &str,
    body: &str,
    gap: f32,
) -> Rect {
    let size = (ui.ctx().content_rect().width() * 0.02).clamp(21.6, 32.);
    let w = (ui.available_width() - gap).max(128.);
    let ht = lines_height(ui, w, heading, bold(size), size * 1.2);
    let sub = lines_height(ui, w, body, regular(16.), 24.);
    let r = row(ui, 22.24 + ht + 6.4 + sub);
    kicker(ui, r.min + vec2(0., 9.12), tag);
    paragraph(
        ui,
        at(r.left(), r.top() + 20.24, w, ht),
        heading,
        bold(size),
        WHITE,
        size * 1.2,
        false,
    );
    paragraph(
        ui,
        at(r.left(), r.bottom() - sub + 0.8, w, sub),
        body,
        regular(16.),
        MP_FADE,
        24.,
        false,
    );
    r
}
pub(super) fn strip(ui: &mut Ui, heading: &str, copy: &str) {
    let w = ui.available_width() - 36.;
    let head = if heading.is_empty() {
        0.
    } else {
        lines_height(ui, w, heading, bold(16.), 22.) + 5.
    };
    let h = lines_height(ui, w, copy, regular(16.), 23.);
    let r = row(ui, h + head + 27.);
    surface(ui, r, 8, DARK, Stroke::NONE);
    surface(
        ui,
        at(r.left(), r.top(), 3., r.height()),
        2,
        LIGHT,
        Stroke::NONE,
    );
    if !heading.is_empty() {
        paragraph(
            ui,
            at(r.left() + 18., r.top() + 13., w, head - 5.),
            heading,
            bold(16.),
            WHITE,
            22.,
            false,
        );
    }
    paragraph(
        ui,
        at(r.left() + 18., r.top() + 13. + head, w, h),
        copy,
        regular(16.),
        DIM,
        23.,
        false,
    );
}
pub(super) fn right_button(r: Rect, width: f32) -> Rect {
    Rect::from_center_size(r.right_center() - vec2(width * 0.5, 0.), vec2(width, 45.81))
}
pub(super) fn date(raw: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%-d %b %Y, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| {
            if raw.is_empty() {
                "Not recorded".into()
            } else {
                raw.into()
            }
        })
}

impl Desktop {
    pub(in crate::desktop::packs) fn cancel_source(&mut self) {
        self.pack.operation = None;
        self.pack.sourcing = false;
        self.pack.choosing = false;
        self.pack.versions = false;
        self.pack.requested_version = None;
        self.pack.repair = false;
        self.pack.tab = 0;
        self.pack.selected = None;
        self.pack.files_only = false;
        self.pack.review = None;
        self.pack.target = None;
        self.pack.restore = None;
        self.pack.rollback = false;
        self.pack.selected_point = None;
        self.pack.releases.clear();
        self.pack.github = Default::default();
        self.pack.change = None;
        self.pack.picker = Picker::modpacks(self.pack_side());
        self.pack.page = 0;
        self.pack.url.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub(super) fn start_source(&mut self, files_only: bool) {
        self.cancel_source();
        self.pack.sourcing = true;
        self.pack.files_only = files_only;
    }
    pub(super) fn pack_lifecycle(&mut self, ui: &mut Ui) -> Result<()> {
        if ui.ctx().content_rect().height() >= 680. {
            ui.add_space(14.4);
        }
        let enabled = !self.busy();
        section(ui, 1120., 32., |ui| -> Result<()> {
            let managed = self.pack.current.is_some();
            let selecting = self.pack.operation.is_some()
                || self.pack.sourcing
                || self.pack.review.is_some()
                || self.pack.selected.is_some()
                || self.pack.restore.is_some()
                || self.pack.rollback;
            let remote = self
                .pack
                .current
                .as_ref()
                .and_then(|pack| pack.source.as_ref())
                .is_some_and(|source| !matches!(source.identity, Identity::Local { .. }));
            let browsing = self.pack.sourcing
                && self.pack.choosing
                && self.pack.mode < 2
                && self.pack.operation.is_none()
                && self.pack.review.is_none()
                && self.pack.selected.is_none();
            // The browser, review and operation results provide their own next actions.
            let show_header = if selecting {
                !browsing
                    && self.pack.operation.is_none()
                    && self.pack.selected.is_none()
                    && self.pack.review.is_none()
                    && self.pack.restore.is_none()
            } else {
                managed
            };
            if show_header {
                let header = row(ui, 50.);
                if selecting {
                    if scene::back(
                        ui,
                        header,
                        "Back to Modpack overview",
                        enabled || self.showing_preparation(),
                    ) {
                        self.stop_preparation();
                        self.cancel_source();
                        return Ok(());
                    }
                } else {
                    let pack = self.pack.current()?;
                    let source = pack.source.as_ref().context("No managed server source")?;
                    let from = provider(source);
                    let label = match pack.version() {
                        "" | "local" => from.to_string(),
                        v => format!("{from}  ·  {v}"),
                    };
                    let server = self.instance.as_ref().map_or("Server", |i| i.name.as_str());
                    let detail = if ui.ctx().content_rect().width() < 1000. {
                        format!("{label}  /  {server}")
                    } else {
                        label
                    };
                    let w = header.width() - if remote { 320. } else { 165. };
                    let name = at(header.left(), header.top(), w, 29.);
                    truncate(ui, name, pack.title(), bold(24.), WHITE, Align::Min);
                    let line = at(header.left(), header.top() + 30., w, 22.);
                    truncate(ui, line, &detail, regular(15.), DIM, Align::Min);
                    ui.interact(
                        name.union(line),
                        ui.id().with("managed-pack-name"),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(format!("{}\n{detail}", pack.title()));
                }
                if managed && !selecting {
                    let right = right_button(header, 136.8);
                    if remote
                        && pack_button(
                            ui,
                            right_button(header, 158.).translate(vec2(-146., 0.)),
                            "Check for updates",
                            false,
                            enabled,
                        )
                    {
                        self.check_pack_updates()?;
                    }
                    let b = right.shrink2(vec2(0., 2.));
                    let response = hit_id(
                        ui,
                        egui::Id::new("app-notifications"),
                        b,
                        "Notifications",
                        enabled,
                    );
                    if ActionStyle::Secondary.paint(
                        ui,
                        response,
                        "Notifications",
                        Some(Icon::Bell),
                        enabled,
                        15.,
                    ) {
                        self.notifications_open = !self.notifications_open;
                    }
                    if std::mem::take(&mut self.pack.open_notifications) {
                        self.notifications_open = true;
                    }
                    let unread = self.tab_update_count(None);
                    content::counter(ui, b.right_top() + vec2(-8., 5.), unread);
                }
                ui.add_space(if ui.ctx().content_rect().height() >= 680. {
                    10.
                } else {
                    3.
                });
            }
            if !selecting
                && self.pack.tab == 0
                && let Some(item) = self.instance.as_ref()
            {
                self.verifications.show(ui, &self.profile.root, item);
            }
            if self.pack.operation.is_some() {
                return self.operation_ui(ui);
            }
            if self.pack.selected.is_none()
                && !self.pack.sourcing
                && let Some(status) = self.preparation()
            {
                status.render(ui);
            }
            if self.pack.restore.is_some() {
                return self.restore_plan(ui);
            }
            if self.pack.rollback {
                return self.restore_choices(ui);
            }
            if self.pack.review.is_some() || self.pack.selected.is_some() {
                return self.guided(ui);
            }
            if self.pack.sourcing {
                if !self.pack.choosing {
                    self.source_cards(ui);
                } else {
                    self.pack_sources(ui)?;
                }
                ui.add_space(48.);
                return Ok(());
            }
            // Do not offer empty history or a recovery page on a healthy folder.
            // A detected transaction blocks the workspace and opens recovery directly.
            let mut keys = vec![(0, "Overview")];
            if managed {
                keys.extend([(1, "Versions"), (2, "Actions")]);
            }
            if !self.pack.history.is_empty() {
                keys.push((3, "History"));
            }
            let next = if keys.len() == 1 {
                0
            } else {
                let current = keys
                    .iter()
                    .position(|(i, _)| *i == self.pack.tab)
                    .unwrap_or_default();
                let labels = keys.iter().map(|(_, label)| *label).collect::<Vec<_>>();
                let selected = tabs(ui, &labels, current, enabled);
                row(ui, 12.);
                keys[selected].0
            };
            if self.pack.tab != next {
                self.pack.tab = next;
                self.pack.rollback = false;
            }
            if self.pack.recovery {
                self.check_interrupted();
                return Ok(());
            }
            if let Some(error) = self.pack.error.as_deref() {
                strip(ui, "Modpack state unavailable", error);
                let r = row(ui, 46.);
                if pack_button(ui, right_button(r, 118.), "Retry state", false, enabled) {
                    self.refresh_pack();
                }
            } else {
                match self.pack.tab {
                    1 => self.pack_versions(ui)?,
                    2 => self.pack_actions(ui)?,
                    3 => self.pack_history(ui)?,
                    _ => self.pack_overview(ui)?,
                }
            }
            ui.add_space(if self.pack.tab == 0 && managed {
                64.
            } else if self.pack.tab == 0 && self.pack.inactive.is_some() {
                48.
            } else {
                32.
            });
            Ok(())
        })
    }
}

#[cfg(test)]
impl Desktop {
    // Render real before/after reviews, including a snapshot that predates a world.
    fn fixture_change(&mut self, name: &str) -> Result<()> {
        use crate::desktop::sample_pack;
        let item = self.selected()?.clone();
        let root = item.root()?;
        let job = crate::job::Job::default();
        if name == "pack-restore-world" {
            std::fs::write(root.dir("world")?.child("level.dat")?, b"before")?;
        }
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("Example.mrpack");
        sample_pack::create(
            &file,
            "1.2.3",
            &[("config/clouds.toml", "clear"), ("mods/Snow.jar", "snow")],
        )?;
        let before = sample_pack::review(&root, &file, &self.hub.web)?.apply(
            &self.hub.web,
            &Default::default(),
            false,
            &job,
        )?;
        std::fs::write(root.child("config/clouds.toml")?, b"rain")?;
        self.refresh_pack();
        if name.starts_with("pack-update-") {
            let file = self.profile.root.child("next.mrpack")?;
            sample_pack::create(
                &file,
                "1.3.0",
                &[
                    ("config/clouds.toml", "snow"),
                    ("mods/Spring.jar", "spring"),
                ],
            )?;
            std::fs::write(root.child("mods/Snow.jar")?, b"custom")?;
            let plan = sample_pack::review(&root, &file, &self.hub.web)?;
            self.choose_pack(remote::local(&file, &job)?, false)?;
            self.begin_review(item, plan)?;
            if name == "pack-update-choices" {
                self.pack.file_browser.open = true;
            }
            return Ok(());
        }
        if name.starts_with("pack-restore-") {
            let saved = before.context("Missing fixture restore point")?;
            std::fs::write(root.dir("world")?.child("level.dat")?, b"after")?;
            self.pack.rollback = name != "pack-restore-backups";
            self.pack.restore = Some(Arc::new(plan::RestorePoint::inspect(
                &root,
                &saved.name,
                &job,
            )?));
            return Ok(());
        }
        self.pack.tab = 2;
        let action = Review::remove(&root, Kind::Server, name == "pack-review-remove", &job)?;
        self.begin_review(item, action)
    }
    pub(in crate::desktop) fn fixture_lifecycle(&mut self, name: &str) -> Result<()> {
        self.go(Page::Modpack);
        if matches!(
            name,
            "pack-review-remove"
                | "pack-update-summary"
                | "pack-update-choices"
                | "pack-review-detach"
                | "pack-restore-world"
                | "pack-restore-empty"
                | "pack-restore-backups"
        ) {
            return self.fixture_change(name);
        }
        if matches!(
            name,
            "pack-inspection"
                | "pack-plan"
                | "pack-conflicts"
                | "pack-files-expanded"
                | "new-inspection"
                | "new-advice"
                | "new-advice-files"
                | "repair-advice"
                | "new-plan"
        ) {
            return self.fixture_review(name);
        }
        self.pack.tab = match name.split_once('-').map(|(_, v)| v) {
            Some("versions") => 1,
            Some("actions") => 2,
            Some("history") => 3,
            _ => 0,
        };
        if matches!(
            name,
            "pack-install" | "pack-files" | "pack-browser" | "pack-github"
        ) {
            self.start_source(name == "pack-files");
            self.pack.choosing = matches!(name, "pack-browser" | "pack-github");
            self.pack.mode = usize::from(name == "pack-github");
        }
        if matches!(name, "pack-project" | "pack-filters" | "pack-results") {
            self.start_source(false);
            self.pack.choosing = true;
            self.pack.mode = 0;
            self.fixture_catalog(name);
        }
        if matches!(
            name,
            "pack-releases"
                | "pack-assets"
                | "pack-asset"
                | "alpenglow-pack"
                | "pack-terrafirmagreg"
        ) {
            self.start_source(false);
            self.fixture_github(name)?;
        }
        if matches!(name, "pack-managed" | "pack-bell" | "pack-notes")
            || name.starts_with("managed-")
        {
            let source = Source {
                title: "Test Pack".into(),
                version: "1.0.0".into(),
                identity: Identity::Github {
                    repository_id: "1".into(),
                    github_owner: "sample".into(),
                    github_repo: "example".into(),
                    release_id: "12".into(),
                    selected_asset_ids: vec!["1234".into()],
                    artifact_set_digest: "f".repeat(64),
                },
                meta: Default::default(),
            };
            let rt = Runtime::new("1.21.1", "fabric", "0.16.12")?;
            let entries = (0..10)
                .map(|i| {
                    let path = format!("mods/mod-{i}.jar");
                    (
                        path.clone(),
                        state::Owned {
                            path,
                            hash: "a".repeat(64),
                            bytes: 123,
                            preserve: false,
                            kept_pack_hash: None,
                            seed: false,
                        },
                    )
                })
                .collect();
            self.pack.paired = Some(Descriptor::unpaired(&source, &rt, &[])?);
            self.pack.current = Some(Arc::new(Installed {
                source: Some(source),
                runtime: rt,
                descriptor: None,
                optional: vec![],
                entries,
                installed_at: "2026-12-18T12:30:00.000Z".into(),
                revision: 1,
                manifest: None,
                lwjgl: None,
            }));
        }
        if matches!(
            name,
            "pack-detached" | "pack-retained" | "pack-inactive" | "pack-points" | "pack-no-points"
        ) {
            let rt = Runtime::new("1.21.1", "fabric", "0.16.12")?;
            self.pack.inactive = Some(serde_json::json!({
                "source":{"title":"Test Pack","provider":"github","version":"1.0.0"},
                "runtime":rt,"lifecycleMode":"detached","managedFileCount":10,"contentRevision":1,"installedAt":"2026-12-18T12:30:00Z"
            }));
            self.pack.tab = match name {
                "pack-retained" => 3,
                _ => 0,
            };
            self.pack.history = vec![
                serde_json::json!({"kind":"detach","sourceRevision":1,"targetRevision":2,"sourceRuntime":rt,"timestamp":"2026-12-18T12:30:00Z","safetyPoint":"point1"}),
                serde_json::json!({"kind":"install","sourceRevision":0,"targetRevision":1,"timestamp":"2026-12-17T12:30:00Z"}),
            ];
            self.pack.rollback = matches!(name, "pack-points" | "pack-no-points");
            if name == "pack-points" {
                self.pack.points.push(backup::Backup {
                    revision: String::new(),
                    name: "point1".into(),
                    scope: backup::Scope::Full,
                    size: 500,
                    timestamp: chrono::DateTime::parse_from_rfc3339("2026-12-18T12:30:00Z")?
                        .timestamp_millis(),
                    automatic: false,
                    trigger: "pre-update".into(),
                });
            }
        }
        if name == "pack-history" {
            self.pack.history = vec![
                serde_json::json!({"kind":"files-only","title":"Shared configs","timestamp":"2026-12-18T12:30:00Z"}),
            ];
        }
        if name == "managed-history" {
            self.pack.history = vec![
                serde_json::json!({"kind":"install","title":"Test Pack","version":"1.0.0","targetRevision":1,"timestamp":"2026-12-18T12:30:00Z"}),
            ];
        }
        if matches!(name, "pack-bell" | "pack-notes") {
            self.fixture_notice(name)?;
        }
        Ok(())
    }
}
