use super::*;
use crate::desktop::notifications::{Apartment, make_link, points_to};
use std::{collections::BTreeMap, fs, os::windows::fs::OpenOptionsExt};

#[derive(Default)]
struct Registry {
    data: BTreeMap<(String, String), String>,
    refuse_removal: bool,
}

impl Registry {
    fn set(&mut self, key: &str, name: &str, value: impl Into<String>) {
        self.data.insert((key.into(), name.into()), value.into());
    }
}
impl Registration for Registry {
    fn get(&self, key: &str, name: &str) -> Result<Option<String>> {
        Ok(self.data.get(&(key.into(), name.into())).cloned())
    }
    fn delete_key(&mut self, key: &str) -> Result<()> {
        ensure!(!self.refuse_removal, "Access denied");
        self.data.retain(|(k, _), _| k != key);
        Ok(())
    }
    fn delete_value(&mut self, key: &str, name: &str) -> Result<()> {
        self.data.remove(&(key.into(), name.into()));
        Ok(())
    }
}

struct Sample {
    old: PathBuf,
    new: PathBuf,
    stage: PathBuf,
    start: PathBuf,
    desktop: PathBuf,
    keys: Registry,
    manifest: String,
    _apt: Apartment,
    _dir: tempfile::TempDir,
}
impl Sample {
    fn new() -> Result<Self> {
        let apt = Apartment::start()?;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let old = root.join("Custom folder").join("مجلد");
        let new = root.join("Core Launcher");
        let stage = root.join("CoreSetup.exe");
        let start = root.join("Programs");
        let desktop = root.join("Desktop");
        for path in [&old, &new, &start, &desktop] {
            fs::create_dir_all(path)?;
        }
        fs::create_dir_all(old.join("resources"))?;
        fs::create_dir_all(old.join("saves/Weekend"))?;
        fs::write(old.join("saves/Weekend/level.dat"), b"world")?;
        fs::write(old.join("resources/settings.txt"), b"mine")?;
        let mut manifest = String::new();
        for file in [EXE, UNINSTALL, "resources/app.asar", "resources.pak"] {
            let path = old.join(file);
            fs::write(&path, file)?;
            manifest += &format!(
                "26.6.1\t{}\t{}\t{file}\n",
                storage::sha256(&path)?,
                file.len()
            );
        }
        fs::write(&stage, "new app")?;
        fs::copy(&stage, new.join("minecraft-core.exe"))?;
        fs::write(new.join("Uninstall.exe"), "new uninstaller")?;
        fs::write(new.join("Third-party notices.txt"), "new licenses")?;
        make_link(&old.join(EXE), &desktop.join("Minecraft Core.lnk"))?;
        make_link(&old.join(EXE), &start.join("Minecraft Core.lnk"))?;
        make_link(
            &new.join("minecraft-core.exe"),
            &start.join("Core Launcher.lnk"),
        )?;
        let mut item = Self {
            old,
            new,
            stage,
            start,
            desktop,
            keys: Registry::default(),
            manifest,
            _apt: apt,
            _dir: temp,
        };
        item.register("26.6.1");
        Ok(item)
    }

    fn register(&mut self, version: &str) {
        let old = &self.old;
        let new = &self.new;
        self.keys
            .set(LEGACY, "InstallLocation", old.to_str().unwrap());
        self.keys.set(REMOVE, "DisplayName", "Minecraft Core");
        self.keys.set(REMOVE, "Publisher", "zXord");
        self.keys.set(REMOVE, "DisplayVersion", version);
        self.keys.set(
            REMOVE,
            "UninstallString",
            format!("\"{}\" /currentuser", old.join(UNINSTALL).display()),
        );
        self.keys.set(
            RUN,
            "Minecraft Core",
            format!("\"{}\" --start-minimized", old.join(EXE).display()),
        );
        self.keys
            .set(NATIVE, "InstallLocation", new.to_str().unwrap());
        self.keys.set(NATIVE, "DisplayName", "Core Launcher");
        self.keys
            .set(NATIVE, "DisplayVersion", env!("CARGO_PKG_VERSION"));
        self.keys.set(
            NATIVE,
            "UninstallString",
            format!("\"{}\"", new.join("Uninstall.exe").display()),
        );
    }

    fn prepare(&self) -> Result<Plan> {
        Plan::prepare(&self.keys, &self.new, &self.manifest)
    }

    fn finish(&mut self, plan: Plan) -> Result<()> {
        plan.finish(&mut self.keys, &self.stage, &self.start, &self.desktop)
    }

    fn intact(&self) -> Result<()> {
        assert!(self.old.join(EXE).is_file());
        assert!(self.old.join(UNINSTALL).is_file());
        assert!(self.old.join("resources/app.asar").is_file());
        assert!(self.keys.get(REMOVE, "DisplayName")?.is_some());
        assert!(self.start.join("Minecraft Core.lnk").exists());
        assert!(self.desktop.join("Minecraft Core.lnk").exists());
        assert!(!self.desktop.join("Core Launcher.lnk").exists());
        Ok(())
    }
}

