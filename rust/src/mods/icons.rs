//! Read the path while the mod metadata is already open. The image itself
//! is read lazily by a thumbnail worker, directly from the installed JAR.
use super::*;
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct Source {
    root: Root,
    jar: String,
    member: String,
}

impl Source {
    pub(crate) fn read(&self) -> Option<Vec<u8>> {
        let file = self.root.child(&self.jar).ok()?;
        archive::member(&file, &self.member, 2 << 20).ok().flatten()
    }
}

impl Item {
    pub(super) fn parsed_details(&self) -> Metadata {
        let mut info = self.info.clone();
        // locate_icon moved the member name to the lazy image source. A
        // fresh listing must resolve it against the *current* JAR path.
        if let Some(source) = &self.installation.icon {
            info.icon = Some(source.member.clone());
        }
        info
    }

    pub(crate) fn mod_icon(&self) -> Option<Arc<Source>> {
        self.installation.icon.clone()
    }

    pub(super) fn locate_icon(&mut self, root: &Root, jar: impl FnOnce() -> String) {
        if let Some(member) = self.info.icon.take() {
            self.installation.icon = Some(Arc::new(Source {
                root: root.clone(),
                jar: jar(),
                member,
            }));
        }
    }
}

pub(super) fn member(path: &str) -> Option<String> {
    let path = path.strip_prefix('/').unwrap_or(path);
    if path.len() > 512 || crate::storage::relative(path).is_err() {
        return None;
    }
    let (_, ext) = path.rsplit_once('.')?;
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "webp" | "jpg" | "jpeg"
    )
    .then(|| path.to_owned())
}

pub(super) fn from_json(metadata: &Value) -> Option<String> {
    for icon in [
        &metadata["icon"],
        &metadata["metadata"]["icon"],
        &metadata["logoFile"],
    ] {
        if let Some(single) = icon.as_str().and_then(member) {
            return Some(single);
        }
        if let Some(choices) = icon.as_object() {
            // Prefer a small high-DPI source. Fall back to the largest
            // smaller size instead of decoding the highest resolution.
            if let Some((_, name)) = choices
                .iter()
                .filter_map(|(size, value)| {
                    let n = size.parse::<u32>().ok()?;
                    let key = if n >= 64 { (0, n) } else { (1, 64 - n) };
                    Some((key, member(value.as_str()?)?))
                })
                .min_by_key(|(k, _)| *k)
            {
                return Some(name);
            }
        }
    }
    None
}
