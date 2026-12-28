//! An interrupted transaction can affect any instance, including a client
//! without a host. Offer recovery before reading partially published settings.
use super::*;
use crate::transaction;

/// Keep the post-operation journal check on the worker when reviewing
/// content and downloading from Play. A changed destination, error or
/// pending journal still takes the full recovery path on the desktop.
#[derive(Default)]
pub(super) struct Checked(Option<Instance>);

impl Checked {
    pub(super) fn current(app: &Desktop) -> Option<&Instance> {
        app.instance.as_ref().filter(|item| {
            matches!(app.page, Page::Mods | Page::Play) && !item.blocked && app.recovery.is_none()
        })
    }
    pub(super) fn inspect(target: Option<Instance>, job: &Job) -> Self {
        let Some(item) = target.filter(|_| job.check().is_ok()) else {
            return Self::default();
        };
        let start = Instant::now();
        let result = item
            .root()
            .and_then(|root| transaction::needs_recovery(&root));
        let ms = start.elapsed().as_millis();
        if ms >= 100 {
            job.annotate(serde_json::json!({"recoveryCheckMs": ms}));
        }
        Self(matches!(result, Ok(false)).then_some(item))
    }
    pub(super) fn covers(&self, app: &Desktop) -> bool {
        self.0
            .as_ref()
            .zip(Self::current(app))
            .is_some_and(|(then, now)| {
                then.id == now.id
                    && then.kind == now.kind
                    && then.path == now.path
                    && then.extra == now.extra
            })
    }
}

#[test]
fn clean_content_checks_travel_with_the_completed_worker_and_never_cross_folders() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut app = Desktop::open(root.dir("profile")?.path(), &Context::default())?;
    app.page = Page::Mods;
    let folder = root.dir("host")?;
    app.instance = Some(Instance::new(Kind::Server, "example", folder.path())?);
    let check = |app: &mut Desktop| -> Result<Checked> {
        app.run("Reading installed content", |_, _| Ok(()), |_, _| Ok(()));
        let Event::Completed(_, _, done) = app
            .receiver
            .recv_timeout(std::time::Duration::from_secs(8))?
        else {
            anyhow::bail!("Missing completed job");
        };
        app.task = None;
        done?(app)
    };
    let clean = check(&mut app)?;
    assert!(clean.covers(&app));
    app.page = Page::ClientSetup;
    assert!(!clean.covers(&app));
    app.page = Page::Play;
    app.instance.as_mut().unwrap().path = root.dir("other")?.path().into();
    assert!(!clean.covers(&app));
    app.instance.as_mut().unwrap().path = folder.path().into();
    folder.dir(".minecraft-core-transaction")?;
    assert!(!check(&mut app)?.covers(&app));
    app.check_interrupted();
    assert!(app.recovery.is_some());
    Ok(())
}

#[derive(Clone)]
pub(super) struct Pending {
    pub root: Root,
    pub setup: Option<Kind>,
    pub message: Option<(String, u64)>,
    pub cleanup: bool,
}

impl Pending {
    pub(super) fn new(root: Root, setup: Option<Kind>, message: Option<(String, u64)>) -> Self {
        Self {
            cleanup: transaction::cleanup_pending(&root).unwrap_or(false),
            root,
            setup,
            message,
        }
    }
}

impl Desktop {
    pub(super) fn check_interrupted(&mut self) {
        if self.recovery.is_some() {
            return;
        }
        let (root, setup) = match self.page {
            Page::PackSetup | Page::Custom | Page::Standalone | Page::ClientSetup => {
                let Some(path) = self.setup.folder.as_deref() else {
                    return;
                };
                (
                    Root::open(path),
                    Some(
                        if matches!(self.page, Page::ClientSetup | Page::Standalone) {
                            Kind::Client
                        } else {
                            Kind::Server
                        },
                    ),
                )
            }
            Page::Home | Page::Choose | Page::Method | Page::PersonalPack => return,
            _ => (self.root(), None),
        };
        if let Ok(root) = root {
            match transaction::needs_recovery(&root) {
                Ok(false) => {}
                result => {
                    let message = result.err().map(|e| self.record_error(&e));
                    self.recovery = Some(Pending::new(root, setup, message));
                }
            }
        }
    }

