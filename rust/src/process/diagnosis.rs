//! Keep small, structured evidence from this child only. Log lines can contain
//! chat, paths and secrets. Don't forward a raw exception as an explanation.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerIssue {
    Unknown,
    Mods,
    Mixin,
    Port,
    Memory,
    Java,
    WorldLock,
    CloudLinks,
    Storage,
    Eula,
}

#[derive(Clone, Debug)]
pub struct ServerFailure {
    pub startup: bool,
    pub issue: ServerIssue,
    pub reason: String,
    pub hint: &'static str,
}

use super::Root;
mod mixins;

impl ServerFailure {
    pub fn title(&self) -> &'static str {
        if self.startup {
            "Server couldn't start"
        } else {
            "Server stopped unexpectedly"
        }
    }

    pub fn summary(&self) -> String {
        format!("{}. {} {}", self.title(), self.reason, self.hint)
    }
}

#[derive(Clone, Default, Debug)]
pub(super) struct Trace {
    pub(super) fatal: bool,
    issue: Option<ServerIssue>,
    dependency: Option<(String, String)>,
    target: Option<String>,
    named: Option<String>,
    redirect: bool,
}

fn label(text: &str) -> Option<String> {
    let name = text.trim();
    (name.len() <= 64
        && !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " _-.+&()[]'!".contains(c)))
    .then(|| name.to_owned())
}

fn dependency(text: &str) -> Option<(String, String)> {
    let rest = text
        .trim_start_matches([' ', '-', '\t'])
        .strip_prefix("Mod '")?;
    let (name, rest) = rest.split_once("' (")?;
    let (_, requirement) = rest.split_once(" requires ")?;
    let (_, rest) = requirement.split_once("mod '")?;
    let (library, _) = rest.split_once("' (")?;
    Some((label(name)?, label(library)?))
}

impl Trace {
    pub(super) fn observe(&mut self, source: &str, msg: &str) {
        use ServerIssue::*;
        let text = msg.trim();
        // Recognize server errors across vanilla, Fabric and Forge loggers.
        // Never interpret a logger prefix inside a player's message.
        let error = !source.is_empty()
            && (source.ends_with("/ERROR")
                || source.contains("/ERROR] [")
                || source.ends_with("/FATAL")
                || source.contains("/FATAL] ["));
        if error
            && matches!(
                text,
                "Failed to start the minecraft server"
                    | "Failed to start the Minecraft server"
                    | "Encountered an unexpected exception"
                    | "An exception occurred starting the server"
            )
        {
            self.fatal = true;
        }
        if text.starts_with("You need to agree to the EULA in order to run the server") {
            self.issue = Some(Eula);
        }
        if text == "**** FAILED TO BIND TO PORT!" {
            self.issue = Some(Port);
        }
        if !source.is_empty() && !error {
            return;
        }
        if text.contains("Incompatible mods found!")
            || text.contains("Incompatible mod set!")
            || text.starts_with("Missing or unsupported mandatory dependencies")
        {
            self.issue.get_or_insert(Mods);
        }
        if self.dependency.is_none()
            && let Some(pair) = dependency(text)
        {
            self.issue.get_or_insert(Mods);
            self.dependency = Some(pair);
        }
        let cause = text.strip_prefix("Caused by: ").unwrap_or(text);
        if cause.starts_with("java.net.BindException:") {
            self.issue = Some(Port);
        } else if matches!(
            cause.strip_prefix("java.lang.OutOfMemoryError: "),
            Some("Java heap space" | "GC overhead limit exceeded")
        ) || cause.starts_with("Could not reserve enough space for object heap")
            || cause.starts_with("Invalid maximum heap size:")
        {
            self.issue = Some(Memory);
        } else if cause.starts_with("java.lang.UnsupportedClassVersionError:")
            || cause.contains("has been compiled by a more recent version of the Java Runtime")
        {
            self.issue = Some(Java);
        } else if cause.contains("DirectoryLock$LockException:")
            || (cause.contains("session.lock") && cause.contains("already locked"))
        {
            self.issue = Some(WorldLock);
        } else if (cause.starts_with("java.nio.file.FileSystemException:")
            || cause.starts_with("net.minecraft.util.filefix.AbortedFileFixException:"))
            && cause.contains(
                "cloud operation cannot be performed on a file with incompatible hardlinks",
            )
        {
            self.issue = Some(CloudLinks);
        } else if cause.contains("No space left on device")
            || cause.contains("There is not enough space on the disk")
        {
            self.issue = Some(Storage);
        }
        if self.target.is_none()
            && let Some((_, rest)) = cause.split_once("Mixin transformation of ")
            && let Some((path, _)) = rest.split_once(" failed")
            && path.len() <= 220
            && !path.is_empty()
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._$/".contains(&b))
        {
            self.target = Some(path.replace('/', "."));
        }
        if self.named.is_none()
            && (cause.contains("Mixin") || cause.contains(".mixins.json:"))
            && let Some((_, rest)) = cause
                .split_once("from mod ")
                .or_else(|| cause.split_once("Mixin apply for mod "))
            && let Some(name) = rest.split_whitespace().next()
        {
            self.named = label(name);
        }
        self.redirect |=
            text.starts_with("at ") && text.contains(".FactoryRedirectWrapperMixinTransformer.");
    }

