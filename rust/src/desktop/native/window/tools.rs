//! Each secondary window owns its input, accessibility tree, repaint
//! deadline, and software surface. Closing it leaves the application and
//! game process alone.
use super::*;

#[derive(Clone, PartialEq, Eq)]
enum Kind {
    Logger,
    Client(String),
}
impl Kind {
    fn open(&self, app: &Desktop) -> bool {
        match self {
            Kind::Logger => app.logger_open(),
            Kind::Client(id) => app.terminals.contains_key(id),
        }
    }
    fn close(&self, app: &mut Desktop) {
        match self {
            Kind::Logger => app.close_logger(),
            Kind::Client(id) => {
                app.terminals.remove(id);
            }
        }
        app.ctx.request_repaint();
    }
}

pub(super) struct Tool {
    kind: Kind,
    pub(super) view: View,
    next: Option<Instant>,
    last: Option<Instant>,
    poll: Option<Instant>,
}
impl Tool {
    fn new(driver: &Driver, event_loop: &ActiveEventLoop, kind: Kind) -> Result<Self> {
        let shell = &driver.shell;
        let (title, size, min) = match &kind {
            Kind::Logger => (
                "Core Launcher · App log".to_string(),
                [1200., 800.],
                [800., 600.],
            ),
            Kind::Client(id) => {
                let version = &shell.desktop.terminals[id].version;
                (
                    format!("Core Launcher · Game log · {version}"),
                    [800., 500.],
                    [650., 300.],
                )
            }
        };
        let ctx = Context::default();
        style::configure(&ctx);
        let builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_icon(driver.icon.clone())
            .with_inner_size(size)
            .with_min_inner_size(min)
            .with_resizable(true)
            .with_maximize_button(true)
            .with_visible(false);
        let view = View::from_viewport(shell, event_loop, &ctx, builder, size)?;
        let id = view.window.id();
        let proxy = shell
            .wake
            .proxy
            .get()
            .context("Missing window loop")?
            .clone();
        ctx.set_request_repaint_callback(move |request| {
            if let Some(at) = Instant::now().checked_add(request.delay) {
                let _ = proxy.send_event(Event::ToolRepaint(id, at));
            }
        });
        Ok(Self {
            kind,
            view,
            next: Some(Instant::now()),
            last: None,
            poll: None,
        })
    }
    pub(super) fn id(&self) -> WindowId {
        self.view.window.id()
    }
    pub(super) fn close(&self, app: &mut Desktop) {
        self.kind.close(app);
    }
    pub(super) fn schedule(&mut self, requested: Instant) {
        let at = repaint_at(requested, self.last);
        self.next = Some(self.next.map_or(at, |prev| prev.min(at)));
    }
    pub(super) fn request(&mut self, now: Instant, app: &Desktop) -> Option<Instant> {
        if self.view.window.is_minimized() == Some(true) {
            self.next = None;
            return None;
        }
        if let Kind::Client(id) = &self.kind
            && let Some(terminal) = app.terminals.get(id)
            && self.poll.is_none_or(|at| at <= now)
        {
            if terminal.changed() {
                self.schedule(now);
            }
            self.poll = terminal.ticking().then(|| now + Duration::from_millis(300));
        }
        if self.next.is_some_and(|at| at <= now) {
            self.next = None;
            self.view.window.request_redraw();
        }
        self.next.into_iter().chain(self.poll).min()
    }
    pub(super) fn event(&mut self, app: &mut Desktop, event: WindowEvent) -> Result<()> {
        if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
            self.close(app);
            return Ok(());
        }
        if !self.kind.open(app) || app.quit {
            return Ok(());
        }
        let view = &mut self.view;
        let response = view.gui.on_window_event(&view.window, &event);
        if view.window.is_minimized() == Some(true) {
            view.surface = None;
            view.painter.park(view.gui.egui_ctx());
            self.next = None;
        } else if matches!(event, WindowEvent::RedrawRequested) {
            self.paint(app)?;
        } else if response.repaint {
            self.schedule(Instant::now());
        }
        Ok(())
    }
    fn paint(&mut self, app: &mut Desktop) -> Result<()> {
        self.last = Some(Instant::now());
        self.next = None;
        let view = &mut self.view;
        let ctx = view.gui.egui_ctx().clone();
        let mut input = view.gui.take_egui_input(&view.window);
        egui_winit::update_viewport_info(
            input.viewports.entry(ViewportId::ROOT).or_default(),
            &ctx,
            &view.window,
            view.first,
        );
        let mut output = ctx.run(input, |ctx| match &self.kind {
            Kind::Logger => app.show_logger(ctx),
            Kind::Client(id) => {
                if let Some(terminal) = app.terminals.get_mut(id) {
                    terminal.draw(ctx);
                }
            }
        });
        let main = output
            .viewport_output
            .remove(&ViewportId::ROOT)
            .context("Missing tool viewport")?;
        view.gui
            .handle_platform_output(&view.window, std::mem::take(&mut output.platform_output));
        view.present(&ctx, output)?;
        let mut actions = vec![];
        egui_winit::process_viewport_commands(
            &ctx,
            &mut egui::ViewportInfo::default(),
            main.commands,
            &view.window,
            &mut actions,
        );
        for a in actions {
            use egui_winit::ActionRequested;
            let event = match a {
                ActionRequested::Cut => egui::Event::Cut,
                ActionRequested::Copy => egui::Event::Copy,
                ActionRequested::Paste => {
                    egui::Event::Paste(view.gui.clipboard_text().unwrap_or_default())
                }
                ActionRequested::Screenshot(_) => continue,
            };
            view.gui.egui_input_mut().events.push(event);
            view.window.request_redraw();
        }
        if let Some(at) = Instant::now().checked_add(main.repaint_delay) {
            self.schedule(at);
        }
        Ok(())
    }
}
impl Driver {
    pub(super) fn sync_tools(&mut self, event_loop: &ActiveEventLoop) {
        let app = &mut self.shell.desktop;
        if app.quit {
            self.tools.clear();
            return;
        }
        self.tools.retain(|t| t.kind.open(app));
        if !app.logger_open() && app.terminals.is_empty() {
            return;
        }
        let focus = std::mem::take(&mut app.logger_focus);
        let mut kinds = Vec::new();
        if app.logger_open() {
            kinds.push(Kind::Logger);
        }
        for (id, terminal) in &mut app.terminals {
            let kind = Kind::Client(id.clone());
            if std::mem::take(&mut terminal.reopen) {
                self.tools.retain(|t| t.kind != kind);
            }
            kinds.push(kind);
        }
        for kind in kinds {
            if let Some(existing) = self.tools.iter_mut().find(|v| v.kind == kind) {
                if focus && kind == Kind::Logger {
                    existing.view.window.set_minimized(false);
                    existing.view.window.focus_window();
                    existing.view.window.request_redraw();
                }
                continue;
            }
            let result = Tool::new(self, event_loop, kind.clone()).and_then(|mut tool| {
                tool.paint(&mut self.shell.desktop)?;
                self.tools.push(tool);
                Ok(())
            });
            if let Err(error) = result {
                kind.close(&mut self.shell.desktop);
                self.shell.desktop.error(error);
            }
        }
    }
}

