//! A running player or a short visit in the console counts immediately.
//! After a restart Minecraft's own player saves supply the durable evidence.
//! Never infer play from world ticks, launcher connections or server uptime.
use super::*;
use crate::{process::Process, storage};
use chrono::Utc;

impl Schedule {
    pub(crate) fn has_player_activity(
        &self,
        root: &Root,
        process: Option<&Process>,
        now: DateTime<Utc>,
        job: &Job,
    ) -> Result<bool> {
        job.check()?;
        self.validate()?;
        let since = match (self.player_checkpoint, &self.last_run) {
            (Some(started), _) => started,
            (_, Some(last)) => DateTime::parse_from_rfc3339(last)?.with_timezone(&Utc),
            // Imported saves from years ago should not trigger a new schedule.
            _ => now - Duration::milliseconds(self.frequency),
        };
        if since > now || process.is_some_and(|server| server.played_since(since)) {
            return Ok(true);
        }
        let [world, ..] = backup::world_names(root)?;
        // Only enumerate player folders when a run falls due. No player
        // contents, identifiers, chat or additional tracking files are needed.
        for folder in ["playerdata", "players/data", "players"] {
            let path = root.child(&format!("{world}/{folder}"))?;
            if !path.try_exists()? {
                continue;
            }
            for entry in std::fs::read_dir(path)? {
                job.check()?;
                let entry = entry?;
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".dat")) else {
                    continue;
                };
                let player = if folder == "players" {
                    crate::players::valid_name(id)
                } else {
                    uuid::Uuid::parse_str(id).is_ok_and(|v| !v.is_nil())
                };
                if player {
                    let metadata = entry.metadata()?;
                    if metadata.is_file()
                        && !storage::linked(&metadata)
                        && DateTime::<Utc>::from(metadata.modified()?) > since
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Kind;

    #[test]
    fn a_late_first_poll_does_not_lose_an_early_visit() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let file = root
            .dir("world/playerdata")?
            .child("448bd820-5b77-47ea-8d05-79ec991edbfe.dat")?;
        let mut config = Server::default();
        Schedule {
            enabled: true,
            frequency: 900_000,
            ..Default::default()
        }
        .write(&mut config)?;
        let clock = Schedule::read(&config)?;
        let now = Utc::now();
        let saved = std::fs::File::create_new(file)?;
        let check = now + Duration::minutes(15) + Duration::seconds(10);
        saved.set_modified((now - Duration::days(30)).into())?;
        assert!(!clock.has_player_activity(&root, None, check, &Job::default())?);
        saved.set_modified((now + Duration::seconds(1)).into())?;
        assert!(clock.has_player_activity(&root, None, check, &Job::default())?);
        Ok(())
    }

    #[test]
    fn active_and_brief_visits_count_once_but_chat_and_launcher_pings_do_not() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = Root::open(temp.path())?;
        let job = Job::default();
        let mut clock = Schedule::default();
        let fake = Process::fixture(
            Kind::Server,
            &[
                "[Server thread/INFO]: <Guest> Nope joined the game",
                "[Server thread/INFO]: There are 0 of a max of 20 players online",
                "[Server thread/INFO]: Saved the game",
            ],
        );
        assert!(!clock.has_player_activity(&root, Some(&fake), Utc::now(), &job)?);
        let join = "[Server thread/INFO]: Guest joined the game";
        let leave = "[Server thread/INFO]: Guest left the game";
        let visitor = Process::fixture(Kind::Server, &[join, leave]);
        assert!(clock.has_player_activity(&root, Some(&visitor), Utc::now(), &job)?);
        clock.player_checkpoint = Some(Utc::now());
        assert!(!clock.has_player_activity(&root, Some(&visitor), Utc::now(), &job)?);
        let online = Process::fixture(Kind::Server, &[join]);
        clock.player_checkpoint = Some(Utc::now());
        assert!(clock.has_player_activity(&root, Some(&online), Utc::now(), &job)?);
        Ok(())
    }
}
