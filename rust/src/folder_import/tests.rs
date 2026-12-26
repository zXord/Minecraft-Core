use super::*;

mod safety;
mod throughput;

struct Fixture {
    _tmp: tempfile::TempDir,
    hub: Hub,
    item: crate::profile::Instance,
    source: Root,
    target: Root,
    runtime: Runtime,
}

impl Fixture {
    fn new(server: bool, paired: bool) -> Result<Self> {
        use crate::profile::Instance;
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let profile = base.dir("launcher")?;
        let source = base.dir("Original")?;
        let target = base.dir("Core")?;
        let runtime = Runtime::new("1.21.1", "fabric", "0.17.0")?;
        let item = if server {
            let mut settings = Server::default();
            runtime.server_config(&mut settings);
            storage::write_json(&target.child(crate::profile::SERVER_CONFIG)?, &settings)?;
            Instance::new(Kind::Server, "Core", target.path())?
        } else if paired {
            Client::default().save(&target)?;
            Instance::new(Kind::Client, "Core", target.path())?
        } else {
            Client::standalone("Core", runtime.clone()).save(&target)?;
            Instance::standalone("Core", target.path())?
        };
        let hub = Hub::new(&profile, std::slice::from_ref(&item))?;
        Ok(Self {
            _tmp: tmp,
            hub,
            item,
            source,
            target,
            runtime,
        })
    }
    fn read(&self) -> Result<Review> {
        Review::inspect(
            &self.hub,
            &self.item.id,
            Some(&self.runtime),
            self.source.path(),
            &Job::default(),
        )
    }
    fn apply(&self, review: Review) -> Result<Receipt> {
        review.apply(&self.hub, Some(&self.runtime), &Job::default())
    }
}
fn write(root: &Root, path: &str, bytes: &[u8]) -> Result<()> {
    if let Some((p, _)) = path.rsplit_once('/') {
        root.dir(p)?;
    }
    fs::write(root.child(path)?, bytes)?;
    Ok(())
}
fn level(root: &Root, path: &str, version: &str) -> Result<()> {
    let nbt = fastnbt::to_bytes(
        &serde_json::json!({"Data":{"Version":{"Name":version},"version":19133}}),
    )?;
    write(root, &format!("{path}/level.dat"), &nbt)
}
#[test]
fn fresh_server_maps_a_custom_level_and_all_dimensions() -> Result<()> {
    let f = Fixture::new(true, false)?;
    write(
        &f.source,
        "server.properties",
        b"level-name=Hills\nserver-port=29000\nonline-mode=false\n",
    )?;
    write(
        &f.target,
        "server.properties",
        b"level-name=Base\nonline-mode=true\n",
    )?;
    level(&f.source, "Hills", "1.21.1")?;
    for (name, bytes) in [
        ("Hills/region/r.0.0.mca", b"region".as_slice()),
        ("Hills/playerdata/one.dat", b"progress"),
        ("Hills_nether/DIM-1/region/r.0.0.mca", b"nether"),
        ("Hills_the_end/DIM1/region/r.0.0.mca", b"end"),
    ] {
        write(&f.source, name, bytes)?;
    }
    write(&f.source, "Hills/session.lock", b"old")?;
    write(&f.source, "ops.json", b"[]")?;
    let review = f.read()?;
    assert_eq!(review.totals().files, 5);
    assert!(!f.target.child("Base")?.exists());
    let saved = f.apply(review)?;
    assert!(saved.recovery.is_none());
    assert_eq!(
        fs::read(f.target.child("Base/playerdata/one.dat")?)?,
        b"progress"
    );
    assert_eq!(
        fs::read(f.target.child("Base_nether/DIM-1/region/r.0.0.mca")?)?,
        b"nether"
    );
    assert_eq!(
        fs::read(f.target.child("Base_the_end/DIM1/region/r.0.0.mca")?)?,
        b"end"
    );
    assert_eq!(
        fs::read(f.target.child("server.properties")?)?,
        b"level-name=Base\nonline-mode=true\n"
    );
    assert!(!f.target.child("Base/session.lock")?.exists());
    assert!(!f.target.child("ops.json")?.exists());
    assert_eq!(fs::read(f.source.child("Hills/session.lock")?)?, b"old");
    assert_eq!(f.read()?.matching, 5);
    Ok(())
}

