# From modpack download to server startup

Windows x64 · Rust 26.11.1 · 21 December 2026

> **Historical server test at `0f5ea37`.** For the time from requesting a player download to **Ready**, see the [client installation results](player-installation.md). The Better MC and Prominence II server runs below used adjusted file sets. The current installer no longer applies the release-specific changes used here. The original numbers remain for reference.

We measured the time between requesting a specific pack version and receiving a valid Minecraft server status response after startup. Each timed run used a new instance, an empty download cache and a new world. These are measurements on one PC and connection.

## Server ready, in seconds

Each number is the median of three runs. The first three rows used the same installed Java 21. Prominence II used the same installed Java 17 across the three tools, with four quest mods ready in a local folder. The last row includes downloading a game runtime with each launcher.

| Pack | Server mods | Minecraft Core | ATLauncher | mrpack-install |
| --- | ---: | ---: | ---: | ---: |
| [Adrenaline](https://modrinth.com/modpack/adrenaline/version/MXo2uAuA) | 19 | 26.9 | 38.1 | 30.8 |
| [Cobblemon Fabric 1.8.4](https://modrinth.com/modpack/cobblemon-fabric/version/YQpPe5Iu) | 34 | 61.3 | 70.0 | 70.9 |
| [Better MC BMC3 v30, matched exclusions](https://modrinth.com/modpack/NHUidpfR/version/OdTbhRit) | 225 | 69.5 | 90.8 | 83.3 |
| [Prominence II v4.2.0, matched fixes](https://modrinth.com/modpack/prominence-2-fabric/version/yeYyzK5M) | 380 | 144.3 | 195.0 | 210.7 |
| Adrenaline including Java | 19 | 30.3 | 44.6 | Requires Java |

Better MC originally failed in all three tools. The benchmark build offered the 67 server exclusions described below. We matched those exclusions in both comparison tools before timing the resulting 225-mod pack.

The independent [TerraFirmaGreg 0.13.21](https://github.com/TerraFirmaGreg-Team/Modpack-Modern/releases/tag/0.13.21) test used the author’s GitHub server archive and Forge on Minecraft 1.20.1. Core fetched GitHub metadata and opened the 646,486,897-byte archive in 17.4 s, completed preparation including Java at 58.6 s, then spent 87.1 s starting the server. It answered after **145.7 s**. All 222 server mods were present. After saving the world and stopping cleanly, 4,106 of 4,254 files matched exactly. The other 148 were editable settings. Runtime verification passed. This was one independent test. The other two test paths used Modrinth imports, so this archive has no comparable result in their columns.

## From the desktop to a live game

We used separate host and player profiles with empty caches on the same PC. The tests exercised the Rust interface using pointer and keyboard events. The desktop installed and started the server, paired the player pack without stopping it and copied the full invite. We restarted the private server once for the offline guest. The player installed the matching pack from its public source and joined for 60 seconds.

Each row is one run. The times include navigation, the offline restart and game launch. The host had 4 GiB. Both clients had 8 GiB. Microsoft sign-in and real-world network latency between PCs were outside these tests.

The GitHub run selected the TerraFirmaGreg server archive and paired its MultiMC client. For Prominence, the test pinned v4.2.0 in the Modrinth picker. It passed a folder containing the four original quest files to the app on each side, in place of the Windows file dialog. The time to obtain those files separately is excluded.

Elapsed seconds from each desktop test start. The two most recent checks used the same Rust revision.

| Pack | Server ready | Invite copied | Player setup ready | Guest joined |
| --- | ---: | ---: | ---: | ---: |
| TerraFirmaGreg · GitHub | 143.151 | 167.931 | 266.313 | 346.152 |
| Prominence II · Modrinth | 147.311 | 154.223 | 255.354 | 355.851 |
| TerraFirmaGreg · earlier run | 178.265 | 197.565 | 305.096 | 421.109 |

Both new runs ended cleanly. The app verified 4,254 server and 16,370 player files for TerraFirmaGreg and restored the original voice chat settings. With Prominence the app verified 7,895 server and 8,071 player files, including 380 server mods and 470 player mods. The four separate downloads remained unchanged.

A prior TerraFirmaGreg run logged an exception while saving points of interest. Repeat saves passed. Its cause remains unknown, so keep independent world backups.

## Prominence II with a player

[Prominence II v4.2.0](https://modrinth.com/modpack/prominence-2-fabric/version/yeYyzK5M) · Modrinth version `yeYyzK5M` · archive SHA-256 `0cd05d1b7eaa12bb1f877b32e5b0fdd2dffa91ff98a4789a2b714550a8687dfb`

The release failed with its original 374 server mods in Core and mrpack-install. Three common libraries were excluded from the server and Forge Config Screens depended on the player-only Mod Menu. The benchmark build added Athena, S-Lib and Simply Tooltips from the release index and skipped Forge Config Screens. It offered this option only for the tested archive and saved the selection for repair.

A server with those 376 mods started, but the 466-mod player crashed twice before the pack could show its download instructions. Create Questing tried to load a missing FTB Library class. The benchmark build linked to four publisher pages, checked the original files locally and kept verified copies for reuse. Each player supplied their own files. The setup and invite did not distribute them.

The four files are [FTB Quests 2001.4.18](https://www.curseforge.com/minecraft/mc-mods/ftb-quests-fabric/files/7608803), [FTB Library 2001.2.12](https://www.curseforge.com/minecraft/mc-mods/ftb-library-fabric/files/7296747), [FTB XMod Compat 2.1.3](https://www.curseforge.com/minecraft/mc-mods/ftb-xmod-compat/files/6402485) and [FTB Teams 2001.3.2](https://www.curseforge.com/minecraft/mc-mods/ftb-teams-fabric/files/7499808). See the [publisher’s distribution policy](https://feed-the-beast.com/raw/docs/mod-license).

All three timed installers used 380 server mods, Minecraft 1.20.1, Fabric 0.19.5 and the same Java 17 runtime. The same four files were on disk before each timer started. The timer includes importing them. Time spent obtaining them in a browser is excluded. We checked all 380 mod hashes and the presence of all 7,895 required files after startup.

Our ATLauncher harness marked those three libraries as required on the server and removed Forge Config Screens from the in-memory list before calling the installer. For mrpack-install, the harness excluded Forge Config Screens and fetched the three libraries in parallel from their original manifest URLs, verifying the published checksums. The harness also copied the four local files for both reference tools. Core used its built-in server fix and local import. This measures a working server in each tool. It does not time a person diagnosing the original pack errors.

Each side had its own game folder on this PC. The Rust timing example installed the pack, verified both instances, started the server and connected an offline guest. The server used 4 GiB and the player 8 GiB. The player stayed connected for 60 seconds. The test placed a lodestone in the world and found it after restarting. Both processes exited cleanly. Post-play checks covered 7,895 server and 8,071 player files.

Elapsed time from each test start, in seconds. Each row is one run. These checks include a player, extra file verification and a world restart. They are separate from the server timing medians.

| Run | Server files ready | Player files ready | Server running | Guest in the world | Save confirmed on restart |
| --- | ---: | ---: | ---: | ---: | ---: |
| Separate empty caches | 52.160 | 147.067 | 251.670 | 354.147 | 493.055 |
| Shared warm cache | 28.313 | 62.338 | 162.611 | 296.837 | 436.717 |

On a fresh install, each profile fetched the 457.9 MB pack archive once. Pairing reused the host’s archive. In the warm-cache run, neither profile downloaded the archive or pack files again. Both file checks read local data. The counters cover file transfers tracked by Core and exclude provider metadata and requests from Java.

| Step | Empty caches (bytes) | Shared warm cache (bytes) |
| --- | ---: | ---: |
| Server archive | 457,899,234 | 0 |
| Server pack files | 785,374,506 | 0 |
| Server installation | 96,433,231 | 286,078 |
| Server file check | 0 | 0 |
| Pairing | 0 | 0 |
| Player archive | 457,899,234 | 0 |
| Player pack files | 1,249,069,808 | 0 |
| Player installation | 787,186,337 | 2,558,345 |
| Player file check | 0 | 0 |

The pack still logged errors for some recipes, tags and loot tables. The tests cover installing, joining and saving. Individual quests, rewards and every in-game interaction remain unverified.

### Earlier server-only check without quests

In one run from an empty cache, Core read the archive at 27.177 s, finished preparation including Java 17 at 63.719 s and answered a separate Minecraft status request at 164.729 s. Startup took 101.010 s. This test used Fabric 0.19.5, Minecraft 1.20.1 and an 8 GiB heap.

A separate observer verified the SHA-512 hashes of all 306 downloaded mods and 70 bundled mods during startup. The server had one Minecraft server JAR. After a clean stop, Core checked 7,891 files. Of these, 7,877 matched exactly and 14 were settings written by Minecraft or its mods. Runtime verification passed.

A separate mrpack-install server also saved and stopped cleanly after the same four changes were applied by hand. Its 104.991 s covered startup alone, with a different Java 17 patch version. It is excluded from the comparison.

## Final build checks

The three-run comparisons above use the build available when each pack was fixed. The raw measurements identify each executable by SHA-256. After the last changes, we started each server again from a fresh cache with the same final Rust timing executable, `991dc171119f319e69e091246f3f609b4def0ef29cf7a40e3fb705c9a6c2e075`. Each run used one Minecraft server JAR, answered an independent status request and stopped cleanly. These single checks are separate from the three-run medians.

| Pack | Max heap | Server mods | Files | Prepare (s) | Startup (s) | Ready (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Adrenaline including Java | 4 GiB | 19 | 26 | 9.857 | 20.350 | 30.207 |
| Cobblemon | 4 GiB | 34 | 2471 | 17.078 | 36.129 | 53.207 |
| Better MC | 4 GiB | 225 | 1090 | 24.713 | 47.665 | 72.378 |
| Prominence II | 8 GiB | 380 | 7895 | 50.167 | 90.274 | 140.441 |

## Timing breakdown

Preparation includes lookup, pack and game downloads, review and writes. Startup includes Java, the first world and the readiness check. Each phase has its own median. Their sum may differ from the median total. The [run data](server-comparison.csv) includes order, archive time, individual timings and benchmark binary hashes. Diagnostic and baseline rows are separate.

| Pack | App | Prepare (s) | Start (s) | Three ready times (s) | Median (s) |
| --- | --- | ---: | ---: | --- | ---: |
| Adrenaline | Minecraft Core | 6.341 | 20.864 | 26.898, 28.038, 26.515 | 26.898 |
| Adrenaline | mrpack-install | 4.491 | 26.356 | 31.234, 28.500, 30.785 | 30.785 |
| Adrenaline | ATLauncher | 17.213 | 20.865 | 37.883, 38.077, 38.362 | 38.077 |
| Cobblemon | Minecraft Core | 15.167 | 37.621 | 51.823, 61.262, 61.627 | 61.262 |
| Cobblemon | ATLauncher | 34.859 | 37.430 | 73.344, 67.513, 69.993 | 69.993 |
| Cobblemon | mrpack-install | 30.651 | 41.065 | 70.775, 70.870, 77.737 | 70.870 |
| Better MC | Minecraft Core | 22.446 | 47.443 | 68.347, 79.283, 69.495 | 69.495 |
| Better MC | mrpack-install | 32.032 | 51.444 | 83.289, 89.019, 81.161 | 83.289 |
| Better MC | ATLauncher | 41.635 | 48.914 | 98.692, 90.549, 90.848 | 90.848 |
| Prominence II | Minecraft Core | 51.186 | 91.956 | 144.838, 144.262, 129.462 | 144.262 |
| Prominence II | ATLauncher | 104.559 | 98.231 | 244.807, 185.597, 194.999 | 194.999 |
| Prominence II | mrpack-install | 105.497 | 100.792 | 211.807, 183.692, 210.746 | 210.746 |
| Adrenaline + Java | Minecraft Core | 9.460 | 20.859 | 29.748, 30.493, 30.319 | 30.319 |
| Adrenaline + Java | ATLauncher | 23.524 | 21.082 | 45.448, 42.541, 44.606 | 44.606 |

## What the runs exposed

### Fabric downloaded Minecraft twice

The previous Fabric setup left two identical 51,627,615-byte copies for 1.21.1. We compared the SHA-1 of the game server in the root and under Fabric’s runtime folder. The new path follows the [Fabric server installer](https://github.com/FabricMC/fabric-installer/blob/master/src/main/java/net/fabricmc/installer/server/ServerInstaller.java) layout for supported modern loaders. It downloads the server and verified libraries together, then points the launch JAR at the managed server. Older loaders and customized launch settings retain the bootstrap path.

On Adrenaline, three baseline runs took 31.610, 31.664, 32.138 s. The median fell from 31.664 to 26.898 s, about 15.1% faster to a live server. In a separate alternating check, both old runs left two copies and all three direct installs left one. mrpack-install finished the small pack’s preparation first. Startup accounted for most of the time in this test.

The installer now copies reviewed downloads and bundled files into the transaction in parallel. It checks hashes while writing. New directories move into place together on Windows when their target is absent. Existing folders retain per-file checks, conflict review and rollback.

### Better MC declared every mod required on both sides

The unmodified archive loaded client code in a dedicated server. All three tools failed at [MacOS Input Fixes](https://modrinth.com/mod/macos-input-fixes). Removing only the first offending mod exposed a second error in Mining Speed Tooltips. Once client-only mods were left out, the observed Pack Analytics 1.0.3 build kept Java running after the world saved.

Core consults [Modrinth project data](https://docs.modrinth.com/api/operations/getprojects/) in bounded batches only for exports that declare every listed JAR required on both sides. It suggests skipping only confirmed player-only projects with a matching version. The benchmark build also offered a separate exclusion based on a single file digest. Both choices applied only to the server. New installs no longer offer the digest-based exclusion. If lookup fails, Core says so and keeps the declared server list for unknown files.

The test applied the same 66 player-only exclusions and one shutdown exclusion to the other tools through the test harness or command-line exclusions. Each run had 225 matching JAR hashes and 1,090 expected files. Two configuration files changed on startup in all three tools. The packs also logged missing village structure references. Starting successfully does not establish that every village or feature works.

In one earlier run Minecraft was ready but Core waited 15 minutes. A mod appended another length-prefixed JSON object to its status reply. Core now accepts that bounded extension while checking the primary identity, process and listener. After Minecraft reports completion, repeated bad replies get a 45-second retry window. Slow world generation keeps its original startup budget.

### Cobblemon shipped a tutorial world with a session marker

All three initial Core attempts stopped during inspection at 3.671, 4.001 and 3.861 s. ATLauncher and mrpack-install both started that pack. The [YOSBR](https://modrinth.com/mod/yosbr) world template had a three-byte Minecraft session marker beside its level data. Core now skips just that marker in a bundled tutorial save. A lock in a live world, a lookalike with different contents or a missing level file still fails inspection.

All 34 mod hashes matched. The other tools installed 2,472 files. Core installed 2,471 and the only difference was that marker. The first fixed validation run finished in 70.505 s. The table uses three later complete rounds for every app. All three tools logged Cobblemon data-fixer messages during startup.

## Method

- Windows 11 Pro on a Ryzen 9 5950X with 64 GB of RAM. We ran one launcher at a time and rotated which ran first in each round. We used Microsoft OpenJDK 21.0.13.1 for the first three packs and Eclipse Temurin 17.0.20.1 for Prominence II. The three tools used the same Minecraft and Fabric versions per pack, a 1 GiB initial heap, 4 GiB maximum for Adrenaline and 8 GiB maximum for the other packs. Server view and simulation distances were 10.
- The Core release-mode example used the production pack review, installer and live server validation. The [ATLauncher 3.4.43.1](https://wiki.atlauncher.com/getting-started/creating-a-server/) harness used the actual InstanceInstaller in server mode, including the launch that generates server settings. [mrpack-install 0.23.1](https://github.com/nothub/mrpack-install/blob/main/USAGE.md) was the second reference. It is a server installer with a command-line interface.
- Each runner requested the selected Modrinth version and downloaded the pinned archive. The ATLauncher and mrpack-install harnesses used a shared implementation for fetching the archive, then imported it with their own install engines. Core used its built-in provider. Menu navigation, pauses for input, launcher installation and Microsoft sign-in were excluded.
- A separate loopback status request verified the expected Minecraft protocol after readiness. Then the harness compared file inventories and JAR hashes, requested shutdown and checked exit. That extra audit, the test observer’s pause and teardown fall outside the ready time. The CSV column for the archive is part of preparation. The Minecraft log’s own Done value is only one part of startup.
- Networks, external caches and world generation vary. Three samples per cell are descriptive. The separate [player comparison](player-installation.md) measures the time from download to a playable installation, before the game starts.

For repeat runs, use the [pinned timing commands](../rust-preview.md#verify) in a dedicated QA directory with a previously accepted server EULA. Executing a pack runs third-party Java and mod code. Run the server on loopback, use disposable worlds and keep backups of any real data.
