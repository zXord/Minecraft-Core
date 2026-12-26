use super::*;

mod live;
mod local;
mod versions;
use crate::{
    job::Job,
    mods::{Location, Store},
};
use std::{fs, io::Write, path::PathBuf};

fn start(base: &Root) -> Result<Window> {
    let mut w = Window::open(&base.dir("launcher")?)?;
    w.app.setup_versions = Some((std::time::Instant::now(), vec!["1.21.4".into()]));
    w.click("Play Minecraft");
    w.expect("Install a modpack");
    w.click("Install a modpack");
    for label in ["Modrinth", "GitHub", "Local archive"] {
        w.expect(label);
    }
    no_host(&w);
    Ok(w)
}

fn archive(base: &Root) -> Result<PathBuf> {
    sample_pack(base, false)
}

fn sample_pack(base: &Root, full: bool) -> Result<PathBuf> {
    pack_version(base, full, "v2", "1.21.1")
}

fn pack_version(base: &Root, full: bool, version: &str, mc: &str) -> Result<PathBuf> {
    let path = base.child("download.mrpack")?;
    let mut zip = zip::ZipWriter::new(fs::File::create(&path)?);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", options)?;
    let files = if full {
        (0..75).map(|i| {
            let path = match i {
                73 => "mods/extra-trails.jar".into(),
                74 => "resourcepacks/winter-sky.zip".into(),
                _ => format!("mods/test-{i}.jar")
            };
            json!({
                "path":path, "fileSize": 1_536_000, "env":{
                    "client": if i >= 73 { "optional" } else { "required" }, "server":"unsupported"},
                "hashes":{"sha1":"ab".repeat(20),"sha512":"cd".repeat(64)},
                "downloads":["https://cdn.modrinth.com/example.jar"]
            })
        }).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    serde_json::to_writer(
        &mut zip,
        &json!({
            "formatVersion":1, "game":"minecraft", "name":"Mountain Trails", "versionId":version,
            "dependencies":{"minecraft":mc,"fabric-loader":"0.16.5"},
            "files":files
        }),
    )?;
    for (name, bytes) in [
        ("overrides/mods/alpine.jar", density::jar(1)?),
        ("overrides/config/trails.txt", b"shared".to_vec()),
        ("client-overrides/config/trails.txt", b"personal".to_vec()),
        ("server-overrides/mods/host.jar", density::jar(2)?),
        (
            "overrides/servers.dat",
            b"pack-supplied address book".to_vec(),
        ),
    ] {
        zip.start_file(name, options)?;
        zip.write_all(&bytes)?;
    }
    drop(zip.finish()?);
    Ok(path)
}

fn fixture_library(root: &Root) -> Result<()> {
    // Small real JARs exercise the same indexing, filtering and dependency
    // checks as a downloaded library, without a network requirement.
    for i in 0..74 {
        let title = match i {
            0 => "Alpine Library".into(),
            1 => "Aurora Map".into(),
            2 => "Better Bridges".into(),
            3 => "Campfire Cooking".into(),
            4 => "Climbing Gear".into(),
            5 => "Crystal Caverns".into(),
            6 => "Dynamic Lights".into(),
            7 => "Explorer’s Compass".into(),
            _ => format!("World Expansion {i}"),
        };
        let id = if i == 0 {
            "alpine".to_string()
        } else {
            format!("trails{i}")
        };
        let suffix = if i == 2 { ".disabled" } else { "" };
        let file = root.child(&format!("mods/{id}.jar{suffix}"))?;
        let mut writer = zip::ZipWriter::new(fs::File::create(file)?);
        writer.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
        let mut data = json!({"schemaVersion":1, "id":id, "name":title,
            "version":format!("{}.{}.{}",1 + i % 3, (i+2) % 7, i % 9)});
        if i == 1 {
            data["depends"] = json!({"alpine":"*"});
        }
        serde_json::to_writer(&mut writer, &data)?;
        writer.finish()?;
    }
    Ok(())
}

impl Desktop {
    pub(in crate::desktop) fn fixture_personal_pack(&mut self, name: &str) -> Result<()> {
        use crate::{
            desktop::Page,
            packs::{personal::Personal, remote},
        };
        self.start_setup(Page::PersonalPack);
        match name {
            "solo-pack-saved" | "solo-pack-review-change" => {
                self.fixture_personal_pack("solo-pack-installed")?;
                let tmp = tempfile::tempdir()?;
                let base = Root::open(tmp.path())?;
                let job = Job::default();
                let file =
                    pack_version(&base, name == "solo-pack-review-change", "2.1.0", "1.21.4")?;
                let mut next = remote::local_for(&file, Kind::Client, &job)?;
                next.source.title = "Alpine Adventure".into();
                next.source.identity = remote::Identity::Modrinth {
                    project_id: "example".into(),
                    version_id: "example3".into(),
                    artifact_set_digest: "ac".repeat(32),
                };
                return self.fixture_pack_version(next, name == "solo-pack-saved");
            }
            "solo-pack-sources" => return Ok(()),
            "solo-pack-github" => return self.fixture_github("pack-terrafirmagreg"),
            "solo-pack-search" | "solo-pack-versions" => {
                self.pack.choosing = true;
                self.fixture_catalog(if name == "solo-pack-search" {
                    "pack-results"
                } else {
                    "pack-project"
                });
                return Ok(());
            }
            _ => {}
        }
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let library = matches!(
            name,
            "solo-pack-library"
                | "solo-pack-installed"
                | "solo-pack-play"
                | "solo-pack-info"
                | "solo-pack-search-mod"
                | "solo-pack-warning"
        );
        let job = Job::default();
        let file = sample_pack(&root, !library)?;
        let mut selected = remote::local_for(&file, Kind::Client, &job)?;
        selected.source.title = "Alpine Adventure".into();
        selected.source.version = "2.0.2".into();
        selected.source.identity = remote::Identity::Modrinth {
            project_id: "example".into(),
            version_id: "example2".into(),
            artifact_set_digest: "ff".repeat(32),
        };
        if library {
            let pack = Personal::new(selected)?;
            let parent = self.profile.root.path().parent().unwrap();
            let item = pack.install(
                &self.hub.web,
                &parent.join("Alpine Adventure"),
                &[],
                6.,
                &job,
            )?;
            let show_content = !matches!(
                name,
                "solo-pack-installed" | "solo-pack-info" | "solo-pack-play"
            );
            if show_content {
                fixture_library(&item.root()?)?;
            }
            self.register(item)?;
            if show_content {
                self.go(Page::Mods);
            } else if name == "solo-pack-play" {
                self.friend.fixture_name();
            } else if name == "solo-pack-info" {
                self.go(Page::Settings);
                self.profile_tab = crate::desktop::ProfileTab::Files;
            }
            let started = std::time::Instant::now();
            while self.busy() {
                self.dispatch();
                ensure!(started.elapsed().as_secs() < 15);
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            if name == "solo-pack-info" {
                self.fixture_parent(false);
                self.instance.as_mut().unwrap().path =
                    self.setup.parent.as_ref().unwrap().join("Alpine Adventure");
            } else if show_content {
                self.fixture_personal_edit(name)?;
            }
            return Ok(());
        }
        self.choose_personal(selected)?;
        self.fixture_parent(false);
        Ok(())
    }
}

#[test]
fn personal_pack_offers_import_after_install_and_keeps_its_version() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.drop_file(archive(&base)?);
    w.click("Import data after setup");
    w.click("Install modpack");
    w.expect("Choose folder");
    let target = w.app.selected()?.root()?;
    let previous = base.dir("Original")?;
    fs::write(previous.child("instance.json")?,br#"{"id":"1.21.1","launcher":{"version":"v2","loaderVersion":{"type":"fabric","version":"0.16.5"}}}"#)?;
    previous.dir("config")?;
    fs::write(previous.child("config/trails.txt")?, b"edited")?;
    fs::write(previous.child("options.txt")?, b"clouds:false")?;
    let before = fs::read(target.child(CLIENT_CONFIG)?)?;
    w.app.review_data_folder(previous.path().into())?;
    w.settle();
    w.expect("Replace changed files");
    w.click("Import data");
    w.expect("Import complete");
    assert_eq!(before, fs::read(target.child(CLIENT_CONFIG)?)?);
    assert_eq!(fs::read(target.child("options.txt")?)?, b"clouds:false");
    assert_eq!(fs::read(target.child("config/trails.txt")?)?, b"personal");
    Ok(())
}

#[test]
fn personal_pack_install_and_customize_survives_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    let path = base
        .path()
        .join("launcher Instances/Clients/Mountain Trails");
    w.drop_file(archive(&base)?);
    w.expect("Install modpack");
    w.expect("Mountain Trails");
    no_host(&w);
    assert_eq!(w.app.setup.destination()?, path);
    assert!(!path.exists());
    w.click("Install modpack");
    w.expect("Sign in with Microsoft");
    no_host(&w);
    let item = w.app.selected()?;
    assert!(item.is_standalone());
    assert_eq!(item.path, path);
    item.created_folder()?;
    let root = item.root()?;
    assert!(!crate::packs::state::active(&root, Kind::Client)?);
    let cfg: Value = read_json(&path.join(CLIENT_CONFIG))?;
    assert_eq!(cfg["standaloneRuntime"]["minecraftVersion"], "1.21.1");
    assert_eq!(cfg["standaloneRuntime"]["loaderVersion"], "0.16.5");
    assert_eq!(cfg["autoConnect"], false);
    assert!(cfg.get("serverIp").is_none());
    assert!(!path.join("servers.dat").exists());
    assert!(!path.join("mods/host.jar").exists());
    assert_eq!(fs::read(path.join("config/trails.txt"))?, b"personal");
    let store = Store::new(&root, Kind::Client);
    let items = store.list(Location::Mods, &Job::default())?;
    assert_eq!(items.len(), 1);
    assert!(!items[0].managed);
    w.click("Edit content");
    no_host(&w);
    w.click("Disable");
    assert!(path.join("mods/alpine.jar.disabled").is_file());
    w.click("Enable");
    assert!(path.join("mods/alpine.jar").is_file());
    let rect = w
        .ctx
        .read_response(egui::Id::new(("client-delete", "alpine.jar")))
        .context("remove button")?
        .rect;
    w.click_at(rect.center());
    w.click("Delete");
    assert!(!path.join("mods/alpine.jar").exists());
    let new_mod = base.child("extra.jar")?;
    fs::write(&new_mod, density::jar(3)?)?;
    w.drop_file(new_mod);
    w.click("Import");
    assert!(path.join("mods/extra.jar").is_file());
    drop(w);
    fs::remove_file(base.child("download.mrpack")?)?;
    let mut again = Window::open(&base.dir("launcher")?)?;
    again.dock("Content");
    no_host(&again);
    again.expect("Alpine Test 0003");
    let mods = store.list(Location::Mods, &Job::default())?;
    assert_eq!(mods.len(), 1);
    assert_eq!(mods[0].file, "extra.jar");
    Ok(())
}

#[test]
fn personal_pack_cancellation_and_bad_choices_leave_no_profile_or_scratch() -> Result<()> {
    use crate::packs::{personal::Personal, remote};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let web = crate::net::Web::new(&base.dir("app")?)?;
    let file = archive(&base)?;
    let inspect = Job::default();
    assert!(Personal::new(remote::local(&file, &inspect)?).is_err());
    let pack = Personal::new(remote::local_for(&file, Kind::Client, &inspect)?)?;
    let clients = base.dir("clients")?;
    let path = clients.child("Trails")?;
    let cancelled = Job::default();
    cancelled.cancel();
    assert!(pack.install(&web, &path, &[], 3., &cancelled).is_err());
    assert!(
        pack.install(&web, &path, &["unknown".into()], 3., &Job::default())
            .is_err()
    );
    assert!(
        pack.install(&web, &path, &[], f64::NAN, &Job::default())
            .is_err()
    );
    assert!(fs::read_dir(clients.path())?.next().is_none());
    let task = Job::default();
    let item = pack.install(&web, &path, &[], 4., &task)?;
    assert!(item.is_standalone() && !task.request_cancel());
    assert_eq!(fs::read_dir(clients.path())?.count(), 1);
    assert!(pack.install(&web, &path, &[], 3., &Job::default()).is_err());
    assert_eq!(crate::control::Client::load(&item.root()?)?.max_memory, 4.);
    Ok(())
}

#[test]
fn personal_pack_origin_and_renamed_profile_remain_distinct() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.drop_file(archive(&base)?);
    w.app.setup.name = "My world".into();
    w.settle();
    w.click("Install modpack");
    w.dock("Settings");
    w.click("Game files");
    no_host(&w);
    w.expect("Mountain Trails v2  ·  Local archive");
    w.click("Edit content");
    w.expect("Alpine Test 0001");
    assert_eq!(w.app.selected()?.name, "My world");
    Ok(())
}

