//! Forge and NeoForge can defer the displayed version to the JAR manifest.
//! A local import made by an older launcher can have the marker in its index.
use crate::archive;
use serde_json::Value;

const JAR_VERSION: &str = "${file.jarVersion}";

/// An older host may retain the previous ZIP's version in its project name.
/// Only shorten an explicit release label when the file and the recorded
/// version agree. Numbers in project names and user labels stay intact.
pub(crate) fn asset_name<'a>(data: &'a Value, file: &str) -> Option<&'a str> {
    let title = data["name"].as_str().filter(|s| !s.is_empty())?;
    if data["source"].as_str().is_some_and(|v| v != "modrinth")
        || data["beforeManualMatch"].is_object()
        || ["projectId", "versionId"]
            .iter()
            .any(|k| data[*k].as_str().is_none_or(str::is_empty))
    {
        return Some(title);
    }
    Some(archive_title(
        title,
        file,
        recorded(data).unwrap_or_default(),
    ))
}

pub(super) fn archive_title<'a>(title: &'a str, file: &str, version: &str) -> &'a str {
    use regex::Regex;
    use std::sync::LazyLock;
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(.+?)[ _-]+(release|version|v)[ _-]*([0-9]+(?:\.[0-9]+)*)$").unwrap()
    });
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:(?:release|version|v)[ _-]*)?([0-9]+(?:\.[0-9]+)*)(?:$|[ _+-])")
            .unwrap()
    });
    if let Some((stem, ext)) = file.rsplit_once('.')
        && ext.eq_ignore_ascii_case("zip")
        && let Some(previous) = LABEL.captures(title)
        && let Some(current) = LABEL.captures(stem)
        && previous[1].eq_ignore_ascii_case(&current[1])
        && previous[2].eq_ignore_ascii_case(&current[2])
        && previous[3] != current[3]
        && let Some(number) = NUMBER.captures(version)
        && number[1] == current[3]
    {
        return previous.get(1).unwrap().as_str();
    }
    title
}

#[test]
fn pack_titles_preserve_project_numbers_manual_names_and_ambiguous_matches() {
    use serde_json::json;
    let file = "Alpine 32x - Release 12.zip";
    let mut data = json!({"source":"modrinth", "projectId":"sample", "versionId":"winter",
        "versionNumber":"Release-12-Winter", "name":"Alpine 32x - Release 1"});
    assert_eq!(asset_name(&data, file), Some("Alpine 32x"));
    for name in [
        "Alpine 32x",
        "Alpine 32x - Release 12",
        "Other 32x - Release 1",
        "Alpine 32x V2",
        "Alpine 32x 2020",
    ] {
        data["name"] = name.into();
        assert_eq!(asset_name(&data, file), Some(name));
    }
    let old = "Alpine 32x - Release 1";
    data["name"] = old.into();
    assert_eq!(asset_name(&data, "Alpine 32x - Release 2.zip"), Some(old));
    assert_eq!(asset_name(&data, "Alpine 32x - Release 12.jar"), Some(old));
    data["source"] = "manual".into();
    assert_eq!(asset_name(&data, file), Some(old));
    data["source"] = "modrinth".into();
    data["beforeManualMatch"] = json!({});
    assert_eq!(asset_name(&data, file), Some(old));
}

pub(crate) fn recorded(data: &Value) -> Option<&str> {
    data["versionNumber"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != JAR_VERSION)
}

pub(super) fn forge(declared: String, jar: &mut archive::Metadata) -> String {
    if declared != JAR_VERSION {
        return declared;
    }
    // Missing or unreadable optional metadata should leave the version
    // unknown while retaining the name, providers and dependency information.
    jar.member("META-INF/MANIFEST.MF", 1 << 20)
        .ok()
        .flatten()
        .and_then(|data| implementation_version(&data))
        .unwrap_or_default()
}

fn implementation_version(mut data: &[u8]) -> Option<String> {
    const HEADER: &[u8] = b"Implementation-Version: ";
    let mut version: Option<Vec<u8>> = None;
    // The first empty line ends the main section. Attributes on bundled
    // entries are unrelated. Join continued bytes before decoding UTF-8.
    while !data.is_empty() {
        let end = data
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))
            .unwrap_or(data.len());
        let (line, rest) = data.split_at(end);
        if line.is_empty() {
            break;
        }
        data = rest
            .strip_prefix(b"\r\n")
            .unwrap_or_else(|| rest.get(1..).unwrap_or_default());
        if let Some(value) = &mut version {
            let Some(part) = line.strip_prefix(b" ") else {
                break;
            };
            value.extend_from_slice(part);
        } else if let Some((key, value)) = line.split_at_checked(HEADER.len())
            && key.eq_ignore_ascii_case(HEADER)
        {
            version = Some(value.to_vec());
        }
    }
    let value = String::from_utf8(version?).ok()?;
    let text = value.trim();
    (!text.is_empty() && text != JAR_VERSION && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}