#[cfg(all(test, windows))]
impl Driver {
    pub(super) fn probe_tools(&mut self, loop_: &ActiveEventLoop) -> Result<()> {
        let main = self
            .view
            .as_ref()
            .context("Main window is absent")?
            .window
            .id();
        self.shell.desktop.open_logger();
        self.sync_tools(loop_);
        let log = self.tools.first().context("Logger was not created")?;
        let id = log.id();
        ensure!(
            main != id && !log.view.first && log.view.surface.is_some(),
            "Logger did not present a separate window"
        );
        let size = log
            .view
            .window
            .outer_size()
            .to_logical::<f32>(log.view.window.scale_factor());
        ensure!(
            (size.width - 1200.).abs() <= 1. && (size.height - 800.).abs() <= 1.,
            "Logger has the wrong dimensions: {size:?}"
        );
        self.shell.desktop.open_logger();
        let process = crate::process::Process::fixture_client(&["[INFO] Debug output"]);
        self.shell
            .desktop
            .open_terminal("fixture".into(), "1.21.1".into(), process.clone());
        self.sync_tools(loop_);
        ensure!(
            self.tools.len() == 2 && self.tools[0].id() == id,
            "Reopening the logger duplicated it"
        );
        let console = &self.tools[1];
        let other = console.id();
        ensure!(
            other != id && other != main && !console.view.first && console.view.surface.is_some(),
            "Debug console did not paint separately"
        );
        self.window_event(loop_, id, WindowEvent::CloseRequested);
        self.sync_tools(loop_);
        ensure!(
            !self.shell.desktop.logger_open()
                && self.tools.len() == 1
                && self.tools[0].id() == other,
            "Closing the logger closed another window"
        );
        self.window_event(loop_, other, WindowEvent::CloseRequested);
        self.sync_tools(loop_);
        ensure!(
            self.tools.is_empty()
                && self.shell.desktop.terminals.is_empty()
                && process.active()
                && !self.shell.desktop.quit,
            "Closing console interrupted application or client"
        );
        println!(
            "Checked independent logger and debug windows, single-instance focus, close and process lifetime"
        );
        Ok(())
    }
}
