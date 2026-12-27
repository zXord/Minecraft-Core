use crate::{
    profile::{Kind, Restart},
    storage::Root,
};
use anyhow::{Result, bail};
use std::{
    collections::{BTreeSet, VecDeque},
    path::PathBuf,
};

#[derive(Clone)]
pub struct Launch {
    pub kind: Kind,
    pub root: Root,
    pub java: PathBuf,
    pub args: Vec<String>,
    pub restart: Restart,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Restarting,
    Failed,
}
#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    pub state: State,
    pub pid: Option<u32>,
    pub cpu: f32,
    pub memory: u64,
    pub players: BTreeSet<String>,
    #[cfg(feature = "desktop")]
    last_player_event: Option<chrono::DateTime<chrono::Utc>>,
    // Login addresses are discarded on disconnect. Only a confirmed IP
    // ban from the operator can create a persistent label.
    login_ips: Arc<std::collections::BTreeMap<String, std::net::IpAddr>>,
    pub lines: Arc<VecDeque<String>>,
    pub line_times: Arc<VecDeque<i64>>,
    /// Sequence number of the next line, independent of bounded scrollback.
    pub console_sequence: u64,
    pub saves: u64,
    started: Option<Instant>,
    pub crashes: u32,
    pub exit: Option<i32>,
    /// Java may keep running, return zero, or bury the failure in shutdown diagnostics.
    pub shutdown_failed: bool,
    /// A Java process can return success even when the server has crashed.
    server_trace: diagnosis::Trace,
    pub server_failure: Option<Arc<ServerFailure>>,
    #[cfg(feature = "desktop")]
    failure_reported: bool,
    // Keep the reason after a long stack trace has rolled out of scrollback.
    #[cfg(feature = "desktop")]
    pub(crate) heap_exhausted: bool,
}

