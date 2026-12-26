//! Native windows. Each persistent egui context holds view state while the
//! pixel buffer belongs only to a visible window.
use super::*;
use egui::ViewportId;
use egui_software_backend::BufferMutRef;
use egui_winit::{
    accesskit_winit,
    winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
        window::{Window, WindowId},
    },
};
use std::{num::NonZeroU32, sync::Arc};

pub(super) enum Event {
    Tray,
    Repaint(Instant),
    ToolRepaint(WindowId, Instant),
    Access(accesskit_winit::Event),
    #[cfg(all(test, windows))]
    QuitTimeout,
}
impl From<accesskit_winit::Event> for Event {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Access(event)
    }
}

#[derive(Default)]
struct Painter(Option<style::backdrop::Renderer>);
impl Painter {
    fn park(&mut self, ctx: &Context) {
        style::icons::release(ctx);
        style::media::release(ctx);
        // The painter holds both the full canvas and per-widget pixel caches.
        // We can rebuild the font atlas from egui if it is the only texture.
        if self.0.is_some() && ctx.tex_manager().read().num_allocated() == 1 {
            self.0 = None;
        }
    }
    fn draw(&mut self, ctx: &Context, target: &mut BufferMutRef<'_>, mut output: egui::FullOutput) {
        let id = egui::TextureId::default();
        if self.0.is_none()
            && !output
                .textures_delta
                .set
                .iter()
                .any(|(key, delta)| *key == id && delta.pos.is_none())
        {
            // On restore, an unchanged atlas has no delta at all. A partial
            // update contains only the glyphs introduced in this frame.
            let atlas = ctx.fonts(|fonts| fonts.image());
            output.textures_delta.set.retain(|(key, _)| *key != id);
            output.textures_delta.set.push((
                id,
                egui::epaint::ImageDelta::full(atlas, egui::TextureOptions::LINEAR),
            ));
        }
        let painter = self.0.get_or_insert_with(Default::default);
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        style::backdrop::paint(
            painter,
            target,
            &primitives,
            output.textures_delta,
            output.pixels_per_point,
        );
    }
}
/// Unlike a vsynced GPU swap, a Win32 buffer copy does not pace animations.
fn repaint_at(request: Instant, last: Option<Instant>) -> Instant {
    last.map_or(request, |last| {
        request.max(last + Duration::from_nanos(1_000_000_000 / 60))
    })
}

struct View {
    gui: egui_winit::State,
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    display: softbuffer::Context<Arc<Window>>,
    window: Arc<Window>,
    painter: Painter,
    first: bool,
}
fn render_error(err: softbuffer::SoftBufferError) -> anyhow::Error {
    anyhow::anyhow!("Could not draw the Core Launcher window. {err}")
}

fn content_size(window: &Window, outer: egui::Vec2) -> egui_winit::winit::dpi::LogicalSize<f32> {
    let scale = window.scale_factor();
    let frame = window.outer_size().to_logical::<f32>(scale);
    let inner = window.inner_size().to_logical::<f32>(scale);
    egui_winit::winit::dpi::LogicalSize::new(
        outer.x - (frame.width - inner.width).max(0.),
        outer.y - (frame.height - inner.height).max(0.),
    )
}

impl View {
    fn new(shell: &Shell, icon: egui::IconData, event_loop: &ActiveEventLoop) -> Result<Self> {
        let ctx = &shell.desktop.ctx;
        style::configure(ctx);
        let outer = dimensions(shell.desktop.settings());
        let viewport = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_app_id(if crate::update::enabled() {
                "MinecraftCore.Rust"
            } else if ALPHA.is_some() {
                "MinecraftCore.RustAlpha"
            } else {
                "MinecraftCore.RustPreview"
            })
            .with_icon(icon)
            .with_inner_size(outer)
            .with_decorations(false)
            .with_resizable(true)
            .with_min_inner_size([800., 600.])
            .with_maximize_button(true)
            .with_visible(false);
        Self::from_viewport(shell, event_loop, ctx, viewport, outer)
    }
    fn from_viewport(
        shell: &Shell,
        event_loop: &ActiveEventLoop,
        ctx: &Context,
        viewport: egui::ViewportBuilder,
        outer: [f32; 2],
    ) -> Result<Self> {
        let proxy = shell
            .wake
            .proxy
            .get()
            .context("Window loop not available")?
            .clone();
        Self::create(event_loop, ctx, viewport, outer, proxy)
    }

