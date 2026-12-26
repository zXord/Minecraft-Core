use super::*;
use crate::profile::legacy::{self, Candidate, Status};

const PROMPT_SEEN: &str = "legacyImportPromptSeen";

impl Desktop {
    pub(in crate::desktop) fn legacy_source(profile: &Root) -> Option<Root> {
        // Never read the user's original setup from an isolated --profile,
        // preview, or alpha session.
        let roaming = Root::open(&std::path::PathBuf::from(std::env::var_os("APPDATA")?)).ok()?;
        if native::PROFILE != "Minecraft Core Rust"
            || !crate::storage::same_path(&roaming.child(native::PROFILE).ok()?, profile.path())
        {
            return None;
        }
        let old = Root::open(&roaming.child("Minecraft Core").ok()?).ok()?;
        old.child(legacy::FILE).ok()?.is_file().then_some(old)
    }

    pub(in crate::desktop) fn set_legacy_source(&mut self, source: Root) {
        self.legacy_prompt_pending = !self.legacy_prompt_seen()
            && legacy::has_unlisted(&source, &self.profile.data.instances).unwrap_or(false);
        self.legacy_source = Some(source);
    }

    fn legacy_prompt_seen(&self) -> bool {
        self.settings()
            .extra
            .get(PROMPT_SEEN)
            .is_some_and(|v| v == true)
    }

    pub(in crate::desktop) fn offer_legacy_import(&mut self, ctx: &Context) {
        if !self.legacy_prompt_pending
            || self.busy()
            || self.confirm.is_some()
            || self.recovery.is_some()
            || self.preferences.open
            || self.sidebar
            || self.notifications_open
            || self.updates.popup
            || self.downloads.visible()
            || self.logger_open()
            || egui::Popup::is_any_open(ctx)
        {
            return;
        }
        self.legacy_prompt_pending = false;
        self.confirm = Some(Confirm {
            kind: Confirmation::Standard,
            title: "We found your previous profiles".into(),
            body: "Would you like to bring them into Core Launcher?".into(),
            button: "Review profiles".into(),
            focus_before: None,
            opened: false,
            action: ConfirmAction::Choice {
                secondary: "Skip",
                apply: Box::new(Self::choose_legacy_import),
            },
        });
    }

    pub(in crate::desktop) fn choose_legacy_import(&mut self, review: bool) -> Result<()> {
        self.legacy_prompt_pending = false;
        if !self.legacy_prompt_seen() {
            self.profile
                .edit(|data| {
                    data.settings.extra.insert(PROMPT_SEEN.into(), true.into());
                    Ok(())
                })
                .context("Could not save the import preference")?;
        }
        if review {
            self.preferences.open = false;
            self.find_legacy();
        }
        Ok(())
    }

    fn find_legacy(&mut self) {
        let Some(source) = self.legacy_source.clone() else {
            return;
        };
        self.rename = None;
        self.drag = None;
        self.sidebar = false;
        self.run(
            "Checking Minecraft Core folders",
            move |hub, job| legacy::scan(&source, &hub.profile, &hub.instances(), &job),
            |app, rows| {
                app.legacy_rows = Some(rows);
                app.sidebar = true;
                Ok(())
            },
        );
    }