use anyhow::{Context, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub(crate) const STOP_ERROR: &str =
    "Server stop failed. Recent changes may not have saved. Check the server log.";

impl Snapshot {
    /// The OS reports the Java process as a whole. The configured -Xmx
    /// only limits its heap, so the two values cannot form a usage ratio.
    pub(crate) fn java_memory_label(&self) -> String {
        if self.memory == 0 {
            return "—".into();
        }
        let mb = self.memory as f64 / (1 << 20) as f64;
        if mb < 1024. {
            format!("{mb:.1} MB")
        } else {
            format!("{:.1} GB", mb / 1024.)
        }
    }

    pub fn uptime(&self) -> Duration {
        self.started
            .map(|start| start.elapsed())
            .unwrap_or_default()
    }
    pub fn elapsed_label(&self) -> String {
        let seconds = self.uptime().as_secs();
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

impl State {
    pub fn active(&self) -> bool {
        !matches!(self, Self::Stopped | Self::Failed)
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Starting => "Starting",
            Self::Stopping => "Stopping",
            Self::Restarting => "Restarting",
            Self::Stopped => "Stopped",
            Self::Failed => "Failed",
        }
    }
}

enum Control {
    Line(String),
    Stop,
    Kill,
    Restart,
}
type Shared = Arc<Mutex<Snapshot>>;

#[derive(Clone)]
pub struct Process {
    tx: Sender<Control>,
    shared: Shared,
    paused: Arc<std::sync::atomic::AtomicBool>,
    adopted: Arc<std::sync::atomic::AtomicBool>,
    kind: Kind,
}

/// Holds the live save-off interval, including all error and cancellation paths.
pub struct Paused<'a> {
    process: &'a Process,
    pid: Option<u32>,
}
impl Drop for Paused<'_> {
    fn drop(&mut self) {
        if self.process.shared.lock().unwrap().pid == self.pid {
            let _ = self.process.command("save-on");
        }
        self.process
            .paused
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

pub fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

mod arguments;
mod diagnosis;
pub use diagnosis::{ServerFailure, ServerIssue};
mod voice;

struct ManagedChild {
    child: Child,
    _classpath: Option<tempfile::NamedTempFile>,
    #[cfg(windows)]
    _group: Option<std::os::windows::io::OwnedHandle>,
    warning: Option<String>,
    voice: voice::LocalVoice,
}

#[cfg(windows)]
fn own_process_tree(child: &Child) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::{
        io::Error,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::null,
    };
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: an unnamed, non-inheritable job. No unrelated process can
    // be assigned to it by name. The returned handle has a single owner.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a new, non-null handle.
    let group = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: both handles are open and the initialized structure remains
    // borrowed throughout the call. Only this newly spawned child is added.
    unsafe {
        if SetInformationJobObject(
            group.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(group.as_raw_handle(), child.as_raw_handle()) == 0
        {
            return Err(Error::last_os_error());
        }
    }
    Ok(group)
}

impl ManagedChild {
    fn own(child: Child, classpath: Option<tempfile::NamedTempFile>, strict: bool) -> Result<Self> {
        #[cfg(windows)]
        {
            let mut managed = Self {
                child,
                _classpath: classpath,
                _group: None,
                warning: None,
                voice: voice::LocalVoice::default(),
            };
            match own_process_tree(&managed.child) {
                Ok(handle) => managed._group = Some(handle),
                Err(error) if managed.child.try_wait()?.is_none() => {
                    if strict {
                        return Err(error).context(
                            "Windows could not keep the Minecraft process attached to the app",
                        );
                    }
                    managed.warning = Some(format!(
                        "Windows cannot stop Java automatically if Core Launcher crashes. {error}"
                    ));
                }
                Err(_) => {}
            }
            Ok(managed)
        }
        #[cfg(not(windows))]
        {
            let _ = strict;
            Ok(Self {
                child,
                _classpath: classpath,
                warning: None,
                voice: voice::LocalVoice::default(),
            })
        }
    }
}
impl std::ops::Deref for ManagedChild {
    type Target = Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}
impl std::ops::DerefMut for ManagedChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}
impl Drop for ManagedChild {
    fn drop(&mut self) {
        // Includes early errors while setting up supervision. A reaped child
        // has an exit status cached by std and cannot be signalled again.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum WindowRequest {
    Close,
    #[cfg(feature = "desktop")]
    Activate,
    #[cfg(all(feature = "desktop", test))]
    Identify,
}

#[cfg(windows)]
fn game_window(pid: u32, request: WindowRequest) -> bool {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::*,
    };
    struct Target {
        pid: u32,
        request: WindowRequest,
        sent: bool,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
        // SAFETY: EnumWindows calls us synchronously with our stack pointer.
        let target = unsafe { &mut *(data as *mut Target) };
        let mut owner = 0;
        let mut class = [0u16; 64];
        // SAFETY: only inspect the enumerated handle, using stack data.
        let n = unsafe {
            GetWindowThreadProcessId(window, &mut owner);
            if owner != target.pid || IsWindowVisible(window) == 0 {
                return 1;
            }
            GetClassNameW(window, class.as_mut_ptr(), class.len() as i32)
        };
        if n > 0
            && matches!(
                String::from_utf16_lossy(&class[..n as usize]).as_str(),
                "GLFW30" | "LWJGL" | "SunAwtFrame"
            )
        {
            // SAFETY: no pointers cross the process boundary. Recheck ownership
            // immediately before acting on the selected game's own window.
            unsafe {
                if GetWindowThreadProcessId(window, &mut owner) == 0 || owner != target.pid {
                    return 1;
                }
                target.sent = match target.request {
                    WindowRequest::Close => PostMessageW(window, WM_CLOSE, 0, 0) != 0,
                    #[cfg(feature = "desktop")]
                    WindowRequest::Activate => {
                        if IsIconic(window) != 0 {
                            ShowWindowAsync(window, SW_RESTORE);
                        }
                        GetForegroundWindow() == window || SetForegroundWindow(window) != 0
                    }
                    #[cfg(all(feature = "desktop", test))]
                    WindowRequest::Identify => true,
                };
                if target.sent {
                    return 0;
                }
            }
        }
        1
    }
    let mut target = Target {
        pid,
        request,
        sent: false,
    };
    // SAFETY: target remains valid until all callbacks have returned.
    unsafe {
        EnumWindows(Some(visit), (&mut target as *mut Target) as LPARAM);
    }
    target.sent
}
#[cfg(windows)]
fn close_game(pid: u32) -> bool {
    game_window(pid, WindowRequest::Close)
}
#[cfg(not(windows))]
fn close_game(_: u32) -> bool {
    false
}

// Called with the runtime lease on initial launch, manual restarts and recovery
// from a crash. A pack or an external editor may have replaced the file.
fn prepare_server(root: &Root) -> Result<bool> {
    let _write = root.guard(".minecraft-core-write.lock")?;
    let _settings = root.guard(".minecraft-core-settings.lock")?;
    ensure!(
        !crate::transaction::needs_recovery(root)?,
        "Recover the interrupted change first"
    );
    crate::backup::assert_world_idle(root)?;
    let server = crate::profile::Server::load(root)?;
    server.validate()?;
    let loopback = server.network_access == "loopback";
    let mut props = crate::properties::Properties::load(root)?;
    props.require_authentication()?;
    if props.get("server-port") != Some(server.port.to_string().as_str())
        || loopback && props.get("server-ip") != Some("127.0.0.1")
    {
        props.network(server.port, loopback)?;
        props.save(root)?;
    }
    Ok(loopback)
}

impl Launch {
    fn spawn(&self) -> Result<ManagedChild> {
        ensure!(
            self.java.is_absolute() && self.java.is_file(),
            "Java could not be found"
        );
        let local = if self.kind == Kind::Server {
            prepare_server(&self.root)?
        } else {
            ensure!(
                !crate::transaction::needs_recovery(&self.root)?,
                "Recover the interrupted change first"
            );
            false
        };
        self.spawn_prepared(local)
    }
    fn spawn_prepared(&self, local: bool) -> Result<ManagedChild> {
        // Includes pack validation and automatic restarts.
        if self.kind == Kind::Server {
            crate::properties::Properties::load(&self.root)?.require_authentication()?;
        }
        ensure!(
            self.java.is_absolute() && self.java.is_file(),
            "Java could not be found"
        );
        let strict = crate::packs::state::active(&self.root, self.kind)?;
        let mut command = Command::new(&self.java);
        let classpath = arguments::configure(&mut command, self)?;
        let voice = if local {
            voice::LocalVoice::prepare(&self.root)?
        } else {
            voice::LocalVoice::default()
        };
        let child = hidden(&mut command)
            .current_dir(self.root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Could not start Java")?;
        let mut managed = ManagedChild::own(child, classpath, strict)?;
        managed.voice = voice;
        Ok(managed)
    }
}

fn record(shared: &Shared, kind: Kind, mut line: String) {
    if line.len() > 8192 {
        line = line.chars().take(4096).collect();
    }
    line = crate::diagnostics::scrub(&line);
    let mut state = shared.lock().unwrap();
    let (source, msg) = line.split_once("]: ").unwrap_or(("", &line));
    if state.state == State::Starting
        && msg.contains("Done (")
        && msg.contains("For help")
        && !msg.trim_start().starts_with('<')
    {
        state.state = State::Running;
        // stdout and stderr are drained independently. Readiness can arrive
        // after a fatal error from the same child. Only forget setup warnings.
        if !state.server_trace.fatal {
            state.server_trace = Default::default();
        }
    }
    if kind == Kind::Server {
        state.server_trace.observe(source, msg);
    }
    // Vanilla and Forge use different logger suffixes. Match the server
    // thread's own error, never chat, echoed commands or slow saves.
    if kind == Kind::Server
        && msg == "Exception stopping the server"
        && (source.ends_with("[Server thread/ERROR") || source.contains("[Server thread/ERROR] ["))
    {
        state.shutdown_failed = true;
        state.state = State::Stopping;
    }
    #[cfg(feature = "desktop")]
    {
        // Ignore chat and other JVM failures such as native thread exhaustion.
        let cause = msg
            .trim_start()
            .strip_prefix("Caused by: ")
            .unwrap_or(msg)
            .trim_start();
        state.heap_exhausted |= matches!(
            cause.strip_prefix("java.lang.OutOfMemoryError: "),
            Some("Java heap space" | "GC overhead limit exceeded")
        );
    }
    if matches!(
        msg.trim_end_matches('!'),
        "Saved the game" | "Saved the world"
    ) {
        state.saves = state.saves.saturating_add(1);
    }
    if let Some((name, rest)) = msg.split_once("[/")
        && crate::players::valid_name(name)
        && let Some((address, _)) = rest.split_once("] logged in with entity id ")
        && let Ok(socket) = address.parse::<std::net::SocketAddr>()
        && state.login_ips.len() < state.players.len() + 64
    {
        Arc::make_mut(&mut state.login_ips).insert(name.into(), socket.ip());
    }
    for (suffix, join) in [(" joined the game", true), (" left the game", false)] {
        if kind == Kind::Server
            && let Some(player) = msg.strip_suffix(suffix)
            && let Some(name) = player.split_whitespace().next()
            && crate::players::valid_name(name)
            && (player == name
                || player.strip_prefix(name).is_some_and(|extra| {
                    extra.starts_with(" (formerly known as ") && extra.ends_with(')')
                }))
        {
            #[cfg(feature = "desktop")]
            {
                state.last_player_event = Some(chrono::Utc::now());
            }
            if join {
                state.players.insert(name.into());
            } else {
                state.players.remove(name);
                Arc::make_mut(&mut state.login_ips).remove(name);
            }
        }
    }
    let lines = Arc::make_mut(&mut state.lines);
    if lines.len() == 1500 {
        lines.pop_front();
    }
    lines.push_back(line);
    let times = Arc::make_mut(&mut state.line_times);
    if times.len() == 1500 {
        times.pop_front();
    }
    times.push_back(chrono::Local::now().timestamp_millis());
    state.console_sequence = state.console_sequence.wrapping_add(1);
}

fn drain(stream: impl Read + Send + 'static, shared: Shared, kind: Kind) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.by_ref().take(64 * 1024).read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => record(
                    &shared,
                    kind,
                    String::from_utf8_lossy(&buf).trim_end().into(),
                ),
            }
        }
    })
}

