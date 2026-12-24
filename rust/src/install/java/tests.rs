use super::*;

fn image(root: &Root, major: u8, managed: bool) -> Result<PathBuf> {
    let home = root.dir(&format!("java/java-{major}"))?;
    let bin = home.dir("bin")?.child("java.exe")?;
    fs::write(&bin, b"image")?;
    fs::write(
        home.child("release")?,
        format!("JAVA_VERSION=\"{major}.0.2\"\n"),
    )?;
    if managed {
        record(&home, &Job::default())?;
    }
    Ok(bin)
}

#[test]
fn cleanup_only_retires_unchanged_owned_runtimes_after_the_local_version_is_ready() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let app = root.dir("game")?;
    let obsolete = image(&app, 17, true)?;
    let user = image(&app, 11, false)?;
    let edited = image(&app, 8, true)?;
    let extra = image(&app, 9, true)?;
    let active = image(&app, 21, true)?;
    let global = image(&root, 21, true)?;
    fs::write(&edited, b"custom launcher")?;
    fs::write(app.child("java/java-9/custom.ini")?, b"keep")?;
    let job = Job::default();
    finish_java(&app, &global, &job);
    assert!(obsolete.exists());
    finish_java(&app, &app.child("java/java-18/bin/java.exe")?, &job);
    assert!(obsolete.exists());
    let held = app.guard(".minecraft-core-runtime.lock")?;
    finish_java(&app, &active, &job);
    assert!(obsolete.exists(), "Never prune while an instance is in use");
    drop(held);
    let cancelled = Job::default();
    cancelled.cancel();
    finish_java(&app, &active, &cancelled);
    assert!(obsolete.exists());
    finish_java(&app, &active, &job);
    assert!(!obsolete.exists());
    assert!(!app.child("java/java-17")?.exists());
    for kept in [edited, extra, user, active, global] {
        assert!(kept.is_file(), "{}", kept.display());
    }
    assert_eq!(fs::read(app.child("java/java-9/custom.ini")?)?, b"keep");
    Ok(())
}

#[test]
fn cleanup_preserves_an_incomplete_active_image_and_shared_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let game = base.dir("game")?;
    let old = image(&game, 17, true)?;
    let active = image(&game, 21, true)?;
    fs::remove_file(game.child("java/java-21/release")?)?;
    let job = Job::default();
    finish_java(&game, &active, &job);
    assert!(old.exists());
    let active = image(&game, 21, true)?;
    let shared = base.child("java.exe")?;
    fs::hard_link(&old, &shared)?;
    finish_java(&game, &active, &job);
    assert!(old.exists() && shared.exists());
    Ok(())
}

#[test]
fn nested_legacy_runtime_must_match_the_requested_major_and_stay_inside_its_folder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let outer = root.dir("java/java-21")?;
    let wrong = outer.dir("a-old/jre")?;
    fs::write(wrong.dir("bin")?.child("java.exe")?, b"old")?;
    fs::write(wrong.child("release")?, b"JAVA_VERSION=\"17.0.8\"")?;
    assert!(java_path(&root, 21)?.is_none());
    let nested = outer.dir("jdk-21.0.13+9-jre")?;
    let path = nested.dir("bin")?.child("java.exe")?;
    fs::write(&path, b"jvm")?;
    fs::write(nested.child("release")?, b"JAVA_VERSION=\"21.0.13\"\r\n")?;
    assert_eq!(java_path(&root, 21)?, Some(path.clone()));
    assert!(java_path(&root, 17)?.is_none());
    let direct = image(&root, 21, false)?;
    assert_eq!(java_path(&root, 21)?, Some(direct));
    assert_eq!(fs::read(path)?, b"jvm");
    Ok(())
}
