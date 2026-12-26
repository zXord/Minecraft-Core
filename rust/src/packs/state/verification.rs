use super::{Installed, Owned, read};
use crate::{
    archive::copy_bounded,
    client, install,
    job::Job,
    profile::Kind,
    storage::{Root, optional_meta},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::fs::File;

#[derive(Clone, Debug, Default)]
pub struct Verification {
    pub modified: Vec<String>,
    /// Subset of the raw differences caused by editable settings or a
    /// verifiable config migration. Never used for update or deletion policy.
    pub settings: std::collections::BTreeSet<String>,
    pub absent: Vec<String>,
    pub preserved: Vec<String>,
    pub checked: usize,
    pub runtime_error: Option<String>,
    pub revision: u64,
    pub verified_at: DateTime<Utc>,
}

impl Verification {
    pub fn requires_repair(&self) -> bool {
        self.problems().next().is_some()
    }

    fn problems(&self) -> impl Iterator<Item = (&String, bool)> {
        self.absent
            .iter()
            .map(|p| (p, true))
            .chain(self.modified.iter().map(|p| (p, false)))
            .filter(|(path, _)| !self.settings.contains(*path))
    }
}

pub(crate) struct ClientProblem {
    pub path: String,
    pub missing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Missing,
    Modified,
    LocalSetting,
    Migrated,
    Matched,
    Preserved,
}

fn matches_file(path: &std::path::Path, size: u64, entry: &Owned, job: &Job) -> Result<bool> {
    if size != entry.bytes {
        return Ok(false);
    }
    let mut digest = Sha256::new();
    ensure!(size < u64::MAX, "Invalid managed file size");
    let n = copy_bounded(File::open(path)?, &mut digest, size, job)?;
    Ok(n == entry.bytes && hex::encode(digest.finalize()) == entry.hash)
}

// Many mods rewrite their own configuration on first start. Keep reporting
// the exact mismatch, but distinguish it from missing code or a broken pack.
fn setting(name: &str) -> bool {
    // These mods persist their interface preferences as text. Other .txt
    // files can be pack data (or scripts) and still require a match.
    if matches!(
        name,
        "config/drippyloadingscreen/options.txt"
            | "config/fancymenu/options.txt"
            | "config/xaerohud.txt"
    ) {
        return true;
    }
    let Some(("config" | "defaultconfigs", rest)) = name.split_once('/') else {
        return false;
    };
    matches!(
        rest.rsplit_once('.'),
        Some((
            _,
            "toml" | "json" | "json5" | "properties" | "yaml" | "yml" | "cfg" | "ini"
        ))
    )
}

#[cfg(feature = "desktop")]
pub(crate) fn accepts_setting(
    key: &str,
    path: &std::path::Path,
    size: u64,
    job: &Job,
) -> Result<bool> {
    if !setting(key) {
        return Ok(false);
    }
    editable_text(path, size, job)
}

fn editable_text(path: &std::path::Path, size: u64, job: &Job) -> Result<bool> {
    // A truncated or binary replacement should still be reported for repair.
    if !(1..=4 << 20).contains(&size) {
        return Ok(false);
    }
    let mut bytes = Vec::with_capacity(size as usize);
    if copy_bounded(File::open(path)?, &mut bytes, size, job)? != size {
        return Ok(false);
    }
    if let Ok(text) = std::str::from_utf8(&bytes) {
        return Ok(!text.trim_start_matches('\u{feff}').trim().is_empty()
            && text.chars().all(|c| !c.is_control() || c.is_whitespace()));
    }
    // On Windows, some mods write YAML comments in the local ANSI encoding.
    // The non-comment lines must still be UTF-8. Never rewrite the file or
    // suppress the underlying mismatch in update and uninstall reviews.
    let yaml = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"));
    Ok(yaml && windows_comments(&bytes))
}

fn windows_comments(bytes: &[u8]) -> bool {
    let mut has_key = false;
    for raw in bytes.split(|c| *c == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        if line.iter().any(|c| c.is_ascii_control() && *c != b'\t') {
            return false;
        }
        if line.trim_ascii_start().starts_with(b"#") {
            // Undefined bytes in Windows-1252 are not printable.
            if line
                .iter()
                .any(|c| matches!(c, 0x81 | 0x8d | 0x8f | 0x90 | 0x9d))
            {
                return false;
            }
        } else {
            let Ok(text) = std::str::from_utf8(line) else {
                return false;
            };
            if text.chars().any(|c| c.is_control() && !c.is_whitespace()) {
                return false;
            }
            has_key |= text
                .split_once(':')
                .is_some_and(|(key, _)| !key.trim().is_empty());
        }
    }
    has_key
}

/// Only a known pack text file can qualify. Check the exact bytes observed by
/// the plan too, so a concurrent edit cannot be mistaken for a line conversion.
pub(in crate::packs) fn unchanged_text(
    path: &std::path::Path,
    observed: &str,
    entry: &Owned,
    job: &Job,
) -> Result<bool> {
    let key = entry.path.to_ascii_lowercase();
    if !matches!(
        key.rsplit_once('.').map(|(_, ext)| ext),
        Some(
            "snbt"
                | "toml"
                | "properties"
                | "json"
                | "json5"
                | "jsonc"
                | "yaml"
                | "yml"
                | "cfg"
                | "ini"
                | "conf"
                | "txt"
                | "lang"
                | "mcmeta"
        )
    ) {
        return Ok(false);
    }
    line_endings_only(path, path.metadata()?.len(), entry, Some(observed), job)
}

fn line_endings_only(
    path: &std::path::Path,
    size: u64,
    entry: &Owned,
    observed: Option<&str>,
    job: &Job,
) -> Result<bool> {
    if size > 4 << 20 || size == entry.bytes {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    copy_bounded(File::open(path)?, &mut bytes, size, job)?;
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(false);
    };
    if text.contains('\0') {
        return Ok(false);
    }
    if let Some(hash) = observed {
        ensure!(
            hex::encode(Sha256::digest(&bytes)) == hash,
            "{} changed during review",
            entry.path
        );
    }
    let mut normalized = text.replace("\r\n", "\n");
    if size < entry.bytes {
        normalized = normalized.replace('\n', "\r\n");
    }
    Ok(normalized.len() as u64 == entry.bytes
        && hex::encode(Sha256::digest(normalized.as_bytes())) == entry.hash)
}

/// Client mods sometimes switch from name.json to .name.json on first
/// run and store new preferences at the same time. This is evidence for
/// Play only. A pack update or repair still reviews the original path.
fn hidden_preferences(root: &Root, state: &Installed, entry: &Owned, job: &Job) -> Result<bool> {
    let Some((dir, name)) = entry.path.rsplit_once('/') else {
        return Ok(false);
    };
    if state.descriptor.is_none()
        || !entry.path.to_ascii_lowercase().starts_with("config/")
        || !name.to_ascii_lowercase().ends_with(".json")
        || name.starts_with('.')
    {
        return Ok(false);
    }
    let relative = format!("{dir}/.{name}");
    if state.entries.contains_key(&relative.to_lowercase()) {
        return Ok(false);
    }
    let path = root.child(&relative)?;
    let Some(meta) = optional_meta(&path)? else {
        return Ok(false);
    };
    if !meta.is_file() || !(1..=4 << 20).contains(&meta.len()) {
        return Ok(false);
    }
    let file = File::open(&path)?;
    crate::storage::check_open_file(&file, &path)?;
    let mut data = Vec::with_capacity(meta.len() as usize);
    if copy_bounded(file, &mut data, meta.len(), job)? != meta.len() {
        return Ok(false);
    }
    // Validate the entire document, including nested values. A blank,
    // truncated or binary file must never mask a real deletion.
    let bytes = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    Ok(matches!(serde_json::from_slice::<serde_json::Value>(bytes),
        Ok(serde_json::Value::Object(values)) if values.keys().any(|k| !k.trim().is_empty())
    ))
}

fn status(root: &Root, state: &Installed, entry: &Owned, job: &Job) -> Result<Status> {
    job.check()?;
    if entry.preserve || entry.seed {
        return Ok(Status::Preserved);
    }
    let path = root.child(&entry.path)?;
    let Some(meta) = optional_meta(&path)? else {
        // A passive backup must still match byte for byte. An active
        // settings file has a separate, client-only migration rule.
        if setting(&entry.path.to_ascii_lowercase()) {
            let backup = root.child(&format!("{}.migrated", entry.path))?;
            if let Some(meta) = optional_meta(&backup)?
                && meta.is_file()
                && matches_file(&backup, meta.len(), entry, job)?
            {
                return Ok(Status::Migrated);
            }
            if hidden_preferences(root, state, entry, job)? {
                return Ok(Status::Migrated);
            }
        }
        return Ok(Status::Missing);
    };
    ensure!(meta.is_file(), "Expected a managed file");
    if matches_file(&path, meta.len(), entry, job)? {
        return Ok(Status::Matched);
    }
    let key = entry.path.to_ascii_lowercase();
    let text = key.ends_with(".toml") || key.ends_with(".snbt");
    let changed_settings = if setting(&key) {
        editable_text(&path, meta.len(), job)?
    } else {
        text && meta.len() > 0 && line_endings_only(&path, meta.len(), entry, None, job)?
    };
    if changed_settings {
        return Ok(Status::LocalSetting);
    }
    Ok(Status::Modified)
}

/// A ready pairing only promises the managed mod set. A timestamp alone
/// cannot establish that a replaced JAR still belongs to this release.
pub(crate) fn verify_mods(root: &Root, state: &Installed, job: &Job) -> Result<()> {
    let mods = state
        .entries
        .iter()
        .filter(|(key, entry)| {
            !entry.seed && !entry.preserve && key.starts_with("mods/") && key.ends_with(".jar")
        })
        .map(|(_, entry)| entry)
        .collect::<Vec<_>>();
    job.map_files(mods.len(), "Verifying server mods", |i| {
        let entry = mods[i];
        let path = root.child(&entry.path)?;
        let stamp = || -> Result<_> {
            let meta = optional_meta(&path)?.context("Server mod missing")?;
            ensure!(meta.is_file(), "Expected a server mod");
            Ok((meta.len(), meta.modified()?, meta.created()?))
        };
        let before = stamp()?;
        ensure!(
            matches_file(&path, before.0, entry, job)?,
            "Server mod changed"
        );
        ensure!(stamp()? == before, "Server mod changed during verification");
        Ok(())
    })?;
    Ok(())
}

fn observe(root: &Root, state: &Installed, job: &Job) -> Result<Vec<Status>> {
    let entries = state.entries.values().collect::<Vec<_>>();
    job.map_files(entries.len(), "Verifying pack files", |i| {
        status(root, state, entries[i], job)
    })
}

fn confirm(root: &Root, before: &Installed, statuses: &[Status], job: &Job) -> Result<()> {
    ensure!(
        statuses.len() == before.entries.len(),
        "Incomplete verification"
    );
    ensure!(
        observe(root, before, job)? == statuses,
        "A managed file changed during verification"
    );
    let after =
        read(root, Kind::Server)?.context("The managed state changed during verification")?;
    ensure!(
        before.revision == after.revision
            && before.manifest == after.manifest
            && before.entries == after.entries
            && before.runtime == after.runtime
            && before.fingerprint()? == after.fingerprint()?,
        "The managed state changed during verification"
    );
    job.check()
}

fn inspect(root: &Root, state: &Installed, job: &Job) -> Result<(Verification, Vec<Status>)> {
    let mut result = Verification {
        revision: state.revision,
        ..Default::default()
    };
    let statuses = observe(root, state, job)?;
    for (entry, status) in state.entries.values().zip(&statuses) {
        match status {
            Status::Preserved => {
                result.preserved.push(entry.path.clone());
                continue;
            }
            Status::Missing | Status::Migrated => result.absent.push(entry.path.clone()),
            Status::Modified | Status::LocalSetting => result.modified.push(entry.path.clone()),
            Status::Matched => (),
        }
        if matches!(status, Status::LocalSetting | Status::Migrated) {
            result.settings.insert(entry.path.clone());
        }
        result.checked += 1;
    }
    Ok((result, statuses))
}

// Both Play and Refresh already read the client descriptor and check the
// runtime. Inspect the files from that same manifest exactly once.
pub(crate) fn client_problems(
    root: &Root,
    state: &Installed,
    job: &Job,
) -> Result<Vec<ClientProblem>> {
    let (report, _) = inspect(root, state, job)?;
    Ok(report
        .problems()
        .map(|(path, missing)| ClientProblem {
            path: path.clone(),
            missing,
        })
        .collect())
}

pub fn verify(root: &Root, kind: Kind, job: &Job) -> Result<Verification> {
    job.check()?;
    let state = read(root, kind)?.context("No managed pack")?;
    let (mut result, statuses) = inspect(root, &state, job)?;
    let rt = match kind {
        Kind::Server => {
            install::verify_runtime(root, job).map(|r| r.as_ref() == Some(&state.runtime))
        }
        Kind::Client => client::installed(root, &state.runtime).map(|r| r.is_some()),
    };
    job.check()?;
    result.runtime_error = match rt {
        Ok(true) => None,
        Ok(false) => Some("Missing or different Minecraft runtime".into()),
        Err(error) => Some(format!("{error:#}")),
    };
    // A historical server observation needs a stable manifest and file
    // statuses. Ordinary client sync has its own checks and never reads it.
    if kind == Kind::Server {
        confirm(root, &state, &statuses, job)?;
    }
    result.verified_at = Utc::now();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        net::Web,
        storage::{read_json, write_json},
    };
    use serde_json::{Value, json};
    use std::fs;
    mod pack {
        use crate as minecraft_core;
        include!("../../../tests/fixtures/pack.rs");
    }

    #[test]
    #[ignore = "Read-only check of an installed client after playing. Set MC_QA_PAIRED_FOLDER."]
    fn existing_player_settings_do_not_request_a_download() -> Result<()> {
        let dir = std::env::var_os("MC_QA_PAIRED_FOLDER").context("Set MC_QA_PAIRED_FOLDER")?;
        let root = Root::open(std::path::Path::new(&dir))?;
        let state = read(&root, Kind::Client)?.context("No client pack")?;
        let (report, _) = inspect(&root, &state, &Job::default())?;
        eprintln!(
            "{} checked, {} changed, {} missing, {} recognized local settings",
            report.checked,
            report.modified.len(),
            report.absent.len(),
            report.settings.len()
        );
        for (path, _) in report.problems().take(10) {
            eprintln!("Review {}", crate::diagnostics::scrub(path));
        }
        ensure!(!report.requires_repair(), "The client still needs a review");
        Ok(())
    }
    #[test]
    fn text_options_do_not_exempt_other_managed_text_files() {
        assert!(setting("config/xaerohud.txt"));
        assert!(setting("config/drippyloadingscreen/options.txt"));
        assert!(setting("config/fancymenu/options.txt"));
        assert!(!setting("config/side.txt"));
        assert!(!setting("kubejs/options.txt"));
        assert!(!setting("mods/code.jar"));
    }

    #[test]
    fn windows_yaml_comments_can_change_but_damaged_values_still_require_a_repair() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let root = base.dir("server")?;
        pack::fixture(&root)?;
        let web = Web::new(&base.dir("profile")?)?;
        let archive = base.child("example.mrpack")?;
        let name = "config/colors.yaml";
        pack::create(&archive, "v1", &[(name, "colors:\n  enabled: false\n")])?;
        let job = Job::default();
        pack::review(&root, &archive, &web)?.apply(&web, &Default::default(), false, &job)?;
        let file = root.child(name)?;
        let check = || verify(&root, Kind::Server, &job);
        fs::write(
            &file,
            b"colors:\r\n  # Syntax \x97 & or \xa7\r\n  enabled: true\r\n",
        )?;
        let report = check()?;
        assert_eq!(report.modified, [name]);
        assert!(report.settings.contains(name));
        assert!(!report.requires_repair());
        assert!(
            pack::review(&root, &archive, &web)?
                .changes
                .conflicts
                .iter()
                .any(|path| path == name)
        );
        for broken in [
            b"# \x97".as_slice(),
            b"colors:\n  enabled: \xff\n",
            b"# comment \x97\0\ncolors:\n",
            b"colors:\n# bad \x81",
            b"\xff\xfe\xfd",
        ] {
            fs::write(&file, broken)?;
            assert!(check()?.requires_repair());
        }
        Ok(())
    }

    #[test]
    fn ordinary_settings_stay_visible_without_blocking_play_or_losing_protection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let root = base.dir("server")?;
        pack::fixture(&root)?;
        let web = Web::new(&base.dir("profile")?)?;
        let archive = base.child("example.mrpack")?;
        pack::create(
            &archive,
            "v1",
            &[
                ("config/example.toml", "x=1\n"),
                ("config/old.json", "{}"),
                ("config/private.json", r#"{"key":1}"#),
                ("defaultconfigs/second.toml", "flag=true\n"),
                ("tacz/tacz-pre.toml", "flag=true\n"),
                ("config/run.js", "run()"),
                ("mods/a.jar", "mod"),
            ],
        )?;
        let job = Job::default();
        pack::review(&root, &archive, &web)?.apply(&web, &Default::default(), false, &job)?;
        let old = root.child("config/old.json")?;
        let moved = root.child("config/old.json.migrated")?;
        fs::rename(&old, &moved)?;
        fs::write(root.child("config/example.toml")?, "x=2\n")?;
        fs::write(root.child("defaultconfigs/second.toml")?, "flag=false\n")?;
        fs::write(root.child("tacz/tacz-pre.toml")?, "flag=true\r\n")?;
        let check = || verify(&root, Kind::Server, &job);
        let report = check()?;
        assert_eq!(report.absent, ["config/old.json"]);
        assert_eq!(report.modified.len(), 3);
        assert_eq!(report.settings.len(), 4);
        assert!(!report.requires_repair());
        assert!(
            pack::review(&root, &archive, &web)?
                .changes
                .conflicts
                .iter()
                .any(|p| p == "config/example.toml")
        );
        fs::write(&moved, "[]")?;
        assert!(check()?.requires_repair());
        fs::write(&old, "{}")?;
        let server_json = root.child("config/private.json")?;
        fs::rename(&server_json, root.child("config/.private.json")?)?;
        assert!(check()?.requires_repair());
        fs::rename(root.child("config/.private.json")?, &server_json)?;
        for (file, original) in [
            ("config/run.js", "run()"),
            ("mods/a.jar", "mod"),
            ("tacz/tacz-pre.toml", "flag=true\n"),
        ] {
            fs::write(root.child(file)?, "bad")?;
            assert!(check()?.requires_repair(), "{file}");
            fs::write(root.child(file)?, original)?;
        }
        for corrupt in [b"   ".as_slice(), b"test=\0", b"\xff\xfe\xfd"] {
            fs::write(root.child("config/example.toml")?, corrupt)?;
            assert!(
                check()?.requires_repair(),
                "Binary or empty settings are not preferences"
            );
        }
        fs::remove_file(root.child("config/example.toml")?)?;
        assert!(check()?.requires_repair());
        Ok(())
    }

    #[test]
    fn changed_file_or_revision_during_verification_discards_the_observation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = Root::open(tmp.path())?;
        let root = base.dir("server")?;
        pack::fixture(&root)?;
        let web = Web::new(&base.dir("profile")?)?;
        let archive = base.child("example.mrpack")?;
        pack::create(&archive, "v1", &[("mods/a.jar", "ok")])?;
        let job = Job::default();
        pack::review(&root, &archive, &web)?.apply(&web, &Default::default(), false, &job)?;
        let before = read(&root, Kind::Server)?.unwrap();
        let statuses = [Status::Matched];
        confirm(&root, &before, &statuses, &job)?;
        let file = root.child("mods/a.jar")?;
        fs::write(&file, "no")?;
        assert!(confirm(&root, &before, &statuses, &job).is_err());
        fs::write(&file, "ok")?;
        let data = root.child(install::MANAGED)?;
        let mut state: Value = read_json(&data)?;
        state["contentRevision"] = json!(before.revision + 1);
        write_json(&data, &state)?;
        assert!(confirm(&root, &before, &statuses, &job).is_err());
        job.cancel();
        assert!(verify(&root, Kind::Server, &job).is_err());
        Ok(())
    }
}
