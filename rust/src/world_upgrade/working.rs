//! A version change often already made a full backup. Reuse one only
//! after checking the ZIP and every world file, including the file list.
use super::*;
use std::collections::BTreeSet;

pub(super) struct WorkingCopy {
    pub(super) sandbox: Root,
    pub(super) before: Snapshot,
    _pin: Option<[File; 2]>,
}

pub(super) fn working_copy(
    root: &Root,
    temp: &Root,
    level: &str,
    job: &Job,
) -> Result<WorkingCopy> {
    let mut files = backup::backup_files(root, backup::Scope::World, job)?;
    let size = files.total_bytes();
    let same_drive = root.path().components().next() == temp.path().components().next();
    check_space(Space::free_at(temp)?, size, 2)?;
    check_space(Space::free_at(root)?, size, if same_drive { 2 } else { 1 })?;

    // Check at most one recent safety copy. Avoid hydrating large online-only
    // archives just to see if one matches. Only the main world is converted.
    if files.names().all(|n| belongs(n, level))
        && let Some(item) = backup::list_with_job(root, job)?.into_iter().find(|b| {
            !b.automatic
                && matches!(
                    b.trigger.as_str(),
                    "before-version-change" | "before-world-upgrade"
                )
        })
        && let Ok(copy) = extract(root, temp, level, &item, &files, true, job)
    {
        return Ok(copy);
    }
    job.check()?;
    check_space(Space::free_at(root)?, size, if same_drive { 3 } else { 2 })?;
    let backup = backup::world_upgrade_copy(root, &mut files, job)?;
    extract(root, temp, level, &backup, &files, false, job)
}

fn extract(
    root: &Root,
    temp: &Root,
    level: &str,
    backup: &backup::Backup,
    files: &archive::Sources,
    reuse: bool,
    job: &Job,
) -> Result<WorkingCopy> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    };

    let path = root.child(&format!("backups/{}", backup.name))?;
    if reuse {
        let offline = FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        ensure!(
            fs::metadata(&path)?.file_attributes() & offline == 0,
            "Backup is online only"
        );
    }
    let pin = backup::pin_world_copy(root, backup, reuse, job)?;
    let selection = archive::Selection::open(&path, job, |name| Ok(belongs(name, level)))?;
    let expected: BTreeSet<_> = files.names().filter(|n| belongs(n, level)).collect();
    ensure!(
        !expected.is_empty()
            && selection.expanded_bytes() <= files.total_bytes()
            && selection.names().collect::<BTreeSet<_>>() == expected,
        "World backup contents differ"
    );

    // Drop a stale/partial extraction before attempting a fresh backup.
    let stage = tempfile::Builder::new()
        .prefix("checking-")
        .tempdir_in(temp.path())?;
    let scratch = Root::open(stage.path())?;
    selection.extract(
        &scratch,
        job,
        archive::Extraction::Restore,
        |_| None,
        |_| anyhow::bail!("Unexpected replacement in world backup"),
    )?;
    let before = snapshot(&scratch, level, job)?;
    ensure!(before.len() == expected.len(), "Incomplete world backup");
    if reuse {
        ensure!(
            before == snapshot(root, level, job)?,
            "The existing backup predates a world change"
        );
    } else {
        let recorded = files.saved_files()?;
        ensure!(
            before
                .iter()
                .all(|(name, file)| recorded.get(&name.to_lowercase()) == Some(&file.hash)),
            "The working copy does not match the world backup"
        );
    }
    let sandbox = temp.child("sandbox")?;
    fs::rename(stage.path(), &sandbox)?;
    let _ = stage.keep();
    Ok(WorkingCopy {
        sandbox: Root::open(&sandbox)?,
        before,
        _pin: Some(pin),
    })
}

/// A pack install already has an independent, unpublished copy of the
/// server. Never create a redundant ZIP inside this throwaway directory.
pub(super) fn private_copy(
    root: &Root,
    temp: &Root,
    level: &str,
    job: &Job,
) -> Result<WorkingCopy> {
    let before = snapshot(root, level, job)?;
    let bytes = before
        .values()
        .try_fold(0u64, |n, item| n.checked_add(item.bytes))
        .context("World is too large")?;
    check_space(Space::free_at(temp)?, bytes, 2)?;
    let sandbox = temp.dir("sandbox")?;
    let files = before.iter().collect::<Vec<_>>();
    job.stage_files(files.len(), "Copying world to local storage", |i| {
        let (name, item) = files[i];
        let (dir, _) = name.rsplit_once('/').context("Invalid world file")?;
        sandbox.dir(dir)?;
        let mut out = File::create_new(sandbox.child(name)?)?;
        archive::copy_verified(
            File::open(root.child(name)?)?,
            &mut out,
            item.bytes,
            &item.hash,
            job,
        )
    })?;
    Ok(WorkingCopy {
        sandbox,
        before,
        _pin: None,
    })
}

#[test]
fn an_unpublished_pack_needs_no_additional_archive() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let root = base.dir("candidate")?;
    let dir = root.dir("Overworld/nested")?;
    fs::write(dir.child("one")?, b"one")?;
    fs::write(dir.child("two")?, b"two")?;
    fs::write(root.child("Overworld/session.lock")?, b"ignored")?;
    let job = Job::default();
    let work = private_copy(&root, &base.dir("temp")?, "Overworld", &job)?;
    ensure!(work.before.len() == 2 && work.before == snapshot(&work.sandbox, "Overworld", &job)?);
    ensure!(!root.child("backups")?.exists());
    fs::write(work.sandbox.child("Overworld/nested/one")?, b"other")?;
    ensure!(fs::read(dir.child("one")?)? == b"one");
    Ok(())
}

#[test]
#[ignore = "read a stopped synced world and its existing backup into a temporary local folder"]
fn check_existing_backup_read_only() -> Result<()> {
    let root = Root::open(&std::path::PathBuf::from(
        std::env::var_os("CORE_QA_SYNC_SERVER").unwrap(),
    ))?;
    let [level, ..] = backup::world_names(&root)?;
    ensure!(cloud::restricted(root.path()));
    let started = std::time::Instant::now();
    let job = Job::default();
    let files = backup::backup_files(&root, backup::Scope::World, &job)?;
    ensure!(files.names().all(|n| belongs(n, &level)));
    let history = backup::list_with_job(&root, &job)?;
    let point = history
        .iter()
        .find(|b| {
            !b.automatic
                && matches!(
                    b.trigger.as_str(),
                    "before-version-change" | "before-world-upgrade"
                )
        })
        .context("No prior backup")?;
    let folder = local_temp(&root)?;
    let temp = Root::open(folder.path())?;
    // Directly call the read-only path. Do not create locks, start a
    // transaction, run the server or fall back to writing a new backup.
    let copy = extract(&root, &temp, &level, point, &files, true, &job)?;
    eprintln!(
        "Verified {} files / {} bytes from {} in {:.2?}",
        copy.before.len(),
        files.total_bytes(),
        point.trigger,
        started.elapsed()
    );
    ensure!(backup::list_with_job(&root, &job)? == history);
    Ok(())
}
