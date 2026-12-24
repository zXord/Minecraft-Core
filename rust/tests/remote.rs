use anyhow::Result;
use minecraft_core::{
    net::Web,
    packs::{
        companion::{self, Descriptor},
        remote::{Companion, Github, Release, Repository, Source},
    },
    runtime::Runtime,
    storage::Root,
};
use serde_json::json;
use std::fs;

#[test]
fn github_accepts_only_release_and_repo_pages_and_matches_asset_sets_by_identity() -> Result<()> {
    let tag = Github::parse("https://github.com/abc/pack/releases/tag/1.0+mc")?;
    assert_eq!(tag.tag.as_deref(), Some("1.0+mc"));
    assert_eq!(
        Github::parse("https://github.com/abc/pack/releases")?.owner,
        "abc"
    );
    for invalid in [
        "https://github.com/abc/pack/releases/download/tag/o.zip",
        "http://github.com/abc/pack",
        "https://evil@github.com/abc/pack",
        "https://github.com/abc/../pack",
        "https://github.com/abc/pack?token=bad",
        "https://github.com/abc/pack.git",
        "https://github.com/abc/pack/%2e%2e/other",
    ] {
        assert!(Github::parse(invalid).is_err(), "{invalid}");
    }
    let repo = Repository {
        id: "42".into(),
        owner: "abc".into(),
        repo: "pack".into(),
    };
    let file = |id: u64, name: &str| {
        json!({"id":id,"state":"uploaded","name":name,"size":3000,"updated_at":"2026-11-01T00:00:00Z",
        "digest":format!("sha256:{}","ab".repeat(32)),"browser_download_url":format!("https://github.com/abc/pack/releases/download/v1/{name}")})
    };
    let mut data = json!({"id":45,"tag_name":"v1","name":"Example","draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z",
        "assets":[file(3,"Host.part02.rar"),file(4,"Client.zip"),file(2,"Host.part01.rar"),file(5,"example.txt")]});
    let release = Release::parse(&repo, &data)?;
    assert_eq!(release.assets.len(), 3);
    let parts = release.parts("2")?;
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].file, "Host.part01.rar");
    assert_eq!(release.parts("4")?.len(), 1);
    assert!(release.parts("404").is_err());
    data["assets"][0]["name"] = json!("Host.part03.rar");
    data["assets"][0]["browser_download_url"] =
        json!("https://github.com/abc/pack/releases/download/v1/Host.part03.rar");
    assert!(Release::parse(&repo, &data)?.parts("2").is_err());
    data["assets"][1]["browser_download_url"] =
        json!("https://github.com/another/pack/releases/download/v1/Client.zip");
    assert!(Release::parse(&repo, &data).is_err());
    Ok(())
}

#[test]
fn server_fingerprint_matches_the_existing_desktop_contract_and_registry_detects_tampering()
-> Result<()> {
    let rt = Runtime::new("1.21.1", "fabric", "0.16.0")?;
    let state: Source = serde_json::from_value(
        json!({"title":"Example","version":"v1","provider":"github","repositoryId":"42",
        "githubOwner":"abc","githubRepo":"pack","releaseId":"45","selectedAssetIds":["102","101"],"artifactSetDigest":"ab".repeat(32)}),
    )?;
    let fingerprint = state.fingerprint(&rt, &["opt2".into(), "opt1".into()])?;
    assert_eq!(
        fingerprint,
        "5f514a543bc43b357e3ad76fea3890c394be54c8e21afb749185eb0d23390998"
    );
    let source = |release: &str| Companion::Github {
        repository_id: "42".into(),
        github_owner: "abc".into(),
        github_repo: "pack".into(),
        release_id: release.into(),
        asset_id: "200".into(),
    };
    assert!(state.accepts(&source("45")));
    assert!(!state.accepts(&source("46")));
    let mut descriptor = Descriptor {
        schema_version: 1,
        status: "ready".into(),
        server_fingerprint: fingerprint.clone(),
        server_version: "v1".into(),
        source: Some(source("45")),
        runtime: Some(rt),
        artifact_sha256: Some("cd".repeat(32)),
    };
    descriptor.validate()?;
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    companion::remember(&root, "server-1", &descriptor)?;
    assert_eq!(
        companion::lookup(&root, "server-1", &fingerprint)?.as_ref(),
        Some(&descriptor)
    );
    assert!(companion::lookup(&root, "server-2", &fingerprint)?.is_none());
    assert!(companion::lookup(&root, "server-1", &"ef".repeat(32))?.is_none());
    descriptor.artifact_sha256 = None;
    assert!(descriptor.validate().is_err());
    let path = root.child("client-packs/companions.json")?;
    fs::write(
        &path,
        fs::read_to_string(&path)?.replace("server-1", "server-2"),
    )?;
    assert!(companion::lookup(&root, "server-2", &fingerprint).is_err());
    Ok(())
}
#[test]
#[ignore = "public release API"]
fn reads_public_github_release_metadata() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let web = Web::new(&Root::open(tmp.path())?)?;
    let releases =
        Github::parse("https://github.com/BurntSushi/ripgrep/releases")?.releases(&web, 1)?;
    assert!(!releases.is_empty() && releases.iter().any(|r| !r.assets.is_empty()));
    Ok(())
}

#[test]
fn suggested_assets_require_one_complete_group_and_opt_in_pattern_is_version_aware() -> Result<()> {
    let repo = Repository {
        id: "42".into(),
        owner: "demo".into(),
        repo: "pack".into(),
    };
    let release = |version: &str, names: &[&str]| {
        let assets=names.iter().enumerate().map(|(i,name)|json!({"id":i+1,"state":"uploaded","name":name,"size":1234,
            "updated_at":"2026-11-01T00:00:00Z","browser_download_url":format!("https://github.com/demo/pack/releases/download/{version}/{name}")})).collect::<Vec<_>>();
        Release::parse(
            &repo,
            &json!({"id":123,"draft":false,"prerelease":false,"tag_name":version,
            "name":"Sample Pack","published_at":"2026-11-01T00:00:00Z","assets":assets}),
        )
    };
    let initial = release(
        "v1.0",
        &["Host-1.0.part02.rar", "Client.zip", "Host-1.0.part01.rar"],
    )?;
    let groups = initial.groups();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].parts[0].id, "3");
    let pattern = groups[0].pattern(
        &initial.tag,
        "server-pack",
        &"f".repeat(64),
        &Runtime::new("1.21.1", "fabric", "0.16.12")?,
    )?;
    let next = release(
        "v2",
        &["Host-2.part01.rar", "Client.zip", "Host-2.part02.rar"],
    )?;
    assert_eq!(next.suggested(&pattern).as_deref(), Some("1"));
    let ambiguous = release(
        "v2",
        &[
            "Host-2.part01.rar",
            "Host-2.part02.rar",
            "Host-3.part01.rar",
            "Host-3.part02.rar",
        ],
    )?;
    assert!(ambiguous.suggested(&pattern).is_none());
    let incomplete = release("v2", &["Host-2.part01.rar", "Host-2.part03.rar"])?;
    assert!(!incomplete.groups()[0].complete);
    assert!(incomplete.suggested(&pattern).is_none());
    assert!(incomplete.parts("1").is_err());
    assert!(next.suggested(&json!({"filenameMatchers":[]})).is_none());
    Ok(())
}
