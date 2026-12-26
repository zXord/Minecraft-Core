use super::*;
use crate::{control::Client, runtime::Runtime};

struct Fixture {
    _temp: tempfile::TempDir,
    player: Root,
    parent: Root,
    profile: Profile,
    hub: Hub,
    id: String,
}

fn fixture(owned: bool) -> Result<Fixture> {
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let player = base.dir("clients/Old location")?;
    let parent = base.dir("chosen/مجموعة جديدة")?;
    let mut profile = Profile::open(base.dir("launcher")?.path())?;
    let mut item = Instance::standalone("Renamed", player.path())?;
    let id = item.id.clone();
    Client::standalone("Renamed", Runtime::new("1.21.1", "vanilla", "1.21.1")?).save(&player)?;
    fs::write(player.dir("saves/World")?.child("level.dat")?, b"world")?;
    fs::write(player.dir("mods")?.child("own.jar.disabled")?, b"mine")?;
    fs::write(player.child("options.txt")?, b"unchanged")?;
    player.dir("backups/empty")?;
    if owned {
        item.record_creation(Some(&FolderId::read(player.path())?));
        item.created_folder()?;
    }
    profile.edit(|data| data.register(item))?;
    let hub = Hub::new(&profile.root, &profile.data.instances)?;
    Ok(Fixture {
        _temp: temp,
        player,
        parent,
        profile,
        hub,
        id,
    })
}

impl Fixture {
    fn plan(&self) -> Result<Review> {
        Review::inspect(&self.hub, &self.id, self.parent.path())
    }
}

#[test]
fn whole_directory_moves_without_copying_or_adopting_external_games() -> Result<()> {
    for owned in [true, false] {
        let mut f = fixture(owned)?;
        let original = FolderId::read(f.player.path())?;
        let plan = f.plan()?;
        let dest = f.parent.child("Old location")?;
        assert_eq!(plan.destination(), dest);
        let ready = plan.prepare(&f.hub, &Job::default())?;
        assert!(ready.publish(&f.hub, &mut f.profile)?.is_none());
        assert_eq!(FolderId::read(&dest)?, original);
        assert!(!f.player.path().exists());
        let item = f.hub.find(&f.id)?;
        assert_eq!(item.path, dest);
        assert_eq!(item.name, "Renamed");
        assert_eq!(item.created_folder().is_ok(), owned);
        assert_eq!(f.profile.review_deletion(&item).is_ok(), owned);
        assert_eq!(fs::read(dest.join("mods/own.jar.disabled"))?, b"mine");
        assert_eq!(fs::read(dest.join("saves/World/level.dat"))?, b"world");
        assert!(dest.join("backups/empty").is_dir());
        drop(f.profile);
        let reopened = Profile::open(f.hub.profile.path())?;
        assert_eq!(reopened.data.selected().unwrap().path, dest);
    }
    Ok(())
}

#[test]
fn move_refuses_collisions_overlaps_open_games_and_stale_destinations() -> Result<()> {
    let mut f = fixture(true)?;
    for bad in [
        f.player.path(),
        f.profile.root.path(),
        f.player.path().parent().unwrap(),
    ] {
        assert!(Review::inspect(&f.hub, &f.id, bad).is_err());
    }
    let prior = f.plan()?;
    let lock = f.player.guard(".minecraft-core-runtime.lock")?;
    assert!(prior.prepare(&f.hub, &Job::default()).is_err());
    drop(lock);
    let lock = f.player.dir("saves/World")?.guard("session.lock")?;
    assert!(f.plan()?.prepare(&f.hub, &Job::default()).is_err());
    drop(lock);
    let ready = f.plan()?.prepare(&f.hub, &Job::default())?;
    let dest = f.parent.dir("Old location")?;
    fs::write(dest.child("mine")?, b"keep")?;
    assert!(ready.publish(&f.hub, &mut f.profile).is_err());
    assert!(f.plan().is_err());
    assert_eq!(fs::read(dest.child("mine")?)?, b"keep");
    assert_eq!(f.hub.find(&f.id)?.path, f.player.path());
    assert_eq!(fs::read(f.player.child("options.txt")?)?, b"unchanged");
    Ok(())
}

