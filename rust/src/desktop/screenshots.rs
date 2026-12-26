//! Client gallery. The desktop only handles visible textures. A single reader
//! lists the active profile's files and prepares one requested image at a time.
mod files;
mod recycle;
#[cfg(test)]
mod tests;
mod view;

use super::*;
use files::{Album, Pixels, Shot};
use std::{collections::HashMap, time::SystemTime};

const TILES: usize = 36;
const POLL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Gallery {
    reader: Option<mpsc::SyncSender<Work>>,
    session: Session,
    selected: Option<String>,
}

#[derive(Default)]
struct Session {
    album: Option<Album>,
    pending: Option<Receiver<Reply>>,
    rescan: bool,
    poll: Option<Instant>,
    failed: bool,
    tiles: HashMap<Shot, (u64, Option<Preview>)>,
    large: Option<(Shot, Option<Preview>)>,
    zoom: view::Zoom,
}

struct Preview {
    original: (u32, u32),
    digest: Option<[u8; 32]>,
    texture: egui::TextureHandle,
}

enum GalleryAction {
    Open,
    Copy(Shot, [u8; 32]),
    Delete(Shot, [u8; 32]),
}

enum Request {
    List(Option<SystemTime>),
    Image(Shot, bool),
}

struct Work {
    item: Instance,
    request: Request,
    reply: Sender<Reply>,
}

enum Reply {
    Listed(Result<Option<Album>>),
    Decoded(Shot, bool, Option<Pixels>),
}

impl Work {
    fn read(self, repaint: &Repaint) {
        let root = self.item.root();
        let result = match self.request {
            Request::List(since) => Reply::Listed(root.and_then(|r| files::list(&r, since))),
            Request::Image(shot, large) => {
                let pixels = root.and_then(|r| files::decode(&r, &shot, large)).ok();
                Reply::Decoded(shot, large, pixels)
            }
        };
        if self.reply.send(result).is_ok() {
            repaint.request_repaint();
        }
    }
}

impl Preview {
    fn upload(ctx: &Context, pixels: Pixels) -> Self {
        Self {
            original: pixels.original,
            digest: pixels.digest,
            texture: ctx.load_texture("screenshot", pixels.image, egui::TextureOptions::LINEAR),
        }
    }
}

impl Session {
    fn receive(&mut self, ctx: &Context) {
        let Some(pending) = &self.pending else { return };
        let result = match pending.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.unavailable();
                return;
            }
        };
        self.pending = None;
        match result {
            Reply::Listed(Ok(index)) => {
                self.failed = false;
                self.poll = Some(Instant::now() + POLL);
                if let Some(album) = index {
                    self.tiles.retain(|key, _| album.shots.contains(key));
                    if self
                        .large
                        .as_ref()
                        .is_some_and(|(key, _)| !album.shots.contains(key))
                    {
                        self.large = None;
                    }
                    self.album = Some(album);
                }
            }
            Reply::Listed(Err(_)) => self.unavailable(),
            Reply::Decoded(shot, large, pixels) => {
                let preview = pixels.map(|p| Preview::upload(ctx, p));
                if large {
                    self.large = Some((shot, preview));
                    self.zoom = Default::default();
                } else {
                    if self.tiles.len() >= TILES
                        && let Some(oldest) = self
                            .tiles
                            .iter()
                            .min_by_key(|(_, (frame, _))| frame)
                            .map(|(k, _)| k.clone())
                    {
                        self.tiles.remove(&oldest);
                    }
                    self.tiles
                        .insert(shot, (ctx.cumulative_frame_nr(), preview));
                }
            }
        }
    }

    fn unavailable(&mut self) {
        *self = Self {
            failed: true,
            ..Default::default()
        };
    }

    fn next(&mut self, ctx: &Context, visible: Option<Request>) -> Option<Request> {
        if self.pending.is_some() {
            return None;
        }
        if self.rescan || self.album.is_none() && !self.failed {
            return Some(Request::List(None));
        }
        if let Some(deadline) = self.poll {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // F2 may have created the file without finishing the write.
                // Updating its bytes doesn't always touch the folder timestamp.
                // Retry metadata only for recent failures. Stable bad files
                // remain cached and don't trigger a decode loop.
                let recent = |shot: &Shot| {
                    shot.modified
                        .elapsed()
                        .is_ok_and(|age| age < Duration::from_secs(60))
                };
                let writing = self
                    .large
                    .as_ref()
                    .is_some_and(|(s, p)| p.is_none() && recent(s))
                    || self
                        .tiles
                        .iter()
                        .any(|(s, (_, p))| p.is_none() && recent(s));
                let since = if writing {
                    None
                } else {
                    self.album.as_ref()?.modified
                };
                return Some(Request::List(since));
            }
            ctx.request_repaint_after(left);
        }
        visible
    }
}

