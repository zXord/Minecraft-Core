//! Downloads only the 50 client files in the Fabulously Optimized 6.5.0 review fixture.
use super::*;
use minecraft_core::{archive, net::Artifact};
use serde_json::Value;
use std::path::Path;

pub(super) fn run(file: &Path, session: &Root) -> Result<()> {
    let manifest =
        archive::member(file, "modrinth.index.json", 2 << 20)?.context("Missing pack index")?;
    let data: Value = serde_json::from_slice(&manifest)?;
    let mut files = vec![];
    for item in data["files"].as_array().context("Missing files")? {
        let path = item["path"]
            .as_str()
            .context("Missing filename")?
            .to_owned();
        let url = item["downloads"][0].as_str().context("Missing download")?;
        ensure!(
            url.starts_with("https://cdn.modrinth.com/data/")
                && item["env"]["client"] == "required"
        );
        files.push((
            path,
            Artifact {
                urls: vec![url.to_string()],
                size: Some(item["fileSize"].as_u64().context("Missing length")?),
                sha1: Some(
                    item["hashes"]["sha1"]
                        .as_str()
                        .context("Missing SHA-1")?
                        .to_string(),
                ),
                sha512: Some(
                    item["hashes"]["sha512"]
                        .as_str()
                        .context("Missing SHA-512")?
                        .to_string(),
                ),
                ..Default::default()
            },
        ));
    }
    ensure!(files.len() == 50);
    let web = Web::new(&session.dir("profile")?)?;
    for pass in 0..3 {
        let output = session.dir(&format!("run-{pass}"))?;
        output.dir("mods")?;
        output.dir("resourcepacks")?;
        measure(&format!("transfer-{pass}"), |j| {
            web.download_many(&output, &files, j)?;
            if pass > 0 {
                ensure!(j.traffic().received == 0, "Unexpected repeat download");
            }
            Ok(())
        })?;
        let mut total = 0;
        for (name, asset) in &files {
            ensure!(
                asset.matches(&output.child(name)?)?,
                "Incorrect file {name}"
            );
            total += asset.size.unwrap();
        }
        println!("PASS {pass} verified={} bytes={total}", files.len());
    }
    Ok(())
}
