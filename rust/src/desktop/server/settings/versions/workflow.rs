use super::*;
use crate::mods::transition::{Effect, Transition};
use std::sync::Arc;

pub(super) const CHECK: &str = "Checking mod compatibility";
pub(super) const UPDATE: &str = "Updating server version";

pub(super) struct Review {
    from: Option<String>,
    pub runtime: Runtime,
    pub changes: results::Compatibility,
    pub plan: Arc<Transition>,
}
impl Review {
    pub fn new(runtime: Runtime, plan: Transition, from: Option<String>) -> Self {
        Self {
            from,
            runtime,
            changes: results::Compatibility::new(plan.changes()),
            plan: Arc::new(plan),
        }
    }
}

// Imported server folders can already have a JAR before Core saves its
// version in settings. Use the same source on review and on confirmation.
fn installed_version(root: &Root, server: &Server) -> Result<Option<String>> {
    match &server.version {
        Some(id) => Ok(Some(id.clone())),
        None => install::server_version(root),
    }
}

impl Desktop {
    pub(in crate::desktop) fn version_task(&self) -> Option<bool> {
        if self.page != Page::Settings {
            return None;
        }
        match self.task.as_ref()?.label.as_str() {
            UPDATE => Some(true),
            CHECK => Some(false),
            _ => None,
        }
    }

    pub(in crate::desktop) fn version_failed(&mut self, updating: bool, error: &anyhow::Error) {
        let text = crate::diagnostics::scrub(&format!("{error:#}"));
        self.server.versions.reset_report();
        if updating {
            self.server.versions.failure = Some(text.clone());
        } else {
            self.server.versions.check_error = Some(text.clone());
        }
        self.log(text, true);
    }

    pub(in crate::desktop::server) fn repair_server(&mut self, rt: Runtime) {
        let id = self.id();
        let body = format!(
            "Back up this server and install Minecraft {} with {} {}?",
            rt.minecraft_version, rt.loader_family, rt.loader_version
        );
        self.confirm(
            crate::desktop::Confirmation::Standard,
            "Repair server",
            body,
            "Continue",
            move |app| {
                ensure!(
                    app.id() == id && !app.hub.active(&id),
                    "Review this stopped server again"
                );
                app.run(
                    "Preparing server runtime",
                    move |hub, job| {
                        let root = hub.server(&id)?;
                        ensure!(!hub.active(&id), "Stop this server first");
                        install::change_server_version(
                            &root,
                            &hub.web,
                            &Server::load(&root)?,
                            &rt,
                            None,
                            &job,
                        )
                    },
                    |app, _| {
                        app.refresh();
                        app.notify("Server runtime installed.");
                        Ok(())
                    },
                );
                Ok(())
            },
        );
    }
    pub(super) fn check_version(&mut self) -> Result<()> {
        let rt = self.setup.runtime()?;
        let id = self.id();
        self.server.versions.reset_report();
        self.run(
            CHECK,
            move |hub, job| {
                let root = hub.server(&id)?;
                // Compatibility is read-only. The update itself requires a
                // stopped server and verifies the reviewed snapshot again.
                let from = installed_version(&root, &Server::load(&root)?)?;
                let review = Transition::review(&root, &rt, &hub.web, &job)?;
                Ok((rt, review, from))
            },
            |app, (rt, review, from)| {
                ensure!(
                    app.page == Page::Settings && app.setup.runtime()? == rt,
                    "Check compatibility for the selected version"
                );
                let mut result = Review::new(rt, review, from);
                result.changes.watched = mods::watches(&app.root()?)?;
                app.server.versions.plan = Some(result);
                Ok(())
            },
        );
        Ok(())
    }
    pub(super) fn confirm_version(&mut self) -> Result<()> {
        let id = self.id();
        let review = self
            .server
            .versions
            .plan
            .as_ref()
            .context("Check compatibility first")?;
        let rt = review.runtime.clone();
        let loader = if rt.loader_family == "vanilla" {
            "Vanilla".to_owned()
        } else {
            format!("{} {}", loader_title(&rt.loader_family), rt.loader_version)
        };
        let major = rt.java_major;
        let installed = self
            .server
            .java
            .as_ref()
            .is_some_and(|(v, path)| *v == major && path.is_some());
        // The picker is in Mojang's newest-first order. Comparing version
        // strings would put 1.9 after 1.10 and misorder non-semver releases.
        let before_version = review.from.clone();
        let rank = |mc: &str| self.setup.releases.iter().position(|v| v == mc);
        let downgrade = before_version
            .as_deref()
            .and_then(rank)
            .zip(rank(&rt.minecraft_version))
            .is_some_and(|(before, after)| after > before);
        let mut message = format!("Switch to Minecraft {} · {loader}?", rt.minecraft_version);
        if downgrade {
            message.push_str(" Opening a newer world in an older version can damage it. Core will create a full restore point first.");
        }
        if !installed {
            message.push_str(&format!(
                " Core will install Java {major} and may remove unused Java versions it installed."
            ));
        }
        if review.changes.has(Effect::Disable) {
            message.push_str(" Incompatible mods will be disabled.");
        }
        if review.changes.has(Effect::Manual) {
            message.push_str(" Manually installed mods need a separate compatibility check.");
        }
        let plan = Arc::clone(&review.plan);
        let apply = move |app: &mut Desktop, create: bool| -> Result<()> {
            ensure!(
                app.id() == id
                    && app.page == Page::Settings
                    && !app.hub.active(&id)
                    && app.setup.runtime()? == rt
                    && app
                        .server
                        .versions
                        .plan
                        .as_ref()
                        .is_some_and(|p| Arc::ptr_eq(&p.plan, &plan)),
                "Review this stopped server again"
            );
            app.run(
                UPDATE,
                move |hub, job| {
                    ensure!(!hub.active(&id), "Stop this server first");
                    let root = hub.server(&id)?;
                    let before = Server::load(&root)?;
                    ensure!(
                        installed_version(&root, &before)? == before_version,
                        "The server version changed. Check compatibility again."
                    );
                    let next = install::update_reviewed_server(
                        &root, &hub.web, &before, &rt, &plan, create, &job,
                    )?;
                    Ok((before, next, rt))
                },
                |app, (before, next, rt)| {
                    let review = app
                        .server
                        .versions
                        .plan
                        .take()
                        .context("Missing version review")?;
                    let summary =
                        receipt::Completion::new(&before, &next, review.changes.into_rows());
                    app.refresh();
                    app.setup.use_runtime(&rt);
                    app.server.versions.receipt = Some(summary);
                    Ok(())
                },
            );
            Ok(())
        };
        if downgrade {
            self.confirm(
                crate::desktop::Confirmation::Protected,
                "Downgrade server?",
                message,
                "Downgrade",
                move |app| apply(app, true),
            );
        } else {
            self.confirm_with_option(
                "Update server",
                message,
                "Update",
                "Create restore point before updating",
                apply,
            );
        }
        Ok(())
    }
}