#[test]
fn cancelled_or_outdated_client_move_cannot_change_either_folder() -> Result<()> {
    let mut f = fixture(true)?;
    let job = Job::default();
    let ready = f.plan()?.prepare(&f.hub, &job)?;
    job.cancel();
    assert!(ready.publish(&f.hub, &mut f.profile).is_err());
    let ready = f.plan()?.prepare(&f.hub, &Job::default())?;
    fs::write(&f.profile.path, b"{}")?;
    assert!(ready.publish(&f.hub, &mut f.profile).is_err());
    assert_eq!(fs::read_dir(f.parent.path())?.count(), 0);
    assert_eq!(f.profile.data.selected().unwrap().path, f.player.path());
    assert_eq!(fs::read(f.player.child("options.txt")?)?, b"unchanged");
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_move_does_not_follow_a_junction_or_copy_a_shared_file() -> Result<()> {
    let f = fixture(true)?;
    let outside = f._temp.path().join("outside");
    fs::create_dir(&outside)?;
    let original = outside.join("important.dat");
    fs::write(&original, b"keep")?;
    let junction = f.player.child("saves/Other")?;
    test_junction(&junction, &outside)?;
    for copy in [false, true] {
        assert!(
            f.plan()?
                .prepare_for(&f.hub, &Job::default(), copy)
                .is_err()
        );
        assert!(crate::storage::linked(&fs::symlink_metadata(&junction)?));
        assert_eq!(fs::read_dir(f.parent.path())?.count(), 0);
    }
    fs::remove_dir(junction)?;
    fs::hard_link(&original, f.player.child("shared.dat")?)?;
    assert!(
        f.plan()?
            .prepare_for(&f.hub, &Job::default(), true)
            .is_err()
    );
    assert_eq!(fs::read_dir(f.parent.path())?.count(), 0);
    assert_eq!(fs::read(&original)?, b"keep");
    assert_eq!(f.hub.find(&f.id)?.path, f.player.path());
    Ok(())
}

#[test]
fn cross_volume_move_removes_only_verified_originals_after_profile_commit() -> Result<()> {
    let mut f = fixture(true)?;
    let ready = f.plan()?.prepare_for(&f.hub, &Job::default(), true)?;
    let finish = ready.publish(&f.hub, &mut f.profile)?.unwrap();
    let item = f.hub.find(&f.id)?;
    assert_eq!(item.path, f.parent.child("Old location")?);
    assert_ne!(item.created_folder()?, FolderId::read(f.player.path())?);
    assert_eq!(
        fs::read(f.player.child("saves/World/level.dat")?)?,
        b"world"
    );
    finish.finish(&f.hub, &Job::default())?;
    assert!(!f.player.path().exists());
    assert_eq!(
        fs::read(item.root()?.child("saves/World/level.dat")?)?,
        b"world"
    );
    assert!(item.root()?.child("backups/empty")?.is_dir());
    f.profile.review_deletion(&item)?;
    Ok(())
}

#[test]
fn cannot_move_into_or_away_with_another_profile() -> Result<()> {
    let mut f = fixture(true)?;
    let other = f.parent.dir("Second player")?;
    let other_profile = Instance::standalone("Second player", other.path())?;
    f.profile.edit(|data| data.register(other_profile))?;
    let hub = Hub::new(&f.profile.root, &f.profile.data.instances)?;
    assert!(Review::inspect(&hub, &f.id, other.path()).is_err());
    let nested = f.player.dir("nested")?;
    fs::write(nested.child(CLIENT_CONFIG)?, b"{}")?;
    let foreign = nested.dir(".minecraft-core-state")?.child("folder-owner")?;
    fs::write(&foreign, b"another profile")?;
    assert!(f.plan()?.prepare(&f.hub, &Job::default()).is_err());
    assert_eq!(fs::read(foreign)?, b"another profile");
    Ok(())
}

#[test]
fn change_to_stage_cannot_replace_or_remove_an_unrelated_folder() -> Result<()> {
    let mut f = fixture(true)?;
    let ready = f.plan()?.prepare_for(&f.hub, &Job::default(), true)?;
    let temp = fs::read_dir(f.parent.path())?.next().unwrap()?.path();
    let before = f.parent.path().join("previous stage");
    fs::rename(&temp, &before)?;
    fs::create_dir(&temp)?;
    fs::write(temp.join("unrelated"), b"preserve")?;
    assert!(ready.publish(&f.hub, &mut f.profile).is_err());
    assert_eq!(fs::read(temp.join("unrelated"))?, b"preserve");
    assert_eq!(fs::read(f.player.child("options.txt")?)?, b"unchanged");
    assert_eq!(f.hub.find(&f.id)?.path, f.player.path());
    Ok(())
}

#[test]
fn cancelling_a_copied_profile_retains_original_and_cleans_the_temporary_folder() -> Result<()> {
    let mut f = fixture(false)?;
    let job = Job::default();
    let ready = f.plan()?.prepare_for(&f.hub, &job, true)?;
    assert!(job.request_cancel());
    assert!(ready.publish(&f.hub, &mut f.profile).is_err());
    assert_eq!(fs::read_dir(f.parent.path())?.count(), 0);
    assert_eq!(
        fs::read(f.player.child("saves/World/level.dat")?)?,
        b"world"
    );
    assert_eq!(f.hub.find(&f.id)?.path, f.player.path());
    Ok(())
}

#[test]
fn cross_drive_move_preserves_a_large_file_empty_files_and_long_paths() -> Result<()> {
    let mut f = fixture(true)?;
    let folder = format!("saves/World/{}", "dimensions/".repeat(19));
    let side = f.player.dir(folder.trim_end_matches('/'))?;
    let payload = vec![83u8; 9 * 1024 * 1024];
    fs::write(side.child("region.dat")?, &payload)?;
    fs::write(side.child("empty")?, [])?;
    let job = Job::default();
    let ready = f.plan()?.prepare_for(&f.hub, &job, true)?;
    let finish = ready.publish(&f.hub, &mut f.profile)?.unwrap();
    finish.finish(&f.hub, &Job::default())?;
    let moved = f.hub.find(&f.id)?.root()?;
    assert_eq!(
        fs::read(moved.child(&format!("{folder}region.dat"))?)?.as_slice(),
        payload
    );
    assert_eq!(
        fs::metadata(moved.child(&format!("{folder}empty"))?)?.len(),
        0
    );
    Ok(())
}

#[test]
fn changed_files_after_a_copy_are_kept_and_reported() -> Result<()> {
    let mut f = fixture(true)?;
    let ready = f.plan()?.prepare_for(&f.hub, &Job::default(), true)?;
    let finish = ready.publish(&f.hub, &mut f.profile)?.unwrap();
    fs::write(f.player.child("options.txt")?, b"changed")?;
    fs::write(f.player.child("new.txt")?, b"unexpected")?;
    assert!(finish.finish(&f.hub, &Job::default()).is_err());
    assert_eq!(fs::read(f.player.child("options.txt")?)?, b"changed");
    assert_eq!(fs::read(f.player.child("new.txt")?)?, b"unexpected");
    assert_eq!(
        fs::read(f.hub.find(&f.id)?.root()?.child("options.txt")?)?,
        b"unchanged"
    );
    Ok(())
}

#[test]
fn interrupted_rename_recognizes_only_the_reviewed_folder_on_reopen() -> Result<()> {
    for moved in [true, false] {
        let mut f = fixture(true)?;
        let plan = f.plan()?;
        let original = FolderId::read(f.player.path())?;
        let intent = Intent {
            target: plan.target.clone(),
            folder: original.clone(),
        };
        f.profile.edit(|data| {
            data.instances[0]
                .extra
                .insert(PENDING.into(), serde_json::to_value(&intent)?);
            Ok(())
        })?;
        drop(f.profile);
        if moved {
            rename(f.player.path(), &plan.target)?;
        }
        let mut opened = Profile::open(f.hub.profile.path())?;
        opened.recover_client_move()?;
        let item = opened.data.selected().unwrap();
        assert!(!item.extra.contains_key(PENDING));
        assert_eq!(item.created_folder()?, original);
        assert_eq!(
            item.path,
            if moved {
                plan.destination()
            } else {
                plan.source()
            }
        );
        assert_eq!(fs::read(item.root()?.child("options.txt")?)?, b"unchanged");
    }
    Ok(())
}

#[test]
fn a_copied_marker_does_not_make_a_replacement_folder_safe_to_move() -> Result<()> {
    let f = fixture(true)?;
    let plan = f.plan()?;
    let new = f.player.path().with_file_name("replaced");
    rename(f.player.path(), &new)?;
    let replacement = Root::create(f.player.path())?;
    let marker = ".minecraft-core-state/folder-owner";
    replacement.dir(".minecraft-core-state")?;
    fs::copy(new.join(marker), replacement.child(marker)?)?;
    fs::copy(new.join(CLIENT_CONFIG), replacement.child(CLIENT_CONFIG)?)?;
    assert!(plan.prepare(&f.hub, &Job::default()).is_err());
    assert!(f.plan().is_err());
    assert_eq!(fs::read(new.join("options.txt"))?, b"unchanged");
    Ok(())
}

#[test]
fn transfer_rolls_back_if_settings_close_before_publish() -> Result<()> {
    let mut f = fixture(true)?;
    let ready = f.plan()?.prepare_for(&f.hub, &Job::default(), true)?;
    fs::write(&f.profile.path, b"{}")?;
    assert!(ready.publish(&f.hub, &mut f.profile).is_err());
    assert_eq!(fs::read_dir(f.parent.path())?.count(), 0);
    assert_eq!(fs::read(f.player.child("options.txt")?)?, b"unchanged");
    assert_eq!(
        f.hub.find(&f.id)?.created_folder()?,
        FolderId::read(f.player.path())?
    );
    Ok(())
}

#[test]
#[ignore = "Uses two temporary folders on separate drives. Set MC_QA_MOVE_TO to an existing parent on the other drive."]
fn full_client_tree_on_two_drives() -> Result<()> {
    use std::time::Instant;
    let mut f = fixture(true)?;
    let path = PathBuf::from(std::env::var_os("MC_QA_MOVE_TO").context("Set MC_QA_MOVE_TO")?);
    let temp = tempfile::Builder::new()
        .prefix("CoreMoveTest-")
        .tempdir_in(path)?;
    let job = Job::default();
    // Approximate a large installed pack. All bytes (including the world)
    // are generated inside this test. No installed game is opened.
    let _ = removal_guards(&f.profile.data.instances)?;
    let mut files = inspect_count(f.player.path())?;
    let sample = std::env::var_os("MC_QA_MOVE_SAMPLE").is_some();
    let count = if sample { 1_024 } else { 18_598 };
    let remaining = count - files;
    // Large JARs and pack assets interleaved with much smaller configuration
    // files. Use different contents so the test would catch swapped files.
    let content = |i: usize| {
        let (extension, size) = match i % 72 {
            0 => (".jar", 6 * 1024 * 1024),
            1..=29 => (".json", 8 * 1024),
            30..=44 => ("", 38 * 1024),
            45..=58 => (".png", 22 * 1024),
            _ => (".toml", 2 * 1024),
        };
        let mut bytes = vec![(i % 251) as u8; size];
        bytes[..8].copy_from_slice(&(i as u64).to_le_bytes());
        (format!("{i:08x}{extension}"), bytes)
    };
    let size = std::sync::atomic::AtomicU64::new(0);
    let folders = (0..128)
        .map(|n| f.player.dir(&format!("assets/objects/{n:02x}")))
        .collect::<Result<Vec<_>>>()?;
    let generation = Instant::now();
    crate::job::files::parallel(0..remaining, &job, |i| {
        let (name, bytes) = content(i);
        let path = folders[i % folders.len()].path().join(name);
        size.fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
        fs::write(path, bytes)?;
        Ok(())
    })?;
    files = inspect_count(f.player.path())?;
    assert_eq!(files, count);
    eprintln!(
        "Fixture: {files} files, {} bytes plus settings generated in {:?}",
        size.into_inner(),
        generation.elapsed()
    );
    let start = Instant::now();
    let one = f.plan()?;
    assert!(!one.across_drives());
    let stage = one.prepare(&f.hub, &job)?;
    let handoff = Instant::now();
    assert!(stage.publish(&f.hub, &mut f.profile)?.is_none());
    let same = handoff.elapsed();
    eprintln!(
        "Same volume total {:?}, settings and rename {same:?}",
        start.elapsed()
    );
    let old = f.hub.find(&f.id)?.path;
    let job = Job::default();
    let start = Instant::now();
    let other = Review::inspect(&f.hub, &f.id, temp.path())?;
    ensure!(
        other.across_drives(),
        "Set MC_QA_MOVE_TO to a different drive."
    );
    let ready = other.prepare(&f.hub, &job)?;
    let before = start.elapsed();
    let handoff = Instant::now();
    let finish = ready
        .publish(&f.hub, &mut f.profile)?
        .context("No transfer")?;
    let swap = handoff.elapsed();
    let end = Instant::now();
    finish.finish(&f.hub, &Job::default())?;
    eprintln!(
        "Cross volume total {:?}, copy and verify {before:?}, settings and rename {swap:?}, cleanup {:?}",
        start.elapsed(),
        end.elapsed()
    );
    let item = f.hub.find(&f.id)?;
    item.created_folder()?;
    assert!(!old.exists() && !f.player.path().exists());
    assert_eq!(inspect_count(&item.path)?, files);
    assert_eq!(fs::read(item.path.join("saves/World/level.dat"))?, b"world");
    for i in [0, 1, remaining - 1] {
        let (name, expected) = content(i);
        let folder = format!("assets/objects/{:02x}", i % folders.len());
        assert_eq!(fs::read(item.path.join(folder).join(name))?, expected);
    }
    drop(f);
    temp.close()?;
    Ok(())
}

fn inspect_count(folder: &Path) -> Result<usize> {
    let mut n = 0;
    for file in walkdir::WalkDir::new(folder) {
        n += usize::from(file?.file_type().is_file());
    }
    Ok(n)
}
