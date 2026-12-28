//! Imported clients have per-file receipts from the previous launcher instead
//! of the native sync ledger. Use a real host and renamed test JARs.
use anyhow::Result;
use md5::{Digest, Md5};
use minecraft_core::{
    job::Job,
    management::{Management, Session, SharedAction, SharedRequest, changes, offered_mods},
    mods::{Location, Store},
    profile::{Kind, Server},
    storage::{Root, sha256, write_json},
};
use serde_json::json;
use std::{fs, io::Write};

fn jar(root: &Root, name: &str, id: &str, version: &str) -> Result<()> {
    let path = root.dir("mods")?.child(name)?;
    let mut out = zip::ZipWriter::new(fs::File::create(&path)?);
    out.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    write!(out, "{}", json!({"id":id,"version":version,"name":id}))?;
    out.finish()?;
    Ok(())
}

fn old(root: &Root, name: &str, id: &str, project: &str) -> Result<()> {
    jar(root, name, id, "1.0")?;
    let bytes = fs::read(root.child(&format!("mods/{name}"))?)?;
    let path = root
        .dir("minecraft-core-manifests")?
        .child(&format!("{name}.json"))?;
    write_json(
        &path,
        &json!({"fileName":name,"projectId":project,"versionId":"v1","source":"server","checksumAlgorithm":"md5","checksum":hex::encode(Md5::digest(bytes))}),
    )
}
fn expected(root: &Root, names: &[&str]) -> Result<()> {
    write_json(
        &root
            .dir("minecraft-core-state")?
            .child("expected-mods.json")?,
        &json!({"requiredMods":names.iter().map(|s|s.to_lowercase()).collect::<Vec<_>>(),"optionalMods":[]}),
    )
}
fn offer(root: &Root, name: &str, id: &str, project: &str) -> Result<()> {
    let shared = root.dir("client")?;
    jar(&shared, name, id, "2.0")?;
    let path = shared
        .dir("minecraft-core-manifests")?
        .child(&format!("{name}.json"))?;
    write_json(
        &path,
        &json!({"fileName":name,"projectId":project,"versionId":"v2","sha256":sha256(&shared.child(&format!("mods/{name}"))?)?}),
    )
}
fn host(base: &Root, server: &Root) -> Result<(Management, Session)> {
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(server)?;
    let service = Management::start(&base.dir("keys")?, server, "test", "127.0.0.1:0".parse()?)?;
    let session = Session::register(&service.invite("127.0.0.1")?, "client", "Guest")?;
    Ok((service, session))
}

#[test]
fn reviewed_withdrawals_disable_verified_imports_and_redundant_providers_together() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let player = base.dir("player")?;
    let server = base.dir("server")?;
    let job = Job::default();
    let mods = player.dir("mods")?;
    old(&player, "original.jar", "old", "a")?;
    old(&player, "another.jar", "extra", "b")?;
    expected(&player, &["original.jar", "another.jar"])?;
    for (name, doc) in [
        (
            "bundle.jar",
            json!({"id":"renderer","provides":["graphics"]}),
        ),
        (
            "effects.jar",
            json!({"id":"effects","depends":{"graphics":"*"}}),
        ),
    ] {
        let mut out = zip::ZipWriter::new(fs::File::create(mods.child(name)?)?);
        out.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
        write!(out, "{doc}")?;
        out.finish()?;
    }
    let bundle = sha256(&mods.child("bundle.jar")?)?;
    write_json(
        &player.child(".minecraft-core-synced-mods.json")?,
        &json!({"bundle.jar":bundle}),
    )?;
    let (_service, session) = host(&base, &server)?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let only = changes(&player, "mods", rows, &[], &job)?;
    assert_eq!(only.keep, ["bundle.jar"]);
    jar(&player, "standalone.jar", "graphics", "2.0")?;
    let diff = changes(&player, "mods", rows, &[], &job)?;
    assert!(diff.keep.is_empty(), "{diff:?}");
    assert_eq!(
        diff.withdrawn,
        ["another.jar", "bundle.jar", "original.jar"]
    );
    assert!(diff.previous.is_empty());
    assert_eq!(session.sync_reviewed(&player, rows, &diff, None, &job)?, 0);
    for name in ["original.jar", "another.jar", "bundle.jar"] {
        assert!(!mods.child(name)?.exists());
        assert!(mods.child(&format!("{name}.disabled"))?.is_file());
    }
    assert_eq!(sha256(&mods.child("bundle.jar.disabled")?)?, bundle);
    assert!(mods.child("standalone.jar")?.is_file() && mods.child("effects.jar")?.is_file());
    assert!(changes(&player, "mods", rows, &[], &job)?.ready());
    Ok(())
}

