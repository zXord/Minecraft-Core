//! Opt-in Windows lifecycle test. Uses the app's own egui viewport commands
//! and the same per-profile activation path as a second launch. No synthetic
//! input, external windows, service ports, or settings outside the temp profile.
use super::*;
use egui_winit::winit::window::Window;
use std::{
    sync::{Arc, atomic::Ordering::Acquire},
    thread,
};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{GetCurrentProcess, GetProcessTimes},
    },
};

static PRESENTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn sample(stage: &str, start: Instant) -> Result<f64> {
    let mut stats = PROCESS_MEMORY_COUNTERS_EX::default();
    let len = size_of_val(&stats) as u32;
    let mut times = [FILETIME::default(); 4];
    // SAFETY: read only this test's process counters into properly sized
    // structures. The pseudo-handle belongs to this process.
    unsafe {
        let current = GetCurrentProcess();
        if K32GetProcessMemoryInfo(current, (&raw mut stats).cast(), len) == 0
            || GetProcessTimes(
                current,
                &raw mut times[0],
                &raw mut times[1],
                &raw mut times[2],
                &raw mut times[3],
            ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    let units = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    let cpu = (units(times[2]) + units(times[3])) as f64 / 10_000_000.;
    println!(
        "SAMPLE {stage} elapsed_ms={} private_MiB={:.2} working_set_MiB={:.2} cpu_s={cpu:.3}",
        start.elapsed().as_millis(),
        stats.PrivateUsage as f64 / 1048576.,
        stats.WorkingSetSize as f64 / 1048576.
    );
    Ok(cpu)
}

enum Request {
    Tools(Sender<Result<()>>),
    Minimize,
    Resize([f32; 2]),
}
pub(super) struct Probe {
    first: bool,
    minimizing: bool,
    resized: Option<[f32; 2]>,
    frame: Sender<Arc<Window>>,
    requests: Receiver<Request>,
    pub(super) tools: Option<Sender<Result<()>>>,
}
impl Probe {
    pub(super) fn hidden(&mut self) {
        self.first = true;
    }
    pub(super) fn command(&mut self, ctx: &Context) {
        if let Ok(command) = self.requests.try_recv() {
            match command {
                Request::Tools(tx) => self.tools = Some(tx),
                Request::Minimize => {
                    self.minimizing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                Request::Resize(size) => {
                    self.resized = Some(size);
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size.into()));
                }
            }
        }
    }
    pub(super) fn presented(&mut self, window: &Arc<Window>) {
        if PRESENTED.fetch_add(1, std::sync::atomic::Ordering::Release) == 0 {
            println!(
                "SURFACE {:?} scale={}",
                window.inner_size(),
                window.scale_factor()
            );
        }
        if self.minimizing {
            self.first = true;
            self.minimizing = false;
            return;
        }
        if let Some([w, h]) = self.resized {
            let size = window.outer_size().to_logical::<f32>(window.scale_factor());
            if (size.width - w).abs() > 1. || (size.height - h).abs() > 1. {
                return;
            }
            self.resized = None;
        } else if !self.first {
            return;
        }
        self.first = false;
        let _ = self.frame.send(window.clone());
    }
}
fn cycle(
    root: &Root,
    wake: &Wake,
    frame: Receiver<Arc<Window>>,
    request: Sender<Request>,
    start: Instant,
    taskbar: bool,
) -> Result<()> {
    let cycles = env::var("MC_QA_SHELL_CYCLES")
        .unwrap_or_else(|_| "3".into())
        .parse::<usize>()?;
    ensure!((2..=40).contains(&cycles), "Choose 2 to 40 cycles");
    let mode = env::var("MC_QA_SHELL_MEASURE");
    let measure = mode.as_deref() == Ok("1");
    let measure_window = measure || mode.as_deref() == Ok("active");
    let idle: &[u64] = if measure { &[3, 42, 57] } else { &[1] };
    let limit = Duration::from_secs(15);
    for &seconds in idle {
        thread::sleep(Duration::from_secs(seconds).saturating_sub(start.elapsed()));
        ensure!(
            wake.proxy.get().is_none(),
            "Tray launch created an unnecessary window"
        );
        sample(&format!("tray-{seconds}s"), start)?;
    }
    for round in 1..=cycles {
        let show = Instant::now();
        match round % 4 {
            0 => wake.send(TrayAction::Toggle),
            3 => wake.send(TrayAction::Open),
            _ => ensure!(activate(root.path())?, "The profile lock was lost"),
        }
        let window = frame.recv_timeout(limit).context("No restored app frame")?;
        ensure!(
            window.is_minimized() == Some(false),
            "Restored frame is still minimized"
        );
        sample(&format!("open-{round}"), show)?;
        ensure!(
            wake.proxy.get().is_some(),
            "Renderer detached while visible"
        );
        thread::sleep(Duration::from_millis(350));
        if round == 1 {
            let delay = if measure_window { 8 } else { 1 };
            let frames = PRESENTED.load(Acquire);
            let before = sample("window-ready", show)?;
            thread::sleep(Duration::from_secs(delay));
            let after = sample("window-idle", show)?;
            let drawn = PRESENTED.load(Acquire) - frames;
            println!(
                "ANIMATION seconds={delay} frames={drawn} cpu_s={:.3}",
                after - before
            );
            ensure!(drawn > 0, "Visible landscape did not animate");
            ensure!(
                after - before < 0.5 + delay as f64 * 0.04,
                "The idle window used {:.3} CPU seconds",
                after - before
            );
        }
        let send = |command| -> Result<()> {
            request.send(command)?;
            wake.proxy
                .get()
                .unwrap()
                .send_event(window::Event::Repaint(Instant::now()))
                .map_err(|_| anyhow::anyhow!("Renderer has exited"))
        };
        if round == 2 {
            for size in [[900., 650.], [1200., 800.]] {
                send(Request::Resize(size))?;
                frame
                    .recv_timeout(limit)
                    .context("Resized frame never appeared")?;
            }
        }
        if round == cycles {
            let (tx, rx) = mpsc::channel();
            send(Request::Tools(tx))?;
            rx.recv_timeout(limit)
                .context("Tool window test timed out")??;
            break;
        }
        // Only a normal minimize follows the taskbar preference. Explicit
        // tray actions always hide the window, including on later cycles.
        let to_taskbar = match round % 4 {
            2 | 3 => {
                wake.send(if round % 4 == 2 {
                    TrayAction::Hide
                } else {
                    TrayAction::Toggle
                });
                false
            }
            _ => {
                send(Request::Minimize)?;
                taskbar
            }
        };
        let hide = Instant::now();
        let minimized = || {
            if to_taskbar {
                window.is_minimized() == Some(true)
                    && window.is_visible() == Some(true)
                    && !wake.parked.load(Acquire)
            } else {
                wake.parked.load(Acquire)
            }
        };
        while !minimized() {
            ensure!(
                hide.elapsed() < limit,
                "Window did not enter the chosen minimized state in round {round} (taskbar={to_taskbar})"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(400));
        ensure!(minimized(), "Window changed state during round {round}");
        let before = sample(&format!("minimized-{round}"), hide)?;
        if round == 1 {
            let delay = if measure { 57 } else { 3 };
            let hidden = PRESENTED.load(Acquire);
            thread::sleep(Duration::from_secs(delay).saturating_sub(hide.elapsed()));
            let after = sample("minimized-idle", hide)?;
            ensure!(
                PRESENTED.load(Acquire) == hidden,
                "A minimized landscape was redrawn"
            );
            ensure!(minimized(), "Window changed state while minimized");
            println!(
                "MINIMIZED frames=0 mode={}",
                if to_taskbar { "taskbar" } else { "tray" }
            );
            ensure!(
                after - before < 1.5,
                "The minimized window used {:.3} CPU seconds",
                after - before
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "Opens the native test window and exercises the tray in an interactive Windows session"]
fn tray_lifecycle() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("Test profile");
    let taskbar = env::var("MC_QA_SHELL_TASKBAR").as_deref() == Ok("1");
    let mut profile = Profile::open(&path)?;
    profile.edit(|data| {
        data.settings.minimize_to_tray = !taskbar;
        Ok(())
    })?;
    drop(profile);
    let start = Instant::now();
    let img = icon()?;
    let mut shell = Shell::open(Profile::open(&path)?, true, start)?;
    ensure!(shell.desktop.hidden, "Test tray is missing");
    shell
        .desktop
        .worker
        .as_mut()
        .unwrap()
        .simulate_slow_shutdown();
    let root = shell.desktop.profile.root.clone();
    let wake = shell.wake.clone();
    let (frame, seen) = mpsc::channel();
    let (request, requests) = mpsc::channel();
    sample("tray-ready", start)?;
    let (closed, wait) = mpsc::channel();
    let driver = thread::spawn(move || {
        let result = cycle(&root, &wake, seen, request, start, taskbar);
        let start = Instant::now();
        wake.send(TrayAction::Quit);
        if matches!(
            wait.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            if let Some(proxy) = wake.proxy.get() {
                let _ = proxy.send_event(window::Event::QuitTimeout);
            }
            anyhow::bail!("Quit timeout");
        }
        println!("EXIT elapsed_ms={}", start.elapsed().as_millis());
        result
    });
    if !shell.wait_in_tray() {
        window::run(
            shell,
            img,
            Some(Probe {
                first: true,
                minimizing: false,
                resized: None,
                frame,
                requests,
                tools: None,
            }),
        )?;
    }
    let _ = closed.send(());
    driver
        .join()
        .map_err(|_| anyhow::anyhow!("Test driver failed"))??;
    let profile = Profile::open(&path).context("The window did not release its profile")?;
    let log = crate::diagnostics::Log::open(&profile.root)?;
    let startup = log
        .entries()
        .iter()
        .filter(|e| e.level == crate::diagnostics::Level::Debug)
        .collect::<Vec<_>>();
    for expected in ["Tray ready in ", "First frame from tray in "] {
        let matches: Vec<_> = startup
            .iter()
            .filter_map(|entry| entry.text.strip_prefix(expected))
            .collect();
        ensure!(
            matches.len() == 1,
            "Needed one startup timing for {expected}"
        );
        let millis = matches[0]
            .strip_suffix(" ms")
            .context("Expected milliseconds")?
            .parse::<u128>()?;
        ensure!(
            millis < 15_000,
            "Startup timing includes the idle wait in the tray"
        );
    }
    Ok(())
}