fn group(r: &mut Review, kind: Group) -> &mut Section {
    r.groups
        .iter_mut()
        .find(|s| s.kind == kind)
        .unwrap_or_else(|| panic!("Missing {kind:?}"))
}
fn fabric(root: &Root, file: &str, id: &str, side: &str, v: &str) -> Result<()> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(File::create(root.dir("mods")?.child(file)?)?);
    writer.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    writer.write_all(
        serde_json::to_string(&serde_json::json!({
            "schemaVersion":1,"id":id,"name":format!("Mod {id}"),"environment":side,"version":v
        }))?
        .as_bytes(),
    )?;
    writer.finish()?;
    Ok(())
}
#[test]
fn atlauncher_player_excludes_accounts_and_launcher_files_and_uses_existing_settings_by_default()
-> Result<()> {
    let f = Fixture::new(false, false)?;
    let s = &f.source;
    write(s,"instance.json",br#"{"id":"1.21.1","launcher":{"version":"1.0","loaderVersion":{"type":"Fabric","version":"0.17.0"}}}"#)?;
    level(s, "saves/First", "1.21.1")?;
    for name in [
        "options.txt",
        "servers.dat",
        "config/gui.toml",
        "XaeroWaypoints/Server/user.txt",
        "resourcepacks/new.zip",
        "screenshots/one.png",
    ] {
        write(s, name, b"old values")?;
    }
    for name in [
        "logs/latest.log",
        "launcher_accounts.json",
        "client-config.json",
        "minecraft-core-configs/owner.json",
        "versions/evil/evil.jar",
        "libraries/data",
        "config/credentials.json",
        "config/accessToken.txt",
        "config/voice/api.key",
        "config/mod-api-key.json",
        "config/a.exe",
        "config/.private",
        "assets/objects/old",
        "backups/old.zip",
        "userdata.json",
        "run.bat",
        "options.txt.exe",
        "java/bin/java.exe",
    ] {
        write(s, name, b"never")?;
    }
    write(&f.target, "config/gui.toml", b"new values")?;
    let config = fingerprint(&f.target.child(crate::profile::CLIENT_CONFIG)?)?;
    let mut r = f.read()?;
    assert!(r.version_note.is_none());
    assert_eq!(r.totals().files, 6);
    assert_eq!(group(&mut r, Group::Replacements).checked, 0);
    assert_eq!(r.source(), s.path());
    assert!(r.totals().fits(r.free));
    let receipt = f.apply(r)?;
    assert_eq!(receipt.totals.files, 6);
    assert!(receipt.recovery.is_none());
    assert_eq!(fs::read(f.target.child("config/gui.toml")?)?, b"new values");
    let mut r = f.read()?;
    assert_eq!(r.matching, 6);
    assert_eq!(r.totals().files, 0);
    group(&mut r, Group::Replacements).toggle(0);
    let saved = f.apply(r)?;
    let saved = Root::open(saved.recovery.as_deref().unwrap())?;
    assert_eq!(fs::read(saved.child("config/gui.toml")?)?, b"new values");
    assert_eq!(fs::read(f.target.child("config/gui.toml")?)?, b"old values");
    assert_eq!(
        config,
        fingerprint(&f.target.child(crate::profile::CLIENT_CONFIG)?)?
    );
    for name in [
        "config/credentials.json",
        "config/accessToken.txt",
        "config/voice/api.key",
        "config/mod-api-key.json",
        "config/.private",
        "config/a.exe",
        "launcher_accounts.json",
        "libraries",
        "versions",
        "minecraft-core-configs",
        "instance.json",
        "java",
        "logs",
        "backups/old.zip",
    ] {
        assert!(!f.target.child(name)?.exists(), "{name}");
    }
    Ok(())
}
#[test]
fn nested_instance_maps_to_active_client_and_no_other_directory() -> Result<()> {
    for child in [".minecraft", "minecraft"] {
        let f = Fixture::new(false, true)?;
        let s = f.source.dir(child)?;
        write(&f.source,"mmc-pack.json",br#"{"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.17.0"}]}"#)?;
        write(&s, "servers.dat", b"previous list")?;
        write(&f.target, "servers.dat", b"invited")?;
        write(&s, "options.txt", b"preferred")?;
        write(&s, "shaderpacks/one.zip", b"shader")?;
        write(&s, "config/client.json", b"{}")?;
        write(&s, "kubejs/server_scripts/main.js", b"do not run")?;
        write(&s, "client-config.json", b"old")?;
        let before = fs::read(f.target.child(crate::profile::CLIENT_CONFIG)?)?;
        let r = f.read()?;
        assert_eq!(r.source(), s.path());
        assert_eq!(r.totals().files, 3);
        assert!(r.version_note.is_none());
        f.apply(r)?;
        assert_eq!(fs::read(f.target.child("options.txt")?)?, b"preferred");
        assert_eq!(fs::read(f.target.child("servers.dat")?)?, b"invited");
        assert_eq!(
            fs::read(f.target.child(crate::profile::CLIENT_CONFIG)?)?,
            before
        );
        assert!(!f.target.child("kubejs")?.exists());
        assert!(!f.target.child(child)?.exists());
    }
    Ok(())
}
#[test]
fn world_replacement_is_opt_in_atomic_and_keeps_a_complete_independent_copy() -> Result<()> {
    for server in [true, false] {
        let f = Fixture::new(server, false)?;
        let prefix = if server { "world" } else { "saves/First" };
        for folder in [&f.target, &f.source] {
            level(folder, prefix, "1.21.1")?;
            write(folder, &format!("{prefix}/data/keep"), b"same")?;
        }
        write(&f.target, &format!("{prefix}/playerdata/a.dat"), b"before")?;
        write(
            &f.target,
            &format!("{prefix}/region/new.mca"),
            b"cannot mix",
        )?;
        write(&f.source, &format!("{prefix}/playerdata/a.dat"), b"after")?;
        write(&f.source, &format!("{prefix}/data/new.dat"), b"imported")?;
        if server {
            write(&f.target, "world_nether/region/old.mca", b"stale")?;
        }
        write(&f.target, "unrelated.txt", b"untouched")?;
        let mut r = f.read()?;
        assert_eq!(r.totals().files, 0);
        let world = group(&mut r, Group::ReplaceWorlds);
        assert_eq!(world.rows.len(), 1);
        world.select_all(true);
        assert_eq!(world.chosen.files, 2);
        assert_eq!(world.chosen.originals, if server { 5 } else { 4 });
        let receipt = f.apply(r)?;
        let backup = Root::open(receipt.recovery.as_deref().unwrap())?;
        for name in [
            "level.dat",
            "data/keep",
            "region/new.mca",
            "playerdata/a.dat",
        ] {
            assert!(backup.child(&format!("{prefix}/{name}"))?.is_file());
        }
        assert_eq!(
            fs::read(backup.child(&format!("{prefix}/playerdata/a.dat"))?)?,
            b"before"
        );
        assert_eq!(
            fs::read(f.target.child(&format!("{prefix}/playerdata/a.dat"))?)?,
            b"after"
        );
        assert!(
            !f.target
                .child(&format!("{prefix}/region/new.mca"))?
                .exists()
        );
        assert_eq!(fs::read(f.target.child("unrelated.txt")?)?, b"untouched");
        if server {
            assert!(!f.target.child("world_nether/region/old.mca")?.exists());
            assert!(backup.child("world_nether/region/old.mca")?.is_file());
        }
        assert_eq!(f.read()?.totals(), Totals::default());
        assert!(!transaction::needs_recovery(&f.target)?);
    }
    Ok(())
}
#[test]
fn renamed_or_disabled_mods_cannot_reappear_as_duplicates() -> Result<()> {
    for server in [true, false] {
        let f = Fixture::new(server, false)?;
        fabric(&f.target, "new-version.jar.disabled", "installed", "*", "3")?;
        fabric(&f.source, "Old_Name.jar", "installed", "*", "1")?;
        fabric(
            &f.source,
            "wrong.jar",
            "wrong",
            if server { "client" } else { "server" },
            "1",
        )?;
        fabric(&f.source, "SecretRooms.jar", "eligible", "*", "5")?;
        fabric(&f.source, "conflict.jar", "previous_id", "*", "1")?;
        fabric(&f.source, "conflict.jar.disabled", "renamed_id", "*", "2")?;
        for file in ["copy1.jar", "copy2.jar"] {
            fabric(&f.source, file, "repeated", "*", "1")?;
        }
        write(&f.source, "mods/other.jar", b"not a real mod")?;
        write(&f.source, "mods/README.md", b"ignore")?;
        let mut r = f.read()?;
        assert_eq!(r.totals().files, 0);
        let extras = group(&mut r, Group::Mods);
        assert_eq!(extras.rows.len(), 1);
        assert_eq!(extras.rows[0].name, "Mod eligible");
        extras.select_all(true);
        assert_eq!(group(&mut r, Group::Skipped).rows.len(), 7);
        f.apply(r)?;
        assert!(f.target.child("mods/new-version.jar.disabled")?.is_file());
        assert!(f.target.child("mods/SecretRooms.jar")?.is_file());
        assert_eq!(fs::read_dir(f.target.child("mods")?)?.count(), 2);
    }
    Ok(())
}
