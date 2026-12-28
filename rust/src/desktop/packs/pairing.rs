use super::*;
mod view;

const INSPECTION: &str = "Pack inspection";
const ACCEPTANCE: &str = "Pairing acceptance";
use std::sync::mpsc::{self, Receiver, TryRecvError};

struct Candidate {
    id: String,
    file: String,
    size: u64,
    matches_server: bool,
}
type Listing = Result<Vec<Candidate>>;

fn suggested_client(items: &[Candidate]) -> Option<String> {
    if let [only] = items {
        return Some(only.id.clone());
    }
    if let Some(matched) = items.iter().find(|item| item.matches_server) {
        return Some(matched.id.clone());
    }
    // The native importer understands Modrinth manifests. Prefer a single
    // unambiguous one over inspecting arbitrary ZIPs. This fallback is a
    // selection hint only and never authorizes an automatic transfer.
    let mut manifests = items.iter().filter(|item| {
        let file = item.file.to_ascii_lowercase();
        file.ends_with(".mrpack")
            && !file
                .split(|c: char| !c.is_alphanumeric())
                .any(|part| part.starts_with("server"))
    });
    let first = manifests.next()?;
    manifests.next().is_none().then(|| first.id.clone())
}

fn automatic_candidate(items: &[Candidate]) -> Option<&Candidate> {
    // Require positive evidence of a match to this exact server release.
    // Leave unknown sizes and unusually large downloads to the host.
    let mut matches = items.iter().filter(|asset| asset.matches_server);
    let asset = matches.next()?;
    (matches.next().is_none() && (1..=1024 * 1024 * 1024).contains(&asset.size)).then_some(asset)
}

#[derive(Default)]
pub(super) struct Pairing {
    candidates: Option<Listing>,
    loading: Option<(Job, Receiver<Listing>)>,
    choice: Option<String>,
    inspected: Option<companion::Inspection>,
    error: Option<String>,
}
impl Pairing {
    pub(super) fn failed(&mut self, error: &anyhow::Error) {
        self.error = Some(crate::diagnostics::scrub(&format!("{error:#}")));
    }
}
impl Drop for Pairing {
    fn drop(&mut self) {
        if let Some((job, _)) = self.loading.take() {
            job.cancel();
        }
    }
}

// A single MRPACK can support both sides. The client-side inspection
// validates the archive's actual format and declared runtime.
fn github_candidates(release: Release, host_ids: &[String]) -> Vec<Candidate> {
    let matched = release.matching_client(host_ids);
    release
        .assets
        .into_iter()
        .filter(|asset| asset.client_candidate())
        .map(|asset| Candidate {
            matches_server: matched.as_ref() == Some(&asset.id),
            id: asset.id,
            file: asset.file,
            size: asset.artifact.size.unwrap_or_default(),
        })
        .collect()
}
fn candidates(source: Source, hub: Hub) -> Listing {
    let mut result = Vec::new();
    match &source.identity {
        Identity::Github {
            selected_asset_ids, ..
        } => {
            return Ok(github_candidates(
                source.github_release(&hub.web)?,
                selected_asset_ids,
            ));
        }
        Identity::Modrinth {
            version_id,
            project_id,
            ..
        } => {
            let release = crate::catalog::by_id(&hub.web, version_id, "modpack")?;
            ensure!(
                release.project == *project_id,
                "The project identity changed"
            );
            if release.file.to_ascii_lowercase().ends_with(".mrpack") {
                result.push(Candidate {
                    matches_server: true,
                    id: version_id.clone(),
                    file: release.file,
                    size: release.artifact.size.unwrap_or_default(),
                });
            }
        }
        Identity::Local { .. } => {}
    }
    Ok(result)
}