fn write_console(child: &mut Child, line: &str) -> Result<()> {
    let stream = child.stdin.as_mut().context("Console closed")?;
    writeln!(stream, "{line}")?;
    stream.flush()?;
    Ok(())
}

fn supervise(
    spec: &Launch,
    mut child: ManagedChild,
    rx: Receiver<Control>,
    shared: &Shared,
    adopted: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    let mut system = System::new();
    let cores = thread::available_parallelism().map_or(1, usize::from) as f32;
    loop {
        let pid = Pid::from_u32(child.id());
        {
            let mut s = shared.lock().unwrap();
            s.pid = Some(child.id());
            #[cfg(feature = "desktop")]
            {
                s.heap_exhausted = false;
            }
            s.started = Some(Instant::now());
            s.exit = None;
            s.server_trace = Default::default();
            s.server_failure = None;
            s.state = if spec.kind == Kind::Client {
                State::Running
            } else {
                State::Starting
            };
        }
        if let Some(message) = child.warning.take() {
            record(shared, spec.kind, message);
        }
        let stdout = drain(child.stdout.take().unwrap(), shared.clone(), spec.kind);
        let stderr = drain(child.stderr.take().unwrap(), shared.clone(), spec.kind);
        let mut sample = Instant::now();
        let mut stopping = None;
        let mut restart = false;
        let mut detached = false;
        let mut requested_close = false;
        let mut forced = false;
        let status = loop {
            if let Some(code) = child.try_wait()? {
                break code;
            }
            let message = match rx.recv_timeout(Duration::from_millis(120)) {
                Ok(msg) => Some(msg),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    if detached {
                        thread::sleep(Duration::from_millis(100));
                        None
                    } else {
                        detached = true;
                        Some(Control::Stop)
                    }
                }
            };
            match message {
                Some(Control::Line(text)) if stopping.is_none() => {
                    if text == "stop" {
                        stopping = Some(Instant::now());
                        shared.lock().unwrap().state = State::Stopping;
                    }
                    if let Err(e) = write_console(&mut child, &text) {
                        record(shared, spec.kind, e.to_string());
                    }
                }
                Some(control @ (Control::Stop | Control::Restart | Control::Kill)) => {
                    restart = matches!(control, Control::Restart);
                    shared.lock().unwrap().state = State::Stopping;
                    let first = stopping.is_none();
                    stopping.get_or_insert_with(Instant::now);
                    if matches!(control, Control::Kill) {
                        forced = child.kill().is_ok();
                    } else if first
                        && spec.kind == Kind::Server
                        && let Err(e) = write_console(&mut child, "stop")
                    {
                        record(shared, spec.kind, e.to_string());
                    }
                }
                _ => {}
            }
            if let Some(since) = stopping
                && !forced
            {
                if spec.kind == Kind::Client && !requested_close {
                    requested_close = close_game(child.id());
                }
                let limit = if spec.kind == Kind::Client { 15 } else { 120 };
                if (spec.kind == Kind::Client || detached)
                    && since.elapsed() > Duration::from_secs(limit)
                {
                    record(
                        shared,
                        spec.kind,
                        "Minecraft did not close in time. Stopping Java.".into(),
                    );
                    forced = child.kill().is_ok();
                }
            }
            if sample.elapsed() >= Duration::from_secs(2) {
                system.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );
                if let Some(proc) = system.process(pid) {
                    let mut state = shared.lock().unwrap();
                    state.cpu = (proc.cpu_usage() / cores).clamp(0.0, 100.0);
                    state.memory = proc.memory();
                }
                sample = Instant::now();
            }
        };
        let _ = stdout.join();
        let _ = stderr.join();
        // Restore before a manual restart or an automatic crash retry can
        // read the previous Java child's private settings.
        child.voice.restore()?;
        let (crash, crashes, shutdown_failed) = {
            let mut s = shared.lock().unwrap();
            s.pid = None;
            s.started = None;
            s.cpu = 0.0;
            s.memory = 0;
            s.players.clear();
            s.login_ips = Arc::default();
            s.exit = status.code();
            s.shutdown_failed |=
                spec.kind == Kind::Server && stopping.is_some() && !status.success() && !forced;
            let crash = stopping.is_none()
                && (!status.success()
                    || spec.kind == Kind::Server
                        && (s.state == State::Starting || s.server_trace.fatal));
            if crash {
                s.crashes += 1;
            } else {
                s.crashes = 0;
            }
            (crash, s.crashes, s.shutdown_failed)
        };
        record(shared, spec.kind, format!("Java exited ({status})"));
        // An unfinished save must not trigger either kind of restart.
        ensure!(!shutdown_failed, "{STOP_ERROR}");
        // Preserve the restart policy for nonzero exits. A nominally clean
        // exit before readiness previously stopped here. Explain it once.
        if crash
            && !status.success()
            && spec.kind == Kind::Server
            && adopted.load(std::sync::atomic::Ordering::Acquire)
            && spec.restart.enabled
            && crashes < spec.restart.max_crashes
        {
            shared.lock().unwrap().state = State::Restarting;
            match rx.recv_timeout(Duration::from_secs(u64::from(
                spec.restart.delay.clamp(1, 3600),
            ))) {
                Err(RecvTimeoutError::Timeout) | Ok(Control::Restart) => restart = true,
                _ => return Ok(()),
            }
        }
        if !restart {
            if crash {
                if spec.kind == Kind::Server {
                    // Opening installed mod metadata is bounded work. Never
                    // do it under the snapshot lock or on the UI thread.
                    let (trace, startup) = {
                        let s = shared.lock().unwrap();
                        (s.server_trace.clone(), s.state == State::Starting)
                    };
                    let failure = trace.explain(&spec.root, startup);
                    let summary = failure.summary();
                    shared.lock().unwrap().server_failure = Some(Arc::new(failure));
                    bail!("{summary}");
                }
                bail!("Java stopped unexpectedly");
            }
            return Ok(());
        }
        child = spec.spawn()?;
    }
}

