//! A replacement needs an unambiguous catalog match on this side. For an
//! enabled library the plan must also contain an exact, required version.
use super::*;

impl Proposal {
    // A bulk review can stage a selected project as a dependency of an
    // earlier row. Validate the previous copy in either role, on every side.
    pub(crate) fn covers_update(&self, item: &Item, request: &Request) -> bool {
        !request.target.is_empty()
            && request.target.iter().all(|&location| {
                self.groups
                    .iter()
                    .filter(|g| g.location == location)
                    .any(|g| {
                        let Some(index) = g.files.iter().position(|file| {
                            file.id == request.release.id && file.project == request.release.project
                        }) else {
                            return false;
                        };
                        let old = if index == 0 {
                            g.replace.as_ref()
                        } else {
                            self.dependency_replacement(location, &request.release.project)
                        };
                        old.is_some_and(|prior| {
                            rows::same(prior, item)
                                && !prior.managed
                                && prior.project_id == item.project_id
                                && prior.version_id == item.version_id
                        })
                    })
            })
    }

    pub(crate) fn dependency_replacement(
        &self,
        location: Location,
        project: &str,
    ) -> Option<&Item> {
        self.dependency_replacements
            .iter()
            .find(|m| m.location == location && m.project_id == project)
    }

    pub(super) fn include_replacement(&mut self, item: Item) {
        if self
            .dependency_replacement(item.location, &item.project_id)
            .is_none()
        {
            self.dependency_replacements.push(item);
        }
    }

    pub(super) fn review_group(&mut self, group: Group, items: &[Item]) {
        for (index, file) in group.files.iter().enumerate() {
            let mut existing = items.iter().filter(|item| {
                item.location == group.location
                    && (item.file.eq_ignore_ascii_case(&file.file)
                        || item.project_id == file.project)
            });
            let Some(old) = existing.next() else { continue };
            if let Some(other) = existing.next() {
                self.conflicts.push(format!(
                    "{} and {} both match {} in {}. Keep one copy or correct the match in Content.",
                    old.file,
                    other.file,
                    file.name,
                    group.location.title()
                ));
                continue;
            }
            let exact = !file.project.is_empty() && old.project_id == file.project && !old.managed;
            if exact && index == 0 && group.replace.is_some() {
                continue;
            }
            if exact && index > 0 && file.kind == "mod" {
                let pinned = !old.version_id.is_empty()
                    && old.version_id != file.id
                    && group.files.iter().any(|parent| {
                        parent.project != file.project
                            && parent.dependencies.iter().any(|dep| dep.requires(file))
                    });
                if !old.enabled || pinned {
                    self.include_replacement(old.clone());
                    continue;
                }
            }
            let reason = if old.managed {
                "is managed by the host. Ask the host to update it."
            } else {
                "is already installed. Check its Modrinth match in Content."
            };
            self.conflicts.push(format!(
                "{} in {} {reason}",
                old.file,
                group.location.title()
            ));
        }
        self.groups.push(group);
    }
}

impl Store<'_> {
    // The byte and ownership checks run in add(). Also recheck the match:
    // a user can reassign a project without changing the JAR.
    pub(super) fn confirm_replacement(&self, item: &Item) -> Result<()> {
        let meta: Value = read_or_default(
            &self
                .root
                .child(&self.manifest(item.location, &item.file)?)?,
        )?;
        ensure!(
            !item.managed
                && !item.project_id.is_empty()
                && meta["projectId"] == item.project_id
                && meta["versionId"].as_str().unwrap_or_default() == item.version_id
                && meta["sha256"]
                    .as_str()
                    .is_none_or(|d| d.is_empty() || d.eq_ignore_ascii_case(&item.sha256)),
            "{} changed. Review the update again.",
            item.file
        );
        Ok(())
    }
}
