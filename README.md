<p align="center"><img src="icon.png" width="112" alt="" /></p>

# Core Launcher

Play Minecraft Java Edition, install a modpack or run a server for friends on Windows.

**[Download for Windows x64](https://github.com/zXord/Minecraft-Core/releases/download/v26.12.2/Core-Launcher-Setup-26.12.2.exe)** · [What’s new in 26.12.2](https://github.com/zXord/Minecraft-Core/releases/tag/v26.12.2) · [User guide](docs/rust-preview.md) · [Report a bug](https://github.com/zXord/Minecraft-Core/issues/new?template=bug_report.yml)

Unofficial Minecraft launcher. Not affiliated with or approved by Mojang or Microsoft.

## Get started

Download **Core-Launcher-Setup-26.12.2.exe** and choose **Install**. The installer is unsigned, so Windows may show an unknown publisher warning. You only need the installer. The other release files are for automatic updates.

| Choose | What you can do |
| --- | --- |
| **Play Minecraft** | Start a personal game, install and edit a modpack, or open Multiplayer in Minecraft. No server address required. |
| **Join a server** | Paste a Core Launcher invite, review the host’s files and install the matching versions. |
| **Set up a server** | Create a server, open one you already have or install a server pack. Manage players, the console and backups. |

To play or join, sign in with a Microsoft account that owns Java Edition. You can manage a server without signing in as a player.

## Upgrading from Minecraft Core

1. Back up your worlds and stop running games and servers.
2. In Minecraft Core 26.6.1, select **Check for Updates** in App Settings. Alternatively, close the old app and run the installer above.
3. Choose **Replace**. Setup keeps your game folders in place. Open **Core Launcher** from Start and sign in again.
4. Open the top-left profile switcher and choose **Import from Minecraft Core**. Add each client or server you want to keep using. If the old list is missing, use **Open existing** or **Open existing server**. Ask the host for a fresh invite.

Core Launcher keeps a separate profile list, account store and settings. [Installation, upgrades and removal](docs/windows-releases.md#install-update-and-uninstall) explains what happens to your files.

## Mods and worlds

- In a personal vanilla profile, choose **Content → Add mod support** to enable Fabric or Forge for your current Minecraft version. For shaders, install a compatible shader mod too.
- [Install a personal modpack](docs/rust-preview.md#personal-modpacks) from Modrinth, GitHub Releases or a local archive. Use **Content → Mods** to add, disable, update or remove mods.
- [Invite players](docs/rust-preview.md#invite-players) and [choose where shared files come from](docs/rust-preview.md#control-player-downloads). Your players can see the download source and speed.
- Open **Profile settings → Game files** to change Minecraft versions or switch between releases of a personal modpack. **Versions in the same profile share your worlds.** Back up saves before downgrading or changing mods. Use a separate profile for separate worlds.

## Support

[Contact zXord through the public issue form](https://github.com/zXord/Minecraft-Core/issues/new?template=bug_report.yml). Include your Windows and launcher versions, what you tried and the error message. Keep invites, account details, private server addresses and full logs out of public reports.

## Development

The Windows desktop, game launcher, services and browser panel are built in Rust. The Electron and Svelte sources are retained for reference and upgrade tests.

[Build from source](docs/rust-preview.md#build) · [Run the tests](docs/rust-preview.md#verify) · [Project structure](docs/PROJECT_STRUCTURE.md) · [Release workflow](docs/windows-releases.md#github-actions)
