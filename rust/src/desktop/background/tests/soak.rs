//! Exercise the production 15-minute schedule with the real wall clock.
//! No installed profile, game process, network service or artificial deadline.
use super::*;
use crate::backup::{self, Backup, Retention, Scope};
use std::{fs, io::Read};

struct Check {
    server: Instance,
    manual: Backup,
    recent: Vec<Backup>,
    removed: u64,
    runs: u32,
}

impl Check {
    fn new(server: Instance, gated: bool) -> Result<Self> {
        let root = server.root()?;
        let mut config = Server::default();
        Schedule {
            enabled: true,
            run_on_launch: true,
            only_after_play: gated,
            frequency: 900_000,
            retention: Some(Retention {
                max_count: Some(2),
                min_keep: 1,
                ..Default::default()
            }),
            ..Default::default()
        }
        .write(&mut config)?;
        config.save(&root)?;
        let world = root.dir("world")?;
        fs::write(world.child("level.dat")?, b"initial")?;
        fs::write(world.dir("region")?.child("r.0.0.mca")?, vec![0; 131072])?;
        let manual = backup::create(&root, Scope::World, "manual", &Job::default())?;
        Ok(Self {
            server,
            manual,
            recent: vec![],
            removed: 0,
            runs: 0,
        })
    }

    fn check(&mut self, round: u32, ran: bool) -> Result<()> {
        let root = self.server.root()?;
        let actual = backup::list(&root)?;
        if ran {
            self.runs += 1;
            let latest = actual.first().context("Missing new automatic backup")?;
            assert!(latest.automatic);
            let mut zip = zip::ZipArchive::new(fs::File::open(
                root.child(&format!("backups/{}", latest.name))?,
            )?)?;
            let mut marker = String::new();
            zip.by_name("world/level.dat")?
                .read_to_string(&mut marker)?;
            assert_eq!(marker, round.to_string());
            self.recent.insert(0, latest.clone());
            if self.recent.len() > 2 {
                self.removed += self.recent.pop().unwrap().size;
            }
        }
        let expected = self.recent.iter().chain([&self.manual]).collect::<Vec<_>>();
        assert_eq!(actual.iter().collect::<Vec<_>>(), expected);
        assert_eq!(backup::storage_saved(&root)?, self.removed);
        assert!(!transaction::needs_recovery(&root)?);
        Ok(())
    }
}

#[test]
#[ignore = "Eight hours on a real clock. Run alone with --exact and --nocapture"]
fn eight_hours_of_idle_active_and_ungated_intervals() -> Result<()> {
    exercise(32, false)
}

/// The long timer check above drives the queue directly. Exercise the actual
/// worker separately, with no painting or foreground work to advance timers.
#[test]
#[ignore = "90 minutes on the production worker, using three disposable profiles"]
fn hidden_worker_schedules_and_prunes_without_a_single_rendered_frame() -> Result<()> {
    let (tmp, mut app, _, other) = playing()?;
    let base = Root::open(tmp.path())?;
    let new = |name| -> Result<_> { Instance::new(Kind::Server, name, base.dir(name)?.path()) };
    let mut checks = [
        Check::new(other, true)?,
        Check::new(new("Visitors")?, true)?,
        Check::new(new("Control")?, false)?,
    ];
    for check in &checks {
        let root = check.server.root()?;
        let mut settings = Server::load(&root)?;
        let mut schedule = Schedule::read(&settings)?;
        schedule.run_on_launch = false;
        schedule.write(&mut settings)?;
        settings.save(&root)?;
    }
    app.hub
        .update(&checks.each_ref().map(|check| check.server.clone()));
    app.hidden = true;
    app.updates.enabled = false;
    let start = Instant::now();
    app.startup();
    let mut expected = 0;
    for round in 1..=6u32 {
        let visit = round % 2 == 0;
        for (i, check) in checks.iter().enumerate() {
            let world = check.server.root()?.dir("world")?;
            fs::write(world.child("level.dat")?, round.to_string())?;
            if i == 1 && visit {
                fs::write(
                    world
                        .dir("playerdata")?
                        .child("448bd820-5b77-47ea-8d05-79ec991edbfe.dat")?,
                    round.to_string(),
                )?;
            }
        }
        expected += 1 + usize::from(visit);
        loop {
            thread::sleep(Duration::from_secs(1));
            app.dispatch();
            assert!(app.hidden && app.worker.as_ref().is_some_and(Worker::pending));
            let mut reports = 0;
            for entry in app
                .logs
                .entries()
                .iter()
                .filter(|e| e.category == "Automatic backup")
            {
                assert!(!entry.error, "Failed backup for {}", entry.instance);
                reports += 1;
            }
            assert!(reports <= expected, "Unexpected backup in interval {round}");
            assert!(
                start.elapsed().as_secs() < u64::from(round) * 960 + 120,
                "Missing backup"
            );
            if reports == expected {
                break;
            }
        }
        assert!(start.elapsed().as_secs() >= u64::from(round) * 900);
        for (i, check) in checks.iter_mut().enumerate() {
            check.check(round, i == 2 || (i == 1 && visit))?;
        }
        println!(
            "WORKER utc={} interval={round} elapsed_s={} totals={:?}",
            chrono::Utc::now(),
            start.elapsed().as_secs(),
            checks.each_ref().map(|c| c.runs)
        );
    }
    app.shutdown();
    drop(app.worker.take());
    assert_eq!(checks.each_ref().map(|c| c.runs), [0, 3, 6]);
    Ok(())
}