#[test]
fn personal_pack_library_finds_and_edits_one_mod_by_file_or_name() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.drop_file(archive(&base)?);
    w.click("Install modpack");
    let root = w.app.root()?;
    for i in 2..=12 {
        fs::write(
            root.child(&format!("mods/Trail-{i}.jar"))?,
            density::jar(i)?,
        )?;
    }
    w.size = egui::vec2(778., 544.);
    w.dock("Content");
    w.expect("Search mods ( / )");
    w.press(egui::Key::Slash);
    w.tick(vec![Event::Text("trAil-12".into())]);
    w.settle();
    w.expect("Alpine Test 0012");
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| s == "Alpine Test 0001" || s == "Up to date")
    );
    w.click("Disable");
    assert!(root.child("mods/Trail-12.jar.disabled")?.exists());
    assert!(root.child("mods/alpine.jar")?.exists());
    w.expect("Alpine Test 0012");
    w.click("Enable");
    assert!(root.child("mods/Trail-12.jar")?.exists());
    w.click("Browse");
    w.click("Library");
    w.expect("Alpine Test 0012");
    Ok(())
}

#[test]
fn personal_pack_rejects_conflicts_without_changing_existing_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.drop_file(archive(&base)?);
    let path = w.app.setup.destination()?;
    fs::create_dir_all(&path)?;
    fs::write(path.join("mine.txt"), "original")?;
    w.click("Install modpack");
    assert!(w.app.profile.data.instances.is_empty());
    assert_eq!(fs::read_dir(&path)?.count(), 1);
    assert_eq!(fs::read(path.join("mine.txt"))?, b"original");
    Ok(())
}

