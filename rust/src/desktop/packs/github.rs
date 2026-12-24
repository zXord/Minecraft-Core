use super::*;
use egui::{Rect, Stroke};
use lifecycle::{date, panel, right_button, strip};
use remote::FileRole;

#[derive(Default)]
pub(super) struct History {
    pub release: Option<Arc<Release>>,
    choice: Option<String>,
    pub remember: bool,
    details: bool,
    expanded: bool,
    more: bool,
    error: Option<String>,
    pub linked: Option<String>,
    pub approved: bool,
    pub(super) focus_link: bool,
    listed: bool,
}
impl History {
    pub(super) fn open(&mut self, next: &Release, installed: Option<&Installed>, side: Kind) {
        let suggested = installed
            .and_then(|pack| pack.source.as_ref())
            .and_then(|source| {
                if let Identity::Github { repository_id, .. } = &source.identity
                    && repository_id == &next.repository.id
                {
                    next.suggested(source.meta.get("assetPattern")?)
                } else {
                    None
                }
            });
        let suggested = suggested.filter(|id| next.server_choice(id).is_ok());
        self.remember = suggested.is_some();
        self.choice = if side == Kind::Client {
            next.suggested_personal()
        } else {
            suggested.or_else(|| next.suggested_server())
        };
        self.expanded = self.choice.is_none();
        self.listed = true;
        self.release = Some(Arc::new(next.clone()));
        self.details = false;
    }
}

fn release_title(release: &Release) -> &str {
    let tag = release.tag.trim();
    let title = release.pack_title();
    let separator = [' ', '-', '_', '.'];
    if let Some(prefix) = title.strip_suffix(tag)
        && prefix.ends_with(separator)
        && !prefix.trim_end_matches(separator).is_empty()
    {
        return prefix.trim_end_matches(separator);
    }
    title
}

// The suffix often distinguishes serverpack.zip from multimc.zip. Preserve
// both ends and expose the original name on hover even in small windows.
fn archive_name(ui: &Ui, r: Rect, text: &str, tag: &str, mut font: egui::FontId, color: Color32) {
    let room = (r.width() - 4.).max(1.);
    let full = width(ui, text, font.clone());
    if full > room {
        font.size = (font.size * room / full).max(14.).min(font.size);
    }
    if width(ui, text, font.clone()) <= room {
        truncate(ui, r, text, font, color, Align::Min);
        return;
    }
    let delimiters = ['-', '_', ' ', '.'];
    if !tag.is_empty()
        && let Some((prefix, suffix)) = text.split_once(tag)
        && prefix.ends_with(delimiters)
        && suffix.starts_with(delimiters)
        && !suffix.starts_with('.')
    {
        let prefix = prefix.trim_end_matches(delimiters);
        let suffix = suffix.trim_start_matches(delimiters);
        for short in [prefix, prefix.split(delimiters).next().unwrap_or_default()] {
            let label = format!("{short}…{suffix}");
            if !short.is_empty() && width(ui, &label, font.clone()) <= room {
                truncate(ui, r, &label, font, color, Align::Min);
                return;
            }
        }
    }
    let ends: Vec<char> = text.chars().collect();
    let candidate = |length: usize| {
        let start = length * 2 / 5;
        let tail = ends.len() - (length - start);
        ends[..start]
            .iter()
            .copied()
            .chain(['…'])
            .chain(ends[tail..].iter().copied())
            .collect::<String>()
    };
    let (mut low, mut high) = (0, ends.len());
    while low + 1 < high {
        let n = (low + high) / 2;
        if width(ui, &candidate(n), font.clone()) <= room {
            low = n;
        } else {
            high = n;
        }
    }
    truncate(ui, r, &candidate(low), font, color, Align::Min);
}

