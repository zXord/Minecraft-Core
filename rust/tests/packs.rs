use anyhow::Result;
use minecraft_core::{
    backup::{self, Scope},
    job::Job,
    net::Web,
    packs::{
        companion::Descriptor,
        input,
        plan::{self, Action, Decision, Decisions, Review, ServerOptions},
        remote::{self, Companion, Identity, Source},
        state,
    },
    profile::{Kind, Server},
    storage::{Root, read_json, write_json},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::{
    fs::{self, File},
    io::Write,
};

#[path = "fixtures/pack.rs"]
mod pack;
use pack::*;
#[test]
fn upgrade_uses_updated_gameplay_defaults_and_keeps_private_and_personal_edits() -> Result<()> {
    for kind in [Kind::Server, Kind::Client] {
        let tmp = tempfile::tempdir()?;
        let game = Root::create(&tmp.path().join("game"))?;
        let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
        if kind == Kind::Client {
            client_runtime(&game)?;
        } else {
            fixture(&game)?;
        }
        let job = Job::default();
        let review_version = |version: &str, files: &[(&str, &str)]| -> Result<Review> {
            let path = tmp.path().join(format!("{version}.mrpack"));
            create(&path, version, files)?;
            if kind == Kind::Server {
                return review(&game, &path, &web);
            }
            let pack = selected_client(&path, &job)?;
            let mut pair = descriptor(pack.bundle.sha256.clone())?;
            pair.server_version = version.to_owned();
            Review::client(&game, pack, &pair, &[], &web, &job)
        };
        let settings = [
            "config/industry.yaml",
            "config/factories-common.toml",
            "config/chapters/changed.snbt",
            "defaultconfigs/plant-server.toml",
        ];
        let personal = [
            "config/sound/client.properties",
            "config/music/player-volumes.properties",
            "config/view-client.toml",
            "config/maps/profiles/home.cfg",
            "config/private/token.json",
            "config/credentials.toml",
            "config/game/controls.cfg",
            "config/saved.yaml",
            "mods/tuned.jar",
        ];
        let mut old = settings
            .iter()
            .chain(personal.iter())
            .map(|&p| (p, "old"))
            .collect::<Vec<_>>();
        old.push(("config/removed.snbt", "old"));
        let first = review_version("1", &old)?;
        first.apply(&web, &Decisions::new(), false, &job)?;
        for (path, _) in &old {
            fs::write(game.child(path)?, b"edited")?;
        }
        fs::write(game.child("config/personal.toml")?, b"personal")?;
        let mut new = settings
            .iter()
            .chain(personal.iter())
            .map(|&p| {
                (
                    p,
                    if p == "config/saved.yaml" {
                        "old"
                    } else {
                        "new"
                    },
                )
            })
            .collect::<Vec<_>>();
        new.push(("config/personal.toml", "default"));
        let next = review_version("2", &new)?;
        let choices = next.recommended_choices();
        next.validate_choices(&choices)?;
        for p in settings {
            assert_eq!(choices[p], Decision::UsePack, "{p}");
        }
        for p in personal {
            assert_eq!(choices[p], Decision::KeepMine, "{p}");
        }
        assert_eq!(choices["config/personal.toml"], Decision::KeepMine);
        assert_eq!(choices["config/removed.snbt"], Decision::KeepMine);
        let point = next.apply(&web, &choices, false, &job)?;
        if kind == Kind::Server {
            assert!(point.is_some());
        } else {
            let prior = game.child(".minecraft-core-state/previous-settings")?;
            let versions = fs::read_dir(&prior)?.collect::<std::io::Result<Vec<_>>>()?;
            assert_eq!(versions.len(), 1);
            for p in settings {
                assert_eq!(fs::read(versions[0].path().join(p))?, b"edited");
            }
        }
        for p in settings {
            assert_eq!(fs::read(game.child(p)?)?, b"new");
        }
        for p in personal {
            assert_eq!(fs::read(game.child(p)?)?, b"edited");
        }
        assert_eq!(fs::read(game.child("config/personal.toml")?)?, b"personal");
        assert_eq!(fs::read(game.child("config/removed.snbt")?)?, b"edited");
        // Keeping an edit is not a new pack baseline. A later release
        // must distinguish an unchanged default from an upstream change.
        let third = review_version("3", &new)?;
        let choices = third.recommended_choices();
        assert_eq!(choices["config/saved.yaml"], Decision::KeepMine);
        assert_eq!(choices["config/personal.toml"], Decision::KeepMine);
        third.apply(&web, &choices, false, &job)?;
        for (name, value) in &mut new {
            if matches!(*name, "config/saved.yaml" | "config/personal.toml") {
                *value = "updated";
            }
        }
        let fourth = review_version("4", &new)?;
        let choices = fourth.recommended_choices();
        assert_eq!(choices["config/saved.yaml"], Decision::UsePack);
        assert_eq!(choices["config/personal.toml"], Decision::KeepMine);
        fourth.apply(&web, &choices, false, &job)?;
        assert_eq!(fs::read(game.child("config/saved.yaml")?)?, b"updated");
        assert_eq!(fs::read(game.child("config/personal.toml")?)?, b"personal");
    }
    Ok(())
}

#[test]
fn client_repair_restores_a_broken_managed_jar_and_retains_edits_and_untracked_files() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let game = Root::create(&tmp.path().join("game"))?;
    client_runtime(&game)?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let job = Job::default();
    let archive = tmp.path().join("pack.mrpack");
    create(
        &archive,
        "1",
        &[
            ("mods/base.jar", "healthy"),
            ("config/base.yaml", "default"),
        ],
    )?;
    let pack = selected_client(&archive, &job)?;
    let pair = descriptor(pack.bundle.sha256.clone())?;
    let review = || Review::client(&game, &pack, &pair, &[], &web, &job);
    review()?.apply(&web, &Decisions::new(), false, &job)?;
    fs::write(game.child("mods/base.jar")?, b"damaged")?;
    fs::write(game.child("mods/custom.jar")?, b"my mod")?;
    fs::write(game.child("config/base.yaml")?, b"my edit")?;
    let repair = review()?;
    let decisions = repair.recommended_choices();
    assert_eq!(decisions["mods/base.jar"], Decision::UsePack);
    assert_eq!(decisions["config/base.yaml"], Decision::KeepMine);
    repair.apply(&web, &decisions, false, &job)?;
    assert_eq!(fs::read(game.child("mods/base.jar")?)?, b"healthy");
    assert_eq!(fs::read(game.child("mods/custom.jar")?)?, b"my mod");
    assert_eq!(fs::read(game.child("config/base.yaml")?)?, b"my edit");
    let base = game.child(".minecraft-core-state/previous-settings")?;
    let recovered = fs::read_dir(&base)?.next().unwrap()?.path();
    assert_eq!(fs::read(recovered.join("mods/base.jar"))?, b"damaged");
    assert_eq!(
        review()?.recommended_choices()["config/base.yaml"],
        Decision::KeepMine
    );
    Ok(())
}

