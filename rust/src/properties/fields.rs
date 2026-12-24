//! Shared field labels, control types, ranges and grouping for the two
//! Rust property editors. The panel separately filters host-only fields.
use super::Properties;

pub(crate) const CATEGORIES: [(&str, &[&str]); 5] = [
    (
        "Gameplay",
        &[
            "difficulty",
            "gamemode",
            "hardcore",
            "pvp",
            "force-gamemode",
            "allow-nether",
            "allow-flight",
        ],
    ),
    (
        "World",
        &[
            "level-name",
            "level-seed",
            "level-type",
            "generator-settings",
            "generate-structures",
            "spawn-animals",
            "spawn-monsters",
            "spawn-npcs",
            "spawn-protection",
        ],
    ),
    (
        "Network",
        &[
            "server-ip",
            "server-port",
            "max-players",
            "online-mode",
            "white-list",
            "enforce-whitelist",
            "query.port",
            "enable-query",
            "enable-rcon",
            "rcon.port",
            "rcon.password",
            "prevent-proxy-connections",
            "network-compression-threshold",
            "rate-limit",
        ],
    ),
    (
        "Performance",
        &[
            "view-distance",
            "simulation-distance",
            "entity-broadcast-range-percentage",
            "max-tick-time",
            "max-world-size",
            "max-build-height",
            "sync-chunk-writes",
        ],
    ),
    ("Misc", &[]),
];
pub(crate) fn label(key: &str) -> &str {
    match key {
        "pvp" => "PvP",
        "hardcore" => "Hardcore Mode",
        "level-name" => "World Name",
        "level-seed" => "World Seed",
        "motd" => "Server Message",
        "difficulty" => "Difficulty",
        "gamemode" => "Game Mode",
        "max-players" => "Max Players",
        "server-port" => "Server Port",
        "view-distance" => "View Distance",
        "simulation-distance" => "Simulation Distance",
        "online-mode" => "Online Mode (Authentication)",
        "white-list" => "Whitelist Enabled",
        "spawn-animals" => "Spawn Animals",
        "spawn-monsters" => "Spawn Monsters",
        "spawn-npcs" => "Spawn NPCs",
        "spawn-protection" => "Spawn Protection Radius",
        "level-type" => "World Type",
        "generate-structures" => "Generate Structures",
        "generator-settings" => "Generator Settings",
        "enforce-whitelist" => "Enforce Whitelist",
        "max-world-size" => "Max World Size",
        "max-build-height" => "Max Build Height",
        "force-gamemode" => "Force Gamemode",
        "server-ip" => "Server IP",
        "allow-nether" => "Allow Nether",
        "allow-flight" => "Allow Flight",
        "enable-query" => "Enable Query",
        "query.port" => "Query Port",
        "enable-rcon" => "Enable RCON",
        "rcon.port" => "RCON Port",
        "rcon.password" => "RCON Password",
        "max-tick-time" => "Max Tick Time",
        "player-idle-timeout" => "Player Idle Timeout",
        "entity-broadcast-range-percentage" => "Entity Broadcast Range %",
        "sync-chunk-writes" => "Sync Chunk Writes",
        "network-compression-threshold" => "Network Compression Threshold",
        "rate-limit" => "Rate Limit",
        "op-permission-level" => "OP Permission Level",
        "function-permission-level" => "Function Permission Level",
        "prevent-proxy-connections" => "Prevent Proxy Connections",
        "use-native-transport" => "Use Native Transport",
        "enable-jmx-monitoring" => "Enable JMX Monitoring",
        "enable-command-block" => "Enable Command Blocks",
        "snooper-enabled" => "Snooper Enabled",
        "broadcast-console-to-ops" => "Broadcast Console to OPs",
        "broadcast-rcon-to-ops" => "Broadcast RCON to OPs",
        _ => key,
    }
}
pub(crate) fn boolean(key: &str, value: &str) -> bool {
    matches!(
        key,
        "pvp"
            | "hardcore"
            | "online-mode"
            | "white-list"
            | "spawn-animals"
            | "spawn-monsters"
            | "spawn-npcs"
            | "generate-structures"
            | "allow-nether"
            | "enforce-whitelist"
            | "force-gamemode"
            | "enable-query"
            | "enable-rcon"
            | "enable-status"
            | "enable-command-block"
            | "allow-flight"
            | "snooper-enabled"
            | "broadcast-console-to-ops"
            | "broadcast-rcon-to-ops"
            | "sync-chunk-writes"
            | "prevent-proxy-connections"
            | "use-native-transport"
            | "enable-jmx-monitoring"
    ) || matches!(value, "true" | "false")
}
pub(crate) fn range(key: &str) -> Option<std::ops::RangeInclusive<i32>> {
    Some(match key {
        "max-players" => 1..=2000,
        "server-port" => 1..=65535,
        "view-distance" => 3..=32,
        "simulation-distance" => 3..=32,
        "max-build-height" => 64..=256,
        "max-world-size" => 1..=29999984,
        "spawn-protection" => 0..=100,
        "player-idle-timeout" => 0..=60,
        "max-tick-time" => 0..=60000,
        "query.port" => 1025..=65534,
        "rcon.port" => 1025..=65534,
        "entity-broadcast-range-percentage" => 10..=1000,
        "network-compression-threshold" => -1..=1024,
        "op-permission-level" => 1..=4,
        "function-permission-level" => 1..=4,
        "rate-limit" => 0..=1000,
        _ => return None,
    })
}
pub(crate) fn choices(key: &str) -> &'static [&'static str] {
    match key {
        "difficulty" => &["peaceful", "easy", "normal", "hard"],
        "gamemode" => &["survival", "creative", "adventure", "spectator"],
        "level-type" => &["default", "flat", "largeBiomes", "amplified", "buffet"],
        _ => &[],
    }
}

pub(crate) fn confidential(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["password", "secret", "token"]
        .iter()
        .any(|s| key.contains(s))
}
pub(crate) fn rows(props: &Properties, filter: &str) -> Vec<(usize, Vec<String>)> {
    let mut result = Vec::new();
    for (index, (_, group)) in CATEGORIES.iter().enumerate() {
        let allowed = |key: &str| {
            let Some(value) = props.get(key) else {
                return false;
            };
            filter.is_empty()
                || key.to_lowercase().contains(filter)
                || label(key).to_lowercase().contains(filter)
                || (!confidential(key) && value.to_lowercase().contains(filter))
        };
        let keys: Vec<String> = if group.is_empty() {
            props
                .entries()
                .keys()
                .filter(|key| {
                    allowed(key)
                        && !CATEGORIES
                            .iter()
                            .any(|(_, members)| members.contains(&key.as_str()))
                })
                .cloned()
                .collect()
        } else {
            group
                .iter()
                .filter(|key| allowed(key))
                .map(|key| key.to_string())
                .collect()
        };
        if !keys.is_empty() {
            result.push((index, keys));
        }
    }
    result
}