impl Process {
    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn fixture_client(lines: &[&str]) -> Self {
        Self::fixture(Kind::Client, lines)
    }
    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn fixture(kind: Kind, lines: &[&str]) -> Self {
        let process = Self {
            tx: mpsc::channel().0,
            shared: Arc::new(Mutex::new(Snapshot {
                state: State::Running,
                // Total process memory can exceed the configured Java heap.
                memory: 5 << 30,
                ..Default::default()
            })),
            adopted: Arc::default(),
            paused: Arc::default(),
            kind,
        };
        for line in lines {
            record(&process.shared, kind, (*line).to_owned());
        }
        process
    }
    pub fn start(spec: Launch) -> Result<Self> {
        let lease = spec.root.guard(".minecraft-core-runtime.lock")?;
        let child = spec.spawn()?;
        Self::track(spec, child, lease, true)
    }
    /// The publishing transaction already owns the writer and runtime locks.
    /// A duplicate lease keeps runtime ownership through the process handoff.
    pub(crate) fn validating(spec: Launch, lease: &std::fs::File, local: bool) -> Result<Self> {
        ensure!(
            spec.kind == Kind::Server && crate::install::eula_accepted(&spec.root)?,
            "Server validation requires EULA acceptance"
        );
        crate::backup::assert_world_idle(&spec.root)?;
        let lease = lease.try_clone()?;
        let child = spec.spawn_prepared(local)?;
        Self::track(spec, child, lease, false)
    }
    pub(crate) fn adopt(&self) {
        self.adopted
            .store(true, std::sync::atomic::Ordering::Release);
    }
    fn track(
        spec: Launch,
        child: ManagedChild,
        lease: std::fs::File,
        normal: bool,
    ) -> Result<Self> {
        let adopted = Arc::new(std::sync::atomic::AtomicBool::new(normal));
        let handed_off = adopted.clone();
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Snapshot {
            state: State::Starting,
            pid: Some(child.id()),
            ..Default::default()
        }));
        let state = shared.clone();
        let kind = spec.kind;
        thread::spawn(move || {
            let result = supervise(&spec, child, rx, &state, &handed_off);
            if let Err(error) = &result {
                record(&state, kind, error.to_string());
            }
            let mut s = state.lock().unwrap();
            drop(lease);
            s.pid = None;
            s.started = None;
            s.state = if result.is_err() {
                State::Failed
            } else {
                State::Stopped
            };
        });
        Ok(Self {
            tx,
            shared,
            paused: Arc::default(),
            adopted,
            kind,
        })
    }
    fn send(&self, action: Control) -> Result<()> {
        ensure!(self.active(), "The process has exited");
        self.tx
            .send(action)
            .map_err(|_| anyhow::anyhow!("The process has exited"))
    }
    pub(crate) fn online_address(&self, name: &str) -> Result<Option<std::net::IpAddr>> {
        let state = self.shared.lock().unwrap();
        ensure!(
            state.players.contains(name),
            "This player is no longer connected"
        );
        Ok(state.login_ips.get(name).copied())
    }
    pub fn command(&self, line: &str) -> Result<()> {
        ensure!(
            !line.trim().is_empty() && line.len() <= 4096 && !line.chars().any(char::is_control),
            "Invalid console command"
        );
        ensure!(
            matches!(self.state(), State::Running | State::Starting),
            "Console is unavailable"
        );
        self.send(Control::Line(line.trim().trim_start_matches('/').into()))
    }
    #[cfg(all(windows, feature = "desktop"))]
    fn client_window(&self, action: WindowRequest) -> bool {
        let state = self.shared.lock().unwrap();
        self.kind == Kind::Client
            && state.state == State::Running
            && state.pid.is_some_and(|pid| game_window(pid, action))
    }

    #[cfg(all(windows, feature = "desktop"))]
    pub(crate) fn return_to_game(&self) -> bool {
        self.client_window(WindowRequest::Activate)
    }

    #[cfg(all(windows, feature = "desktop", test))]
    pub(crate) fn has_game_window(&self) -> bool {
        self.client_window(WindowRequest::Identify)
    }

    pub fn stop(&self) -> Result<()> {
        self.send(Control::Stop)
    }
    /// Updating Core must never escalate a slow client save to a forced kill.
    /// Only ask the tracked Minecraft window to close, then wait for Java.
    #[cfg(feature = "desktop")]
    pub(crate) fn stop_for_update(&self, job: &crate::job::Job) -> Result<()> {
        job.check()?;
        if self.active() {
            if self.kind == Kind::Server {
                return self.stop_and_wait(job);
            }
            let start = Instant::now();
            let mut requested = false;
            while self.active() {
                job.check()?;
                if !requested && self.state() == State::Running {
                    requested = self.shared.lock().unwrap().pid.is_some_and(close_game);
                }
                ensure!(
                    start.elapsed() < Duration::from_secs(120),
                    "Minecraft is still open. Save and quit the game, then select Install again."
                );
                job.report(
                    if requested {
                        "Waiting for Minecraft to close"
                    } else {
                        "Save and quit Minecraft to continue"
                    },
                    0,
                    0,
                );
                thread::sleep(Duration::from_millis(150));
            }
        }
        let state = self.shared.lock().unwrap();
        ensure!(!state.shutdown_failed, "{STOP_ERROR}");
        ensure!(
            state.state == State::Stopped && state.exit == Some(0),
            "Minecraft didn't close cleanly. Check the log before installing."
        );
        Ok(())
    }
    /// Only a clean stop can release a pending restart, restore or pack
    /// change. A failed save aborts that work while we keep supervising Java.
    pub fn stop_and_wait(&self, job: &crate::job::Job) -> Result<()> {
        job.check()?;
        self.stop()?;
        let start = Instant::now();
        loop {
            job.check()?;
            {
                let state = self.shared.lock().unwrap();
                ensure!(!state.shutdown_failed, "{STOP_ERROR}");
                if !state.state.active() {
                    ensure!(
                        state.state == State::Stopped,
                        "Minecraft stopped unexpectedly"
                    );
                    ensure!(
                        self.kind != Kind::Server || state.exit == Some(0),
                        "{STOP_ERROR}"
                    );
                    return Ok(());
                }
            }
            ensure!(
                start.elapsed() < Duration::from_secs(120),
                "Minecraft has not finished shutting down"
            );
            job.report(
                "Waiting for Minecraft to stop",
                start.elapsed().as_secs(),
                120,
            );
            thread::sleep(Duration::from_millis(150));
        }
    }
    pub fn kill(&self) -> Result<()> {
        self.send(Control::Kill)
    }
    pub fn restart(&self) -> Result<()> {
        ensure!(!self.shared.lock().unwrap().shutdown_failed, "{STOP_ERROR}");
        self.send(Control::Restart)
    }
    /// Only log a failed exit once, even when several views watch this process.
    #[cfg(feature = "desktop")]
    pub(crate) fn take_failure(&self) -> Option<Snapshot> {
        let mut state = self.shared.lock().unwrap();
        if state.state != State::Failed || state.failure_reported {
            return None;
        }
        state.failure_reported = true;
        Some(state.clone())
    }
    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn fixture_startup_failure(&self, root: &Root) {
        let mut state = self.shared.lock().unwrap();
        state.exit = Some(0);
        state.state = State::Failed;
        state.server_failure = Some(Arc::new(state.server_trace.explain(root, true)));
    }

    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn fixture_failure(&self) {
        let mut state = self.shared.lock().unwrap();
        state.exit = Some(1);
        state.state = State::Failed;
    }
    pub fn state(&self) -> State {
        self.shared.lock().unwrap().state.clone()
    }
    pub fn active(&self) -> bool {
        self.state().active()
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn is_server(&self) -> bool {
        self.kind == Kind::Server
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn played_since(&self, since: chrono::DateTime<chrono::Utc>) -> bool {
        let state = self.shared.lock().unwrap();
        self.kind == Kind::Server
            && (!state.players.is_empty() || state.last_player_event.is_some_and(|at| at > since))
    }
    pub fn snapshot(&self) -> Snapshot {
        self.shared.lock().unwrap().clone()
    }
    pub fn clear(&self) {
        let mut state = self.shared.lock().unwrap();
        state.lines = Arc::default();
        state.line_times = Arc::default();
        state.console_sequence = state.console_sequence.wrapping_add(1);
    }
    pub fn pause_saving(&self, job: &crate::job::Job) -> Result<Paused<'_>> {
        job.check()?;
        let (pid, saved) = {
            let state = self.shared.lock().unwrap();
            ensure!(
                self.kind == Kind::Server && state.state == State::Running,
                "Wait for the server to finish starting or stopping"
            );
            (state.pid, state.saves)
        };
        ensure!(
            !self.paused.swap(true, std::sync::atomic::Ordering::AcqRel),
            "A live backup is already in progress"
        );
        let resume = Paused { process: self, pid };
        self.command("save-off")?;
        self.command("save-all flush")?;
        let start = Instant::now();
        loop {
            job.check()?;
            {
                let state = self.shared.lock().unwrap();
                ensure!(
                    state.state == State::Running && state.pid == pid,
                    "Server stopped while saving the world"
                );
                if state.saves > saved {
                    return Ok(resume);
                }
            }
            ensure!(
                start.elapsed() < Duration::from_secs(60),
                "The server did not confirm the save"
            );
            job.report("Saving world", start.elapsed().as_secs(), 60);
            thread::sleep(Duration::from_millis(80));
        }
    }
}