#[test]
fn upgrade_ignores_only_proven_newline_changes_and_rechecks_before_writing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let game = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&game)?;
    let path = tmp.path().join("pack.mrpack");
    let old = [
        ("config/chapters/old.snbt", "line\n"),
        ("config/chapters/book.snbt", "line\n"),
        ("other/outside.toml", "a = 1\r\n"),
        ("config/real.toml", "b = 1\n"),
        ("config/obsolete.json", "{}\n"),
        ("mods/binary.jar", "line\n"),
    ];
    let job = Job::default();
    create(&path, "1", &old)?;
    review(&game, &path, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    for (p, v) in old {
        let local = v.replace("\r\n", "\n");
        fs::write(
            game.child(p)?,
            if local == v {
                v.replace('\n', "\r\n")
            } else {
                local
            },
        )?;
    }
    fs::write(game.child("config/real.toml")?, "b = 42\r\n")?;
    fs::write(game.child("config/obsolete.json")?, "{\"custom\":true}\n")?;
    create(
        &path,
        "2",
        &[
            ("config/chapters/book.snbt", "new\n"),
            ("other/outside.toml", "a = 2\r\n"),
            ("config/real.toml", "b = 2\n"),
            ("mods/binary.jar", "incoming"),
        ],
    )?;
    let reviewed = review(&game, &path, &web)?;
    assert_eq!(reviewed.changes.removals, ["config/chapters/old.snbt"]);
    assert_eq!(
        reviewed.changes.replacements,
        ["config/chapters/book.snbt", "other/outside.toml"]
    );
    assert_eq!(
        reviewed.changes.conflicts,
        [
            "config/obsolete.json",
            "config/real.toml",
            "mods/binary.jar"
        ]
    );
    let keep: Decisions = reviewed
        .changes
        .conflicts
        .iter()
        .cloned()
        .map(|p| (p, Decision::KeepMine))
        .collect();
    let chapter = game.child("config/chapters/old.snbt")?;
    fs::write(&chapter, "actual edit")?;
    assert!(reviewed.apply(&web, &keep, false, &job).is_err());
    assert_eq!(fs::read(&chapter)?, b"actual edit");
    fs::write(&chapter, "line\r\n")?;
    reviewed.apply(&web, &keep, false, &job)?;
    assert!(!chapter.exists());
    assert_eq!(
        fs::read(game.child("config/chapters/book.snbt")?)?,
        b"new\n"
    );
    assert_eq!(fs::read(game.child("config/real.toml")?)?, b"b = 42\r\n");
    assert_eq!(
        fs::read(game.child("config/obsolete.json")?)?,
        b"{\"custom\":true}\n"
    );
    Ok(())
}

#[test]
fn review_checks_the_bytes_again_honors_conflicts_and_preserves_seeded_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    root.dir("mods")?;
    root.dir("world")?;
    fs::write(root.child("mods/personal.jar")?, b"mine")?;
    fs::write(root.child("world/level.dat")?, b"save")?;
    let path = tmp.path().join("source.mrpack");
    create(
        &path,
        "v1",
        &[
            ("mods/personal.jar", "pack"),
            ("mods/new.jar", "abc"),
            ("world/level.dat", "seed"),
            ("server.properties", "motd=replace\n"),
        ],
    )?;
    let job = Job::default();
    let first = review(&root, &path, &web)?;
    assert_eq!(first.changes.conflicts, ["mods/personal.jar"]);
    assert_eq!(first.changes.additions, ["mods/new.jar"]);
    assert_eq!(first.changes.preserved.len(), 2);
    assert!(first.apply(&web, &Decisions::new(), false, &job).is_err());
    let decisions = Decisions::from([("mods/personal.jar".to_string(), Decision::KeepMine)]);
    fs::write(root.child("mods/personal.jar")?, b"changed")?;
    assert!(first.apply(&web, &decisions, false, &job).is_err());
    assert!(!root.child("mods/new.jar")?.exists());
    let second = review(&root, &path, &web)?;
    second.apply(&web, &decisions, false, &job)?;
    assert_eq!(fs::read(root.child("mods/personal.jar")?)?, b"changed");
    assert_eq!(fs::read(root.child("world/level.dat")?)?, b"save");
    assert!(fs::read_to_string(root.child("server.properties")?)?.contains("motd=keep"));
    assert!(state::active(&root, Kind::Server)?);
    let check = state::verify(&root, Kind::Server, &job)?;
    assert!(check.modified.is_empty() && check.absent.is_empty());
    assert!(check.preserved.iter().any(|s| s == "mods/personal.jar"));
    Ok(())
}

#[test]
fn switching_to_an_older_server_pack_requires_world_review_and_can_be_reversed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("server"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let job = Job::default();
    let no = Decisions::new();
    fixture(&root)?;
    let path = tmp.path().join("release.mrpack");
    create(&path, "v2", &[("mods/a.jar", "new release")])?;
    review(&root, &path, &web)?.apply(&web, &no, false, &job)?;
    let world = root.dir("world")?.child("level.dat")?;
    let personal = root.child("mods/extra.jar")?;
    fs::write(&world, b"my world")?;
    fs::write(&personal, b"custom")?;
    let installed = state::read(&root, Kind::Server)?.unwrap().fingerprint()?;
    create(&path, "v1", &[("mods/a.jar", "previous release")])?;
    let mut plan = review(&root, &path, &web)?;
    assert!(
        plan.select_change("wrong previous pack", Action::Downgrade)
            .is_err()
    );
    plan.select_change(&installed, Action::Downgrade)?;
    assert!(plan.retained_world_risk);
    assert!(plan.apply(&web, &no, false, &job).is_err());
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"new release");
    let point = plan
        .apply(&web, &no, true, &job)?
        .expect("restore point before downgrade");
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"previous release");
    assert_eq!(fs::read(&world)?, b"my world");
    assert_eq!(fs::read(&personal)?, b"custom");
    assert_eq!(state::history(&root)?[0]["action"], "Downgrade");
    plan::rollback(&root, &point.name, &job)?;
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"new release");
    assert_eq!(fs::read(&world)?, b"my world");
    assert_eq!(fs::read(&personal)?, b"custom");
    Ok(())
}

