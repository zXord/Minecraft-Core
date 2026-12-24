//! Keep both leaves the current file in place. The only other destination
//! the reviewer can accept is a sibling chosen when the plan was built.
use super::*;

fn protected(key: &str) -> bool {
    key.split('/').any(|s| {
        matches!(
            s,
            "secrets" | "certificates" | "credentials" | "private" | "tokens"
        ) || s.ends_with(".pem")
            || s.ends_with(".key")
            || s.ends_with(".p12")
            || s.starts_with(".env")
            || s.contains("password")
            || s.contains("secret")
            || s.contains("token")
    })
}

impl Review {
    pub(super) fn approve_alternates(&mut self, job: &Job) -> Result<()> {
        if self.changes.conflicts.is_empty() || self.kind != Kind::Server {
            return Ok(());
        }
        let mut occupied = BTreeSet::new();
        for path in self.expected.keys() {
            let key = path.to_lowercase();
            for (index, _) in key.match_indices('/') {
                occupied.insert(key[..index].to_owned());
            }
            occupied.insert(key);
        }
        for path in &self.changes.conflicts {
            job.check()?;
            let key = path.to_lowercase();
            if !self.replaces(path) || protected(&key) || input::seed(self.kind, &key) {
                continue;
            }
            let extension = std::path::Path::new(path)
                .extension()
                .and_then(|v| v.to_str());
            let (stem, ext) =
                path.split_at(extension.map_or(path.len(), |s| path.len() - s.len() - 1));
            for i in 1..=100 {
                let candidate = if i == 1 {
                    format!("{stem}.pack{ext}")
                } else {
                    format!("{stem}.pack-{i}{ext}")
                };
                let Ok(k) = input::check_path(self.kind, &candidate) else {
                    continue;
                };
                if occupied.contains(&k)
                    || self
                        .root
                        .child(&candidate)
                        .and_then(|p| Ok(p.try_exists()?))
                        .unwrap_or(true)
                {
                    continue;
                }
                occupied.insert(k);
                self.alternates.insert(path.clone(), candidate);
                break;
            }
        }
        Ok(())
    }
    pub fn alternate(&self, path: &str) -> Option<&str> {
        self.alternates.get(path).map(String::as_str)
    }
    pub fn validate_choices(&self, choices: &Decisions) -> Result<()> {
        ensure!(
            self.changes.conflicts.len() == choices.len()
                && self
                    .changes
                    .conflicts
                    .iter()
                    .all(|n| choices.contains_key(n)),
            "Choose what to do with each conflicting file"
        );
        let mut entries = self.content.entries().len();
        for (path, decision) in choices {
            if *decision == Decision::KeepBoth {
                let alternative = self
                    .alternate(path)
                    .context("This file has no approved alternate")?;
                ensure!(
                    !self.root.child(alternative)?.try_exists()?,
                    "The alternate destination {alternative} changed. Review again."
                );
                entries += 1;
            }
        }
        ensure!(
            self.kind != Kind::Server || entries <= 10_000,
            "Too many server pack files"
        );
        Ok(())
    }
}
