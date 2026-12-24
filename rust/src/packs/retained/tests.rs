use super::*;
use crate::{
    packs::{input, operations::Purpose},
    profile::Instance,
};
use std::{io::Write, sync::Arc};

pub(crate) fn example(profile: &Root) -> Result<Bundle> {
    let tmp = stage(profile)?;
    let file = tmp.path().join("bundle.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&file)?);
    zip.start_file(
        "config/settings.toml",
        zip::write::SimpleFileOptions::default(),
    )?;
    zip.write_all(b"mode = 1")?;
    zip.finish()?;
    let mut selected = input::guided(&file, Kind::Server, None, &Job::default())?;
    selected.download = Some(Arc::new(tmp));
    Ok(selected)
}
fn failed(profile: &Root) -> Result<Ticket> {
    let item = Instance::new(Kind::Server, "Test", profile.dir("server")?.path())?;
    Ticket::begin(profile, &item, Purpose::Change)?.finish(profile, Outcome::Failed)
}
#[test]
fn manual_download_is_owned_by_one_failed_job_and_survives_dropping_the_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let profile = root.dir("profile")?;
    let other = root.dir("elsewhere")?;
    let job = Job::default();
    let ticket = failed(&profile)?;
    let bundle = example(&profile)?;
    assert!(Download::retain(&other, &failed(&other)?, &bundle).is_err());
    let original = bundle.download.as_ref().unwrap().path().join("bundle.zip");
    let local = input::guided(&original, Kind::Server, None, &job)?;
    assert!(Download::retain(&profile, &ticket, &local)?.is_none());
    assert!(original.is_file());
    let expected = storage::sha256(&original)?;
    let saved = Download::retain(&profile, &ticket, &bundle)?.unwrap();
    drop(bundle);
    assert!(Download::load(&profile, &ticket)?.as_ref() == Some(&saved));
    let path = saved.open(&profile, &ticket, &job)?.join("bundle.zip");
    assert_eq!(storage::sha256(&path)?, expected);
    assert!(saved.remove(&profile, &failed(&profile)?, &job).is_err());
    expire(&profile, saved.saved + chrono::Duration::hours(167), &job)?;
    assert!(path.exists());
    saved.remove(&profile, &ticket, &job)?;
    assert!(!path.exists());
    assert!(Download::load(&profile, &ticket)?.is_none());
    assert!(saved.remove(&profile, &ticket, &job).is_err());
    Ok(())
}
#[test]
fn expiry_checks_bytes_and_ownership_and_keeps_files_added_by_the_user() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = Root::open(tmp.path())?;
    let job = Job::default();
    let mut paths = vec![];
    for i in 0..3 {
        let ticket = failed(&profile)?;
        let saved = Download::retain(&profile, &ticket, &example(&profile)?)?.unwrap();
        let files = saved.open(&profile, &ticket, &job)?;
        let path = files.join("bundle.zip");
        if i == 1 {
            let mut data = fs::read(&path)?;
            data[4] ^= 1;
            fs::write(&path, data)?;
        } else if i == 2 {
            fs::write(files.join("notes.txt"), "author changes")?;
        }
        if i > 0 {
            assert!(saved.open(&profile, &ticket, &job).is_err());
            assert!(saved.remove(&profile, &ticket, &job).is_err());
        }
        paths.push(path);
    }
    expire(&profile, Utc::now() + chrono::Duration::days(8), &job)?;
    assert!(!paths[0].exists());
    assert!(paths[1].is_file() && paths[2].is_file());
    assert_eq!(
        fs::read(paths[2].with_file_name("notes.txt"))?,
        b"author changes"
    );
    Ok(())
}

#[test]
fn volume_sets_can_only_be_removed_as_one_verified_expired_set() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = Root::open(tmp.path())?;
    let ticket = failed(&profile)?;
    let mut bundle = example(&profile)?;
    let job = Job::default();
    let part = bundle
        .download
        .as_ref()
        .unwrap()
        .path()
        .join("bundle.zip.002");
    fs::write(&part, b"another volume")?;
    Arc::make_mut(&mut bundle.parts).push(Part::read(&part, &job)?.0);
    let saved = Download::retain(&profile, &ticket, &bundle)?.unwrap();
    assert!(!saved.single());
    let files = saved.open(&profile, &ticket, &job)?;
    assert!(saved.remove(&profile, &ticket, &job).is_err());
    assert_eq!(fs::read_dir(&files)?.count(), 2);
    expire(&profile, saved.saved + chrono::Duration::days(7), &job)?;
    assert!(!files.exists());
    Ok(())
}