#[test]
#[ignore = "Creates 65,536 tiny map files, then verifies a pack update, rollback and undo"]
fn large_map_survives_a_pack_update_and_rollback() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let path = tmp.path().join("source.mrpack");
    let job = Job::default();
    let no = Decisions::new();
    fixture(&root)?;
    create(&path, "v1", &[("mods/a.jar", "one")])?;
    review(&root, &path, &web)?.apply(&web, &no, false, &job)?;
    let world = root.dir("world")?;
    let data = world.dir("map")?;
    let level = world.child("level.dat")?;
    fs::write(&level, b"before")?;
    for x in 0..256u32 {
        let row = data.dir(&x.to_string())?;
        for z in 0..256u32 {
            fs::write(
                row.path().join(format!("tile-{z}.dat")),
                (256 * x + z).to_le_bytes(),
            )?;
        }
    }
    create(&path, "v2", &[("mods/a.jar", "two")])?;
    let point = review(&root, &path, &web)?
        .apply(&web, &no, false, &job)?
        .expect("Missing pre-update restore point");
    let manifest = root
        .child(&format!("backups/{}", point.name))?
        .with_extension("json");
    println!(
        "MAP entries=65536 manifest_bytes={}",
        manifest.metadata()?.len()
    );
    assert!(manifest.metadata()?.len() > 8 << 20);
    assert!(backup::list(&root)?.contains(&point));
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"two");
    let tile = data.child("255/tile-255.dat")?;
    fs::write(&level, b"after")?;
    fs::write(&tile, b"changed")?;
    let undo = plan::rollback(&root, &point.name, &job)?.expect("Missing undo");
    assert_eq!(fs::read(&level)?, b"before");
    assert_eq!(fs::read(&tile)?, 65535u32.to_le_bytes());
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"one");
    plan::rollback(&root, &undo.name, &job)?;
    assert_eq!(fs::read(level)?, b"after");
    assert_eq!(fs::read(tile)?, b"changed");
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"two");
    Ok(())
}

#[test]
fn updates_are_rollbackable_uninstall_is_scoped_and_detach_keeps_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    let path = tmp.path().join("source.mrpack");
    let job = Job::default();
    let no = Decisions::new();
    create(
        &path,
        "v1",
        &[("mods/a.jar", "one"), ("config/old.txt", "old")],
    )?;
    review(&root, &path, &web)?.apply(&web, &no, false, &job)?;
    fs::write(root.child("mods/manual.jar")?, b"keep")?;
    create(
        &path,
        "v2",
        &[("mods/a.jar", "two"), ("config/new.txt", "new")],
    )?;
    let plan = review(&root, &path, &web)?;
    assert_eq!(plan.action, Action::Update);
    assert_eq!(plan.changes.replacements, ["mods/a.jar"]);
    assert_eq!(plan.changes.removals, ["config/old.txt"]);
    let backup = plan.apply(&web, &no, false, &job)?.unwrap();
    assert!(!root.child("config/old.txt")?.is_file());
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"two");
    assert!(backup::restore(&root, &backup.name, Scope::Full, &job).is_err());
    let mut settings = Server::load(&root)?;
    settings.allow_server_downloads = false;
    settings.save(&root)?;
    let revision = settings.content_revision;
    let safety = plan::rollback(&root, &backup.name, &job)?.expect("save the outgoing version");
    assert!(!Server::load(&root)?.allow_server_downloads);
    let history = state::history(&root)?;
    assert_eq!(history[0]["action"], "Rollback");
    assert_eq!(history[1]["action"], "Update");
    assert_eq!(history[0]["restorePoint"], backup.name);
    assert_eq!(history[0]["safetyPoint"], safety.name);
    assert_eq!(safety.trigger, "pre-update");
    assert_ne!(history[0]["restorePointId"], history[1]["restorePointId"]);
    assert!(Server::load(&root)?.content_revision > revision);
    assert_eq!(
        state::read(&root, Kind::Server)?.unwrap().revision,
        Server::load(&root)?.content_revision
    );
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"one");
    assert!(root.child("config/old.txt")?.is_file());
    assert_eq!(fs::read(root.child("mods/manual.jar")?)?, b"keep");
    // A rollback is itself reversible. Changing direction keeps the audit
    // sequence and every earlier verified point available for selection.
    plan::rollback(&root, &safety.name, &job)?;
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"two");
    assert_eq!(fs::read(root.child("config/new.txt")?)?, b"new");
    assert!(!root.child("config/old.txt")?.exists());
    plan::rollback(&root, &backup.name, &job)?;
    assert_eq!(fs::read(root.child("mods/a.jar")?)?, b"one");
    let updated = state::history(&root)?;
    assert_eq!(&updated[2..], history);
    assert_eq!(
        updated[0]["sequence"].as_u64(),
        Some(history.len() as u64 + 2)
    );
    Review::remove(&root, Kind::Server, false, &job)?.apply(&web, &no, false, &job)?;
    assert!(!state::active(&root, Kind::Server)?);
    assert!(root.child("mods/a.jar")?.exists());
    let v2 = review(&root, &path, &web)?;
    v2.apply(
        &web,
        &Decisions::from([("mods/a.jar".into(), Decision::UsePack)]),
        false,
        &job,
    )?;
    Review::remove(&root, Kind::Server, true, &job)?.apply(&web, &no, false, &job)?;
    assert!(!root.child("mods/a.jar")?.exists());
    assert!(root.child("mods/manual.jar")?.exists() && root.child("config/old.txt")?.exists());
    assert!(state::history(&root)?.len() >= 3);
    Ok(())
}

#[test]
fn repair_stops_before_review_when_an_older_install_used_unknown_file_choices() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("server"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    let job = Job::default();
    let path = tmp.path().join("source.mrpack");
    create(&path, "v1", &[("mods/release.jar", "published")])?;
    review(&root, &path, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    let header = root.child(minecraft_core::install::MANAGED)?;
    let mut record: Value = read_json(&header)?;
    record["selectedOptionalFiles"] = json!(["manual-retired"]);
    write_json(&header, &record)?;
    let error = plan::repair_selection(&root, &web, Some(&path), &job)
        .err()
        .expect("unknown file choices cannot be replayed safely");
    assert!(error.to_string().contains("file choices"), "{error:#}");
    assert_eq!(read_json::<Value>(&header)?, record);
    assert_eq!(fs::read(root.child("mods/release.jar")?)?, b"published");
    Ok(())
}

fn client_runtime(root: &Root) -> Result<()> {
    fixture(root)?;
    root.dir("versions/1.21.1")?;
    fs::write(root.child("versions/1.21.1/1.21.1.jar")?, b"game")?;
    write_json(
        &root.child("versions/1.21.1/1.21.1.json")?,
        &json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}),
    )?;
    Ok(())
}