#[test]
fn personal_modrinth_filters_stay_on_the_client_after_reset_and_navigation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    for _ in 0..2 {
        w.click("Modrinth");
        w.expect("Search Modrinth for modpacks…");
        assert_eq!(w.app.pack.picker.filter.side, "client");
        w.click("Filters");
        w.expect("Categories");
        assert!(!w.output.iter().any(|(s, _)| s.contains("Server support")));
        w.click("Change source");
    }
    Ok(())
}

#[test]
fn personal_github_does_not_offer_host_lifecycle_options() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.app.fixture_personal_pack("solo-pack-github")?;
    w.settle();
    w.expect("Download client pack");
    w.click("File details");
    assert!(
        !w.output
            .iter()
            .any(|(s, _)| s.contains("Suggest matching files"))
    );
    w.expect("Archive details");
    Ok(())
}

#[test]
fn personal_pack_inherits_location_without_overwriting_the_vanilla_draft() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let other = base.dir("my games")?;
    let mut w = start(&base)?;
    w.click("Back");
    w.app.setup.name = "My vanilla".into();
    w.app.setup.set_parent(Some(other.path().into()))?;
    w.click("Install a modpack");
    w.drop_file(archive(&base)?);
    let wanted = other.child("Mountain Trails")?;
    assert_eq!(w.app.setup.destination()?, wanted);
    w.app.setup.set_parent(None)?;
    w.press(egui::Key::Escape);
    w.click("Back");
    assert_eq!(w.app.setup.destination()?, other.child("My vanilla")?);
    assert!(!wanted.exists());
    w.click("Install a modpack");
    w.drop_file(archive(&base)?);
    w.click("Install modpack");
    assert_eq!(w.app.selected()?.path, wanted);
    assert!(!other.child("My vanilla")?.exists());
    Ok(())
}

