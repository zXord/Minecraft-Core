use super::*;
impl Watch {
    pub fn new(id: &str, name: &str, mc: &str, loader: &str, version: &str) -> Result<Self> {
        let kind = (!loader.is_empty() && loader != "vanilla").then_some(loader);
        if let Some(kind) = kind {
            segment(kind)?;
        }
        if !version.is_empty() {
            segment(version)?;
        }
        Ok(Self {
            project_id: segment(id)?.into(),
            mod_name: name.into(),
            target: Target {
                mc: segment(mc)?.into(),
                loader: kind.map(String::from),
                loader_version: (!version.is_empty()).then(|| version.into()),
                fabric: (loader == "fabric").then(|| version.into()),
            },
        })
    }
    pub(crate) fn key(&self) -> (&str, &str, &str, &str) {
        let loader = self
            .target
            .loader
            .as_deref()
            .unwrap_or(if self.target.fabric.is_some() {
                "fabric"
            } else {
                ""
            });
        (
            &self.project_id,
            &self.target.mc,
            loader,
            self.target
                .loader_version
                .as_ref()
                .or(self.target.fabric.as_ref())
                .map(String::as_str)
                .unwrap_or_default(),
        )
    }
}

pub(crate) fn watch_state(root: &Root) -> Result<Value> {
    let mut data: Value = read_or_default(&root.child(WATCHES)?)?;
    if data.is_null() {
        data = json!({"watches":[],"lastCheck":null,"nextCheck":null});
    }
    ensure!(data["watches"].is_array(), "Invalid mod watches");
    Ok(data)
}
pub fn watch_times(root: &Root) -> Result<(Option<String>, Option<String>)> {
    let data = watch_state(root)?;
    Ok((
        data["lastCheck"].as_str().map(str::to_owned),
        data["nextCheck"].as_str().map(str::to_owned),
    ))
}
pub fn watches(root: &Root) -> Result<Vec<Watch>> {
    Ok(serde_json::from_value(
        watch_state(root)?["watches"].take(),
    )?)
}
pub fn watch(root: &Root, target: &Watch, enabled: bool) -> Result<()> {
    let mut batch = Batch::live(root)?;
    let mut data = watch_state(root)?;
    let entries = data["watches"].as_array_mut().unwrap();
    let exists = entries.iter().any(|row| {
        serde_json::from_value::<Watch>(row.clone()).is_ok_and(|w| w.key() == target.key())
    });
    if exists == enabled {
        return Ok(());
    }
    if enabled {
        ensure!(entries.len() < 10000, "Too many mod watches");
        let mut row = json!(target);
        row["addedAt"] = json!(Utc::now().to_rfc3339());
        row["lastChecked"] = Value::Null;
        entries.push(row);
    } else {
        entries.retain(|row| {
            !serde_json::from_value::<Watch>(row.clone()).is_ok_and(|w| w.key() == target.key())
        });
    }
    batch.json(WATCHES, &data)?;
    batch.commit(&Job::default())
}
pub fn history(root: &Root) -> Result<Vec<Value>> {
    read_or_default(&root.child(HISTORY)?)
}
pub fn clear_watch_history(root: &Root) -> Result<()> {
    let mut batch = Batch::live(root)?;
    batch.json(HISTORY, &json!([]))?;
    batch.commit(&Job::default())
}
pub fn clear_watches(root: &Root) -> Result<()> {
    let mut batch = Batch::live(root)?;
    let mut data = watch_state(root)?;
    data["watches"] = json!([]);
    data["lastCheck"] = Value::Null;
    data["nextCheck"] = Value::Null;
    batch.json(WATCHES, &data)?;
    batch.commit(&Job::default())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WatchOptions {
    pub hours: u8,
    pub windows: bool,
}
impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            hours: 12,
            windows: false,
        }
    }
}
impl WatchOptions {
    pub fn read(settings: &crate::profile::Settings) -> Self {
        let Some(options) = settings.extra.get("modWatch") else {
            return Self::default();
        };
        Self {
            hours: if options["intervalHours"] == 24 {
                24
            } else {
                12
            },
            windows: options["showWindowsNotifications"] == true,
        }
    }
    pub fn save(self, settings: &mut crate::profile::Settings) -> Result<()> {
        ensure!(matches!(self.hours, 12 | 24), "Choose 12 or 24 hours");
        let options = settings
            .extra
            .entry("modWatch".into())
            .or_insert_with(|| json!({}));
        ensure!(options.is_object(), "Invalid mod watch preferences");
        options["intervalHours"] = json!(self.hours);
        options["showWindowsNotifications"] = json!(self.windows);
        Ok(())
    }
}

