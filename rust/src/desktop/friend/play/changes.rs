use super::*;
use management::SharedAction as Action;

const LIMIT: usize = 6;
#[derive(Clone, Copy)]
enum Operation {
    Switch,
    Mods,
    Review,
    Keep,
    Open,
    Asset(usize, Action),
    OpenAssets(usize),
}

struct Button {
    op: Operation,
    icon: Icon,
    label: String,
    style: ActionStyle,
}
impl Button {
    fn new(op: Operation, icon: Icon, label: String, style: ActionStyle) -> Self {
        Self {
            op,
            icon,
            label,
            style,
        }
    }
}
fn actions(ui: &mut Ui, buttons: &[Button], enabled: bool) -> Option<Operation> {
    let w = ui.available_width();
    let mut index = 0;
    let mut chosen = None;
    while index < buttons.len() {
        let mut size = Vec::new();
        let mut total = 0.;
        for button in &buttons[index..] {
            let bw = if ui.ctx().content_rect().width() <= 768. {
                w
            } else {
                (width(ui, &button.label, medium(15.)) + 54.).min(w)
            };
            if total + bw > w && !size.is_empty() {
                break;
            }
            total += bw + 12.;
            size.push(bw);
        }
        row(ui, 12.);
        let area = row(ui, 42.);
        let mut x = area.center().x - (total - 12.) * 0.5;
        for bw in size {
            let b = &buttons[index];
            if b.style.button(
                ui,
                at(x, area.top(), bw, 42.),
                Some(b.icon),
                &b.label,
                enabled,
                15.,
            ) {
                chosen = Some(b.op);
            }
            index += 1;
            x += bw + 12.;
        }
    }
    row(ui, 12.);
    chosen
}

fn card<T>(ui: &mut Ui, title: &str, description: &str, body: impl FnOnce(&mut Ui) -> T) -> T {
    let result = Frame::NONE
        .fill(DETAIL)
        .corner_radius(11)
        .stroke(Stroke::new(1_f32, OUTLINE))
        .inner_margin(17)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let h = row(ui, 24.);
            left(ui, h.left_center(), title, bold(18.), INK);
            if !description.is_empty() {
                row(ui, 8.);
                let height =
                    lines_height(ui, ui.available_width(), description, regular(14.4), 21.6);
                let r = row(ui, height);
                paragraph(ui, r, description, regular(14.4), DIM, 21.6, false);
            }
            body(ui)
        })
        .inner;
    row(ui, 4.);
    result
}

/// Only visible rows ask for a label. Avoid building per-file strings for a long list.
fn route_badge(offers: &[Value], file: &str, allowed: bool) -> &'static str {
    if offers
        .iter()
        .any(|offer| offer["fileName"] == file && has_catalog_ids(offer))
    {
        "Modrinth"
    } else if allowed {
        "Server"
    } else {
        "Ask host"
    }
}