impl Desktop {
    pub(in crate::desktop) fn inspecting_companion(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|task| task.label == INSPECTION)
    }
    pub(in crate::desktop) fn pairing_operation(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|task| matches!(task.label.as_str(), INSPECTION | ACCEPTANCE))
    }
    pub(in crate::desktop) fn pairing_failure(&mut self, error: &anyhow::Error) {
        self.pack.pairing.failed(error);
        self.log(crate::diagnostics::scrub(&format!("{error:#}")), true);
    }
    fn load_candidates(&mut self, source: Source, snapshot: Descriptor) {
        let job = Job::default();
        let (tx, rx) = mpsc::channel();
        let ctx = self.repaint.clone();
        let hub = self.hub.for_job(&job);
        self.pack.pairing = Pairing::default();
        let id = self.id();
        self.pack.pairing.loading = Some((job.clone(), rx));
        std::thread::spawn(move || {
            // Listing and inspecting don't authorize pairing. Verify the
            // installed bytes under the write lock at acceptance.
            let check = hub
                .reviewed_server_pack(&id, &snapshot.server_fingerprint)
                .map(|_| ());
            let result = check
                .and_then(|()| job.check())
                .and_then(|()| candidates(source, hub));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
    fn inspect_pair(&mut self) -> Result<()> {
        let installed = self.pack.current()?;
        let source = self.pack.source()?;
        let client = source.companion(self.pack.pairing.choice.as_deref())?;
        let id = self.id();
        self.pack.pairing.inspected = None;
        self.pack.pairing.error = None;
        self.run(
            INSPECTION,
            move |hub, job| {
                let current = hub.reviewed_server_pack(&id, &installed.fingerprint()?)?;
                job.check()?;
                Descriptor::inspect_for(&current, client, &hub.web, &job)
            },
            |app, review| {
                app.pack.pairing.inspected = Some(review);
                Ok(())
            },
        );
        Ok(())
    }
    fn confirm_pair(&mut self) -> Result<()> {
        let review = self
            .pack
            .pairing
            .inspected
            .as_ref()
            .context("Select a client pack first")?;
        if review.mods.different.is_empty() {
            return self.accept_pair();
        }
        let samples = review
            .mods
            .different
            .iter()
            .take(3)
            .map(|path| crate::diagnostics::scrub(path.strip_prefix("mods/").unwrap_or(path)))
            .map(|name| name.chars().take(55).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        self.confirm(Confirmation::Standard, "Pair despite mod differences?",
            format!("Players may be unable to join. Only continue if you expect these differences.\n\n{samples}"),
            "Pair anyway", Self::accept_pair);
        Ok(())
    }
    fn accept_pair(&mut self) -> Result<()> {
        let review = self
            .pack
            .pairing
            .inspected
            .as_ref()
            .context("Inspect the client archive before pairing")?;
        let descriptor = review.descriptor.clone();
        let files = review.mods.client_files.clone();
        let id = self.id();
        self.pack.pairing.error = None;
        self.run(
            ACCEPTANCE,
            move |hub, job| {
                hub.pair_client_pack(&id, &descriptor, &job)?;
                // Advisory only. A missing or full cache must never invalidate a pairing.
                let _ = coverage::remember(&hub.profile, &id, &descriptor, files);
                Ok(descriptor)
            },
            |app, descriptor| {
                app.finish_pairing(descriptor);
                Ok(())
            },
        );
        Ok(())
    }
    fn finish_pairing(&mut self, descriptor: Descriptor) {
        self.pack.paired = Some(descriptor);
        self.pack.pairing = Pairing::default();
    }
    /// Invites only need the current descriptor. Avoid reading the backup
    /// catalogue or rebuilding a pack editor just to share a server.
    pub(in crate::desktop) fn load_invite_pack(&mut self) {
        self.pack.pairing = Pairing::default();
        self.pack.current = None;
        self.pack.paired = None;
        if !self.server.managed {
            return;
        }
        let id = self.id();
        self.run(
            "Checking client pack",
            move |hub, job| {
                let root = hub.server(&id)?;
                transaction::ensure_ready(&root)?;
                let pack =
                    state::read(&root, Kind::Server)?.context("The server pack was removed.")?;
                job.check()?;
                let descriptor = pack.advertised(&hub.profile, &id)?;
                Ok((pack, descriptor))
            },
            |app, (pack, descriptor)| {
                app.pack.current = Some(Arc::new(pack));
                app.pack.paired = Some(descriptor);
                Ok(())
            },
        );
    }

    pub(in crate::desktop) fn has_invite_pack(&self) -> bool {
        self.server.managed && self.pack.paired.is_some()
    }
    /// Only remote, unpaired packs have a download to select before sharing.
    pub(in crate::desktop) fn needs_invite_pairing(&self) -> bool {
        self.server.managed
            && self
                .pack
                .paired
                .as_ref()
                .is_some_and(|snapshot| snapshot.status != "ready")
            && self
                .pack
                .current
                .as_ref()
                .and_then(|pack| pack.source.as_ref())
                .is_some_and(|source| !matches!(source.identity, Identity::Local { .. }))
    }
    pub(in crate::desktop) fn pairing_ui(&mut self, ui: &mut Ui) -> Result<()> {
        let source = self.pack.source()?;
        let local = matches!(source.identity, Identity::Local { .. });
        if !local
            && self.worker.is_some()
            && self.pack.pairing.candidates.is_none()
            && self.pack.pairing.loading.is_none()
            && let Some(descriptor) = &self.pack.paired
            && descriptor.status != "ready"
        {
            self.load_candidates(source.clone(), descriptor.clone());
        }
        let inviting = self.page == Page::Dashboard
            && self.host_tools
            && self.server.tools_tab == 1
            && self.needs_invite_pairing()
            && !self.busy();
        let mut prepare = None;
        let pair = &mut self.pack.pairing;
        if let Some((_, rx)) = &pair.loading {
            let result = match rx.try_recv() {
                Ok(list) => Some(list),
                Err(TryRecvError::Empty) => None,
                Err(_) => Some(Err(anyhow::anyhow!("Could not list client archives"))),
            };
            if let Some(list) = result {
                if let Ok(items) = &list {
                    pair.choice = suggested_client(items);
                    if inviting {
                        prepare = automatic_candidate(items).map(|a| a.id.clone());
                    }
                }
                pair.candidates = Some(list);
                pair.loading = None;
            }
        }
        if let Some(asset) = prepare
            && let Some(descriptor) = &self.pack.paired
            && self.prepared_invites.insert((
                self.id(),
                descriptor.server_fingerprint.clone(),
                asset,
            ))
            && let Err(error) = self.inspect_pair()
        {
            self.pairing_failure(&error);
        }
        let enabled = !self.busy();
        let inspection = self.task.as_ref().filter(|task| task.label == INSPECTION);
        let pair = &mut self.pack.pairing;
        match pair.show(ui, self.pack.paired.as_ref(), inspection, &source, enabled) {
            Some(view::Action::Inspect) => self.inspect_pair()?,
            Some(view::Action::Accept) => self.confirm_pair()?,
            Some(view::Action::Another) => {
                let pairing = &mut self.pack.pairing;
                pairing.inspected = None;
                pairing.error = None;
                if let Some(Ok(items)) = &pairing.candidates {
                    pairing.choice = items
                        .iter()
                        .find(|i| i.matches_server && Some(&i.id) != pairing.choice.as_ref())
                        .map(|i| i.id.clone());
                }
            }
            Some(view::Action::Cancel) => self.pack.pairing = Pairing::default(),
            Some(view::Action::Refresh) => {
                self.refresh_pack();
                if !local && let Some(snapshot) = self.pack.paired.clone() {
                    self.load_candidates(self.pack.source()?, snapshot);
                }
            }
            None => {}
        }
        Ok(())
    }
}

#[cfg(test)]
impl Desktop {
    pub(in crate::desktop) fn fixture_companion(&mut self, name: &str) -> Result<()> {
        self.fixture_lifecycle("pack-managed")?;
        let installed = self.pack.current()?;
        let source = self.pack.source()?;
        let mut descriptor =
            Descriptor::unpaired(&source, &installed.runtime, &installed.optional)?;
        self.pack.paired = Some(descriptor.clone());
        let pair = &mut self.pack.pairing;
        pair.candidates = Some(Ok(if name == "companion-empty" {
            vec![]
        } else {
            vec![
                Candidate {
                    id: "22".into(),
                    file: "Test Pack - Client.mrpack".into(),
                    matches_server: false,
                    size: 2_101_003,
                },
                Candidate {
                    id: "23".into(),
                    file: "Test Pack - MultiMC.zip".into(),
                    matches_server: name == "companion-different",
                    size: 4_012_003,
                },
            ]
        }));
        if matches!(name, "invite-auto" | "invite-uncertain" | "invite-large") {
            let mut list = pair.candidates.take().unwrap().unwrap();
            list[0].matches_server = name != "invite-uncertain";
            if name == "invite-large" {
                list[0].size = 2_000_000_000;
            }
            let (tx, rx) = mpsc::channel();
            assert!(tx.send(Ok(list)).is_ok());
            pair.loading = Some((Job::default(), rx));
            return Ok(());
        }
        if matches!(name, "companion-list" | "companion-empty") {
            return Ok(());
        }
        pair.choice = Some("22".into());
        if name == "companion-inspect" {
            self.task = Some(Task {
                label: "Pack inspection".into(),
                job: Job::observed(),
                started: Instant::now(),
            });
        }
        if matches!(
            name,
            "companion-review" | "companion-different" | "companion-paired"
        ) {
            descriptor.runtime = Some(installed.runtime.clone());
            descriptor.artifact_sha256 = Some("c".repeat(64));
            descriptor.source = Some(source.companion(pair.choice.as_deref())?);
            descriptor.status = "ready".into();
            descriptor.validate()?;
            if name != "companion-paired" {
                let mut mods = crate::packs::input::ModComparison::default();
                if name == "companion-different" {
                    mods.different = vec!["mods/example-1.0.jar".into(), "mods/other-1.jar".into()];
                } else {
                    mods.identical = 17;
                }
                pair.inspected = Some(companion::Inspection {
                    descriptor,
                    title: "Test Pack - Client".into(),
                    extra_bytes: 1_281_313,
                    mods,
                });
            } else {
                self.finish_pairing(descriptor);
            }
        }
        Ok(())
    }
}

#[test]
fn cancelled_companion_inspection_rejects_a_completed_result() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    Server::default().save(&game)?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "Server", game.path())?))?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    app.fixture_companion("companion-review")?;
    let review = app.pack.pairing.inspected.take().unwrap();
    app.fixture_companion("companion-inspect")?;
    app.sender
        .send(Event::Completed(
            app.epoch,
            app.task.as_ref().unwrap().job.clone(),
            Ok(Box::new(move |app| {
                app.pack.pairing.inspected = Some(review);
                Ok(Default::default())
            })),
        ))
        .unwrap();
    assert!(app.task.as_ref().unwrap().job.request_cancel());
    app.dispatch();
    assert!(!app.busy());
    assert!(app.pack.pairing.inspected.is_none());
    assert_eq!(app.pack.paired.as_ref().unwrap().status, "unpaired");
    assert!(app.accept_pair().is_err());
    Ok(())
}