    pub(super) fn explain(&self, root: &Root, startup: bool) -> ServerFailure {
        use ServerIssue::*;
        let issue = self.issue.unwrap_or_else(|| {
            if self.target.is_some() || self.named.is_some() {
                Mixin
            } else {
                Unknown
            }
        });
        let (reason, hint) = match issue {
            Mixin => {
                let reason = if let Some(name) = &self.named {
                    format!("The loader reported a failed mixin from {name}.")
                } else if let Some(target) = &self.target {
                    let class = target.rsplit('.').next().unwrap_or(target);
                    match mixins::suspects(root, target, self.redirect).as_slice() {
                        [one] => format!("Likely conflict with {one} while modifying {class}."),
                        [a, b] => {
                            format!("{a} and {b} both modify {class}, where the error occurred.")
                        }
                        _ => format!("A mod failed while modifying {class}."),
                    }
                } else {
                    "A mod failed to load.".into()
                };
                (
                    reason,
                    "Check the mod loader version or undo the last mod update.",
                )
            }
            Mods => (
                match &self.dependency {
                    Some((name, library)) => {
                        format!("{name} needs a compatible version of {library}.")
                    }
                    None => "The mod loader reported incompatible mods.".into(),
                },
                "Check required mods and their versions.",
            ),
            Port => (
                "Minecraft couldn't bind to its network port.".into(),
                "Check for another server or choose a different port.",
            ),
            Memory => (
                "Java couldn't allocate enough memory.".into(),
                "Check the server's RAM limit and available memory.",
            ),
            Java => (
                "The installed Java version is incompatible.".into(),
                "Check the Java version required by Minecraft and your mods.",
            ),
            WorldLock => (
                "Another process has this world open.".into(),
                "Close the other game or server before trying again.",
            ),
            CloudLinks => (
                "The cloud sync folder blocked a hard link Minecraft needs.".into(),
                "Let sync finish, then repair the server files and retry. Core uses a local copy for supported world upgrades.",
            ),
            Storage => (
                "The server ran out of disk space.".into(),
                "Free some space on the server drive and try again.",
            ),
            Eula => (
                "Minecraft needs the server EULA to be accepted.".into(),
                "Review the server EULA before starting.",
            ),
            Unknown => (
                if startup {
                    "Minecraft exited before the server was ready."
                } else {
                    "Minecraft exited without a normal shutdown."
                }
                .into(),
                "Check the server log for the first error.",
            ),
        };
        ServerFailure {
            startup,
            issue,
            reason,
            hint,
        }
    }
}

#[cfg(test)]
mod tests;
