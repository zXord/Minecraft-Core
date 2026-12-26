#![cfg(windows)]
use anyhow::Result;
use minecraft_core::{
    backup,
    control::Hub,
    panel::{Config, Panel},
    profile::{Instance, Kind, Server, Settings},
    properties::Properties,
    storage::Root,
};
use serde_json::{Value, json};
use std::{fs, net::TcpListener};

#[path = "fixtures/pack.rs"]
mod pack;

const USER: &str = "Operator";
const PASSWORD: &str = "Fixture only, not a real account";
fn port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

#[test]
fn browser_panel_requires_configured_credentials_and_visible_servers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let hub = Hub::new(&profile, &[])?;
    let mut cfg = Config {
        port: port()?,
        enabled: true,
        ..Default::default()
    };
    assert!(Panel::start(&hub, &cfg).is_err());
    cfg.username = USER.into();
    cfg.set_password(PASSWORD)?;
    let mut settings = Settings::default();
    cfg.save(&mut settings)?;
    assert!(!serde_json::to_string(&settings)?.contains(PASSWORD));
    let mut cfg = Config::load(&settings)?;
    assert!(Panel::start(&hub, &cfg).is_err());
    let item = Instance::new(Kind::Server, "Demo", root.dir("demo")?.path())?;
    hub.update(std::slice::from_ref(&item));
    cfg.instance_visibility.insert(item.id.clone(), false);
    assert!(Panel::start(&hub, &cfg).is_err());
    cfg.instance_visibility.clear();
    let panel = Panel::start(&hub, &cfg)?;
    assert!(panel.address().ip().is_loopback());
    assert_eq!(panel.address().port(), cfg.port);
    let web = panel.pinned_client()?;
    let url = format!("https://{}/api/instances", panel.address());
    let first = web.get(&url).send()?;
    assert_eq!(first.status(), 401);
    assert!(first.headers().contains_key("www-authenticate"));
    assert_eq!(
        web.get(&url)
            .basic_auth(USER, Some("wrong"))
            .send()?
            .status(),
        401
    );
    let list: Vec<Value> = web
        .get(&url)
        .basic_auth(USER, Some(PASSWORD))
        .send()?
        .error_for_status()?
        .json()?;
    assert_eq!(list[0]["name"], item.name);
    drop(panel);
    assert!(web.get(&url).send().is_err());
    Ok(())
}

#[test]
fn managed_panel_opens_the_pack_before_the_file_library() -> Result<()> {
    use minecraft_core::{job::Job, packs::plan::Decisions};
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    pack::fixture(&game)?;
    let archive = root.child("source.mrpack")?;
    pack::create(&archive, "v1", &[("mods/abc.jar", "abc")])?;
    let item = Instance::new(Kind::Server, "Pine Valley", game.path())?;
    let hub = Hub::new(&profile, std::slice::from_ref(&item))?;
    pack::review(&game, &archive, &hub.web)?.apply(
        &hub.web,
        &Decisions::new(),
        false,
        &Job::default(),
    )?;
    let mut cfg = Config {
        port: port()?,
        enabled: true,
        username: USER.into(),
        ..Default::default()
    };
    cfg.set_password(PASSWORD)?;
    let panel = Panel::start(&hub, &cfg)?;
    let client = panel.pinned_client()?;
    let page = |tab: &str| -> Result<_> {
        Ok(client
            .get(format!(
                "https://{}/ui?instanceId={}&tab={tab}",
                panel.address(),
                item.id
            ))
            .basic_auth(USER, Some(PASSWORD))
            .send()?
            .error_for_status()?
            .text()?)
    };
    let home = page("dashboard")?;
    assert!(home.contains("tab=modpack'><i class='icon box'></i>Content</a>"));
    let pack = page("modpack")?;
    for label in [
        "Example Pack",
        "v1",
        "managed files",
        "Pack history",
        ">Mods</a>",
    ] {
        assert!(pack.contains(label), "Missing {label}");
    }
    let files = page("mods")?;
    assert!(
        files.contains("abc.jar")
            && files.contains(">Modpack</a>")
            && files.contains(">Find Mods</a>")
    );
    assert!(!files.contains("mods/delete-selected") && !files.contains("mods/move-file"));
    Ok(())
}

