//! The setup process has its own small window. It shares the launcher painter,
//! fonts, input and accessibility, but never activates a game profile.
use super::*;
use crate::desktop::installer::{Action, Mode, SIZE, Step, Wizard, handoff, original};
use crate::profile::removal::Review;
use egui_winit::winit::{dpi::PhysicalPosition, event_loop::EventLoopProxy};

struct Setup {
    ctx: Context,
    window: Option<View>,
    proxy: EventLoopProxy<Event>,
    stage: PathBuf,
    wizard: Wizard,
    review: Option<Review>,
    worker: Option<Receiver<Result<()>>>,
    code: i32,
    next: Option<Instant>,
}

impl Setup {
    fn create(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let monitor = event_loop.primary_monitor();
        let scale = monitor.as_ref().map_or(1., |m| {
            let size = m.size().to_logical::<f32>(m.scale_factor());
            ((size.width - 28.) / SIZE[0])
                .min((size.height - 72.) / SIZE[1])
                .clamp(0.5, 1.)
        });
        let outer = [SIZE[0] * scale, SIZE[1] * scale];
        self.ctx.options_mut(|o| o.zoom_with_keyboard = false);
        self.ctx.set_zoom_factor(scale);
        let viewport = egui::ViewportBuilder::default()
            .with_app_id("CoreLauncher.Setup")
            .with_title(match self.wizard.mode {
                Mode::Install => "Install Core Launcher",
                Mode::Replace => "Replace Minecraft Core",
                Mode::Update | Mode::AutoUpdate => "Update Core Launcher",
                Mode::Remove => "Uninstall Core Launcher",
            })
            .with_icon(icon()?)
            .with_inner_size(outer)
            .with_resizable(false)
            .with_decorations(false)
            .with_maximize_button(false)
            .with_visible(false);
        let view = View::create(event_loop, &self.ctx, viewport, outer, self.proxy.clone())?;
        if let Some(m) = monitor {
            let pos = m.position();
            let available = m.size();
            let size = view.window.outer_size();
            view.window.set_outer_position(PhysicalPosition::new(
                pos.x + available.width.saturating_sub(size.width) as i32 / 2,
                pos.y + available.height.saturating_sub(size.height) as i32 / 2,
            ));
        }
        self.window = Some(view);
        let start = self.wizard.advance(None);
        // On Windows, a hidden window may never receive WM_PAINT. Present
        // the first frame now, just as the main launcher does.
        self.paint(event_loop)?;
        self.perform(start, event_loop)
    }

    fn perform(&mut self, action: Action, event_loop: &ActiveEventLoop) -> Result<()> {
        match action {
            Action::Wait => {}
            Action::Apply(choices) => {
                let (tx, rx) = mpsc::channel();
                let stage = self.stage.clone();
                let review = self.review.take();
                let replacement =
                    (self.wizard.mode == Mode::Replace).then(|| self.wizard.location.clone());
                let proxy = self.proxy.clone();
                std::thread::Builder::new()
                    .name("windows-setup".into())
                    .spawn(move || {
                        let result = match replacement {
                            Some(location) => original::replace(&stage, &location),
                            None => handoff::apply(&stage, review, choices),
                        };
                        let _ = tx.send(result);
                        let _ = proxy.send_event(Event::Repaint(Instant::now()));
                    })?;
                self.worker = Some(rx);
                self.window.as_ref().unwrap().window.request_redraw();
            }
            Action::Cancel | Action::Close | Action::Launch => {
                self.code = match action {
                    Action::Launch => 42,
                    Action::Cancel => 1,
                    _ if self.wizard.step == Step::Failed => 2,
                    _ => 0,
                };
                event_loop.exit();
            }
        }
        Ok(())
    }

    fn paint(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let Some(view) = self.window.as_mut() else {
            return Ok(());
        };
        let mut input = view.gui.take_egui_input(&view.window);
        let info = input.viewports.entry(ViewportId::ROOT).or_default();
        egui_winit::update_viewport_info(info, &self.ctx, &view.window, view.first);
        let mut action = Action::Wait;
        let mut output = self.ctx.run(input, |ctx| {
            let next = self.wizard.draw(ctx);
            if next != Action::Wait {
                action = next;
            }
        });
        view.gui
            .handle_platform_output(&view.window, std::mem::take(&mut output.platform_output));
        if let Some(main) = output.viewport_output.remove(&ViewportId::ROOT) {
            egui_winit::process_viewport_commands(
                &self.ctx,
                &mut egui::ViewportInfo::default(),
                main.commands,
                &view.window,
                &mut Vec::new(),
            );
        }
        let first = view.first;
        view.present(&self.ctx, output)?;
        if first {
            view.window.focus_window();
        }
        self.perform(action, event_loop)
    }
}