fn list(
    ui: &mut Ui,
    icon: &'static str,
    title: &str,
    items: &[String],
    action: Action,
    label: impl Fn(&str, &'static str) -> &'static str,
) -> bool {
    if items.is_empty() {
        return false;
    }
    let (accent, fill, badge) = match action {
        Action::Download => (CLIENT_GREEN, rgb(0x1a2e30), "New"),
        Action::Remove => (CLIENT_RED, rgb(0x302329), "Remove"),
        Action::Keep => (CLIENT_AMBER, rgb(0x342c21), "dependency"),
        _ => (LIGHT, PANEL, "Update"),
    };
    let note =
        (title == "Still needed by other mods").then_some("Another mod depends on this file.");
    rows(
        ui,
        icon,
        title,
        items.iter().map(|s| {
            (
                s.as_str(),
                if matches!(action, Action::Download | Action::Update) {
                    label(s, badge)
                } else {
                    badge
                },
            )
        }),
        (accent, fill),
        note,
    )
}

fn rows<'a>(
    ui: &mut Ui,
    icon: &'static str,
    title: &str,
    items: impl ExactSizeIterator<Item = (&'a str, &'a str)>,
    colors: (Color32, Color32),
    note: Option<&str>,
) -> bool {
    let len = items.len();
    if len == 0 {
        return false;
    }
    let (accent, fill) = colors;
    if title.is_empty() {
        row(ui, 10.);
    } else {
        let r = row(ui, 41.6);
        emoji(ui, r.left_center() + vec2(10., 1.), icon, 14.);
        left(
            ui,
            r.left_center() + vec2(24., 1.),
            title,
            medium(14.4),
            INK,
        );
    }
    for (index, (item, badge)) in items.take(LIMIT).enumerate() {
        if index != 0 {
            row(ui, 4.);
        }
        let (accent, fill) = if badge == "Ask host" {
            (CLIENT_AMBER, rgb(0x342c21))
        } else {
            (accent, fill)
        };
        let r = row(ui, if note.is_some() { 48.6 } else { 29.4 });
        surface(ui, r, 4, fill, Stroke::NONE);
        surface(
            ui,
            at(r.left(), r.top(), 3., r.height()),
            2,
            accent,
            Stroke::NONE,
        );
        let w = (width(ui, badge, medium(12.)) + 10.).min(r.width() * 0.49);
        let b = at(r.right() - w - 8., r.center().y - 11., w, 22.);
        let slot = at(r.left() + 11., r.top(), r.width() - w - 26., 29.4);
        truncate(ui, slot, item, medium(13.6), INK, Align::Min);
        if let Some(hint) = note {
            truncate(
                ui,
                slot.translate(vec2(0., 19.2)),
                hint,
                regular(12.8),
                DULL,
                Align::Min,
            );
        }
        let color = if badge != "Ask host"
            && matches!(
                title,
                "Client updates"
                    | "Optional updates"
                    | "Required updates"
                    | "Shader Updates"
                    | "Resource Pack Updates"
            ) {
            LIGHT
        } else {
            accent
        };
        surface(ui, b, 3, color.gamma_multiply(0.18), Stroke::NONE);
        truncate(
            ui,
            b.shrink2(vec2(4., 0.)),
            badge,
            medium(12.),
            color,
            Align::Center,
        );
    }
    if len > LIMIT {
        let more = row(ui, 26.);
        return ActionStyle::Quiet.button(
            ui,
            more,
            None,
            &format!("+{} more in Content", len - LIMIT),
            true,
            13.6,
        );
    }
    false
}

fn replaced_files(ui: &mut Ui, changes: &management::Changes) {
    let id = ui.id().with("old-copies");
    let many = changes.replaced.len() > LIMIT;
    let mut expanded = !many
        || ui
            .ctx()
            .data(|data| data.get_temp::<bool>(id).unwrap_or(false));
    let line = row(ui, 39.);
    let title = format!("Older copies ({})", changes.replaced.len());
    left(ui, line.left_center(), &title, medium(14.5), INK);
    if many
        && ActionStyle::Quiet.button(
            ui,
            at(line.right() - 140., line.top(), 140., 36.),
            None,
            if expanded { "Show less" } else { "Show files" },
            true,
            14.,
        )
    {
        expanded = !expanded;
        ui.ctx().data_mut(|data| data.insert_temp(id, expanded));
    }
    if expanded {
        for (name, pair) in &changes.replaced {
            let line = row(ui, 31.);
            let text = format!("{}  →  {}", name, pair.current);
            truncate(ui, line, &text, regular(13.5), DULL, Align::Min);
            ui.interact(line, id.with(name), egui::Sense::hover())
                .on_hover_text(text);
        }
    }
}