#[test]
fn visible_instance_only_browser_actions_are_pinned_and_require_proof_of_origin() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: port()?,
        ..Default::default()
    }
    .save(&game)?;
    fs::write(
        game.child("server.properties")?,
        b"online-mode=false\nmotd=<script>alert(2)</script>\nrcon.password=never_display\n",
    )?;
    fs::write(game.dir("world")?.child("level.dat")?, b"backup")?;
    let mut item = Instance::new(Kind::Server, "Visible", game.path())?;
    item.extra
        .insert("sessionToken".into(), json!("never_display"));
    let hidden = Instance::new(Kind::Server, "Hidden", root.dir("hidden")?.path())?;
    let client = Instance::new(Kind::Client, "Client", root.dir("client")?.path())?;
    let hub = Hub::new(&profile, &[item.clone(), hidden.clone(), client.clone()])?;
    let mut cfg = Config {
        port: port()?,
        enabled: true,
        username: USER.into(),
        ..Default::default()
    };
    cfg.set_password(PASSWORD)?;
    cfg.instance_visibility.insert(hidden.id.clone(), false);
    let panel = Panel::start(&hub, &cfg)?;
    let web = panel.pinned_client()?;
    let url = format!("https://{}", panel.address());
    let get = |path: &str| {
        web.get(format!("{url}{path}"))
            .basic_auth(USER, Some(PASSWORD))
    };
    let post = |path: &str| {
        web.post(format!("{url}{path}"))
            .basic_auth(USER, Some(PASSWORD))
    };
    let home = get("/").send()?.error_for_status()?;
    assert!(home.headers().contains_key("content-security-policy"));
    assert_eq!(home.headers()["referrer-policy"], "same-origin");
    assert_eq!(home.headers()["x-frame-options"], "DENY");
    assert!(
        home.headers()["content-security-policy"]
            .to_str()?
            .contains("frame-ancestors 'none'")
    );
    for image in ["/ui/art/alpenglow.png", "/ui/art/lucide.png"] {
        assert_eq!(web.get(format!("{url}{image}")).send()?.status(), 401);
        let response = get(image).send()?.error_for_status()?;
        assert_eq!(response.headers()["content-type"], "image/png");
        assert!(!response.headers().contains_key("x-minecraft-core-csrf"));
        assert!(
            response.headers()["cache-control"]
                .to_str()?
                .starts_with("private,")
        );
        assert!(response.bytes()?.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
    assert_eq!(home.headers()["cache-control"], "no-store");
    let power = format!("/ui/game?instanceId={}", item.id);
    let response = get(&power).send()?.error_for_status()?;
    assert_eq!(response.headers()["x-frame-options"], "SAMEORIGIN");
    let card = response.text()?;
    assert!(
        card.contains("Minecraft Server")
            && card.contains("value='server/start'")
            && card.contains("<base target=_top>")
    );
    assert!(!card.contains("http-equiv=refresh") && !card.contains("never_display"));
    assert_eq!(
        get(&format!("/ui/game?instanceId={}", hidden.id))
            .send()?
            .status(),
        404
    );
    let frame = format!("/ui/live?instanceId={}", item.id);
    let live = get(&frame).send()?.error_for_status()?;
    assert_eq!(live.headers()["x-frame-options"], "SAMEORIGIN");
    assert!(
        live.headers()["content-security-policy"]
            .to_str()?
            .contains("frame-ancestors 'self'")
    );
    assert!(
        live.headers()["content-security-policy"]
            .to_str()?
            .contains("form-action 'none'")
    );
    assert!(!live.headers().contains_key("x-minecraft-core-csrf"));
    let live = live.text()?;
    assert!(live.contains("No console output yet."));
    // Stopped servers must not refresh an empty log or show vacant meters.
    for label in [
        "Java memory",
        "Heap limit",
        "Uptime",
        "Players online",
        "http-equiv=refresh",
    ] {
        assert!(!live.contains(label), "{label}");
    }
    for label in ["<form", "<script", "never_display", "Hidden"] {
        assert!(!live.contains(label));
    }
    assert_eq!(
        get(&frame)
            .header("sec-fetch-site", "cross-site")
            .send()?
            .status(),
        403
    );
    assert_eq!(
        get(&format!("/ui/live?instanceId={}", hidden.id))
            .send()?
            .status(),
        404
    );
    let token = home.headers()["x-minecraft-core-csrf"]
        .to_str()?
        .to_string();
    let html = home.text()?;
    assert!(html.contains(&format!("src='{frame}'")));
    assert!(
        html.contains("Visible") && !html.contains("Hidden") && !html.contains("never_display")
    );
    assert!(
        html.contains("Server Dashboard")
            && html.contains("Invite sharing")
            && html.contains("app-settings")
            && html.contains(">Content</a>")
            && !html.contains(">Modpack</a>")
            && !html.contains("placeholder='Enter server command'")
            && !html.contains(">Force stop</button>")
    );
    for (tab, labels) in [
        (
            "players",
            &[
                "Whitelist",
                "Operators",
                "Banned Players",
                "IP Bans",
                "Username",
                "IP address",
            ][..],
        ),
        (
            "backups",
            &[
                "Backup Automation",
                "Only after player activity",
                "Back up now",
                "Retention Policies",
                "No backups yet",
            ],
        ),
        (
            "mods",
            &[
                "No mods installed",
                "Find Mods on Modrinth",
                "Shaders",
                "Resource Packs",
            ],
        ),
        ("modpack", &["Content", "Modpack", "No managed modpack"]),
        (
            "logs",
            &["Server log", "No console output yet.", "Back to console"],
        ),
        ("app-settings", &["App Settings", "Minimize to tray"]),
    ] {
        let page = get(&format!("/ui?instanceId={}&tab={tab}", item.id))
            .send()?
            .error_for_status()?
            .text()?;
        assert!(
            !page.contains("<script")
                && !page.contains("never_display")
                && !page.contains("Hidden")
        );
        if tab == "mods" {
            assert!(
                !page.contains("Fill Empty")
                    && !page.contains("Check for updates")
                    && !page.contains("Check compatibility")
                    && !page.contains("Filter installed")
                    && !page.contains(">Modpack</a>"),
                "Hide suggestions if there is nothing to assign"
            );
        }
        if tab == "modpack" {
            assert!(!page.contains(">Versions</a>") && !page.contains("Pack history"));
        }
        for label in labels {
            assert!(page.contains(label), "Missing {label} in {tab}");
        }
    }
    let history = game
        .dir(".minecraft-core-state")?
        .child("rust-history.json")?;
    fs::write(
        &history,
        br#"[{"action":"Detach","title":"Unlinked pack","outcome":"completed"}]"#,
    )?;
    let packs = |tab: &str| -> Result<_> {
        Ok(get(&format!("/ui?instanceId={}&tab={tab}", item.id))
            .send()?
            .error_for_status()?
            .text()?)
    };
    assert!(packs("mods")?.contains(">Modpack</a>"));
    let history_page = packs("modpack")?;
    assert!(history_page.contains("Unlinked pack") && history_page.contains("Pack history"));
    fs::remove_file(history)?;
    for kind in ["both", "resourcepacks", "shaders"] {
        let find=get(&format!("/ui?instanceId={}&tab=mods&contentType={kind}&find=true&sort=updated&side=client&hide=true&mc=all",item.id)).send()?.error_for_status()?.text()?;
        for label in [
            "Search Modrinth",
            "value='updated' selected",
            "value='all' selected>All Versions",
            "1.21.1 (Current)",
            "Hide installed",
            "name='hide' value=true checked",
            "Apply Filters",
        ] {
            assert!(find.contains(label), "Missing {label} in {kind}");
        }
        assert_eq!(find.contains("Mod Loader"), kind == "both");
        assert_eq!(
            find.contains("value='client' selected>Client-side"),
            kind == "both"
        );
        assert!(!find.contains("<script"));
    }
    let form = get(&format!("/ui?instanceId={}&tab=settings", item.id))
        .send()?
        .error_for_status()?
        .text()?;
    assert!(!form.contains("<script>") && !form.contains("never_display"));
    assert!(!form.contains("name='property.online-mode'"));
    assert!(form.contains("Enable Online Mode in Core Launcher"));
    let list = get("/api/instances").send()?.text()?;
    assert!(!list.contains("Hidden") && !list.contains("never_display"));
    assert_eq!(serde_json::from_str::<Vec<Value>>(&list)?.len(), 1);
    for id in [&hidden.id, &client.id] {
        assert_eq!(
            get(&format!("/api/instances/{id}/info")).send()?.status(),
            404
        );
    }
    let path = "/api/server-properties/write";
    let body = json!({"serverPath":game.path(),"properties":{"motd":"Saved by panel"}});
    assert_eq!(post(path).json(&body).send()?.status(), 403);
    assert_eq!(
        post(path)
            .header("x-minecraft-core-csrf", &token)
            .header("Origin", "https://other.invalid")
            .json(&body)
            .send()?
            .status(),
        403
    );
    let write = |path: &str| {
        post(path)
            .header("x-minecraft-core-csrf", &token)
            .header("Origin", &url)
    };
    assert!(form.contains("Allow downloads from this server"));
    let sharing = |allow: bool, revision: u64| {
        write("/api/settings")
        .json(&json!({"instanceId":item.id,"allowServerDownloads":allow, "contentRevision":revision}))
        .send()
    };
    let current = Server::load(&game)?.content_revision;
    sharing(false, current)?.error_for_status()?;
    let settings = get(&format!("/api/settings?instanceId={}", item.id))
        .send()?
        .error_for_status()?
        .json::<Value>()?;
    assert_eq!(settings["settings"]["allowServerDownloads"], false);
    assert!(!sharing(true, current)?.status().is_success());
    let saved: Value = minecraft_core::storage::read_json(&game.child(".minecraft-core.json")?)?;
    assert_eq!(saved["allowServerDownloads"], false);
    let jars = game.dir("client/mods")?;
    let local_jar = jars.child("private.jar")?;
    fs::write(&local_jar, b"private")?;
    let view = get(&format!("/ui?instanceId={}&tab=mods", item.id))
        .send()?
        .error_for_status()?
        .text()?;
    assert!(
        view.contains("1 shared file has no Modrinth match") && view.contains("settings#downloads")
    );
    fs::remove_file(local_jar)?;
    sharing(true, Server::load(&game)?.content_revision)?.error_for_status()?;
    for (category, dir) in [
        ("shaders", "shaderpacks"),
        ("resourcepacks", "resourcepacks"),
    ] {
        let zip = game.dir(&format!("client/{dir}"))?.child("sky.zip")?;
        fs::write(&zip, b"sky")?;
        let page = || -> Result<String> {
            Ok(get(&format!(
                "/ui?instanceId={}&tab=mods&contentType={category}",
                item.id
            ))
            .send()?
            .error_for_status()?
            .text()?)
        };
        let set = |required: bool| -> Result<()> {
            write("/api/mods/categories")
                .json(&json!({
                    "instanceId":item.id,"fileName":"sky.zip","contentType":category,
                    "sha256":minecraft_core::storage::sha256(&zip)?,"enabled":true,
                    "contentRevision":Server::load(&game)?.content_revision,"required":required
                }))
                .send()?
                .error_for_status()?;
            Ok(())
        };
        assert!(page()?.contains("name='required' value=true>Required"));
        set(true)?;
        assert!(page()?.contains("name='required' value=true checked>Required"));
        set(false)?;
        assert!(page()?.contains("name='required' value=true>Required"));
        fs::remove_file(zip)?;
    }
    for active in [false, true] {
        write("/api/backups/automation")
            .json(&json!({"instanceId":item.id, "onlyAfterPlay":active}))
            .send()?
            .error_for_status()?;
        let clock = get("/api/backups/automation")
            .send()?
            .error_for_status()?
            .json::<Value>()?;
        assert_eq!(clock["settings"]["onlyAfterPlay"], active);
        assert_eq!(
            minecraft_core::schedule::Schedule::read(&Server::load(&game)?)?.only_after_play,
            active
        );
    }
    let policy = json!({"sizeRetentionEnabled":false,"maxSizeValue":7,"maxSizeUnit":"TB",
        "ageRetentionEnabled":true,"maxAgeValue":3,"maxAgeUnit":"weeks",
        "countRetentionEnabled":true,"maxCountValue":4});
    let reply = write("/api/backups/retention")
        .json(&json!({"instanceId":item.id,"settings":policy}))
        .send()?
        .error_for_status()?
        .json::<Value>()?;
    assert_eq!(reply["settings"], policy);
    let restored = get("/api/backups/retention")
        .send()?
        .error_for_status()?
        .json::<Value>()?;
    assert_eq!(restored["settings"], policy);
    let policy_on_disk = minecraft_core::schedule::Schedule::read(&Server::load(&game)?)?.policy();
    assert_eq!(policy_on_disk.max_age, Some(21 * 86_400_000));
    assert_eq!(policy_on_disk.max_size, None);
    assert_eq!(policy_on_disk.max_count, Some(4));
    let hidden_request = json!({"serverPath":hidden.path,"name":"backup.zip"});
    assert_eq!(
        write("/api/backups/delete")
            .json(&hidden_request)
            .send()?
            .status(),
        404
    );
    let disabled = json!({"serverPath":game.path(),"properties":{"online-mode":false}});
    assert!(
        write(path)
            .json(&disabled)
            .send()?
            .status()
            .is_client_error()
    );
    write(path).json(&body).send()?.error_for_status()?;
    let saved = Properties::load(&game)?;
    assert_eq!(saved.get("online-mode"), Some("false"));
    assert_eq!(saved.get("motd"), Some("Saved by panel"));
    assert_eq!(saved.get("rcon.password"), Some("never_display"));
    let page = write("/control")
        .form(&[
            ("instanceId", item.id.as_str()),
            ("csrf", token.as_str()),
            ("action", "backups/run-now"),
            ("type", "world"),
        ])
        .send()?;
    assert!(page.status().is_success() || page.status().is_redirection());
    assert_eq!(backup::list(&game)?.len(), 1);
    let second = backup::create(&game, backup::Scope::World, "manual", &Default::default())?;
    let page = get(&format!(
        "/ui?instanceId={}&tab=backups&select=all",
        item.id
    ))
    .send()?
    .error_for_status()?
    .text()?;
    assert!(
        page.contains("Delete selected")
            && page.contains("name='pick.0'")
            && page.contains("name='pick.1'")
    );
    let first = page
        .split_once("name='pick.0' value='")
        .unwrap()
        .1
        .split_once('\'')
        .unwrap()
        .0;
    let last = page
        .split_once("name='pick.1' value='")
        .unwrap()
        .1
        .split_once('\'')
        .unwrap()
        .0;
    let bulk = |confirm: &str| {
        write("/control")
            .form(&[
                ("instanceId", item.id.as_str()),
                ("csrf", token.as_str()),
                ("tab", "backups"),
                ("action", "backups/delete-selected"),
                ("pick.0", first),
                ("pick.1", last),
                ("confirm", confirm),
            ])
            .send()
    };
    let question = bulk("no")?.error_for_status()?.text()?;
    assert!(question.contains(&second.name));
    assert_eq!(backup::list(&game)?.len(), 2);
    backup::rename(&game, &second.name, "renamed")?;
    assert_eq!(bulk("yes")?.status(), 400);
    assert_eq!(backup::list(&game)?.len(), 2);
    write("/api/players/add")
        .json(&json!({"instanceId":item.id,"listName":"whitelist","entry":{"name":"LocalPlayer"}}))
        .send()?
        .error_for_status()?;
    assert!(fs::read_to_string(game.child("whitelist.json")?)?.contains("LocalPlayer"));
    fs::write(
        game.child("banned-ips.json")?,
        br#"[{"ip":"192.0.2.41","playerName":"QAPlayer"}]"#,
    )?;
    let latest = get(&format!("/api/players/last-banned?instanceId={}", item.id))
        .send()?
        .error_for_status()?
        .json::<Value>()?;
    assert_eq!(latest["lastBannedPlayer"], "QAPlayer");
    let content = get(&format!("/ui?instanceId={}&tab=players", item.id))
        .send()?
        .error_for_status()?
        .text()?;
    assert!(content.contains("Player: QAPlayer"));
    write("/api/management/start")
        .json(&json!({"instanceId":item.id}))
        .send()?
        .error_for_status()?;
    assert!(hub.hosting(&item.id));
    write("/api/management/stop")
        .json(&json!({"instanceId":item.id}))
        .send()?
        .error_for_status()?;
    assert!(!hub.hosting(&item.id));
    fs::write(game.dir("mods")?.child("x.jar")?, b"test")?;
    let summary = get(&format!("/ui?instanceId={}&tab=mods&check=true", item.id))
        .send()?
        .error_for_status()?
        .text()?;
    assert!(
        summary.contains("Compatibility Check Results")
            && summary.contains("<strong>1</strong> mods checked")
            && summary.contains("All checked mods are compatible")
    );
    let stale = write("/control")
        .form(&[
            ("instanceId", item.id.as_str()),
            ("csrf", token.as_str()),
            ("tab", "mods"),
            ("action", "mods/dependencies"),
            ("review", "stale"),
            ("group", "all"),
        ])
        .send()?;
    assert_eq!(stale.status(), 400);
    assert!(stale.text()?.contains("Check compatibility again"));
    assert!(game.child("mods/x.jar")?.is_file());
    let compatible = |loader: &str| {
        write("/api/mods/check-compatibility").json(&json!({"serverPath":game.path(),"mcVersion":"1.21.1","loader":loader,"loaderVersion":"0.16.5"})).send()?.error_for_status()?.json::<Vec<Value>>()
    };
    let review = compatible("fabric")?;
    assert_eq!(review[0]["manual"], true);
    assert_eq!(review[0]["compatible"], true);
    assert_eq!(compatible("vanilla")?[0]["compatible"], false);
    let twin = game.dir("client/mods")?.child("x.jar")?;
    fs::write(&twin, b"test")?;
    let table = || {
        get(&format!("/ui?instanceId={}&tab=mods", item.id))
            .send()?
            .error_for_status()?
            .text()
    };
    let rows = table()?;
    assert!(rows.contains("value='both' selected") && rows.contains("Installed Mods <span>(1)"));
    let choice = |rows: &str| {
        rows.split_once("name='pick.0' value='")
            .unwrap()
            .1
            .split_once('\'')
            .unwrap()
            .0
            .to_owned()
    };
    let edit = |rows: &str, action: &str| {
        write("/control")
            .form(&[
                ("instanceId", item.id.as_str()),
                ("csrf", token.as_str()),
                ("tab", "mods"),
                ("action", action),
                ("pick.0", &choice(rows)),
                ("confirm", "yes"),
            ])
            .send()
    };
    fs::write(&twin, b"different")?;
    assert!(table()?.contains("Installed Mods <span>(2)"));
    assert_eq!(edit(&rows, "mods/delete-selected")?.status(), 400);
    assert_eq!(fs::read(&twin)?, b"different");
    assert!(game.child("mods/x.jar")?.is_file());
    fs::write(&twin, b"test")?;
    edit(&rows, "mods/disable-selected")?.error_for_status()?;
    assert!(
        game.child("mods/x.jar.disabled")?.is_file()
            && game.child("client/mods/x.jar.disabled")?.is_file()
    );
    let z = game.child("mods/z.jar")?;
    fs::write(&z, b"enabled")?;
    let mixed = table()?;
    let (active, disabled) = mixed
        .split_once("Disabled mods (1)")
        .expect("No separate disabled section");
    assert!(active.contains("title='z.jar'") && !active.contains("title='x.jar'"));
    assert!(disabled.contains("title='x.jar'") && !disabled.contains("title='z.jar'"));
    fs::remove_file(z)?;
    assert!(table()?.contains("Disabled mods (1)"));
    edit(&table()?, "mods/enable-selected")?.error_for_status()?;
    assert!(game.child("mods/x.jar")?.is_file() && twin.is_file());
    assert!(!table()?.contains("Disabled mods ("));
    fs::remove_file(twin)?;
    let updates = get(&format!("/ui?instanceId={}&tab=mods&updates=true", item.id))
        .send()?
        .error_for_status()?
        .text()?;
    assert!(
        updates.contains("Match files in the host app to check for updates.")
            && !updates.contains("No updates available")
    );
    assert_eq!(edit(&rows, "mods/unignore")?.status(), 400);
    assert_eq!(edit(&table()?, "mods/fill-empty")?.status(), 400);
    assert!(game.child("mods/x.jar")?.is_file());
    let candidate = game.dir("mods_unassigned")?.child("demo.jar")?;
    let write_jar = |side: &str| -> Result<()> {
        use std::io::Write;
        let mut jar = zip::ZipWriter::new(fs::File::create(&candidate)?);
        jar.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
        jar.write_all(
            serde_json::to_string(&json!({"id":"demo","name":"Demo","environment":side}))?
                .as_bytes(),
        )?;
        jar.finish()?;
        Ok(())
    };
    write_jar("client")?;
    let suggested = table()?;
    assert!(suggested.contains("Fill Empty (1)"));
    write_jar("server")?;
    assert_eq!(edit(&suggested, "mods/fill-empty")?.status(), 400);
    assert!(candidate.is_file());
    edit(&table()?, "mods/fill-empty")?.error_for_status()?;
    assert!(!candidate.exists() && game.child("mods/demo.jar")?.is_file());
    fs::remove_file(game.child("mods/demo.jar")?)?;
    write("/api/mods/save-disabled")
        .json(&json!({"serverPath":game.path(),"disabledMods":["x.jar"]}))
        .send()?
        .error_for_status()?;
    assert!(game.child("mods/x.jar.disabled")?.is_file());
    assert!(compatible("vanilla")?.is_empty());
    for page in ["dashboard", "players", "mods", "backups", "settings"] {
        let html = get(&format!("/ui?instanceId={}&tab={page}", item.id))
            .send()?
            .error_for_status()?
            .text()?;
        assert!(
            html.contains("Visible") && html.contains("<form") && !html.contains("never_display")
        );
    }
    Ok(())
}

#[test]
fn original_panel_readers_receive_compatible_shapes_for_visible_instances() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let game = root.dir("fixture")?;
    let profile = root.dir("profile")?;
    Server {
        version: Some("1.21.1".into()),
        network_access: "loopback".into(),
        management_port: port()?,
        ..Default::default()
    }
    .save(&game)?;
    fs::write(
        game.dir("logs")?.child("latest.log")?,
        "older\nfirst\npassword=never_display\nlast",
    )?;
    fs::write(game.dir("mods")?.child("both.jar")?, b"fixture")?;
    fs::write(game.dir("client/mods")?.child("both.jar")?, b"fixture")?;
    fs::write(
        game.dir("client/mods")?.child("side.jar.disabled")?,
        b"fixture",
    )?;
    fs::write(
        game.dir("mods_disabled")?.child("previous.jar")?,
        b"fixture",
    )?;
    fs::write(
        game.child("whitelist.json")?,
        br#"[{"name":"LocalPlayer","uuid":"12345678-0000-0000-0000-000000000000"}]"#,
    )?;
    minecraft_core::storage::write_json(
        &game
            .dir("minecraft-core-manifests")?
            .child("previous.jar.json")?,
        &json!({"name":"Previous mod","projectId":"p1","installationDate":"2025-03-01T00:00:00Z","lastUpdated":"2025-04-02T01:30:00Z"}),
    )?;
    let item = Instance::new(Kind::Server, "Legacy", game.path())?;
    let hub = Hub::new(&profile, std::slice::from_ref(&item))?;
    let mut cfg = Config {
        enabled: true,
        port: port()?,
        username: USER.into(),
        ..Default::default()
    };
    cfg.set_password(PASSWORD)?;
    let panel = Panel::start(&hub, &cfg)?;
    let web = panel.pinned_client()?;
    let get = |action: &str| {
        web.get(format!("https://{}/api/{action}", panel.address()))
            .basic_auth(USER, Some(PASSWORD))
            .send()?
            .error_for_status()
    };
    let json = |action: &str| get(action)?.json::<Value>();
    assert_eq!(json("backups/list")?, json!([]));
    assert_eq!(
        json("players/read?listName=whitelist")?["data"][0]["name"],
        "LocalPlayer"
    );
    assert_eq!(json("config")?["version"], "1.21.1");
    assert_eq!(json("auto-restart")?["enabled"], false);
    assert_eq!(json("management/status")?["status"]["isRunning"], false);
    assert_eq!(json("management/status")?["downloadHost"], "127.0.0.1");
    let state = json(&format!("instances/{}/status", item.id))?;
    assert_eq!(state["players"], json!({"count":0,"names":[]}));
    assert_eq!(state["isThisInstance"], false);
    let log = get(&format!("instances/{}/logs?tail=3", item.id))?;
    assert!(
        log.headers()["content-type"]
            .to_str()?
            .starts_with("text/plain")
    );
    let log = log.text()?;
    assert!(log.starts_with("first\n") && log.ends_with("last") && !log.contains("never_display"));
    let mods = json("mods/list?contentType=mods")?;
    let both = mods["mods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["fileName"] == "both.jar")
        .unwrap();
    assert_eq!(both["locations"], json!(["server", "client"]));
    assert_eq!(both["category"], "both");
    assert_eq!(mods["modFiles"].as_array().unwrap().len(), 3);
    assert_eq!(json("mods/disabled")?, json!(["previous.jar", "side.jar"]));
    assert!(json("mods/categories")?.is_array());
    let installed = json("mods/installed-info")?;
    let old = installed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["fileName"] == "previous.jar")
        .unwrap();
    assert_eq!(old["enabled"], false);
    assert_eq!(old["installedAt"], "2025-03-01T00:00:00Z");
    assert_eq!(old["installationDate"], old["installedAt"]);
    assert_eq!(old["lastUpdated"], "2025-04-02T01:30:00Z");
    assert_eq!(
        json("mods/list?contentType=shaders")?["shaderFiles"],
        json!([])
    );
    assert_eq!(
        json("mods/list?contentType=resourcepacks")?["resourcePackFiles"],
        json!([])
    );
    assert!(game.child("mods_disabled/previous.jar")?.is_file());
    assert!(!game.child("mods/previous.jar.disabled")?.exists());
    Ok(())
}

