//! Run explicitly with a disposable cache. Does not register an instance.
//! See docs for the QA flags. Use the host's real download and install paths.
use anyhow::{Context, Result, ensure};
use minecraft_core::{
    catalog, install,
    job::Job,
    net::Web,
    packs::{
        companion::Descriptor,
        plan::{Decisions, Review, ServerOptions},
        remote::{self, Github, Selected},
        state,
    },
    profile::{Kind, Server},
    storage::Root,
};
use std::{env, path::PathBuf, time::Instant};

#[path = "pack_timing/join.rs"]
mod join;
#[path = "pack_timing/pool.rs"]
mod pool;

const TFG: &str = "https://github.com/TerraFirmaGreg-Team/Modpack-Modern/releases/tag/0.13.21";
const SERVER_ID: &str = "875768287";
const CLIENT_ID: &str = "875768290";
const MRPACK_ID: &str = "875768284";

struct ModrinthPack {
    project: &'static str,
    server_mods: usize,
    player_only: usize,
    version: &'static str,
    sha256: &'static str,
}

const ADRENALINE: ModrinthPack = ModrinthPack {
    project: "BYN9yKrV",
    server_mods: 19,
    player_only: 0,
    version: "MXo2uAuA",
    sha256: "0728fa3cb798df4cd5ac47185f0da267b9f5d617ba57e3f241cb55fff1679aa2",
};
const COBBLEMON: ModrinthPack = ModrinthPack {
    project: "5FFgwNNP",
    server_mods: 34,
    player_only: 0,
    version: "YQpPe5Iu",
    sha256: "91bea280cb53ceade9a57e324e8f782e0cf493880d9323cdf6f7cfd09ef69d7f",
};
const BETTER_MC: ModrinthPack = ModrinthPack {
    project: "NHUidpfR",
    server_mods: 226,
    player_only: 66,
    version: "OdTbhRit",
    sha256: "fb1d2265430f65633ed934d1930f2e6135af36fc9e0941f201d683e213dec2d1",
};
const PROMINENCE: ModrinthPack = ModrinthPack {
    project: "EGs3lC8D",
    server_mods: 374,
    player_only: 0,
    version: "yeYyzK5M",
    sha256: "0cd05d1b7eaa12bb1f877b32e5b0fdd2dffa91ff98a4789a2b714550a8687dfb",
};

fn server_pack(
    args: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<Option<&'static ModrinthPack>> {
    let mut packs = args.into_iter().filter_map(|arg| match arg.as_ref() {
        "--better-mc" => Some(&BETTER_MC),
        "--cobblemon" => Some(&COBBLEMON),
        "--prominence" => Some(&PROMINENCE),
        _ => None,
    });
    let selected = packs.next();
    ensure!(packs.next().is_none(), "Choose a single pack");
    Ok(selected)
}

