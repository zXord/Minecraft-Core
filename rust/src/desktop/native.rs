//! Windows shell integration. A profile has a single writer and a separate
//! activation flag, so another launch can restore the existing tray window.
use super::*;
use std::{env, ffi::OsString, fs, io, path::PathBuf};

use tray_icon::{
    MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

pub const TITLE: &str = "Core Launcher";
pub(super) const PROFILE: &str = if crate::update::enabled() {
    "Minecraft Core Rust"
} else if ALPHA.is_some() {
    "Core Launcher Alpha"
} else {
    "Minecraft Core Rust Preview"
};
const ACTIVATE: &str = "config/.rust-activate";
pub(super) const WINDOWS_STARTUP: &str = "--windows-startup";

pub struct Options {
    pub profile: PathBuf,
    pub minimized: bool,
    windows_startup: bool,
}
impl Options {
    fn start_in_tray(&self, settings: &Settings) -> bool {
        self.minimized || (self.windows_startup && settings.start_minimized)
    }

    pub fn from_args(args: impl IntoIterator<Item = OsString>) -> Result<Self> {
        let mut profile = None;
        let mut minimized = false;
        let mut windows_startup = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--profile" {
                ensure!(profile.is_none(), "Only one profile may be opened");
                profile = Some(PathBuf::from(
                    args.next().context("--profile needs a folder")?,
                ));
            } else if arg == "--start-minimized" || arg == "--minimized" {
                minimized = true;
            } else if arg == WINDOWS_STARTUP {
                windows_startup = true;
            } else {
                anyhow::bail!("Unknown argument. Use --profile <folder> or --start-minimized.");
            }
        }
        let profile = if let Some(value) =
            profile.or_else(|| env::var_os("MINECRAFT_CORE_RUST_PROFILE").map(PathBuf::from))
        {
            value
        } else {
            PathBuf::from(
                env::var_os("APPDATA").context("The Windows profile folder is unavailable")?,
            )
            .join(PROFILE)
        };
        ensure!(
            profile.is_absolute() && profile.parent().is_some(),
            "Choose an absolute profile folder"
        );
        Ok(Self {
            profile,
            minimized,
            windows_startup,
        })
    }
}

