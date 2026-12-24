//! Recovery takes priority over the workspace. Do not inspect a partially
//! installed modpack just to build navigation for a blocked action.
use super::*;
use crate::desktop::recovery::Pending;

impl Desktop {
    pub(in crate::desktop) fn recovery_panel(
        &mut self,
        ui: &mut Ui,
        pending: &Pending,
        active: bool,
    ) -> (bool, bool, bool) {
        let enabled = !self.busy();
        let setup = pending.setup.is_some();
        let folder = pending.root.path().display().to_string();
        let client = pending.setup.or_else(|| self.kind()) == Some(Kind::Client);
        let (title, message) = if pending.cleanup {
            (
                "Cleanup interrupted",
                "Your changes were saved. Clear the temporary files to continue.",
            )
        } else if setup {
            (
                "Unfinished setup",
                "Recover this folder before using it, or go back to choose another.",
            )
        } else if client {
            (
                "Recover your client",
                "A file change was interrupted. Recover the files before playing.",
            )
        } else {
            (
                "Recover your server",
                "A file change was interrupted. Recover the files before starting this server.",
            )
        };
        row(ui, 22.);
        section(ui, 826., 16., |ui| {
            lifecycle::panel(ui, |ui| {
                let heading = row(ui, 43.);
                glyph(
                    ui,
                    heading.left_center() + vec2(14., 0.),
                    Icon::TriangleAlert,
                    25.,
                    WARN,
                );
                left(
                    ui,
                    heading.left_center() + vec2(41., 0.),
                    title,
                    bold(24.),
                    WHITE,
                );
                row(ui, 7.);
                matching::copy(ui, message);
                let r = row(ui, 44.);
                surface(ui, r, 8, DARK, egui::Stroke::NONE);
                path_label(ui, r.shrink2(vec2(13., 0.)), &folder, 15., INK);
                ui.interact(r, ui.id().with("recovery-path"), egui::Sense::hover())
                    .on_hover_text(folder);
                row(ui, 14.);
                if let Some((error, _)) = &pending.message {
                    lifecycle::strip(ui, "Recovery needs review", error);
                    row(ui, 12.);
                }
                let actions = row(ui, 46.);
                let recover = ActionStyle::Primary.button(
                    ui,
                    at(actions.left(), actions.top(), 194., 46.),
                    Some(Icon::RotateCcw),
                    if !enabled {
                        "Working…"
                    } else if active {
                        "Stop and recover"
                    } else if pending.cleanup {
                        "Finish cleanup"
                    } else {
                        "Recover files"
                    },
                    enabled,
                    16.,
                );
                let refresh = ActionStyle::Secondary.button(
                    ui,
                    at(actions.left() + 206., actions.top(), 155., 46.),
                    Some(Icon::RefreshCw),
                    "Check again",
                    enabled,
                    16.,
                );
                if let Some((_, id)) = &pending.message
                    && ActionStyle::Secondary.button(
                        ui,
                        at(actions.left() + 372., actions.top(), 132., 46.),
                        Some(Icon::Terminal),
                        "Open log",
                        true,
                        15.,
                    )
                {
                    self.open_log_entry(*id);
                }
                let leave = setup
                    && ActionStyle::Quiet.button(
                        ui,
                        at(actions.right() - 114., actions.top(), 114., 46.),
                        Some(Icon::ArrowLeft),
                        "Back",
                        enabled,
                        16.,
                    );
                (refresh, recover, leave)
            })
        })
    }
}
