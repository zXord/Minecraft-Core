use super::*;
use std::{
    fs,
    time::{Duration, Instant},
};

#[test]
fn only_successful_program_removal_can_clear_data() -> Result<()> {
    for success in [false, true] {
        let tmp = tempfile::tempdir()?;
        let stage = tmp.path().join("setup");
        fs::create_dir(&stage)?;
        let app = tmp.path().join("profile");
        drop(crate::profile::Profile::open(&app)?);
        let logs = app.join("logs");
        fs::create_dir_all(&logs)?;
        fs::write(logs.join("example"), "keep until confirmed")?;
        let review = Review::inspect(&app)?;
        std::thread::scope(|scope| -> Result<()> {
            let started = Instant::now();
            let wait = scope.spawn(|| {
                apply(
                    &stage,
                    Some(review),
                    Choices {
                        data: true,
                        games: false,
                    },
                )
            });
            while !stage.join("apply").exists()
                && !wait.is_finished()
                && started.elapsed() < Duration::from_secs(4)
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(logs.join("example").is_file());
            fs::write(stage.join(if success { "done" } else { "failed" }), "")?;
            assert!(stage.join("apply").exists());
            assert_eq!(wait.join().unwrap().is_ok(), success);
            assert_eq!(logs.exists(), !success);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn missing_review_or_stale_completion_cannot_request_work() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(
        apply(
            dir.path(),
            None,
            Choices {
                data: false,
                games: true
            }
        )
        .is_err()
    );
    assert!(!dir.path().join("apply").exists());
    fs::write(dir.path().join("done"), "")?;
    assert!(apply(dir.path(), None, Choices::default()).is_err());
    assert!(!dir.path().join("apply").exists());
    Ok(())
}
