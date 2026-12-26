use anyhow::{Context, Result, ensure};
use minecraft_core::{
    control::Hub,
    install,
    process::Process,
    profile::Server,
    storage::{Root, portable},
};
use std::{
    fs,
    net::TcpListener,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use walkdir::WalkDir;

/// Only live join rehearsals ask for an interactive account. Neither the
/// returned URL nor a credential belongs in the timing or test output.
#[allow(dead_code)]
pub fn verified_player() -> Result<minecraft_core::auth::Account> {
    ensure!(
        std::env::var("MC_QA_INTERACTIVE_LOGIN").as_deref() == Ok("1"),
        "Live play requires an interactive Java Edition account. Set MC_QA_INTERACTIVE_LOGIN=1 to open Microsoft sign-in."
    );
    let job = minecraft_core::job::Job::default();
    minecraft_core::auth::sign_in(&job, |url| {
        if webbrowser::open(&url).is_err() {
            job.cancel()
        }
    })
}

pub(super) fn copy_dir(source: &Root, dest: &Root, dir: &str) -> Result<()> {
    for row in WalkDir::new(source.child(dir)?) {
        let row = row?;
        let relative = portable(row.path().strip_prefix(source.path())?)?;
        if row.file_type().is_dir() {
            dest.dir(&relative)?;
        } else if row.file_type().is_file() {
            fs::copy(source.child(&relative)?, dest.child(&relative)?)?;
        }
    }
    Ok(())
}
pub(super) fn failure_lines(lines: &std::collections::VecDeque<String>) -> Vec<String> {
    // The crash report can end in hundreds of mod and system details.
    // Keep the latest report's cause chain alongside the normal console tail.
    let tail = lines.len().saturating_sub(24);
    let mut excerpt = Vec::new();
    if let Some(start) = lines
        .iter()
        .rposition(|s| s.contains("---- Minecraft Crash Report ----"))
        && start < tail
    {
        for line in lines.range(start..tail).map(|s| s.trim()) {
            if line == "-- System Details --" || excerpt.len() == 12 {
                break;
            }
            if line.starts_with("Description:")
                || line.starts_with("Caused by:")
                || line.starts_with("Suppressed:")
                || line.starts_with("java.")
                    && (line.contains("Exception:") || line.contains("Error:"))
            {
                excerpt.push(minecraft_core::diagnostics::scrub(line));
            }
        }
    }
    excerpt.extend(
        lines
            .range(tail..)
            .map(|s| minecraft_core::diagnostics::scrub(s)),
    );
    excerpt
}

pub fn wait_for(process: &Process, timeout: u64, done: impl Fn(&Process) -> bool) -> Result<()> {
    let when = Instant::now();
    while !done(process) && process.active() && when.elapsed().as_secs() < timeout {
        thread::sleep(Duration::from_millis(200));
    }
    if done(process) {
        return Ok(());
    }
    let snap = process.snapshot();
    for line in failure_lines(&snap.lines) {
        eprintln!("{line}");
    }
    anyhow::bail!("Timed out or failed in {:?} ({:?})", snap.state, snap.exit);
}

pub struct Shutdown(pub Hub);
impl Drop for Shutdown {
    fn drop(&mut self) {
        self.0.shutdown();
        let when = Instant::now();
        while !self.0.running().is_empty() && when.elapsed().as_secs() < 60 {
            thread::sleep(Duration::from_millis(100));
        }
        for item in self.0.running() {
            if let Some(p) = self.0.process(&item.id) {
                let _ = p.kill();
                let _ = wait_for(&p, 10, |p| !p.active());
            }
        }
    }
}

pub fn check_saved_server(game: &Root, port: u16) -> Result<()> {
    use fastnbt::Value as Tag;
    let raw =
        fs::read(game.child("servers.dat")?).context("Missing saved multiplayer server list")?;
    let data: std::collections::HashMap<String, Tag> = fastnbt::from_bytes(&raw)?;
    let Some(Tag::List(servers)) = data.get("servers") else {
        anyhow::bail!("No multiplayer list")
    };
    let expected = Tag::String(format!("127.0.0.1:{port}"));
    ensure!(
        servers
            .iter()
            .any(|s| matches!(s,Tag::Compound(fields) if fields.get("ip")==Some(&expected))),
        "Private server was not saved"
    );
    Ok(())
}

pub fn provision_server(root: &Root) -> Result<(Root, Server)> {
    let server = root.dir("Test server")?;
    let old = Root::open(Path::new(&std::env::var("MC_QA_SERVER")?))?;
    ensure!(
        install::server_version(&old)?.as_deref() == Some("1.21.1")
            && install::eula_accepted(&old)?,
        "Existing 1.21.1 server acceptance required"
    );
    for name in ["server.jar", "eula.txt"] {
        fs::copy(old.child(name)?, server.child(name)?)?;
    }
    copy_dir(&old, &server, "java/java-21")?;
    let addr = TcpListener::bind("127.0.0.1:0")?;
    let port = addr.local_addr()?.port();
    let management_port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut settings = Server {
        version: Some("1.21.1".into()),
        max_ram: 2,
        network_access: "loopback".into(),
        port,
        management_port,
        ..Default::default()
    };
    settings.save(&server)?;
    fs::write(
        server.child("server.properties")?,
        format!(
            "server-ip=127.0.0.1\nserver-port={port}\nonline-mode=true\nenforce-secure-profile=true\nview-distance=3\nsimulation-distance=3\nlevel-type=minecraft\\:flat\ngenerate-structures=false\nspawn-protection=0\nmotd=Rust QA\n"
        ),
    )?;
    Ok((server, settings))
}

pub fn provision(root: &Root) -> Result<(Root, Root, Server)> {
    let client = Root::open(Path::new(&std::env::var("MC_QA_CLIENT")?))?;
    let game = root.dir("Test client")?;
    let (server, settings) = provision_server(root)?;
    for dir in ["java/java-21", "libraries", "assets", "versions/1.21.1"] {
        copy_dir(&client, &game, dir)?;
    }
    fs::write(game.child("options.txt")?,b"version:3955\nsoundCategory_master:0.0\noverrideWidth:640\noverrideHeight:360\nrenderDistance:3\nsimulationDistance:5\nmaxFps:30\nfullscreen:false\nonboardAccessibility:false\n")?;
    Ok((server, game, settings))
}
