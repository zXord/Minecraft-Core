//! Download to Ready, with an isolated player and no game launch. The
//! loopback host only advertises a pinned archive. Its setup is not timed.
use super::*;
use crate::{
    catalog,
    job::Job,
    management::Management,
    packs::{
        companion::{self, Descriptor},
        plan::{Decisions, Review, ServerOptions},
        remote,
    },
};
use std::fs;

fn prepare_host(base: &Root, digest: &str, job: &Job) -> Result<()> {
    // Both must be new. Never change an existing server or its network settings.
    fs::create_dir(base.child("Server")?)?;
    fs::create_dir(base.child("Host")?)?;
    let host = base.dir("Server")?;
    let profile = base.dir("Host")?;
    let web = Web::new(&profile)?;
    let version = env::var("MC_QA_VERSION")?;
    let release = catalog::by_id(&web, &version, "modpack")?;
    ensure!(release.id == version);
    let pack = remote::modrinth(&web, &release, Kind::Server, job)?;
    ensure!(pack.bundle.sha256 == digest, "Unexpected server archive");
    let rt = pack.bundle.runtime.clone().context("No runtime")?;
    let options = ServerOptions {
        config: Server {
            network_access: "loopback".into(),
            ..Default::default()
        },
        runtime: rt.clone(),
        choices: vec![],
        accept: true,
        repair: false,
    };
    let source = pack.source.clone();
    Review::server(&host, pack, options, &web, job)?.apply(&web, &Decisions::new(), false, job)?;
    let descriptor = Descriptor::pair(&source, &rt, &[], source.companion(None)?, &web, job)?;
    ensure!(descriptor.artifact_sha256.as_deref() == Some(digest));
    companion::remember(&profile, "timing", &descriptor)?;
    runtime::private_world(&host, Server::load(&host)?.port)?;
    fs::write(base.child("prepared-for-timing")?, digest)?;
    println!("HOST prepared, no game process launched");
    Ok(())
}

#[test]
#[ignore = "Downloads a full Modrinth client into an empty profile. See the player installation benchmark for required QA variables."]
fn player_download_until_ready() -> Result<()> {
    let approved = Root::open(&PathBuf::from(env::var("MC_QA_SERVER")?))?;
    ensure!(
        install::eula_accepted(&approved)?,
        "Use an EULA-accepted fixture"
    );
    let dir = Root::open(&PathBuf::from(env::var("MC_QA_PACK_TEST")?))?;
    let digest = env::var("MC_QA_SHA256")?;
    let expected = env::var("MC_QA_EXPECTED_MODS")?.parse::<usize>()?;
    let job = Job::default();
    // A single run owns and removes its entire scratch tree. A comparison
    // driver may instead prepare the fixture once and audit each guest after
    // the timer stops. The driver then owns the disposable folders.
    if env::var("MC_QA_PREPARE_ONLY").as_deref() == Ok("1") {
        return prepare_host(&dir, &digest, &job);
    }
    let scratch = tempfile::Builder::new()
        .prefix("install-test-")
        .tempdir_in(dir.path())?;
    let (base, guest_dir) = if let Some(folder) = env::var_os("MC_QA_PLAYER_DIR") {
        let guest = Root::open(&PathBuf::from(folder))?;
        ensure!(
            guest.path().starts_with(dir.path()) && fs::read_dir(guest.path())?.next().is_none(),
            "Use an empty player folder inside the test root"
        );
        ensure!(
            crate::storage::bytes(&dir.child("prepared-for-timing")?, 64)? == digest.as_bytes()
        );
        (dir, guest)
    } else {
        let fresh = Root::open(scratch.path())?;
        prepare_host(&fresh, &digest, &job)?;
        let guest = fresh.dir("Guest")?;
        (fresh, guest)
    };
    let host = base.dir("Server")?;
    let profile = base.dir("Host")?;
    let service = Management::start(&profile, &host, "timing", "127.0.0.1:0".parse()?)?;
    let invite = service.invite("127.0.0.1")?.link();
    let player = guest_dir.dir("Client")?;
    let mut guest = Window::test_desktop(&guest_dir, "Player", &guest_dir.dir("cache")?)?;
    let _guard = game::Shutdown(guest.app.hub.clone());
    // This harness never launches Java. The identity fixture is compiled only
    // for tests, and the game launch path independently checks live ownership.
    guest.install_player(
        &player,
        invite,
        "Modrinth",
        &digest,
        expected > 20,
        crate::auth::test_account(),
    )?;
    let pack = state::read(&player, Kind::Client)?.context("No player pack installed")?;
    ensure!(
        pack.entries
            .keys()
            .filter(|k| k.starts_with("mods/") && k.ends_with(".jar"))
            .count()
            == expected
    );
    let report = state::verify(&player, Kind::Client, &job)?;
    ensure!(
        !report.requires_repair() && report.runtime_error.is_none() && report.settings.is_empty()
    );
    println!(
        "AUDIT mods={expected} checked={} runtime_ok=true",
        report.checked
    );
    Ok(())
}