#[test]
fn github_companions_include_dual_purpose_archives_but_exclude_server_only_formats() -> Result<()> {
    let repo = remote::Repository {
        id: "1".into(),
        owner: "sample".into(),
        repo: "example".into(),
    };
    let files = [
        "Both.mrpack",
        "Test-Client.ZIP",
        "Server.part1.rar",
        "readme.txt",
        "Unpublished.zip",
        "Pack-Server.zip",
        "Pack-Server.mrpack",
        "Neutral.zip",
        "Pack-CurseForge.zip",
    ];
    let assets=files.into_iter().enumerate().map(|(i,file)|serde_json::json!({
        "id":1234+i,"name":file,"state":if i==4{"open"}else{"uploaded"},"size":125,
        "updated_at":"2026-12-18T12:30:00Z",
        "browser_download_url":format!("https://github.com/sample/example/releases/download/1.0.0/{file}")
    })).collect::<Vec<_>>();
    let release = Release::parse(
        &repo,
        &serde_json::json!({
            "id":12,"tag_name":"1.0.0","name":"Test Pack","published_at":"2026-12-18T12:30:00Z",
            "draft":false,"prerelease":false,"assets":assets
        }),
    )?;
    let candidates = github_candidates(release, &[]);
    assert_eq!(
        candidates
            .iter()
            .map(|v| v.file.as_str())
            .collect::<Vec<_>>(),
        [
            "Both.mrpack",
            "Test-Client.ZIP",
            "Pack-Server.mrpack",
            "Neutral.zip"
        ]
    );
    assert_eq!(candidates[0].id, "1234");
    Ok(())
}
#[test]
fn missing_host_after_inspection_cannot_save_the_pairing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::open(dir.path())?;
    let profile = root.dir("profile")?;
    let game = root.dir("game")?;
    Server::default().save(&game)?;
    Profile::open(profile.path())?
        .edit(|data| data.register(Instance::new(Kind::Server, "Server", game.path())?))?;
    let mut app = Desktop::open(profile.path(), &Context::default())?;
    app.fixture_companion("companion-review")?;
    let id = app.id();
    let fingerprint = app.pack.paired.as_ref().unwrap().server_fingerprint.clone();
    app.accept_pair()?;
    let start = Instant::now();
    while app.busy() && start.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(5));
        app.dispatch();
    }
    assert!(!app.busy());
    assert!(
        app.pack
            .pairing
            .error
            .as_deref()
            .is_some_and(|e| e.contains("removed"))
    );
    assert!(companion::lookup(&profile, &id, &fingerprint)?.is_none());
    assert_eq!(app.pack.paired.as_ref().unwrap().status, "unpaired");
    Ok(())
}

#[test]
fn client_suggestions_leave_ambiguous_builds_for_the_host() {
    let pick = |files: &[&str]| {
        let items = files
            .iter()
            .map(|s| Candidate {
                id: s.to_string(),
                file: s.to_string(),
                matches_server: false,
                size: 0,
            })
            .collect::<Vec<_>>();
        suggested_client(&items)
    };
    assert_eq!(pick(&["One.zip", "Two.zip"]), None);
    assert_eq!(pick(&["One.mrpack", "Two.MRPACK"]), None);
    assert_eq!(pick(&["My-Server.mrpack", "My-MultiMC.zip"]), None);
    assert_eq!(
        pick(&["Other.zip", "Bundle.mrpack", "MultiMC.zip"]).as_deref(),
        Some("Bundle.mrpack")
    );
    assert_eq!(pick(&["Only.zip"]).as_deref(), Some("Only.zip"));
}