pub fn dimensions(settings: &Settings) -> [f32; 2] {
    match settings.window_size.as_str() {
        "small" => [1000., 700.],
        "large" => [1400., 900.],
        "custom" => [
            settings.custom_width.clamp(800, 2560) as f32,
            settings.custom_height.clamp(600, 1440) as f32,
        ],
        _ => [1200., 800.],
    }
}
pub fn activate(path: &Path) -> Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    let root = Root::open(path)?;
    let lock = root.child("config/.rust-profile.lock")?;
    if !lock.try_exists()? {
        return Ok(false);
    }
    let file = fs::OpenOptions::new().read(true).write(true).open(lock)?;
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => {
            crate::storage::write_bytes(&root.child(ACTIVATE)?, b"show")?;
            #[cfg(windows)]
            if let Ok(signal) = Signal::new(&root) {
                signal.set();
            }
            Ok(true)
        }
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}
pub fn check_activation(root: &Root) -> Result<bool> {
    let flag = root.child(ACTIVATE)?;
    match fs::remove_file(flag) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[derive(Clone, Copy)]
enum TrayAction {
    Open,
    Hide,
    Toggle,
    Quit,
}
mod window;

#[derive(Clone)]
struct Wake {
    tx: Sender<TrayAction>,
    proxy: std::sync::Arc<
        std::sync::OnceLock<egui_winit::winit::event_loop::EventLoopProxy<window::Event>>,
    >,
    #[cfg(all(windows, test))]
    parked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    thread: u32,
}
impl Wake {
    fn new(tx: Sender<TrayAction>) -> Self {
        #[cfg(windows)]
        // SAFETY: this is the thread that owns the tray and message queue.
        let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        Self {
            tx,
            proxy: Default::default(),
            #[cfg(all(windows, test))]
            parked: Default::default(),
            #[cfg(windows)]
            thread,
        }
    }
    fn send(&self, action: TrayAction) {
        if self.tx.send(action).is_err() {
            return;
        }
        if let Some(proxy) = self.proxy.get() {
            let _ = proxy.send_event(window::Event::Tray);
            return;
        }
        #[cfg(windows)]
        // SAFETY: no data is transmitted. This wakes our own tray message
        // queue before the first rendering window is requested.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_NULL};
            PostThreadMessageW(self.thread, WM_NULL, 0, 0);
        }
    }
}
/// The named event wakes the owner without continuously touching its
/// profile. The file flag also covers a second launch during initialization.
#[cfg(windows)]
struct Signal(std::os::windows::io::OwnedHandle);
#[cfg(windows)]
impl Signal {
    fn new(root: &Root) -> Result<Self> {
        use sha2::{Digest, Sha256};
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::System::Threading::CreateEventW;
        let id = Sha256::digest(root.path().to_string_lossy().to_lowercase().as_bytes());
        let name: Vec<_> = format!("Local\\MinecraftCore-{}", hex::encode(id))
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: the name is NUL-terminated. OwnedHandle closes the one
        // non-null handle returned by CreateEventW.
        unsafe {
            let handle = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
            if handle.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            Ok(Self(std::os::windows::io::OwnedHandle::from_raw_handle(
                handle,
            )))
        }
    }
    fn set(&self) {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: our handle lives until after this call.
        unsafe {
            windows_sys::Win32::System::Threading::SetEvent(self.0.as_raw_handle());
        }
    }
    fn wait(&self) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{INFINITE, WaitForSingleObject},
        };
        // SAFETY: both the worker and the owner hold a reference during wait.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), INFINITE) == WAIT_OBJECT_0 }
    }
}
struct Activation {
    stop: Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
    #[cfg(windows)]
    signal: Option<std::sync::Arc<Signal>>,
}
impl Activation {
    fn watch(root: Root, wake: Wake) -> Self {
        let (stop, done) = mpsc::channel();
        #[cfg(windows)]
        let signal = Signal::new(&root).ok().map(std::sync::Arc::new);
        #[cfg(windows)]
        let event = signal.clone();
        let worker = std::thread::spawn(move || {
            loop {
                if check_activation(&root).unwrap_or(false) {
                    wake.send(TrayAction::Open);
                }
                #[cfg(windows)]
                if let Some(signal) = &event {
                    if !signal.wait() || done.try_recv().is_ok() {
                        return;
                    }
                    continue;
                }
                if !matches!(
                    done.recv_timeout(Duration::from_millis(480)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    return;
                }
            }
        });
        Self {
            stop,
            worker: Some(worker),
            #[cfg(windows)]
            signal,
        }
    }
}
impl Drop for Activation {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        #[cfg(windows)]
        if let Some(signal) = &self.signal {
            signal.set();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
fn toggle_requested(event: &TrayIconEvent) -> bool {
    // Windows sends the individual mouse releases around a double-click.
    // Reacting to either of them also would undo the toggle.
    matches!(
        event,
        TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        }
    )
}

fn tray(wake: Wake) -> Result<TrayIcon> {
    let menu = Menu::new();
    let open = MenuItem::with_id("open", "Show Core Launcher", true, None);
    let hide = MenuItem::with_id("hide", "Hide to Tray", true, None);
    let exit = MenuItem::with_id("quit", "Quit", true, None);
    menu.append(&open)?;
    menu.append(&hide)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&exit)?;
    let image = image::load_from_memory(include_bytes!("../../../build-resources/icons/tray.png"))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    let icon = tray_icon::Icon::from_rgba(image.into_raw(), width, height)?;
    let tray = TrayIconBuilder::new()
        .with_tooltip(TITLE)
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;
    let click = wake.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if toggle_requested(&event) {
            click.send(TrayAction::Toggle);
        }
    }));
    let quit_id = exit.id().clone();
    let open_id = open.id().clone();
    let hide_id = hide.id().clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == quit_id {
            wake.send(TrayAction::Quit);
        } else if event.id == open_id {
            wake.send(TrayAction::Open);
        } else if event.id == hide_id {
            wake.send(TrayAction::Hide);
        }
    }));
    Ok(tray)
}