fn badge(ui: &Ui, r: Rect, label: &str, color: Color32) {
    surface(
        ui,
        r,
        14,
        BUTTON,
        Stroke::new(1_f32, color.gamma_multiply(0.38)),
    );
    mid(ui, r.center(), label, regular(12.48), color);
}
pub(super) fn change(old: &str, new: &str) -> Result<Action> {
    let time = |s: &str| {
        chrono::DateTime::parse_from_rfc3339(s).context(
            "Cannot verify the release dates. Use Switch modpack to review another source.",
        )
    };
    match time(new)?.cmp(&time(old)?) {
        std::cmp::Ordering::Greater => Ok(Action::Update),
        std::cmp::Ordering::Less => Ok(Action::Downgrade),
        std::cmp::Ordering::Equal => anyhow::bail!(
            "The release dates are identical. Use Switch modpack to review another source."
        ),
    }
}
fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024. || unit == "GB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                if n.fract() < 0.05 {
                    format!("{n:.0} {unit}")
                } else {
                    format!("{n:.1} {unit}")
                }
            };
        }
        n /= 1024.;
    }
    bytes.to_string()
}
fn row_style(
    ui: &mut Ui,
    r: Rect,
    heading: &str,
    detail: &str,
    enabled: bool,
    chosen: bool,
) -> bool {
    let res = hit(ui, r, heading, enabled);
    let border = if chosen || res.hovered() {
        MUTED
    } else {
        BUTTON
    };
    surface(
        ui,
        r,
        9,
        if chosen { PANEL } else { tint(PANEL, &res) },
        Stroke::new(1_f32, border),
    );
    if chosen {
        surface(
            ui,
            at(r.left(), r.top() + 3., 4., r.height() - 6.),
            2,
            border,
            Stroke::NONE,
        );
    }
    let p = r.min + vec2(14., 14.);
    truncate(
        ui,
        at(p.x, p.y, r.width() - 206., 24.),
        heading,
        bold(16.),
        WHITE,
        Align::Min,
    );
    truncate(
        ui,
        at(p.x, p.y + 24., r.width() - 206., 24.),
        detail,
        regular(16.),
        MP_FADE,
        Align::Min,
    );
    if !enabled {
        surface(ui, r, 9, Color32::from_black_alpha(36), Stroke::NONE);
    }
    let click = res.clicked();
    focus(ui, &res);
    res.on_hover_text(heading);
    click
}

