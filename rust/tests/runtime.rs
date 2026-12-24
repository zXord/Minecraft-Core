use anyhow::Result;
use minecraft_core::{
    auth::{protect, unprotect},
    job::Job,
    net::{Artifact, provider_url},
    profile::Server,
    runtime::{java_for, maven, server_args},
    storage::Root,
};
use std::fs;
use tempfile::tempdir;

#[test]
fn invalid_and_interrupted_downloads_cannot_replace_a_working_file() -> Result<()> {
    let tmp = tempdir()?;
    let dest = tmp.path().join("artifact.jar");
    fs::write(&dest, b"keep")?;
    let file = Artifact {
        size: Some(3),
        sha1: Some("a9993e364706816aba3e25717850c26c9cd0d89d".into()),
        sha256: Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()),
        ..Default::default()
    };
    for bad in [&b"abd"[..], b"ab", b"abcdef"] {
        assert!(file.store(bad, &dest, &Job::default()).is_err());
        assert_eq!(fs::read(&dest)?, b"keep");
    }
    let job = Job::default();
    job.cancel();
    assert!(file.store(&b"abc"[..], &dest, &job).is_err());
    assert_eq!(fs::read(&dest)?, b"keep");
    file.store(&b"abc"[..], &dest, &Job::default())?;
    assert_eq!(fs::read(&dest)?, b"abc");
    assert!(file.matches(&dest)?);
    fs::write(&dest, b"def")?;
    assert!(!file.matches(&dest)?);
    Ok(())
}

#[test]
fn untrusted_provider_metadata_cannot_target_another_origin() {
    for s in [
        "http://cdn.modrinth.com/abc",
        "https://127.0.0.1/",
        "https://cdn.modrinth.com.evil.example/a",
        "https://user@github.com/",
        "https://github.com:8443/",
        "file:///c:/foo",
    ] {
        assert!(provider_url(s).is_err(), "{s}");
    }
    assert!(provider_url("https://piston-data.mojang.com/v1/objects/example/server.jar").is_ok());
    assert!(provider_url("https://cdn.modrinth.com/data/file.mrpack").is_ok());
}

#[cfg(windows)]
#[test]
fn native_secrets_round_trip_and_unrelated_credentials_are_never_treated_as_plaintext() -> Result<()>
{
    let a = protect("sample-secret")?;
    assert!(!a.contains("sample-secret"));
    assert_eq!(unprotect(&a)?, "sample-secret");
    assert!(unprotect("enc:old-electron-secret").is_err());
    assert!(unprotect("not-encrypted").is_err());
    Ok(())
}

