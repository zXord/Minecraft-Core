//! Walk through a client joined by invitation, including its real host service,
//! the matching client pack, optional import and separate personal additions.
use super::*;

#[test]
fn a_client_config_renamed_and_rewritten_after_play_does_not_block_the_next_launch() -> Result<()> {
    use crate::{job::Job, packs::state};
    with_paired_player(|w, _, player| {
        let regular = "config/graphics/state.json";
        let hidden = "config/graphics/.state.json";
        let job = Job::default();
        let receipt = fs::read(player.child(state::CLIENT)?)?;
        fs::remove_file(player.child(regular)?)?;
        let dot = player.child(hidden)?;
        fs::write(&dot, br#"{"style":"bright","revision":2}"#)?;
        w.app.reconnect();
        w.settle();
        let check = || state::verify(player, Kind::Client, &job);
        let report = check()?;
        assert_eq!(report.absent, [regular]);
        assert!(report.settings.contains(regular));
        assert!(!report.requires_repair());
        assert!(w.app.pack_allows_play());
        w.dock("Content");
        w.click("Modpack");
        w.expect("Client pack ready");
        w.click("Verify files");
        w.settle();
        assert!(w.app.pack_allows_play());
        assert_eq!(fs::read(player.child(state::CLIENT)?)?, receipt);
        assert!(!player.child(regular)?.exists());

        // An unrelated managed dotfile, malformed data and a real deletion
        // must never satisfy the missing entry.
        let mut installed = state::read(player, Kind::Client)?.unwrap();
        let mut other = installed.entries[regular].clone();
        other.path = hidden.into();
        fs::write(&dot, br#"{"style":"default"}"#)?;
        installed.entries.insert(hidden.into(), other);
        assert!(!state::client_problems(player, &installed, &job)?.is_empty());
        for bad in [
            b"".as_slice(),
            b"{",
            b"null",
            b"{}",
            b"[]",
            b"bad\0state",
            br#"{"style":{"color":}}"#,
            br#"{"  ":1}"#,
            b"{\"a\":\"\xff\"}",
            br#"{"a":true} invalid"#,
        ] {
            fs::write(&dot, bad)?;
            assert!(check()?.requires_repair(), "invalid JSON {bad:?}");
        }
        fs::remove_file(&dot)?;
        assert!(check()?.requires_repair());
        fs::write(&dot, br#"{"style":"bright"}"#)?;
        let jar = player.child("mods/base.jar")?;
        fs::remove_file(&jar)?;
        fs::write(player.child("mods/.base.jar")?, b"pack")?;
        assert!(check()?.requires_repair());
        w.app.reconnect();
        w.settle();
        assert!(!w.app.pack_allows_play());
        w.dock("Play");
        w.expect("Client pack needs repair");
        w.expect("mods/base.jar");
        w.expect("Missing");
        w.expect("Review repair");
        assert!(!w.output.iter().any(|(s, _)| s.contains("config/graphics")));
        Ok(())
    })
}

#[test]
fn paired_player_can_browse_screenshots_without_changing_the_game_or_pack() -> Result<()> {
    with_paired_player(|w, _, player| {
        let receipt = fs::read(player.child(crate::packs::state::CLIENT)?)?;
        w.size = egui::vec2(778., 544.);
        w.dock("Screenshots");
        w.wait_for_step("No screenshots yet")?;
        w.expect("Open folder");
        assert!(w.app.friend.recently_inspected());
        w.app.go(crate::desktop::Page::Play);
        assert!(
            !w.app.busy(),
            "browsing screenshots should not rescan the pack"
        );
        assert!(w.app.pack_allows_play());
        assert!(!player.child("screenshots")?.exists());
        let folder = player.dir("screenshots")?;
        let image = image::RgbImage::from_pixel(64, 36, image::Rgb([32, 128, 115]));
        for file in ["Forest.png", "Caverns.png"] {
            image.save(folder.child(file)?)?;
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(90);
        fs::File::options()
            .write(true)
            .open(folder.child("Forest.png")?)?
            .set_modified(old)?;
        fs::write(folder.child("settings.txt")?, "private")?;
        w.dock("Content");
        w.dock("Screenshots");
        assert!(
            !w.app.friend.recently_inspected(),
            "content edits still need a check"
        );
        w.wait_for_step("Caverns.png")?;
        w.expect("Forest.png");
        assert!(w.locate("Caverns.png").left() < w.locate("Forest.png").left());
        w.click("Caverns.png");
        w.wait_for_step("1 of 2")?;
        w.expect("Open folder");
        w.wait_for_step("64 × 36")?;
        let preview = w
            .ctx
            .read_response(egui::Id::new("screenshot-preview"))
            .unwrap();
        w.click_at(preview.rect.center());
        w.press(egui::Key::Escape);
        w.expect("1 of 2");
        w.press(egui::Key::ArrowRight);
        w.expect("2 of 2");
        w.expect("Forest.png");
        w.press(egui::Key::Escape);
        w.expect("Caverns.png");
        w.expect("Forest.png");
        w.dock("Play");
        w.settle();
        assert!(w.app.pack_allows_play());
        assert_eq!(
            fs::read(player.child(crate::packs::state::CLIENT)?)?,
            receipt
        );
        Ok(())
    })
}

#[test]
fn personal_and_pack_updates_preserve_each_other_and_review_collisions() -> Result<()> {
    use crate::{
        job::Job,
        mods::{self, Location, Request, Store},
        packs::{
            plan::Review,
            remote::{self, Companion, Identity},
            state,
        },
    };
    use std::io::Write;
    with_paired_player(|w, base, player| {
        let web = &w.app.hub.web;
        let job = Job::default();
        let store = Store::new(player, Kind::Client);
        let release = mods::fixtures::cached(&w.app.hub.profile)?;
        let old = crate::catalog::Release {
            id: "previous".into(),
            file: "previous.jar".into(),
            number: "1".into(),
            ..release.clone()
        };
        let before = fs::read(player.child(state::CLIENT)?)?;
        store.install(&[Location::Mods], web, &old, None, &job)?;
        let request = Request {
            release,
            mc: "1.21.1".into(),
            loader: "fabric".into(),
            target: vec![Location::Mods],
            optional: vec![],
        };
        let plan = store.propose_updates(web, &[request], &job)?;
        store.apply(web, &plan, &job)?;
        assert!(!player.child("mods/previous.jar")?.exists());
        let personal = fs::read(player.child("mods/new.jar")?)?;
        assert_eq!(fs::read(player.child(state::CLIENT)?)?, before);
        let mut pair = state::read(player, Kind::Client)?
            .unwrap()
            .descriptor
            .unwrap();
        let archive = base.child("upgrade.mrpack")?;
        for collision in [true, false] {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive)?);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("modrinth.index.json", options)?;
            serde_json::to_writer(
                &mut zip,
                &serde_json::json!({
                    "formatVersion":1,"game":"minecraft","versionId":"v2","name":"Example Pack",
                    "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.12"},"files":[]
                }),
            )?;
            zip.start_file("overrides/mods/base.jar", options)?;
            zip.write_all(b"updated")?;
            if collision {
                zip.start_file("overrides/mods/new.jar", options)?;
                zip.write_all(&density::jar(20)?)?;
            }
            drop(zip.finish()?);
            let mut next = remote::local_for(&archive, Kind::Client, &job)?;
            next.source.identity = Identity::Modrinth {
                project_id: "example".into(),
                version_id: "v2".into(),
                artifact_set_digest: "ab".repeat(32),
            };
            pair.server_version = "v2".into();
            pair.source = Some(Companion::Modrinth {
                project_id: "example".into(),
                version_id: "v2".into(),
            });
            pair.artifact_sha256 = Some(next.bundle.sha256.clone());
            let update = Review::client(player, next, &pair, &[], web, &job)?;
            if collision {
                assert!(update.changes.conflicts.iter().any(|p| p == "mods/new.jar"));
                assert!(update.apply(web, &Default::default(), false, &job).is_err());
                assert_eq!(fs::read(player.child(state::CLIENT)?)?, before);
            } else {
                assert!(update.changes.conflicts.is_empty());
                update.apply(web, &Default::default(), false, &job)?;
                assert_eq!(fs::read(player.child("mods/base.jar")?)?, b"updated");
            }
            assert_eq!(fs::read(player.child("mods/new.jar")?)?, personal);
            let items = store.list(Location::Mods, &job)?;
            assert_eq!(items.iter().filter(|item| !item.managed).count(), 1);
            assert!(!state::verify(player, Kind::Client, &job)?.requires_repair());
        }
        Ok(())
    })
}

#[test]
fn paired_content_uses_the_local_pack_while_the_host_is_unavailable() -> Result<()> {
    with_paired_player(|w, _, _| {
        assert!(w.app.friend.managed);
        w.app.client_disconnected();
        w.dock("Content");
        w.expect("Included in modpack");
        w.click("Browse");
        assert_eq!(w.app.content.picker.filter.mc, "1.21.1");
        assert_eq!(w.app.content.picker.filter.loader, "fabric");
        w.click("Shaders");
        w.expect("Search");
        w.click("Modpack");
        w.expect("Reconnect to check the pack");
        assert!(
            w.app.friend.session.is_none(),
            "Browsing extras must not start a separate reconnect"
        );
        assert!(!w.app.pack_allows_play());
        Ok(())
    })
}

#[test]
fn paired_library_keeps_the_pack_and_personal_files_separate() -> Result<()> {
    with_paired_player(|w, base, player| {
        w.size = egui::vec2(980., 680.);
        w.dock("Content");
        w.expect("Mods");
        w.expect("Modpack");
        w.expect("Browse");
        w.expect("Included in modpack");
        w.click("Included in modpack");
        w.expect("Alpine Test 0001");
        w.expect("Search pack files");
        w.click("Included in modpack");
        w.click("Browse");
        assert_eq!(w.app.content.picker.filter.mc, "1.21.1");
        assert_eq!(w.app.content.picker.filter.loader, "fabric");
        assert_eq!(w.app.content.picker.filter.side, "client");
        w.click("Library");
        for (tab, folder, file) in [
            ("Mods", "mods", "extra.jar"),
            ("Shaders", "shaderpacks", "extra.zip"),
            ("Resource Packs", "resourcepacks", "extra.zip"),
        ] {
            if tab != "Mods" {
                w.click(tab);
            }
            w.expect("Browse");
            w.expect("Included in modpack");
            let path = base.child(file)?;
            fs::write(&path, density::jar(2)?)?;
            w.drop_file(path);
            w.expect("Import files");
            click_modal(w, "Import");
            let dest = format!("{folder}/{file}");
            assert!(player.child(&dest)?.is_file());
            w.expect("Choose files");
            if tab == "Mods" {
                w.expect("Alpine Test 0002");
                w.click("Disable");
                assert!(player.child("mods/extra.jar.disabled")?.is_file());
                w.click("Enable");
                w.click("Check for updates");
                w.settle();
                assert!(
                    !w.output
                        .iter()
                        .any(|(text, _)| text.contains("Use the matching client pack"))
                );
            }
        }
        w.click("Modpack");
        w.expect("Client pack ready");
        w.click("Mods");
        w.expect("Alpine Test 0002");
        assert!(w.app.pack_allows_play());
        assert!(
            !crate::packs::state::verify(player, Kind::Client, &crate::job::Job::default())?
                .requires_repair()
        );
        Ok(())
    })
}

#[test]
#[ignore = "Searches the public Modrinth catalog and downloads into an isolated paired client"]
fn paired_browse_and_install_from_modrinth() -> Result<()> {
    use crate::{
        job::Job,
        mods::{Location, Store},
        packs::state,
    };
    with_paired_player(|w, base, player| {
        let job = Job::default();
        let store = Store::new(player, Kind::Client);
        let before = fs::read(player.child(state::CLIENT)?)?;
        w.dock("Content");
        w.click("Browse");
        for (tab, search, title, location) in [
            ("Mods", "fabric api", "Fabric API", Location::Mods),
            (
                "Shaders",
                "complementary reimagined",
                "Complementary Shaders - Reimagined",
                Location::Shaders,
            ),
            (
                "Resource Packs",
                "better leaves",
                "Better Leaves",
                Location::Resources,
            ),
        ] {
            if tab != "Mods" {
                w.click(tab);
            }
            w.tick(vec![Event::Text(search.into())]);
            w.press(egui::Key::Enter);
            w.wait_for_step("Install")?;
            eprintln!("{tab}: selected the first compatible result for {title}");
            w.click("Install");
            w.wait_for_step("Installed")?;
            let rows = store.list(location, &job)?;
            let mine = rows.iter().filter(|i| !i.managed).collect::<Vec<_>>();
            assert_eq!(mine.len(), 1);
            let item = mine[0];
            ensure!(!item.project_id.is_empty() && item.enabled && !item.version_id.is_empty());
            eprintln!(
                "{} / {} / {} / {} bytes",
                item.name, item.project_id, item.version, item.bytes
            );
            if location.kind() != "mod" {
                let hits = &w.app.content.picker.result.as_ref().unwrap().hits;
                let hit = hits
                    .iter()
                    .find(|hit| hit.project_id == item.project_id)
                    .unwrap();
                assert_eq!(item.name, hit.title);
            }
            assert_eq!(fs::read(player.child(state::CLIENT)?)?, before);
            assert!(
                !base
                    .child("host")?
                    .join(location.folder())
                    .join(&item.file)
                    .exists()
            );
        }
        w.click("Library");
        w.click("Modpack");
        w.expect("Client pack ready");
        assert!(!state::verify(player, Kind::Client, &job)?.requires_repair());
        Ok(())
    })
}

#[test]
fn paired_move_belongs_beside_import_in_files_and_downloads() -> Result<()> {
    with_paired_player(|w, base, player| {
        use crate::desktop::picker::Purpose;
        use crate::profile::relocation;
        use crate::{
            job::Job,
            mods::{Location, Store},
            packs::{plan, remote, state},
        };
        let id = w.app.id();
        let folder_id = w.app.selected()?.created_folder()?;
        assert!(
            relocation::Review::inspect(&w.app.hub, &id, player.path().ancestors().last().unwrap())
                .is_err()
        );
        let web = w.app.hub.web.clone();
        let job = Job::default();
        let extra = base.child("personal.jar")?;
        let personal = density::jar(15)?;
        fs::write(&extra, &personal)?;
        Store::new(player, Kind::Client).import(&[Location::Mods], &extra, None, &job)?;
        let shot = player.dir("screenshots")?.child("Last adventure.png")?;
        image::RgbImage::new(64, 36).save(&shot)?;
        let original = fs::read(&shot)?;
        let dest = base.dir("Moved clients")?;
        let new_path = dest.path().join(player.path().file_name().unwrap());
        w.size = egui::vec2(778., 544.);
        w.dock("Connection");
        w.click("Files & downloads");
        w.expect("Import data…");
        w.expect("Move folder…");
        for button in ["Cancel", "Move folder"] {
            let picked = dest.path().to_owned();
            w.app
                .choose_directory_with(Purpose::Move, move || Some(picked));
            w.settle();
            w.expect("Move the entire profile?");
            assert!(!new_path.exists());
            assert!(player.path().is_dir());
            click_modal(w, button);
        }
        assert_eq!(w.app.id(), id);
        assert_eq!(w.app.root()?.path(), new_path);
        assert!(!player.path().exists());
        assert_eq!(w.app.hub.find(&id)?.created_folder()?, folder_id);
        assert_eq!(w.app.friend.host()?.client_id, id);
        w.expect("Open Modpack");
        w.click("Open Modpack");
        w.expect("Client pack ready");
        w.click("Mods");
        w.expect("Included in modpack");
        w.dock("Screenshots");
        w.wait_for_step("64 × 36")?;
        w.expect("Last adventure.png");
        assert_eq!(
            fs::read(new_path.join("screenshots/Last adventure.png"))?,
            original
        );
        w.dock("Play");
        assert!(w.app.pack_allows_play());
        assert_eq!(fs::read(new_path.join("options.txt"))?, b"particles:1");
        // A real pack repair after a move must use the new root, preserve the
        // player's addition, and keep it editable independently of the host.
        let moved = w.app.root()?;
        let mut selected = remote::local_for(&base.child("example.mrpack")?, Kind::Client, &job)?;
        selected.source.identity = remote::Identity::Modrinth {
            project_id: "example".into(),
            version_id: "v1".into(),
            artifact_set_digest: "cd".repeat(32),
        };
        let pair = state::read(&moved, Kind::Client)?
            .unwrap()
            .descriptor
            .unwrap();
        plan::check_layout(w.app.selected()?, &w.app.hub.instances())?;
        fs::remove_file(moved.child("mods/base.jar")?)?;
        assert!(state::verify(&moved, Kind::Client, &job)?.requires_repair());
        let repair = plan::Review::client(&moved, &selected, &pair, &[], &web, &job)?;
        assert!(repair.changes.conflicts.is_empty());
        assert!(
            repair
                .changes
                .additions
                .iter()
                .any(|name| name == "mods/base.jar")
        );
        repair.apply(&web, &Default::default(), false, &job)?;
        assert_eq!(fs::read(moved.child("mods/base.jar")?)?, b"pack");
        assert_eq!(fs::read(moved.child("mods/personal.jar")?)?, personal);
        assert!(!state::verify(&moved, Kind::Client, &job)?.requires_repair());
        assert!(!player.path().exists());
        w.app.reconnect();
        w.settle();
        w.dock("Content");
        w.expect("Alpine Test 0015");
        w.click("Disable");
        assert!(moved.child("mods/personal.jar.disabled")?.is_file());
        assert!(!state::verify(&moved, Kind::Client, &job)?.requires_repair());
        Ok(())
    })
}

#[test]
fn paired_writes_reserve_pack_files_and_mod_identities() -> Result<()> {
    use crate::{
        job::Job,
        mods::{Edit, Location, Store},
    };
    with_paired_player(|w, base, player| {
        let job = Job::default();
        let store = Store::new(player, Kind::Client);
        for target in [Location::Mods, Location::Shaders, Location::Resources] {
            let rows = store.list(target, &job)?;
            assert!(!rows.is_empty() && rows.iter().all(|i| i.managed));
            let mut stale = rows[0].clone();
            stale.managed = false;
            for action in [Edit::Toggle, Edit::Delete] {
                assert!(store.edit(&stale, action, &job).is_err());
            }
        }
        let incoming = base.child("different-filename.jar")?;
        fs::write(&incoming, density::jar(1)?)?;
        assert!(
            store
                .import(&[Location::Mods], &incoming, None, &job)
                .is_err()
        );
        fs::write(&incoming, density::jar(3)?)?;
        store.import(&[Location::Mods], &incoming, None, &job)?;
        let release = crate::mods::fixtures::cached(&w.app.hub.profile)?;
        store.install(&[Location::Mods], &w.app.hub.web, &release, None, &job)?;
        let personal = store
            .list(Location::Mods, &job)?
            .into_iter()
            .filter(|i| !i.managed)
            .collect::<Vec<_>>();
        assert_eq!(personal.len(), 2);
        store.edit_many(&personal, Edit::Delete, &job)?;
        assert_eq!(store.list(Location::Mods, &job)?.len(), 2);
        fs::remove_file(player.child("mods/base.jar")?)?;
        let reserved = base.child("BASE.jar")?;
        fs::write(&reserved, density::jar(4)?)?;
        assert!(
            store
                .import(&[Location::Mods], &reserved, None, &job)
                .is_err()
        );
        assert!(!player.child("mods/base.jar")?.exists());
        Ok(())
    })
}