fn selected_client(file: &std::path::Path, job: &Job) -> Result<remote::Selected> {
    let bundle = input::inspect(file, Kind::Client, job)?;
    let source = Source {
        identity: Identity::Modrinth {
            project_id: "abc".into(),
            version_id: "v1".into(),
            artifact_set_digest: "ab".repeat(32),
        },
        title: "Example".into(),
        version: "1.0".into(),
        meta: Default::default(),
    };
    Ok(remote::Selected { bundle, source })
}

fn descriptor(digest: String) -> Result<Descriptor> {
    Ok(Descriptor {
        schema_version: 1,
        status: "ready".into(),
        server_fingerprint: "ff".repeat(32),
        server_version: "1.0".into(),
        source: Some(Companion::Modrinth {
            project_id: "abc".into(),
            version_id: "v1".into(),
        }),
        runtime: Some(runtime()?),
        artifact_sha256: Some(digest),
    })
}

#[test]
fn upgrade_uses_a_proven_repaired_default_from_an_older_keep_all_client() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let game = Root::create(&tmp.path().join("game"))?;
    client_runtime(&game)?;
    let profile = Root::create(&tmp.path().join("launcher"))?;
    let web = Web::new(&profile)?;
    let job = Job::default();
    let original = tmp.path().join("before.mrpack");
    let updated = tmp.path().join("after.mrpack");
    let names = [
        "config/energy.yaml",
        "config/edited.yaml",
        "config/personal-client.toml",
    ];
    create(&original, "old", &names.map(|p| (p, "old default")))?;
    create(&updated, "new", &names.map(|p| (p, "new default")))?;
    let review = |archive: &std::path::Path| -> Result<Review> {
        let pack = selected_client(archive, &job)?;
        let pair = descriptor(pack.bundle.sha256.clone())?;
        Review::client(&game, pack, &pair, &[], &web, &job)
    };
    review(&original)?.apply(&web, &Decisions::new(), false, &job)?;
    let path = game.child(state::CLIENT)?;
    let mut record: Value = read_json(&path)?;
    let digest = record["descriptor"]["artifactSha256"]
        .as_str()
        .unwrap()
        .to_owned();
    for row in record["entries"].as_array_mut().unwrap() {
        row["preserved"] = json!(true);
        row["sha256"] = json!("ac".repeat(32));
    }
    write_json(&path, &record)?;
    fs::write(game.child(names[1])?, b"local edit")?;
    let cached = profile.child(&format!("cache/objects/{digest}"))?;
    let keep = || -> Result<()> {
        let choices = review(&updated)?.recommended_choices();
        for p in names {
            assert_eq!(choices[p], Decision::KeepMine);
        }
        Ok(())
    };
    keep()?;
    fs::copy(&updated, &cached)?;
    keep()?;
    fs::copy(&original, &cached)?;
    let next = review(&updated)?;
    let choices = next.recommended_choices();
    assert_eq!(choices[names[0]], Decision::UsePack);
    assert_eq!(choices[names[1]], Decision::KeepMine);
    assert_eq!(choices[names[2]], Decision::KeepMine);
    next.apply(&web, &choices, false, &job)?;
    assert_eq!(fs::read(game.child(names[0])?)?, b"new default");
    assert_eq!(fs::read(game.child(names[1])?)?, b"local edit");
    assert_eq!(fs::read(game.child(names[2])?)?, b"old default");
    Ok(())
}