    fn create(
        event_loop: &ActiveEventLoop,
        ctx: &Context,
        viewport: egui::ViewportBuilder,
        outer: [f32; 2],
        proxy: egui_winit::winit::event_loop::EventLoopProxy<Event>,
    ) -> Result<Self> {
        let window = Arc::new(egui_winit::create_window(ctx, event_loop, &viewport)?);
        // The original presets described the outside of the Windows frame.
        let [width, height] = outer;
        let _ = window.request_inner_size(content_size(&window, vec2(width, height)));
        let display = softbuffer::Context::new(window.clone()).map_err(render_error)?;
        let mut gui = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(8192),
        );
        gui.init_accesskit(event_loop, &window, proxy);
        let painter = Painter::default();
        Ok(Self {
            gui,
            display,
            window,
            surface: None,
            painter,
            first: true,
        })
    }
    fn present(&mut self, ctx: &Context, output: egui::FullOutput) -> Result<()> {
        let size = self.window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        if self.surface.is_none() {
            self.surface = Some(
                softbuffer::Surface::new(&self.display, self.window.clone())
                    .map_err(render_error)?,
            );
        }
        let surface = self.surface.as_mut().context("Window buffer is missing")?;
        surface.resize(width, height).map_err(render_error)?;
        let mut buffer = surface.buffer_mut().map_err(render_error)?;
        let mut target = BufferMutRef::new(
            bytemuck::cast_slice_mut(&mut buffer),
            size.width as usize,
            size.height as usize,
        );
        self.painter.draw(ctx, &mut target, output);
        self.window.pre_present_notify();
        buffer.present().map_err(render_error)?;
        if self.first {
            self.first = false;
            self.window.set_visible(true);
        }
        Ok(())
    }
}

#[cfg(all(windows, feature = "distribution"))]
pub(in crate::desktop::native) mod setup;
mod tools;
use tools::Tool;

struct Driver {
    view: Option<View>,
    tools: Vec<Tool>,
    shell: Shell,
    icon: egui::IconData,
    next: Option<Instant>,
    last: Option<Instant>,
    error: Option<anyhow::Error>,
    #[cfg(all(test, windows))]
    probe: Option<super::benchmark::Probe>,
}