/// Drain both pipes continuously. Keep only a small scrubbed tail from
/// each, so verbose Forge output cannot bury an error on stderr.
fn tool_output(stream: impl Read + Send + 'static) -> Receiver<VecDeque<String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut lines = VecDeque::new();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.by_ref().take(64 * 1024).read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = crate::diagnostics::scrub(&String::from_utf8_lossy(&buf));
                    if lines.len() >= 6 {
                        lines.pop_front();
                    }
                    lines.push_back(line.trim().chars().take(260).collect());
                }
            }
        }
        let _ = tx.send(lines);
    });
    rx
}

pub(crate) fn run_installer(command: &mut Command, job: &crate::job::Job) -> Result<()> {
    run_tool(command, job, "Loader installer", Duration::from_secs(900))
}

pub(crate) fn run_tool(
    command: &mut Command,
    job: &crate::job::Job,
    label: &'static str,
    timeout: Duration,
) -> Result<()> {
    job.check()?;
    let child = hidden(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Could not run {label}"))?;
    let mut child = ManagedChild::own(child, None, true)?;
    let out = tool_output(child.stdout.take().unwrap());
    let err = tool_output(child.stderr.take().unwrap());
    let start = Instant::now();
    loop {
        job.check()?;
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            // A subprocess can still hold a pipe open, so bound the wait.
            let mut lines = Vec::new();
            for pipe in [out, err] {
                if let Ok(tail) = pipe.recv_timeout(Duration::from_secs(1)) {
                    lines.extend(tail);
                }
            }
            bail!("{label} failed ({status})\n{}", lines.join("\n"));
        }
        ensure!(start.elapsed() < timeout, "{label} timed out");
        thread::sleep(Duration::from_millis(160));
    }
}

#[test]
fn java_installer_retains_only_a_bounded_scrubbed_error_tail() -> Result<()> {
    // Exercise the real process supervisor and both pipes. The child is a
    // Rust test executable, so it must not be given JVM options.
    const CHILD: &str = "MC_QA_INSTALLER_OUTPUT_FIXTURE";
    if std::env::var_os(CHILD).is_some() {
        for _ in 0..2048 {
            println!("Some installation work ...");
        }
        eprintln!("--accessToken test-never-share");
        eprintln!("Required dependency unavailable");
        std::process::exit(22);
    }
    let tmp = tempfile::tempdir()?;
    let error = run_installer(
        Command::new(std::env::current_exe()?)
            .current_dir(tmp.path())
            .env(CHILD, "1")
            .args([
                "--exact",
                "process::java_installer_retains_only_a_bounded_scrubbed_error_tail",
                "--nocapture",
            ]),
        &Default::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("Required dependency unavailable"), "{error}");
    assert!(!error.contains("test-never-share"));
    assert!(error.len() < 4600);
    Ok(())
}