/// End-to-end replay of two cached, self-contained client archives using a
/// disposable instance. No player account, saves or running server required.
#[test]
#[ignore = "Requires two archive paths, a matching runtime and a directory of edited configs"]
fn replay_client_upgrade_with_edited_gameplay_settings() -> Result<()> {
    use minecraft_core::{archive, client, install, storage};
    use std::path::PathBuf;
    use std::time::Instant;
    let path = |name| std::env::var(name).map(PathBuf::from);
    let tmp = tempfile::tempdir()?;
    let game = Root::create(&tmp.path().join("instance"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let job = Job::default();
    let source = Root::open(&path("MC_QA_RUNTIME_FOLDER")?)?;
    for dir in [
        "versions",
        "libraries",
        "assets/log_configs",
        "assets/indexes",
        "java",
    ] {
        let tree = Root::open(&source.child(dir)?)?;
        for (name, file) in archive::files(&tree, |_| true, &job)? {
            let dest = game.child(&format!("{dir}/{name}"))?;
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::copy(file, dest)?;
        }
    }
    let install = |env, version: &str| -> Result<Review> {
        let pack = selected_client(&path(env)?, &job)?;
        let digest = pack.bundle.sha256.clone();
        let mut pair = descriptor(digest.clone())?;
        pair.runtime = pack.bundle.runtime.clone();
        let rt = pair.runtime.as_ref().unwrap();
        assert!(client::installed(&game, rt)?.is_some());
        assert!(install::java_path(&game, rt.java_major)?.is_some());
        pair.server_version = version.to_owned();
        eprintln!("Reviewing {version}: {digest}");
        Review::client(&game, pack, &pair, &[], &web, &job)
    };
    let start = Instant::now();
    let first = install("MC_QA_OLD_CLIENT_ARCHIVE", "1")?;
    first.install(&web, &Decisions::new(), Default::default(), &job)?;
    drop(first);
    let old = state::read(&game, Kind::Client)?.unwrap();
    eprintln!(
        "First install: {} entries in {:?}",
        old.entries.len(),
        start.elapsed()
    );
    let edits = Root::open(&path("MC_QA_EDITED_CONFIGS")?)?;
    let mut restored = Vec::new();
    for name in std::env::var("MC_QA_EDITED_NAMES")?.split(';') {
        let p = format!("config/{}", storage::simple_name(name)?);
        assert!(old.entries.contains_key(&p.to_lowercase()));
        let data = fs::read(edits.child(name)?)?;
        fs::write(game.child(&p)?, &data)?;
        restored.push((p, data));
    }
    // Simulate a Windows first run across a larger set of untouched configs.
    let mut rewrites = 0;
    for item in old
        .entries
        .values()
        .filter(|e| e.path.starts_with("config/") && e.path.ends_with(".toml"))
    {
        if restored.iter().any(|(p, _)| p == &item.path) {
            continue;
        }
        let file = game.child(&item.path)?;
        if let Ok(s) = fs::read_to_string(&file)
            && s.contains('\n')
            && !s.contains('\r')
        {
            fs::write(file, s.replace('\n', "\r\n"))?;
            rewrites += 1;
        }
    }
    let start = Instant::now();
    let next = install("MC_QA_NEW_CLIENT_ARCHIVE", "2")?;
    let choices = next.recommended_choices();
    next.validate_choices(&choices)?;
    eprintln!(
        "{rewrites} newline rewrites, {} additions, {} removals, {} replacements, {} local edits, 0 manual choices",
        next.changes.additions.len(),
        next.changes.removals.len(),
        next.changes.replacements.len(),
        choices.len()
    );
    for (p, _) in &restored {
        assert!(
            choices.get(p) == Some(&Decision::UsePack) || next.changes.replacements.contains(p)
        );
    }
    next.install(&web, &choices, Default::default(), &job)?;
    eprintln!("Update with review: {:?}", start.elapsed());
    let current = state::read(&game, Kind::Client)?.unwrap();
    for (p, data) in &restored {
        let entry = &current.entries[&p.to_lowercase()];
        assert!(!entry.preserve && entry.hash != old.entries[&p.to_lowercase()].hash);
        assert_eq!(storage::sha256(&game.child(p)?)?, entry.hash);
        eprintln!("Updated {} to {}", p, entry.hash);
        if choices.contains_key(p) {
            let folder = game.child(".minecraft-core-state/previous-settings")?;
            assert!(
                fs::read_dir(folder)?
                    .any(|r| fs::read(r.unwrap().path().join(p)).ok().as_ref() == Some(data))
            );
        }
    }
    let result = state::verify(&game, Kind::Client, &job)?;
    eprintln!(
        "Verified {} entries. {} absent, {} modified.",
        result.checked,
        result.absent.len(),
        result.modified.len()
    );
    assert!(!result.requires_repair() && result.runtime_error.is_none());
    Ok(())
}

#[test]
fn new_client_reviews_paths_before_the_pack_download_and_rechecks_on_install() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("client"))?;
    client_runtime(&root)?;
    let profile = Root::create(&tmp.path().join("profile"))?;
    let web = Web::new(&profile)?;
    let file = tmp.path().join("sample.mrpack");
    let job = Job::observed();
    let data = b"verified mod";
    let digest = hex::encode(Sha512::digest(data));
    fs::write(profile.dir("cache/objects")?.child(&digest)?, data)?;
    let mut zip = zip::ZipWriter::new(File::create(&file)?);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", opts)?;
    let remote = |path: &str, side: &str| {
        json!({
            "path":path, "fileSize": data.len(),
            "env":{"server":"required","client":side},
            "hashes":{"sha1":hex::encode(sha1::Sha1::digest(data)),"sha512":digest},
            "downloads":["https://cdn.modrinth.com/data/Fake0001/versions/Vrsn0001/test.jar"]
        })
    };
    serde_json::to_writer(
        &mut zip,
        &json!({
            "formatVersion":1,"game":"minecraft","versionId":"1.0","name":"Test pack",
            "dependencies":{"minecraft":"1.21.1"},
            "files":[remote("mods/One.jar","required"),remote("mods/Two.jar","optional")]
        }),
    )?;
    zip.start_file("overrides/config/test.txt", opts)?;
    zip.write_all(b"bundled")?;
    drop(zip.finish()?);
    let pack = selected_client(&file, &job)?;
    let d = descriptor(pack.bundle.sha256.clone())?;
    let review = |job: &Job| Review::client(&root, &pack, &d, &[], &web, job);
    let fresh = review(&job)?;
    assert!(fresh.replaces("mods/one.jar"));
    assert!(!fresh.replaces("mods/Two.jar"));
    assert_eq!(fresh.changes.additions, ["config/test.txt", "mods/One.jar"]);
    assert!(
        !job.take_steps()
            .iter()
            .any(|step| step == "Downloading pack files"),
        "Opening a clean review fetched the mod before confirmation"
    );

    // A new destination is still protected if it changes after the review.
    let target = root.dir("mods")?.child("One.jar")?;
    fs::write(&target, b"local change")?;
    assert!(fresh.apply(&web, &Decisions::new(), false, &job).is_err());
    assert_eq!(fs::read(&target)?, b"local change");
    assert!(!root.child(state::CLIENT)?.exists());
    assert!(!root.child("config/test.txt")?.exists());
    let conflict = review(&job)?;
    assert_eq!(conflict.changes.conflicts, ["mods/One.jar"]);
    assert!(
        job.take_steps()
            .iter()
            .any(|s| s == "Downloading pack files")
    );

    fs::remove_file(&target)?;

    // A cache object that becomes unsafe after review must abort the
    // transaction. No pack file or manifest is visible until a clean retry.
    let alias = profile.child("cache-alias")?;
    fs::hard_link(profile.dir("cache/objects")?.child(&digest)?, &alias)?;
    let failed = Job::observed();
    let error = fresh
        .apply(&web, &Decisions::new(), false, &failed)
        .expect_err("refuse an unsafe download cache");
    assert!(
        format!("{error:#}").contains("single regular file"),
        "{error:#}"
    );
    assert_eq!(failed.traffic().received, 0);
    assert!(!root.child(state::CLIENT)?.exists());
    assert!(!root.child("config/test.txt")?.exists());
    assert!(!target.exists());
    assert!(failed.check().is_ok());
    fs::remove_file(alias)?;

    let install = Job::observed();
    fresh.apply(&web, &Decisions::new(), false, &install)?;
    assert!(
        install
            .take_steps()
            .iter()
            .any(|s| s == "Downloading pack files")
    );
    assert_eq!(install.traffic().received, 0);
    assert_eq!(fs::read(target)?, data);
    assert_eq!(fs::read(root.child("config/test.txt")?)?, b"bundled");
    assert!(!root.child("mods/Two.jar")?.exists());
    let installed = state::read(&root, Kind::Client)?.unwrap();
    assert_eq!(installed.entries.len(), 2);
    let item = &installed.entries["mods/one.jar"];
    assert_eq!(item.hash, hex::encode(sha2::Sha256::digest(data)));
    assert_eq!(item.bytes, data.len() as u64);
    let unchanged = review(&job)?;
    assert!(unchanged.changes.additions.is_empty() && unchanged.changes.conflicts.is_empty());
    assert!(
        job.take_steps()
            .iter()
            .any(|s| s == "Downloading pack files")
    );
    Ok(())
}