impl Desktop {
    pub(super) fn load_releases(&mut self, page: usize) -> Result<()> {
        let gh = Github::parse(self.pack.url.trim())?;
        let explicit = gh.tag.is_some();
        self.pack.github.error = None;
        let expected = if self.pack.versions {
            match self.pack.history_source()?.identity {
                Identity::Github { repository_id, .. } => Some(repository_id),
                _ => None,
            }
        } else {
            None
        };
        self.run(
            "Loading GitHub releases",
            move |hub, _| Ok(gh.releases(&hub.web, page)),
            move |app, result| {
                // Keep focus in the list's link field when the user edits it.
                app.pack.github.listed = true;
                let releases = match result {
                    Ok(releases) => releases,
                    Err(error) => {
                        app.pack.github.error = Some(format!("{error:#}"));
                        return Ok(());
                    }
                };
                if let Some(id) = expected {
                    ensure!(
                        releases.iter().all(|r| r.repository.id == id),
                        "The GitHub repository changed. Use Switch modpack to review another source."
                    );
                }
                let side = app.pack_side();
                let pack = &mut app.pack;
                if page == 1 {
                    pack.releases.clear();
                }
                pack.github.more = !explicit && releases.len() >= 30 && page < 100;
                pack.page = page;
                for release in releases {
                    if !pack.releases.iter().any(|stored| stored.id == release.id) {
                        pack.releases.push(release);
                    }
                }
                if page == 1 && !pack.versions && pack.github.release.is_none()
                    && let Some(next) = pack.releases.iter()
                        .find(|r| explicit || !r.prerelease || pack.include_prerelease)
                {
                    if explicit && next.prerelease {
                        pack.include_prerelease = true;
                    }
                    pack.github.open(next, pack.current.as_deref(), side);
                }
                Ok(())
            },
        );
        Ok(())
    }
    fn change_source(&mut self, ui: &mut Ui, top: Rect) -> bool {
        if scene::back(ui, top, self.browser_back_label(), !self.busy()) {
            self.leave_browser();
            return true;
        }
        false
    }
    fn gh_landing(&mut self, ui: &mut Ui) -> Result<()> {
        let s = scene::scale(ui);
        let heading = 152. * s;
        let height = 190.
            + if self.pack.github.linked.is_some() {
                32.
            } else {
                0.
            };
        let block = scene::stage(ui, (795. * s).clamp(625., 913.), heading + height);
        if self.change_source(ui, at(block.left(), block.top(), 228., 44.)) {
            return Ok(());
        }
        let title = at(
            block.left(),
            block.top() + 42.,
            block.width(),
            heading - 50.,
        );
        scene::title(ui, title, "GitHub releases", 68. * s);
        let panel = at(block.left(), block.top() + heading, block.width(), height);
        scene::glass(ui, panel, 22);
        surface(
            ui,
            panel.shrink(1.),
            21,
            Color32::from_rgba_unmultiplied(4, 15, 28, 78),
            Stroke::NONE,
        );
        child(ui, panel.shrink2(vec2(24., 18.)), "github-entry", |ui| {
            self.gh_address(ui)
        })
    }
    fn gh_controls(&mut self, ui: &mut Ui) -> Result<()> {
        let top = row(ui, 44.);
        if self.change_source(ui, top) {
            return Ok(());
        }
        let header = row(ui, 75.);
        glyph(
            ui,
            header.left_center() + vec2(19., 0.),
            Icon::Github,
            36.,
            WHITE,
        );
        left(
            ui,
            header.left_center() + vec2(52., 0.),
            "GitHub releases",
            bold(31.),
            WHITE,
        );
        self.gh_address(ui)
    }
    fn gh_address(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = !self.busy();
        let address = row(ui, 30.);
        left(
            ui,
            address.left_center(),
            "Repository or release link",
            medium(16.),
            DIM,
        );
        let r = row(ui, 51.);
        let field = Entry {
            fill: DARK,
            border: BORDER,
            radius: 10,
            px: 16.,
            padding: 14.,
            enabled: enabled && !self.pack.versions,
            ..Default::default()
        }
        .text(
            ui,
            at(r.left(), r.top(), r.width() - 176., r.height()),
            &mut self.pack.url,
            "https://github.com/owner/repository",
        );
        if enabled && std::mem::take(&mut self.pack.github.focus_link) {
            field.request_focus();
        }
        if field.changed() {
            self.pack.releases.clear();
            self.pack.page = 0;
            self.pack.github.error = None;
            self.pack.github.more = false;
            self.pack.github.approved = false;
        }
        ui.add_space(10.);
        let linked = self
            .pack
            .github
            .linked
            .as_deref()
            .is_some_and(|url| url.trim() == self.pack.url.trim());
        if linked {
            let r = row(ui, 32.);
            check(
                ui,
                r,
                &mut self.pack.github.approved,
                "Allow this GitHub link from Modrinth",
                enabled,
                16.,
            );
        }
        let r_check = row(ui, 35.);
        check(
            ui,
            r_check,
            &mut self.pack.include_prerelease,
            "Show prereleases",
            enabled,
            16.,
        );
        let parse = Github::parse(self.pack.url.trim());
        let valid = enabled && (!linked || self.pack.github.approved) && parse.is_ok();
        let label = if self.pack.github.error.is_some() {
            "Retry"
        } else if !enabled {
            "Loading…"
        } else if self.pack.page > 0 {
            "Refresh"
        } else {
            "Load releases"
        };
        if pack_button(
            ui,
            at(r.right() - 162., r.top(), 162., r.height()),
            label,
            true,
            valid,
        ) || valid && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
        {
            self.load_releases(1)?;
        } else if !self.pack.url.trim().is_empty() && parse.is_err() && !field.has_focus() {
            ui.colored_label(WARN, "Use a public GitHub repository or release link.");
        }
        Ok(())
    }
    pub(super) fn github_ui(&mut self, ui: &mut Ui) -> Result<()> {
        self.gh_controls(ui)?;
        if !self.pack.choosing {
            return Ok(());
        }
        let enabled = !self.busy();
        if let Some(error) = &self.pack.github.error {
            ui.add_space(12.);
            ui.colored_label(
                ERROR,
                if error.contains("403") || error.contains("429") {
                    "GitHub rate limit reached. Try again later or open a local archive."
                } else {
                    "Couldn’t load releases. Check the link or try again."
                },
            );
            ui.collapsing("Error details", |ui| ui.label(error));
            self.gh_alternatives(ui);
        }
        if self.pack.releases.is_empty() && !self.pack.github.more {
            if self.pack.page > 0 && self.pack.github.error.is_none() && enabled {
                ui.colored_label(WARN, "No releases found for this repository.");
            }
            return Ok(());
        }
        let current = if self.pack.versions && self.pack.switching.is_none() {
            match self.pack.source()?.identity {
                Identity::Github { release_id, .. } => Some(release_id),
                _ => None,
            }
        } else {
            None
        };
        let mut picked = None;
        let mut more = false;
        ui.add_space(16.);
        panel(ui, |ui| {
            let heading = row(ui, 65.);
            left(
                ui,
                heading.left_center(),
                "Release history",
                bold(18.72),
                WHITE,
            );
            let mut gap = false;
            for (i, release) in self.pack.releases.iter().enumerate() {
                let installed = current.as_ref() == Some(&release.id)
                    || self
                        .pack
                        .switching
                        .as_ref()
                        .is_some_and(|s| s.installed(&release.id));
                if !installed && release.prerelease && !self.pack.include_prerelease {
                    continue;
                }
                if gap {
                    ui.add_space(9.6);
                }
                gap = true;
                let r = row(ui, 75.6);
                let summary = format!("{} · published {}", release.tag, date(&release.published));
                if row_style(
                    ui,
                    r,
                    &release.title,
                    &summary,
                    enabled
                        && !installed
                        && current
                            .as_ref()
                            .is_none_or(|id| self.pack.releases.iter().any(|r| &r.id == id)),
                    false,
                ) {
                    picked = Some(i);
                }
                let (label, c) = if installed {
                    ("Installed", MP_GREEN)
                } else if release.prerelease {
                    ("Prerelease", WARN)
                } else {
                    ("Stable", MP_GREEN)
                };
                badge(
                    ui,
                    right_button(r, if release.prerelease { 87. } else { 73. })
                        .translate(vec2(-14., 0.))
                        .shrink2(vec2(0., 9.)),
                    label,
                    c,
                );
            }
            if !gap {
                ui.colored_label(
                    WARN,
                    "No stable releases here. Try older releases or show prereleases.",
                );
            }
            if self.pack.github.more {
                ui.add_space(16.);
                let r = row(ui, 45.81);
                more = pack_button(ui, r, "Load older releases", false, enabled);
            }
            if let Some(id) = &current
                && !self.pack.releases.iter().any(|r| &r.id == id)
            {
                ui.add_space(16.);
                strip(
                    ui,
                    "Installed release not loaded yet",
                    "Load older releases to compare with your installed version.",
                );
            }
        });
        if more {
            self.load_releases(self.pack.page + 1)?;
        }
        if let Some(index) = picked {
            let next = &self.pack.releases[index];
            self.pack.change = if let Some(id) = &current {
                let previous = self.pack.releases.iter().find(|r| &r.id == id).context(
                    "Load older releases to find the installed version or switch modpacks.",
                )?;
                Some(change(&previous.published, &next.published)?)
            } else {
                None
            };
            self.pack
                .github
                .open(next, self.pack.current.as_deref(), self.pack_side());
            ui.scroll_to_rect(ui.min_rect(), Some(Align::Min));
        }
        Ok(())
    }
    fn gh_alternatives(&mut self, ui: &mut Ui) {
        if self.pack.switching.is_some() {
            return;
        }
        ui.add_space(14.);
        let r = row(ui, 46.);
        if pack_button(
            ui,
            at(r.left(), r.top(), 184., 46.),
            "Open local archive",
            false,
            !self.busy(),
        ) && let Some(file) = archive_dialog(self.pack_side())
        {
            self.pack.github = Default::default();
            self.pack.mode = 2;
            self.pack.change = None;
            self.open_archive(file);
        }
        if self.page == Page::PackSetup
            && pack_button(
                ui,
                at(r.left() + 200., r.top(), 200., 46.),
                "More setup options",
                false,
                !self.busy(),
            )
        {
            self.start_setup(Page::Method);
        }
    }
    pub(in crate::desktop) fn github_scene(&self) -> bool {
        let p = &self.pack;
        (matches!(self.page, Page::PackSetup | Page::PersonalPack)
            || (self.page == Page::Modpack && p.sourcing))
            && p.choosing
            && p.mode == 1
            && (p.github.release.is_some()
                || (!p.github.listed
                    && !p.versions
                    && p.page == 0
                    && p.releases.is_empty()
                    && p.github.error.is_none()))
            && p.operation.is_none()
            && p.selected.is_none()
            && p.personal.is_none()
            && p.review.is_none()
            && p.restore.is_none()
            && !p.rollback
    }
    pub(super) fn leave_release(&mut self) {
        self.pack.github.release = None;
        self.pack.github.choice = None;
        self.pack.change = None;
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub(in crate::desktop) fn github_scene_ui(&mut self, ui: &mut Ui) -> Result<()> {
        let Some(release) = self.pack.github.release.clone() else {
            return self.gh_landing(ui);
        };
        let enabled = !self.busy();
        let status = self.preparation();
        let can_leave = enabled || status.is_some();
        let side = self.pack_side();
        let personal = side == Kind::Client;
        let history = &mut self.pack.github;
        let groups = release.groups();
        let picked = groups.iter().find(|g| {
            g.role(side).selectable_for(side) && history.choice.as_ref() == Some(&g.parts[0].id)
        });
        let other = groups.len() - usize::from(picked.is_some());
        let visible = history.expanded || picked.is_none();
        let show_others = visible && other > 0 && status.is_none();
        let s = scene::scale(ui);
        let detail = if history.details && status.is_none() {
            106.
        } else {
            0.
        };
        let head = if status.is_some() {
            109. * s + 132.
        } else if picked.is_some() {
            214. * s
        } else {
            93. * s
        };
        let foot = if other > 0 && status.is_none() {
            (78. + if show_others {
                other as f32 * 52. + 13.
            } else {
                0.
            }) * s
        } else {
            14. * s
        };
        let outer = scene::stage(ui, (635. * s).max(444.), 148. * s + head + foot + detail);
        let x = outer.left();
        let y = outer.top();
        let crumb = if personal {
            "Play Minecraft  /  GitHub".into()
        } else if self.page == Page::Modpack {
            self.instance.as_ref().map_or_else(
                || "Server pack".to_owned(),
                |i| format!("{}  /  Server pack", i.name),
            )
        } else {
            "New server  /  Server pack".into()
        };
        if scene::back(ui, at(x, y, outer.width(), 43. * s), &crumb, can_leave) {
            self.stop_preparation();
            if self.page == Page::Modpack {
                self.cancel_source();
            } else {
                self.leave_release();
            }
            return Ok(());
        }
        let label = if release.prerelease {
            format!("{} · Prerelease", release.tag)
        } else {
            release.tag.clone()
        };
        let font = medium(23. * s);
        let tag_width = (width(ui, &label, font.clone()) + 83. * s).min(outer.width() * 0.45);
        let title = release_title(&release);
        let title_box = at(x, y + 46. * s, outer.width() - tag_width - 22. * s, 88. * s);
        scene::title(ui, title_box, title, 82. * s);
        let tag_x = title_box.left()
            + title_box
                .width()
                .min(width(ui, title, scene::display(82. * s)))
            + 21. * s;
        let tag = at(tag_x, y + 70. * s, tag_width, 53. * s);
        let res = hit_id(
            ui,
            egui::Id::new(("app-action", "Choose another release")),
            tag,
            "Choose another release",
            can_leave,
        )
        .on_hover_text(format!(
            "{} • {} • {}",
            release.tag,
            date(&release.published),
            release.title
        ));
        scene::glass(ui, tag, 11);
        if res.hovered() {
            surface(ui, tag, 11, Color32::from_white_alpha(20), Stroke::NONE);
        }
        truncate(
            ui,
            at(
                tag.left() + 19. * s,
                tag.top(),
                tag.width() - 61. * s,
                tag.height(),
            ),
            &label,
            font,
            if release.prerelease { WARN } else { WHITE },
            Align::Min,
        );
        glyph(
            ui,
            tag.right_center() - vec2(24. * s, 0.),
            Icon::ChevronDown,
            22. * s,
            WHITE,
        );
        focus(ui, &res);
        if can_leave && res.clicked() {
            self.stop_preparation();
            self.leave_release();
            return Ok(());
        }

        let pane = at(x, y + 148. * s, outer.width(), head + detail + foot);
        scene::glass(ui, pane, (23. * s) as u8);
        let inner = pane.shrink2(vec2(28. * s, 0.));
        let top = pane.top();
        let mut submit = None;
        let mut select = None;
        let available = groups.iter().any(|g| g.role(side).selectable_for(side));
        if let Some(group) = picked {
            let file = &group.parts[0].file;
            glyph(
                ui,
                egui::pos2(inner.left() + 36. * s, top + 61. * s),
                Icon::Github,
                59. * s,
                WHITE,
            );
            let start = inner.left() + 90. * s;
            let max_w = inner.width() - 142. * s;
            let filename = at(start, top + 20. * s, max_w, 44. * s);
            archive_name(ui, filename, file, &release.tag, bold(32. * s), WHITE);
            ui.interact(
                filename,
                ui.id().with("server-archive"),
                egui::Sense::hover(),
            )
            .on_hover_text(file);
            let total = group
                .parts
                .iter()
                .filter_map(|a| a.artifact.size)
                .fold(0u64, u64::saturating_add);
            let mut subtitle = format!("GitHub  ·  {}", size(total));
            if group.parts.len() > 1 {
                subtitle.push_str(&format!("  ·  {} parts", group.parts.len()));
            }
            truncate(
                ui,
                at(start, top + 65. * s, max_w, 31. * s),
                &subtitle,
                regular(24. * s),
                LIGHT,
                Align::Min,
            );
            if scene::icon_control(
                ui,
                at(inner.right() - 47. * s, top + 34. * s, 47. * s, 47. * s),
                Icon::Info,
                "File details",
                enabled,
            )
            .clicked()
            {
                history.details = !history.details;
            }
            if let Some(status) = &status {
                child(
                    ui,
                    at(inner.left(), top + 102. * s, inner.width(), 132.),
                    "github-progress",
                    |ui| status.render(ui),
                );
            } else {
                let inspect = group.role(side) == FileRole::Inspect;
                let action =
                    if personal && (!inspect || file.to_ascii_lowercase().ends_with(".mrpack")) {
                        "Download client pack"
                    } else if inspect {
                        "Download and inspect"
                    } else {
                        "Download server pack"
                    };
                if scene::cta(
                    ui,
                    at(inner.left(), top + 123. * s, inner.width(), 74. * s),
                    Icon::Download,
                    action,
                    enabled,
                    34. * s,
                ) {
                    submit = Some(group.parts[0].id.clone());
                }
                if detail > 0. {
                    let area = at(inner.left(), top + head - 11. * s, inner.width(), detail);
                    let repo = &release.repository;
                    truncate(
                        ui,
                        at(area.left(), area.top(), area.width(), 27.),
                        &format!("{}/{}  ·  {}", repo.owner, repo.repo, release.tag),
                        medium(16.),
                        WHITE,
                        Align::Min,
                    );
                    let toggle = at(area.left(), area.top() + 31., area.width(), 34.);
                    if personal {
                        let message = if group.parts[0].artifact.sha256.is_some() {
                            "GitHub provided a checksum for this file."
                        } else {
                            "GitHub has no published checksum for this file."
                        };
                        truncate(ui, toggle, message, regular(15.), DIM, Align::Min);
                    } else {
                        check(
                            ui,
                            toggle,
                            &mut history.remember,
                            "Suggest matching files in future releases",
                            enabled,
                            15.,
                        );
                    }
                    let meta = at(area.left(), area.top() + 70., area.width(), 32.);
                    let caption = "Archive details";
                    let res = hit(ui, meta, caption, true);
                    left(ui, meta.left_center(), caption, regular(15.), LIGHT);
                    glyph(
                        ui,
                        meta.left_center() + vec2(124., 0.),
                        Icon::ChevronDown,
                        18.,
                        LIGHT,
                    );
                    focus(ui, &res);
                    egui::Popup::menu(&res).show(|ui| {
                        ui.set_max_width(480.);
                        ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                            for asset in &release.assets {
                                ui.strong(&asset.file);
                                ui.label(format!(
                                    "{} · Uploaded {} · Updated {}",
                                    size(asset.artifact.size.unwrap_or_default()),
                                    date(asset.created.as_deref().unwrap_or_default()),
                                    date(&asset.modified)
                                ));
                                ui.label(if asset.artifact.sha256.is_some() {
                                    "SHA-256 available"
                                } else {
                                    "No SHA-256 provided"
                                });
                                ui.separator();
                            }
                        });
                    });
                }
            }
        } else {
            let message = if groups.is_empty() {
                "No archives in this release"
            } else if personal && !available {
                "No client pack in this release"
            } else if personal {
                "Choose a client pack"
            } else if !available {
                "No server pack in this release"
            } else {
                "Choose a file for the server"
            };
            let next = if !available {
                "Select another release above."
            } else {
                "Check the filename and size before downloading."
            };
            left(
                ui,
                inner.min + vec2(0., 33. * s),
                message,
                bold(24. * s),
                WHITE,
            );
            left(
                ui,
                inner.min + vec2(0., 68. * s),
                next,
                regular(18. * s),
                DIM,
            );
        }
        if other > 0 && status.is_none() {
            let rule_y = top + head + detail - 12. * s;

            let caption = if picked.is_none() {
                format!("{other} {}", if other == 1 { "file" } else { "files" })
            } else if other == 1 {
                "1 other file".into()
            } else {
                format!("{other} other files")
            };
            let bar = at(inner.left(), rule_y, inner.width(), 73. * s);
            let r = hit(ui, bar, &caption, enabled && picked.is_some());
            left(
                ui,
                bar.left_center() + vec2(if picked.is_some() { 57. * s } else { 0. }, 0.),
                &caption,
                bold(25. * s),
                if r.hovered() && picked.is_some() {
                    CORAL
                } else {
                    WHITE
                },
            );
            if picked.is_some() {
                glyph(
                    ui,
                    bar.left_center() + vec2(20. * s, 0.),
                    if visible {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    },
                    34. * s,
                    WHITE,
                );
                focus(ui, &r);
                if r.clicked() {
                    history.expanded = !visible;
                }
            }
            if show_others {
                let mut cursor = bar.bottom();
                for group in &groups {
                    let asset = group.parts[0];
                    if picked.is_some_and(|g| g.parts[0].id == asset.id) {
                        continue;
                    }
                    let line = at(inner.left(), cursor, inner.width(), 52. * s);
                    rule(
                        ui,
                        line.left(),
                        line.top(),
                        line.width(),
                        Color32::from_white_alpha(62),
                    );
                    cursor += line.height();
                    let role = group.role(side);
                    let selectable = role.selectable_for(side);
                    let allow = enabled && selectable;
                    let (action, color) = match role {
                        FileRole::Server if personal => ("Server only", MUTED),
                        FileRole::ClientOnly if personal => ("Choose", GOOD),
                        FileRole::Inspect
                            if personal && asset.file.to_ascii_lowercase().ends_with(".mrpack") =>
                        {
                            ("Choose", GOOD)
                        }
                        FileRole::Server => ("Choose", GOOD),
                        FileRole::Inspect => ("Inspect", WHITE),
                        FileRole::ClientOnly => ("Client only", MUTED),
                        FileRole::Unsupported => ("Unsupported", MUTED),
                        FileRole::Incomplete => ("Missing parts", WARN),
                    };
                    let r = hit(ui, line, &asset.file, allow);
                    if r.hovered() && allow {
                        surface(ui, line, 7, Color32::from_white_alpha(18), Stroke::NONE);
                    }
                    let color_file = if selectable { WHITE } else { MUTED };
                    glyph(
                        ui,
                        line.left_center() + vec2(35. * s, 0.),
                        if selectable {
                            Icon::File
                        } else {
                            Icon::LockKeyhole
                        },
                        34. * s,
                        color_file,
                    );
                    archive_name(
                        ui,
                        at(
                            line.left() + 83. * s,
                            line.top(),
                            line.width() - 249. * s,
                            line.height(),
                        ),
                        &asset.file,
                        &release.tag,
                        medium(23. * s),
                        color_file,
                    );
                    end(
                        ui,
                        line.right_center() - vec2(if selectable { 30. * s } else { 0. }, 0.),
                        action,
                        if selectable {
                            medium(22. * s)
                        } else {
                            italic(22. * s)
                        },
                        color,
                    );
                    if selectable {
                        glyph(
                            ui,
                            line.right_center() - vec2(9. * s, 0.),
                            Icon::ChevronRight,
                            23. * s,
                            color,
                        );
                    }
                    focus(ui, &r);
                    if allow && r.clicked() {
                        select = Some(asset.id.clone());
                    }
                    let total = group
                        .parts
                        .iter()
                        .filter_map(|a| a.artifact.size)
                        .fold(0u64, u64::saturating_add);
                    r.on_hover_text(format!("{} · {}", asset.file, size(total)));
                }
            }
        }
        if let Some(id) = select {
            release.check_choice(&id, side)?;
            history.choice = Some(id);
            history.remember = false;
            history.details = false;
            history.expanded = false;
            ui.scroll_to_rect(outer, Some(Align::Min));
        }
        if let Some(id) = submit {
            release.check_choice(&id, side)?;
            self.run(
                "Reading release archive",
                move |hub, job| {
                    if personal {
                        release.resolve(&hub.web, &id, Kind::Client, &job)
                    } else {
                        release.resolve_server_choice(&hub.web, &id, &job)
                    }
                },
                |app, selected| app.choose_pack(selected, false),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_github(&mut self, name: &str) -> Result<()> {
        use serde_json::json;
        self.pack.choosing = true;
        self.pack.mode = 1;
        self.pack.page = 1;
        self.pack.url = "https://github.com/sample/example".into();
        let repo = remote::Repository {
            id: "123".into(),
            owner: "sample".into(),
            repo: "example".into(),
        };
        let example = name == "alpenglow-pack";
        let long = name == "pack-terrafirmagreg";
        if example {
            self.pack.sourcing = true;
        }
        let tags = if long {
            vec!["0.13.21"]
        } else if example {
            vec!["2.4.1"]
        } else {
            vec!["1.2.3", "1.2.2"]
        };
        for (i, tag) in tags.into_iter().enumerate() {
            let files = if long {
                [
                    "curseforge.zip",
                    "modrinth.mrpack",
                    "multimc.zip",
                    "serverpack.zip",
                ]
                .iter()
                .map(|ext| format!("TerraFirmaGreg-Modern-{tag}-{ext}"))
                .collect()
            } else if example {
                vec![
                    "Pinevale-Server.zip".into(),
                    "Pinevale.zip".into(),
                    "Pinevale-MultiMC.zip".into(),
                    "Pinevale-Client.mrpack".into(),
                ]
            } else {
                vec![
                    format!("Example-{tag}-server.zip"),
                    format!("Example-{tag}-client.zip"),
                ]
            };
            let assets=files.into_iter().enumerate().map(|(j,file)|{
                let bytes=if long{[197392940,330850014,883920570,646486897][j]}else{184*1024*1024};
                json!({"id":50+j,"state":"uploaded","size":bytes,"name":file,
                    "updated_at":"2026-12-18T12:30:00Z","browser_download_url": format!("https://github.com/sample/example/releases/download/{tag}/{file}")})
            }).collect::<Vec<_>>();
            self.pack.releases.push(Release::parse(&repo,&json!({
                "id":341-i,"name":if long{tag.to_owned()}else if example{"Pinevale".into()}else{format!("Example Pack {tag}")},"tag_name":tag,"draft":false,"published_at":"2026-12-18T12:30:00Z",
                "prerelease":false,"assets":assets
            }))?);
        }
        if name != "pack-releases" {
            self.pack
                .github
                .open(&self.pack.releases[0], None, self.pack_side());
            self.pack.github.expanded = example || long || name == "pack-assets";
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn release_dates_are_compared_as_instants_and_equal_or_missing_dates_require_a_switch() {
    let older = "2026-12-17T17:30:00+03:00";
    let newer = "2026-12-17T15:00:00Z";
    assert_eq!(change(older, newer).unwrap(), Action::Update);
    assert_eq!(change(newer, older).unwrap(), Action::Downgrade);
    assert!(change(older, "2026-12-17T14:30:00Z").is_err());
    assert!(change("", newer).is_err());
}
