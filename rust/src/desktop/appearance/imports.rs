use super::*;
use crate::{
    desktop::data_import::Dialog,
    folder_import::{Group, Review},
    job::Job,
    storage::Root,
};
use std::fs;

fn save(base: &Root, name: &str, old: bool) -> Result<()> {
    let world = base.dir(name)?;
    let nbt = fastnbt::to_bytes(
        &serde_json::json!({"Data":{"Version":{"Name":"1.21.1"},"version":19133}}),
    )?;
    fs::write(world.child("level.dat")?, nbt)?;
    fs::write(world.dir("playerdata")?.child("player.dat")?, vec![1; 8192])?;
    fs::write(
        world.dir("region")?.child("r.0.0.mca")?,
        vec![u8::from(old); 1 << 20],
    )?;
    Ok(())
}

pub(super) fn prepare(app: &mut Desktop, base: &Root, name: &str) -> Result<()> {
    if name == "import-choose" || name == "import-retry" {
        let error=(name=="import-retry").then(||"This folder is for Minecraft 1.20.1. Choose a 1.21.1 folder or create a 1.20.1 profile.".into());
        app.data_import = Some(Dialog::Choose(error));
        return Ok(());
    }
    let item = app.selected()?;
    let server = item.kind == Kind::Server;
    let target = item.root()?;
    ensure!(target.path().starts_with(base.path()));
    let source = base.dir(if server {
        "Alpine Adventure Server"
    } else {
        "Alpine Adventure - Previous"
    })?;
    if server {
        save(&source, "world", true)?;
        save(&target, "world", false)?;
        fs::write(source.child("server.properties")?, "level-name=world\n")?;
    } else {
        fs::write(source.child("instance.json")?,br#"{"id":"1.21.1","launcher":{"version":"2.0.2","loaderVersion":{"type":"fabric","version":"0.16.5"}}}"#)?;
        save(&source, "saves/Highland Village", true)?;
        fs::write(source.child("options.txt")?, b"clouds:false")?;
        for i in 0..9 {
            fs::write(
                source
                    .dir("XaeroWaypoints")?
                    .child(&format!("points-{i}.txt"))?,
                vec![42; 648],
            )?;
        }
        fs::write(
            source.dir("resourcepacks")?.child("Winter skies.zip")?,
            vec![22; 468000],
        )?;
        fs::write(source.dir("config")?.child("trails.txt")?, b"restored")?;
    }
    let config = source.dir("config")?;
    for key in [
        "appleskin.json",
        "cloth-config.json",
        "crafting.toml",
        "foliage.toml",
        "maps.json",
        "minimap.txt",
        "storage.toml",
        "travel.json",
    ] {
        fs::write(config.child(key)?, vec![32; 2080])?;
    }
    let job = Job::default();
    let mut plan = Review::inspect(&app.hub, &item.id, None, source.path(), &job)?;
    let mut detail = None;
    if name == "import-details" {
        let index = plan
            .groups
            .iter()
            .position(|s| s.kind == Group::Config)
            .unwrap();
        plan.groups[index].toggle(2);
        detail = Some(index);
    }
    if name == "import-overwrite" {
        plan.groups
            .iter_mut()
            .find(|s| s.kind == Group::ReplaceWorlds)
            .unwrap()
            .select_all(true);
    }
    app.data_import = Some(if name == "import-saved" {
        Dialog::Saved(plan.apply(&app.hub, None, &job)?)
    } else {
        Dialog::Review {
            plan: Box::new(plan),
            detail,
            confirmed: false,
        }
    });
    Ok(())
}

#[test]
fn import_actions_are_visible_on_small_windows() -> Result<()> {
    for (name, expected) in [
        ("import-setup", "Install, then import"),
        ("import-join", "Import data after setup"),
        ("import-choose", "Choose folder"),
        ("import-selection", "Import data"),
        ("import-details", "Done"),
        ("import-overwrite", "Import data"),
        ("import-saved", "Done"),
        ("import-retry", "Choose folder"),
    ] {
        let shot = frame(name, 900, 620)?;
        let button = shot.label(expected);
        assert!(
            button.top() > 0.
                && button.bottom() < 620.
                && button.left() > 0.
                && button.right() < 900.,
            "{name}: {button:?}"
        );
    }
    Ok(())
}
