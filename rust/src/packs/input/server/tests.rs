use super::*;
use crate::packs::input::inspect;
use serde_json::json;
use std::{fs::File, io::Write};

fn pack(side: Kind, sides: bool) -> Result<Bundle> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("fixture.mrpack");
    write_fixture(&path, sides)?;
    inspect(&path, side, &Job::default())
}

#[cfg(feature = "desktop")]
impl Bundle {
    // Provide the desktop preview with inert JAR names for the real counter.
    pub(crate) fn preview_server_mods(&mut self, common: usize) {
        let mut add = |path: String, optional: Option<String>| {
            self.entries.insert(
                path.to_lowercase(),
                Entry {
                    path,
                    optional,
                    shared_required: false,
                    payload: Payload::File("server.jar".into()),
                },
            );
        };
        for n in 0..common {
            add(format!("mods/common-{n}.jar"), None);
        }
        for item in &self.server_advice.player_only {
            add(item.path.clone(), None);
        }
    }
}

fn write_fixture(path: &std::path::Path, sides: bool) -> Result<()> {
    let mut zip = zip::ZipWriter::new(File::create(path)?);
    zip.start_file(
        "modrinth.index.json",
        zip::write::SimpleFileOptions::default(),
    )?;
    let remote = |name: &str, project: &str, server: &str, size: u64, sha: &str| {
        json!({"path":format!("mods/{name}.jar"), "hashes":{"sha512":sha, "sha1":"e".repeat(40)},
            "downloads":[format!("https://cdn.modrinth.com/data/{project}/versions/Vrsn0001/{name}.jar")],
            "env":{"client":"required", "server":server}, "fileSize":size})
    };
    let index = json!({
        "formatVersion":1,"game":"minecraft","name":"Fixture","versionId":"1",
        "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.14"},
        "files":[
            remote("both","Both0001","required",10,&"a".repeat(128)),
            remote("input","COnly001",if sides { "unsupported" } else { "required" },30,&"b".repeat(128)),
            remote("display","COnly002","required",20,&"9".repeat(128)),
            remote("other","4ZsHhmN9","required",12,&"c".repeat(128))
        ]
    });
    zip.write_all(&serde_json::to_vec(&index)?)?;
    drop(zip.finish()?);
    Ok(())
}

fn lookup(ids: &[&str]) -> Result<Vec<Project>> {
    Ok(ids
        .iter()
        .map(|id| Project {
            id: id.to_string(),
            project_type: "mod".into(),
            client_side: "required".into(),
            server_side: if matches!(*id, "COnly001" | "COnly002") {
                "unsupported"
            } else {
                "required"
            }
            .into(),
            versions: vec!["Vrsn0001".into()],
        })
        .collect())
}

#[test]
fn preselected_exclusions_are_exact_reversible_and_repairable() -> Result<()> {
    let job = Job::default();
    let mut server = pack(Kind::Server, false)?;
    server.advise(None, &job, lookup)?;
    let advice = &server.server_advice;
    let exclusions = advice.recommended();
    assert_eq!(exclusions.len(), 2);
    assert_eq!(advice.player_only[0].path, "mods/display.jar");
    assert_eq!(advice.player_only[1].path, "mods/input.jar");
    assert_eq!(server.download_bytes(&[]), Some(72));
    assert_eq!(server.download_bytes(&exclusions), Some(22));
    let installed = server.totals(&exclusions)?;
    assert_eq!((installed.files, installed.mods), (2, 2));
    assert_eq!(server.totals(&[])?.mods, 4);
    assert_eq!(server.download_bytes(&exclusions[..1]), Some(52));
    assert!(
        server
            .selection(&[exclusions[0].clone(), exclusions[0].clone()])
            .is_err()
    );
    assert!(
        server
            .selection(&[format!("omit-{}", "f".repeat(48))])
            .is_err()
    );
    for saved in [&exclusions[..], &exclusions[..1], &[][..]] {
        let mut repair = pack(Kind::Server, false)?;
        repair.advise(Some(saved), &job, |_| panic!("no catalog on repair"))?;
        assert_eq!(repair.server_advice.recommended(), saved);
        assert_eq!(repair.download_bytes(saved), server.download_bytes(saved));
    }
    let mut client = pack(Kind::Client, false)?;
    client.advise(None, &job, |_| panic!("no catalog on clients"))?;
    assert!(client.server_advice.recommended().is_empty());
    assert_eq!(client.download_bytes(&[]), Some(72));
    assert!(client.selection(&exclusions).is_err());
    Ok(())
}

