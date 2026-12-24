use super::*;
use crate::process::{Launch, Process, State};
use std::{
    fs::File,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
    thread,
    time::{Duration, Instant},
};

mod failure;
mod status;

/// Options shown on the last review screen. A new server must boot from its
/// canonical directory, while changes to existing servers get a private boot.
#[derive(Default, Clone, Copy)]
pub struct Start {
    pub new_server: bool,
    pub running: bool,
    pub accept: bool,
    pub allow_world: bool,
}

/// A validated process stays owned even if the UI closes between validation
/// and registration. Dropping an unclaimed result stops its private child.
#[derive(Default)]
pub struct Installation {
    pub backup: Option<Backup>,
    child: Option<Process>,
    root: Option<Root>,
}
impl Installation {
    pub fn process(&self) -> Option<&Process> {
        self.child.as_ref()
    }
    pub fn stop(&mut self) -> Result<()> {
        if let Some(process) = &self.child {
            stop(process)?;
        }
        self.child = None;
        Ok(())
    }
    pub(crate) fn handoff(&mut self, root: &Root) -> Result<Process> {
        ensure!(
            self.root.as_ref() == Some(root),
            "The validated server folder changed"
        );
        let process = self.child.take().context("No validated server")?;
        ensure!(
            process.state() == State::Running,
            "The validated server stopped"
        );
        process.adopt();
        Ok(process)
    }
}
impl Drop for Installation {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn stop(process: &Process) -> Result<()> {
    if !process.active() {
        return Ok(());
    }
    let _ = process.stop();
    let start = Instant::now();
    while process.active() {
        if start.elapsed() > Duration::from_secs(100) {
            let _ = process.kill();
        }
        ensure!(
            start.elapsed() < Duration::from_secs(125),
            "Minecraft did not stop after validation"
        );
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn wait(
    process: &Process,
    addr: SocketAddr,
    nonce: Option<&str>,
    label: &str,
    job: &Job,
) -> Result<()> {
    let started = Instant::now();
    let mut failed_probe = None;
    loop {
        job.check()?;
        let state = process.snapshot();
        if !state.state.active() {
            anyhow::bail!(
                "Minecraft stopped during validation. {}",
                failure::failure(&state.lines)
            );
        }
        let seconds = started.elapsed().as_secs();
        ensure!(
            seconds < 900,
            "Minecraft did not become ready in 15 minutes."
        );
        // The timeout is not an estimate of startup time.
        job.report(label, seconds, 0);
        if state.state == State::Running
            && let Some(pid) = state.pid
        {
            match status::ping(addr, pid, nonce) {
                Ok(())
                    if process.state() == State::Running && process.snapshot().pid == Some(pid) =>
                {
                    return Ok(());
                }
                Ok(()) => anyhow::bail!("The server stopped before validation finished"),
                Err(e) => {
                    // Allow slow world generation the full startup budget. Once
                    // Java says Done, don't retry a bad status reply for 15 min.
                    let first = *failed_probe.get_or_insert_with(Instant::now);
                    if first.elapsed() >= Duration::from_secs(45) {
                        return Err(e).context("Minecraft started but its status check failed");
                    }
                    thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        } else {
            failed_probe = None;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn endpoint(props: &Properties, port: u16) -> Result<SocketAddr> {
    let host = props.get("server-ip").unwrap_or_default().trim();
    let ip = match host {
        "" | "localhost" | "0.0.0.0" => Ipv4Addr::LOCALHOST.into(),
        "::" => std::net::Ipv6Addr::LOCALHOST.into(),
        other => other
            .parse::<IpAddr>()
            .context("Use an IP address for the Minecraft server binding")?,
    };
    Ok(SocketAddr::new(ip, port))
}
pub(crate) fn validate(
    root: &Root,
    java: &Path,
    runtime: &Runtime,
    lease: Option<&File>,
    keep_running: bool,
    job: &Job,
) -> Result<Installation> {
    job.check()?;
    let settings = Server::load(root)?;
    settings.validate()?;
    ensure!(
        runtime.matches(&settings) && install::verify_runtime(root, job)?.as_ref() == Some(runtime),
        "The server runtime did not pass validation"
    );
    let live = lease.is_some();
    let private = !live || !keep_running;
    let lock;
    let lease = if let Some(lease) = lease {
        lease
    } else {
        lock = root.guard(".minecraft-core-runtime.lock")?;
        &lock
    };
    let file = root.child("server.properties")?;
    let original = bytes(&file, 1 << 20)?;
    let mut props = Properties::parse(&original)?;
    let nonce = private.then(|| format!("minecraft-core-health:{}", uuid::Uuid::new_v4()));
    let test_port = if let Some(token) = &nonce {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        props.network(port, true)?;
        for (name, value) in [
            ("enable-query", "false"),
            ("enable-rcon", "false"),
            ("management-server-enabled", "false"),
            ("broadcast-rcon-to-ops", "false"),
            ("motd", token.as_str()),
            ("query.port", "0"),
            ("rcon.port", "0"),
            ("enable-status", "true"),
        ] {
            props.set(name, value)?;
        }
        port
    } else {
        props.network(settings.port, settings.network_access == "loopback")?;
        settings.port
    };
    let addr = endpoint(&props, test_port)?;
    let spec = Launch {
        root: root.clone(),
        kind: Kind::Server,
        java: java.to_owned(),
        args: crate::runtime::server_args(root, &settings)?,
        restart: settings.auto_restart,
    };
    storage::write_bytes(&file, &props.bytes())?;
    let result = (|| -> Result<Installation> {
        let process = Process::validating(
            spec,
            lease,
            private || settings.network_access == "loopback",
        )?;
        let mut result = Installation {
            child: Some(process.clone()),
            root: Some(root.clone()),
            backup: None,
        };
        let label = if live {
            "Validating installed server"
        } else {
            "Verifying the server copy"
        };
        let ready = wait(&process, addr, nonce.as_deref(), label, job);
        if private || ready.is_err() {
            job.report("Stopping validation server", 0, 1);
            result.stop()?;
        }
        ready?;
        if private {
            let stopped = process.snapshot();
            ensure!(!stopped.shutdown_failed, "{}", crate::process::STOP_ERROR);
            ensure!(
                stopped.state == State::Stopped && stopped.exit == Some(0),
                "The validation server did not shut down cleanly"
            );
        }
        Ok(result)
    })();
    if private {
        storage::write_bytes(&file, &original)?;
    }
    result
}
