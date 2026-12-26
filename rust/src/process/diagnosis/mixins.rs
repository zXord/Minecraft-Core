//! Best-effort attribution for failures that only name a Minecraft class.
//! Never load code. Only inspect matching mixins in enabled server JARs.
use super::{Root, label};
use crate::archive::Metadata;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

struct Budget {
    until: Instant,
    bytes: usize,
    entries: usize,
}

impl Budget {
    fn exhausted(&self) -> bool {
        self.bytes == 0 || self.entries == 0 || Instant::now() >= self.until
    }

    fn member(&mut self, jar: &mut Metadata, file: &str) -> Option<Vec<u8>> {
        if self.exhausted() || file.len() > 512 {
            return None;
        }
        self.entries -= 1;
        let bytes = jar.member(file, self.bytes.min(512 * 1024) as u64).ok()??;
        self.bytes -= bytes.len();
        Some(bytes)
    }

    fn json(&mut self, jar: &mut Metadata, file: &str) -> Option<Value> {
        serde_json::from_slice(&self.member(jar, file)?).ok()
    }
}

fn configs(data: &Value) -> impl Iterator<Item = &str> {
    data["mixins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["environment"] != "client")
        .filter_map(|v| v.as_str().or_else(|| v["config"].as_str()))
}

fn candidate(
    jar: &mut Metadata,
    target: &str,
    descriptor: &[u8],
    budget: &mut Budget,
) -> Option<(String, bool)> {
    let data = budget.json(jar, "fabric.mod.json")?;
    if data["environment"] == "client" {
        return None;
    }
    let name = ["name", "id"]
        .iter()
        .find_map(|&key| label(data[key].as_str()?))?;
    let mut found = false;
    for config in configs(&data).take(32) {
        let Some(mix) = budget.json(jar, config) else {
            continue;
        };
        let package = mix["package"].as_str().unwrap_or_default();
        if package.len() > 256 {
            continue;
        }
        for class in ["mixins", "server"]
            .iter()
            .filter_map(|&k| mix[k].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .take(4096)
        {
            // Other mixins often reference the same type in method signatures.
            // Require a matching class name as well as the target descriptor.
            if class.len() > 256 || !class.rsplit('.').next()?.contains(target) {
                continue;
            }
            let path = format!("{}.{}", package, class)
                .trim_start_matches('.')
                .replace('.', "/")
                + ".class";
            let Some(bytes) = budget.member(jar, &path) else {
                continue;
            };
            let contains = |key: &[u8]| bytes.windows(key.len()).any(|w| w == key);
            if !bytes.starts_with(b"\xca\xfe\xba\xbe")
                || !contains(b"Lorg/spongepowered/asm/mixin/Mixin;")
                || !contains(descriptor)
            {
                continue;
            }
            found = true;
            if contains(b"Lorg/spongepowered/asm/mixin/injection/Redirect;") {
                return Some((name, true));
            }
        }
    }
    found.then_some((name, false))
}

pub(super) fn suspects(root: &Root, target: &str, redirect: bool) -> Vec<String> {
    let mut budget = Budget {
        until: Instant::now() + Duration::from_millis(1500),
        entries: 6000,
        bytes: 24 << 20,
    };
    let simple = target.rsplit('.').next().unwrap_or_default();
    if simple.is_empty() {
        return vec![];
    }
    let descriptor = format!("L{};", target.replace('.', "/"));
    let Some(entries) = root
        .child("mods")
        .ok()
        .and_then(|path| path.read_dir().ok())
    else {
        return vec![];
    };
    let mut names = BTreeSet::new();
    for (i, file) in entries.enumerate() {
        // Incomplete scans must never pick a winner based on directory order.
        if i >= 2048 || budget.exhausted() {
            return vec![];
        }
        let Ok(entry) = file else {
            return vec![];
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.to_ascii_lowercase().ends_with(".jar") {
            continue;
        }
        let Ok(path) = root.child(&format!("mods/{name}")) else {
            continue;
        };
        if !path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 256 << 20)
        {
            continue;
        }
        if let Ok(mut jar) = Metadata::open(&path)
            && let Some((name, has_redirect)) =
                candidate(&mut jar, simple, descriptor.as_bytes(), &mut budget)
            && (!redirect || has_redirect)
        {
            names.insert(name);
        }
    }
    if budget.exhausted() {
        return vec![];
    }
    names.into_iter().collect()
}