#[test]
fn an_imported_library_needed_by_a_personal_mod_is_preserved() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let player = Root::open(tmp.path())?;
    old(&player, "library.jar", "library", "a")?;
    expected(&player, &["library.jar"])?;
    let mut out = zip::ZipWriter::new(fs::File::create(player.child("mods/manual.jar")?)?);
    out.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    write!(out, "{}", json!({"id":"manual","depends":{"library":"*"}}))?;
    out.finish()?;
    let diff = changes(&player, "mods", &[], &[], &Job::default())?;
    assert_eq!(diff.keep, ["library.jar"]);
    assert!(diff.previous.is_empty());
    Ok(())
}

#[test]
fn renamed_legacy_mod_is_replaced_once_and_never_becomes_a_personal_update() -> Result<()> {
    for already_synced in [true, false] {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let server = base.dir("server")?;
        let player = base.dir("player")?;
        offer(&server, "new-name.jar", "sample", "project")?;
        let (_service, session) = host(&base, &server)?;
        let job = Job::default();
        if already_synced {
            assert_eq!(session.sync(&player, &[], &job)?, 1);
        }
        old(&player, "Old_Name.jar", "sample", "project")?;
        expected(&player, &["Old_Name.jar"])?;
        jar(&player, "personal.jar", "personal", "1.0")?;
        let digest = sha256(&player.child("mods/Old_Name.jar")?)?;
        let info = session.info()?;
        let rows = offered_mods(&info)?;
        let diff = changes(&player, "mods", rows, &[], &job)?;
        assert_eq!(diff.count(), 1, "a renamed file is one operation");
        let store = Store::new(&player, Kind::Client);
        let items = store.list(Location::Mods, &job)?;
        let personal = items
            .iter()
            .filter(|m| !m.managed)
            .map(|m| m.file.as_str())
            .collect::<Vec<_>>();
        assert_eq!(personal, ["personal.jar"]);
        assert_eq!(
            session.sync_reviewed(&player, rows, &diff, None, &job)?,
            usize::from(!already_synced)
        );
        assert!(!player.child("mods/Old_Name.jar")?.exists());
        assert_eq!(
            sha256(&player.child(&format!(
                "minecraft-core-state/replaced-mods/{digest}/Old_Name.jar"
            ))?)?,
            digest
        );
        assert!(player.child("mods/personal.jar")?.exists());
        assert_eq!(store.list(Location::Mods, &job)?.len(), 2);
        assert!(changes(&player, "mods", rows, &[], &job)?.ready());
        assert_eq!(session.sync(&player, &[], &job)?, 0);
    }
    Ok(())
}

#[test]
fn stale_or_unproven_files_never_move_and_a_changed_review_cannot_publish() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let player = base.dir("player")?;
    offer(&server, "new.jar", "sample", "project")?;
    let (_service, session) = host(&base, &server)?;
    let job = Job::default();
    for name in [
        "Old.jar",
        "Personal.jar",
        "NotExpected.jar",
        "NoReceipt.jar",
    ] {
        old(&player, name, "sample", "project")?;
    }
    fs::remove_file(player.child("minecraft-core-manifests/NoReceipt.jar.json")?)?;
    let path = player.child("minecraft-core-manifests/Personal.jar.json")?;
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    data["source"] = json!("modrinth");
    write_json(&path, &data)?;
    expected(&player, &["Old.jar", "Personal.jar", "NoReceipt.jar"])?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let review = changes(&player, "mods", rows, &[], &job)?;
    jar(&player, "Old.jar", "sample", "custom")?;
    assert!(
        session
            .sync_reviewed(&player, rows, &review, None, &job)
            .is_err()
    );
    assert!(!player.child("mods/new.jar")?.exists());
    let review = changes(&player, "mods", rows, &[], &job)?;
    session.sync_reviewed(&player, rows, &review, None, &job)?;
    for name in [
        "Old.jar",
        "Personal.jar",
        "NotExpected.jar",
        "NoReceipt.jar",
    ] {
        assert!(player.child(&format!("mods/{name}"))?.exists(), "{name}");
    }
    Ok(())
}