#[test]
fn required_mod_is_never_omitted_by_digest_alone() -> Result<()> {
    let mut server = pack(Kind::Server, false)?;
    const ANALYTICS_SHA512: &str = concat!(
        "4d62d8f0e52e760d39225d23938cfed7c9b850341ae715c83f6825a9fb6fa8d3",
        "cd01af2689e403ecea4228c8864080d8dea72541cb4fac3e4e1cfd7dbf54d242"
    );

    if let Payload::Remote(file) = &mut server.entries.get_mut("mods/both.jar").unwrap().payload {
        file.sha512 = Some(ANALYTICS_SHA512.into());
    }
    server.advise(None, &Job::default(), lookup)?;
    let choices = server.server_advice.recommended();
    // Only input.jar and display.jar are player-only. The exact digest of
    // a mod that previously had a special rule must get no special treatment.
    assert_eq!(server.download_bytes(&choices), Some(22));
    assert_eq!(server.totals(&choices)?.mods, 2);
    Ok(())
}

#[test]
fn archive_identity_cannot_override_declared_sides_or_add_files() -> Result<()> {
    // Replay a formerly special-cased archive using just its conflicting entries.
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("Prominence.mrpack");
    let mut zip = zip::ZipWriter::new(File::create(&path)?);
    zip.start_file(
        "modrinth.index.json",
        zip::write::SimpleFileOptions::default(),
    )?;
    let entry = |name: &str, side: &str, size: u64| {
        json!({"path":format!("mods/{name}.jar"),"fileSize":size,
            "env":{"client":"required","server":side},
            "downloads":[format!("https://cdn.modrinth.com/data/Fake0001/versions/Vrsn0001/{name}.jar")],
            "hashes":{"sha1":"e".repeat(40),"sha512":format!("{size:0128x}")}})
    };
    zip.write_all(&serde_json::to_vec(&json!({
        "formatVersion":1,"game":"minecraft","name":"Prominence II","versionId":"4.2.0",
        "dependencies":{"minecraft":"1.20.1","fabric-loader":"0.19.5"},
        "files":[
            entry("ForgeConfigScreens-v8.0.2-1.20.1-Fabric","required",1),
            entry("athena-fabric-1.20.1-3.1.2","unsupported",2),
            entry("s-lib-fabric-4.1.1-1.20.1","unsupported",4),
            entry("SimplyTooltips-fabric-0.1.5-1.20.1","unsupported",8),
            entry("modmenu","unsupported",16)
        ]
    }))?)?;
    drop(zip.finish()?);
    let job = Job::default();
    let open = |side, pinned: bool, saved: Option<&[String]>| -> Result<Bundle> {
        let mut bundle = inspect(&path, side, &job)?;
        if pinned {
            // Replay manifest parsing after substituting the verified archive digest.
            bundle.sha256 =
                "0cd05d1b7eaa12bb1f877b32e5b0fdd2dffa91ff98a4789a2b714550a8687dfb".into();
            bundle.entries.clear();
            bundle.mrpack("modrinth.index.json", &Default::default())?;
        }
        bundle.advise(saved, &job, |_| panic!("no catalog lookup"))?;
        Ok(bundle)
    };
    for pinned in [true, false] {
        for (side, count, bytes) in [(Kind::Server, 1, 1), (Kind::Client, 5, 31)] {
            let original = open(side, pinned, None)?;
            let choices = original.server_advice.recommended();
            assert!(choices.is_empty(), "archive-specific changes on {side:?}");
            assert_eq!(original.download_bytes(&choices), Some(bytes));
            assert_eq!(original.totals(&choices)?.mods, count);
            assert!(
                original
                    .selection(&["manual-prominence-4.2.0-ftb".into()])
                    .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn respects_pack_sides_catalog_failures_and_cancellation() -> Result<()> {
    let job = Job::default();
    let mut annotated = pack(Kind::Server, true)?;
    annotated.advise(None, &job, |_| panic!("pack already specifies sides"))?;
    assert!(annotated.server_advice.player_only.is_empty());
    assert_eq!(annotated.download_bytes(&[]), Some(42));

    let mut absent = pack(Kind::Server, false)?;
    absent.advise(None, &job, |_| anyhow::bail!("offline"))?;
    assert!(absent.server_advice.unavailable);
    assert!(absent.server_advice.recommended().is_empty());
    let mut mismatch = pack(Kind::Server, false)?;
    mismatch.advise(None, &job, |ids| {
        let mut data = lookup(ids)?;
        for item in &mut data {
            item.versions.clear();
        }
        Ok(data)
    })?;
    assert!(mismatch.server_advice.player_only.is_empty());
    let mut cancelled = pack(Kind::Server, false)?;
    job.cancel();
    assert!(cancelled.advise(None, &job, lookup).is_err());
    Ok(())
}

#[test]
fn omitted_jars_are_not_staged_and_only_excuse_the_exact_missing_client_match() -> Result<()> {
    use crate::{
        packs::state::{Installed, Owned},
        storage::Root,
    };
    let job = Job::default();
    let mut server = pack(Kind::Server, false)?;
    server.advise(None, &job, lookup)?;
    let choices = server.server_advice.recommended();
    let omitted = ["mods/input.jar", "mods/display.jar"];
    server
        .entries
        .retain(|path, _| omitted.contains(&path.as_str()));
    assert_eq!(server.entries.len(), 2);
    for entry in server.entries.values_mut() {
        if let Payload::Remote(file) = &mut entry.payload {
            // Any attempt to fetch one of these must fail locally.
            file.urls.clear();
        }
    }
    let tmp = tempfile::tempdir()?;
    let profile = Root::open(tmp.path())?;
    let stage = profile.dir("stage")?;
    let web = Web::new(&profile)?;
    let selected = server.stage(&stage, &choices, &job)?;
    assert!(selected.downloads.is_empty() && selected.members.is_empty());
    selected.fetch(&web, &stage, &job)?;
    assert!(std::fs::read_dir(stage.path())?.next().is_none());

    let mut client = pack(Kind::Client, false)?;
    let mut host = Installed {
        source: None,
        runtime: server.runtime.unwrap(),
        descriptor: None,
        optional: choices,
        entries: Default::default(),
        installed_at: String::new(),
        revision: 1,
        manifest: None,
        lwjgl: None,
    };
    assert_eq!(
        client.compare_mods(&host, &job)?.different,
        ["mods/both.jar", "mods/other.jar"]
    );
    // A new version at the same path no longer matches the host exception.
    if let Payload::Remote(file) = &mut client.entries.get_mut(omitted[0]).unwrap().payload {
        file.sha512 = Some("d".repeat(128));
    }
    let differences = client.compare_mods(&host, &job)?.different;
    assert_eq!(
        differences,
        ["mods/both.jar", "mods/input.jar", "mods/other.jar"]
    );
    // A conflicting file on the server must still be reported.
    host.entries.insert(
        omitted[1].into(),
        Owned {
            path: omitted[1].into(),
            hash: "f".repeat(64),
            bytes: 100,
            preserve: false,
            kept_pack_hash: None,
            seed: false,
        },
    );
    assert_eq!(client.compare_mods(&host, &job)?.different.len(), 4);
    Ok(())
}

#[test]
fn only_consult_known_unique_projects_in_bounded_batches() -> Result<()> {
    let url = "https://cdn.modrinth.com/data/COnly001/versions/Vrsn0001/input.jar";
    assert_eq!(modrinth_ids(&[url.into()]), Some(("COnly001", "Vrsn0001")));
    assert!(modrinth_ids(&[url.into(), url.into()]).is_none());
    for address in [
        url.replace("cdn.modrinth.com", "example.org"),
        url.replace("COnly001", "too-long-id"),
        url.replace("input.jar", "extra/input.jar"),
        format!("{url}?name=fake.jar"),
    ] {
        assert!(modrinth_ids(&[address]).is_none());
    }
    let job = Job::default();
    let ids: Vec<_> = (0..641).map(|i| format!("{i:08}")).collect();
    let batch = |n| ids[..n].iter().map(String::as_str).collect();
    assert!(client_versions(batch(641), &job, |_| panic!("over the cap")).is_err());
    assert!(client_versions(batch(2), &job, |_| lookup(&["COnly001"])).is_err());
    assert!(client_versions(batch(2), &job, |_| lookup(&["00000001", "00000001"])).is_err());
    let found = client_versions(batch(640), &job, |chunk| {
        assert_eq!(chunk.len(), 80);
        let mut rows = lookup(chunk)?;
        for row in &mut rows {
            row.server_side = "unsupported".into();
        }
        Ok(rows)
    })?;
    assert_eq!(found.len(), 640);
    Ok(())
}

#[test]
fn local_repair_replays_only_the_saved_exceptions() -> Result<()> {
    use crate::{packs::remote, storage::Root};
    let temp = tempfile::tempdir()?;
    let web = Web::new(&Root::open(temp.path())?)?;
    let path = temp.path().join("fixture.mrpack");
    write_fixture(&path, false)?;
    let job = Job::default();
    let mut checked = remote::local(&path, &job)?;
    checked.bundle.advise(None, &job, lookup)?;
    let choices = checked.bundle.server_advice.recommended();
    assert_eq!(choices.len(), 2);
    for saved in [&choices[..], &choices[1..], &[][..]] {
        let repaired = checked
            .source
            .reopen(&web, Some(&path), Some(saved), &job)?;
        assert_eq!(repaired.bundle.server_advice.recommended(), saved);
        assert!(!repaired.bundle.server_advice.unavailable);
        assert_eq!(
            repaired.bundle.download_bytes(saved),
            checked.bundle.download_bytes(saved)
        );
    }
    Ok(())
}