    fn recover_instance(&mut self, pending: Pending, stop: bool) {
        self.run(
            "Recovering files",
            move |hub, job| {
                for item in hub
                    .instances()
                    .into_iter()
                    .filter(|i| i.path == pending.root.path())
                {
                    if !stop {
                        ensure!(
                            !hub.active(&item.id) && !hub.hosting(&item.id),
                            "Stop the running instance before recovery"
                        );
                    } else {
                        hub.stop_and_wait(&item.id, &job)?;
                        if hub.hosting(&item.id) {
                            hub.stop_host(&item.id)?;
                        }
                    }
                }
                job.check()?;
                transaction::recover(&pending.root)?;
                Ok(pending)
            },
            |app, done| {
                app.recovery_complete(done)?;
                app.notify("Recovery completed.");
                Ok(())
            },
        );
    }
    fn recovery_complete(&mut self, done: Pending) -> Result<()> {
        self.recovery = None;
        if let Some(ticket) = self.setup.recovering.take() {
            self.setup = Default::default();
            self.pack = Default::default();
            self.go(Page::Method);
            if ticket.recover_target(&self.profile.root).is_ok() {
                self.reopen_setup(&ticket)?;
            } else {
                self.notify(
                    "Recovery completed. The setup was not published. Start a fresh review.",
                );
                return Ok(());
            }
        } else if let Some(kind) = done.setup {
            self.setup = Default::default();
            if self.page == Page::PackSetup {
                self.page = Page::Custom;
                self.pack = Default::default();
            }
            self.folder_selected(done.root.path().to_path_buf(), kind)?;
        } else {
            self.reload();
        }
        Ok(())
    }

    /// Only leave an unregistered folder. A saved instance must stay blocked
    /// until its transaction has been recovered or another instance is chosen.
    pub(super) fn leave_setup_recovery(&mut self) {
        let Some(kind) = self.recovery.as_ref().and_then(|p| p.setup) else {
            return;
        };
        if self.busy() {
            return;
        }
        self.recovery = None;
        if kind == Kind::Server {
            self.start_setup(Page::Method);
        } else if self.page == Page::Standalone {
            self.start_setup(Page::Standalone);
        } else {
            self.start_setup(Page::ClientSetup);
        }
    }

    pub(super) fn recovery_ui(&mut self, ui: &mut Ui) {
        let Some(pending) = self.recovery.clone() else {
            return;
        };
        let active = self
            .hub
            .running()
            .iter()
            .any(|i| i.path == pending.root.path());
        let (refresh, recover, leave) = self.recovery_panel(ui, &pending, active);
        if leave {
            self.leave_setup_recovery();
        } else if refresh {
            match transaction::needs_recovery(&pending.root) {
                Ok(true) => {
                    if let Some(p) = &mut self.recovery {
                        p.message = None;
                        p.cleanup = transaction::cleanup_pending(&p.root).unwrap_or(false);
                    }
                }
                Ok(false) => {
                    let result = self.recovery_complete(pending);
                    self.handle(result);
                }
                Err(e) => self.recovery_failure(&e),
            }
        } else if recover {
            if active {
                self.confirm(
                    crate::desktop::Confirmation::Protected,
                    "Stop and recover?",
                    "Minecraft and file sharing for this folder will stop before recovery.",
                    "Stop and recover",
                    move |app| {
                        app.recover_instance(pending, true);
                        Ok(())
                    },
                );
            } else {
                self.recover_instance(pending, false);
            }
        }
    }

    pub(super) fn recovery_failure(&mut self, error: &anyhow::Error) {
        let record = self.record_error(error);
        if let Some(pending) = &mut self.recovery {
            pending.message = Some(record);
        }
    }
}