#[test]
fn individual_download_reconciles_only_the_reviewed_project_and_checks_the_jar_identity()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let player = base.dir("player")?;
    for (id, project) in [("first", "one"), ("second", "two")] {
        old(&player, &format!("{id}.jar"), id, project)?;
        offer(&server, &format!("{id}-2.jar"), id, project)?;
    }
    expected(&player, &["first.jar", "second.jar"])?;
    let (_service, session) = host(&base, &server)?;
    let job = Job::default();
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    session.apply_shared(
        &player,
        SharedRequest {
            kind: "mods",
            action: SharedAction::Download,
            offered: rows,
            names: &["first-2.jar".into()],
        },
        None,
        &job,
    )?;
    assert!(!player.child("mods/first.jar")?.exists());
    assert!(player.child("mods/second.jar")?.exists());
    assert!(!player.child("mods/second-2.jar")?.exists());
    offer(&server, "second-2.jar", "unrelated", "two")?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let review = changes(&player, "mods", rows, &[], &job)?;
    assert!(review.withdrawn.is_empty());
    assert_eq!(review.previous, ["second.jar"]);
    let _ = session.sync_reviewed(&player, rows, &review, None, &job);
    assert!(player.child("mods/second.jar")?.exists());
    Ok(())
}

#[test]
fn local_repair_is_scoped_and_checks_both_files_and_the_previous_receipt() -> Result<()> {
    use minecraft_core::management::repair_copies;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let player = base.dir("player")?;
    offer(&server, "new.jar", "sample", "project")?;
    let (_svc, session) = host(&base, &server)?;
    let job = Job::default();
    session.sync(&player, &[], &job)?;
    old(&player, "Old.jar", "sample", "project")?;
    expected(&player, &["Old.jar"])?;
    jar(&player, "unrelated.jar", "different", "9.0")?;
    offer(&server, "pending.jar", "pending", "pendingproject")?;
    let info = session.info()?;
    let review = changes(&player, "mods", offered_mods(&info)?, &[], &job)?;
    assert_eq!(review.count(), 2);
    let ledger = player.child(".minecraft-core-synced-mods.json")?;
    let before = fs::read(&ledger)?;
    for path in [
        "mods/new.jar",
        "mods/Old.jar",
        "minecraft-core-manifests/Old.jar.json",
    ] {
        let target = player.child(path)?;
        let bytes = fs::read(&target)?;
        fs::write(&target, b"changed")?;
        assert!(repair_copies(&player, &review, &job).is_err());
        assert!(player.child("mods/Old.jar")?.is_file());
        fs::write(target, bytes)?;
    }
    assert_eq!(repair_copies(&player, &review, &job)?, 1);
    assert!(!player.child("mods/Old.jar")?.exists());
    assert!(!player.child("mods/pending.jar")?.exists());
    assert!(player.child("mods/unrelated.jar")?.is_file());
    assert_eq!(before, fs::read(&ledger)?);
    assert!(repair_copies(&player, &review, &job).is_err());
    Ok(())
}

