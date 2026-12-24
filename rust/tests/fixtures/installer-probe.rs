//! Process stand-in used only by scripts/test-rust-installer.ps1.
//! Records which screen the real NSIS wrapper opened, and exercises its
//! cancel, success and error paths without starting Windows UI.
#![windows_subsystem = "windows"]
use std::{
    env, fs,
    time::{Duration, Instant},
};

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let test = std::path::PathBuf::from(env::var_os("CORE_SETUP_TEST").unwrap());
    if args[0] == "--hold" {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            if test.join("exit-launcher").exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        std::process::exit(7);
    }
    assert_eq!(args[0], "--setup-window");
    let stage = env::current_exe().unwrap().parent().unwrap().to_owned();
    assert!(stage.join("setup").is_file());
    let expected = if test.join("Former/Uninstall.exe").exists()
        && !test.join("App folder/Uninstall.exe").exists()
    {
        "Former"
    } else {
        "App folder"
    };
    assert_eq!(std::path::Path::new(&args[2]), test.join(expected));
    let mode = args[1].to_str().unwrap();
    let reply = fs::read_to_string(test.join("reply")).unwrap();
    fs::write(test.join("mode"), mode).unwrap();
    if reply.trim() == "cancel" {
        std::process::exit(1);
    }
    if reply.trim() == "crash" {
        std::process::exit(3);
    }
    fs::write(stage.join("apply"), "").unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        for status in ["failed", "done"] {
            if stage.join(status).is_file() {
                fs::write(test.join("result"), status).unwrap();
                if mode.starts_with("replace") && status == "done" {
                    assert!(test.join("registration").is_file());
                    assert!(test.join(expected).join("Uninstall.exe").is_file());
                    if reply.trim() == "cleanup-error" {
                        std::process::exit(2);
                    }
                    fs::remove_file(test.join("original")).unwrap();
                }
                std::process::exit(if status == "done" { 0 } else { 2 });
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    std::process::exit(3);
}