#[test]
fn shortcut_removal_requires_the_registered_native_executable() -> Result<()> {
    let s = Sample::new()?;
    verify_native(&s.keys, &s.new.join("minecraft-core.exe"))?;
    assert!(verify_native(&s.keys, &s.stage).is_err());
    assert!(verify_native(&s.keys, &s.old.join(EXE)).is_err());
    s.intact()
}

#[test]
fn upgrade_keeps_one_registered_app_and_preserves_every_unowned_file() -> Result<()> {
    let mut s = Sample::new()?;
    let development = s.start.join("Minecraft Core Development.lnk");
    fs::write(&development, "not a release shortcut")?;
    fs::write(s.old.join("resources.pak"), "substituted!")?;
    let plan = s.prepare()?;
    s.finish(plan)?;
    for name in [EXE, UNINSTALL, "resources/app.asar"] {
        assert!(!s.old.join(name).exists(), "{name}");
    }
    assert_eq!(
        fs::read_to_string(s.old.join("resources.pak"))?,
        "substituted!"
    );
    assert_eq!(fs::read(s.old.join("saves/Weekend/level.dat"))?, b"world");
    assert_eq!(fs::read(s.old.join("resources/settings.txt"))?, b"mine");
    for path in [&s.start, &s.desktop] {
        assert!(!path.join("Minecraft Core.lnk").exists());
        assert!(points_to(
            &path.join("Core Launcher.lnk"),
            &s.new.join("minecraft-core.exe")
        )?);
    }
    assert!(development.is_file());
    assert!(s.keys.get(REMOVE, "DisplayName")?.is_none());
    assert!(s.keys.get(LEGACY, "InstallLocation")?.is_none());
    assert!(s.keys.get(RUN, "Minecraft Core")?.is_none());
    assert!(s.keys.get(NATIVE, "DisplayName")?.is_some());
    Ok(())
}

#[test]
fn an_existing_desktop_shortcut_with_the_new_name_is_not_overwritten() -> Result<()> {
    let mut s = Sample::new()?;
    let link = s.desktop.join("Core Launcher.lnk");
    let other = s.start.join("Other.exe");
    fs::write(&other, "unrelated")?;
    make_link(&other, &link)?;
    s.finish(s.prepare()?)?;
    assert!(points_to(&link, &other)?);
    Ok(())
}

#[test]
fn cancelling_or_failing_before_registration_never_retires_the_program() -> Result<()> {
    let s = Sample::new()?;
    drop(s.prepare()?);
    s.intact()?;
    for case in 0..10 {
        let mut s = Sample::new()?;
        let plan = s.prepare()?;
        match case {
            0 => s.keys.delete_key(NATIVE)?,
            1 => s
                .keys
                .set(LEGACY, "InstallLocation", s.new.to_str().unwrap()),
            2 => fs::write(s.new.join("minecraft-core.exe"), "truncated")?,
            3 => fs::remove_file(s.new.join("Uninstall.exe"))?,
            4 => fs::remove_file(s.start.join("Core Launcher.lnk"))?,
            5 => s.keys.refuse_removal = true,
            6 => s
                .keys
                .set(NATIVE, "InstallLocation", s.old.to_str().unwrap()),
            7 => s.keys.set(NATIVE, "UninstallString", "another.exe"),
            8 => s.keys.set(NATIVE, "DisplayVersion", "1.0.0"),
            _ => s.keys.set(REMOVE, "DisplayVersion", "99.0.0"),
        }
        assert!(s.finish(plan).is_err(), "case {case}");
        s.intact()?;
    }
    Ok(())
}

#[test]
fn do_not_touch_unverified_installs_or_execute_registry_commands() -> Result<()> {
    for case in 0..8 {
        let mut s = Sample::new()?;
        match case {
            0 => s.keys.set(REMOVE, "UninstallString", "other.exe /S"),
            1 => s.keys.set(REMOVE, "DisplayVersion", "1.2.3"),
            2 => s.keys.set(REMOVE, "Publisher", "Another publisher"),
            3 => fs::write(s.old.join(EXE), "other contents")?,
            4 => fs::hard_link(s.old.join(EXE), s.old.join("other.exe"))?,
            5 => fs::write(s.old.join(UNINSTALL), "wrong uninstaller")?,
            6 => s.new = s.old.clone(),
            _ => s
                .keys
                .set(REMOVE, "DisplayName", "Minecraft Core Development"),
        }
        assert!(s.prepare().is_err(), "case {case}");
        s.intact()?;
    }
    Ok(())
}

#[test]
fn running_or_locked_application_blocks_replacement_until_closed() -> Result<()> {
    let s = Sample::new()?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(s.old.join(EXE))?;
    assert!(s.prepare().is_err());
    s.intact()?;
    drop(lock);
    let plan = s.prepare()?;
    assert!(fs::write(s.old.join(EXE), "race").is_err());
    drop(plan);
    s.intact()
}

