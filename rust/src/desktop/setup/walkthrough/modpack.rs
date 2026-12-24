//! Exercise GitHub and Modrinth using a separate player cache. All writes,
//! profiles, sessions and game processes live in the QA workspace.
use super::*;
use crate::{install, net::Web, packs::state, profile::Server};
use std::{
    env,
    net::TcpListener,
    path::PathBuf,
    time::{Duration, Instant},
};

mod timing;

mod runtime {
    use crate as minecraft_core;
    include!("../../../../tests/fixtures/pack_runtime.rs");
}

const RELEASE: &str = "https://github.com/TerraFirmaGreg-Team/Modpack-Modern/releases/tag/0.13.21";
const SERVER_SHA: &str = "f6cd644d71593695c9d3d8082f8515b4afd19ee52717954b94cfb82f2568dfff";
const CLIENT_SHA: &str = "8eb624dccbd4da2000f70ab74c85803afd5256070ae54441dd55678e04ddab81";

fn check_voice_setting(server: &Root, expected: &str) -> Result<()> {
    let file = server.child("config/voicechat/voicechat-server.properties")?;
    let data = crate::storage::bytes(&file, 1 << 20)?;
    let props = crate::properties::Properties::parse(&data)?;
    ensure!(
        props.get("bind_address") == Some(expected),
        "Unexpected voice chat address"
    );
    Ok(())
}

