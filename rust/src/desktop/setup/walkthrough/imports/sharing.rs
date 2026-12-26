//! Two independent object stores and a real, local HTTPS invite. The sample
//! project has no online release. A successful review must use the host copy.
use super::*;
use crate::control::{Client, Source};

#[test]
fn pack_sharing_client_update_needs_no_file_decisions_and_search_is_optional() -> Result<()> {
    with_pairing(true, |w, _, player| {
        let mut old = w.app.friend.info["clientModpack"].clone();
        old["serverVersion"] = "v0".into();
        old["serverFingerprint"] = "de".repeat(32).into();
        old["source"]["versionId"] = "v0".into();
        let local = "config/graphics/state.json";
        fs::write(
            player.dir("config/graphics")?.child("state.json")?,
            b"custom",
        )?;
        crate::storage::write_json(
            &player.child(crate::packs::state::CLIENT)?,
            &serde_json::json!({
                "schemaVersion":1, "descriptor":old,"optionalFileIds":[],
                "entries":[{"path":local,"pathKey":local,"sha256":"01".repeat(32),"size":"6","policy":"managed"}]
            }),
        )?;
        w.app.reconnect();
        w.settle();
        w.click("Switch to server");
        w.click("Download & review");
        w.expect("Keeping 1 local edit");
        w.expect("Update client pack");
        assert!(
            !w.output
                .iter()
                .any(|(t, _)| t == "Keep mine" || t.starts_with("Additions ("))
        );
        w.click("Review files");
        w.expect("Keep mine");
        w.click("Search files");
        w.tick(vec![Event::Text("BaSE.JAR".into())]);
        w.tick(vec![]);
        w.expect("mods/base.jar");
        assert!(!w.output.iter().any(|(t, _)| t == "Keep mine"));
        w.click("Done");
        w.click("Update client pack");
        w.settle();
        assert_eq!(fs::read(player.child(local)?)?, b"custom");
        assert_eq!(fs::read(player.child("mods/base.jar")?)?, b"pack");
        Ok(())
    })
}

#[test]
fn pack_sharing_uses_the_selected_host_before_the_first_install() -> Result<()> {
    with_pairing(true, |w, base, player| {
        let hash = w.app.friend.info["clientModpack"]["artifactSha256"]
            .as_str()
            .unwrap()
            .to_owned();
        let cached = base.child(&format!("launcher/cache/objects/{hash}"))?;
        assert!(!cached.exists());
        w.expect("Switch to server");
        w.click("Switch to server");
        w.expect("Switch to Modrinth");
        assert_eq!(
            Client::load(player)?.download_preferences.primary_source,
            Source::Server
        );
        w.click("Download & review");
        w.expect("Review changes");
        assert_eq!(fs::read(cached)?, fs::read(base.child("example.mrpack")?)?);
        assert!(!player.child("mods/base.jar")?.exists());
        w.click("Install client pack");
        w.wait_for_step("Choose folder")?;
        click_modal(w, "Cancel");
        assert_eq!(fs::read(player.child("mods/base.jar")?)?, b"pack");
        w.dock("Connection");
        w.click("Files & downloads");
        w.expect("Shared file downloads");
        w.expect("Server");
        Ok(())
    })
}

#[test]
fn pack_sharing_respects_live_refusal_and_explains_a_missing_copy() -> Result<()> {
    with_pairing(true, |w, base, player| {
        let host = base.dir("host")?;
        let mut cfg = Server::load(&host)?;
        let hash = w.app.friend.info["clientModpack"]["artifactSha256"]
            .as_str()
            .unwrap()
            .to_owned();
        let source = base.child(&format!("keys/cache/objects/{hash}"))?;
        w.click("Switch to server");
        cfg.allow_server_downloads = false;
        cfg.save(&host)?;
        w.click("Download & review");
        assert!(
            !w.output
                .iter()
                .any(|(text, _)| text == "Install client pack")
        );
        assert!(
            !base
                .child(&format!("launcher/cache/objects/{hash}"))?
                .exists()
        );
        w.dock("Connection");
        w.click("Files & downloads");
        w.expect("Direct downloads are off for this server.");
        assert_eq!(
            Client::load(player)?.download_preferences.primary_source,
            Source::Server
        );
        cfg.allow_server_downloads = true;
        cfg.save(&host)?;
        fs::remove_file(&source)?;
        w.app.reconnect();
        w.settle();
        assert!(!w.output.iter().any(|(s, _)| s == "Switch to server"));
        w.expect("The host has no saved client pack.");
        assert_eq!(
            Client::load(player)?.download_preferences.primary_source,
            Source::Server
        );
        Ok(())
    })
}

#[test]
fn gallery_actions_confirm_the_selected_screenshot_and_cancel_without_writing() -> Result<()> {
    with_paired_player(|w, _, player| {
        w.size = egui::vec2(778., 544.);
        let path = player.dir("screenshots")?.child("Mountains.png")?;
        image::RgbImage::new(65, 30).save(&path)?;
        let expected = fs::read(&path)?;
        w.dock("Screenshots");
        w.wait_for_step("65 × 30")?;
        w.click("Copy image");
        assert_eq!(
            w.copied_image.take().context("No image on copy")?.size,
            [65, 30]
        );
        w.click("Delete");
        w.expect("Delete screenshot?");
        click_modal(w, "Cancel");
        assert_eq!(fs::read(&path)?, expected);
        w.press(egui::Key::Delete);
        w.expect("Delete screenshot?");
        image::RgbImage::new(83, 33).save(&path)?;
        let replaced = fs::read(&path)?;
        click_modal(w, "Move to Recycle Bin");
        w.settle();
        assert_eq!(fs::read(&path)?, replaced);
        Ok(())
    })
}