impl ApplicationHandler<Event> for Setup {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() && self.create(event_loop).is_err() {
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(view) = self.window.as_mut() else {
            return;
        };
        if view.window.id() != id {
            return;
        }
        let response = view.gui.on_window_event(&view.window, &event);
        match event {
            WindowEvent::CloseRequested => {
                let act = self.wizard.exit();
                let _ = self.perform(act, event_loop);
            }
            WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                self.next = None;
                if self.paint(event_loop).is_err() {
                    event_loop.exit();
                }
            }
            _ if response.repaint => view.window.request_redraw(),
            _ => {}
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        match event {
            Event::Repaint(when) => self.next = Some(self.next.map_or(when, |t| t.min(when))),
            Event::Access(event) => {
                let Some(view) = self.window.as_mut() else {
                    return;
                };
                use accesskit_winit::WindowEvent;
                match event.window_event {
                    WindowEvent::InitialTreeRequested => view.gui.egui_ctx().enable_accesskit(),
                    WindowEvent::ActionRequested(action) => {
                        view.gui.on_accesskit_action_request(action)
                    }
                    WindowEvent::AccessibilityDeactivated => {
                        view.gui.egui_ctx().disable_accesskit()
                    }
                }
                view.window.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // A minimized window may not repaint. The worker wakes the event
        // loop so an approved restart never has to wait for another frame.
        if let Some(worker) = &self.worker {
            let completed = match worker.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Setup was interrupted.")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = completed {
                self.worker = None;
                let action = self.wizard.advance(Some(result));
                if action == Action::Launch {
                    let _ = self.perform(action, event_loop);
                    return;
                }
                self.next = Some(Instant::now());
            }
        }
        let mut control = ControlFlow::Wait;
        if let Some(when) = self.next {
            if when <= Instant::now() {
                self.next = None;
                if let Some(v) = &self.window {
                    v.window.request_redraw();
                }
            } else {
                control = ControlFlow::WaitUntil(when);
            }
        }
        event_loop.set_control_flow(control);
    }
}

pub(in crate::desktop::native) fn run(mode: &std::ffi::OsStr, location: PathBuf) -> Result<i32> {
    let silent = mode == "replace-silent";
    let mode = match mode.to_str() {
        Some("install") => Mode::Install,
        Some("replace" | "replace-silent") => Mode::Replace,
        Some("update") => Mode::Update,
        Some("update-auto") => Mode::AutoUpdate,
        Some("remove") => Mode::Remove,
        _ => anyhow::bail!("Unknown setup mode"),
    };
    let exe = env::current_exe()?;
    ensure!(
        exe.file_name() == Some(std::ffi::OsStr::new("CoreSetup.exe")) && location.is_absolute(),
        "Use the setup program."
    );
    let stage = exe
        .parent()
        .context("Missing setup directory")?
        .to_path_buf();
    let temp = stage.parent().context("Missing temporary folder")?;
    ensure!(
        dunce::canonicalize(temp)? == dunce::canonicalize(env::temp_dir())?
            && stage.join("setup").is_file(),
        "Missing temporary setup session."
    );
    if silent {
        original::replace(&stage, &location)?;
        return Ok(0);
    }
    let mut wizard = Wizard::new(mode, location);
    // No --profile override or application-specific environment variable is
    // accepted. The portable Alpha, earlier launcher and custom profiles stay separate.
    let mut review = None;
    if mode == Mode::Remove {
        let data = PathBuf::from(env::var_os("APPDATA").context("Missing profile directory")?)
            .join(super::super::PROFILE);
        match Review::inspect(&data) {
            Ok(items) => {
                wizard.data = items.data_path().map(Path::to_path_buf);
                wizard.games = items
                    .games
                    .iter()
                    .map(|i| (i.name.clone(), i.path.clone()))
                    .collect();
                wizard.kept = items.kept;
                wizard.host_keys = items.host_keys;
                review = Some(items);
            }
            Err(e) => wizard.problem = e.to_string(),
        }
    }
    let event_loop = EventLoop::<Event>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let ctx = Context::default();
    style::configure(&ctx);
    let repaint = proxy.clone();
    ctx.set_request_repaint_callback(move |request| {
        if let Some(when) = Instant::now().checked_add(request.delay) {
            let _ = repaint.send_event(Event::Repaint(when));
        }
    });
    let mut driver = Setup {
        ctx,
        proxy,
        window: None,
        stage,
        wizard,
        review,
        worker: None,
        code: 3,
        next: None,
    };
    event_loop.run_app(&mut driver)?;
    Ok(driver.code)
}
