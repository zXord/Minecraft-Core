//! A search only suggests a project. Changes to the local manifest require an
//! explicit version and a click on Confirm. No matching action replaces a JAR.
use super::*;
use crate::{
    catalog::{Filter, Hit},
    net::Web,
};

mod manual;
mod pending;
pub(super) use manual::Manual;
#[cfg(test)]
pub(super) use manual::fixture;
pub(super) use pending::{ImportMatches, read_pending};

struct Lookup<T> {
    job: Job,
    rx: Receiver<Result<T>>,
}
impl<T> Drop for Lookup<T> {
    fn drop(&mut self) {
        self.job.cancel();
    }
}
impl<T: Send + 'static> Lookup<T> {
    fn spawn(app: &Desktop, work: impl FnOnce(&Web) -> Result<T> + Send + 'static) -> Self {
        Self::with_job(app, move |web, _| work(web))
    }
    fn with_job(
        app: &Desktop,
        work: impl FnOnce(&Web, &Job) -> Result<T> + Send + 'static,
    ) -> Self {
        let job = Job::default();
        let cancel = job.clone();
        let web = app.hub.web.for_job(&job);
        let repaint = app.repaint.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if tx.send(work(&web, &cancel)).is_ok() {
                repaint.request_repaint();
            }
        });
        Self { job, rx }
    }
    fn poll(lookup: &mut Option<Self>) -> Option<Result<T>> {
        let result = match lookup.as_ref()?.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Search stopped")),
        };
        *lookup = None;
        Some(result)
    }
}

fn query_name(item: &Item) -> String {
    if !item.info.name.trim().is_empty() {
        return item.info.name.clone();
    }
    item.file
        .rsplit_once('.')
        .map_or(item.file.as_str(), |(name, _)| name)
        .to_string()
}

fn search(web: &Web, kind: &str, loader: &str, search: &str) -> Result<Vec<Hit>> {
    Ok(catalog::search(
        web,
        &Filter {
            kind: kind.into(),
            loader: loader.into(),
            search: search.into(),
            ..Default::default()
        },
    )?
    .hits)
}

fn score(name: &str, hit: &Hit) -> f32 {
    let title = hit.title.to_lowercase();
    let query = name.trim().to_lowercase();
    let slug = hit.slug.to_lowercase();
    if title.is_empty() || query.is_empty() {
        return 0.;
    }
    let score = if title == query {
        0.8
    } else if title.contains(&query) || query.contains(&title) {
        0.6
    } else if !slug.is_empty() && query.contains(&slug) {
        0.5
    } else {
        fn words(s: &str) -> Vec<&str> {
            s.split(|c: char| c.is_whitespace() || matches!(c, '-' | '_'))
                .filter(|s| !s.is_empty())
                .collect()
        }
        let a = words(&query);
        let b = words(&title);
        let common = a
            .iter()
            .filter(|w| {
                w.chars().count() > 2 && b.iter().any(|v| w.contains(*v) || v.contains(**w))
            })
            .count();
        0.4 * common as f32 / a.len().max(b.len()).max(1) as f32
    };
    score + if hit.downloads > 10_000 { 0.1 } else { 0. }
}

