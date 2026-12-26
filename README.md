<h1 align="center"><img src="build-resources/icons/compact.png" width="36" alt=""> Core Launcher</h1>

<p align="center">Play Minecraft Java Edition on Windows, host a world and share a modpack with friends.</p>

<p align="center">
  <a href="https://github.com/zXord/Minecraft-Core/releases/download/v26.12.2/Core-Launcher-Setup-26.12.2.exe"><img src="docs/showcase/download.svg" width="282" alt="Download Core Launcher 26.12.2 for Windows x64"></a>
  <br>
  <a href="https://github.com/zXord/Minecraft-Core/releases/tag/v26.12.2">v26.12.2</a> ·
  <a href="docs/rust-preview.md">Guide</a> ·
  <a href="https://github.com/zXord/Minecraft-Core/issues/new?template=bug_report.yml">Report a bug</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/welcome-night.webp">
  <img src="docs/showcase/welcome-day.webp" width="960" alt="Core Launcher in a snowy mountain valley. Choose Play Minecraft, Join a server or Set up a server.">
</picture>

<p align="center"><sub>In the launcher, the sun and moon follow your local time.</sub></p>

## Get started

Run the `.exe` and choose **Install**. The installer is unsigned, so Windows may show an unknown publisher warning.

To play, sign in with a Microsoft account that owns Java Edition. You can host without a player account.

<details>
<summary><strong>Already have a world or an older installation?</strong></summary>

- **From Minecraft Core** — Back up your worlds, stop your games and servers, then quit Minecraft Core. Choose **Replace** in the installer. Select **Review profiles** when prompted. To import later, use **App settings → General → Import from Minecraft Core**. In 26.12.2, use the top-left profile switcher. Sign in again and ask your host for a fresh invite.
- **Another launcher or server folder** — Set up the same version in a new profile and select [Import data after setup](docs/rust-preview.md#import-game-data-from-another-folder). Choose what to bring over. Core leaves the original folder intact.
- **Moving a client profile** — [Move folder](docs/rust-preview.md#profile-folders) moves your versions, saves, mods and screenshots together.

[Installation, updates and removal](docs/windows-releases.md#install-update-and-uninstall)

</details>

## Play solo or join a public server

Choose **Play Minecraft**, create a profile and select **Install & play**. In Minecraft, choose Singleplayer or enter a server address in Multiplayer.

[Install a modpack](docs/rust-preview.md#personal-modpacks) from Modrinth, GitHub Releases or a local archive. Use **Content** to add mods, shaders and resource packs. On vanilla, choose **Add mod support** to switch to Fabric or Forge.

Press **F2** in Minecraft, then open [Screenshots](docs/rust-preview.md#screenshots) in Core to browse, zoom or copy a picture.

## Play with friends

<p align="center">
  <a href="docs/showcase/server-pack.webp"><img src="docs/showcase/server-pack.webp" width="380" alt="Host choosing the Pinevale 2.4.1 server pack. Core marks the client-only files."></a>
  <a href="docs/showcase/player-ready.webp"><img src="docs/showcase/player-ready.webp" width="380" alt="Player ready to join Oak Hollow with Pinevale 2.4.1 and three players online."></a>
</p>

**Host** — Choose **Set up a server** to create a world or open an existing server. For modpacks, [pair the matching client pack](docs/rust-preview.md#invite-players). Select **Start sharing → Copy invite** and send the link privately. It contains your invite key.

**Player** — Use the same Core Launcher version as your host. Choose **Join a server**, paste the invite and sync the files. Download from the publisher or [directly from the host](docs/rust-preview.md#control-player-downloads) when available.

Core creates a restore point before a [server pack update](docs/rust-preview.md#update-a-hosted-modpack). Accept the suggested settings or open **Review files** to keep individual edits.

> Versions in one profile share your worlds. Back up saves before downgrading or changing mods. Hosts can [schedule backups](docs/rust-preview.md#manage-profiles-content-and-backups) to run only after someone plays.

## Support and development

[Report a bug](https://github.com/zXord/Minecraft-Core/issues/new?template=bug_report.yml) with steps to reproduce it, the error message and your Windows and launcher versions. Issues are public. Leave out invites, addresses, account details and full logs.

<details>
<summary><strong>For developers</strong></summary>

The desktop app and web panel use Rust. The Electron and Svelte sources support upgrade tests. Setup installs `Third-party notices.txt` alongside the app.

[Build from source](docs/rust-preview.md#build) · [Run tests](docs/rust-preview.md#verify) · [Source map](docs/PROJECT_STRUCTURE.md) · [Release process](docs/windows-releases.md#github-actions)

</details>

<sub>Unofficial Minecraft launcher. Not affiliated with or approved by Mojang or Microsoft.</sub>