impl Window {
    pub(super) fn wait_for_step(&mut self, label: &str) -> Result<()> {
        let start = Instant::now();
        let mut idle = Instant::now();
        while self.app.busy() || !self.output.iter().any(|(s, _)| s == label) {
            if self.app.busy() {
                idle = Instant::now();
            }
            if idle.elapsed().as_secs() > 50 || start.elapsed().as_secs() >= 900 {
                let last = self
                    .app
                    .logs
                    .entries()
                    .iter()
                    .rev()
                    .find(|e| e.error)
                    .map(|entry| crate::diagnostics::scrub(&entry.text));
                let view = self
                    .output
                    .iter()
                    .take(35)
                    .filter(|(s, _)| !s.contains("secret="))
                    .map(|(s, _)| crate::diagnostics::scrub(s))
                    .collect::<Vec<_>>();
                anyhow::bail!("Expected {label}, latest error {last:?}. Current screen {view:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
            self.tick(vec![]);
        }
        self.settle();
        self.expect(label);
        println!("SCREEN {label} wait_ms={}", start.elapsed().as_millis());
        Ok(())
    }

    fn test_desktop(base: &Root, profile: &str, cache: &Root) -> Result<Self> {
        let mut w = Self::open(&base.dir(profile)?)?;
        w.app.hub.web = Web::new(cache)?;
        w.app.startup();
        Ok(w)
    }

    fn install_release(&mut self, server: &Root) -> Result<()> {
        self.click("Set up a server");
        self.click("Install a modpack");
        self.click("GitHub");
        self.tick(vec![Event::Paste(RELEASE.into())]);
        self.press(egui::Key::Enter);
        self.wait_for_step("Download server pack")?;
        self.click("Download server pack");
        self.wait_for_step("Review installation")?;
        ensure!(
            self.app.pack.selected_digest() == Some(SERVER_SHA),
            "Unexpected server archive"
        );
        // Keep the game and the management service private, even if the
        // original modpack's server.properties would bind all interfaces.
        let port = TcpListener::bind("127.0.0.1:0")?;
        let sharing = TcpListener::bind("127.0.0.1:0")?;
        let config = &mut self.app.setup.config;
        config.network_access = "loopback".into();
        config.port = port.local_addr()?.port();
        config.management_port = sharing.local_addr()?.port();
        config.auto_restart.enabled = false;
        println!("HOST RAM {} GB", config.max_ram);
        drop((port, sharing));
        self.app
            .folder_selected(server.path().into(), Kind::Server)?;
        self.click("Review installation");
        self.wait_for_step("Install and start")?;
        self.click("I accept the Minecraft EULA");
        self.click("Install and start");
        self.wait_for_step("Stop server")?;
        let config = Server::load(server)?;
        ensure!(self.app.selected()?.path == server.path() && config.network_access == "loopback");
        ensure!(crate::properties::Properties::load(server)?.get("server-ip") == Some("127.0.0.1"));
        ensure!(self.process()?.state() == State::Running);
        Ok(())
    }

    fn invite_pack_player(&mut self) -> Result<String> {
        self.click("Invite players");
        self.wait_for_step("Download & check")?;
        self.expect("Suggested");
        self.click("Download & check");
        self.wait_for_step("Pair client pack")?;
        self.expect("222 shared mods match");
        self.click("Pair client pack");
        self.wait_for_step("Start sharing")?;
        ensure!(!self.app.needs_invite_pairing());
        self.click("Start sharing");
        self.wait_for_step("Copy invite")?;
        self.click("Copy invite");
        let invite = self.clipboard.take().context("Missing copied invite")?;
        let parsed = Invite::parse(&invite)?;
        ensure!(parsed.host == "127.0.0.1" && !parsed.secret.is_empty() && !parsed.pin.is_empty());
        ensure!(self.output.iter().all(|(s, _)| !s.contains(&parsed.secret)));
        Ok(invite)
    }

    fn install_player(
        &mut self,
        player: &Root,
        invite: String,
        provider: &str,
        sha256: &str,
        expect_memory: bool,
        account: crate::auth::Account,
    ) -> Result<()> {
        self.click("Join a server");
        self.choose(player, Kind::Client)?;
        self.click("Paste the invite from your host");
        self.tick(vec![Event::Paste(invite)]);
        self.settle();
        self.expect("Sign in with Microsoft");
        let player_name = account.login.name.clone();
        self.app.setup.player = Some(account);
        self.settle();
        self.click("Join server");
        self.wait_for_step("Download & review")?;
        ensure!(self.output.iter().any(|(s, _)| s.contains(provider)));
        let start = Instant::now();
        self.click("Download & review");
        self.wait_for_step("Install client pack")?;
        let review = start.elapsed();
        ensure!(
            self.app.pack.selected_digest() == Some(sha256),
            "Unexpected player archive"
        );
        if expect_memory {
            self.expect("Max RAM (GB)");
        }
        self.click("Install client pack");
        self.wait_for_step("Ready")?;
        let installed = start.elapsed();
        let ready = installed;
        self.expect(&player_name);
        self.expect("Play");
        println!(
            "PLAYER review_ms={} installed_ms={} ready_ms={}",
            review.as_millis(),
            installed.as_millis(),
            ready.as_millis()
        );
        println!("PLAYER RAM {} GB", self.app.friend.config.max_memory);
        Ok(())
    }
}

#[test]
#[ignore = "Installs and plays a pinned GitHub pack using two native desktops. Requires a disposable MC_QA_PACK_TEST directory and an EULA-accepted MC_QA_SERVER"]
fn github_server_to_player_through_native_views() -> Result<()> {
    let approved = Root::open(&PathBuf::from(env::var("MC_QA_SERVER")?))?;
    ensure!(
        install::eula_accepted(&approved)?,
        "Use the EULA-accepted fixture"
    );
    let temp = Root::open(&PathBuf::from(env::var("MC_QA_PACK_TEST")?))?;
    let scratch = tempfile::Builder::new()
        .prefix("pack-ui-")
        .tempdir_in(temp.path())?;
    let base = Root::open(scratch.path())?;
    let server = base.dir("Server")?;
    let client = base.dir("Client")?;
    let caches = if env::var("MC_QA_FRESH_CACHE").as_deref() == Ok("1") {
        &base
    } else {
        &temp
    };
    let mut host = Window::test_desktop(&base, "Host", &caches.dir("pack-timing-cache")?)?;
    let _host_guard = game::Shutdown(host.app.hub.clone());
    let mut guest = Window::test_desktop(&base, "Player", &caches.dir("player-ui-cache")?)?;
    let _guest_guard = game::Shutdown(guest.app.hub.clone());
    host.install_release(&server)?;
    let initial = host.process()?;
    let pid = initial
        .snapshot()
        .pid
        .context("No running server after installation")?;
    let invite = host.invite_pack_player()?;
    host.dock("Server");
    ensure!(initial.state() == State::Running && host.process()?.snapshot().pid == Some(pid));
    check_voice_setting(&server, "127.0.0.1")?;
    println!("HANDOFF same running server through pairing and sharing");
    let running = initial;
    let account = game::verified_player()?;
    let username = account.login.name.clone();
    guest.install_player(&client, invite, "GitHub", CLIENT_SHA, true, account)?;
    runtime::quiet_client(&client)?;
    game::wait_for(&running, 360, |p| p.state() == State::Running)?;
    check_voice_setting(&server, "127.0.0.1")?;
    guest.click("Play");
    guest.wait_for_step("Minecraft is running")?;
    let game = guest.process()?;
    game::wait_for(&game, 480, |_| {
        running.snapshot().players.contains(username.as_str())
    })?;
    println!("JOIN guest in player list");
    let connected = Instant::now();
    while connected.elapsed() < Duration::from_secs(60) {
        ensure!(game.active() && running.snapshot().players.contains(username.as_str()));
        host.tick(vec![]);
        guest.tick(vec![]);
        std::thread::sleep(Duration::from_millis(250));
    }
    println!("JOIN connected for 60 seconds");
    guest.click("Stop Minecraft");
    game::wait_for(&game, 60, |p| !p.active())?;
    ensure!(game.snapshot().exit == Some(0));
    host.settle();
    host.click("Stop server");
    game::wait_for(&running, 90, |p| !p.active())?;
    ensure!(running.snapshot().exit == Some(0));
    check_voice_setting(&server, "")?;
    println!("VOICE local during both runs, original restored twice");
    host.settle();
    host.management_button("Stop")?;
    ensure!(!host.app.hub.hosting(&host.app.id()));
    for (root, side) in [(&server, Kind::Server), (&client, Kind::Client)] {
        let report = state::verify(root, side, &crate::job::Job::default())?;
        if report.requires_repair() || report.runtime_error.is_some() {
            for file in report
                .absent
                .iter()
                .chain(&report.modified)
                .filter(|name| !report.settings.contains(*name))
            {
                let size = std::fs::metadata(root.child(file)?).ok().map(|m| m.len());
                println!("DIFFERENCE {side:?} file={file} size={size:?}");
            }
            anyhow::bail!(
                "Unexpected changes in {side:?} after playing. Runtime check {:?}",
                report.runtime_error
            );
        }
        println!(
            "STOPPED {side:?} checked={} settings={}",
            report.checked,
            report.settings.len()
        );
    }
    Ok(())
}
