use anyhow::{Result, ensure};
use minecraft_core::{properties::Properties, storage::Root};
use std::fs;

// Only used on a temporary server. Keep it on loopback with Minecraft authentication enabled.
pub(super) fn private_world(server: &Root, port: u16) -> Result<()> {
    let mut properties = Properties::load(server)?;
    properties.network(port, true)?;
    for (name, value) in [
        ("online-mode", "true"),
        ("enforce-secure-profile", "true"),
        ("enable-query", "false"),
        ("enable-rcon", "false"),
        ("view-distance", "3"),
        ("simulation-distance", "3"),
    ] {
        properties.set(name, value)?;
    }
    properties.save(server)?;
    ensure!(Properties::load(server)?.get("server-ip") == Some("127.0.0.1"));
    Ok(())
}

pub(super) fn quiet_client(player: &Root) -> Result<()> {
    let options = player.child("options.txt")?;
    let mut original = if options.try_exists()? {
        fs::read_to_string(&options)?
    } else {
        String::new()
    };
    if !original.is_empty() && !original.ends_with('\n') {
        original.push('\n');
    }
    original.push_str("soundCategory_master:0.0\noverrideWidth:640\noverrideHeight:360\nrenderDistance:3\nsimulationDistance:5\nmaxFps:30\nfullscreen:false\nonboardAccessibility:false\n");
    fs::write(options, original)?;
    Ok(())
}
