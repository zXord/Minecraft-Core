use super::*;

#[test]
fn imported_duplicate_repair_works_from_play_and_content_at_minimum_size() -> Result<()> {
    use crate::{
        control::Client,
        job::Job,
        management::{Management, Session},
        mods::{Location, Store},
        profile::{Instance, Profile, Server},
        storage::{sha256, write_json},
    };
    use std::fs;
    use std::io::Write;

    fn write_mod(root: &Root, file: &str, id: &str, version: &str) -> Result<()> {
        let mut jar = zip::ZipWriter::new(fs::File::create(root.child(file)?)?);
        jar.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
        write!(
            jar,
            "{}",
            serde_json::json!({"id":id,"name":id,"version":version})
        )?;
        jar.finish()?;
        Ok(())
    }
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        loader: Some("fabric".into()),
        loader_version: Some("0.16.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let shared = server.dir("client/mods")?;
    for i in 0..25 {
        write_mod(
            &shared,
            &format!("utility-{i}-2.jar"),
            &format!("utility{i}"),
            "2.0",
        )?;
    }
    let host = Management::start(&base.dir("keys")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    for (name, content) in [("play", false), ("content", true)] {
        let area = base.dir(name)?;
        let client = area.dir("game")?;
        let profile = area.dir("profile")?;
        Client::default().save(&client)?;
        let instance = Instance::new(Kind::Client, name, client.path())?;
        let session = Session::register(&host.invite("127.0.0.1")?, &instance.id, &instance.name)?;
        session.save(&client)?;
        let job = Job::default();
        assert_eq!(session.sync(&client, &[], &job)?, 25);
        crate::auth::test_account().save(&profile, &instance.id)?;
        Profile::open(profile.path())?.edit(|data| data.register(instance))?;
        let current = client.dir("mods")?;
        let manifests = client.dir("minecraft-core-manifests")?;
        let mut originals = vec![];
        for i in 0..25 {
            let old = format!("Utility_{i}.jar");
            write_mod(&current, &old, &format!("utility{i}"), "1.0")?;
            let hash = sha256(&current.child(&old)?)?;
            write_json(
                &manifests.child(&format!("{old}.json"))?,
                &serde_json::json!({
                    "fileName":old,"source":"server","checksumAlgorithm":"sha256","checksum":hash
                }),
            )?;
            originals.push(old);
        }
        write_json(
            &client
                .dir("minecraft-core-state")?
                .child("expected-mods.json")?,
            &serde_json::json!({"requiredMods":originals}),
        )?;
        let mut w = Window::open(&profile)?;
        w.size = egui::vec2(800., 600.);
        w.settle();
        if content {
            w.dock("Content");
            w.expect("25 older server copies are still active");
            w.click("Review older copies");
            w.expect("Repair duplicate mods");
            w.click("Cancel");
            assert_eq!(fs::read_dir(current.path())?.count(), 50);
            w.click("Review older copies");
            assert!(w.locate("Repair mods").bottom() < w.size.y);
            w.click("Repair mods");
        } else {
            w.expect("Duplicate server mods");
            w.click("Repair mods (25)");
        }
        // The general click helper also returns while work is in progress.
        // Wait for the 25-file transaction and its refresh on busy runners.
        let started = std::time::Instant::now();
        while w.app.busy() && started.elapsed().as_secs() < 25 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            w.tick(vec![]);
        }
        assert!(!w.app.busy(), "{name} repair did not finish");
        w.settle();
        if content {
            w.expect("Shared files are up to date");
        }
        ensure!(w.app.confirm.is_none());
        let active = Store::new(&client, Kind::Client).list(Location::Mods, &job)?;
        assert_eq!(active.len(), 25, "{name}");
        assert!(
            active
                .iter()
                .all(|m| m.managed && m.enabled && m.info.version == "2.0")
        );
        assert_eq!(
            fs::read_dir(client.child("minecraft-core-state/replaced-mods")?)?.count(),
            25
        );
        w.dock("Play");
        assert!(w.app.friend.changes.ready());
        assert!(
            !w.output
                .iter()
                .any(|(label, _)| label == "Duplicate server mods")
        );
    }
    Ok(())
}
