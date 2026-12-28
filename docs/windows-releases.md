# Core Launcher for Windows · Releases and updates

Core Launcher **26.12.6** replaces the original per-user installation of Minecraft Core on Windows x64. Setup keeps existing game folders in place.

## What players and hosts do

- In Core Launcher 26.12.1 through 26.12.3, go to **App settings → Updates → Check for updates**. If Core asks you to stop Minecraft when all games and servers are already stopped, quit Core from the system tray. Run the new installer and choose **Update**.
- Starting with 26.12.4, **Install & restart** handles idle sharing automatically. If a game or server is running, **Stop & install** waits for a clean shutdown. A failed save stops the update. Hosts and players should update together.
- If you use Minecraft Core 26.6.1, select **App Settings → Check for Updates**. Otherwise close Minecraft Core and download [Core-Launcher-Setup-26.12.6.exe](https://github.com/zXord/Minecraft-Core/releases/download/v26.12.6/Core-Launcher-Setup-26.12.6.exe). Choose **Replace** and open **Core Launcher** from Start.
- Back up worlds and close Minecraft and the old launcher first. Choose **Review profiles** when prompted or use **App settings → General → Import from Minecraft Core** later. To open a folder manually, choose **Set up a server → Open existing server** or **Join a server → Open existing**. Ask the host for a new invite if the old one no longer works.
- For the Java Edition main menu, choose **Play Minecraft**. Create a regular profile or choose **Install a modpack** for an [editable personal pack](rust-preview.md#personal-modpacks). Check the suggested [profile folder](rust-preview.md#profile-folders) or choose **Change** before creating the profile.
- Core Launcher keeps its own accounts, launcher preferences and instance list. It does not copy credentials or change existing world folders during setup. Selecting a folder later gives the app access to its contents. Keep one launcher in charge of each live folder.
- The portable preview never installs application updates. The installed distribution checks for updates at startup and again every 12 hours while running. A modpack update is a separate choice.

## Install, update and uninstall

Open the Windows installer and select **Install** for a new installation. Setup runs for the current Windows user. New installations use `%LOCALAPPDATA%\Programs\Core Launcher`. An existing native installation in `%LOCALAPPDATA%\Programs\Minecraft Core Rust` updates in place. **Update** preserves the installed profile and game folders.

**Replace** appears for the original Minecraft Core. Setup checks the old program files, installs Core Launcher and verifies its registration and Start menu shortcut before retiring the old app. A desktop shortcut is carried over only if it pointed to the old program. Setup leaves the original launcher data on disk. Sign in again and re-enable launch at startup in Core Launcher if you used it before.

If setup reports that Minecraft Core is busy, quit it from the system tray and try again. If the replacement was interrupted after the new app installed, rerun setup to finish. An unrecognized program or uninstaller stops the automatic replacement. Back up any files in that installation before repairing it. Avoid manually deleting an entire program directory that may also contain game files.

Close Core Launcher and any running games or servers. In Windows **Settings → Apps → Installed apps**, choose **Core Launcher → Uninstall**. Both cleanup choices start unchecked. Leaving them off removes the app, its shortcut and its Windows registration. You can reinstall later and pick up where you left off.

- **Delete launcher data** removes settings, saved sign-ins, the profile list, logs, host identities and caches from the installed profile. Kept game folders stay on disk. Open those folders again after reinstalling. Hosts may need to share new invites.
- **Delete game folders** permanently removes the listed instances, including worlds, saves, mods, screenshots and backups inside them. Review the paths and copy important files somewhere else before confirming. Choosing this alone keeps launcher settings and removes the deleted instances from the profile list.

Only folders that this version can verify it created appear in the deletion list. Imported folders, older folders without ownership records, and separate preview or custom profiles stay on disk. The list includes verified instances in custom locations. If a drive is disconnected, reconnect it before opening the uninstaller to include its folders. If a file is busy or a folder changes during review, close any programs using it and review the selection again.

The uninstaller requires **Review deletion** and **Delete permanently** for either cleanup choice. Silent uninstall always keeps both launcher data and game folders.

## Portable alpha

Keep the registered desktop application ID. The [live sign-in check](rust-preview.md#microsoft-sign-in) passed with Core Launcher's ID. Verify the packaged app separately, including saved sign-in, client sync, game launch and an online server connection.

For a one-time check, run `cargo run --locked --features distribution --example check_sign_in -- --sign-in` on Windows from this checkout. Select the account in the browser. The check uses the launcher's sign-in code and exits without opening a launcher profile or saving the account. A successful check includes Java Edition ownership and profile lookup. Follow it with a real launch and online join.

For a 403 at the Minecraft sign-in step, the launcher records a fixed `minecraftReason` instead of the response body. Only `invalid_app_registration` identifies an app registration error. Check the public client ID against Azure and the [Mojang review request](https://aka.ms/mce-reviewappid). A general review email does not confirm approval of a specific ID. A web page, a network block or an unrecognized response cannot establish review status.

Run these local commands in a Windows x64 build environment with PowerShell 7.

```powershell
$alpha = Join-Path $env:LOCALAPPDATA ("MinecraftCoreQA\alpha-" + [guid]::NewGuid())
.\scripts\package-rust.ps1 -AlphaNumber 1 -OutputDirectory $alpha
.\scripts\test-rust-package.ps1 -AlphaNumber 1 -OutputDirectory $alpha
```

The ZIP contains the application, notices and [tester instructions](alpha-testing.txt). The alpha uses a separate profile and has no application updater. Each new build needs a fresh alpha number and empty output folder.

For a GitHub test release, tag the exact tested commit as `v26.12.6-alpha.1` for alpha 1 of 26.12.6. Choose [This is a pre-release](https://docs.github.com/en/repositories/releasing-projects-on-github/managing-releases-in-a-repository). Paste `RELEASE-NOTES.md` into the description and attach only the ZIP and its `.sha256` file. Keep the stable installer, `latest.yml` and blockmap out of the alpha. The stable workflow only accepts plain version numbers and runs by manual dispatch.

Rehearse the stable installer separately. The alpha leaves `v26.12.6` available for the stable release.

## Why three release files

| File | Used by |
| --- | --- |
| `Core-Launcher-Setup-<version>.exe` | Both updaters and manual installs. Contains the native Windows application and third-party notices. |
| `latest.yml` | Electron reads the installer name, version, size and SHA-512 checksum. |
| `Core-Launcher-Setup-<version>.exe.blockmap` | Electron can try a differential download and fall back to a full download. Core Launcher has no dependency on an old installer or blockmap. |

The Core Launcher updater looks for a newer stable version on the project’s GitHub releases API. It verifies the exact filename, canonical download URL, byte count and GitHub-provided SHA-256 digest. It rechecks the file before starting setup. An integrity check does not provide Windows code signing.

Choose **Install and restart Core after download** or **Install & restart** in the launcher to approve an update. Core still asks before stopping a running game or server. Setup waits for Core to exit, shows progress and reopens Core after a successful update. A failed update shows the error. Opening the installer yourself keeps the normal wizard, and silent deployments stay closed.

Keep the old public release available until the new feed has been checked. Once a stable Core Launcher release is the latest, the legacy updater can use the new files even if the previous blockmap disappears. Removing an old release is a separate maintainer decision. This workflow never removes a published release.

## Local rehearsal on Windows

The build script runs `scripts/test-rust-installer.ps1` with the pinned NSIS toolchain before packaging. This exercises setup, updates and removal in a temporary directory. A local test file stands in for Windows registration and a small test executable answers the setup prompts. The Rust tests cover the actual screens, confirmation choices and cleanup using temporary profiles. The rehearsal never installs the distribution on the build machine.

The [legacy file list](../rust/windows/legacy-files.tsv) covers the seven published Windows x64 builds from 25.12.5 through 26.6.1. To reproduce it offline, put the original `Minecraft-Core-Setup-<version>.exe` files in one directory and run `./scripts/legacy-windows-files.ps1 -Directory <folder>`. The script verifies each installer against its pinned SHA-256 before extracting it. To test all seven payloads, set `MC_QA_ORIGINAL_FILES` to the parent of the extracted `old-<version>` folders and run `cargo test --release --locked --all-features --lib replace_all_published_windows_payloads -- --ignored --nocapture`. The test operates on disposable copies.

Use PowerShell 7, a Windows x64 [Rust build environment](rust-preview.md#build), JDK 17 or newer, Node 24.19.0 and npm 12.0.2. Run in a clean checkout. The Node dependencies provide build and compatibility tools. Players do not need Node.

```powershell
npm ci --ignore-scripts --no-audit --no-fund
node --test tests/release-workflow.test.cjs tests/modpacks/packaged-release-gates.test.cjs tests/generate-icon.test.cjs
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked --all-features
cargo test --workspace --locked --release --all-features --lib --test updates
$work = Join-Path $env:LOCALAPPDATA ("MinecraftCoreQA\release-" + [guid]::NewGuid())
.\scripts\build-rust-installer.ps1 -OutputDirectory "$work\installer"
npm run release -- "$work\installer" "$work\feed"
$env:MC_QA_RELEASE_FILE = (Get-Item "$work\feed\Core-Launcher-Setup-*.exe").FullName
cargo test --locked --release --all-features --lib net::tests::updates::distribution_transfers_staged_installer -- --exact --ignored --nocapture
node scripts/test-update-bridge.cjs "$work\feed"
```

Use an empty output path each time. `npm run release` stages a local feed. It cannot publish. The package gate inspects the executable's Windows resources and notices. Staging compares the installer’s embedded files to the packaged originals. The bridge test runs the legacy updater with a loopback GitHub feed and captures the command it would launch. It covers a full download, a missing old blockmap, an already current app and a damaged installer.

The Rust transfer test offers the exact installer bytes under a simulated next version over local HTTPS. It checks the redirect, download, integrity, reuse after restart and rejection of changed data. It never runs the installer or adds a certificate to Windows.

For a read-only check of the actual public release list, run `cargo test --release --locked --features distribution --test updates -- --include-ignored --nocapture`. A list containing only Electron releases should produce no native update.

## GitHub Actions

On a clean GitHub-hosted Windows machine the workflow silently installs, reinstalls and removes the verified installer. It checks the Start shortcut, Windows registration, application and license file. The workflow also upgrades real 26.12.2, 26.12.3, 26.12.4 and 26.12.5 installations, checks both profile lists and sample saves, and verifies replacement of the original 26.6.1 files and shortcuts. The original Electron application never runs. This check refuses to run on a developer PC.

1. Set the same stable version in [rust/Cargo.toml](../rust/Cargo.toml) and [package.json](../package.json) and update both lockfiles. Choose a version newer than the public tags and 26.6.1. Write a versioned file in [docs/releases](releases/26.12.6.md) with a link to the installer. The workflow uses this file for the public release notes.
2. In **Actions → Build and release Core Launcher for Windows**, pick the branch and keep **dry_run** checked. The [workflow](../.github/workflows/release.yml) runs only on manual dispatch. Pushing a commit or tag does not publish it.
3. Inspect the build, Windows installer, staging checks and downloadable artifact. Before shipping, verify a clean Windows install, an upgrade, startup and uninstall on a disposable account. Test sign-in and an online-mode join with the packaged build. Builds use the built-in public ID unless the build environment supplies a different `MINECRAFT_CORE_MS_CLIENT_ID` for a separately registered project. Keep secrets and tokens out of this value. The current packaging job produces an unsigned installer.
4. To publish an approved build, manually dispatch on `main` in `zXord/Minecraft-Core` with **dry_run** unchecked. The Windows job rebuilds the candidate. The publication job checks the three files on an unpublished draft, publishes it as latest, then checks the anonymous public feeds. Only that job has repository write permission.

If a run fails before publication, check the tag and draft first. The job can replace an unpublished same-tag draft created by the Actions bot. A human draft needs review. If a post-publication feed check fails, the release may already be public. Inspect its files and the public API before deciding on a newer corrective release. Avoid replacing a published file under the same version.