#[test]
fn java_release_boundaries_and_maven_classifiers_are_resolved_without_shell_expansion() -> Result<()>
{
    for (mc, major) in [
        ("1.12.2", 8),
        ("1.17.1", 16),
        ("1.18", 17),
        ("1.20.4", 17),
        ("1.20.5", 21),
        ("1.21.1", 21),
        ("26.1", 25),
    ] {
        assert_eq!(java_for(mc), major, "{mc}");
    }
    assert_eq!(
        maven("org.example:thing:1.1:windows@zip")?,
        "org/example/thing/1.1/thing-1.1-windows.zip"
    );
    assert_eq!(
        maven("net.fabricmc:fabric-loader:0.16.12")?,
        "net/fabricmc/fabric-loader/0.16.12/fabric-loader-0.16.12.jar"
    );
    for bad in [
        "x:../a:b",
        "a:b",
        "foo:bar:1@../a",
        "foo:x:",
        "foo..test:x:v",
    ] {
        assert!(maven(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn server_launcher_honors_explicit_loader_and_never_runs_pack_scripts() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    fs::write(root.child("start.bat")?, b"do not execute")?;
    let mut server = Server {
        version: Some("1.21.1".into()),
        max_ram: 6,
        ..Default::default()
    };
    assert!(server_args(&root, &server).is_err());
    fs::write(root.child("server.jar")?, b"vanilla")?;
    let vanilla = server_args(&root, &server)?;
    assert!(vanilla.contains(&"-Xmx6G".to_string()));
    assert!(vanilla.ends_with(&["-jar".into(), "server.jar".into(), "nogui".into()]));
    server.loader = Some("fabric".into());
    assert!(server_args(&root, &server).is_err());
    fs::write(root.child("fabric-server-launch.jar")?, b"fabric")?;
    assert!(server_args(&root, &server)?.contains(&"fabric-server-launch.jar".into()));
    server.loader = Some("neoforge".into());
    server.loader_version = Some("21.1.15".into());
    root.dir("libraries/net/neoforged/neoforge/21.1.15")?;
    fs::write(
        root.child("libraries/net/neoforged/neoforge/21.1.15/win_args.txt")?,
        b"--launchTarget neoforgeserver",
    )?;
    let args = server_args(&root, &server)?;
    assert!(
        args.iter()
            .any(|v| v == "@libraries/net/neoforged/neoforge/21.1.15/win_args.txt")
    );
    assert!(
        !args
            .iter()
            .any(|v| v.contains("server.jar") || v.contains(".bat"))
    );
    Ok(())
}

#[test]
fn dashboard_memory_limits_follow_player_jvm_options_for_both_forge_loaders() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let user = root.child("user_jvm_args.txt")?;
    fs::write(&user, b"-Xmx16G\r\n")?;
    for (family, version, folder) in [
        (
            "forge",
            "47.4.13",
            "net/minecraftforge/forge/1.20.1-47.4.13",
        ),
        ("neoforge", "20.4.237", "net/neoforged/neoforge/20.4.237"),
    ] {
        let mc = if family == "forge" {
            "1.20.1"
        } else {
            "1.20.4"
        };
        let mut server = Server {
            max_ram: 3,
            ..Server::default()
        };
        minecraft_core::runtime::Runtime::new(mc, family, version)?.server_config(&mut server);
        let folder = format!("libraries/{folder}");
        fs::write(
            root.dir(&folder)?.child("win_args.txt")?,
            b"--launchTarget server",
        )?;
        assert_eq!(
            server_args(&root, &server)?,
            [
                "@user_jvm_args.txt",
                "-Xmx3G",
                "-Xms1G",
                &format!("@{folder}/win_args.txt"),
                "nogui"
            ]
        );
        assert_eq!(fs::read(&user)?, b"-Xmx16G\r\n");
    }
    Ok(())
}

#[test]
fn legacy_forge_missing_assets_keeps_the_repair_message() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut server = Server::default();
    minecraft_core::runtime::Runtime::new("1.12.2", "forge", "14.23.5.2860")?
        .server_config(&mut server);
    fs::write(root.child("server.jar")?, b"vanilla")?;
    assert_eq!(
        server_args(&root, &server).unwrap_err().to_string(),
        "Forge launch assets are missing. Repair the server before starting it."
    );
    Ok(())
}

#[test]
fn versioned_server_jars_follow_legacy_selection_and_skip_installers() -> Result<()> {
    let tmp = tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut server = Server {
        version: Some("1.21.1".into()),
        ..Server::default()
    };
    for file in [
        "a-server-installer.jar",
        "fabric-server-launch.jar",
        "forge-server.jar",
        "quilt-server-launch.jar",
        "unrelated.jar",
    ] {
        fs::write(root.child(file)?, b"other")?;
    }
    assert!(server_args(&root, &server).is_err());
    fs::write(root.child("Minecraft_Server.1.21.1.jar")?, b"server")?;
    for label in ["vanilla", "paper"] {
        server.loader = Some(label.into());
        assert!(
            server_args(&root, &server)?
                .ends_with(&["Minecraft_Server.1.21.1.jar".into(), "nogui".into()])
        );
    }
    fs::write(root.child("server.jar")?, b"primary")?;
    assert!(server_args(&root, &server)?.ends_with(&["server.jar".into(), "nogui".into()]));
    Ok(())
}