#[test]
fn client_pairing_requires_exact_source_and_digest_and_preserves_options_on_update() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("client"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    client_runtime(&root)?;
    let job = Job::default();
    let file = tmp.path().join("pack.mrpack");
    create(
        &file,
        "1.0",
        &[("mods/pack.jar", "content"), ("options.txt", "seed")],
    )?;
    fs::write(root.child("options.txt")?, b"personal")?;
    let selected = || selected_client(&file, &job);
    let mut d = descriptor("00".repeat(32))?;
    assert!(Review::client(&root, selected()?, &d, &[], &web, &job).is_err());
    d.artifact_sha256 = Some(selected()?.bundle.sha256);
    let review = Review::client(&root, selected()?, &d, &[], &web, &job)?;
    let path = root.child(minecraft_core::profile::CLIENT_CONFIG)?;
    let draft = minecraft_core::control::Client::load(&root)?;
    write_json(
        &path,
        &json!({"maxMemory":3.5, "offlineUsername":"Alpine", "keep":"value"}),
    )?;
    let install =
        |stamp: Option<&str>, gb| review.install_client(&web, &Decisions::new(), gb, stamp, &job);
    assert!(install(draft.stamp.as_deref(), 8.).is_err());
    let current = minecraft_core::control::Client::load(&root)?;
    assert!(install(current.stamp.as_deref(), 100.).is_err());
    assert!(!root.child("mods/pack.jar")?.exists());
    assert_eq!(
        minecraft_core::control::Client::load(&root)?.max_memory,
        3.5
    );
    install(current.stamp.as_deref(), 8.)?;
    let after = minecraft_core::control::Client::load(&root)?;
    assert_eq!(after.max_memory, 8.);
    assert_eq!(after.extra["offlineUsername"], "Alpine");
    assert_eq!(after.extra["keep"], "value");
    assert_eq!(fs::read(root.child("options.txt")?)?, b"personal");
    assert!(root.child("mods/pack.jar")?.is_file());
    assert_eq!(
        state::read(&root, Kind::Client)?.unwrap().descriptor,
        Some(d.clone())
    );
    let mut manifest: Value = read_json(&root.child(state::CLIENT)?)?;
    let mut legacy = manifest.clone();
    legacy["optionalFileIds"] = json!(["manual-retired"]);
    write_json(&root.child(state::CLIENT)?, &legacy)?;
    let error = Review::client(&root, selected()?, &d, &[], &web, &job)
        .err()
        .expect("a repair must not silently drop saved file choices");
    assert!(error.to_string().contains("file choices"), "{error:#}");
    assert_eq!(read_json::<Value>(&root.child(state::CLIENT)?)?, legacy);
    assert_eq!(fs::read(root.child("mods/pack.jar")?)?, b"content");
    manifest["entries"][0]["path"] = json!("../saved.jar");
    write_json(&root.child(state::CLIENT)?, &manifest)?;
    assert!(Review::remove(&root, Kind::Client, true, &job).is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
fn host_advertises_only_a_matching_client_and_follows_detach_without_restart() -> Result<()> {
    use minecraft_core::{
        management::{Management, Session, required_runtime},
        packs::companion,
    };
    let temp = tempfile::tempdir()?;
    let root = Root::create(&temp.path().join("game"))?;
    let profile = Root::create(&temp.path().join("profile"))?;
    let web = Web::new(&profile)?;
    let job = Job::default();
    fixture(&root)?;
    let path = temp.path().join("example.mrpack");
    create(&path, "1.0", &[("mods/base.jar", "content")])?;
    let mut pack = remote::local(&path, &job)?;
    pack.source.title = "Example for Modrinth".into();
    pack.source.identity = Identity::Modrinth {
        project_id: "abc".into(),
        version_id: "v1".into(),
        artifact_set_digest: "cd".repeat(32),
    };
    let options = ServerOptions {
        config: Server::load(&root)?,
        runtime: runtime()?,
        accept: false,
        repair: false,
        choices: vec![],
    };
    Review::server(&root, pack, options, &web, &job)?.apply(
        &web,
        &Decisions::new(),
        false,
        &job,
    )?;
    let host = Management::start(&profile, &root, "test-server", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&host.invite("127.0.0.1")?, "test-client", "Test")?;
    let info = session.info()?;
    assert_eq!(info["clientModpack"]["status"], "unpaired");
    assert!(info["serverInfo"].get("packTitle").is_none());
    assert!(required_runtime(&info).is_err());
    let mut d: Descriptor = serde_json::from_value(info["clientModpack"].clone())?;
    d.status = "ready".into();
    d.runtime = Some(runtime()?);
    d.source = Some(Companion::Modrinth {
        project_id: "abc".into(),
        version_id: "v2".into(),
    });
    d.artifact_sha256 = Some("ab".repeat(32));
    companion::remember(&profile, "test-server", &d)?;
    assert!(session.info()?["clientModpackError"].is_object());
    d.source = Some(Companion::Modrinth {
        project_id: "abc".into(),
        version_id: "v1".into(),
    });
    companion::remember(&profile, "test-server", &d)?;
    let active = session.info()?;
    assert_eq!(required_runtime(&active)?, runtime()?);
    assert_eq!(active["serverInfo"]["packTitle"], "Example for Modrinth");
    assert!(active["clientModpack"].get("packTitle").is_none());
    // A same-sized overwrite with the original write time must invalidate
    // the advertised pack as reliably as a new filename.
    let jar = root.child("mods/base.jar")?;
    let modified = fs::metadata(&jar)?.modified()?;
    fs::write(&jar, b"altered")?;
    fs::File::options()
        .write(true)
        .open(&jar)?
        .set_modified(modified)?;
    assert!(required_runtime(&session.info()?).is_err());
    fs::write(&jar, b"content")?;
    assert_eq!(required_runtime(&session.info()?)?, runtime()?);
    fs::write(&jar, b"user edit")?;
    assert!(required_runtime(&session.info()?).is_err());
    Review::remove(&root, Kind::Server, false, &job)?.apply(
        &web,
        &Decisions::new(),
        false,
        &job,
    )?;
    let after = session.info()?;
    assert!(after["clientModpack"].is_null());
    assert!(after["serverInfo"].get("packTitle").is_none());
    assert_eq!(required_runtime(&after)?, runtime()?);
    host.stop();
    Ok(())
}

#[test]
fn managed_server_allows_metadata_and_shared_resource_edits_but_never_individual_mod_edits()
-> Result<()> {
    use minecraft_core::{
        catalog::Release,
        mods::{Edit, Location, Store},
    };
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    let path = tmp.path().join("source.mrpack");
    create(&path, "v1", &[("mods/abc.jar", "abc")])?;
    let job = Job::default();
    review(&root, &path, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    let store = Store::new(&root, Kind::Server);
    let row = store.list(Location::Mods, &job)?.remove(0);
    assert!(store.edit(&row, Edit::Delete, &job).is_err());
    assert!(store.edit(&row, Edit::Toggle, &job).is_err());
    let release = Release::parse(
        &json!({
        "id":"v001","project_id":"p001","version_number":"1.4.5","name":"Example",
        "game_versions":["1.21.1"],"loaders":["fabric"],"dependencies":[],
        "files":[{"filename":"abc.jar","primary":true,"size":3,"url":"https://cdn.modrinth.com/abc.jar",
            "hashes":{"sha512":hex::encode(Sha512::digest("abc"))}}]}),
        "mod",
    )?;
    store.associate(&row, &release, &job)?;
    assert_eq!(store.list(Location::Mods, &job)?[0].project_id, "p001");
    assert_eq!(fs::read(root.child("mods/abc.jar")?)?, b"abc");
    let resources = tmp.path().join("example.zip");
    let mut zip = zip::ZipWriter::new(File::create(&resources)?);
    zip.start_file("pack.mcmeta", zip::write::SimpleFileOptions::default())?;
    zip.write_all(b"{}")?;
    zip.finish()?;
    for location in [Location::Resources, Location::Shaders] {
        store.import(&[location], &resources, None, &job)?;
        let resource = store.list(location, &job)?.remove(0);
        assert!(store.path(&resource)?.is_file());
        store.edit(&resource, Edit::Toggle, &job)?;
        let disabled = store.list(location, &job)?.remove(0);
        assert!(!disabled.enabled);
        store.edit(&disabled, Edit::Delete, &job)?;
        assert!(store.list(location, &job)?.is_empty());
    }
    assert!(
        state::verify(&root, Kind::Server, &job)?
            .modified
            .is_empty()
    );
    Ok(())
}

fn loose_server(files: &[(&str, &str)], path: &std::path::Path) -> Result<()> {
    let mut archive = zip::ZipWriter::new(File::create(path)?);
    for (name, text) in files {
        archive.start_file(*name, zip::write::SimpleFileOptions::default())?;
        archive.write_all(text.as_bytes())?;
    }
    archive.finish()?;
    Ok(())
}

#[test]
fn files_only_is_reviewed_without_changing_the_runtime_or_opt_in() -> Result<()> {
    use minecraft_core::install;
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    let job = Job::default();
    let zip = tmp.path().join("server.zip");
    loose_server(
        &[
            ("pack/mods/server.jar", "new mod"),
            ("pack/config/custom.toml", "overwrite"),
            ("pack/world/level.dat", "new world"),
            ("pack/server.jar", "unreviewed runtime"),
            ("pack/server.properties", "online-mode=false"),
            ("pack/extra/data", "not game data"),
            ("pack/run.bat", "bad"),
            ("pack/eula.txt", "eula=false"),
        ],
        &zip,
    )?;
    root.dir("config")?;
    root.dir("world")?;
    let config = root.child("config/custom.toml")?;
    fs::write(&config, "mine")?;
    fs::write(root.child("world/level.dat")?, "my world")?;
    let selected = remote::local(&zip, &job)?;
    let review = Review::files_only(&root, &selected, &web, &job)?;
    assert_eq!(review.action, Action::FilesOnly);
    assert!(review.runtime().is_none());
    assert_eq!(review.changes.additions, ["mods/server.jar"]);
    assert_eq!(review.changes.conflicts, ["config/custom.toml"]);
    assert!(review.apply(&web, &Decisions::new(), false, &job).is_err());
    let choices = Decisions::from([("config/custom.toml".into(), Decision::KeepBoth)]);
    fs::write(&config, "changed")?;
    assert!(review.apply(&web, &choices, false, &job).is_err());
    assert!(!root.child("mods/server.jar")?.exists());
    let review = Review::files_only(&root, &selected, &web, &job)?;
    let old = Server::load(&root)?;
    let backup = review.apply(&web, &choices, false, &job)?.unwrap();
    assert_eq!(
        fs::read_to_string(root.child("config/custom.pack.toml")?)?,
        "overwrite"
    );
    assert_eq!(fs::read_to_string(&config)?, "changed");
    assert_eq!(
        fs::read_to_string(root.child("mods/server.jar")?)?,
        "new mod"
    );
    assert_eq!(
        fs::read_to_string(root.child("world/level.dat")?)?,
        "my world"
    );
    assert!(!root.child("extra/data")?.exists() && !root.child("run.bat")?.exists());
    assert!(install::eula_accepted(&root)?);
    assert_eq!(install::verify_runtime(&root, &job)?, Some(runtime()?));
    assert!(fs::read_to_string(root.child("server.properties")?)?.starts_with("motd=keep"));
    let after = Server::load(&root)?;
    assert_eq!(old.version, after.version);
    assert_eq!(after.content_revision, old.content_revision + 1);
    assert!(state::read(&root, Kind::Server)?.is_none());
    let data: Value = read_json(&root.child(install::MANAGED)?)?;
    assert_eq!(data["lifecycleMode"], "files-only");
    assert!(data["runtime"].is_null() && data["manifestId"].is_null());
    assert_eq!(state::history(&root)?[0]["restorePoint"], backup.name);
    plan::rollback(&root, &backup.name, &job)?;
    assert!(!root.child("mods/server.jar")?.exists());
    assert_eq!(fs::read_to_string(&config)?, "changed");
    Ok(())
}

#[test]
fn files_only_supports_fresh_folders_and_refuses_backups_managed_instances_and_runtime_packs()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("new"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    let job = Job::default();
    let zip = tmp.path().join("server.zip");
    loose_server(&[("mods/mod.jar", "test")], &zip)?;
    let selected = remote::local(&zip, &job)?;
    let review = Review::files_only(&root, &selected, &web, &job)?;
    assert!(
        review
            .apply(&web, &Decisions::new(), false, &job)?
            .is_none()
    );
    assert!(!root.child("server.jar")?.exists() && !root.child("eula.txt")?.exists());
    assert!(Server::load(&root)?.version.is_none());
    loose_server(
        &[
            ("world/level.dat", "save"),
            (
                ".minecraft-core.json",
                r#"{"version":"1.21.1","loader":"fabric","loaderVersion":"0.16.10"}"#,
            ),
        ],
        &zip,
    )?;
    assert!(remote::local(&zip, &job).is_err());
    let root = Root::create(&tmp.path().join("existing"))?;
    fixture(&root)?;
    create(&zip, "v1", &[("mods/test.jar", "test")])?;
    let managed = remote::local(&zip, &job)?;
    assert!(Review::files_only(&root, &managed, &web, &job).is_err());
    pack::review(&root, &zip, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    assert!(Review::files_only(&root, &selected, &web, &job).is_err());
    Ok(())
}

#[test]
fn uninstall_never_prompts_to_delete_a_modified_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("server"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    let archive = tmp.path().join("example.mrpack");
    create(
        &archive,
        "v1",
        &[
            ("config/preferences.txt", "initial"),
            ("mods/example.jar", "original"),
        ],
    )?;
    let job = Job::default();
    review(&root, &archive, &web)?.apply(&web, &Decisions::new(), false, &job)?;
    let prefs = root.child("config/preferences.txt")?;
    fs::write(&prefs, b"my changes")?;
    let plan = Review::remove(&root, Kind::Server, true, &job)?;
    assert_eq!(plan.changes.preserved, ["config/preferences.txt"]);
    assert!(plan.changes.conflicts.is_empty());
    assert_eq!(plan.changes.removals, ["mods/example.jar"]);
    plan.apply(&web, &Decisions::new(), false, &job)?;
    assert_eq!(fs::read(prefs)?, b"my changes");
    assert!(!root.child("mods/example.jar")?.exists());
    Ok(())
}

#[test]
fn repair_cannot_silently_switch_to_another_root_of_the_same_release() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("server"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    let path = tmp.path().join("servers.zip");
    loose_server(
        &[
            ("Server A/config/example.txt", "A"),
            ("Server B/config/example.txt", "B"),
        ],
        &path,
    )?;
    let job = Job::default();
    let selected = remote::local(&path, &job)?;
    let first = selected.choose_root("Server B", &job)?;
    let options = |repair| -> Result<ServerOptions> {
        Ok(ServerOptions {
            config: Server::load(&root)?,
            runtime: runtime()?,
            accept: false,
            repair,
            choices: vec![],
        })
    };
    let review = Review::server(&root, &first, options(false)?, &web, &job)?;
    review.apply(&web, &Decisions::new(), false, &job)?;
    let source = state::read(&root, Kind::Server)?.unwrap().source.unwrap();
    let original = plan::repair_selection(&root, &web, Some(&path), &job)?;
    assert_eq!(original.bundle.selected_root.as_deref(), Some("Server B"));
    Review::server(&root, &original, options(true)?, &web, &job)?;
    let wrong = selected.choose_root("Server A", &job)?;
    assert!(Review::server(&root, &wrong, options(true)?, &web, &job).is_err());
    assert_eq!(fs::read(root.child("config/example.txt")?)?, b"B");
    let mut changed = fs::read(&path)?;
    changed.push(0);
    fs::write(&path, changed)?;
    assert!(source.repair(&web, Some(&path), &job).is_err());
    Ok(())
}

#[test]
fn keep_both_checks_the_exact_approved_path_without_replacing_any_local_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("server"))?;
    let web = Web::new(&Root::create(&tmp.path().join("app"))?)?;
    fixture(&root)?;
    let job = Job::default();
    let zip = tmp.path().join("input.zip");
    loose_server(
        &[
            ("config/a.toml", "incoming"),
            ("config/a.pack.toml", "reserved by the pack"),
            ("config/secret.cfg", "sensitive"),
        ],
        &zip,
    )?;
    let config = root.dir("config")?;
    fs::write(config.child("a.toml")?, "mine")?;
    fs::write(config.child("a.pack-2.toml")?, "prior")?;
    fs::write(config.child("secret.cfg")?, "local")?;
    let selected = remote::local(&zip, &job)?;
    let review = Review::files_only(&root, &selected, &web, &job)?;
    let path = "config/a.toml";
    assert_eq!(review.alternate(path), Some("config/a.pack-3.toml"));
    assert_eq!(review.alternate("config/secret.cfg"), None);
    let mut choices = Decisions::from([
        (path.into(), Decision::KeepBoth),
        ("config/secret.cfg".into(), Decision::KeepBoth),
    ]);
    assert!(review.validate_choices(&choices).is_err());
    choices.insert("config/secret.cfg".into(), Decision::KeepMine);
    review.validate_choices(&choices)?;
    fs::write(config.child("a.pack-3.toml")?, "created later")?;
    assert!(review.apply(&web, &choices, false, &job).is_err());
    assert!(!config.child("a.pack.toml")?.exists());
    let updated = Review::files_only(&root, &selected, &web, &job)?;
    assert_eq!(updated.alternate(path), Some("config/a.pack-4.toml"));
    updated.apply(&web, &choices, false, &job)?;
    for (name, expected) in [
        ("a.toml", "mine"),
        ("a.pack.toml", "reserved by the pack"),
        ("a.pack-2.toml", "prior"),
        ("a.pack-3.toml", "created later"),
        ("a.pack-4.toml", "incoming"),
        ("secret.cfg", "local"),
    ] {
        assert_eq!(fs::read_to_string(config.child(name)?)?, expected);
    }
    Ok(())
}

#[test]
fn keep_both_tracks_the_alternate_and_never_reclaims_user_changes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::create(&tmp.path().join("game"))?;
    let web = Web::new(&Root::create(&tmp.path().join("profile"))?)?;
    fixture(&root)?;
    let config = root.dir("config")?;
    fs::write(config.child("my.cfg")?, "my copy")?;
    fs::write(config.child("my.pack.cfg")?, "earlier copy")?;
    let path = tmp.path().join("source.mrpack");
    create(
        &path,
        "v1",
        &[("config/my.cfg", "incoming"), ("mods/test.jar", "pack")],
    )?;
    let job = Job::default();
    let plan = review(&root, &path, &web)?;
    let key = "config/my.cfg";
    let alt = "config/my.pack-2.cfg";
    assert_eq!(plan.alternate(key), Some(alt));
    let choices = Decisions::from([(key.to_owned(), Decision::KeepBoth)]);
    plan.apply(&web, &choices, false, &job)?;
    assert_eq!(fs::read(root.child(alt)?)?, b"incoming");
    let installed = state::read(&root, Kind::Server)?.unwrap();
    assert!(installed.entries.get(key).is_none_or(|v| v.preserve));
    assert!(!installed.entries[alt].preserve);
    let first = state::verify(&root, Kind::Server, &job)?;
    assert!(first.modified.is_empty() && first.absent.is_empty());
    fs::write(root.child(alt)?, "changed afterwards")?;
    let later = state::verify(&root, Kind::Server, &job)?;
    assert_eq!(later.modified, [alt]);
    let uninstall = Review::remove(&root, Kind::Server, true, &job)?;
    assert_eq!(uninstall.changes.removals, ["mods/test.jar"]);
    uninstall.apply(&web, &Decisions::new(), false, &job)?;
    assert_eq!(fs::read(root.child(alt)?)?, b"changed afterwards");
    assert_eq!(fs::read(root.child(key)?)?, b"my copy");
    assert_eq!(fs::read(config.child("my.pack.cfg")?)?, b"earlier copy");
    Ok(())
}