struct Shell {
    desktop: Desktop,
    _tray: Option<TrayIcon>,
    events: Receiver<TrayAction>,
    wake: Wake,
    _activation: Activation,
    stopping: bool,
    restoring: bool,
    first_frame: Option<(&'static str, Instant)>,
}
impl Shell {
    fn open(profile: Profile, minimize: bool, started: Instant) -> Result<Self> {
        let mut desktop = Desktop::with_profile(profile, &Context::default())?;
        desktop.logs.write_in_background();
        let (tx, events) = mpsc::channel();
        let wake = Wake::new(tx);
        let activation = Activation::watch(desktop.profile.root.clone(), wake.clone());
        let tray = match tray(wake.clone()) {
            Ok(icon) => Some(icon),
            Err(e) => {
                desktop.error(e.context("Tray icon is unavailable"));
                None
            }
        };
        desktop.detect_installed_updates();
        desktop.tray_available = tray.is_some();
        desktop.hidden = minimize && desktop.tray_available && cfg!(windows);
        desktop.startup();
        let first_frame = if desktop.hidden {
            desktop.record(
                &format!("Tray ready in {} ms", started.elapsed().as_millis()),
                crate::diagnostics::Level::Debug,
            );
            None
        } else {
            Some(("First frame", started))
        };
        Ok(Self {
            desktop,
            _tray: tray,
            events,
            wake,
            _activation: activation,
            stopping: false,
            restoring: false,
            first_frame,
        })
    }
    fn restore(&mut self) {
        if self.desktop.hidden && self.wake.proxy.get().is_none() {
            self.first_frame = Some(("First frame from tray", Instant::now()));
        }
        self.desktop.hidden = false;
        self.restoring = true;
    }
    fn request_quit(&mut self) {
        if self.desktop.running() || self.desktop.busy() {
            self.restore();
            self.desktop.confirm(
                crate::desktop::Confirmation::Destructive,
                "Quit Core Launcher",
                "Stop running servers and clients, cancel active tasks, and quit?",
                "Stop and quit",
                |app| {
                    if let Some(task) = &app.task {
                        task.job.cancel();
                    }
                    app.quit = true;
                    Ok(())
                },
            );
        } else {
            self.desktop.quit = true;
        }
    }
    fn events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            if self.desktop.quit {
                continue;
            }
            match event {
                TrayAction::Open => self.restore(),
                TrayAction::Toggle if self.desktop.hidden => self.restore(),
                TrayAction::Hide | TrayAction::Toggle => {
                    self.desktop.hidden = true;
                    self.restoring = false;
                }
                TrayAction::Quit => self.request_quit(),
            }
        }
    }
    fn finished(&mut self) -> bool {
        if !self.desktop.quit {
            return false;
        }
        if !self.stopping {
            self.stopping = true;
            self.desktop.confirm = None;
            self.desktop.panel = None;
            self.desktop.shutdown();
        }
        if !self.desktop.drained() {
            return false;
        }
        // A server can finish between the last frame and this exit check.
        self.desktop.report_exits();
        if !self.desktop.closing_failures.is_empty() {
            if self.desktop.hidden {
                self.restore();
            }
            return false;
        }
        true
    }
    #[cfg(windows)]
    fn wait_in_tray(&mut self) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        while self.desktop.hidden {
            // SAFETY: the tray message window belongs to this thread. Wait
            // without spinning, then deliver messages before handling events.
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    0,
                    std::ptr::null(),
                    if self.desktop.busy() || self.desktop.quit {
                        100
                    } else {
                        1000
                    },
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
                let mut message = MSG::default();
                for _ in 0..32 {
                    if PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) == 0 {
                        break;
                    }
                    if message.message == WM_QUIT {
                        self.request_quit();
                        break;
                    }
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            self.events();
            self.desktop.dispatch();
            self.desktop.panel_changes();
            if !self.desktop.quit {
                self.desktop.poll_server_updates();
            }
            if self.finished() {
                return true;
            }
        }
        false
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.desktop.shutdown();
        // Keep the profile lock until the last accepted record is on disk.
        self.desktop.logs.drain_writer();
    }
}
fn icon() -> Result<egui::IconData> {
    let ico = include_bytes!("../../../build-resources/icon.ico");
    for i in 0..u16::from_le_bytes([ico[4], ico[5]]) as usize {
        let entry = &ico[6 + i * 16..][..16];
        if entry[0] != 128 {
            continue;
        }
        let len = u32::from_le_bytes(entry[8..12].try_into()?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into()?) as usize;
        let image = image::load_from_memory(&ico[offset..offset + len])?.to_rgba8();
        return Ok(egui::IconData {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        });
    }
    anyhow::bail!("Missing 128-pixel application icon")
}

