use super::*;
use crate::{
    install,
    job::Job,
    packs::operations::{Outcome, Purpose, Ticket, previous},
    profile::Instance,
    transaction::Batch,
};
use serde_json::json;
use std::{fs, io::Write};

#[test]
fn previous_launch_retry_follows_only_the_selected_ticket_and_never_reruns_installation()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("game")?;
    let target = Instance::new(Kind::Server, "Pending", game.path())?;
    let ticket = Ticket::begin(&profile, &target, Purpose::Import)?;
    let mut win = Window::open(&profile)?;
    win.click("Set up a server");
    win.click("Previous server setups");
    win.click("Refresh");
    win.click(&format!(
        "Pending · pending · {}",
        ticket
            .started
            .with_timezone(&chrono::Local)
            .format("%e %b %Y, %H:%M")
    ));
    win.expect("Check exact launch status");
    ensure!(fs::read_dir(game.path())?.next().is_none());
    let unrelated = Ticket::begin(&profile, &target, Purpose::Import)?;
    let publish = |record: &Ticket| -> Result<()> {
        let mut batch = Batch::start(&game)?;
        batch.json(
            install::MANAGED,
            &json!({"modpackManaged":false,"lifecycleMode":"files-only"}),
        )?;
        record.receipt(&game, &mut batch)?;
        batch.commit(&Job::default())?;
        Ok(())
    };
    publish(&unrelated)?;
    win.click("Check exact launch status");
    win.expect("Check exact launch status");
    ensure!(win.app.profile.data.instances.is_empty());
    ticket.check(&profile)?;
    publish(&ticket)?;
    win.click("Check exact launch status");
    win.expect("Start server");
    ensure!(win.app.id() == ticket.server_id && win.app.profile.data.instances.len() == 1);
    ensure!(Ticket::read(&profile, ticket.id)?.outcome == Outcome::Completed);
    unrelated.check(&profile)?;
    Ok(())
}

#[test]
fn changed_new_destination_stays_untouched_and_offers_a_fresh_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let profile = base.dir("profile")?;
    let game = base.dir("destination")?;
    let path = base.child("loose.zip")?;
    let mut zip = zip::ZipWriter::new(fs::File::create(&path)?);
    zip.start_file(
        "config/example.txt",
        zip::write::SimpleFileOptions::default(),
    )?;
    zip.write_all(b"example")?;
    drop(zip.finish()?);
    let mut win = Window::open(&profile)?;
    win.click("Set up a server");
    win.click("Install a modpack");
    win.drop_file(path.clone());
    win.app.folder_selected(game.path().into(), Kind::Server)?;
    win.settle();
    win.click("Import files only");
    ensure!(
        !win.output
            .iter()
            .any(|(s, _)| s == "I accept the Minecraft EULA")
    );
    fs::write(game.child("mine.txt")?, b"local")?;
    win.click("Import files");
    win.expect("Review could not continue");
    win.click("Review again");
    win.drop_file(path);
    win.expect("Archive details");
    ensure!(win.app.setup.folder.is_none());
    ensure!(previous(&profile)?.is_empty() && win.app.profile.data.instances.is_empty());
    ensure!(
        fs::read(game.child("mine.txt")?)? == b"local"
            && !game.child("config/example.txt")?.exists()
    );
    let other = base.dir("fresh")?;
    win.app.folder_selected(other.path().into(), Kind::Server)?;
    win.settle();
    win.click("Import files only");
    ensure!(previous(&profile)?.is_empty());
    win.click("Import files");
    win.expect("Start server");
    ensure!(fs::read(other.child("config/example.txt")?)? == b"example");
    ensure!(fs::read(game.child("mine.txt")?)? == b"local");
    Ok(())
}
