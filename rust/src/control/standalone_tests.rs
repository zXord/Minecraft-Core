use super::*;
use serde_json::json;

#[test]
fn standalone_is_explicit_and_still_requires_a_verified_account() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let game = root.dir("game")?;
    let profile = root.dir("profile")?;
    let mut item = Instance::new(Kind::Client, "Mindplex", game.path())?;
    let mut cfg = Client {
        standalone_runtime: Some(Runtime::new("1.21.1", "vanilla", "")?),
        auto_connect: false,
        ..Default::default()
    };
    cfg.save(&game)?;
    let job = Job::default();
    let linked = Hub::new(&profile, std::slice::from_ref(&item))?;
    assert!(
        linked
            .start_standalone(&item.id, &cfg, &job)
            .err()
            .unwrap()
            .to_string()
            .contains("invite")
    );
    item.extra.insert("clientMode".into(), json!("standalone"));
    let hub = Hub::new(&profile, std::slice::from_ref(&item))?;
    assert!(
        hub.start_standalone(&item.id, &cfg, &job)
            .err()
            .unwrap()
            .to_string()
            .contains("Sign in with Microsoft")
    );
    assert!(!game.child("versions")?.exists());
    assert!(!game.child("servers.dat")?.exists());
    let previous = cfg.clone();
    cfg.extra.insert("serverIp".into(), json!("127.0.0.1"));
    cfg.save(&game)?;
    assert!(previous.local_runtime(&item).is_err());
    assert!(cfg.local_runtime(&item).is_err());
    Ok(())
}

#[test]
fn standalone_launch_leaves_multiplayer_list_and_choice_to_the_player() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let file = root.child("servers.dat")?;
    std::fs::write(&file, b"player-owned list")?;
    std::fs::write(root.dir("versions/1.21.1")?.child("1.21.1.jar")?, b"jar")?;
    let version = json!({
        "id":"1.21.1", "mainClass":"net.minecraft.client.main.Main", "libraries":[],
        "arguments":{"game":["--username","${auth_player_name}","--gameDir","${game_directory}",
            {"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}],
             "value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]}]}
    });
    let args = Client::default().game_args(
        &root,
        &version,
        &crate::auth::test_account(),
        None,
        &Job::default(),
    )?;
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--gameDir" && pair[1] == root.path().to_string_lossy())
    );
    assert!(
        !args
            .iter()
            .any(|a| a.starts_with("--quickPlay") || a == "--server" || a == "--port")
    );
    for flag in [
        "--server",
        "--server=example.test",
        "--quickPlayMultiplayer",
        "--quickPlaySingleplayer",
        "--quickPlayRealms",
    ] {
        let mut forced = version.clone();
        forced["arguments"]["game"] =
            json!(["--username", "${auth_player_name}", flag, "example.test"]);
        assert!(
            Client::default()
                .game_args(
                    &root,
                    &forced,
                    &crate::auth::test_account(),
                    None,
                    &Job::default()
                )
                .is_err(),
            "{flag} should never bypass the Minecraft menu"
        );
    }
    assert_eq!(std::fs::read(file)?, b"player-owned list");
    Ok(())
}
