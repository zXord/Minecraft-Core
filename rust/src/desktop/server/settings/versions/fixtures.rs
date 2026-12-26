use super::*;
use crate::mods::transition::{Change, Effect, Transition};

fn rows() -> Vec<Change> {
    [
        ("Test One", "one.jar", "1.0", "OneOne12", Effect::Disable),
        ("Test Two", "two.jar", "2.0", "TwoTwo12", Effect::Update),
        ("Test Three", "three.jar", "3.0", "Three123", Effect::Keep),
    ]
    .into_iter()
    .map(|(name, file, version, id, effect)| Change {
        name: name.into(),
        file: file.into(),
        version: version.into(),
        project: Some(id.to_owned()),
        location: mods::Location::Mods,
        effect,
        target: (effect == Effect::Update).then(|| ("2.1".into(), "two-2.1.jar".into())),
    })
    .collect()
}

impl Desktop {
    pub(in crate::desktop) fn fixture_versions(&mut self, name: &str) -> Result<()> {
        self.go(Page::Settings);
        self.profile_tab = ProfileTab::Versions;
        let runtime = self.setup.runtime()?;
        self.setup.releases = vec![runtime.minecraft_version.clone()];
        if matches!(name, "versions-complete" | "versions-summary") {
            let c = &self.server.config;
            self.server.versions.receipt = Some(receipt::Completion::new(c, c, rows()));
            return Ok(());
        }
        if name != "versions-checking" {
            let plan = Transition::review(&self.root()?, &runtime, &self.hub.web, &Job::default())?;
            let mut review = Review::new(runtime, plan, self.server.config.version.clone());
            review.changes = results::Compatibility::new(rows());
            if name == "versions-expanded" {
                review.changes.fixture_expand(1);
            }
            self.server.versions.plan = Some(review);
        }
        if matches!(
            name,
            "versions-checking" | "versions-updating" | "versions-writing" | "versions-verifying"
        ) {
            use crate::job::BackupStep;
            let job = Job::observed();
            let label = if name == "versions-checking" {
                workflow::CHECK
            } else {
                match name {
                    "versions-writing" => job.backup_step(
                        BackupStep::Write {
                            files: 96312,
                            count: 130352,
                        },
                        9_019_431_322,
                        20 << 30,
                    ),
                    "versions-verifying" => job.backup_step(BackupStep::Verify, 12 << 30, 15 << 30),
                    _ => job.backup_step(BackupStep::Scan, 12480, 0),
                }
                workflow::UPDATE
            };
            self.task = Some(Task {
                label: label.into(),
                job,
                started: Instant::now(),
            });
        }
        Ok(())
    }
    pub(in crate::desktop) fn fixture_version_dialog(&mut self) -> Result<()> {
        self.confirm_version()
    }
}

impl Desktop {
    pub(in crate::desktop) fn fixture_watches(&mut self, name: &str) -> Result<()> {
        if name == "versions" {
            self.setup.mc.clear();
            self.setup.releases = vec!["1.21.1".into(), "1.20.1".into()];
            return Ok(());
        }
        if name != "watch-empty" {
            let root = self.root()?;
            mods::watch(
                &root,
                &mods::Watch::new(
                    "Watch123",
                    "Watched Example",
                    "1.21.1",
                    "neoforge",
                    "21.1.1",
                )?,
                true,
            )?;
            let history = root.child("minecraft-core-configs/mod-availability-history.json")?;
            std::fs::write(
                history,
                serde_json::to_vec(
                    &serde_json::json!([{"modName":"Available Example","versionFound":"1.2.3","foundAt":"2026-12-03T08:10:20Z","target":{"mc":"1.20.1","fabric":"0.16.10"}}]),
                )?,
            )?;
        }
        let mut view = Watches::load(self)?;
        if name == "watch-settings" {
            view.open_preferences();
        }
        self.server.versions.watches = Some(view);
        Ok(())
    }
}
