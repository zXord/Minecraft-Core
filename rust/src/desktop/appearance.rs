//! Render real desktop fixtures without a window or user profile. QA images
//! and optional references never become inputs to the app or its build.
use super::*;
use egui::{Pos2, Rect, epaint::Shape};
use egui_software_backend::BufferMutRef;

fn collect(shape: &Shape, out: &mut Vec<(String, Rect)>, elided: &mut Vec<String>) {
    match shape {
        Shape::Text(s) => {
            // A galley retains the original text even when it paints an ellipsis.
            if s.galley.elided {
                elided.push(s.galley.text().to_owned());
            }
            out.push((s.galley.text().to_owned(), s.visual_bounding_rect()));
        }
        Shape::Vec(children) => {
            for child in children {
                collect(child, out, elided);
            }
        }
        _ => {}
    }
}

struct Capture {
    labels: Vec<(String, Rect)>,
    elided: Vec<String>,
    clips: Vec<Rect>,
    pixels: Vec<[u8; 4]>,
    width: usize,
    height: usize,
}

impl Capture {
    fn label(&self, text: &str) -> Rect {
        self.labels
            .iter()
            .find(|(value, _)| value == text)
            .unwrap_or_else(|| panic!("Missing native label {text}"))
            .1
    }
    fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        self.pixels[y * self.width + x][..3].try_into().unwrap()
    }
    fn report(&self, name: &str) -> Result<()> {
        if let Some(dir) = std::env::var_os("MC_QA_UI_OUTPUT") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir)?;
            if std::env::var_os("MC_QA_UI_GEOMETRY").is_some() {
                // The visible portion of a label depends on its scroll area and layer.
                // Preserve those clips for the QA pass without adding anything to the app.
                let bounds = |r: &Rect| [r.left(), r.top(), r.right(), r.bottom()];
                let rows: Vec<_> = self
                    .labels
                    .iter()
                    .zip(&self.clips)
                    .map(|((label, rect), clip)| (label, bounds(rect), bounds(clip)))
                    .collect();
                let report = serde_json::json!({
                    "width":self.width,"height":self.height,"labels":rows,"elided":self.elided
                });
                std::fs::write(
                    dir.join(format!("{name}.layout.json")),
                    serde_json::to_vec(&report)?,
                )?;
            }
            let mut file = std::fs::File::create_new(dir.join(format!("{name}.png")))?;
            image::write_buffer_with_format(
                &mut file,
                bytemuck::cast_slice(&self.pixels),
                self.width as u32,
                self.height as u32,
                image::ExtendedColorType::Rgba8,
                image::ImageFormat::Png,
            )?;
            std::fs::write(
                dir.join(format!("{name}.txt")),
                self.labels
                    .iter()
                    .map(|(text, rect)| format!("{rect:?} {text}\n"))
                    .collect::<String>(),
            )?;
        }
        if let Some(dir) = std::env::var_os("MC_QA_UI_REFERENCE") {
            let path = std::path::PathBuf::from(dir).join(format!("{name}.png"));
            if path.is_file() {
                let original = image::open(path)?.to_rgba8();
                assert_eq!(
                    original.dimensions(),
                    (self.width as u32, self.height as u32)
                );
                let mut sum = 0u64;
                let mut changed = 0;
                for (a, b) in self.pixels.iter().zip(original.pixels()) {
                    let differences = [0, 1, 2].map(|channel| a[channel].abs_diff(b[channel]));
                    sum += differences.iter().map(|&n| n as u64).sum::<u64>();
                    if differences.into_iter().max().unwrap() > 24 {
                        changed += 1;
                    }
                }
                println!(
                    "{name} RGB difference {:.2}/255, {:.2}% of pixels differ by more than 24",
                    sum as f64 / (3 * self.pixels.len()) as f64,
                    100. * changed as f64 / self.pixels.len() as f64
                );
            }
        }
        Ok(())
    }
}

