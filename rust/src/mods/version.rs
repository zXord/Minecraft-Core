//! Forge and NeoForge can defer the displayed version to the JAR manifest.
//! A local import made by an older launcher can have the marker in its index.
use crate::archive;
use serde_json::Value;

const JAR_VERSION: &str = "${file.jarVersion}";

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