pub fn watch_due(root: &Root, hours: u8) -> Result<bool> {
    if !root.child(WATCHES)?.is_file() {
        return Ok(false);
    }
    let data = watch_state(root)?;
    if data["watches"].as_array().is_none_or(Vec::is_empty) {
        return Ok(false);
    }
    ensure!(matches!(hours, 12 | 24), "Choose 12 or 24 hours");
    if let Some(stamp) = data["lastCheck"].as_str() {
        let last = chrono::DateTime::parse_from_rfc3339(stamp)?;
        return Ok(
            Utc::now().signed_duration_since(last) >= chrono::Duration::hours(i64::from(hours))
        );
    }
    Ok(match data["nextCheck"].as_str() {
        Some(stamp) => chrono::DateTime::parse_from_rfc3339(stamp)? <= Utc::now(),
        None => true,
    })
}

pub fn check_watches(root: &Root, web: &Web, hours: u8, job: &Job) -> Result<Vec<Value>> {
    ensure!(matches!(hours, 12 | 24), "Choose 12 or 24 hours");
    let source = watch_state(root)?;
    let rows = source["watches"].as_array().unwrap();
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let mut checked = Vec::new();
    let mut failure = None;
    for (i, row) in rows.iter().enumerate() {
        job.check()?;
        let w: Watch = serde_json::from_value(row.clone())?;
        job.report(
            format!("Checking {}", w.mod_name),
            i as u64,
            rows.len() as u64,
        );
        let (id, mc, loader, version) = w.key();
        let target = crate::runtime::Runtime::new(mc, loader, version).ok();
        match catalog::versions(web, id, "mod", mc, loader) {
            Ok(releases) => checked.push((
                row,
                releases
                    .into_iter()
                    .find(|release| {
                        target
                            .as_ref()
                            .is_none_or(|rt| release.supports_runtime(rt))
                    })
                    .map(|release| release.number),
            )),
            Err(error) => failure = Some(error),
        }
    }
    job.check()?;
    if checked.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
    }
    publish_checks(root, &checked, hours, job)
}

/// Resolve results against the latest file after network I/O. Clearing or
/// replacing a watch during a check must not bring it back or create an alert.
fn publish_checks(
    root: &Root,
    checked: &[(&Value, Option<String>)],
    hours: u8,
    job: &Job,
) -> Result<Vec<Value>> {
    let mut batch = Batch::live(root)?;
    let mut data = watch_state(root)?;
    let mut history = history(root)?;
    let mut notifications = vec![];
    let now = Utc::now();
    let mut remaining = vec![];
    let mut changed = false;
    for mut row in data["watches"].as_array().unwrap().clone() {
        job.check()?;
        let Some((_, result)) = checked.iter().find(|(original, _)| **original == row) else {
            remaining.push(row);
            continue;
        };
        changed = true;
        if let Some(version) = result {
            row["versionFound"] = json!(version);
            row["foundAt"] = json!(now.to_rfc3339());
            history.insert(0, row.clone());
            notifications.push(row);
        } else {
            row["lastChecked"] = json!(now.to_rfc3339());
            remaining.push(row);
        }
    }
    if !changed {
        return Ok(vec![]);
    }
    data["watches"] = json!(remaining);
    data["lastCheck"] = json!(now.to_rfc3339());
    data["nextCheck"] = json!((now + chrono::Duration::hours(i64::from(hours))).to_rfc3339());
    if !notifications.is_empty() {
        history.truncate(200);
        batch.json(HISTORY, &history)?;
    }
    batch.json(WATCHES, &data)?;
    batch.commit(job)?;
    Ok(notifications)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignored_late_results_never_revive_removed_watches() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = Root::open(tmp.path())?;
        let target = Watch::new("abcdefgh", "Example", "1.21.1", "fabric", "0.16.0")?;
        watch(&root, &target, true)?;
        let original = watch_state(&root)?;
        let before = &original["watches"][0];
        clear_watches(&root)?;
        let checked = [(before, Some("v1".into()))];
        assert!(publish_checks(&root, &checked, 24, &Job::default())?.is_empty());
        assert!(history(&root)?.is_empty());
        watch(&root, &target, true)?;
        let current = watch_state(&root)?;
        let found = publish_checks(
            &root,
            &[(&current["watches"][0], Some("v2".into()))],
            24,
            &Job::default(),
        )?;
        assert_eq!(found[0]["versionFound"], "v2");
        assert!(found[0]["foundAt"].is_string());
        assert_eq!(history(&root)?, found);
        let data = watch_state(&root)?;
        let time = |key: &str| chrono::DateTime::parse_from_rfc3339(data[key].as_str().unwrap());
        assert_eq!(
            time("nextCheck")? - time("lastCheck")?,
            chrono::Duration::hours(24)
        );
        Ok(())
    }
}
