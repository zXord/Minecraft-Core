use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=../build-resources/icon.ico");
    println!("cargo:rerun-if-changed=windows/app.manifest");
    println!("cargo:rerun-if-changed=windows/resources.rc");
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=CORE_LAUNCHER_ALPHA");
    let alpha = env::var("CORE_LAUNCHER_ALPHA").ok();
    if let Some(number) = &alpha {
        assert!(
            number
                .parse::<u16>()
                .is_ok_and(|n| n > 0 && n.to_string() == *number),
            "Expected a positive alpha number"
        );
        assert!(
            env::var_os("CARGO_FEATURE_DISTRIBUTION").is_none(),
            "An alpha cannot use the distribution channel"
        );
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Players only need the JRE already used by their server. The small
    // adapter is built from source, with no Minecraft libraries at build time.
    let bridge = "src/world_upgrade/CoreWorldUpgrade.java";
    println!("cargo:rerun-if-changed={bridge}");
    println!("cargo:rerun-if-env-changed=JAVAC");
    let compiler = env::var_os("JAVAC").unwrap_or_else(|| "javac".into());
    let compiled = Command::new(compiler)
        .args([
            "-proc:none",
            "-g:none",
            "--release",
            "17",
            "-encoding",
            "UTF-8",
            "-d",
        ])
        .arg(&output)
        .arg(bridge)
        .status()
        .expect("Install a JDK 17 or newer to build the world upgrade adapter");
    assert!(compiled.success(), "Failed to compile {bridge}");
    if env::var_os("CARGO_FEATURE_DESKTOP").is_none() {
        return;
    }
    let file = output.join("application.rc");
    let version = env!("CARGO_PKG_VERSION");
    let numbers = format!(
        "{},{},{},0",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    let distribution = env::var_os("CARGO_FEATURE_DISTRIBUTION").is_some()
        && env::var("PROFILE").as_deref() == Ok("release");
    let mut resources = include_str!("windows/resources.rc")
        .replace("@VERSION@", version)
        .replace("@NUMBERS@", &numbers);
    if distribution {
        resources = resources
            .replace(" - Preview", "")
            .replace("FILEFLAGS 0x02L", "FILEFLAGS 0x00L");
    } else if let Some(number) = &alpha {
        resources = resources.replace(" - Preview", &format!(" - Alpha {number}"));
    }
    fs::write(&file, resources).unwrap();
    let identity = if distribution {
        "MinecraftCore.Rust"
    } else if alpha.is_some() {
        "MinecraftCore.RustAlpha"
    } else {
        "MinecraftCore.RustPreview"
    };
    let manifest = include_str!("windows/app.manifest")
        .replace("@APP_ID@", identity)
        .replace("@VERSION@", version);
    fs::write(output.join("application.manifest"), manifest).unwrap();
    fs::write(
        output.join("icon.ico"),
        include_bytes!("../build-resources/icon.ico"),
    )
    .unwrap();
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let resource = output.join(if msvc {
        "application.res"
    } else {
        "application.o"
    });
    let mut cmd = Command::new(
        env::var_os("RC").unwrap_or_else(|| if msvc { "rc.exe" } else { "windres" }.into()),
    );
    // Both rc.exe and windres can resolve resource paths relative to OUT_DIR
    // without embedding absolute checkout paths in the generated source.
    cmd.current_dir(&output);
    if msvc {
        println!("cargo:rustc-link-arg-bin=minecraft-core=/MANIFEST:NO");
        cmd.args(["/nologo", "/fo"]).arg(&resource).arg(&file);
    } else {
        cmd.args(["--input-format=rc", "--output-format=coff", "-i"])
            .arg(&file)
            .arg("-o")
            .arg(&resource);
        // Recent MinGW GCC appends a second executable manifest. Keep its
        // runtime objects, omitting only that one optional linker input.
        let gcc = env::var_os("RUSTC_LINKER").unwrap_or_else(|| "x86_64-w64-mingw32-gcc".into());
        if let Ok(result) = Command::new(gcc).arg("-dumpspecs").output()
            && result.status.success()
        {
            let specs = String::from_utf8_lossy(&result.stdout);
            let default = "%{!shared:%:if-exists(default-manifest.o%s)}";
            if let Some(end) = specs
                .lines()
                .skip_while(|s| *s != "*endfile:")
                .nth(1)
                .filter(|s| s.contains(default))
            {
                let custom = output.join("manifest.specs");
                fs::write(
                    &custom,
                    format!("*endfile:\n{}\n\n", end.replace(default, "")),
                )
                .unwrap();
                println!(
                    "cargo:rustc-link-arg-bin=minecraft-core=-specs={}",
                    custom.display()
                );
            }
        }
    }
    assert!(
        cmd.status()
            .expect("Windows resource compiler not found. Set RC or use a developer shell.")
            .success(),
        "Could not embed the Windows application resources"
    );
    println!(
        "cargo:rustc-link-arg-bin=minecraft-core={}",
        resource.display()
    );
}