/// The installation UI does not start an application profile, tray or network client.
#[cfg(all(windows, feature = "distribution"))]
pub fn setup_window(mode: &std::ffi::OsStr, location: PathBuf) -> Result<i32> {
    window::setup::run(mode, location)
}

pub fn run(options: Options) -> Result<()> {
    let started = Instant::now();
    let path = &options.profile;
    if activate(path)? {
        return Ok(());
    }
    let profile = match Profile::open(path) {
        Ok(profile) => profile,
        Err(_) if activate(path)? => return Ok(()),
        Err(e) => return Err(e),
    };
    let minimize = options.start_in_tray(&profile.data.settings);
    let icon = icon()?;
    let mut shell = Shell::open(profile, minimize, started)?;
    #[cfg(windows)]
    if shell.wait_in_tray() {
        return Ok(());
    }
    window::run(
        shell,
        icon,
        #[cfg(all(test, windows))]
        None,
    )
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn tray_toggles_only_once_for_a_left_button_double_click() {
        let single = TrayIconEvent::Click {
            id: "app".into(),
            position: Default::default(),
            rect: Default::default(),
            button: MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Up,
        };
        let double = |button| TrayIconEvent::DoubleClick {
            id: "app".into(),
            position: Default::default(),
            rect: Default::default(),
            button,
        };
        assert!(!toggle_requested(&single));
        assert!(toggle_requested(&double(MouseButton::Left)));
        assert!(!toggle_requested(&double(MouseButton::Right)));
        assert!(!toggle_requested(&single));
    }
    #[test]
    fn a_normal_launch_shows_the_window_even_if_login_starts_in_the_tray() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let parse = |extra: &[&str]| {
            Options::from_args(
                [
                    OsString::from("--profile"),
                    temp.path().as_os_str().to_owned(),
                ]
                .into_iter()
                .chain(extra.iter().map(OsString::from)),
            )
        };
        let mut settings = Settings {
            start_minimized: true,
            minimize_to_tray: true,
            ..Default::default()
        };
        assert!(!parse(&[])?.start_in_tray(&settings));
        let login = parse(&["--windows-startup"])?;
        assert!(login.start_in_tray(&settings));
        settings.start_minimized = false;
        assert!(!login.start_in_tray(&settings));
        assert!(parse(&["--start-minimized"])?.start_in_tray(&settings));
        Ok(())
    }

    #[test]
    fn duplicate_invocation_signals_only_its_profile_and_wakes_without_polling() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let first = Profile::open(&temp.path().join("One"))?;
        let second = Profile::open(&temp.path().join("Two"))?;
        let (sender, events) = mpsc::channel();
        let activation = Activation::watch(first.root.clone(), Wake::new(sender));
        assert!(activate(second.root.path())?);
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(activate(first.root.path())?);
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(250)),
            Ok(TrayAction::Open)
        ));
        assert!(check_activation(&second.root)?);
        drop(activation);
        Ok(())
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;
    #[test]
    fn quitting_drains_work_without_leaving_other_controls_interactive() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = Desktop::open(temp.path(), &ctx)?;
        app.quit = true;
        let job = Job::default();
        app.task = Some(Task {
            label: "Example".into(),
            job: job.clone(),
            started: Instant::now(),
        });
        app.shutdown();
        assert!(job.check().is_err());
        let frame = ctx.run(egui::RawInput::default(), |ctx| app.draw(ctx));
        let text: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|p| match &p.shape {
                egui::epaint::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        assert!(text.contains(&"Closing Core Launcher"), "{text:?}");
        assert!(!text.contains(&"Create Your First Instance"));
        assert!(!text.contains(&"Cancel"));
        app.sender
            .send(Event::Completed(
                app.epoch,
                job,
                Ok(Box::new(|_| panic!("should not mutate on shutdown"))),
            ))
            .ok();
        app.dispatch();
        assert!(!app.busy());
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod benchmark;