    pub(super) fn legacy_list(&mut self, ui: &mut Ui, list: Rect, footer: Rect) {
        let Some(rows) = &self.legacy_rows else {
            return;
        };
        let enabled = !self.busy();
        let mut selected = None;
        let hint = if rows.is_empty() {
            "No previous profiles found."
        } else {
            "Add folders in place. No files are copied."
        };
        left(
            ui,
            list.left_top() + vec2(0., 7.),
            hint,
            regular(14.),
            LIGHT,
        );
        let body = at(
            list.left(),
            list.top() + 33.,
            list.width(),
            list.height() - 33.,
        );
        scroll_box(ui, body, "legacy-list", |ui| {
            for (index, entry) in rows.iter().enumerate() {
                let r = row(ui, 96.);
                surface(ui, r, 12, PANEL, Stroke::new(1_f32, LINE));
                let a = r.shrink(13.);
                let can_add = matches!(entry.status, Status::Ready | Status::Setup);
                let w = if can_add { a.width() - 85. } else { a.width() };
                truncate(
                    ui,
                    at(a.left(), a.top(), w, 25.),
                    entry.name(),
                    bold(16.),
                    WHITE,
                    Align::Min,
                );
                let role = if entry.kind() == Kind::Server {
                    "Server"
                } else {
                    "Client"
                };
                let state = match entry.status {
                    Status::Ready if entry.kind() == Kind::Client => "Needs an invite",
                    Status::Ready => "Ready",
                    Status::Setup => "Setup unfinished",
                    Status::Added => "Already listed",
                    Status::Missing => "Folder missing",
                    Status::Unavailable => "Check folder",
                };
                let color = if matches!(
                    entry.status,
                    Status::Missing | Status::Unavailable | Status::Setup
                ) {
                    WARN
                } else {
                    LIGHT
                };
                truncate(
                    ui,
                    at(a.left(), a.top() + 23., w, 24.),
                    &format!("{role}  ·  {state}"),
                    regular(14.),
                    color,
                    Align::Min,
                );
                let p = at(a.left(), a.bottom() - 22., a.width(), 22.);
                let path = entry.path().display().to_string();
                path_label(ui, p, &path, 13., DIM);
                ui.interact(p, ui.id().with(("old-path", index)), egui::Sense::hover())
                    .on_hover_text(path);
                if can_add {
                    let button = at(a.right() - 78., a.top() + 2., 78., 40.);
                    let text = if entry.status == Status::Setup {
                        "Set up"
                    } else {
                        "Add"
                    };
                    let response =
                        hit_id(ui, Id::new(("legacy-row", index)), button, text, enabled);
                    if ActionStyle::Secondary.paint(ui, response, text, None, enabled, 15.) {
                        selected = Some(entry.clone());
                    }
                }
                row(ui, 9.);
            }
        });
        if let Some(candidate) = selected {
            self.review_legacy(candidate);
        }
        if ActionStyle::Secondary.button(ui, footer, None, "Done", enabled, 16.) {
            self.legacy_rows = None;
            self.sidebar = false;
        }
    }

    fn review_legacy(&mut self, candidate: Candidate) {
        let setup = candidate.status == Status::Setup;
        self.confirm(
            Confirmation::Standard,
            if setup {
                "Continue server setup?"
            } else if candidate.kind() == Kind::Server {
                "Add this server?"
            } else {
                "Add this client?"
            },
            format!(
                "“{}”\n{}\n\n{}",
                candidate.name(),
                candidate.path().display(),
                candidate.note()
            ),
            if setup {
                "Continue setup"
            } else {
                "Add to list"
            },
            move |app| {
                let item = candidate.verify(&app.profile)?;
                if setup {
                    app.legacy_rows = None;
                    app.start_setup(Page::Method);
                    return app.folder_selected(item.path, Kind::Server);
                }
                app.profile.edit(|d| {
                    d.instances.push(item);
                    Ok(())
                })?;
                if app.instance.is_none() {
                    // Loading the first profile normally closes the drawer. Keep
                    // the review open so the rest can be added in the same visit.
                    let rows = app.legacy_rows.take();
                    app.reload();
                    app.legacy_rows = rows;
                    app.sidebar = true;
                } else {
                    app.hub.update(&app.profile.data.instances);
                }
                if let Some(rows) = &mut app.legacy_rows {
                    for entry in rows
                        .iter_mut()
                        .filter(|row| crate::storage::overlaps(row.path(), candidate.path()))
                    {
                        entry.status = Status::Added;
                    }
                }
                app.notify("Added to Profiles & servers.");
                Ok(())
            },
        );
    }
}
