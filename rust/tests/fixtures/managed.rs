//! A deterministic pair of release archives. Only the remote listings are
//! fixtures. The review, boot, HTTPS invitation, launch and rollback are real.
use anyhow::{Context, Result};
use minecraft_core::{
    control::{Client, Hub},
    job::Job,
    management::{Session, required_runtime},
    packs::{
        companion::Descriptor,
        input,
        plan::{Decisions, Review, ServerOptions, Start, rollback_verified},
        remote::{Identity, Selected, Source},
        state,
    },
    profile::{Kind, Server},
    storage::Root,
};
use std::fs;
#[allow(dead_code)]
#[path = "pack.rs"]
mod pack;

pub struct Pair {
    client: Selected,
    backup: String,
}

fn archive(root: &Root, kind: Kind, name: &str, id: &str, job: &Job) -> Result<Selected> {
    let path = root.child(&format!("{name}.mrpack"))?;
    pack::create(&path, "1.0", &[("config/side.txt", name)])?;
    let bundle = input::inspect(&path, kind, job)?;
    let source = Source {
        title: "QA".into(),
        version: "1.0".into(),
        identity: Identity::Github {
            repository_id: "42".into(),
            github_owner: "example".into(),
            github_repo: "qa".into(),
            release_id: "123".into(),
            selected_asset_ids: vec![id.into()],
            artifact_set_digest: bundle.sha256.clone(),
        },
        meta: Default::default(),
    };
    Ok(Selected { source, bundle })
}

pub fn install(root: &Root, server: &Root, hub: &Hub, job: &Job) -> Result<Pair> {
    pack::record_server(server)?;
    let selected = archive(root, Kind::Server, "server", "101", job)?;
    let client = archive(root, Kind::Client, "client", "102", job)?;
    let options = ServerOptions {
        config: Server::load(server)?,
        runtime: pack::runtime()?,
        accept: false,
        repair: false,
        choices: vec![],
    };
    let plan = Review::server(server, selected, options, &hub.web, job)?;
    let mut installed = plan.install(&hub.web, &Decisions::new(), Start::default(), job)?;
    assert!(installed.process().is_none());
    assert_eq!(fs::read(server.child("config/side.txt")?)?, b"server");
    println!("Managed server validation passed");
    Ok(Pair {
        client,
        backup: installed
            .backup
            .take()
            .context("Missing pre-install snapshot")?
            .name,
    })
}

impl Pair {
    pub fn attach(
        &self,
        hub: &Hub,
        session: &Session,
        host: &str,
        player: &str,
        game: &Root,
        job: &Job,
    ) -> Result<()> {
        let info = session.info()?;
        assert!(required_runtime(&info).is_err());
        let mut descriptor: Descriptor = serde_json::from_value(info["clientModpack"].clone())?;
        assert_eq!(descriptor.status, "unpaired");
        descriptor.status = "ready".into();
        descriptor.source = Some(self.client.source.companion(Some("102"))?);
        descriptor.artifact_sha256 = Some(self.client.bundle.sha256.clone());
        descriptor.runtime = Some(pack::runtime()?);
        hub.pair_client_pack(host, &descriptor, job)?;
        let info = session.info()?;
        assert_eq!(required_runtime(&info)?, pack::runtime()?);
        let advertised: Descriptor = serde_json::from_value(info["clientModpack"].clone())?;
        assert_eq!(advertised, descriptor);
        assert!(session.sync(game, &[], job).is_err());
        let attempt = || hub.start_client(player, session, &Client::load(game)?, job);
        let error = attempt()
            .err()
            .context("Allowed launch without the companion")?;
        assert!(
            error
                .to_string()
                .contains("Install the matching client pack"),
            "{error:#}"
        );
        let plan = Review::client(game, &self.client, &advertised, &[], &hub.web, job)?;
        let original = fs::read(game.child("options.txt")?)?;
        plan.install(&hub.web, &Decisions::new(), Start::default(), job)?;
        assert_eq!(fs::read(game.child("options.txt")?)?, original);
        let marker = game.child("config/side.txt")?;
        assert_eq!(fs::read(&marker)?, b"client");
        fs::write(&marker, "changed")?;
        let error = attempt()
            .err()
            .context("Allowed launch with modified files")?;
        assert!(
            error.to_string().contains("repair the matching pack"),
            "{error:#}"
        );
        fs::write(&marker, "client")?;
        println!("Paired companion verified, blocked missing and modified installations");
        Ok(())
    }

    pub fn restore(self, hub: &Hub, server: &Root, game: &Root, job: &Job) -> Result<()> {
        Review::remove(game, Kind::Client, true, job)?.apply(
            &hub.web,
            &Decisions::new(),
            false,
            job,
        )?;
        assert!(!game.child("config/side.txt")?.try_exists()?);
        assert!(state::read(game, Kind::Client)?.is_none());
        assert!(game.child("options.txt")?.is_file());
        rollback_verified(server, &self.backup, &hub.web, false, job)?;
        assert!(!server.child("config/side.txt")?.try_exists()?);
        assert!(state::read(server, Kind::Server)?.is_none());
        println!("Restored pre-pack server and removed matching client files");
        Ok(())
    }
}
