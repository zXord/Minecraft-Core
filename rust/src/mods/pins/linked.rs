//! Compare the already-fetched, game/loader-filtered histories of parents
//! sharing an exact requirement. The review still resolves and validates every
//! file against a fresh inventory before anything can be installed.
use super::*;

const MAX_CANDIDATES: usize = 32;
const MAX_PARENTS: usize = 64;
const SEARCH_BUDGET: usize = 8192;

#[derive(Default)]
pub(super) struct Choices(BTreeMap<String, Parent>);

struct Parent {
    sides: Vec<Location>,
    upgrades: Vec<Release>,
    current: Option<Release>,
}

fn has_rules(v: &Release) -> bool {
    v.dependencies.iter().any(|d| {
        d.dependency_type == "required" && d.pin().is_some() || d.dependency_type == "incompatible"
    })
}

impl Choices {
    pub(super) fn watch(
        &mut self,
        item: &Item,
        history: &[Release],
        current: Option<&Release>,
        updating: bool,
        ignored: &BTreeMap<String, Value>,
    ) {
        if !item.enabled
            || !matches!(item.location, Location::Mods | Location::Shared)
            || !(current.is_some_and(has_rules)
                || updating && history.first().is_some_and(has_rules))
        {
            return;
        }
        let key = rows::key(item);
        let parent = self.0.entry(key).or_insert_with(|| {
            // A history without the installed release gives no safe lower
            // bound for falling back through older candidates.
            let limit = if !updating {
                0
            } else if current.is_none() {
                1
            } else {
                MAX_CANDIDATES
            };
            let upgrades = history
                .iter()
                .take_while(|v| current.is_none_or(|old| old.id != v.id))
                .filter(|v| {
                    v.project == item.project_id
                        && !ignored_update(ignored, &item.file, &v.id, &v.number)
                        && current.is_none_or(|old| {
                            old.published.is_empty()
                                || v.published.is_empty()
                                || v.published > old.published
                        })
                        && (v.channel == "release"
                            || v.channel == history[0].channel
                            || current.is_some_and(|old| v.channel == old.channel))
                })
                .take(limit)
                .cloned()
                .collect();
            Parent {
                sides: vec![],
                upgrades,
                current: current.cloned(),
            }
        });
        parent.sides.push(item.location);
    }

    pub(super) fn select(
        self,
        versions: &HashMap<String, HashSet<String>>,
        job: &Job,
    ) -> Result<HashMap<String, Option<Release>>> {
        let mut changes = HashMap::new();
        if self.0.len() < 2 {
            return Ok(changes);
        }
        let mut owners = HashMap::new();
        for (id, history) in versions {
            for version in history {
                owners.insert(version.as_str(), id.as_str());
            }
        }
        let mut participants = HashMap::<Key, Vec<usize>>::new();
        let parents = self
            .0
            .iter()
            .enumerate()
            .map(|(index, (name, p))| {
                let mut keys = HashSet::new();
                let choices = p
                    .upgrades
                    .iter()
                    .chain(p.current.iter())
                    .map(|v| {
                        let mut rules = Vec::new();
                        for d in &v.dependencies {
                            let blocked = d.dependency_type == "incompatible";
                            if !blocked && (d.dependency_type != "required" || d.pin().is_none()) {
                                continue;
                            }
                            let Some(project) = d
                                .project_id
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .or_else(|| d.pin().and_then(|v| owners.get(v).copied()))
                            else {
                                continue;
                            };
                            for side in &p.sides {
                                let key = (*side, project);
                                if keys.insert(key) {
                                    participants.entry(key).or_default().push(index);
                                }
                                rules.push(Rule {
                                    key,
                                    version: d.pin(),
                                    blocked,
                                });
                            }
                        }
                        Candidate {
                            release: v,
                            rules,
                            keep: p.current.as_ref().is_some_and(|c| c.id == v.id),
                        }
                    })
                    .collect::<Vec<_>>();
                (name, keys, choices)
            })
            .collect::<Vec<_>>();

        // Only search within a connected set of affected parents. Distinct
        // libraries and distinct sides never constrain one another.
        let mut visited = HashSet::new();
        for start in 0..parents.len() {
            if !visited.insert(start) {
                continue;
            }
            job.check()?;
            let mut group = vec![start];
            let mut i = 0;
            while i < group.len() {
                for key in &parents[group[i]].1 {
                    for other in participants.remove(key).unwrap_or_default() {
                        if visited.insert(other) {
                            group.push(other);
                        }
                    }
                }
                i += 1;
            }
            if !(2..=MAX_PARENTS).contains(&group.len()) {
                continue;
            }
            group.sort_by_key(|&i| (parents[i].2.len(), i));
            let menus = group
                .iter()
                .map(|&i| parents[i].2.as_slice())
                .collect::<Vec<_>>();
            let mut picked = vec![];
            // Prefer moving everyone forward. If impossible, try keeping
            // existing versions. Never install an older parent or force a
            // choice when the search budget is exhausted.
            if search(&menus, &mut picked, false, &mut { SEARCH_BUDGET })
                || search(&menus, &mut picked, true, &mut { SEARCH_BUDGET })
            {
                for (index, choice) in group.into_iter().zip(picked) {
                    let (key, _, _) = &parents[index];
                    changes.insert(
                        (*key).clone(),
                        (!choice.keep).then(|| choice.release.clone()),
                    );
                }
            }
        }
        Ok(changes)
    }
}

type Key<'a> = (Location, &'a str);
struct Rule<'a> {
    key: Key<'a>,
    version: Option<&'a str>,
    blocked: bool,
}

impl Rule<'_> {
    fn conflicts(&self, other: &Self) -> bool {
        self.key == other.key
            && match (self.blocked, other.blocked) {
                (false, false) => self.version != other.version,
                (true, true) => false,
                _ => {
                    self.version.is_none()
                        || other.version.is_none()
                        || self.version == other.version
                }
            }
    }
}

struct Candidate<'a> {
    release: &'a Release,
    rules: Vec<Rule<'a>>,
    keep: bool,
}

fn search<'a>(
    menus: &[&'a [Candidate<'a>]],
    picked: &mut Vec<&'a Candidate<'a>>,
    allow_keep: bool,
    budget: &mut usize,
) -> bool {
    let Some((menu, remaining)) = menus.split_first() else {
        return true;
    };
    for choice in *menu {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        if choice.keep && !allow_keep && menu.len() > 1 {
            continue;
        }
        if picked.iter().any(|p| {
            p.rules
                .iter()
                .any(|a| choice.rules.iter().any(|b| a.conflicts(b)))
        }) {
            continue;
        }
        picked.push(choice);
        if search(remaining, picked, allow_keep, budget) {
            return true;
        }
        picked.pop();
    }
    false
}