#[test]
fn a_recovered_player_jar_that_returns_requires_fresh_proof_and_a_review() -> Result<()> {
    use minecraft_core::management::repair_copies;
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let server = base.dir("server")?;
    let player = base.dir("player")?;
    let job = Job::default();
    offer(&server, "current.jar", "widget", "project")?;
    let (_svc, session) = host(&base, &server)?;
    session.sync(&player, &[], &job)?;
    old(&player, "earlier.jar", "widget", "project")?;
    expected(&player, &["earlier.jar"])?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let check = || changes(&player, "mods", rows, &[], &job);
    let old = player.child("mods/earlier.jar")?;
    let receipt = player.child("minecraft-core-manifests/earlier.jar.json")?;
    let payload = fs::read(&old)?;
    let archive = player.child(&format!(
        "minecraft-core-state/replaced-mods/{}/earlier.jar",
        sha256(&old)?
    ))?;
    let ledger = player.child(".minecraft-core-synced-mods.json")?;
    let before = fs::read(&ledger)?;
    assert_eq!(repair_copies(&player, &check()?, &job)?, 1);
    assert!(check()?.ready());
    // The original manifest stays in recovery. Only the obsolete JAR returned.
    fs::write(&old, &payload)?;
    let review = check()?;
    assert_eq!(review.repairs(), 1);
    assert_eq!(review.count(), 1);
    assert!(old.is_file());
    assert_eq!(session.sync(&player, &[], &job)?, 0);
    assert!(old.is_file(), "Do not touch an unreviewed local file");
    write_json(&receipt, &json!({"source":"manual"}))?;
    assert!(check()?.ready());
    assert!(repair_copies(&player, &review, &job).is_err());
    fs::remove_file(&receipt)?;
    fs::write(&archive, b"different")?;
    assert!(check()?.ready());
    assert!(repair_copies(&player, &review, &job).is_err());
    fs::write(&archive, &payload)?;
    jar(&player, "earlier.jar", "widget", "personal")?;
    assert!(check()?.ready());
    assert!(repair_copies(&player, &review, &job).is_err());
    fs::write(&old, &payload)?;
    assert_eq!(
        session.sync_reviewed(&player, rows, &check()?, None, &job)?,
        0
    );
    assert!(!old.exists());
    assert_eq!(fs::read(&archive)?, payload);
    assert_eq!(fs::read(&ledger)?, before);
    assert!(check()?.ready());
    fs::write(&old, &payload)?;
    assert_eq!(repair_copies(&player, &check()?, &job)?, 1);
    assert!(!old.exists());
    assert!(check()?.ready());
    Ok(())
}

#[test]
fn verified_import_is_protected_from_personal_edits_even_with_a_stale_row() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let player = Root::open(tmp.path())?;
    let job = Job::default();
    let store = Store::new(&player, Kind::Client);
    old(&player, "Old.jar", "sample", "one")?;
    let row = store.list(Location::Mods, &job)?.remove(0);
    assert!(!row.managed);
    expected(&player, &["Old.jar"])?;
    assert!(store.list(Location::Mods, &job)?[0].managed);
    assert!(
        store
            .edit(&row, minecraft_core::mods::Edit::Toggle, &job)
            .is_err()
    );
    assert!(player.child("mods/Old.jar")?.is_file());
    Ok(())
}

#[test]
fn imported_optional_file_can_be_disabled_reenabled_and_explicitly_kept_once() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let player = base.dir("player")?;
    let server = base.dir("server")?;
    let job = Job::default();
    let file = "Extra.jar";
    old(&player, file, "extra", "optional")?;
    expected(&player, &[file])?;
    let shared = server.dir("client/mods")?.child(file)?;
    fs::copy(player.child("mods/Extra.jar")?, &shared)?;
    minecraft_core::mods::set_required(&base.dir("keys")?, file, false)?;
    let (_service, session) = host(&base, &server)?;
    let store = Store::new(&player, Kind::Client);
    let apply = |action| -> Result<usize> {
        let info = session.info()?;
        session.apply_shared(
            &player,
            SharedRequest {
                kind: "mods",
                names: &[file.into()],
                offered: offered_mods(&info)?,
                action,
            },
            None,
            &job,
        )
    };
    apply(SharedAction::Disable)?;
    let disabled = store.list(Location::Mods, &job)?.remove(0);
    assert!(!disabled.enabled && disabled.managed);
    apply(SharedAction::Enable)?;
    let enabled = store.list(Location::Mods, &job)?.remove(0);
    assert!(enabled.managed && enabled.enabled);
    fs::remove_file(shared)?;
    apply(SharedAction::Keep)?;
    let local = store.list(Location::Mods, &job)?.remove(0);
    assert!(!local.managed && local.enabled);
    assert!(changes(&player, "mods", &[], &[], &job)?.ready());
    Ok(())
}

