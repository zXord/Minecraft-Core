# Better MC player installation

This comparison used the previous name, Minecraft Core, and predates the move to verified Microsoft profiles. The figures below are historical. A current live sign-in and game join need separate verification.

**Download to Ready, before Play** · Windows x64 · 21 December 2026 · 16 clean installs · [Run data in milliseconds](player-installation.csv)

[Better MC Fabric BMC3 v30](https://modrinth.com/modpack/NHUidpfR/version/OdTbhRit) · Minecraft 1.21.1 · Fabric Loader 0.16.14 · Java 21 · 292 mods

Core’s median fell from 76.8 to 46.2 seconds (39.9%). The review build finished sooner in 4 of 4 rounds. Speeds varied on this connection. These timings describe one machine, one pack and a fresh setup. They do not predict how fast the game loads or whether a pack’s mods work together.

## Elapsed seconds

| Installer | Round 1 | Round 2 | Round 3 | Round 4 | Median |
| --- | ---: | ---: | ---: | ---: | ---: |
| [HMCL 3.17.3](https://github.com/HMCL-dev/HMCL/releases/tag/v3.17.3) | 45.158 | 44.680 | 42.589 | 52.177 | **44.9** |
| Minecraft Core · review | 50.436 | 50.800 | 41.648 | 41.936 | **46.2** |
| Minecraft Core · previous | 81.655 | 51.615 | 75.857 | 77.754 | **76.8** |
| [ATLauncher 3.4.43.1](https://github.com/ATLauncher/ATLauncher/releases/tag/v3.4.43.1) | 81.532 | 118.747 | 86.266 | 125.361 | **102.5** |

A round is one install per entry. The order rotated so each entry occupied every position once. No trial reused another’s cache, Java runtime or instance. The median of four runs is the mean of the two middle times, calculated before rounding.

## What the timer includes

- **Minecraft Core.** A separate loopback host advertised the pinned player pack. We prepared the host and accepted the invite before timing. The test clicked **Download & review** in the actual Rust UI, confirmed **Install client pack** as soon as available and entered a local offline player name. It stopped at the **Ready** screen. The previous build was `0f5ea37` with a test driver added. Both builds ran as optimized Rust tests using the same screen sequence and simulated mouse and keyboard events. The review build also checked the **Play** control on the final screen.
- **ATLauncher.** A Java test driver started the version request, fetched and unpacked the archive, loaded fresh Minecraft and runtime metadata and waited for the launcher’s `InstanceInstaller` to return success. Its default eight connections, Java runtime download and post-install catalog checks were enabled.
- **HMCL.** A Java test driver requested the version and archive, invoked the Modrinth provider’s install task and waited for both that task and HMCL’s Mojang Java 21 download. The driver used an isolated game directory. HMCL’s normal JavaFX scheduler was initialized before the clock started.

These are real network transfers with automated inputs. The two reference launchers were timed through installer completion with display and menu time excluded. Each used its own runtime provider. Core fetched Temurin and the two reference installers fetched Mojang Java. No launcher startup, human think time, account sign-in, world creation or game launch is included. The separate [server comparison](server-comparison.md) included server startup and used adjusted files for some runs. [mrpack-install](https://github.com/nothub/mrpack-install) is a server deployment tool.

## Core’s stages

| Build | Download through review (s) | Review through Ready (s) |
| --- | ---: | ---: |
| Minecraft Core · previous | 21.4 | 54.6 |
| Minecraft Core · review | 2.5 | 43.7 |

Stage medians are independent. The first stage includes confirming the host’s current pack, fetching the archive and reviewing the selected paths. The previous build also fetched the individual mod files at this point. On a fresh client, the review build delays those downloads until the player confirms the install. The timer keeps running through the confirmation, all remaining transfers, file publication and completion of the local profile.

The review build fetches the pending pack files alongside the game. For an existing installation or a pack download that would target an existing file, Core still fetches the candidate before confirmation to compare contents. It checks again for local changes before writing. A failed transfer stops its siblings and blocks publication.

Vanilla, Fabric and Quilt can fetch Java, the Minecraft client, libraries and assets concurrently after resolving their manifests. Forge installers still receive Java and the game before they run. For queues of at least 2,048 Minecraft asset objects, Core allows up to 32 transfers to the official resource CDN. Mixed queues, mod providers and direct server downloads keep their previous bounds. No readiness or integrity check was turned off for the comparison.

### Earlier experiment

Overlapping only game components and increasing the queue for official resource files reduced the Core median from 51.293 to 50.060 seconds in a separate four-round experiment. That was a 2.4% improvement. This result prompted the second change, moving individual pack downloads past confirmation on clean clients. The table above uses a new, fully rotated series with all the changes together. The [initial measurements](player-installation-initial.csv) show how much the same previous build varied between series. Treat the change in the main table as an observation from these four rounds. Network conditions can affect the size of the difference.

## How we checked the result

After each timer stopped, an independent audit compared each required client file with its published SHA-512 or the corresponding archive member. All 16 installs had identical contents for the 276 referenced and 16 bundled mod JARs and all 865 other pack files, including `options.txt`. It also checked the Minecraft client JAR, the pinned asset index, every one of 3,890 unique asset objects, the Fabric version and the presence of an installed Java 21 runtime. Matching files establish an installation result. Gameplay still depends on the pack itself.

- Modrinth version `OdTbhRit`, archive SHA-256 `fb1d2265430f65633ed934d1930f2e6135af36fc9e0941f201d683e213dec2d1`
- Minecraft client SHA-1 `30c73b1c5da787909b2f73340419fdf13b9def88`, asset index SHA-1 `c1feca4b523888876f22164a64feb377e463085f`
- The [native timing test](../../rust/src/desktop/setup/walkthrough/modpack/timing.rs) accepts an arbitrary compatible pinned export. See the [test instructions](../rust-preview.md#verify). The CSV records the exact binary digest for each timing. `review_ms` and `installed_ms` are cumulative from the same start as `ready_ms`. `archive_ms` records only the reference launchers’ archive fetch, before staging. The file comparison ran after the timed interval.
