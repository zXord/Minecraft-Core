use super::*;
use std::cell::Cell;

fn catalog(url: &str) -> Result<Value> {
    let hash = "a".repeat(64);
    if url.starts_with("https://api.azul.com/") {
        return Ok(json!([{"product":"zulu", "java_version":[21, 0, 13],
            "name":"zulu21.54-ca-jre21.0.13-win_x64.zip",
            "download_url":"https://cdn.azul.com/zulu/bin/zulu21.54-ca-jre21.0.13-win_x64.zip",
            "os":"windows", "arch":"x86", "hw_bitness":64, "java_package_type":"jre",
            "archive_type":"zip", "availability_type":"CA", "release_status":"ga",
            "latest":true, "size":49000100, "sha256_hash":hash}]));
    }
    let name = "bellsoft-jre21.0.13+5-windows-amd64.zip";
    if url.starts_with("https://api.bell-sw.com/") {
        return Ok(
            json!([{"version":"21.0.13+5", "filename":name, "featureVersion":21,
            "bitness":64, "os":"windows", "architecture":"x86", "bundleType":"jre",
            "packageType":"zip", "latestInFeatureVersion":true, "GA":true, "size":51}]),
        );
    }
    assert_eq!(
        url,
        "https://api.github.com/repos/bell-sw/Liberica/releases/tags/21.0.13%2B5"
    );
    Ok(
        json!({"draft":false,"prerelease":false,"tag_name":"21.0.13+5",
        "assets":[{"name":name,"size":51, "digest":format!("sha256:{hash}"),
        "browser_download_url":"https://github.com/bell-sw/Liberica/releases/download/21.0.13%2B5/bellsoft-jre21.0.13%2B5-windows-amd64.zip"}]}),
    )
}

fn forbidden() -> anyhow::Error {
    ProviderStatus {
        code: reqwest::StatusCode::FORBIDDEN,
        retry_after: None,
    }
    .into()
}

#[test]
fn java_fails_over_once_on_catalog_or_cdn_refusal() -> Result<()> {
    for metadata in [true, false] {
        let calls = Cell::new(0);
        let downloads = Cell::new(0);
        download(
            21,
            &Job::default(),
            |url| {
                calls.set(calls.get() + 1);
                if metadata && url.contains("azul.com") {
                    return Err(forbidden());
                }
                catalog(url)
            },
            |file| {
                downloads.set(downloads.get() + 1);
                if file.urls[0].contains("azul.com") {
                    return Err(forbidden());
                }
                assert!(file.urls[0].starts_with("https://github.com/bell-sw/Liberica/"));
                assert_eq!(file.sha256, Some("a".repeat(64)));
                assert_eq!(file.size, Some(51));
                Ok(())
            },
        )?;
        assert_eq!(calls.get(), 3);
        assert_eq!(downloads.get(), if metadata { 1 } else { 2 });
    }
    Ok(())
}

#[test]
fn java_cancellation_tampering_and_local_errors_do_not_retry() {
    let job = Job::default();
    let result = download(
        21,
        &job,
        |_| {
            job.cancel();
            Err(forbidden())
        },
        |_| panic!(),
    );
    assert!(result.is_err());
    for error in ["Size or checksum mismatch", "Disk is full"] {
        let result = download(
            21,
            &Job::default(),
            |url| {
                assert!(url.contains("azul.com"));
                catalog(url)
            },
            |file| {
                assert!(file.size.is_none());
                assert!(file.sha256.is_some());
                bail!("{error}")
            },
        );
        assert_eq!(result.unwrap_err().to_string(), error);
    }
    let reason = download(21, &Job::default(), |_| Err(forbidden()), |_| panic!()).unwrap_err();
    let text = format!("{reason:#}");
    assert!(text.contains("Azul") && text.contains("BellSoft") && text.contains("403"));
}

#[test]
fn java_requires_trusted_windows_ga_packages_and_sha256() {
    assert!(zulu(17, &catalog).is_err());
    assert!(liberica(8, &catalog).is_err());
    for field in [
        "name",
        "download_url",
        "latest",
        "hw_bitness",
        "sha256_hash",
        "size",
        "java_package_type",
    ] {
        assert!(
            zulu(21, &|url| {
                let mut v = catalog(url)?;
                v[0][field] = json!("https://github.com/other/project");
                Ok(v)
            })
            .is_err()
        );
    }
    for field in [
        "browser_download_url",
        "size",
        "digest",
        "name",
        "prerelease",
        "draft",
        "tag_name",
    ] {
        assert!(
            liberica(21, &|url| {
                let mut v = catalog(url)?;
                if v.is_object() {
                    if v.get(field).is_some() {
                        v[field] = json!(true);
                    } else {
                        v["assets"][0][field] = json!("sha1:bad");
                    }
                }
                Ok(v)
            })
            .is_err()
        );
    }
}

#[test]
#[ignore = "Downloads and verifies fresh Windows Java archives in disposable game folders"]
fn public_runtime_downloads() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let web = Web::new(&root)?;
    let job = Job::default();
    for major in [21, 25, 8, 17, 16] {
        let game = root.dir(&format!("game-{major}"))?;
        ensure!(
            available_java(&game, major)?.is_none(),
            "Run with JAVA_HOME unset"
        );
        let java = ensure_java(&game, major, &web, &job)?;
        ensure!(java.is_file() && java.starts_with(game.path()));
        ensure!(java == ensure_java(&game, major, &web, &job)?);
        println!("Java {major} downloaded, verified, installed and reused");
    }
    let archive = root.child("fallback.zip")?;
    download(
        21,
        &job,
        |url| {
            if url.contains("azul.com") {
                return Err(forbidden());
            }
            web.json(url)
        },
        |file| web.fetch(file, &archive, &job),
    )?;
    let folder = root.dir("fallback")?;
    archive::extract(&archive, &folder, &job)?;
    let entry = fs::read_dir(folder.path())?
        .next()
        .context("Empty fallback")??;
    ensure!(java_home(&entry.path(), 21)?.is_some());
    println!("Simulated HTTP 403 → live BellSoft Java 21 verified and extracted");
    Ok(())
}