impl Desktop {
    pub(super) fn missing_mods(&mut self, ui: &mut Ui) -> Result<()> {
        let c = &self.friend.changes;
        let enabled = !self.busy();
        let report = self.friend.compatibility.pending();
        let local = report
            .into_iter()
            .flat_map(|v| &v.updates)
            .map(|(item, to)| {
                let from = if item.version.is_empty() {
                    "Unknown"
                } else {
                    &item.version
                };
                (&item.name, format!("{from} → {}", to.number))
            })
            .collect::<Vec<_>>();
        let warnings = report.map_or(0, |v| v.incompatible.len());
        let offers = management::offered_mods(&self.friend.info).unwrap_or_default();
        let optional_files = offers
            .iter()
            .filter(|m| m["required"] == false)
            .filter_map(|m| m["fileName"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let (optional, required): (Vec<_>, Vec<_>) = c
            .changed
            .iter()
            .cloned()
            .partition(|name| optional_files.contains(name.as_str()));
        let source = self.friend.source();
        let allowed = self.friend.direct_allowed();
        let files = Files::changes(offers, c);
        let blocked = !allowed && files.direct > 0;
        let server_only = files.needs_consent(source);
        let badge = |name: &str, default: &'static str| {
            if c.restore.contains(name) {
                "Enable"
            } else if blocked || (server_only && files.catalog > 0) {
                route_badge(offers, name, allowed)
            } else {
                default
            }
        };
        let mut origin = if blocked {
            "Ask the host to allow direct downloads or match these files on Modrinth.".to_owned()
        } else if files.total() == 0 {
            if c.restore.is_empty() {
                String::new()
            } else {
                "Using installed copies on this PC".into()
            }
        } else if server_only && files.catalog == 0 {
            "Downloads from your server with your approval".into()
        } else {
            files.origin(source, allowed)
        };
        if !blocked
            && !local.is_empty()
            && (source != Source::Modrinth || files.catalog == 0 || server_only)
        {
            if !origin.is_empty() {
                origin.push_str("  ·  ");
            }
            origin.push_str("Client updates from Modrinth");
        }
        let to_keep = c.keep.len() + c.previous.len();
        let retire = c.withdrawn.len();
        let work = c.count() - to_keep + local.len();
        let total = work + to_keep;
        let repairs = c.repairs();
        let only_repair = repairs > 0 && total == repairs && warnings == 0;
        let only_new = total > 0 && total == c.missing.len() && warnings == 0;
        if only_repair {
            origin =
                "The current files are installed. Move older copies out of the mods folder.".into();
        }
        let title = if only_repair {
            "Duplicate server mods".to_owned()
        } else if only_new {
            "Required mods".to_owned()
        } else if total == 0 {
            "Mod compatibility".to_owned()
        } else {
            format!("Mod changes ({total})")
        };
        let event = card(ui, &title, &origin, |ui| {
            let mut buttons = vec![];
            if warnings > 0 {
                buttons.push(Button::new(
                    Operation::Review,
                    Icon::TriangleAlert,
                    "Review compatibility".into(),
                    if work == 0 {
                        ActionStyle::Primary
                    } else {
                        ActionStyle::Secondary
                    },
                ));
            }
            if work > 0 && !blocked {
                let (icon, action) = if repairs > 0 && repairs == work {
                    (Icon::CircleCheck, "Repair mods")
                } else if retire == 0 {
                    (
                        Icon::Download,
                        if work == c.restore.len() && local.is_empty() {
                            "Enable mods"
                        } else if server_only {
                            "Review download"
                        } else if c.changed.is_empty() && local.is_empty() && repairs == 0 {
                            "Download mods"
                        } else {
                            "Update mods"
                        },
                    )
                } else if work == retire {
                    (Icon::CircleCheck, "Disable mods")
                } else {
                    (Icon::Download, "Review changes")
                };
                buttons.push(Button::new(
                    Operation::Mods,
                    icon,
                    format!("{action} ({work})"),
                    ActionStyle::Primary,
                ));
            }
            if to_keep > 0 {
                buttons.push(Button::new(
                    Operation::Keep,
                    Icon::CircleCheck,
                    if c.previous.is_empty() {
                        format!("Keep dependencies ({to_keep})")
                    } else {
                        format!("Keep in My Mods ({to_keep})")
                    },
                    ActionStyle::Secondary,
                ));
            }
            if allowed && files.catalog > 0 {
                buttons.push(Button::new(
                    Operation::Switch,
                    if source == Source::Modrinth {
                        Icon::Server
                    } else {
                        Icon::Network
                    },
                    switch_label(source).into(),
                    ActionStyle::Secondary,
                ));
            }
            buttons.push(Button::new(
                Operation::Open,
                Icon::Blocks,
                "Manage mods".into(),
                if blocked {
                    ActionStyle::Primary
                } else {
                    ActionStyle::Quiet
                },
            ));
            // Short downloads fit under the filenames. Keep the controls
            // in reach above longer plans, including client warnings.
            let compact = only_new && total <= 2;
            let mut choice = None;
            if !compact {
                choice = actions(ui, &buttons, enabled);
            }
            let mut open = list(
                ui,
                "📦",
                "Required updates",
                &required,
                Action::Update,
                badge,
            );
            open |= rows(
                ui,
                "🔄",
                "Optional updates",
                optional.iter().map(|v| (v.as_str(), badge(v, "Update"))),
                (CLIENT_AMBER, rgb(0x342c21)),
                None,
            );
            open |= rows(
                ui,
                "📱",
                "Client updates",
                local.iter().map(|(item, to)| (item.as_str(), to.as_str())),
                (LIGHT, BUTTON),
                None,
            );
            for (icon, title, items, action) in [
                (
                    "📥",
                    if only_new {
                        ""
                    } else {
                        "Required by the server"
                    },
                    &c.missing,
                    Action::Download,
                ),
                ("🔗", "Still needed by other mods", &c.keep, Action::Keep),
            ] {
                open |= list(ui, icon, title, items, action, badge);
            }
            if retire > 0 {
                open |= rows(
                    ui,
                    "📦",
                    "No longer shared by the server",
                    c.withdrawn.iter().map(|v| (v.as_str(), "Disable")),
                    (LIGHT, PANEL),
                    Some("Core will turn these mods off and keep the files on this PC."),
                );
            }
            if !c.previous.is_empty() {
                open |= rows(
                    ui,
                    "📦",
                    "Check the replacement",
                    c.previous.iter().map(|v| (v.as_str(), "Review")),
                    (WARN, PANEL),
                    Some(
                        "The server offers a related mod, but Core could not confirm a match. Review it in Content or keep your copy.",
                    ),
                );
            }
            if !c.replaced.is_empty() {
                replaced_files(ui, c);
            }
            if let Some(report) = report.filter(|_| warnings > 0) {
                let warning = if warnings == 1 {
                    "1 incompatible mod".into()
                } else {
                    format!("{warnings} incompatible mods")
                };
                open |= rows(
                    ui,
                    "⚠️",
                    &warning,
                    report
                        .incompatible
                        .iter()
                        .map(|item| (item.name.as_str(), "Incompatible")),
                    (CLIENT_AMBER, rgb(0x342c21)),
                    None,
                );
            }
            if compact {
                choice = actions(ui, &buttons, enabled);
            }
            choice.or_else(|| (open && enabled).then_some(Operation::Open))
        });
        match event {
            Some(Operation::Review) => self.review_client_mods(),
            Some(Operation::Mods) => self.sync_play_mods(source)?,
            Some(Operation::Switch) => self.switch_source()?,
            Some(Operation::Open) => self.open_installed(crate::mods::Location::Mods),
            Some(Operation::Keep) => {
                let offers = management::offered_mods(&self.friend.info)?.to_vec();
                self.play_changes(
                    "Keeping client mods",
                    "mods",
                    Action::Keep,
                    c.keep.iter().chain(&c.previous).cloned().collect(),
                    offers,
                )?;
            }
            _ => {}
        }
        if let Some(retry) = self
            .friend
            .fallback
            .filter(|r| !blocked && (*r != Source::Server || allowed))
        {
            let fallback = row(ui, 64.);
            surface(
                ui,
                fallback,
                6,
                rgb(0x302718),
                Stroke::new(1_f32, rgb(0x584114)),
            );
            let text = match retry {
                Source::Server => "Modrinth download failed.",
                Source::Modrinth => "Download from your server failed.",
            };
            left(
                ui,
                fallback.left_center() + vec2(14., 0.),
                text,
                regular(14.),
                INK,
            );
            if ActionStyle::Secondary.button(
                ui,
                at(fallback.right() - 237., fallback.top() + 14., 140., 36.),
                None,
                &format!("Try {}", retry.label()),
                enabled,
                13.6,
            ) {
                self.sync_play_mods(retry)?;
            }
            if ActionStyle::Quiet.button(
                ui,
                at(fallback.right() - 89., fallback.top() + 14., 78., 36.),
                None,
                "Cancel",
                true,
                13.6,
            ) {
                self.friend.fallback = None;
            }
        }
        Ok(())
    }

    pub(super) fn missing_assets(&mut self, ui: &mut Ui, required: bool) -> Result<()> {
        let enabled = !self.busy();
        let assets = self.friend.asset_group(required);
        let sum: usize = assets.iter().map(Changes::count).sum();
        let source = self.friend.source();
        let direct = self.friend.direct_allowed();
        let groups = [0, 1].map(|i| Files::changes(&self.friend.asset_offers[i], &assets[i]));
        let files = Files {
            catalog: groups[0].catalog + groups[1].catalog,
            direct: groups[0].direct + groups[1].direct,
        };
        let description = if files.total() == 0 {
            "No longer shared by your server".to_owned()
        } else if files.needs_consent(source) && direct && files.catalog == 0 {
            "Downloads from your server with your approval".into()
        } else {
            files.origin(source, direct)
        };
        let title = if required {
            "Required files"
        } else {
            "Optional files"
        };
        let choice = card(ui, &format!("{title} ({sum})"), &description, |ui| {
            let mut event = None;
            for (i, label, icon) in [
                (0, "Shaders", Icon::Sparkles),
                (1, "Resource Packs", Icon::Palette),
            ] {
                let data = &assets[i];
                if data.ready() {
                    continue;
                }
                let offers = &self.friend.asset_offers[i];
                let amount = data.missing.len() + data.changed.len();
                let header = row(ui, 58.);
                glyph(ui, header.left_center() + vec2(11., 0.), icon, 21., DIM);
                left(
                    ui,
                    header.left_center() + vec2(33., 0.),
                    label,
                    medium(17.),
                    WHITE,
                );
                let mut edge = header.right();
                if groups[i].direct > 0 && !direct {
                    let text = format!("View {label}");
                    let w = width(ui, &text, medium(16.)) + 34.;
                    if pack_button(
                        ui,
                        at(edge - w, header.center().y - 21., w, 42.),
                        &text,
                        false,
                        enabled,
                    ) {
                        event = Some(Operation::OpenAssets(i));
                    }
                    edge -= w + 11.;
                } else if amount > 0 {
                    let action = if data.changed.is_empty() {
                        "Download"
                    } else if data.missing.is_empty() {
                        "Update"
                    } else {
                        "Sync"
                    };
                    let text = format!("{action} {label} ({amount})");
                    let w = width(ui, &text, medium(16.)) + 34.;
                    if pack_button(
                        ui,
                        at(edge - w, header.center().y - 21., w, 42.),
                        &text,
                        false,
                        enabled,
                    ) {
                        event = Some(Operation::Asset(i, Action::DownloadOrUpdate));
                    }
                    edge -= w + 11.;
                }
                if !data.withdrawn.is_empty() {
                    let text = format!("Remove {label} ({})", data.withdrawn.len());
                    let w = width(ui, &text, medium(15.)) + 23.;
                    let remove = if edge - w < header.left() + 182. {
                        let more = row(ui, 50.);
                        at(more.right() - w, more.top(), w, 38.)
                    } else {
                        at(edge - w, header.center().y - 20., w, 40.)
                    };
                    if ActionStyle::Stop.button(ui, remove, None, &text, enabled, 15.) {
                        event = Some(Operation::Asset(i, Action::Remove));
                    }
                }
                let change_label = |name: &str, status: String, color| {
                    if groups[i].direct > 0
                        && (!direct || (source == Source::Modrinth && groups[i].catalog > 0))
                    {
                        let label = route_badge(offers, name, direct);
                        if label == "Ask host" {
                            return (label.to_owned(), WARN);
                        }
                        if groups[i].catalog > 0 {
                            return (label.to_owned(), color);
                        }
                    }
                    (status, color)
                };
                let files = data
                    .missing
                    .iter()
                    .map(|f| (f, "New".into(), GOOD))
                    .chain(data.changed.iter().map(|f| {
                        let version = offers
                            .iter()
                            .find(|offer| {
                                offer["fileName"]
                                    .as_str()
                                    .is_some_and(|v| v.eq_ignore_ascii_case(f))
                            })
                            .and_then(crate::mods::version::recorded);
                        (
                            f,
                            version.map_or_else(|| "Update".into(), |v| format!("→ {v}")),
                            LIGHT,
                        )
                    }))
                    .map(|(file, state, color)| {
                        let (state, color) = change_label(file, state, color);
                        (file, state, color)
                    })
                    .chain(
                        data.withdrawn
                            .iter()
                            .map(|f| (f, "No longer shared".into(), ERROR)),
                    );
                for (file, state, color) in files.take(LIMIT) {
                    let r = row(ui, 33.);
                    rule(ui, r.left(), r.top(), r.width(), BUTTON);
                    let p = r.left_center() + vec2(13., 0.);
                    glyph(ui, p, Icon::FileArchive, 17., MUTED);
                    let w = (width(ui, &state, medium(15.)) + 5.).min(r.width() * 0.38);
                    truncate(
                        ui,
                        at(p.x + 20., r.top(), r.width() - w - 53., r.height()),
                        file,
                        regular(15.),
                        DIM,
                        Align::Min,
                    );
                    truncate(
                        ui,
                        at(r.right() - w - 9., r.top(), w, r.height()),
                        &state,
                        medium(15.),
                        color,
                        Align::Max,
                    );
                    ui.interact(
                        r,
                        ui.id().with(("asset-change", i, file)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(format!("{file}  ·  {state}"));
                }
                if data.count() > LIMIT {
                    let more = row(ui, 42.);
                    if ActionStyle::Quiet.button(
                        ui,
                        more,
                        None,
                        &format!("+{} more in Content", data.count() - LIMIT),
                        enabled,
                        15.,
                    ) {
                        event = Some(Operation::OpenAssets(i));
                    }
                }
            }
            event
        });
        match choice {
            Some(Operation::Asset(i, Action::DownloadOrUpdate)) => {
                self.apply_assets(i, required, false)?
            }
            Some(Operation::Asset(i, Action::Remove)) => {
                let kind = ["shaderpacks", "resourcepacks"][i];
                let names = self.friend.assets[i].withdrawn.clone();
                let offers = self.friend.asset_offers[i].clone();
                let id = self.id();
                let title = if i == 0 {
                    "Remove shaders?"
                } else {
                    "Remove resource packs?"
                };
                self.confirm(
                    crate::desktop::Confirmation::Destructive,
                    title,
                    format!(
                        "These files will be removed from this client.\n\n{}",
                        names.join("\n")
                    ),
                    "Remove files",
                    move |app| {
                        ensure!(
                            app.id() == id
                                && app.friend.assets[i].withdrawn == names
                                && app.friend.asset_offers[i] == offers,
                            "Review the files for this profile first."
                        );
                        app.play_changes("Removing assets", kind, Action::Remove, names, offers)
                    },
                );
            }
            Some(Operation::OpenAssets(i)) => {
                self.open_installed(
                    [
                        crate::mods::Location::Shaders,
                        crate::mods::Location::Resources,
                    ][i],
                );
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
impl Friend {
    pub(in crate::desktop) fn fixture_asset_changes(&mut self) {
        for (i, missing, change, version, remove) in [
            (0, "New Lights.zip", "Rays.zip", "2.0", "Old Lights.zip"),
            (
                1,
                "New Textures.zip",
                "Stone.zip",
                "2.1",
                "Old Textures.zip",
            ),
        ] {
            self.assets[i].missing = vec![missing.into()];
            self.assets[i].changed = vec![change.into()];
            self.assets[i].withdrawn = vec![remove.into()];
            self.asset_offers[i] =
                vec![serde_json::json!({"fileName":change,"versionNumber":version})];
        }
    }
}
