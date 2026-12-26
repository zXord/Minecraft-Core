use super::*;
use std::path::PathBuf;

pub(super) struct Pending {
    page: Page,
    epoch: u64,
    purpose: Purpose,
    reply: Receiver<Option<PathBuf>>,
}

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Import,
    Move,
    Open(Kind),
    Parent,
}

impl Desktop {
    pub(super) fn choose_directory(&mut self, purpose: Purpose) {
        let title = match purpose {
            Purpose::Import if self.kind() == Some(Kind::Server) => {
                "Choose the previous server folder"
            }
            Purpose::Import => "Choose the previous game folder",
            Purpose::Move => "Choose a new parent folder for this profile",
            Purpose::Open(Kind::Client) => "Choose your Minecraft folder",
            Purpose::Open(Kind::Server) if self.page == Page::PackSetup => {
                "Choose an empty folder for this modpack"
            }
            Purpose::Open(Kind::Server) => "Choose an empty folder or open an existing server",
            Purpose::Parent => "Choose where to create the named folder",
        };
        let initial = if matches!(purpose, Purpose::Parent) {
            self.setup
                .destination()
                .ok()
                .and_then(|path| path.parent().map(Path::to_owned))
        } else if matches!(purpose, Purpose::Move) {
            self.instance
                .as_ref()
                .and_then(|item| item.path.parent().map(Path::to_owned))
        } else {
            None
        };
        let owner = self.picker_owner.upgrade();
        self.choose_directory_with(purpose, move || {
            let mut dialog = rfd::FileDialog::new().set_title(title);
            if let Some(window) = &owner {
                dialog = dialog.set_parent(window.as_ref());
            }
            if let Some(folder) = initial.filter(|p| p.is_dir()) {
                dialog = dialog.set_directory(folder);
            }
            dialog.pick_folder()
        });
    }

    pub(super) fn choose_directory_with(
        &mut self,
        purpose: Purpose,
        pick: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    ) {
        if self.quit || self.folder_picker.is_some() || self.busy() && !self.loading_versions() {
            return;
        }
        let (tx, reply) = mpsc::channel();
        let repaint = self.repaint.clone();
        // Shell extensions, network locations and cloud folders can all stall
        // the native picker. Keep its entire lifetime off the event loop.
        let started = std::thread::Builder::new()
            .name("folder-picker".into())
            .spawn(move || {
                let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(pick));
                if let Ok(path) = answer {
                    let _ = tx.send(path);
                }
                drop(tx);
                repaint.request_repaint();
            });
        if let Err(error) = started {
            self.error(anyhow::Error::new(error).context("Couldn’t open the folder picker."));
            return;
        }
        self.folder_picker = Some(Pending {
            page: self.page,
            epoch: self.epoch,
            purpose,
            reply,
        });
        self.repaint.request_repaint();
    }

    pub(super) fn poll_directory(&mut self) {
        let Some(pending) = &self.folder_picker else {
            return;
        };
        let answer = match pending.reply.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            answer => answer,
        };
        let pending = self.folder_picker.take().unwrap();
        if self.quit || self.page != pending.page || self.epoch != pending.epoch {
            return;
        }
        match answer {
            Ok(Some(path)) => self.accept_directory(pending.purpose, path),
            Ok(None) => {}
            Err(_) => self.error(anyhow::anyhow!("Couldn’t open the folder picker.")),
        }
    }

    pub(super) fn show_directory_wait(&self, ctx: &Context) {
        if self.folder_picker.is_some() {
            overlay(ctx, "native-picker", vec2(398., 82.), 138, |ui, r| {
                surface(ui, r, 16, PANEL, egui::Stroke::new(1_f32, BORDER));
                let center = r.left_center() + vec2(36., 0.);
                egui::Spinner::new()
                    .color(CORAL)
                    .paint_at(ui, egui::Rect::from_center_size(center, vec2(23., 23.)));
                left(
                    ui,
                    center + vec2(27., 0.),
                    "Choose a folder in the system window",
                    medium(16.),
                    WHITE,
                );
            });
        }
    }

    fn accept_directory(&mut self, purpose: Purpose, path: PathBuf) {
        let result = match purpose {
            Purpose::Import => self.review_data_folder(path),
            Purpose::Move => self.review_client_location(path),
            Purpose::Parent => self.setup.set_parent(Some(path)),
            Purpose::Open(kind) => {
                self.stop_setup_lookup();
                self.folder_selected(path, kind)
            }
        };
        self.handle(result);
    }
}
