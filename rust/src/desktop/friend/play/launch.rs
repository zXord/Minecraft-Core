//! The Play tab keeps the selected server and profile visible through launch.
use super::*;
use crate::process::{Process, State};

pub(in crate::desktop::friend) enum LaunchCard {
    Preparing(Job),
    Running(Process),
    Failed { heap: bool },
}
impl Desktop {
    pub(in crate::desktop) fn showing_launch_progress(&self) -> bool {
        self.page == Page::Play && self.task.as_ref().is_some_and(|t| t.label == LAUNCH)
    }

    pub(in crate::desktop::friend) fn launch_card(&self, id: &str) -> Option<LaunchCard> {
        if let Some(task) = self.task.as_ref().filter(|task| task.label == LAUNCH) {
            return Some(LaunchCard::Preparing(task.job.clone()));
        }
        if let Some(process) = self.hub.process(id) {
            if process.active() {
                return Some(LaunchCard::Running(process));
            }
            if process.state() == State::Failed && !self.friend.dismissed_exit {
                return Some(LaunchCard::Failed {
                    heap: process.snapshot().heap_exhausted,
                });
            }
        }
        self.friend
            .launch_failure
            .is_some()
            .then_some(LaunchCard::Failed { heap: false })
    }

    pub(in crate::desktop::friend) fn launch_state(
        &mut self,
        ui: &mut Ui,
        item: &Instance,
        card: LaunchCard,
    ) -> Result<()> {
        let progress = if let LaunchCard::Preparing(job) = &card {
            Some(job.progress())
        } else {
            None
        };
        let origin = if let LaunchCard::Preparing(job) = &card {
            let sources = transfer_summary(job);
            (!sources.is_empty()).then_some(sources)
        } else {
            None
        };
        let build = self.friend.game_build();
        let (icon, title, color, message, button, enabled) = match &card {
            LaunchCard::Preparing(job) => {
                let text = origin
                    .as_deref()
                    .or_else(|| progress.as_ref().map(|p| p.label.as_str()))
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Preparing game files…");
                let cancelling = job.check().is_err();
                (
                    Icon::Rocket,
                    "Launching Minecraft…",
                    LIGHT,
                    text,
                    if cancelling {
                        "Cancelling…"
                    } else {
                        "Cancel launch"
                    },
                    !cancelling && !job.committing(),
                )
            }
            LaunchCard::Running(process) => {
                let stopping = process.state() == State::Stopping;
                (
                    Icon::Gamepad2,
                    if stopping {
                        "Stopping Minecraft…"
                    } else {
                        "Minecraft is running"
                    },
                    GOOD,
                    build.as_deref().unwrap_or("Playing on this computer"),
                    if stopping {
                        "Stopping…"
                    } else {
                        "Stop Minecraft"
                    },
                    !stopping,
                )
            }
            LaunchCard::Failed { heap: true } => (
                Icon::MemoryStick,
                "Minecraft ran out of memory",
                ERROR,
                "Raise Max RAM in Launch options.",
                "Adjust memory",
                !self.busy(),
            ),
            LaunchCard::Failed { heap: false } => (
                Icon::CircleX,
                if self.friend.launch_failure.is_some() {
                    "Couldn’t start Minecraft"
                } else {
                    "Minecraft closed unexpectedly"
                },
                ERROR,
                self.friend
                    .launch_failure
                    .as_ref()
                    .map_or("Check the game log for details.", |(msg, _)| msg.as_str()),
                "Back to Play",
                !self.busy(),
            ),
        };
        let indicator = match &card {
            LaunchCard::Preparing(job) if job.traffic().transferring() => job.traffic().fraction(),
            _ => progress
                .as_ref()
                .filter(|p| p.total > 0)
                .map(|p| p.fraction()),
        };
        let s = scene::scale(ui).clamp(0.8, 1.12);
        let area = self.player_stage(
            ui,
            item,
            (if indicator.is_some() { 241. } else { 209. }) * s,
        );
        let body = area.shrink2(vec2(25. * s, 23. * s));
        let p = body.min + vec2(18., 21.) * s;
        glyph(ui, p, icon, 35. * s, color);
        left(ui, p + vec2(37. * s, 0.), title, bold(27. * s), WHITE);
        let note = at(
            body.left() + 55. * s,
            body.top() + 44. * s,
            body.width() - 55. * s,
            34. * s,
        );
        truncate(ui, note, message, regular(19. * s), DIM, Align::Min);
        ui.interact(note, ui.id().with("launch-note"), egui::Sense::hover())
            .on_hover_text(message);
        if let Some(fraction) = indicator {
            let meter = at(body.left(), body.top() + 92. * s, body.width(), 8. * s);
            surface(ui, meter, 4, BUTTON, Stroke::NONE);
            surface(
                ui,
                at(
                    meter.left(),
                    meter.top(),
                    meter.width() * fraction,
                    meter.height(),
                ),
                4,
                CORAL,
                Stroke::NONE,
            );
        }
        let actions = at(body.left(), body.bottom() - 62. * s, body.width(), 62. * s);
        let minor = at(
            actions.left(),
            actions.top(),
            actions.width() * 0.405,
            actions.height(),
        );
        let main = at(
            minor.right() + 14. * s,
            actions.top(),
            actions.right() - minor.right() - 14. * s,
            actions.height(),
        );
        let clicked = match &card {
            LaunchCard::Failed { heap } => {
                if ActionStyle::Secondary.button(
                    ui,
                    minor,
                    Some(Icon::Terminal),
                    if self.friend.launch_failure.is_some() {
                        "Open log"
                    } else {
                        "Game log"
                    },
                    true,
                    19. * s,
                ) {
                    if let Some((_, id)) = &self.friend.launch_failure {
                        self.open_log_entry(*id);
                    } else if let Some(process) = self.hub.process(&item.id) {
                        let version = self.friend.game_version().to_owned();
                        self.open_terminal(item.id.clone(), version, process);
                    }
                }
                let icon = if *heap {
                    Icon::MemoryStick
                } else {
                    Icon::ArrowLeft
                };
                scene::cta(ui, main, icon, button, enabled, 21. * s)
            }
            LaunchCard::Running(process) => {
                #[cfg(windows)]
                if scene::cta(ui, main, Icon::Gamepad2, "Return to game", enabled, 22. * s)
                    && !process.return_to_game()
                {
                    self.notify("If Minecraft is still opening, wait a moment or use Alt+Tab.");
                }
                #[cfg(not(windows))]
                let _ = process;
                ActionStyle::Stop.button(
                    ui,
                    if cfg!(windows) { minor } else { actions },
                    Some(Icon::CircleStop),
                    button,
                    enabled,
                    19. * s,
                )
            }
            LaunchCard::Preparing(_) => {
                ActionStyle::Secondary.button(ui, actions, Some(Icon::X), button, enabled, 20. * s)
            }
        };
        if clicked {
            match card {
                LaunchCard::Preparing(job) => {
                    job.request_cancel();
                }
                LaunchCard::Running(process) => process.stop()?,
                LaunchCard::Failed { heap } => {
                    self.friend.dismissed_exit = true;
                    self.friend.launch_failure = None;
                    self.clear_notices();
                    if heap {
                        self.play_panel = PlayPanel::Launch;
                    }
                }
            }
        }
        Ok(())
    }
}