#[test]
fn personal_pack_first_warns_when_removing_a_needed_library() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.app.fixture_personal_pack("solo-pack-library")?;
    w.settle();
    let root = w.app.root()?;
    w.click("Disable");
    w.expect("Disable Alpine Library?");
    assert!(w.app.confirm.as_ref().unwrap().body.contains("Aurora Map"));
    w.click("Cancel");
    assert!(root.child("mods/alpine.jar")?.exists());
    let remove = w
        .ctx
        .read_response(egui::Id::new(("client-delete", "alpine.jar")))
        .context("Missing Remove")?
        .rect;
    w.click_at(remove.center());
    assert!(w.app.confirm.as_ref().unwrap().body.contains("Aurora Map"));
    w.click("Delete");
    assert!(!root.child("mods/alpine.jar")?.exists());
    assert!(root.child("mods/trails1.jar")?.exists());
    Ok(())
}

#[test]
fn personal_pack_back_never_enters_host_setup() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let mut w = start(&base)?;
    w.size = egui::vec2(778., 544.);
    w.settle();
    w.click("GitHub");
    w.click("Change source");
    w.drop_file(archive(&base)?);
    w.expect("Install modpack");
    w.press(egui::Key::Escape);
    w.expect("Local archive");
    w.click("Back");
    w.expect("Create profile");
    w.click("Back");
    w.expect("Play or host");
    assert!(!base.path().join("launcher Instances").exists());
    Ok(())
}