#[test]
fn a_running_original_stops_setup_before_the_new_app_is_registered() -> Result<()> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    // A mapped Windows executable can behave differently from a file
    // opened without delete sharing. Run only a copy of this test harness.
    let this = std::env::current_exe()?;
    if this.file_name() == Some(std::ffi::OsStr::new(EXE)) {
        std::io::copy(&mut std::io::stdin(), &mut std::io::sink())?;
        return Ok(());
    }
    let mut s = Sample::new()?;
    let exe = s.old.join(EXE);
    let len = fs::copy(&this, &exe)?;
    let hash = storage::sha256(&exe)?;
    let (_, rest) = s.manifest.split_once('\n').unwrap();
    s.manifest = format!("26.6.1\t{hash}\t{len}\t{EXE}\n{rest}");
    let mut child = Command::new(&exe)
        .arg("a_running_original_stops_setup_before_the_new_app_is_registered")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let result = s.prepare();
    assert!(child.try_wait()?.is_none());
    assert!(child.wait()?.success());
    assert!(
        result.is_err(),
        "a running app must fail before the handoff"
    );
    s.intact()
}

#[test]
fn preserve_unrelated_shortcuts_and_startup_and_respect_a_missing_desktop_link() -> Result<()> {
    for absent in [false, true] {
        let mut s = Sample::new()?;
        let other = s.start.join("Other.exe");
        fs::write(&other, "other")?;
        let old_link = s.desktop.join("Minecraft Core.lnk");
        fs::remove_file(&old_link)?;
        if !absent {
            make_link(&other, &old_link)?;
        }
        s.keys.set(RUN, "Minecraft Core", "other.exe");
        s.finish(s.prepare()?)?;
        assert_eq!(
            s.keys.get(RUN, "Minecraft Core")?.as_deref(),
            Some("other.exe")
        );
        assert_eq!(old_link.exists(), !absent);
        assert!(!s.desktop.join("Core Launcher.lnk").exists());
    }
    Ok(())
}

const RELEASES: [&str; 7] = [
    "25.12.5", "26.3.1", "26.3.2", "26.4.1", "26.4.2", "26.4.3", "26.6.1",
];

#[test]
fn every_published_build_has_a_bounded_file_list_and_two_distinct_identity_files() -> Result<()> {
    for version in RELEASES {
        let mut names = std::collections::BTreeSet::new();
        for line in MANIFEST.lines() {
            let fields = line.split('\t').collect::<Vec<_>>();
            assert_eq!(fields.len(), 4);
            assert!(fields[0].split(',').all(|v| RELEASES.contains(&v)));
            if !fields[0].split(',').any(|v| v == version) {
                continue;
            }
            assert_eq!(hex::decode(fields[1])?.len(), 32);
            assert!(fields[2].parse::<u64>()? > 0);
            let file = storage::relative(fields[3])?;
            assert!(
                !file.contains('/')
                    || file.starts_with("resources/")
                    || file.starts_with("locales/")
            );
            assert!(names.insert(file.to_lowercase()));
            if matches!(file, EXE | UNINSTALL) {
                assert_eq!(fields[0], version);
            }
        }
        assert_eq!(names.len(), if version == "26.6.1" { 78 } else { 76 });
        for file in [EXE, UNINSTALL, "resources/app.asar"] {
            assert!(names.contains(&file.to_lowercase()));
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires the seven extracted Windows releases in MC_QA_ORIGINAL_FILES"]
fn replace_all_published_windows_payloads() -> Result<()> {
    let sources =
        PathBuf::from(std::env::var_os("MC_QA_ORIGINAL_FILES").context("Missing fixtures")?);
    for version in RELEASES {
        let source = Root::open(&sources.join(format!("old-{version}")))?;
        let mut sample = Sample::new()?;
        sample.register(version);
        sample.manifest = MANIFEST.to_owned();
        let mut paths = Vec::new();
        for row in MANIFEST.lines() {
            let (versions, _) = row.split_once('\t').unwrap();
            if versions.split(',').any(|v| v == version) {
                let name = row.rsplit('\t').next().unwrap();
                let from = source.child(name)?;
                let to = sample.old.join(name);
                fs::create_dir_all(to.parent().unwrap())?;
                // Always use separate physical copies, never the source handles.
                fs::copy(&from, &to)?;
                paths.push(to);
            }
        }
        let now = std::time::Instant::now();
        sample.finish(sample.prepare()?)?;
        for path in &paths {
            assert!(!path.exists(), "Still installed: {path:?}");
        }
        assert!(source.child(EXE)?.is_file());
        assert_eq!(
            fs::read(sample.old.join("saves/Weekend/level.dat"))?,
            b"world"
        );
        assert_eq!(
            fs::read(sample.old.join("resources/settings.txt"))?,
            b"mine"
        );
        assert!(sample.keys.get(REMOVE, "DisplayName")?.is_none());
        assert!(sample.keys.get(NATIVE, "DisplayName")?.is_some());
        println!(
            "{version}: {} verified program files removed in {:.2?}",
            paths.len(),
            now.elapsed()
        );
    }
    Ok(())
}