impl Gallery {
    fn showing(&self, shot: &Shot, digest: [u8; 32]) -> bool {
        let selected = self.selected.as_ref().map_or_else(
            || {
                self.session
                    .album
                    .as_ref()
                    .is_some_and(|a| a.shots.as_slice() == std::slice::from_ref(shot))
            },
            |name| name == &shot.name,
        );
        selected
            && matches!(&self.session.large,Some((s,Some(p))) if s==shot && p.digest==Some(digest))
    }

    pub(super) fn back(&mut self) {
        if !self.session.zoom.reset() {
            self.selected = None;
        }
    }

    pub(super) fn park(&mut self) {
        // A late result is delivered only to its original receiver. Discarding
        // it also releases every texture before the native painter is parked.
        self.session = Session::default();
    }

    pub(super) fn clear(&mut self) {
        self.park();
        self.selected = None;
    }

    fn request(&mut self, item: &Instance, request: Request, repaint: &Repaint) -> Result<()> {
        if self.reader.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Work>(1);
            let repaint = repaint.clone();
            std::thread::Builder::new()
                .name("screenshots".into())
                .spawn(move || {
                    while let Ok(work) = rx.recv() {
                        work.read(&repaint);
                    }
                })?;
            self.reader = Some(tx);
        }
        let (reply, pending) = mpsc::channel();
        let work = Work {
            item: item.clone(),
            request,
            reply,
        };
        match self.reader.as_ref().unwrap().try_send(work) {
            Ok(()) => {
                self.session.rescan = false;
                self.session.pending = Some(pending);
            }
            Err(mpsc::TrySendError::Full(_)) => {
                // The previous profile may still have a read in flight.
                repaint.request_repaint();
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.reader = None;
                self.session.unavailable();
            }
        }
        Ok(())
    }
}

impl Desktop {
    pub(super) fn screenshots_ui(&mut self, ui: &mut Ui) -> Result<()> {
        let item = self.instance.as_ref().context("Choose a client first")?;
        ensure!(item.kind == Kind::Client, "Screenshots belong to a client");
        let keyboard = !self.busy()
            && !self.sidebar
            && !self.preferences.open
            && self.confirm.is_none()
            && !self.notifications_open
            && !self.updates.popup
            && !self.downloads.visible()
            && !egui::Popup::is_any_open(ui.ctx());
        let gallery = &mut self.gallery;
        gallery.session.receive(ui.ctx());
        let (action, visible) = section(ui, f32::MAX, 16., |ui| gallery.show(ui, keyboard));
        if let Some(request) = gallery.session.next(ui.ctx(), visible)
            && let Err(error) = gallery.request(item, request, &self.repaint)
        {
            gallery.session.unavailable();
            return Err(error);
        }
        let Some(action) = action.filter(|_| keyboard) else {
            return Ok(());
        };
        let item = item.clone();
        match action {
            GalleryAction::Open => self.run(
                "Opening screenshots",
                move |_, _| preferences::open_folder(item.root()?.dir(files::FOLDER)?.path()),
                |_, ()| Ok(()),
            ),
            GalleryAction::Copy(shot, digest) => {
                let ctx = ui.ctx().clone();
                self.run(
                    "Copying screenshot",
                    move |_, _| files::original(&item.root()?, &shot, digest),
                    move |app, image| {
                        ctx.copy_image(image);
                        app.notify("Screenshot copied");
                        Ok(())
                    },
                );
            }
            GalleryAction::Delete(shot, digest) => {
                self.confirm(
                    Confirmation::Destructive,
                    "Delete screenshot?",
                    format!("Move {} to the Recycle Bin?", shot.name),
                    "Move to Recycle Bin",
                    move |app| {
                        let current = app.selected()?;
                        ensure!(
                            current.kind == Kind::Client
                                && current.id == item.id
                                && current.path == item.path
                                && app.gallery.showing(&shot, digest),
                            "Your selection changed. Open the screenshot again."
                        );
                        app.run(
                            "Moving screenshot to the Recycle Bin",
                            move |_, job| {
                                job.check()?;
                                Ok(files::recycle(&item.root()?, &shot, digest))
                            },
                            |app, result| {
                                app.gallery.clear();
                                result?;
                                app.notify("Screenshot moved to the Recycle Bin");
                                Ok(())
                            },
                        );
                        Ok(())
                    },
                );
            }
        }
        Ok(())
    }
}
