use super::*;

#[test]
fn a_failed_panel_start_does_not_enable_a_listener_on_next_launch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let game = Instance::new(Kind::Server, "Test", root.dir("game")?.path())?;
    let blocked = std::net::TcpListener::bind("127.0.0.1:0")?;
    Profile::open(root.path())?.edit(|data| data.register(game))?;
    let mut app = Desktop::open(root.path(), &Context::default())?;
    app.open_settings();
    app.preferences.panel.username = "qa".into();
    app.preferences.password = uuid::Uuid::new_v4().to_string();
    app.preferences.panel.port = blocked.local_addr()?.port();
    app.preferences.panel.auto_start = true;
    app.settings.minimize_to_tray = true;
    assert!(
        app.start_browser_panel().is_err(),
        "The port was already occupied"
    );
    assert!(app.panel.is_none());
    assert!(!Config::load(app.settings())?.enabled);
    assert!(
        !app.settings().minimize_to_tray,
        "A panel start was treated as Save Settings"
    );
    drop(blocked);
    app.start_panel_on_launch();
    assert!(app.panel.is_none());
    Ok(())
}

#[test]
fn saving_appearance_keeps_unrelated_changes_and_does_not_configure_a_panel() -> Result<()> {
    use scene::sky::Mode;
    let dir = tempfile::tempdir()?;
    let mut app = Desktop::open(dir.path(), &Context::default())?;
    app.open_settings();
    assert!(!app.settings_changed());
    Mode::Night.save(&mut app.settings);
    assert!(app.settings_changed());
    Mode::Local.save(&mut app.settings);
    assert!(!app.settings_changed());
    Mode::Day.save(&mut app.settings);
    app.profile.edit(|p| {
        p.settings.extra.insert("backgroundChange".into(), 9.into());
        Ok(())
    })?;
    app.save_settings()?;
    drop(app);
    let reloaded = Profile::open(dir.path())?.data.settings;
    assert_eq!(Mode::read(&reloaded), Mode::Day);
    assert_eq!(reloaded.extra["backgroundChange"], 9);
    assert!(!reloaded.extra.contains_key("browserPanel"));
    Ok(())
}

#[test]
fn no_remaining_visible_server_does_not_block_saving_unrelated_desktop_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut panel = Config {
        enabled: true,
        auto_start: true,
        username: "test".into(),
        ..Default::default()
    };
    panel.set_password(&uuid::Uuid::new_v4().to_string())?;
    Profile::open(dir.path())?.edit(|data| panel.save(&mut data.settings))?;
    let mut app = Desktop::open(dir.path(), &Context::default())?;
    app.open_settings();
    app.settings.minimize_to_tray = true;
    app.save_settings()?;
    assert!(app.panel.is_none());
    assert!(!Config::load(app.settings())?.enabled);
    assert!(app.settings().minimize_to_tray);
    Ok(())
}
