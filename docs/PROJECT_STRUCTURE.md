# Core Launcher source map

The installed Windows app is built from the [Rust workspace](../Cargo.toml). Its desktop, background services and browser panel share one process. Minecraft and Java installers run separately.

## Where to make changes

| Area | Source |
| --- | --- |
| Desktop, profiles and setup screens | [rust/src/desktop](../rust/src/desktop) |
| Player sign-in and Java Edition checks | [rust/src/auth](../rust/src/auth) |
| Game installation and launch | [rust/src/install](../rust/src/install), [rust/src/client](../rust/src/client), [rust/src/process](../rust/src/process) |
| Mods, packs and downloads | [rust/src/catalog](../rust/src/catalog), [rust/src/mods](../rust/src/mods), [rust/src/packs](../rust/src/packs), [rust/src/net](../rust/src/net) |
| Servers, invitations and web controls | [rust/src/management](../rust/src/management), [rust/src/panel](../rust/src/panel) |
| Backups and file recovery | [rust/src/backup](../rust/src/backup), [rust/src/transaction](../rust/src/transaction) |
| Windows integration, installation and replacement | [rust/windows](../rust/windows), [rust/src/desktop/installer](../rust/src/desktop/installer) |
| Tests and timing tools | [rust/tests](../rust/tests), [rust/examples](../rust/examples) |

To build a separate development copy, follow the [build guide](rust-preview.md#build). Use a disposable game folder when testing file changes.

## Artwork

The desktop art lives in [rust/assets](../rust/assets). The transparent [Loot Chest PNG](../icon.png) is the source for the app icon. Run `npm run build:icons` at the repository root to update the Windows icon, header and tray images, and the web copy. Commit the generated files with the source image.

## Releases

The [manual workflow](../.github/workflows/release.yml) builds and verifies the Windows installer. A dry run also tests both updaters. See [Windows releases](windows-releases.md#github-actions) for how to prepare a version and its notes. The installer includes the launcher and the license texts for the third-party components it uses.

## Earlier app

The [Electron services](../electron), [Svelte UI](../src), [archive worker](../native/ArchiveWorker) and their [tests](../tests) support maintenance and compatibility testing. The Windows installer ships the Rust app. Node.js and the pinned archive tools are used for development and packaging.
