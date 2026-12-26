use super::*;
use egui::{Rect, Stroke};

mod review;
mod status;
pub(super) use status::{error as issue, meter};

const EDGE: Color32 = BORDER;

pub(super) fn option_button(
    ui: &mut Ui,
    r: Rect,
    label: &str,
    primary: bool,
    enabled: bool,
) -> bool {
    pack_button(ui, r, label, primary, enabled)
}

pub(super) fn copy(ui: &mut Ui, text: &str) {
    let h = lines_height(ui, ui.available_width(), text, regular(16.), 24.);
    let r = row(ui, h);
    paragraph(ui, r, text, regular(16.), DIM, 24., false);
    row(ui, 8.);
}

fn problem_list(ui: &mut Ui, problems: &[state::ClientProblem]) {
    const ROW: f32 = 39.;
    row(ui, 6.);
    if problems.len() > 3 {
        copy(ui, &format!("{} files to review", problems.len()));
    }
    egui::ScrollArea::vertical()
        .id_salt("client-pack-problems")
        .min_scrolled_height(3. * ROW)
        .max_height(3. * ROW)
        .auto_shrink([false, true])
        .show_rows(ui, ROW, problems.len(), |ui, visible| {
            for i in visible {
                let item = &problems[i];
                let r = row(ui, ROW).shrink2(vec2(0., 1.));
                surface(ui, r, 6, DARK, Stroke::NONE);
                let (label, tint) = if item.missing {
                    ("Missing", ERROR)
                } else {
                    ("Changed", WARN)
                };
                left(
                    ui,
                    r.left_center() + vec2(14., 0.),
                    label,
                    medium(15.),
                    tint,
                );
                let text = at(r.left() + 108., r.top(), r.width() - 126., r.height());
                path_label(ui, text, &item.path, 15., WHITE);
                ui.interact(r, ui.id().with(i), egui::Sense::hover())
                    .on_hover_text(&item.path);
            }
        });
    row(ui, 5.);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Requirement {
    None,
    Unknown,
    Offline,
    Unpaired,
    Install,
    Update,
    Missing,
    Modified,
    Incomplete,
    Ready,
}

impl Desktop {
    fn requirement(&self) -> Requirement {
        use Requirement::*;
        if self.standalone() {
            return None;
        }
        let info = &self.friend.info;
        if self.friend.session.is_none() {
            return if self.friend.paired() && !self.friend.managed {
                Offline
            } else {
                Unknown
            };
        }
        if info.get("clientModpack").is_none()
            || !info["clientModpackError"].is_null()
            || self.pack.error.is_some()
        {
            return Unknown;
        }
        if info["clientModpack"].is_null() {
            return if self.friend.managed { Missing } else { None };
        }
        if info["clientModpack"]["status"] == "unpaired" {
            return Unpaired;
        }
        if info["clientModpack"]["status"] != "ready" {
            return Unknown;
        }
        if !self.friend.managed {
            return Install;
        }
        if self
            .pack
            .current
            .as_ref()
            .and_then(|p| p.descriptor.as_ref())
            .is_some_and(|descriptor| {
                serde_json::to_value(descriptor).ok().as_ref() != Some(&info["clientModpack"])
            })
        {
            return Update;
        }
        if !self.friend.pack_problems.is_empty() {
            return Modified;
        }
        if self.friend.verified && self.friend.ready() {
            Ready
        } else {
            Incomplete
        }
    }

    pub(in crate::desktop) fn pack_allows_play(&self) -> bool {
        match self.requirement() {
            Requirement::None => true,
            Requirement::Ready => self.pack.review.is_none() && self.pack.client_issue.is_none(),
            _ => false,
        }
    }
    pub(in crate::desktop) fn can_offer_pack(&self) -> bool {
        matches!(
            self.requirement(),
            Requirement::Install | Requirement::Update
        ) && self.pack.review.is_none()
            && self.pack.client_issue.is_none()
            && self.matching_task().is_none()
    }
    pub(in crate::desktop) fn download_source(&self) -> Option<String> {
        if self.friend.source() == control::Source::Server {
            Some("Download from your server".into())
        } else {
            self.pack_origin().map(|v| format!("Download from {v}"))
        }
    }
    pub(in crate::desktop) fn pack_origin(&self) -> Option<String> {
        use remote::Companion;
        let direct = if self.pack.review.is_some() {
            self.pack
                .selected
                .as_ref()
                .is_some_and(|s| s.bundle.delivery.is_some())
        } else {
            self.friend.source() == control::Source::Server
        };
        if direct {
            return Some(format!("Server · {} pack", self.friend.publisher()));
        }
        match self.client_descriptor().ok()?.source? {
            Companion::Github {
                github_owner,
                github_repo,
                ..
            } => Some(format!("GitHub · {github_owner}/{github_repo}")),
            Companion::Modrinth { project_id, .. } => Some(format!("Modrinth · {project_id}")),
        }
    }

    pub(in crate::desktop) fn client_content_blocked(&self) -> bool {
        match self.requirement() {
            Requirement::None | Requirement::Offline | Requirement::Ready => false,
            Requirement::Unknown => !self.friend.managed,
            _ => true,
        }
    }
    pub(in crate::desktop) fn client_pack_panel(&mut self, ui: &mut Ui) -> Result<()> {
        if let Some(task) = self.matching_task() {
            status::progress(ui, task);
            return Ok(());
        }
        let state = self.requirement();
        if matches!(state, Requirement::None | Requirement::Offline) {
            return Ok(());
        }
        let missing_invite =
            state == Requirement::Unknown && self.friend.session.is_none() && !self.friend.paired();
        let (heading, message) = match state {
            Requirement::None | Requirement::Offline => unreachable!(),
            Requirement::Unknown if missing_invite => ("Add a server invite", ""),
            Requirement::Unknown if self.friend.session.is_none() => {
                ("Reconnect to check the pack", "")
            }
            Requirement::Unknown => ("Can’t check the pack", ""),
            Requirement::Install => ("Get the client pack", ""),
            Requirement::Update => ("Update the client pack", ""),
            Requirement::Unpaired => (
                "Waiting for the host",
                "Ask the host to pair a client pack in Invite players.",
            ),
            Requirement::Missing => (
                "Client pack unavailable",
                "The server no longer offers a client pack. Your files are still here.",
            ),
            Requirement::Modified => ("Client pack needs repair", ""),
            Requirement::Incomplete => (
                "Missing files",
                "Review the pack to restore the missing files.",
            ),
            Requirement::Ready => ("Client pack ready", ""),
        };
        let enabled = !self.busy();
        let can_review = matches!(
            state,
            Requirement::Install
                | Requirement::Update
                | Requirement::Modified
                | Requirement::Incomplete
        );
        let detach = state == Requirement::Missing
            && management::required_runtime(&self.friend.info).is_ok();
        let keeping = detach
            && self
                .pack
                .review
                .as_ref()
                .is_some_and(|p| p.action == Action::Detach);
        let review = can_review
            && self
                .pack
                .review
                .as_ref()
                .is_some_and(|p| p.action != Action::Detach);
        let version = self.friend.info["clientModpack"]["serverVersion"]
            .as_str()
            .unwrap_or("");
        let title = if keeping {
            "Keep all your files?"
        } else if review {
            "Review changes"
        } else {
            heading
        };
        row(ui, 8.);
        let r = row(ui, 46.);
        glyph(ui, r.left_center() + vec2(18., 0.), Icon::Box, 31., WHITE);
        truncate(
            ui,
            at(r.left() + 46., r.top(), r.width() - 46., r.height()),
            title,
            bold(25.),
            WHITE,
            Align::Min,
        );
        if let Some(origin) = self.pack_origin() {
            let info = if matches!(
                state,
                Requirement::Ready | Requirement::Modified | Requirement::Incomplete
            ) || review
            {
                format!("{origin}   ·   {version}")
            } else {
                self.download_source()
                    .map(|s| format!("{s}   ·   {version}"))
                    .unwrap_or(origin)
            };
            let mut r = if review {
                at(r.left() + 254., r.top(), r.width() - 254., r.height())
            } else {
                row(ui, 32.)
            };
            if !review && !keeping && self.friend.direct_allowed() {
                let button = at(r.right() - 180., r.top() - 2., 180., 36.);
                r.max.x = button.left() - 8.;
                if ActionStyle::Quiet.button(
                    ui,
                    button,
                    None,
                    self.friend.switch_label(),
                    enabled,
                    15.,
                ) {
                    self.switch_source()?;
                }
            }
            truncate(
                ui,
                r,
                &info,
                medium(16.),
                LIGHT,
                if review { Align::Max } else { Align::Min },
            );
            ui.interact(r, ui.id().with("matching-origin"), egui::Sense::hover())
                .on_hover_text(info);
        }
        if let Some(error) = self.pack.client_issue.as_ref().or(self.pack.error.as_ref()) {
            status::error(ui, error);
        }
        if !message.is_empty() && !review && !keeping {
            copy(ui, message);
        }
        if state == Requirement::Modified && !review {
            problem_list(ui, &self.friend.pack_problems);
        }
        row(ui, 9.);
        if keeping {
            return self.keep_client_files(ui);
        } else if review {
            return self.matching_review(ui);
        } else {
            let r = row(ui, 43.);
            let mut x = r.left();
            if detach {
                if option_button(
                    ui,
                    at(x, r.top(), 262., r.height()),
                    "Manage mods separately",
                    false,
                    enabled && !self.hub.active(&self.id()),
                ) {
                    self.discard_client_review();
                    self.review_removal(false)?;
                }
                x += 273.;
            }
            if can_review {
                if option_button(
                    ui,
                    at(x, r.top(), 190., r.height()),
                    if matches!(state, Requirement::Modified | Requirement::Incomplete) {
                        "Review repair"
                    } else {
                        "Download & review"
                    },
                    true,
                    enabled,
                ) {
                    self.match_pack()?;
                }
                x += 201.;
            }
            if matches!(state, Requirement::Ready | Requirement::Modified) {
                if option_button(
                    ui,
                    at(x, r.top(), 137., r.height()),
                    "Verify files",
                    false,
                    enabled,
                ) {
                    self.verify_requirement(true)?;
                }
                x += 148.;
            }
            let action = if missing_invite {
                "Add invite"
            } else if self.friend.session.is_none() {
                "Reconnect"
            } else {
                "Refresh"
            };
            if option_button(
                ui,
                at(x, r.top(), 129., r.height()),
                action,
                state == Requirement::Unknown,
                enabled,
            ) {
                if self.friend.session.is_some() {
                    self.verify_requirement(false)?;
                } else if self.friend.paired() {
                    self.reconnect();
                } else {
                    self.connection_settings();
                }
            }
        }
        let line = row(ui, 27.);
        rule(ui, line.left(), line.center().y, line.width(), EDGE);
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_matching(&mut self, name: &str) -> Result<()> {
        use crate::packs::{input, remote::Companion};
        use std::io::Write;
        let tmp = tempfile::tempdir()?;
        let client = self.selected()?.clone();
        let dest = client.root()?;
        let file = tmp.path().join("example.mrpack");
        let opts = zip::write::SimpleFileOptions::default();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&file)?);
        zip.start_file("modrinth.index.json", opts)?;
        serde_json::to_writer(
            &mut zip,
            &serde_json::json!({"formatVersion":1,"game":"minecraft","versionId":"1.2.0","name":"Test",
            "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.0"},"files":[]}),
        )?;
        for path in ["mods/required.jar", "config/new.toml", "config/test.cfg"] {
            zip.start_file(format!("overrides/{path}"), opts)?;
            zip.write_all(b"pack")?;
        }
        if name == "match-memory" {
            for i in 1..274 {
                zip.start_file(format!("overrides/mods/test-{i:03}.jar"), opts)?;
                zip.write_all(b"mod")?;
            }
        }
        drop(zip.finish()?);
        std::fs::write(dest.dir("config")?.child("test.cfg")?, b"mine")?;
        let job = crate::job::Job::default();
        let mut bundle = input::inspect(&file, Kind::Client, &job)?;
        bundle.optional.push(input::Choice {
            id: "opt1".into(),
            path: "Optional utilities".into(),
        });
        let descriptor = Descriptor {
            schema_version: 1,
            status: "ready".into(),
            server_fingerprint: "ff".repeat(32),
            server_version: "1.2.0".into(),
            source: Some(Companion::Modrinth {
                project_id: "abc".into(),
                version_id: "v1".into(),
            }),
            runtime: bundle.runtime.clone(),
            artifact_sha256: Some(bundle.sha256.clone()),
        };
        if matches!(name, "match-switch" | "match-keep") {
            let path = "mods/required.jar";
            let file = dest.dir("mods")?.child("required.jar")?;
            std::fs::write(&file, b"pack")?;
            crate::storage::write_json(
                &dest.child(state::CLIENT)?,
                &serde_json::json!({
                    "schemaVersion":1,"descriptor":descriptor, "optionalFileIds":[],
                    "entries":[{"path":path,"pathKey":path,"sha256":crate::storage::sha256(&file)?,
                        "size":"4","policy":"managed"}]
                }),
            )?;
            self.friend.info["clientModpack"] = Value::Null;
            self.friend.managed = true;
            self.refresh_pack();
            if name == "match-keep" {
                self.begin_review(client, Review::remove(&dest, Kind::Client, false, &job)?)?;
            }
            return Ok(());
        }
        let source = Source {
            identity: Identity::Modrinth {
                project_id: "abc".into(),
                version_id: "v1".into(),
                artifact_set_digest: "ab".repeat(32),
            },
            title: "Test".into(),
            version: "1.2.0".into(),
            meta: Default::default(),
        };
        self.friend.info["clientModpack"] = serde_json::to_value(&descriptor)?;
        self.friend.files = crate::client::GameFiles::Ready;
        if name == "alpenglow-play" {
            self.friend.info["clientModpack"]["serverVersion"] = "2.4.1".into();
            self.friend.info["clientModpack"]["source"] =
                serde_json::to_value(Companion::Github {
                    repository_id: "123".into(),
                    github_owner: "sample".into(),
                    github_repo: "Pinevale".into(),
                    release_id: "23".into(),
                    asset_id: "50".into(),
                })?;
        }
        self.friend.managed = matches!(name, "match-ready" | "alpenglow-play");
        self.friend.verified = self.friend.managed;
        if matches!(name, "paired-update" | "paired-choices") {
            let mut before = descriptor.clone();
            before.server_version = "1.1.0".into();
            before.server_fingerprint = "ea".repeat(32);
            let path = "config/test.cfg";
            std::fs::write(dest.child("config/new.toml")?, b"personal")?;
            crate::storage::write_json(
                &dest.child(state::CLIENT)?,
                &serde_json::json!({
                    "schemaVersion":1,"descriptor":before,"optionalFileIds":[],
                    "entries":[{"path":path,"pathKey":path,"sha256":"bc".repeat(32),"size":"3","policy":"managed"}]
                }),
            )?;
            self.friend.managed = true;
            self.refresh_pack();
        }
        if !matches!(name, "match-needed" | "match-ready" | "alpenglow-play") {
            let selected = Selected { bundle, source };
            let review = Review::client(&dest, &selected, &descriptor, &[], &self.hub.web, &job)?;
            self.choose_pack(selected, false)?;
            self.begin_review(client, review)?;
            if name == "paired-choices" {
                self.pack.file_browser.open = true;
            }
            if name == "match-memory" {
                self.pack.memory = memory::Choice::bounded(
                    274,
                    &control::Client::default(),
                    true,
                    32 << 30,
                    20 << 30,
                );
            }
            if name == "match-expanded" {
                self.pack.expanded_sections.insert("Additions".into());
            }
        }
        Ok(())
    }
}
