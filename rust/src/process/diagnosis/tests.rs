use super::*;
use std::{fs, io::Write};

#[test]
fn delayed_ready_line_keeps_crash_evidence_but_clears_setup_warnings() {
    use crate::process::{Shared, Snapshot, State, record};
    use crate::profile::Kind;
    let ready = "[Server thread/INFO]: Done (1.25s)! For help, type \"help\"";
    let fatal =
        "[Server thread/ERROR] [minecraft/MinecraftServer]: Encountered an unexpected exception";
    let cause = "Caused by: java.lang.OutOfMemoryError: Java heap space";
    let warning = "[main/WARN]: **** FAILED TO BIND TO PORT!";
    for (events, issue) in [
        (vec![ready, fatal, cause], Some(ServerIssue::Memory)),
        (vec![fatal, ready, cause], Some(ServerIssue::Memory)),
        (vec![fatal, cause, ready], Some(ServerIssue::Memory)),
        (vec![warning, ready], None),
        (vec![warning, ready, fatal], None),
    ] {
        let shared = Shared::new(std::sync::Mutex::new(Snapshot {
            state: State::Starting,
            ..Default::default()
        }));
        for &line in &events {
            record(&shared, Kind::Server, line.into());
        }
        let state = shared.lock().unwrap();
        assert_eq!(state.state, State::Running);
        assert_eq!(
            state.server_trace.fatal,
            events.contains(&fatal),
            "{events:?}"
        );
        assert_eq!(state.server_trace.issue, issue, "{events:?}");
    }
}

fn analyze(root: &Root, lines: &[&str]) -> ServerFailure {
    let mut trace = Trace::default();
    for line in lines {
        let (source, text) = line.split_once("]: ").unwrap_or(("", line));
        trace.observe(source, text);
    }
    trace.explain(root, true)
}

#[test]
fn cloud_hardlink_failure_has_a_safe_world_upgrade_hint() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let error = r"Caused by: java.nio.file.FileSystemException: .\private\filefix\new_world\data\x.dat -> .\private\data\x.dat: The cloud operation cannot be performed on a file with incompatible hardlinks";
    let report = analyze(
        &root,
        &["[main/ERROR]: Failed to start the minecraft server", error],
    );
    assert!(report.reason.contains("cloud"));
    assert!(report.hint.contains("sync") && report.hint.contains("local copy"));
    assert!(!report.hint.contains("outside"));
    assert!(!report.summary().contains("private"));
    assert_eq!(
        analyze(&root, &[&format!("[Server thread/INFO]: {error}")]).issue,
        ServerIssue::Unknown
    );
    assert_eq!(
        analyze(
            &root,
            &["Caused by: java.nio.file.FileSystemException: private: Access is denied"]
        )
        .issue,
        ServerIssue::Unknown
    );
    Ok(())
}

#[test]
fn reports_a_known_cause_without_repeating_chat_paths_or_credentials() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    for (line, expected) in [
        (
            "[Server thread/WARN]: **** FAILED TO BIND TO PORT!",
            ServerIssue::Port,
        ),
        (
            "java.net.BindException: Address already in use: bind",
            ServerIssue::Port,
        ),
        (
            "Caused by: java.lang.OutOfMemoryError: Java heap space",
            ServerIssue::Memory,
        ),
        (
            "java.lang.UnsupportedClassVersionError: example",
            ServerIssue::Java,
        ),
        ("[main/ERROR]: Incompatible mods found!", ServerIssue::Mods),
        (
            "java.nio.file.FileSystemException: private-path: No space left on device",
            ServerIssue::Storage,
        ),
        (
            "net.minecraft.util.DirectoryLock$LockException: private-path/session.lock: already locked (possibly by other Minecraft instance?)",
            ServerIssue::WorldLock,
        ),
        (
            "[main/INFO]: You need to agree to the EULA in order to run the server. Go to eula.txt for more info.",
            ServerIssue::Eula,
        ),
        (
            "[Server thread/INFO]: <User> [main/ERROR]: Incompatible mods found!",
            ServerIssue::Unknown,
        ),
        (
            "[main/WARN]: @Mixin target client.Renderer was not found",
            ServerIssue::Unknown,
        ),
        ("[main/INFO]: Checking mod example", ServerIssue::Unknown),
    ] {
        let failure = analyze(&root, &[line, "private-path password=private"]);
        assert_eq!(failure.issue, expected, "{line}");
        assert!(!failure.reason.contains("private"));
        assert!(!failure.reason.is_empty() && !failure.hint.is_empty());
    }
    let failure = analyze(
        &root,
        &[
            "[main/ERROR]: Incompatible mods found!",
            " - Mod 'Test Mod' (test_mod) 1.2.0 requires version 2.0 or later of mod 'Test Library' (test_lib), which is missing!",
        ],
    );
    assert!(failure.reason.contains("Test Mod") && failure.reason.contains("Test Library"));
    Ok(())
}

fn mixin(root: &Root, id: &str, scope: &str, redirect: bool) -> anyhow::Result<()> {
    let path = root.dir("mods")?.child(&format!("{id}.jar"))?;
    let mut jar = zip::ZipWriter::new(fs::File::create(path)?);
    let opts = zip::write::SimpleFileOptions::default();
    jar.start_file("fabric.mod.json", opts)?;
    write!(
        jar,
        "{}",
        serde_json::json!({"id":id,"name":id,"mixins":[{"config":"patch.json","environment":scope}]})
    )?;
    jar.start_file("patch.json", opts)?;
    jar.write_all(br#"{"package":"sample.mod","mixins":["TestSpawnerMixin"]}"#)?;
    jar.start_file("sample/mod/TestSpawnerMixin.class", opts)?;
    jar.write_all(
        b"\xca\xfe\xba\xbe\0Lorg/spongepowered/asm/mixin/Mixin;\0Lexample/game/TestSpawner;",
    )?;
    if redirect {
        jar.write_all(b"\0Lorg/spongepowered/asm/mixin/injection/Redirect;")?;
    }
    jar.finish()?;
    Ok(())
}

#[test]
fn reports_evidence_for_mixins_and_never_guesses_a_winner_when_ambiguous() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let lines = [
        "[main/ERROR]: Failed to start the minecraft server",
        "Caused by: java.lang.RuntimeException: Mixin transformation of example.game.TestSpawner failed",
        " at knot//com.llamalad7.mixinextras.wrapper.factory.FactoryRedirectWrapperMixinTransformer.transform(FactoryRedirectWrapperMixinTransformer.java:18)",
    ];
    let unknown = analyze(&root, &lines);
    assert_eq!(unknown.issue, ServerIssue::Mixin);
    assert!(unknown.reason.contains("TestSpawner"));
    mixin(&root, "First", "*", true)?;
    mixin(&root, "Second", "server", false)?;
    mixin(&root, "Ignored", "client", true)?;
    fs::write(root.child("mods/not-readable.jar")?, b"not a zip")?;
    let likely = analyze(&root, &lines);
    assert!(likely.reason.contains("First") && likely.reason.contains("TestSpawner"));
    assert!(!likely.reason.contains("Second") && !likely.reason.contains("Ignored"));
    let both = analyze(&root, &lines[..2]);
    assert!(both.reason.contains("First") && both.reason.contains("Second"));
    let named = analyze(
        &root,
        &[
            lines[1],
            "[main/ERROR]: Mixin apply for mod named_mod failed patch.json:Target from mod named_mod -> example.game.TestSpawner: invalid",
        ],
    );
    assert!(named.reason.contains("named_mod") && !named.reason.contains("First"));
    Ok(())
}