fn frame(name: &str, width: usize, height: usize) -> Result<Capture> {
    let (month, name) = if let Some(view) = name.strip_prefix("december-") {
        (12, view)
    } else if let Some(view) = name.strip_prefix("october-") {
        (10, view)
    } else {
        (5, name)
    };
    let (frame_tick, name) = name
        .strip_prefix("tick-")
        .and_then(|s| s.split_once('-'))
        .and_then(|(time, view)| Some((time.parse::<u32>().ok()?, view)))
        .unwrap_or((0, name));
    let sky = name
        .strip_prefix("sky-")
        .and_then(|v| v.split_once('-'))
        .and_then(|(minute, view)| Some((minute.parse::<u16>().ok()?, view)));
    let name = sky.map_or(name, |(_, view)| view);
    let lower = name.starts_with("lower-");
    let name = name.strip_prefix("lower-").unwrap_or(name);
    let release = name.starts_with("long-release-");
    let name = name.strip_prefix("long-release-").unwrap_or(name);
    let source_view = name;
    let name = match source_view {
        "paired-download" | "paired-provider" => "match-needed",
        "paired-update" | "paired-choices" => "match-review",
        "paired-source" => "match-ready",
        "paired-content" | "paired-extra" | "paired-shaders" | "paired-resources"
        | "paired-expanded" | "paired-files" | "paired-move" | "paired-browse"
        | "paired-repair" | "gallery-grid" | "gallery-preview" | "gallery-single"
        | "gallery-empty" => "match-ready",
        "overview-pack-update" | "content-badges" | "content-large-badges" => "dashboard",
        "import-setup" => "new-plan",
        "import-join" => "connection-valid",
        "import-server" | "import-overwrite" => "settings",
        "import-choose" | "import-selection" | "import-details" | "import-saved"
        | "import-retry" => "solo-pack-play",
        "legacy-welcome" | "legacy-general" => "welcome",
        "mods-separated" | "mods-folded" => "mods-collapsed",
        "client-imported" | "client-imported-extra" => "client-list",
        "client-update-notice" | "client-update-dialog" | "client-update-settings" => "ready",
        "server-downloads-off" => "settings",
        "mods-no-downloads" => "mods-installed",
        "mods-local-import" => "mods-import",
        "mods-pinned-library-live"
        | "mods-linked-library-live"
        | "mods-checking"
        | "mods-reading" => "mods-installed",
        "mods-linked-live" | "mods-copy-live" | "mods-both-live" | "mods-extras-live" => {
            "mods-updates"
        }
        "mods-pinned-live" => "mods-updates",
        "mods-dependencies-live" | "mods-dependencies-split" => "mods-results",
        "mods-dependencies-both"
        | "mods-dependencies-mismatch"
        | "mods-dependencies-missing"
        | "mods-dependencies-disabled" => "mods-dependencies",
        "client-modrinth-only" | "client-from-server" => "client-files",
        "client-restricted" | "client-host-files" | "client-review-mixed" => "client-mixed",
        "play-catalog" | "play-restricted" | "play-mixed" | "play-repair-mods" => "play-shared",
        "asset-restricted" => "asset-inspection",
        _ => name,
    };
    let restricted = matches!(
        source_view,
        "server-downloads-off"
            | "mods-no-downloads"
            | "mods-local-import"
            | "client-modrinth-only"
            | "client-restricted"
            | "play-restricted"
            | "asset-restricted"
    );
    let offset = match name {
        "backup-optimization" => 420.,
        "backup-presets" => 684.,
        "maintenance" => 125.,
        "mods-list" => 434.,
        _ => 0.,
    };
    let incomplete_invite = name == "client-incomplete-invite";
    let name = if incomplete_invite {
        "client-new-invite"
    } else {
        name
    };
    let editing_invite = name == "client-new-invite";
    let profile_tab = match name {
        "settings-connected-mid" | "client-files" | "client-downloads" => Some(ProfileTab::Files),
        "settings-connected-end" | "client-connection" | "client-new-invite" => {
            Some(ProfileTab::Connection)
        }
        "client-remove" | "server-remove" | "confirm-instance" | "confirm-client"
        | "confirm-world" => Some(ProfileTab::Remove),
        "properties" => Some(ProfileTab::Properties),
        "versions" | "watch-empty" | "watch-list" | "watch-settings" => Some(ProfileTab::Versions),
        _ => None,
    };
    let name = match name {
        "server-remove" => "settings",
        "client-files" | "client-downloads" | "client-connection" | "client-remove"
        | "client-new-invite" => "settings-connected",
        "settings-connected-mid" | "settings-connected-end" => "settings-connected",
        "backup-presets" => "backup-optimization",
        "mods-list" => "mods-results",
        _ => name,
    };
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let instance = root.dir("instance")?;
    let client = matches!(
        name,
        "confirm-client"
            | "play"
            | "client-mods"
            | "client-disconnected"
            | "client-settings"
            | "profile"
            | "download"
            | "client-repair"
            | "settings-connected"
            | "settings-prompt"
            | "mods-connected"
            | "manual-mods"
            | "manual-packs"
            | "manual-versions"
            | "client-list"
            | "client-missing"
            | "client-mixed"
            | "client-packs-list"
            | "client-shaders"
            | "client-resources"
            | "client-find"
            | "alpenglow-play"
            | "match-ready"
            | "match-needed"
            | "match-switch"
            | "match-keep"
            | "match-downloading"
            | "match-cached"
            | "match-queue"
            | "match-disk-wait"
            | "match-network-wait"
            | "match-review"
            | "match-memory"
            | "match-expanded"
            | "older-host"
            | "newer-host"
            | "older-blocked"
            | "play-shared"
            | "client-assets"
            | "asset-inspection"
            | "checking-login"
            | "authenticating"
            | "auth-code"
            | "settings-auth-code"
            | "ready"
            | "launch-options"
            | "client-running"
            | "client-launch"
            | "client-error"
            | "client-crash"
            | "client-memory"
            | "client-compat"
            | "client-compat-details"
            | "client-updates"
    );
    if !name.starts_with("solo-")
        && name != "custom-auto"
        && !matches!(
            name,
            "welcome"
                | "choose"
                | "method"
                | "custom"
                | "sources"
                | "client-setup"
                | "github"
                | "new-plan"
                | "previous"
                | "previous-loaded"
                | "new-inspection"
                | "new-advice"
                | "new-advice-files"
                | "installing"
                | "install-error"
                | "choose-mc"
                | "choose-loader"
                | "choose-fabric"
                | "match-fabric"
                | "license"
                | "license-yes"
                | "connection"
                | "connection-bad"
                | "connection-valid"
                | "connection-tested"
                | "connection-saving"
        )
    {
        let server = Instance::new(
            Kind::Server,
            if release {
                "Server"
            } else if name.starts_with("alpenglow-") {
                "Oak Hollow"
            } else {
                "Test Server"
            },
            instance.path(),
        )?;
        if name.starts_with("pack-review-") || name.starts_with("pack-restore-") {
            sample_pack::fixture(&instance)?;
        } else {
            crate::profile::Server {
                version: Some("1.21.1".into()),
                allow_server_downloads: !restricted,
                ..Default::default()
            }
            .save(&instance)?;
            std::fs::write(instance.child("eula.txt")?, "eula=true\n")?;
        }
        if release && matches!(name, "dashboard" | "online") {
            instance.dir(".minecraft-core-state")?;
            // Older installs used GitHub's version alone as the pack title.
            let title = if name == "dashboard" {
                "0.13.21"
            } else {
                "TerraFirmaGreg-Modern"
            };
            crate::storage::write_json(
                &instance.child(crate::install::MANAGED)?,
                &serde_json::json!({
                    "schemaVersion":1, "modpackManaged":true,
                    "source":{"title":title,"provider":"github","githubRepo":"Modpack-Modern","version":"0.13.21"}
                }),
            )?;
        }
        if matches!(
            name,
            "properties" | "versions" | "watch-empty" | "watch-list" | "watch-settings"
        ) {
            std::fs::write(
                instance.child("server.properties")?,
                "server-port=25565\nmax-players=20\nonline-mode=true\n",
            )?;
        }
        let guest = Instance::new(
            Kind::Client,
            if release { "Client" } else { "Test Client" },
            root.dir("client")?.path(),
        )?;
        if client
            && !matches!(
                name,
                "profile"
                    | "client-settings"
                    | "settings-prompt"
                    | "checking-login"
                    | "authenticating"
                    | "auth-code"
                    | "settings-auth-code"
            )
        {
            let mut account = crate::auth::test_account();
            if name == "alpenglow-play" {
                account.login.name = "River".into();
            }
            account.save(&profile, &guest.id)?;
        }
        let id = if client {
            guest.id.clone()
        } else {
            server.id.clone()
        };
        Profile::open(profile.path())?.edit(|data| {
            data.register(server)?;
            data.register(guest)?;
            data.select(&id)
        })?;
    }
    if matches!(name, "startup-problem" | "startup-details") {
        std::fs::write(
            profile.child("config/rust-release-notices.json")?,
            b"{broken",
        )?;
    }
    let ctx = Context::default();
    let mut app = Desktop::open(profile.path(), &ctx)?;
    scene::motion::Frame::sample(&ctx, month, frame_tick as f32 / 20.);
    app.fixture_time = Some(sky.map_or(scene::sky::Moment::Still, |(minute, _)| {
        scene::sky::Moment::at(minute)
    }));
    let connected = matches!(
        name,
        "profile"
            | "download"
            | "client-repair"
            | "settings-connected"
            | "settings-prompt"
            | "mods-connected"
            | "manual-mods"
            | "manual-packs"
            | "manual-versions"
            | "client-list"
            | "client-missing"
            | "client-mixed"
            | "client-packs-list"
            | "client-shaders"
            | "client-resources"
            | "client-find"
            | "alpenglow-play"
            | "match-ready"
            | "match-needed"
            | "match-switch"
            | "match-keep"
            | "match-downloading"
            | "match-cached"
            | "match-queue"
            | "match-disk-wait"
            | "match-network-wait"
            | "match-review"
            | "match-memory"
            | "match-expanded"
            | "older-host"
            | "newer-host"
            | "older-blocked"
            | "play-shared"
            | "client-assets"
            | "asset-inspection"
            | "checking-login"
            | "authenticating"
            | "auth-code"
            | "settings-auth-code"
            | "ready"
            | "launch-options"
            | "client-running"
            | "client-launch"
            | "client-error"
            | "client-crash"
            | "client-memory"
            | "client-compat"
            | "client-compat-details"
            | "client-updates"
    );
    let mut _host = None;
    if client {
        let guest = &mut app.friend;
        guest
            .config
            .extra
            .insert("serverIp".into(), "127.0.0.1".into());
        guest
            .config
            .extra
            .insert("serverPort".into(), "8080".into());
        if connected {
            // Register only against the loopback fixture. No stored credential or
            // test transport is linked into a normal build.
            let host = crate::management::Management::start(
                &root.dir("fixture")?,
                &instance,
                "qa",
                "127.0.0.1:0".parse()?,
            )?;
            let session = crate::management::Session::register(
                &host.invite("127.0.0.1")?,
                "guest",
                "Test Client",
            )?;
            let mut info = session.info()?;
            info["minecraftServerStatus"] =
                serde_json::json!({"status":"running","isRunning":true,"players":[]});
            info["serverInfo"]["name"] = "A Minecraft Server".into();
            info["serverProperties"]["online-mode"] = "false".into();
            guest.connected(session, info);
            if matches!(
                name,
                "ready"
                    | "launch-options"
                    | "settings-prompt"
                    | "settings-connected"
                    | "client-running"
                    | "client-assets"
                    | "asset-inspection"
                    | "client-launch"
                    | "client-error"
                    | "client-crash"
                    | "client-memory"
                    | "client-compat"
                    | "client-compat-details"
                    | "client-updates"
            ) {
                guest.files = crate::client::GameFiles::Ready;
            }
            _host = Some(host);
        }
    }
    let mut transfer_fixture = None;
    let mut queue_fixture = None;
    let mut local_write = None;
    let mut cache_fixture = None;
    if matches!(name, "match-cached" | "pack-cached") {
        let (current, total) = if name == "match-cached" {
            (26 << 20, 142 << 20)
        } else {
            (123 << 19, 184 << 20)
        };
        let job = Job::observed();
        let mut copy = job.read_cached(std::io::repeat(0), total);
        std::io::copy(
            &mut std::io::Read::take(&mut copy, current),
            &mut std::io::sink(),
        )?;
        cache_fixture = Some((copy, job));
    }
    match name {
        "startup-problem" => {}
        "startup-details" => {
            app.health.hidden = true;
            app.open_settings();
            app.preferences.tab = preferences::SettingsTab::Diagnostics;
        }
        s if s.starts_with("transfer") => {
            app.fixture_downloads(s)?;
            if matches!(name, "transferring" | "transfers-mini" | "transfers") {
                let task = app.task.as_ref().unwrap();
                let mut transfer = task.job.response(Some(10 << 20), "Modrinth").unwrap();
                transfer.received(4404019);
                transfer_fixture = Some(transfer);
            }
        }
        "client-compat" | "client-compat-details" | "client-updates" => {
            app.fixture_compatibility(name)?
        }
        "alpenglow-play" => {
            app.fixture_matching(name)?;
            app.friend.info["serverInfo"] =
                serde_json::json!({"name":"Oak Hollow","maxPlayers":12});
            app.friend.info["minecraftServerStatus"]["playerCount"] = 3.into();
        }
        "alpenglow-pack" => app.fixture_lifecycle(name)?,
        "match-downloading" | "match-queue" | "match-cached" | "match-disk-wait"
        | "match-network-wait" => {
            app.fixture_matching("match-needed")?;
            let job = Job::observed();
            let queue = matches!(
                name,
                "match-queue" | "match-disk-wait" | "match-network-wait"
            );
            let source = if queue {
                use crate::job::downloads::{Origin, Stage};
                let order = job.schedule(3890, |_| ("asset", Origin::Provider("Mojang"), None));
                for _ in 0..2300 {
                    order.claim().unwrap().1.stage_file(Stage::Staged);
                }
                job.report("Downloading a-long-file-name.jar", 2300, 3890);
                if name == "match-disk-wait" {
                    local_write = order.claim().unwrap().1.placing_file();
                }
                queue_fixture = Some(order);
                "Mojang"
            } else {
                "Modrinth"
            };
            let job = if let Some((_, local)) = &cache_fixture {
                local.clone()
            } else {
                let mut transfer = job.response(Some(142 << 20), source).unwrap();
                transfer.received(26 << 20);
                transfer_fixture = Some(transfer);
                job
            };
            app.task = Some(Task {
                label: if queue {
                    "Applying pack changes"
                } else {
                    "Loading matching client pack"
                }
                .into(),
                started: Instant::now(),
                job,
            });
        }
        "match-needed" | "match-ready" | "match-review" | "match-memory" | "match-expanded"
        | "match-switch" | "match-keep" => app.fixture_matching(
            if matches!(source_view, "paired-update" | "paired-choices") {
                source_view
            } else {
                name
            },
        )?,
        "pack-pending" | "pack-blocked" | "pack-recovery-error" | "pack-recovery-running" => {
            if name == "pack-blocked" {
                app.go(Page::Modpack);
            }
            std::fs::create_dir(instance.child(".minecraft-core-transaction")?)?;
            if name == "pack-recovery-running" {
                app.hub.fixture_online(app.id(), &[]);
            }
            app.check_interrupted();
            assert!(app.recovery.is_some());
            if name == "pack-recovery-error" {
                app.recovery_failure(&anyhow::anyhow!(
                    "Close the server folder in other apps, then try again."
                ));
            }
        }
        "older-host" | "newer-host" | "older-blocked" => {
            app.friend.files = crate::client::GameFiles::Ready;
            app.updates.enabled = true;
            if name == "older-blocked" {
                app.profile
                    .root
                    .dir("client-packs/transactions")?
                    .dir("interrupted")?;
            }
            app.friend.info["appVersion"] = if name == "newer-host" {
                updates::future_version(1)
            } else {
                "26.10.1".to_owned()
            }
            .into();
            app.await_version_decision()?;
        }
        "launch-options" => app.play_panel = PlayPanel::Launch,
        "client-assets" | "asset-inspection" => {
            app.friend.fixture_asset_changes();
            if name == "asset-inspection" {
                app.play_panel = PlayPanel::Extras;
            }
        }
        "checking-login" | "authenticating" | "auth-code" | "settings-auth-code" => {
            if name == "settings-auth-code" {
                app.go(Page::Settings);
            }
            let checking = name == "checking-login";
            if checking {
                app.friend.checked = None;
                app.friend.info["minecraftServerStatus"]["isRunning"] = false.into();
            }
            if name.ends_with("-code") {
                app.friend.browser = Some(
                    "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize".into(),
                );
            }
            app.task = Some(Task {
                label: if checking {
                    "Checking saved login"
                } else {
                    "Signing in with Microsoft"
                }
                .into(),
                job: Job::observed(),
                started: Instant::now(),
            });
        }
        "play-shared" => {
            app.friend.files = crate::client::GameFiles::Ready;
            app.friend.info["requiredMods"] = serde_json::json!([{"fileName":"Core-Library-1.2.jar"},{"fileName":"Example-Mod-1.2.jar"}]);
            app.friend.info["allClientMods"] = app.friend.info["requiredMods"].clone();
            if source_view == "play-repair-mods" {
                for (old, new) in [
                    ("Core_Library.jar", "Core-Library-1.2.jar"),
                    ("Example_Mod.jar", "Example-Mod-1.2.jar"),
                ] {
                    app.friend.changes.replaced.insert(
                        old.into(),
                        crate::management::Replacement::fixture(new.into()),
                    );
                }
            } else {
                app.friend.changes.missing =
                    vec!["Core-Library-1.2.jar".into(), "Example-Mod-1.2.jar".into()];
            }
            for a in &mut app.friend.assets {
                a.missing = vec!["Light-Pack.zip".into(), "World-Lights.zip".into()];
            }
        }
        "app-error" => app.error(
            anyhow::anyhow!("Address already in use")
                .context("Server port 25565 is already in use."),
        ),
        "welcome" | "dashboard" | "play" | "profile" | "download" | "ready" => {}
        "server-updates" => app.fixture_server_versions(),
        "client-repair" => app.friend.files = crate::client::GameFiles::Repair,
        "watch-alerts" => {
            let rows = (0..7)
                .map(|i| {
                    serde_json::json!({
                        "modName":format!("Item {i}"),"versionFound":"v2",
                        "target":{"mc":"1.21.1","loader":"fabric","loaderVersion":"0.16.0"}
                    })
                })
                .collect::<Vec<_>>();
            app.mod_availability(&app.id(), &rows)?;
        }
        "previous" | "previous-loaded" => app.fixture_previous(name, instance.path())?,
        "pack-resolving" | "pack-downloading" | "pack-cached" | "pack-preparing"
        | "pack-assembling" => {
            let archive = matches!(name, "pack-resolving" | "pack-downloading" | "pack-cached");
            app.fixture_lifecycle(if archive {
                "pack-asset"
            } else {
                "pack-inspection"
            })?;
            let job = cache_fixture
                .as_ref()
                .map(|(_, job)| job.clone())
                .unwrap_or_else(Job::observed);
            if name == "pack-downloading" {
                let mut transfer = job.response(Some(184 << 20), "GitHub").unwrap();
                transfer.received(123 << 19);
                transfer_fixture = Some(transfer);
            }
            if name == "pack-assembling" {
                job.pack_step(crate::job::PackStep::Assemble);
                job.report("Preparing config/choice.txt", 2, 8);
            }
            app.task = Some(Task {
                label: if archive {
                    "Reading release archive"
                } else {
                    "Reviewing server pack"
                }
                .into(),
                job,
                started: Instant::now(),
            });
        }
        s if s.starts_with("versions-") => app.fixture_versions(s)?,
        s if s.starts_with("companion-") => app.fixture_companion(s)?,
        "pack-starting" | "pack-staging" | "pack-staging-log" | "pack-completed"
        | "pack-cancelled" | "pack-rolled-back" | "download-retained" | "pack-removed" => {
            app.fixture_operation(name)?
        }
        "choose" => app.open_setup(),
        "installing" | "install-error" | "choose-mc" | "choose-loader" | "choose-fabric"
        | "match-fabric" | "license" | "license-yes" | "connection" | "connection-bad"
        | "connection-valid" | "connection-tested" | "connection-saving" => {
            app.fixture_setup(name, instance.path())?
        }
        "method" => app.go(Page::Method),
        "custom" => app.fixture_setup(name, instance.path())?,
        s if s.starts_with("solo-pack-") => app.fixture_personal_pack(s)?,
        s if s.starts_with("solo-") || matches!(s, "client-setup" | "custom-auto") => {
            app.fixture_auto(s)?
        }
        "sources" => app.go(Page::PackSetup),
        "github" => {
            app.go(Page::PackSetup);
            app.pack.choosing = true;
            app.pack.set_github();
        }
        "debug-console" => app.open_terminal(
            "sample".into(),
            "1.21.1".into(),
            crate::process::Process::fixture_client(&[
                "[main/INFO]: Starting Minecraft 1.21.1",
                "[main/INFO]: Loading resources",
                "[Render thread/INFO]: Connecting to Oak Hollow",
                "[Render thread/INFO]: Joined the game",
            ]),
        ),
        "sidebar" => app.sidebar = true,
        "rename" | "rename-client" => {
            let item = &app.profile.data.instances[usize::from(name == "rename-client")];
            app.sidebar = true;
            app.rename = Some((item.id.clone(), item.name.clone()));
        }
        "update-notification"
        | "update-dialog"
        | "update-available"
        | "update-downloaded"
        | "update-downloading" => {
            if name == "update-downloading" {
                app.fixture_update("update-dialog")?;
                let job = Job::observed();
                let mut transfer = job.response(Some(52 << 20), "GitHub").unwrap();
                transfer.received(7 << 20);
                transfer_fixture = Some(transfer);
                app.task = Some(Task {
                    label: "Downloading update".into(),
                    job,
                    started: Instant::now(),
                });
            } else {
                app.fixture_update(name)?;
            }
        }
        "settings-modal" | "app-middle" | "app-window" | "app-custom" | "app-panel"
        | "app-updates" | "app-appearance" | "app-about" => {
            app.go(Page::Settings);
            if name == "app-panel" {
                app.profile.data.settings.extra.insert(
                    "browserPanel".into(),
                    serde_json::json!({"port":8080,"username":"user"}),
                );
            }
            app.open_settings();
            app.preferences.tab = match name {
                "app-appearance" => preferences::SettingsTab::Appearance,
                "app-updates" => preferences::SettingsTab::Updates,
                "app-panel" => preferences::SettingsTab::Panel,
                "app-middle" => preferences::SettingsTab::Diagnostics,
                "app-about" => preferences::SettingsTab::About,
                _ => preferences::SettingsTab::General,
            };
            if name == "app-custom" {
                app.settings.window_size = "custom".into();
            } else if name == "app-window" {
                app.settings.minimize_to_tray = true;
            }
        }
        s if s.starts_with("logger") => {
            app.fixture_logger(s)?;
        }
        "client-running" => {
            app.hub.fixture_online(app.id(), &[]);
        }
        "client-launch" => {
            let job = Job::observed();
            let mut transfer = job.response(Some(20 << 20), "Mojang").unwrap();
            transfer.received(8 << 20);
            transfer_fixture = Some(transfer);
            app.task = Some(Task {
                label: "Launching Minecraft".into(),
                started: Instant::now(),
                job,
            })
        }
        "client-error" => app.fixture_launch_error(),
        "stop-stalled" | "stop-failed" | "stop-log" | "stop-controls" | "stop-quit" => {
            let id = app.id();
            app.hub.fixture_online(
                id.clone(),
                &[
                    "[12:20:27] [Server thread/INFO]: Saving worlds",
                    "[12:20:28] [Server thread/ERROR]: Exception stopping the server",
                ],
            );
            if name == "stop-quit" {
                app.quit = true;
                app.shutdown();
            }
            if name != "stop-stalled" {
                app.hub.process(&id).unwrap().fixture_failure();
            }
            app.host_tools = matches!(name, "stop-log" | "stop-controls");
            app.server.tools_tab = if name == "stop-log" { 2 } else { 0 };
        }
        "server-start-failed" | "server-failure-log" => {
            app.fixture_server_versions();
            let id = app.id();
            app.hub.fixture_online(id.clone(), &[
                "[main/ERROR]: Failed to start the minecraft server",
                "Caused by: java.lang.RuntimeException: Mixin transformation of game.BaseSpawner failed",
                "[main/ERROR]: Mixin apply for mod ValleyTools failed patch.json:Spawner from mod ValleyTools -> game.BaseSpawner: invalid",
            ]);
            app.hub
                .process(&id)
                .unwrap()
                .fixture_startup_failure(&app.hub.server(&id)?);
            app.host_tools = name == "server-failure-log";
            app.server.tools_tab = 2;
        }
        "client-memory" | "client-crash" | "server-crash" => {
            app.hub.fixture_online(
                app.id(),
                &[
                    if name == "client-memory" {
                        "Caused by: java.lang.OutOfMemoryError: Java heap space"
                    } else {
                        "[main/ERROR]: Could not load Cloud Library."
                    },
                    "Java exited (exit code: 1)",
                ],
            );
            app.hub.process(&app.id()).unwrap().fixture_failure();
        }
        "controls" | "invites" | "console" => {
            app.host_tools = true;
            app.server.tools_tab = match name {
                "console" => 2,
                "invites" => 1,
                _ => 0,
            };
        }
        "invites-pair" | "invites-match" | "invites-ready" => {
            app.fixture_companion(match name {
                "invites-pair" => "companion-selected",
                "invites-match" => "companion-review",
                _ => "companion-paired",
            })?;
            app.page = Page::Dashboard;
            app.host_tools = true;
            app.server.managed = true;
            app.server.tools_tab = 1;
            app.hub.fixture_online(app.id(), &[]);
        }
        "invites-on" | "invites-settings" | "invites-saved" => {
            let id = app.id();
            let mut config = crate::profile::Server::load(&instance)?;
            config.network_access = "loopback".into();
            config.management_port = std::net::TcpListener::bind("127.0.0.1:0")?
                .local_addr()?
                .port();
            config.save(&instance)?;
            app.refresh();
            app.hub.start_host(&id)?;
            if name == "invites-saved" {
                app.hub.stop_host(&id)?;
            }
            app.host_tools = true;
            app.server.tools_tab = 1;
            app.server.invite_settings = name == "invites-settings";
        }
        "online" | "console-online" | "console-crowded" | "controls-online" | "player-menu" => {
            if name == "controls-online" {
                app.host_tools = true;
            }
            if matches!(name, "player-menu" | "console-online" | "console-crowded") {
                app.host_tools = true;
                app.server.tools_tab = 2;
            }
            if name == "console-crowded" {
                let mut lines = (1..=48)
                    .map(|n| format!("[Server thread/INFO]: Guest{n:02} joined the game"))
                    .collect::<Vec<_>>();
                lines.extend((1..=400).map(|n| format!("[Server thread/INFO]: Chunk {n} saved")));
                app.hub.fixture_online(
                    app.id(),
                    &lines.iter().map(String::as_str).collect::<Vec<_>>(),
                );
            } else {
                app.hub
                    .fixture_online(app.id(), &["[Server thread/INFO]: Guest joined the game"]);
            }
        }
        "players" => app.go(Page::Players),
        "client-disconnected" => {
            app.fixture_mods(name)?;
            app.friend
                .config
                .extra
                .insert("inviteSecret".into(), "dpapi:1:test".into());
        }
        "mods-updates"
        | "mods-update-note"
        | "mods-current"
        | "mods-unlinked"
        | "mods-empty-updates"
        | "mods-watch-empty"
        | "mods-watchlist"
        | "mods-watch-options"
        | "mods-watch-add"
        | "mods-import"
        | "mods-install"
        | "mods-dependencies"
        | "mods-conflict"
        | "mods-incompatible"
        | "mods-replace"
        | "mods-filtered"
        | "mods"
        | "mods-duplicates"
        | "mods-duplicates-confirm"
        | "client-mods"
        | "mods-connected"
        | "manual-mods"
        | "manual-packs"
        | "manual-versions"
        | "client-list"
        | "client-missing"
        | "client-mixed"
        | "client-packs-list"
        | "client-shaders"
        | "client-resources"
        | "client-find"
        | "mods-issues"
        | "mods-one-issue"
        | "mods-valid"
        | "mods-installed"
        | "mods-selected"
        | "mods-collapsed"
        | "mods-managed"
        | "shaders"
        | "resourcepacks"
        | "mods-find"
        | "shaders-find"
        | "resourcepacks-find"
        | "manual-match"
        | "manual-pending"
        | "manual-select"
        | "manual-confirm"
        | "manual-none"
        | "auto-match"
        | "mods-results"
        | "mods-versions"
        | "mods-groups"
        | "mods-searching"
        | "mods-rate-limit" => app.fixture_mods(name)?,
        "pack-verification" | "pack-observed" | "pack-differences" => {
            app.fixture_observation(name)?
        }
        s if s == "modpack"
            || s == "new-inspection"
            || s == "new-advice"
            || s == "new-advice-files"
            || s == "new-plan"
            || s.starts_with("pack-")
            || s.starts_with("managed-") =>
        {
            app.fixture_lifecycle(s)?;
            if s == "new-inspection" {
                app.fixture_parent(true);
            }
        }
        "backups"
        | "backups-schedule"
        | "backups-cleanup"
        | "backups-populated"
        | "backups-list"
        | "backups-rename"
        | "backups-restore"
        | "backups-delete"
        | "backups-bulk-delete"
        | "backup-stats"
        | "backup-preview"
        | "backup-optimization" => {
            app.go(Page::Backups);
            if name != "backups" {
                app.fixture_archives(name);
            }
        }
        "confirm-world" | "confirm-instance" | "confirm-client" => {
            app.go(Page::Settings);
            if name == "confirm-world" {
                app.confirm(crate::desktop::Confirmation::Protected,
                    "Reset this world?",
                    "The current world will be backed up and deleted. A new world will generate when the server starts.",
                    "Back up and reset",
                    |_| Ok(()),
                );
            } else {
                app.remove_instance(&app.selected()?.clone());
            }
        }
        "settings" | "client-settings" | "settings-connected" | "settings-prompt" => {
            app.go(Page::Settings)
        }
        "properties" | "versions" | "watch-empty" | "watch-list" | "watch-settings" => {
            app.go(Page::Settings);
            app.fixture_network_properties();
            if name != "properties" {
                app.fixture_watches(name)?;
            }
        }
        "maintenance" => {
            app.host_tools = true;
            app.server.fixture_maintenance()
        }
        _ => panic!("Unknown screen {name}"),
    }
    if client {
        app.friend
            .config
            .extra
            .insert("serverIp".into(), "127.0.0.1".into());
        app.friend
            .config
            .extra
            .insert("serverPort".into(), "8080".into());
    }
    if release && client {
        app.friend.info["serverInfo"]["name"] = "[TerraFirmaGreg-Modern] Server 0.13.21".into();
        if name == "alpenglow-play" {
            app.friend.info["serverInfo"]["packTitle"] = "TerraFirmaGreg-Modern".into();
            app.friend.info["clientModpack"]["source"]["githubRepo"] = "Modpack-Modern".into();
            app.friend.info["clientModpack"]["serverVersion"] = "0.13.21".into();
        }
    }
    if let Some(tab) = profile_tab {
        app.profile_tab = tab;
        app.friend.editing_invite = editing_invite;
        if incomplete_invite {
            app.friend.fixture_incomplete_invite();
        }
    }
    if client && let Some((id, _)) = app.friend.avatar() {
        style::media::sample_face(&ctx, id);
    }
    if matches!(
        source_view,
        "paired-download" | "paired-source" | "paired-provider"
    ) {
        app.friend.info["allowServerDownloads"] = true.into();
        let hash = app.friend.info["clientModpack"]["artifactSha256"].clone();
        app.friend.info["clientPackDownload"] = serde_json::json!({"sha256":hash,"size":16000000});
        if source_view != "paired-provider" {
            app.friend.config.download_preferences.primary_source = crate::control::Source::Server;
        }
    }
    match source_view {
        view if view.starts_with("gallery-") => {
            app.page = Page::Screenshots;
            app.gallery.fixture(&ctx, view)?;
        }
        "paired-repair" => {
            app.page = Page::Play;
            app.friend.verified = false;
            app.friend.pack_problems = vec![
                crate::packs::state::ClientProblem {
                    path: "mods/core-library.jar".into(),
                    missing: true,
                },
                crate::packs::state::ClientProblem {
                    path: "resourcepacks/landscape.zip".into(),
                    missing: false,
                },
            ];
        }
        "paired-files" | "paired-move" | "paired-source" => {
            app.page = Page::Settings;
            app.profile_tab = ProfileTab::Files;
            if source_view == "paired-move" {
                app.confirm_client_move(
                    r"C:\Games\Clients\Oak Hollow".into(),
                    r"D:\Minecraft\Clients\Oak Hollow".into(),
                    true,
                    |_| Ok(()),
                );
            }
        }
        "match-ready" | "paired-content" | "paired-extra" | "paired-shaders"
        | "paired-resources" | "paired-expanded" | "paired-browse" => {
            app.page = Page::Mods;
            app.content.fixture_paired(source_view)?;
        }
        "overview-pack-update" | "content-badges" | "content-large-badges" => {
            app.fixture_overview_update()?;
            if source_view != "overview-pack-update" {
                app.fixture_tab_totals(if source_view == "content-badges" {
                    4
                } else {
                    128
                })?;
            }
        }
        "import-setup" => app.setup.import_after = true,
        "import-join" => {
            app.setup.player = Some(crate::auth::test_account());
            app.setup.import_after = true;
        }
        view if view.starts_with("import-") => imports::prepare(&mut app, &root, view)?,
        "client-update-notice" => app.fixture_update("update-notification")?,
        "client-update-dialog" => app.fixture_update("update-dialog")?,
        "client-update-settings" => app.fixture_update("update-available")?,
        "mods-separated" | "mods-folded" | "client-imported" | "client-imported-extra" => {
            app.content.fixture_imported_mods(source_view);
        }
        "legacy-welcome" | "legacy-general" => {
            app.fixture_old_profiles(&root)?;
            if source_view == "legacy-general" {
                app.choose_legacy_import(false)?;
                app.updates.enabled = true;
                app.open_settings();
            }
        }
        "client-review-mixed" => app.offer_server_copy(
            friend::Files {
                catalog: 1,
                direct: 1,
            },
            |_| Ok(()),
        ),
        "client-from-server" | "client-host-files" => app
            .friend
            .config
            .download_preferences
            .choose(crate::control::Source::Server),
        "play-catalog" | "play-restricted" | "play-mixed" => {
            for i in 0..if source_view == "play-catalog" { 2 } else { 1 } {
                app.friend.info["allClientMods"][i]["projectId"] = "catalog".into();
                app.friend.info["allClientMods"][i]["versionId"] = "release".into();
            }
        }
        "mods-local-import" => app.content.fixture_shared_import(),
        "mods-checking" | "mods-reading" => {
            app.fixture_content_check(source_view == "mods-checking")
        }
        "mods-linked-live"
        | "mods-linked-library-live"
        | "mods-copy-live"
        | "mods-both-live"
        | "mods-extras-live" => app.fixture_linked_review(source_view)?,
        "mods-pinned-live" | "mods-pinned-library-live" => {
            app.fixture_live_pinned_update(source_view == "mods-pinned-live")?
        }
        "mods-dependencies-live" | "mods-dependencies-split" => {
            app.fixture_live_dependencies(source_view == "mods-dependencies-split")?
        }
        "mods-dependencies-both"
        | "mods-dependencies-mismatch"
        | "mods-dependencies-missing"
        | "mods-dependencies-disabled" => app.content.fixture_dependency_target(source_view),
        _ => {}
    }
    let mut renderer = style::backdrop::Renderer::default();
    let mut pixels = vec![[0; 4]; width * height];
    let mut labels = vec![];
    let mut elided = vec![];
    let mut clips = vec![];
    // Optional time-lapse capture reuses the exact same context and renderer.
    // One frame per three local minutes gives a 24-second day at 20 fps.
    let mut cycle = if name == "welcome" {
        std::env::var_os("MC_QA_CYCLE_BGRA")
            .map(std::fs::File::create_new)
            .transpose()?
    } else {
        None
    };
    // Let egui settle the first layout before recording a time-lapse.
    let warmup = if cycle.is_some() { 3 } else { 0 };
    let frames: u32 = if cycle.is_some() {
        480 + warmup
    } else if name == "player-menu" || source_view == "paired-expanded" {
        7
    } else {
        5
    };
    let wheel_pos = egui::pos2(app.panel_inset(width as f32) + 3., 407.);
    for i in 0..frames {
        if cycle.is_some() {
            let i = i.saturating_sub(warmup);
            if let Some((minute, _)) = sky {
                app.fixture_time = Some(scene::sky::Moment::at_second(minute as u32 * 60 + i / 20));
            } else {
                app.fixture_time = Some(scene::sky::Moment::at((i * 3 + 270) as u16));
            }
            scene::motion::Frame::sample(&ctx, month, i as f32 / 20.);
        }
        let events = if source_view == "paired-expanded" && (i == 2 || i == 3) {
            let pos = labels
                .iter()
                .find(|(value, _)| value == "Included in modpack")
                .map(|(_, r): &(String, Rect)| r.center())
                .expect("missing pack list");
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: i == 2,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else if name == "player-menu" && (i == 2 || i == 3) {
            let pos = labels
                .iter()
                .find(|(value, _)| value == "Guest")
                .map(|(_, r): &(String, Rect)| r.center() - vec2(5., 4.))
                .expect("missing connected player");
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: i == 2,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else if !lower
            && name.starts_with("versions-")
            && name != "versions-summary"
            && name != "versions-complete"
            && i == 2
        {
            let (label, delta) = ("Minecraft version", -108.);
            let y = labels
                .iter()
                .find(|(value, _)| value == label)
                .unwrap()
                .1
                .center()
                .y
                + delta;
            vec![
                egui::Event::PointerMoved(wheel_pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -(y - 2.5) / 0.99),
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else if matches!(name, "mods-versions" | "mods-groups") && i == 2 {
            vec![
                egui::Event::PointerMoved(wheel_pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -438.),
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else if offset > 0. && i == 2 {
            vec![
                egui::Event::PointerMoved(egui::pos2(75., 261.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -offset / 0.99),
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else if matches!(name, "app-window" | "app-custom") && i == 2 {
            vec![
                egui::Event::PointerMoved(egui::pos2(420., 395.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -10000.),
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else if (lower
            || matches!(
                name,
                "backups-list"
                    | "backups-rename"
                    | "backups-restore"
                    | "backups-delete"
                    | "backups-bulk-delete"
            ))
            && i == 2
        {
            vec![
                egui::Event::PointerMoved(egui::pos2(75., 261.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -10000.),
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        } else {
            vec![]
        };
        if name == "versions-confirm" && i == 3 {
            app.fixture_version_dialog()?;
        }
        if name.starts_with("backups-") && i == 3 {
            app.fixture_backup_dialog(name)?;
        }
        let frame_time = i as f64 * if cycle.is_some() { 0.05 } else { 0.2 };
        // Each captured frame represents an active transfer, even if a
        // previous paint took longer than the real meter's idle cutoff.
        if let Some(transfer) = &transfer_fixture {
            transfer.sample_rate(1_572_864);
            if matches!(name, "match-disk-wait" | "match-network-wait") {
                transfer.sample_pause(Duration::from_secs(16));
            }
        }
        // The failure toast lasts five seconds. Use the simulated frame
        // clock even when drawing the previous frame took several seconds.
        if name.starts_with("transfer") {
            let pause = if name == "transfers-slow" {
                Duration::from_secs(3)
            } else {
                Duration::ZERO
            };
            app.set_fixture_download_age(Duration::from_secs_f64(frame_time), pause);
        }
        let input = egui::RawInput {
            events,
            time: Some(frame_time),
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(width as f32, height as f32),
            )),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            if name == "debug-console" {
                app.terminals.get_mut("sample").unwrap().draw(ctx);
            } else {
                app.draw(ctx)
            }
        });
        labels.clear();
        elided.clear();
        clips.clear();
        for s in &out.shapes {
            collect(&s.shape, &mut labels, &mut elided);
            clips.resize(labels.len(), s.clip_rect);
        }
        let meshes = ctx.tessellate(out.shapes, out.pixels_per_point);
        style::backdrop::paint(
            &mut renderer,
            &mut BufferMutRef::new(&mut pixels, width, height),
            &meshes,
            out.textures_delta,
            out.pixels_per_point,
        );
        if let Some(file) = &mut cycle
            && i >= warmup
        {
            use std::io::Write as _;
            file.write_all(bytemuck::cast_slice(&pixels))?;
            assert!(ctx.tex_manager().read().num_allocated() <= 12);
        }
    }
    if name.starts_with("invites-") && app.hub.hosting(&app.id()) {
        app.hub.stop_host(&app.id())?;
    }
    drop(transfer_fixture);
    drop(local_write);
    drop(queue_fixture);
    drop(cache_fixture);
    for px in &mut pixels {
        px.swap(0, 2);
        px[3] = 255;
    }
    Ok(Capture {
        width,
        height,
        pixels,
        labels,
        elided,
        clips,
    })
}

#[test]
fn render_reference_screens() -> Result<()> {
    if std::env::var_os("MC_QA_UI_OUTPUT").is_none()
        && std::env::var_os("MC_QA_UI_REFERENCE").is_none()
    {
        return Ok(());
    }
    let width = std::env::var("MC_QA_UI_WIDTH")
        .unwrap_or("1200".into())
        .parse()?;
    let height = std::env::var("MC_QA_UI_HEIGHT")
        .unwrap_or("800".into())
        .parse()?;
    let names=std::env::var("MC_QA_UI_VIEWS").unwrap_or_else(|_|"welcome choose method custom sources client-setup dashboard sidebar players mods modpack backups settings settings-modal play client-mods client-settings".into());
    for name in names.split_whitespace() {
        frame(name, width, height)?.report(name)?;
    }
    Ok(())
}

mod imports;
mod installer;
mod regression;
