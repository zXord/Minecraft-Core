//! Legacy servers from the NT-13 upgrade fixtures. Preserve their version
//! labels and launch assets. Always create a fresh, private QA world.
use super::*;
use minecraft_core::{
    profile::{SERVER_CONFIG, Server},
    runtime,
    storage::{read_json, write_json},
};
use std::{env, fs, net::TcpListener, path::Path};

#[test]
#[ignore = "Boots isolated Forge 1.20.1, Paper-labelled 1.21.1 and 24w33a servers with existing accepted QA EULAs"]
fn original_server_folders_launch_without_an_install_or_conversion() -> Result<()> {
    let cases = Root::open(Path::new(&env::var("MC_QA_LEGACY_SERVERS")?))?;
    let forge = Root::open(Path::new(&env::var("MC_QA_LEGACY_FORGE")?))?;
    let broken = Root::open(&cases.child("forge-1.12.2-missing-assets")?)?;
    let server = Server::load(&broken)?;
    assert_eq!(server.version.as_deref(), Some("1.12.2"));
    assert_eq!(
        runtime::server_args(&broken, &server)
            .unwrap_err()
            .to_string(),
        "Forge launch assets are missing. Repair the server before starting it."
    );
    for (donor, mc, family, major) in [
        (forge, "1.20.1", "forge", 17),
        (
            Root::open(&cases.child("paper-label-1.21.1")?)?,
            "1.21.1",
            "paper",
            21,
        ),
        (
            Root::open(&cases.child("snapshot-24w33a")?)?,
            "24w33a",
            "vanilla",
            21,
        ),
    ] {
        let temp = tempfile::tempdir()?;
        let base = Root::open(temp.path())?;
        let root = base.dir("Legacy Server")?;
        let legacy: serde_json::Value = read_json(&donor.child(SERVER_CONFIG)?)?;
        assert_eq!(legacy["version"], mc);
        assert_eq!(legacy["loader"], family);
        assert!(install::eula_accepted(&donor)?);
        for name in ["eula.txt", "server.jar"] {
            fs::copy(donor.child(name)?, root.child(name)?)?;
        }
        game::copy_dir(&donor, &root, &format!("java/java-{major}"))?;
        if family == "forge" {
            game::copy_dir(&donor, &root, "libraries")?;
            fs::copy(
                donor.child("user_jvm_args.txt")?,
                root.child("user_jvm_args.txt")?,
            )?;
        }
        let socket = TcpListener::bind("127.0.0.1:0")?;
        let port = socket.local_addr()?.port();
        let management = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let file = root.child(SERVER_CONFIG)?;
        let mut settings =
            serde_json::json!({"port":port,"managementPort":management,"networkAccess":"loopback"});
        for key in [
            "version",
            "loader",
            "loaderVersion",
            "javaVersion",
            "javaComponent",
            "maxRam",
        ] {
            if let Some(value) = legacy.get(key) {
                settings[key] = value.clone();
            }
        }
        write_json(&file, &settings)?;
        let before = fs::read(&file)?;
        fs::write(
            root.child("server.properties")?,
            format!(
                "server-ip=127.0.0.1\nserver-port={port}\nonline-mode=true\nview-distance=3\nsimulation-distance=3\nlevel-type=minecraft\\:flat\ngenerate-structures=false\n"
            ),
        )?;
        let loaded = Server::load(&root)?;
        assert_eq!(loaded.loader_name(), family);
        assert_eq!(install::server_java(&root, mc)?, major);
        let args = runtime::server_args(&root, &loaded)?;
        if family == "forge" {
            assert_eq!(
                args,
                [
                    "@user_jvm_args.txt",
                    "-Xmx4G",
                    "-Xms1G",
                    "@libraries/net/minecraftforge/forge/1.20.1-47.4.13/win_args.txt",
                    "nogui"
                ]
            );
        } else {
            assert!(args.ends_with(&["-jar".into(), "server.jar".into(), "nogui".into()]));
        }
        let item = Instance::new(Kind::Server, "Legacy", root.path())?;
        let hub = Hub::new(&base.dir("profile")?, std::slice::from_ref(&item))?;
        let _shutdown = Shutdown(hub.clone());
        drop(socket);
        let start = Instant::now();
        let server = hub.start_server(&item.id, &Job::default())?;
        wait_for(&server, 180, |p| p.state() == State::Running).inspect_err(|_| {
            for line in server.snapshot().lines.iter().take(75) {
                eprintln!("{line}");
            }
        })?;
        eprintln!(
            "Legacy {family} {mc} ready in {:.2?} with Java {major}",
            start.elapsed()
        );
        server.command("list")?;
        server.stop()?;
        wait_for(&server, 90, |p| !p.active())?;
        assert_eq!(server.snapshot().exit, Some(0));
        assert_eq!(fs::read(file)?, before);
        assert!(!root.child(install::RECORD)?.try_exists()?);
    }
    Ok(())
}