#[test]
#[ignore = "Queries Modrinth and installs Sodium on a disposable server through the private HTTPS control panel"]
fn original_panel_catalog_queries_match_the_desktop_provider() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let game = root.dir("game")?;
    let profile = root.dir("profile")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.10".into()),
        network_access: "loopback".into(),
        ..Default::default()
    }
    .save(&game)?;
    let item = Instance::new(Kind::Server, "Test", game.path())?;
    let hub = Hub::new(&profile, std::slice::from_ref(&item))?;
    let mut cfg = Config {
        enabled: true,
        port: port()?,
        username: USER.into(),
        ..Default::default()
    };
    cfg.set_password(PASSWORD)?;
    let panel = Panel::start(&hub, &cfg)?;
    let web = panel.pinned_client()?;
    let base = format!("https://{}", panel.address());
    let home = web
        .get(&base)
        .basic_auth(USER, Some(PASSWORD))
        .send()?
        .error_for_status()?;
    let post = |route: &str, data: Value| -> Result<Value> {
        let reply = web
            .post(format!("{base}/api/mods/{route}"))
            .basic_auth(USER, Some(PASSWORD))
            .header(
                "x-minecraft-core-csrf",
                &home.headers()["x-minecraft-core-csrf"],
            )
            .header("Origin", &base)
            .json(&data)
            .send()?;
        let status = reply.status();
        let json: Value = reply.json()?;
        anyhow::ensure!(status.is_success(), "{route} {status}: {}", json["error"]);
        Ok(json)
    };
    let search = post(
        "search",
        json!({"keyword":"sodium","contentType":"mods","source":"modrinth","version":"1.21.1","loader":"fabric","sortBy":"popular","environmentType":"client"}),
    )?;
    let hit = search["mods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == "AANobbMI")
        .expect("Sodium project");
    assert_eq!(hit["name"], "Sodium");
    assert_eq!(hit["clientSide"], true);
    assert_eq!(search["pagination"]["currentPage"], 1);
    let project = post(
        "project-info",
        json!({"projectId":hit["id"],"source":"modrinth"}),
    )?;
    assert_eq!(project["id"], hit["id"]);
    let info = post("mod-info", json!({"modId":hit["id"],"source":"modrinth"}))?;
    assert_eq!(info["title"], hit["name"]);
    let versions = post(
        "versions",
        json!({"modId":hit["id"],"source":"modrinth","loader":"fabric","mcVersion":"1.21.1","loadLatestOnly":true}),
    )?;
    assert_eq!(versions.as_array().unwrap().len(), 1);
    assert_eq!(versions[0]["isStable"], true);
    assert!(
        versions[0]["gameVersions"]
            .as_array()
            .unwrap()
            .contains(&json!("1.21.1"))
    );
    let selected = post(
        "version-info",
        json!({"modId":hit["id"],"versionId":versions[0]["id"],"source":"modrinth"}),
    )?;
    assert_eq!(selected["project_id"], hit["id"]);
    assert_eq!(selected["version_number"], versions[0]["versionNumber"]);
    assert!(!game.child("mods")?.exists());

    use minecraft_core::{
        job::Job,
        mods::{Edit, Location, Store},
    };
    let store = Store::new(&game, Kind::Server);
    let job = Job::default();
    let releases = post(
        "versions",
        json!({"modId":hit["id"],"source":"modrinth","loader":"fabric","mcVersion":"1.21.1"}),
    )?;
    let prior = releases
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] != versions[0]["id"] && r["isStable"] == true)
        .expect("prior stable release");
    let install = |project: &Value, selected: &Value| {
        post(
            "install",
            json!({"serverPath":game.path(),"contentType":"mods",
        "contentData":{"id":project,"projectId":project,"name":"Sodium","selectedVersionId":selected,
        "source":"modrinth","version":"1.21.1","loader":"fabric"}}),
        )
    };
    assert!(install(&json!("wrongProject"), &prior["id"]).is_err());
    assert!(
        install(&hit["id"], &prior["id"])?["success"]
            .as_bool()
            .unwrap()
    );
    assert!(store.list(Location::Mods, &job)?.is_empty());
    assert!(store.list(Location::Shared, &job)?.is_empty());
    let placed = store
        .list(Location::Unassigned, &job)?
        .into_iter()
        .find(|r| r.project_id == hit["id"])
        .unwrap();
    assert_eq!(placed.version_id, prior["id"]);
    post(
        "move-file",
        json!({"serverPath":game.path(),"fileName":placed.file,"newCategory":"client-only"}),
    )?;
    install(&hit["id"], &Value::Null)?;
    assert!(store.list(Location::Mods, &job)?.is_empty());
    assert!(store.list(Location::Unassigned, &job)?.is_empty());
    let client = store
        .list(Location::Shared, &job)?
        .into_iter()
        .find(|r| r.project_id == hit["id"])
        .unwrap();
    assert_eq!(client.version_id, versions[0]["id"]);
    store.edit(&client, Edit::Toggle, &Job::default())?;
    post(
        "enable-and-update",
        json!({"serverPath":game.path(),"modFileName":client.file,"projectId":hit["id"],
        "targetVersion":prior["versionNumber"],"targetVersionId":prior["id"]}),
    )?;
    let enabled = store
        .list(Location::Shared, &job)?
        .into_iter()
        .find(|r| r.project_id == hit["id"])
        .unwrap();
    assert!(enabled.enabled);
    assert_eq!(enabled.version_id, prior["id"]);
    assert!(store.list(Location::Mods, &job)?.is_empty());
    assert!(store.disabled()?.is_empty());

    // Exercise the server-rendered form as well as the JSON endpoint.
    store.edit(&enabled, Edit::Toggle, &Job::default())?;
    let page = web
        .get(format!(
            "{base}/ui?instanceId={}&tab=mods&updates=true",
            item.id
        ))
        .basic_auth(USER, Some(PASSWORD))
        .send()?
        .error_for_status()?
        .text()?;
    assert!(page.contains("value='mods/enable-and-update'"));
    let submit = |action: &str, review: &str| -> Result<String> {
        Ok(web
            .post(format!("{base}/control"))
            .basic_auth(USER, Some(PASSWORD))
            .header("Origin", &base)
            .form(&[
                ("csrf", home.headers()["x-minecraft-core-csrf"].to_str()?),
                ("instanceId", item.id.as_str()),
                ("tab", "mods"),
                ("action", action),
                ("contentType", "client"),
                ("versionId", versions[0]["id"].as_str().unwrap()),
                ("confirm", "yes"),
                ("review", review),
            ])
            .send()?
            .error_for_status()?
            .text()?)
    };
    let plain = submit("mods/install", "")?;
    let digest = |form: &str| {
        form.split_once("name='review' value='")
            .unwrap()
            .1
            .split_once('\'')
            .unwrap()
            .0
            .to_owned()
    };
    let confirmation = submit("mods/enable-and-update", &digest(&plain))?;
    assert!(confirmation.contains("Enable and update"));
    assert!(
        store
            .list(Location::Shared, &job)?
            .iter()
            .any(|i| i.file == enabled.file && !i.enabled)
    );
    submit("mods/enable-and-update", &digest(&confirmation))?;
    assert!(
        store
            .list(Location::Shared, &job)?
            .iter()
            .any(|i| i.version_id == versions[0]["id"] && i.enabled)
    );
    assert!(store.disabled()?.is_empty());
    Ok(())
}