impl Driver {
    fn hide(&mut self) {
        let Some(view) = &mut self.view else {
            return;
        };
        self.shell.desktop.hidden = true;
        self.next = None;
        view.surface = None;
        self.shell.desktop.gallery.park();
        view.painter.park(&self.shell.desktop.ctx);
        view.window.set_visible(false);
        #[cfg(all(test, windows))]
        {
            if let Some(probe) = &mut self.probe {
                probe.hidden();
            }
            self.shell
                .wake
                .parked
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
    fn wake(&mut self, loop_: &ActiveEventLoop) {
        self.shell.events();
        if self.shell.finished() {
            loop_.exit();
            return;
        }
        if self.shell.desktop.hidden {
            self.hide();
            return;
        }
        if let Some(view) = &self.view
            && self.shell.restoring
            && !self.shell.desktop.quit
        {
            view.window.set_visible(true);
            view.window.set_minimized(false);
            view.window.focus_window();
            view.window.request_redraw();
            self.shell.restoring = false;
            #[cfg(all(test, windows))]
            self.shell
                .wake
                .parked
                .store(false, std::sync::atomic::Ordering::Release);
        }
    }
    fn schedule(&mut self, at: Instant) {
        let at = repaint_at(at, self.last);
        self.next = Some(self.next.map_or(at, |prev| prev.min(at)));
    }
    fn paint(&mut self, loop_: &ActiveEventLoop) -> Result<()> {
        let Some(view) = &mut self.view else {
            return Ok(());
        };
        if self.shell.desktop.hidden {
            return Ok(());
        }
        let ctx = self.shell.desktop.ctx.clone();
        let window = &view.window;
        if window.is_minimized() == Some(true)
            || window.inner_size().width == 0
            || window.inner_size().height == 0
        {
            return Ok(());
        }
        self.last = Some(Instant::now());
        self.next = None;
        let mut input = view.gui.take_egui_input(window);
        let info = input.viewports.entry(ViewportId::ROOT).or_default();
        egui_winit::update_viewport_info(info, &ctx, window, view.first);
        let output = ctx.run(input, |ctx| {
            self.shell.desktop.draw(ctx);
            #[cfg(all(test, windows))]
            if let Some(probe) = &mut self.probe {
                probe.command(ctx);
            }
        });
        if self.shell.finished() {
            loop_.exit();
            return Ok(());
        }
        let mut output = output;
        let main = output
            .viewport_output
            .remove(&ViewportId::ROOT)
            .context("Missing main viewport")?;
        view.gui
            .handle_platform_output(window, std::mem::take(&mut output.platform_output));
        view.present(&ctx, output)?;
        if !view.first
            && let Some((kind, start)) = self.shell.first_frame.take()
        {
            self.shell.desktop.record(
                &format!("{kind} in {} ms", start.elapsed().as_millis()),
                crate::diagnostics::Level::Debug,
            );
        }
        #[cfg(all(test, windows))]
        if let Some(probe) = &mut self.probe {
            probe.presented(&view.window);
        }
        let window = &view.window;
        let mut info = egui::ViewportInfo::default();
        let mut actions = Vec::new();
        // Use the same protected close path as Alt+F4 and the tray.
        let mut closing = false;
        let commands = main
            .commands
            .into_iter()
            .filter(|cmd| {
                if matches!(cmd, egui::ViewportCommand::Close) {
                    closing = true;
                    false
                } else {
                    true
                }
            })
            .map(|cmd| match cmd {
                egui::ViewportCommand::InnerSize(size) => {
                    let size = content_size(window, size);
                    egui::ViewportCommand::InnerSize(vec2(size.width, size.height))
                }
                other => other,
            });
        egui_winit::process_viewport_commands(&ctx, &mut info, commands, window, &mut actions);
        if closing && !self.shell.desktop.quit {
            self.shell.request_quit();
            window.request_redraw();
        }
        for action in actions {
            use egui_winit::ActionRequested;
            let input = match action {
                ActionRequested::Cut => egui::Event::Cut,
                ActionRequested::Copy => egui::Event::Copy,
                ActionRequested::Paste => {
                    egui::Event::Paste(view.gui.clipboard_text().unwrap_or_default())
                }
                ActionRequested::Screenshot(_) => continue,
            };
            view.gui.egui_input_mut().events.push(input);
            window.request_redraw();
        }
        if let Some(next) = Instant::now().checked_add(main.repaint_delay) {
            self.schedule(next);
        }
        Ok(())
    }
    fn fail(&mut self, loop_: &ActiveEventLoop, error: anyhow::Error) {
        self.error = Some(error);
        loop_.exit();
    }
}
impl ApplicationHandler<Event> for Driver {
    fn resumed(&mut self, loop_: &ActiveEventLoop) {
        if self.view.is_none() {
            // Pick up actions queued between the tray wait and proxy creation.
            self.shell.events();
            if self.shell.finished() {
                loop_.exit();
                return;
            }
            self.shell.restoring = false;
            match View::new(&self.shell, self.icon.clone(), loop_) {
                Ok(view) => {
                    self.shell.desktop.picker_owner = Arc::downgrade(&view.window);
                    self.view = Some(view);
                }
                Err(err) => {
                    self.fail(loop_, err);
                    return;
                }
            }
            if let Err(err) = self.paint(loop_) {
                self.fail(loop_, err);
            }
        }
    }
    fn window_event(&mut self, loop_: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(tool) = self.tools.iter_mut().find(|t| t.id() == id) {
            let app = &mut self.shell.desktop;
            if let Err(error) = tool.event(app, event) {
                tool.close(app);
                app.error(error);
            }
            return;
        }
        let Some(view) = &mut self.view else { return };
        if view.window.id() != id {
            return;
        }
        let response = view.gui.on_window_event(&view.window, &event);
        match event {
            WindowEvent::CloseRequested => {
                if !self.shell.desktop.quit {
                    self.shell.request_quit();
                }
                self.wake(loop_);
                return;
            }
            WindowEvent::Destroyed => {
                loop_.exit();
                return;
            }
            _ => {}
        }
        if self.shell.desktop.hidden {
            return;
        }
        if view.window.is_minimized() == Some(true) {
            if !self.shell.desktop.quit
                && self.shell.desktop.tray_available
                && self.shell.desktop.settings().minimize_to_tray
            {
                self.hide();
            } else {
                view.surface = None;
                self.shell.desktop.gallery.park();
                view.painter.park(&self.shell.desktop.ctx);
                self.next = None;
            }
            return;
        }
        if matches!(event, WindowEvent::RedrawRequested) {
            if let Err(e) = self.paint(loop_) {
                self.fail(loop_, e);
            }
        } else if response.repaint {
            self.schedule(Instant::now());
        }
    }
    fn user_event(&mut self, loop_: &ActiveEventLoop, event: Event) {
        match event {
            Event::Tray => self.wake(loop_),
            Event::ToolRepaint(id, at) => {
                if let Some(tool) = self.tools.iter_mut().find(|tool| tool.id() == id) {
                    tool.schedule(at);
                }
            }
            #[cfg(all(test, windows))]
            Event::QuitTimeout => self.fail(
                loop_,
                anyhow::anyhow!("Quit did not release the window within 10 seconds"),
            ),
            Event::Repaint(time) => {
                if !self.shell.desktop.hidden {
                    self.schedule(time);
                }
            }
            Event::Access(event) => {
                let Some(view) = self
                    .view
                    .as_mut()
                    .filter(|v| v.window.id() == event.window_id)
                    .or_else(|| {
                        self.tools
                            .iter_mut()
                            .find(|t| t.id() == event.window_id)
                            .map(|t| &mut t.view)
                    })
                else {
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
        }
    }
    fn about_to_wait(&mut self, loop_: &ActiveEventLoop) {
        // A background worker can finish after the last user event, without
        // producing a final frame. Keep polling only while shutdown drains.
        if self.shell.desktop.quit {
            self.shell.desktop.dispatch();
            if self.shell.finished() {
                loop_.exit();
                return;
            }
            self.schedule(Instant::now() + Duration::from_millis(100));
        }
        self.sync_tools(loop_);
        #[cfg(all(test, windows))]
        if let Some(tx) = self.probe.as_mut().and_then(|probe| probe.tools.take()) {
            let _ = tx.send(self.probe_tools(loop_));
        }
        let Some(view) = self.view.as_ref() else {
            return;
        };
        let now = Instant::now();
        let mut due = None;
        if self.shell.desktop.hidden || view.window.is_minimized() == Some(true) {
            if !self.shell.desktop.quit {
                self.shell.desktop.dispatch();
                self.shell.desktop.panel_changes();
            }
            self.next = None;
            due =
                Some(now + Duration::from_millis(if self.shell.desktop.quit { 100 } else { 500 }));
        } else if let Some(at) = self.next {
            if at <= now {
                self.next = None;
                view.window.request_redraw();
            } else {
                due = Some(at);
            }
        }
        for tool in &mut self.tools {
            if let Some(at) = tool.request(now, &self.shell.desktop) {
                due = Some(due.map_or(at, |v| v.min(at)));
            }
        }
        loop_.set_control_flow(due.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

pub(super) fn run(
    shell: Shell,
    icon: egui::IconData,
    #[cfg(all(test, windows))] probe: Option<super::benchmark::Probe>,
) -> Result<()> {
    let mut builder = EventLoop::<Event>::with_user_event();
    #[cfg(all(test, windows))]
    {
        use egui_winit::winit::platform::windows::EventLoopBuilderExtWindows;
        builder.with_any_thread(true);
    }
    let event_loop = builder.build()?;
    let proxy = event_loop.create_proxy();
    let _ = shell.wake.proxy.set(proxy.clone());
    shell
        .desktop
        .ctx
        .set_request_repaint_callback(move |request| {
            if let Some(at) = Instant::now().checked_add(request.delay) {
                let _ = proxy.send_event(Event::Repaint(at));
            }
        });
    let mut driver = Driver {
        tools: Vec::new(),
        view: None,
        shell,
        icon,
        next: None,
        last: None,
        error: None,
        #[cfg(all(test, windows))]
        probe,
    };
    event_loop.run_app(&mut driver)?;
    if let Some(error) = driver.error.take() {
        return Err(error);
    }
    if driver.shell.desktop.health.relaunch {
        let profile = driver.shell.desktop.profile_path().to_path_buf();
        // Release the profile lock before the new process checks for an
        // active tray icon. Otherwise a restart can just wake the old app.
        drop(driver);
        std::process::Command::new(std::env::current_exe()?)
            .arg("--profile")
            .arg(profile)
            .spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_to_custom_size_starts_at_the_saved_or_standard_dimensions() -> Result<()> {
        let mut settings: Settings = serde_json::from_str(r#"{"startMinimized":true}"#)?;
        assert_eq!(settings.window_size, "medium");
        assert!(settings.start_minimized);
        settings.window_size = "custom".into();
        assert_eq!(dimensions(&settings), [1200., 800.]);
        let settings: Settings = serde_json::from_str(
            r#"{"windowSize":"custom","customWidth":926,"customHeight":820}"#,
        )?;
        assert_eq!(dimensions(&settings), [926., 820.]);
        Ok(())
    }
    #[test]
    fn idle_redraw_requests_cannot_spin_the_software_renderer() {
        let start = Instant::now();
        let frame = Some(start);
        let delay = Duration::from_millis(250);
        assert!(repaint_at(start, frame) >= start + Duration::from_millis(15));
        assert_eq!(repaint_at(start + delay, frame), start + delay);
        assert_eq!(repaint_at(start, None), start);
    }
    #[test]
    fn restoring_after_a_resize_reconstructs_the_font_atlas_and_paints_identical_pixels() {
        let ctx = Context::default();
        let mut cached = Painter::default();
        let mut reference = Painter::default();
        for (n, width) in [600, 600, 480, 600, 600].into_iter().enumerate() {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width as f32, 180.),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.heading(egui::RichText::new("Core Launcher").color(egui::Color32::WHITE));
                    if n > 1 {
                        ui.label("Additional glyphs 12.00% · ✓");
                    }
                });
            });
            let render = |painter: &mut Painter| {
                let mut pixels = vec![[0; 4]; width * 180];
                painter.draw(
                    &ctx,
                    &mut BufferMutRef::new(&mut pixels, width, 180),
                    output.clone(),
                );
                pixels
            };
            let expected = render(&mut reference);
            let actual = render(&mut cached);
            assert!(
                actual == expected,
                "restored frame {n} lost text or had stale tiles"
            );
            assert!(
                actual.iter().any(|p| p[0] > 140),
                "missing text in frame {n}, brightest {:?}",
                actual.iter().max()
            );
            cached.park(&ctx);
            assert!(
                cached.0.is_none(),
                "minimized view held the software canvas"
            );
        }
    }
}