#[test]
fn unselected_optional_import_never_asks_for_an_impossible_keep_action() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let player = base.dir("player")?;
    let server = base.dir("server")?;
    let job = Job::default();
    old(&player, "Extra.jar", "extra", "optional")?;
    expected(&player, &["Extra.jar"])?;
    fs::copy(
        player.child("mods/Extra.jar")?,
        server.dir("client/mods")?.child("Extra.jar")?,
    )?;
    minecraft_core::mods::set_required(&base.dir("keys")?, "Extra.jar", false)?;
    let (_service, session) = host(&base, &server)?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let diff = changes(&player, "mods", rows, &[], &job)?;
    assert!(diff.ready(), "{diff:?}");
    offer(&server, "new.jar", "new", "another")?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let diff = changes(&player, "mods", rows, &[], &job)?;
    session.sync_reviewed(&player, rows, &diff, None, &job)?;
    assert!(changes(&player, "mods", rows, &[], &job)?.ready());
    assert!(player.child("mods/Extra.jar")?.is_file());
    Ok(())
}

#[test]
fn older_hosts_cannot_push_two_releases_of_one_mod_to_play_or_content() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let player = base.dir("player")?;
    let server = base.dir("server")?;
    let job = Job::default();
    offer(&server, "current.jar", "widget", "one")?;
    let shared = server.dir("client")?;
    jar(&shared, "returned.jar", "widget", "1.0")?;
    write_json(
        &shared.child("minecraft-core-manifests/returned.jar.json")?,
        &json!({"projectId":"one","versionId":"v1","sha256":sha256(&shared.child("mods/returned.jar")?)?}),
    )?;
    let (_service, session) = host(&base, &server)?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let check = changes(&player, "mods", rows, &[], &job).unwrap_err();
    assert!(check.to_string().contains("widget") && check.to_string().contains("host"));
    assert!(session.sync(&player, &[], &job).is_err());
    assert!(
        session
            .apply_shared(
                &player,
                SharedRequest {
                    kind: "mods",
                    action: SharedAction::Download,
                    names: &["current.jar".into()],
                    offered: rows
                },
                None,
                &job
            )
            .is_err()
    );
    assert!(!player.child("mods/current.jar")?.exists());
    assert!(!player.child("mods/returned.jar")?.exists());
    assert!(!player.child(".minecraft-core-synced-mods.json")?.exists());
    // An unselected alternative should not interfere with the required file.
    let mut optional = rows.to_vec();
    optional[0]["required"] = json!(false);
    assert_eq!(
        changes(&player, "mods", &optional, &[], &job)?
            .missing
            .len(),
        1
    );
    assert!(
        changes(
            &player,
            "mods",
            &optional,
            &[optional[0]["fileName"].as_str().unwrap().into()],
            &job
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn ambiguous_project_is_not_silently_retired_or_called_a_dependency() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let player = base.dir("player")?;
    let server = base.dir("server")?;
    let job = Job::default();
    old(&player, "Old.jar", "extra", "one")?;
    expected(&player, &["Old.jar"])?;
    offer(&server, "One.jar", "extra", "one")?;
    offer(&server, "Two.jar", "extra", "one")?;
    let (_service, session) = host(&base, &server)?;
    let info = session.info()?;
    let rows = offered_mods(&info)?;
    let diff = changes(&player, "mods", rows, &[], &job)?;
    assert!(diff.keep.is_empty() && diff.replaced.is_empty());
    assert_eq!(diff.previous, ["Old.jar"]);
    assert!(diff.withdrawn.is_empty());
    assert!(minecraft_core::management::repair_copies(&player, &diff, &job).is_err());
    assert!(player.child("mods/Old.jar")?.is_file());
    Ok(())
}
