use std::collections::VecDeque;

/// Loader stack traces often end with dozens of frames that say nothing
/// about the failing mod. Only use the loader's exception attribution.
fn mod_name(line: &str) -> Option<&str> {
    let name = if line.contains("Could not execute entrypoint") {
        line.split_once("provided by '")?.1.split_once('\'')?.0
    } else if line.contains("Mixin") && line.contains("Exception") {
        line.split_once(" from mod ")?.1.split_whitespace().next()?
    } else {
        return None;
    };
    (name.len() <= 64
        && name.as_bytes().first()?.is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)))
    .then_some(name)
}

pub(super) fn failure(lines: &VecDeque<String>) -> String {
    let mut client = false;
    let mut cause = None;
    let mut error = None;
    let mut missing = Vec::new();
    for line in lines.iter().rev().take(400) {
        let line = line.trim();
        if line.starts_with("at ") || line.starts_with("...") || line.is_empty() {
            continue;
        }
        let text = crate::diagnostics::scrub(line);
        if text != line {
            continue;
        }
        // Fabric prints the actionable dependency IDs after its generic
        // exception. Only quote IDs, never arbitrary installation instructions.
        if let Some((id, _)) = line
            .strip_prefix("- Install ")
            .and_then(|s| s.split_once(','))
            && (2..=64).contains(&id.len())
            && id.as_bytes()[0].is_ascii_lowercase()
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        {
            missing.push(id);
        }
        if line.contains(
            "net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible",
        ) && !missing.is_empty()
        {
            let mut ids = Vec::new();
            for id in missing.into_iter().rev() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            let last = ids.pop().unwrap();
            return if ids.is_empty() {
                format!("Fabric is missing {last}.")
            } else if ids.len() >= 4 || ids.iter().map(|s| s.len()).sum::<usize>() > 120 {
                format!(
                    "Fabric is missing {} dependencies, including {} and {}.",
                    ids.len() + 1,
                    ids[0],
                    ids[1]
                )
            } else {
                format!("Fabric is missing {} and {last}.", ids.join(", "))
            };
        }
        if line.contains("Cannot load class") && line.contains("environment type SERVER") {
            client = true;
        }
        if let Some(name) = mod_name(line) {
            return if client {
                format!(
                    "{name} tried to load client code. Check the server pack for player-only mods."
                )
            } else {
                format!(
                    "Startup failed while loading {name}. Check that mod’s server compatibility and dependencies."
                )
            };
        }
        if line.contains("Failed to start the minecraft server") {
            break;
        }
        if let Some(detail) = line.strip_prefix("Caused by: ") {
            if !detail.contains(" from mod ") {
                cause.get_or_insert(detail);
            }
        } else if line.contains("/ERROR]") || line.contains("Exception: ") {
            error.get_or_insert(line);
        }
    }
    cause
        .or(error)
        .unwrap_or("Check the pack’s server requirements and Java version.")
        .chars()
        .take(240)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn explain(lines: &[&str]) -> String {
        let mut log: VecDeque<_> = lines.iter().map(|s| s.to_string()).collect();
        log.extend((0..18).map(|i| format!("    at knot/loader.Launch.start(Launch.java:{i})")));
        failure(&log)
    }

    #[test]
    fn points_to_the_failing_mod_above_the_stack_frames() {
        let message = explain(&[
            "[main/ERROR]: Failed to start the minecraft server",
            "Caused by: org.spongepowered.asm.mixin.transformer.throwables.MixinPreProcessorException: Attach error for macos_input_fixes.mixins.json:MouseMixin from mod macos_input_fixes during activity: [Transform]",
            "Caused by: java.lang.ClassNotFoundException: com.hamarb123.macos_input_fixes.ModOptions",
        ]);
        assert!(message.contains("macos_input_fixes"), "{message}");
        assert!(!message.contains("Launch.java"));
        let message = explain(&[
            "java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'miningspeedtooltips' at 'toni.Init'!",
            "Caused by: java.lang.RuntimeException: Cannot load class net.fabricmc.fabric.api.client.item.v1.ItemTooltipCallback in environment type SERVER",
        ]);
        assert!(
            message.contains("miningspeedtooltips") && message.contains("client"),
            "{message}"
        );
    }

    #[test]
    fn fabric_lists_missing_dependencies_instead_of_a_generic_exception() {
        let header = "net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!";
        let message = explain(&[
            "\t - Install unrelated, any version.",
            "[main/ERROR]: Incompatible mods found!",
            header,
            "\t - Install athena, version 3.1.1 or later.",
            "\t - Install s_lib, any version between 4.1.0 (inclusive) and 5 (exclusive).",
            "\t - Install modmenu, any version.",
            "\t - Install simplytooltips, any version.",
            "\t - Install s_lib, version 4.1.0 or later.",
            "\t - Mod 'Chipped' (chipped) 3.0.7 requires version 3.1.1 or later of athena, which is missing!",
        ]);
        assert_eq!(
            message,
            "Fabric is missing athena, s_lib, modmenu and simplytooltips."
        );
        assert!(!explain(&["- Install stray, any version."]).contains("stray"));
        let message = explain(&[
            header,
            "- Install ../path, any version.",
            "- Install token=private, any version.",
            "- Install valid_name, any version.",
        ]);
        assert_eq!(message, "Fabric is missing valid_name.");
        let mut lots = vec![header];
        lots.extend([
            "- Install one, any version.",
            "- Install two, any version.",
            "- Install three, any version.",
            "- Install four, any version.",
            "- Install five, any version.",
        ]);
        assert_eq!(
            explain(&lots),
            "Fabric is missing 5 dependencies, including one and two."
        );
    }

    #[test]
    fn no_false_blame_from_a_warning_or_private_output() {
        let message = explain(&[
            "[main/WARN]: a warning from mod innocent",
            "Caused by: java.net.BindException: Address already in use",
            "Caused by: token=never-share-this",
        ]);
        assert!(message.contains("Address already in use"), "{message}");
        assert!(!message.contains("innocent") && !message.contains("never-share-this"));
        assert!(!explain(&["Caused by: Mixin from mod ../../foo"]).contains("../"));
        assert!(explain(&[&format!("Caused by: {}", "x".repeat(3000))]).len() < 600);
    }
}
