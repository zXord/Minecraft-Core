//! A Fabric release tagged for a base version can explicitly allow its
//! patches. Check only verified archives and only stable, numeric targets.
use super::{Release, Result, Value, Web};
use crate::runtime::Runtime;

const MAX_PROBE: u64 = 32 << 20;

pub(super) fn base<'a>(kind: &str, mc: &'a str, loader: &str) -> Option<&'a str> {
    if kind != "mod" || loader != "fabric" || mc.matches('.').count() != 2 {
        return None;
    }
    let version = numeric(mc)?;
    (version[2] != 0).then_some(mc.rsplit_once('.')?.0)
}

#[derive(Clone, Debug)]
pub struct Patch {
    pub(super) mc: String,
    digest: String,
    loader: Rules,
    java: Rules,
}

impl super::History {
    /// A base tag is a reason to inspect a candidate, never proof. Limit
    /// discovery work to a few recent files, with stable builds first. Also
    /// used when browsing all versions, without losing the original groups.
    pub(crate) fn check_patches(
        &mut self,
        web: &Web,
        kind: &str,
        mc: &str,
        loader: &str,
    ) -> Result<()> {
        let Some(base) = base(kind, mc, loader) else {
            return Ok(());
        };
        if self.releases.iter().any(|r| r.supports(mc, loader)) {
            return Ok(());
        }
        let mut candidates = self
            .releases
            .iter_mut()
            .filter(|r| r.supports(base, loader))
            .collect::<Vec<_>>();
        candidates.sort_by_key(|r| r.channel != "release");
        for release in candidates.into_iter().take(3) {
            release.check_patch(web, mc, loader)?;
            if release.supports(mc, loader) {
                break;
            }
        }
        Ok(())
    }
}

impl Patch {
    pub(super) fn covers(&self, file: &Release, mc: &str, loader: &str) -> bool {
        self.mc == mc
            && file.kind == "mod"
            && loader == "fabric"
            && file.artifact.sha512.as_ref() == Some(&self.digest)
    }
}

impl Release {
    pub(super) fn check_patch(&mut self, web: &Web, mc: &str, loader: &str) -> Result<()> {
        let Some(base) = base(&self.kind, mc, loader) else {
            return Ok(());
        };
        if self.supports(mc, loader)
            || !self.supports(base, loader)
            || self.artifact.size.is_none_or(|bytes| bytes > MAX_PROBE)
        {
            return Ok(());
        }
        self.validate()?;
        let Some(bytes) = web.verified_member(&self.artifact, "fabric.mod.json", 2 << 20)? else {
            return Ok(());
        };
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let Ok(meta) = serde_json::from_slice::<Value>(bytes) else {
            return Ok(());
        };
        if meta["schemaVersion"] != 1
            || ["id", "version"]
                .iter()
                .any(|&k| meta[k].as_str().is_none_or(str::is_empty))
            || meta.get("breaks").is_some_and(|b| !b.is_object())
            || !Rules::read(&meta, "minecraft").accepts(mc, true)
        {
            return Ok(());
        }
        self.patch = Some(Box::new(Patch {
            mc: mc.to_owned(),
            digest: self.artifact.sha512.clone().expect("validated SHA-512"),
            loader: Rules::read(&meta, "fabricloader"),
            java: Rules::read(&meta, "java"),
        }));
        Ok(())
    }

    /// When a full runtime is known, the patch evidence must cover the
    /// installed loader and Java as well as the Minecraft version.
    pub(crate) fn supports_runtime(&self, rt: &Runtime) -> bool {
        self.supports(&rt.minecraft_version, &rt.loader_family)
            && self.patch.as_ref().is_none_or(|p| {
                p.loader.accepts(&rt.loader_version, false)
                    && p.java.accepts(&rt.java_major.to_string(), false)
            })
    }
}

#[derive(Clone, Debug)]
struct Rules {
    depends: Option<Value>,
    breaks: Option<Value>,
}

impl Rules {
    fn read(meta: &Value, id: &str) -> Self {
        Self {
            depends: meta["depends"].get(id).cloned(),
            breaks: meta["breaks"].get(id).cloned(),
        }
    }

    fn accepts(&self, version: &str, explicit: bool) -> bool {
        let Some(v) = numeric(version) else {
            return false;
        };
        self.depends.as_ref().map_or(!explicit, |rule| {
            matches_rule(v, rule, explicit) == Some(true)
        }) && self
            .breaks
            .as_ref()
            .is_none_or(|rule| matches_rule(v, rule, false) == Some(false))
    }
}

// Fabric compares missing numeric components as zero. Limit this fallback
// to the numeric subset we can prove. Unknown syntax is not a match, even
// within a negative constraint.
type Version = [u32; 4];
fn numeric(s: &str) -> Option<Version> {
    let mut version = [0; 4];
    for (i, n) in s.split('.').enumerate() {
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *version.get_mut(i)? = n.parse::<i32>().ok()? as u32;
    }
    Some(version)
}

fn matches_rule(v: Version, rule: &Value, explicit: bool) -> Option<bool> {
    let clauses = match rule {
        Value::String(_) => std::slice::from_ref(rule),
        Value::Array(list) if !list.is_empty() && list.len() <= 128 => list,
        _ => return None,
    };
    let mut any = false;
    for clause in clauses {
        let range = clause.as_str()?;
        if range.len() > 512 || range.trim().is_empty() {
            return None;
        }
        let mut all = true;
        let mut constrained = false;
        for term in range.split_ascii_whitespace() {
            if term == "*" {
                continue;
            }
            constrained = true;
            all &= compare(v, term)?;
        }
        any |= all && (constrained || !explicit);
    }
    Some(any)
}

/// Match an installed Fabric library using the same supported predicates as
/// patch discovery. Unknown ranges must not be treated as a positive match.
pub(crate) fn library_matches(version: &str, rule: &Value) -> Option<bool> {
    if rule == "*" {
        return Some(true);
    }
    matches_rule(numeric(version)?, rule, false)
}

fn compare(v: Version, term: &str) -> Option<bool> {
    let op = [">=", "<=", ">", "<", "=", "~", "^"]
        .into_iter()
        .find(|op| term.starts_with(op))
        .unwrap_or("");
    let rhs = &term[op.len()..];
    if let Some((prefix, "x" | "X" | "*")) = rhs.rsplit_once('.') {
        let count = prefix.split('.').count();
        if !matches!(op, "" | "=") || !(1..=2).contains(&count) {
            return None;
        }
        return Some(v[..count] == numeric(prefix)?[..count]);
    }
    let bound = numeric(rhs)?;
    Some(match op {
        ">=" => v >= bound,
        "<=" => v <= bound,
        ">" => v > bound,
        "<" => v < bound,
        "~" => v >= bound && v[..2] == bound[..2],
        "^" => v >= bound && v[0] == bound[0],
        _ => v == bound,
    })
}