fn version_name(version: &Release) -> &str {
    if !version.number.is_empty() {
        &version.number
    } else if !version.name.is_empty() {
        &version.name
    } else {
        &version.id
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::desktop::content) struct Candidate {
    hit: Hit,
    releases: Vec<Release>,
    selected: Option<usize>,
    exact: bool,
    local_version: String,
}

fn suggest(
    web: &Web,
    path: &Path,
    item: &Item,
    loader: &str,
    job: &Job,
) -> Result<Option<Candidate>> {
    let kind = item.location.kind();
    let query = query_name(item);
    let exact = catalog::identify(web, path, kind).ok();
    job.check()?;
    let hits = search(web, kind, loader, &query);
    if let Some(version) = exact {
        let hit = hits
            .unwrap_or_default()
            .into_iter()
            .find(|h| h.project_id == version.project)
            .unwrap_or_else(|| Hit {
                project_id: version.project.clone(),
                title: version.name.clone(),
                ..Default::default()
            });
        return Ok(Some(Candidate {
            hit,
            local_version: version_name(&version).to_owned(),
            releases: vec![version],
            selected: Some(0),
            exact: true,
        }));
    }
    let Some(hit) = hits?
        .into_iter()
        .take(10)
        .map(|hit| (score(&query, &hit), hit))
        .filter(|(s, _)| *s > 0.3)
        .reduce(|a, b| if a.0 >= b.0 { a } else { b })
        .map(|(_, h)| h)
    else {
        return Ok(None);
    };
    job.check()?;
    let mut releases = catalog::versions(web, &hit.project_id, kind, "", loader)?;
    releases.truncate(10);
    let selected = releases.iter().position(|row| {
        !item.version.is_empty() && version_name(row).eq_ignore_ascii_case(&item.version)
    });
    Ok(Some(Candidate {
        hit,
        local_version: item.version.clone(),
        releases,
        exact: selected.is_some(),
        selected,
    }))
}

pub(in crate::desktop::content) enum Answer {
    Confirm(Box<Release>),
    Reject,
}

impl Candidate {
    pub(super) fn show(&mut self, ui: &mut Ui, area: Rect, enabled: bool) -> Option<Answer> {
        let r = area.shrink2(vec2(13., 7.));
        surface(ui, r, 11, BUTTON, Stroke::new(1_f32, BORDER));
        let start = r.left() + 16.;
        let end = r.right() - 14.;
        let y = r.center().y;
        let confirm = at(end - 119., y - 19., 119., 38.);
        let reject = at(confirm.left() - 94., y - 19., 86., 38.);
        let field_width = (r.width() * 0.31).clamp(158., 285.);
        let version = at(reject.left() - 12. - field_width, y - 19., field_width, 38.);
        let left_width = version.left() - start - 12.;
        let name = at(start, y - 25., left_width, 24.);
        let note = at(start, y + 1., left_width, 23.);
        let title = if self.hit.author.is_empty() {
            self.hit.title.clone()
        } else {
            format!("{}  ·  {}", self.hit.title, self.hit.author)
        };
        truncate(ui, name, &title, bold(16.), WHITE, Align::Min);
        ui.interact(
            name,
            ui.next_auto_id().with("suggested-title"),
            egui::Sense::hover(),
        )
        .on_hover_text(&title);
        let (hint, ink) = if self.exact {
            (format!("Found version {}", self.local_version), GOOD)
        } else if self.local_version.is_empty() {
            ("Choose the installed version".to_owned(), DIM)
        } else {
            (format!("Version {} unavailable", self.local_version), WARN)
        };
        truncate(ui, note, &hint, regular(14.), ink, Align::Min);
        ui.interact(
            note,
            ui.next_auto_id().with("match-note"),
            egui::Sense::hover(),
        )
        .on_hover_text(hint);
        let choices = self
            .releases
            .iter()
            .map(|v| {
                let number = version_name(v);
                match v.published.split('T').next().filter(|s| !s.is_empty()) {
                    Some(date) => format!("{number}  ·  {date}"),
                    None => number.to_owned(),
                }
            })
            .collect::<Vec<_>>();
        let shown = self.selected.and_then(|i| choices.get(i)).map_or(
            if choices.is_empty() {
                "No versions"
            } else {
                "Choose version"
            },
            String::as_str,
        );
        if let Some(i) = select_box(
            ui,
            version,
            shown,
            &choices,
            enabled && !choices.is_empty(),
            14.,
        ) {
            self.selected = Some(i);
        }
        if ActionStyle::Secondary.button(ui, reject, None, "Dismiss", enabled, 14.) {
            return Some(Answer::Reject);
        }
        if ActionStyle::Primary.button(
            ui,
            confirm,
            Some(Icon::Check),
            "Use match",
            enabled && self.selected.is_some(),
            14.,
        ) && let Some(release) = self.selected.and_then(|i| self.releases.get(i))
        {
            return Some(Answer::Confirm(Box::new(release.clone())));
        }
        None
    }
}

impl Desktop {
    pub(super) fn suggest_match(&mut self, item: Item) -> Result<()> {
        self.content.import_matches.skip(&item_key(&item));
        let instance = self.selected()?.clone();
        let (_, loader) = self.content.current_target();
        self.run(
            "Matching on Modrinth",
            move |hub, job| {
                let root = instance.root()?;
                let path = Store::new(&root, instance.kind).path(&item)?;
                ensure!(
                    crate::storage::sha256(&path)? == item.sha256,
                    "The installed file changed. Refresh the list."
                );
                let found = suggest(&hub.web, &path, &item, &loader, &job)?;
                Ok((item, found))
            },
            |app, (item, found)| {
                let key = item_key(&item);
                if let Some(choice) = found {
                    app.content.suggestions.insert(key, choice);
                } else {
                    app.content.suggestions.remove(&key);
                    app.notify("No matches");
                }
                app.persist_matches()
            },
        );
        Ok(())
    }
    pub(super) fn resolve_match(&mut self, item: Item, answer: Answer) -> Result<()> {
        let key = item_key(&item);
        self.content.import_matches.skip(&key);
        let Answer::Confirm(release) = answer else {
            self.content.suggestions.remove(&key);
            return self.persist_matches();
        };
        let copies = self.content.related(&item);
        let instance = self.selected()?.clone();
        self.run(
            "Recording match",
            move |_, job| {
                Store::new(&instance.root()?, instance.kind).associate_many(&copies, &release, &job)
            },
            move |app, ()| {
                app.content.suggestions.remove(&key);
                if let Err(e) = app.persist_matches() {
                    app.log(format!("Could not clear the suggestion. {e}"), true);
                }
                app.refresh_content();
                app.notify("Match saved.");
                Ok(())
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_matching_requires_a_plausible_name_or_an_exact_file() {
        let hit = Hit {
            title: "Blue Skies".into(),
            slug: "blue-skies".into(),
            downloads: 17500,
            ..Default::default()
        };
        assert!(score("Sky Frame", &hit) <= 0.3);
        assert!(score("blue-skies-1.2", &hit) > 0.3);
        assert!(score("Blue Skies", &hit) > score("Blue Skies Plus", &hit));
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;
    #[test]
    fn new_search_cancels_its_predecessor_and_never_reads_a_stale_answer() {
        let first = Job::default();
        let (old, rx) = mpsc::channel();
        let mut active = Some(Lookup {
            job: first.clone(),
            rx,
        });
        assert!(Lookup::<u32>::poll(&mut active).is_none());
        let (new, rx) = mpsc::channel();
        active = Some(Lookup {
            job: Job::default(),
            rx,
        });
        assert!(old.send(Ok(4)).is_err());
        assert!(first.check().is_err());
        new.send(Ok(12)).unwrap();
        assert_eq!(Lookup::poll(&mut active).unwrap().unwrap(), 12);
        assert!(active.is_none());
    }

    #[test]
    fn pending_matches_survive_reload_and_expire_on_rejection_or_a_changed_file() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let server = base.dir("server")?;
        let profile = base.dir("profile")?;
        let mut app = Desktop::open(profile.path(), &Context::default())?;
        app.register(Instance::new(Kind::Server, "Test", server.path())?)?;
        app.fixture_mods("auto-match")?;
        let item = app
            .content
            .data
            .items
            .iter()
            .find(|v| v.file == "fixture.jar")
            .unwrap()
            .clone();
        let key = item_key(&item);
        let server_id = app.id();
        app.persist_matches()?;
        let reload = |id: &str, items: &[Item]| read_pending(&profile, id, Location::Mods, items);
        assert!(reload(&server_id, std::slice::from_ref(&item))?.contains_key(&key));
        assert!(reload("other", std::slice::from_ref(&item))?.is_empty());
        let mut changed = item.clone();
        changed.sha256 = "9".repeat(64);
        assert!(reload(&server_id, &[changed])?.is_empty());
        app.resolve_match(item.clone(), Answer::Reject)?;
        assert!(reload(&server_id, &[item])?.is_empty());
        Ok(())
    }
}