#[test]
fn repeated_app_launches_respect_all_three_activity_and_retention_policies() -> Result<()> {
    exercise(6, true)
}

fn exercise(cycles: u32, launch: bool) -> Result<()> {
    let (tmp, mut app, mut queue, other) = playing()?;
    let base = Root::open(tmp.path())?;
    let new = |name| -> Result<_> { Instance::new(Kind::Server, name, base.dir(name)?.path()) };
    let mut checks = [
        Check::new(other, true)?,
        Check::new(new("Visits")?, true)?,
        Check::new(new("Control")?, false)?,
    ];
    app.hub
        .update(&checks.each_ref().map(|check| check.server.clone()));
    let start = Instant::now();
    println!(
        "SOAK start={} cycles={cycles} on_launch={launch}",
        chrono::Utc::now()
    );
    for check in &checks {
        assert!(queue.backup(&check.server, false)?.is_empty());
    }
    for round in 1..=cycles {
        let visit = round % 2 == 1;
        for (i, check) in checks.iter().enumerate() {
            let world = check.server.root()?.dir("world")?;
            fs::write(world.child("level.dat")?, round.to_string())?;
            if i == 1 && visit {
                let (folder, name) = match round % 6 {
                    1 => ("players/data", "448bd820-5b77-47ea-8d05-79ec991edbfe.dat"),
                    3 => ("playerdata", "448bd820-5b77-47ea-8d05-79ec991edbfe.dat"),
                    _ => ("players", "Guest.dat"),
                };
                fs::write(world.dir(folder)?.child(name)?, round.to_string())?;
            }
        }
        let mut ran = [false; 3];
        // The control is always polled last. Its successful run advances its
        // clock at completion, so the two other timers must have fired by then.
        while !ran[2] {
            if !launch {
                thread::sleep(Duration::from_secs(10));
            }
            for (i, check) in checks.iter().enumerate() {
                if !queue.backup(&check.server, launch)?.is_empty() {
                    assert!(!ran[i], "Repeated run in interval {round}");
                    ran[i] = true;
                }
            }
            app.dispatch();
            assert!(!launch || ran[2], "Missing backup on app launch");
            assert!(
                start.elapsed().as_secs() < u64::from(round) * 930 + 900,
                "Missing scheduled run"
            );
        }
        assert_eq!(
            ran,
            [false, visit, true],
            "Schedule mismatch at interval {round}"
        );
        for (i, check) in checks.iter_mut().enumerate() {
            check.check(round, ran[i])?;
        }
        println!(
            "SOAK utc={} interval={round} elapsed_s={} totals={:?} saved_bytes={:?}",
            chrono::Utc::now(),
            start.elapsed().as_secs(),
            checks.each_ref().map(|c| c.runs),
            checks.each_ref().map(|c| c.removed)
        );
    }
    assert_eq!(checks.each_ref().map(|c| c.runs), [0, cycles / 2, cycles]);
    if !launch {
        assert!(start.elapsed() >= Duration::from_secs(8 * 3600));
    }
    Ok(())
}