fn measure<T>(name: &str, run: impl FnOnce(&Job) -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let job = Job::observed();
    println!("START {name}");
    let result = if env::var_os("MC_QA_TIMELINE").is_some() {
        // Observe phase boundaries without recording filesystem paths or URLs.
        let (stop, finished) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let observer = &job;
            scope.spawn(move || {
                let mut last = "";
                loop {
                    let progress = observer.progress();
                    let label = [
                        "Preparing pack files",
                        "Applying changes",
                        "Preparing the server copy",
                        "Validating installed server",
                        "Verifying",
                        "Downloading Minecraft",
                        "Downloading Java",
                        "Downloading",
                        "Installing",
                        "Resolving",
                        "Reviewing",
                        "Checking",
                        "Publishing",
                        "Creating",
                    ]
                    .into_iter()
                    .find(|&prefix| progress.label.starts_with(prefix))
                    .unwrap_or("Other");
                    if label != last {
                        println!(
                            "PHASE ms={} label={label} total={}",
                            start.elapsed().as_millis(),
                            progress.total
                        );
                        last = label;
                    }
                    if !matches!(
                        finished.recv_timeout(std::time::Duration::from_millis(50)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            });
            let result = run(&job);
            drop(stop);
            result
        })
    } else {
        run(&job)
    };
    let elapsed = start.elapsed();
    let traffic = job.traffic();
    println!(
        "STEP {name} ms={} network_bytes={} ok={}",
        elapsed.as_millis(),
        traffic.received,
        result.is_ok()
    );
    result.with_context(|| format!("During {name}"))
}

fn describe(pack: &Selected, choices: &[String]) -> Result<usize> {
    let totals = pack.bundle.totals(choices)?;
    println!(
        "CONTENTS {:?} files={} mods={} archive_expanded_bytes={} sha256={}",
        pack.bundle.side, totals.files, totals.mods, pack.bundle.expanded, pack.bundle.sha256
    );
    Ok(totals.mods)
}

fn apply(plan: Review, web: &Web, boot: bool, ready: Option<u16>) -> Result<()> {
    let role = match plan.kind {
        Kind::Client => "client",
        Kind::Server => "server",
    };
    ensure!(
        plan.changes.conflicts.is_empty(),
        "Unexpected conflict in an empty folder"
    );
    measure(&format!("{role}-install"), |j| {
        if boot {
            let options = minecraft_core::packs::plan::Start {
                new_server: true,
                accept: true,
                running: ready.is_some(),
                ..Default::default()
            };
            let mut result = plan.install(web, &Decisions::new(), options, j)?;
            if let Some(port) = ready {
                let child = result
                    .process()
                    .context("Expected a running server")?
                    .clone();
                ensure!(child.state() == minecraft_core::process::State::Running);
                // Let an independent loopback probe check the real, validated process.
                // Never strand a server if the observer exits or fails to connect.
                println!("READY port={port}");
                std::thread::sleep(std::time::Duration::from_secs(3));
                result.stop()?;
                let stopped = child.snapshot();
                ensure!(stopped.exit == Some(0) && !stopped.shutdown_failed);
            }
            ensure!(result.process().is_none(), "Unexpected live process");
            println!("BOOT local validation and clean stop passed");
            Ok(())
        } else {
            plan.apply(web, &Decisions::new(), false, j).map(|_| ())
        }
    })?;
    let result = measure(&format!("{role}-verify"), |j| {
        state::verify(plan.root(), plan.kind, j)
    })?;
    let started = boot && plan.kind == Kind::Server;
    for (reason, files) in [("absent", &result.absent), ("changed", &result.modified)] {
        for file in files {
            let category = if result.settings.contains(file) {
                "SETTING"
            } else {
                "DIFFERENCE"
            };
            println!("{category} {role} {reason} {file}");
        }
    }
    ensure!(
        !result.requires_repair()
            && (started || result.settings.is_empty())
            && result.runtime_error.is_none(),
        "Different files after install, missing={} changed={} runtime={:?}",
        result.absent.len(),
        result.modified.len(),
        result.runtime_error
    );
    println!(
        "VERIFIED {role} checked={} exact={} local_settings={} runtime_ok=true",
        result.checked,
        result.checked - result.settings.len(),
        result.settings.len()
    );
    Ok(())
}

fn main() -> Result<()> {
    let start = Instant::now();
    let dir = PathBuf::from(
        env::var_os("MC_QA_PACK_TEST")
            .context("Set MC_QA_PACK_TEST to a disposable test directory")?,
    );
    ensure!(dir.is_absolute(), "Use an absolute QA path");
    let base = Root::create(&dir)?;
    let sandbox = tempfile::Builder::new()
        .prefix("pack-run-")
        .tempdir_in(base.path())?;
    let session = Root::open(sandbox.path())?;
    if let Some(file) = env::args_os().skip(1).skip_while(|a| a != "--files").nth(1) {
        return pool::run(&PathBuf::from(file), &session);
    }
    // A cold run owns its cache. It never clears or consults the caller's
    // warm cache, even if interrupted while downloading a large pack.
    let cache_root = if env::var("MC_QA_FRESH_CACHE").as_deref() == Ok("1") {
        &session
    } else {
        &base
    };
    let profile = cache_root.dir("pack-timing-cache")?;
    let web = Web::new(&profile)?;
    let ready = env::args().any(|a| a == "--ready");
    let boot = ready || env::args().any(|a| a == "--boot");
    let benchmark = server_pack(env::args())?;
    let modrinth = benchmark.is_some() || env::args().any(|a| a == "--modrinth");
    let play = env::args().any(|a| matches!(a.as_str(), "--join" | "--rejoin"));
    ensure!(
        play || !env::args().any(|a| a == "--check-save"),
        "--check-save requires --join or --rejoin"
    );
    let install = play || boot || env::args().any(|a| a == "--install");
    let client = !env::args().any(|a| a == "--server-only");
    ensure!(!ready || !client, "--ready requires --server-only");
    ensure!(!play || client, "--join requires a client");
    if install {
        let approved = Root::open(&PathBuf::from(env::var("MC_QA_SERVER")?))?;
        ensure!(
            install::eula_accepted(&approved)?,
            "Requires an existing EULA-accepted QA server"
        );
    }
    let server = if modrinth {
        let pin = benchmark.unwrap_or(&ADRENALINE);
        let release = measure("modrinth", |_| {
            let row = web.json(&format!(
                "https://api.modrinth.com/v2/version/{}",
                pin.version
            ))?;
            let version = catalog::Release::parse(&row, "modpack")?;
            ensure!(version.id == pin.version && version.project == pin.project);
            Ok(version)
        })?;
        let pack = measure("server-archive", |j| {
            remote::modrinth(&web, &release, Kind::Server, j)
        })?;
        ensure!(pack.bundle.sha256 == pin.sha256);
        let advice = &pack.bundle.server_advice;
        ensure!(
            !advice.unavailable && advice.player_only.len() == pin.player_only,
            "Server recommendations changed. Recheck the workload before timing."
        );
        pack
    } else {
        let release = measure("github", |_| {
            Github::parse(TFG)?
                .releases(&web, 1)?
                .into_iter()
                .next()
                .context("No release")
        })?;
        ensure!(release.suggested_server().as_deref() == Some(SERVER_ID));
        ensure!(release.matching_client(&[SERVER_ID.into()]).as_deref() == Some(CLIENT_ID));
        ensure!(release.server_choice(CLIENT_ID).is_err());
        let pack = measure("server-archive", |j| {
            release.resolve_server_choice(&web, SERVER_ID, j)
        })?;
        ensure!(
            pack.bundle.sha256
                == "f6cd644d71593695c9d3d8082f8515b4afd19ee52717954b94cfb82f2568dfff"
        );
        pack
    };
    let choices = server.bundle.server_advice.recommended();
    let server_mods = describe(&server, &choices)?;
    if modrinth {
        ensure!(
            server_mods == benchmark.unwrap_or(&ADRENALINE).server_mods,
            "Unexpected server mod count"
        );
    }
    let root = session.dir("Server")?;
    let rt = server
        .bundle
        .runtime
        .clone()
        .context("Expected a runtime")?;
    let port = if ready {
        std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port()
    } else {
        Server::default().port
    };
    let max_ram =
        if boot && (!modrinth || benchmark.is_some()) && !env::args().any(|a| a == "--default-ram")
        {
            8
        } else {
            Server::default().max_ram
        };
    println!("HEAP gib={max_ram}");
    let options = ServerOptions {
        config: Server {
            port,
            network_access: "loopback".into(),
            max_ram,
            ..Default::default()
        },
        runtime: rt.clone(),
        choices,
        accept: install,
        repair: false,
    };
    let plan = measure("server-review", |j| {
        Review::server(&root, &server, options, &web, j)
    })?;
    if install {
        apply(plan, &web, boot, ready.then_some(port))?;
    } else {
        drop(plan);
    }
    let source = server.source.clone();
    drop(server);
    if client {
        let mrpack = !modrinth && env::args().any(|a| a == "--mrpack");
        let client_id = if mrpack { MRPACK_ID } else { CLIENT_ID };
        let choice = source.companion((!modrinth).then_some(client_id))?;
        let paired = measure("pair-client", |j| {
            if install {
                let pack = state::read(&root, Kind::Server)?.context("No server installed")?;
                let inspection = Descriptor::inspect_for(&pack, choice, &web, j)?;
                let mods = &inspection.mods;
                println!(
                    "COMPARISON shared_identical={} differences={}",
                    mods.identical,
                    mods.different.len()
                );
                if mrpack {
                    ensure!(
                        !mods.different.is_empty(),
                        "Missed the version skew in the Modrinth export"
                    );
                    ensure!(!play, "Use the matching MultiMC client for this release");
                } else {
                    ensure!(mods.different.is_empty(), "Unexpected mod mismatch");
                    if !modrinth {
                        ensure!(mods.identical == 222, "Expected all 222 server JARs");
                    }
                }
                Ok(inspection.descriptor)
            } else {
                Ok(Descriptor::inspect(&source, &rt, &[], choice, &web, j)?.0)
            }
        })?;
        // A player on another PC cannot use the host's cached game or
        // archive. Keep the host warm, give that player an empty profile.
        let separate = env::args().any(|a| a == "--separate-player");
        let web = if separate {
            Web::new(&session.dir("Player profile")?)?
        } else {
            web
        };
        let player_start = Instant::now();
        let archive = measure("client-archive", |j| paired.resolve(&web, j))?;
        if mrpack {
            ensure!(
                archive.bundle.sha256
                    == "e769c21a167de6bb3bab41dc841f81d44950dfb5ec2e7b0099b05ffb79ccf0e7"
            );
        } else if !modrinth {
            ensure!(
                archive.bundle.sha256
                    == "8eb624dccbd4da2000f70ab74c85803afd5256070ae54441dd55678e04ddab81"
            );
        }
        let choices = Vec::new();
        let player_mods = describe(&archive, &choices)?;
        let root = session.dir("Client")?;
        let plan = measure("client-review", |j| {
            Review::client(&root, &archive, &paired, &choices, &web, j)
        })?;
        drop(archive);
        if install {
            apply(plan, &web, false, None)?;
            println!(
                "PLAYER ms={} separate={separate}",
                player_start.elapsed().as_millis()
            );
            if play {
                join::play(&session, &paired, player_mods)?;
            }
        } else {
            drop(plan);
        }
    }
    let stop = start.elapsed();
    drop(session);
    sandbox.close()?;
    println!(
        "FINISHED ms={} cleanup_ms={}",
        stop.as_millis(),
        (start.elapsed() - stop).as_millis()
    );
    Ok(())
}

#[test]
fn server_benchmarks_choose_one_pinned_pack() -> Result<()> {
    for (switch, version) in [
        ("--better-mc", "OdTbhRit"),
        ("--cobblemon", "YQpPe5Iu"),
        ("--prominence", "yeYyzK5M"),
    ] {
        let pack = server_pack([switch, "--server-only", "--ready"])?;
        assert_eq!(pack.map(|p| p.version), Some(version));
    }
    assert!(server_pack(["--modrinth", "--install"])?.is_none());
    assert!(server_pack(["--server-only", "--ready"])?.is_none());
    assert!(server_pack(["--prominence", "--cobblemon"]).is_err());
    Ok(())
}
