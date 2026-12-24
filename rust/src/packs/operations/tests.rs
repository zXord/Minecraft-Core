use super::*;
use crate::{job::Job, profile::Profile};
use serde_json::json;

#[test]
fn setup_survives_a_crash_between_publication_and_registration() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let profile = base.dir("profile")?;
    let server = base.dir("new")?;
    let mut item = Instance::new(Kind::Server, "QA", server.path())?;
    item.extra.insert("unrelated".into(), "private".into());
    let record = Ticket::begin(&profile, &item, Purpose::Import)?;
    assert_eq!(std::fs::read_dir(server.path())?.count(), 0);
    assert!(record.recover_target(&profile).is_err());
    let mut batch = Batch::start(&server)?;
    batch.json(
        MANAGED,
        &json!({"modpackManaged":false,"lifecycleMode":"files-only"}),
    )?;
    record.receipt(&server, &mut batch)?;
    assert!(record.recover_target(&profile).is_err());
    batch.commit(&Job::default())?;
    // Quit before saving the job or adding its instance to the sidebar.
    let listings = previous(&profile)?;
    assert_eq!(listings.len(), 1);
    let prev = &listings[0];
    assert_eq!(prev.id, record.id);
    let recovered = prev.recover_target(&profile)?;
    assert!(recovered.extra.is_empty());
    assert_eq!(recovered.id, item.id);
    assert_eq!(recovered.path, item.path);
    let mut reopened = Profile::open(profile.path())?;
    assert!(reopened.data.instances.is_empty());
    reopened.edit(|d| d.register(recovered))?;
    prev.finish(&profile, Outcome::Completed)?;
    assert!(record.finish(&profile, Outcome::Failed).is_err());
    assert_eq!(previous(&profile)?[0].outcome, Outcome::Completed);
    Ok(())
}

#[test]
fn other_jobs_or_modified_server_files_cannot_claim_a_destination() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Root::open(dir.path())?;
    let profile = base.dir("profile")?;
    let server = base.dir("new")?;
    let item = Instance::new(Kind::Server, "QA", server.path())?;
    let record = Ticket::begin(&profile, &item, Purpose::Setup)?;
    let mut batch = Batch::start(&server)?;
    batch.json(MANAGED, &json!({"modpackManaged":true}))?;
    record.receipt(&server, &mut batch)?;
    batch.commit(&Job::default())?;
    let other = Ticket::begin(&profile, &item, Purpose::Setup)?;
    assert!(other.recover_target(&profile).is_err());
    let wrong = Ticket::begin(&profile, &item, Purpose::Verify)?;
    assert!(wrong.recover_target(&profile).is_err());
    assert_eq!(previous(&profile)?.len(), 2);
    record.recover_target(&profile)?;
    let txn = server.dir(".minecraft-core-transaction")?;
    assert!(record.recover_target(&profile).is_err());
    std::fs::remove_dir(txn.path())?;
    std::fs::write(server.child(MANAGED)?, b"{}")?;
    assert!(record.recover_target(&profile).is_err());
    Ok(())
}

#[test]
fn cancellation_closes_only_when_server_publication_begins() -> Result<()> {
    let job = Job::default();
    assert!(job.request_cancel());
    assert!(job.begin_commit().is_err());
    let job = Job::default();
    job.begin_commit()?;
    assert!(!job.request_cancel());
    assert!(job.committing());
    job.check()?;
    Ok(())
}
