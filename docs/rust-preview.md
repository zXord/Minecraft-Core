# Core Launcher for Windows

[Install or upgrade](windows-releases.md#install-update-and-uninstall) · [Play or host](#play-or-host) · [Modpacks](#personal-modpacks) · [Invites](#invite-players) · [Microsoft sign-in](#microsoft-sign-in) · [Backups and recovery](#protect-existing-instances)

## Open Core Launcher

Install [Core Launcher for Windows x64](https://github.com/zXord/Minecraft-Core/releases/tag/v26.12.4), then open **Core Launcher** from Start. If you used Minecraft Core, choose **Replace** in setup, open your existing game folders and sign in again. [Report a public bug](https://github.com/zXord/Minecraft-Core/issues/new?template=bug_report.yml) without sharing your account details or invite.

Choose **Play Minecraft** to launch your own game, **Join a server** to use an invite or **Set up a server** to host. Open **App settings** for window size, tray behavior, logging and updates.

Back up important worlds before an upgrade. **Open existing** and **Open existing server** use your folders in place. Close any other launcher that manages the same game.

### Import from Minecraft Core

When the installed launcher finds previous profiles missing from its list, it asks once whether you want to review them. Choose **Review profiles** to see the list or **Skip** to continue. Neither choice adds anything automatically. To return later, open **App settings → General → Import from Minecraft Core**. This option appears when Core Launcher detects the old configuration.

Choose **Add** for each client or server you want to link, then **Done**. The files stay in place. Review any saved automatic startup, sharing and backup settings before adding a server. Choose **Set up** to finish an incomplete server. For a missing folder, restore the folder or open its current location manually.

The import leaves your current profiles in place. Sign in again to play and ask the host for a new invite. Core leaves the old account store and launcher preferences alone.

### Play or host

**Play Minecraft** creates a Java Edition profile that opens the game’s main menu. Give it a name and keep the suggested release or choose a version. Vanilla supports resource packs. Choose Fabric or Forge when creating a modded profile. Select **Create profile**, sign in, then **Install & play**. Later launches use **Play**. Choose Singleplayer or Multiplayer inside Minecraft. Core leaves your saved server list alone. No invite, address or server status check is involved.

To add mods to a vanilla game, close Minecraft and choose **Content → Add mod support** or **Profile settings → Game files → Add mod support**. Pick **Fabric** or **Forge** and confirm the build. Add your mods under **Content → Mods**. Minecraft downloads the loader on first play. If no build supports your release, choose **Change version**. Vanilla loads resource packs directly. Shader packs need a compatible shader mod as well as a loader.

To switch a standalone profile, close the game and open **Profile settings → Game files → Change version**. Choose Minecraft and, if needed, a Fabric or Forge build. Select **Use version**, then **Install & play**. Core downloads the game on first use. Select **Switch back** beside a saved version to reopen its files.

**One profile, one set of worlds.** Each installation keeps its mods and game settings. The original game uses the profile folder. Additional versions use `.core-versions`. Core moves the same `saves` directory to the active game folder when you switch. **Switch back** keeps your latest progress. Core keeps the profile’s Microsoft account and verifies it at launch.

- Core never converts worlds or makes an automatic world backup during a personal version switch. An older game or a missing mod can damage a world. Make your own backup before a risky change. Use another profile to start with separate worlds.
- For a world last saved before Minecraft 1.2, leave **Use 1.6.4 first** checked. Select **Continue**, start Minecraft, open only the old world, choose **Save and Quit**, then close Minecraft. Select the newer version again. [Mojang recommends this intermediate version](https://www.minecraft.net/en-us/article/caves---cliffs--part-ii-out-today-java). Simply selecting 1.6.4 cannot convert the save.
- If the current version is empty, Core looks for your worlds in earlier installations of the profile. If it finds competing sets of saves, it stops before moving either set. Move one set to a separate profile before switching. If a folder is missing, restore it first to recover any worlds it contains. **Use original version** can reopen the base installation but cannot recover missing files.

To reopen a removed profile whose files you kept, use **Play Minecraft → Open existing** and select the top-level profile folder. When only one installation holds saves, Core opens it. The other complete installations appear under **Saved versions**. Sign in again or select a saved account to play.

For your own modpack, choose **Play Minecraft → Install a modpack**. See [Personal modpacks](#personal-modpacks).

**Join a server** is for a Core Launcher invite. Paste the complete invite, check the profile name and folder, then select **Sign in with Microsoft**. If you already signed in for another client, choose **Use saved account** and confirm which account to use. **Join server** checks the host before saving. **Test connection** is optional and leaves the host’s player list unchanged. The two apps need matching versions.

For an existing server without a managed pack, open **Profile settings → Versions**. Choose the release and loader build, then **Check compatibility**. Stop the server before choosing **Update server**. Keep the default restore point for upgrades. When moving to an older listed Minecraft release, Core warns about newer worlds and creates a full restore point before applying the change. The world stays in place. Restore a matching backup before starting an older version if the world has already been upgraded.

In **Content → Mods**, **No match** means the catalog check found no verified compatible release. Leave incompatible mods disabled until an update becomes available. For Fabric, Core also checks the libraries inside the selected loader. If a mod needs a newer bundled library, check for a compatible loader or mod update before installing a separate copy.

**Set up a server** offers three choices.

- **Create a server** installs a new server. Vanilla is the default. Choose the version and review the Minecraft EULA. Core can install Java from Azul and try BellSoft if the download source is unavailable. It verifies new downloads before use. If an older version reported an Adoptium metadata error, update Core and retry.
- **Open existing server** opens a server folder already on this PC.
- **Install a modpack** accepts a Modrinth project, a GitHub repository or release link, or a local archive. A repository opens the latest eligible release. Use the version menu to change releases. The picker suggests a clearly named server build when there is just one. The server picker labels MultiMC exports **Client only** and disables unsupported CurseForge client archives. A ZIP with an ambiguous name may need inspection. Review the destination and proposed changes before installing.

Core follows the pack’s file list and side flags. Some exports mark every mod as required on both sides. For those, Core checks public Modrinth project IDs in batches and offers to skip confirmed player-only versions on the server. This works for Modrinth exports from the catalog, GitHub or a local archive. No local filenames or folder paths are sent. Select **View list** to inspect the suggestions. Clear the checkbox to keep all of them on the server. The player archive stays unchanged.

Repairs reuse saved exclusions without querying the catalog again. If an older installation has file choices this version cannot reproduce, Core stops before changing the files. It does not add missing dependencies, substitute versions or remove mods based on a pack or file fingerprint. If the loader reports missing mods, check the publisher’s server instructions or choose a different release.

A bundled world in `config/<namespace>/saves/<template>` can contain Minecraft’s temporary session marker. Core skips the standard three-byte marker only when there is a `level.dat` beside it. Packs still cannot replace a running world’s lock or install files directly into a player’s `saves` folder.

For a new modpack server, **Install and start** starts Minecraft once and leaves it running. Turn off **Start server after install** to install and check the files without starting Minecraft. **Install, then import** also waits for you to choose **Start server** so you can bring over an existing world first.

**This computer only** limits Minecraft and invite sharing to this PC. Mods can run separate services. The launcher recognizes common [Simple Voice Chat](https://modrepo.de/minecraft/voicechat/wiki/server_config) JAR names and temporarily sets its voice address to `127.0.0.1` for local launches and private verification. It restores the previous address after shutdown and keeps other edits. After an abrupt launcher termination, check `bind_address` before hosting for others. Review network settings for other mods, plugins and renamed JARs separately.

### Personal modpacks

1. Choose **Play Minecraft → Install a modpack**. Browse Modrinth, paste a GitHub repository or release link, or select **Local archive**. You can also drop a `.mrpack` or MultiMC ZIP onto the source screen.
2. Pick the release. Core reads the Minecraft version and loader from the pack. For GitHub, select the client file. Known server ZIPs and unsupported CurseForge exports are unavailable. Only install files you trust.
3. Check the suggested profile name and folder. **Change** selects a parent folder. Expand **Optional files** if the pack offers extras. **Install modpack** creates a new profile and installs its client files. A folder already in use stays untouched.
4. Open **Content → Mods**. Add compatible mods in **Browse** or import your own JARs. Use **Library** to search, disable, enable or delete them. Try disabling a mod first if another mod might need it. Shaders and resource packs have their own tabs.
5. Sign in with a verified Java Edition account and choose **Install & play** to download any missing game files and open the main menu. The pack and its content are editable before sign-in.

**Profile settings → Game files** shows the current release and a shortcut to **Edit content**. Open **Pack versions** to try an older or newer release. Core uses that release’s Minecraft version and loader.

- For Modrinth and GitHub, select **Browse releases**. An older profile may show **Find project** the first time. Choose the original Modrinth project or paste the original GitHub repository link. Check the title and release before installing.
- For local packs, choose or drop another supported client archive. Core cannot check whether a local archive is from the same author.
- Review optional files and memory, then select **Install version**. With existing worlds, check the pack author’s upgrade instructions before **Install & switch**. Releases share your worlds. Each keeps its own mod edits and uses additional disk space. **Switch back** reopens that release with your current saves. Core checks Microsoft sign-in and game ownership before play.

### Update a hosted modpack

Stop the server and open **Content → Modpack → Versions**. Choose **Browse versions** for a remote pack. **Update modpack** saves a restore point, installs the update and checks the files. The server stays stopped until you start it. For an extra check, select **Test startup before updating** to boot a private copy first. **Start server after update** starts your actual server. Select both only if you want two starts.

Pair the matching client release and have players choose **Download & review → Update client pack**. Core preselects file choices on both sides. It takes changed pack defaults for recognized gameplay settings and keeps personal preferences, unrelated local files and edited files the pack dropped. An exact Windows line-ending change alone does not count as a local edit. Keeping older gameplay settings can prevent players joining, even with identical mod versions.

**Review files** is optional. Search by filename or folder. The bulk buttons apply to all matching local edits, even the ones below the visible rows. **Use all pack changes** also accepts the listed removals. You can still choose each file separately. If you see a warning about old settings, **Reset to suggested** restores the recommendations for the whole update. Replaced local edits on the client are recoverable under `.minecraft-core-state/previous-settings` in the game folder. On the server, use the pre-update restore point.

For indexed Modrinth JARs, Core can recognize existing dependencies and check for mod updates. It looks up batches of public version IDs from the pack and verifies file sizes and checksums. Unidentified JARs stay editable. Use **Check for updates** when you want to scan your library.

### Import game data from another folder

Available since Core Launcher 26.12.3 for standalone games, invited clients and servers.

1. Close the previous game or server. For a modpack, install the same release into a **separate** Core Launcher profile. Keep your old folder as the source.
2. Check **Import data after setup** before installing. This keeps a new server stopped. If you join a host, sign in and finish syncing its required files first. You can switch profiles or restart Core while you wait. Core remembers the request for that profile until you dismiss it or finish the import.
3. Choose the old server folder, game instance or individual world. For a server with separate Nether and End folders, select the whole server folder. For a client, you can select the instance containing `.minecraft` or `minecraft`.
4. Select **View** to pick individual saves or files. Check the source, Minecraft version and loader if Core cannot confirm a match. Review **Skipped files** for conflicts. Select extra mods and scripts only if you trust them.
5. Select **Import data**. If you replace a world, Core saves the previous world and its player data together. **Show previous files** opens the recovery copy under `backups/Before import …` in the destination. Keep it until you verify the result.

You can return to **Import data…** beside the folder path in **Server settings → Overview**, **Settings → Game files** for standalone play, or **Connection → Files & downloads** for an invited client. Stop the game before importing. For a server import, stop the server and invite sharing too. For an invited client, stay connected to the host.

The importer leaves the original folder intact. It skips matching files, keeps installed mods and uses the new profile’s runtime, account, network settings, operator list and pack records. Mods can store information in custom files. Check the selected settings and only import from a source you trust. A matching version alone cannot guarantee that every custom mod works.

### Invite players

1. From **Server**, open **Invite players**. If exactly one client file matches the installed GitHub or Modrinth release and its known size is at most 1 GiB, Core starts checking it automatically. Otherwise choose a client file and select **Download & check**. Review the match and select **Pair client pack**. You can also do this under **Content → Modpack → Overview**. Pairing records the source and checksum. Players can reuse a verified local copy or download from the publisher or an eligible host.
2. Choose **Start sharing**. Check who can connect. **This PC only** restricts the invite to local clients.
3. Select **Copy invite**. The screen shows just the address and port. The copied link includes the invite key and certificate pin. Send the full link privately to players you trust.

When Core Launcher is running your managed server, you can pair the client or start and stop sharing without restarting Minecraft. Stop that server before changing the port, address or invite key. The sliders beside the main server button open memory and maintenance options.

If a shared mod differs, the review names the files. The client keeps the copy from its own pack. Check the publisher’s instructions or use **Choose another** before pairing. **Pair anyway** requires a second confirmation and may leave players unable to join. A local pack needs a corresponding published release for automatic client downloads.

### Find updates

Open **Content** and follow the counts beside **Mods**, **Shaders**, **Resource Packs** and **Modpack**. The modpack count includes unread notices for the installed release. Older notices remain in the history.

On a managed server, **View modpack update** opens the notification list. Reviewing a notice clears its unread count. The version reminder stays on the server overview until you install the update or select **Hide these updates**. You can show it again in **Profile settings → Versions**.

The optional **App settings → Web panel** controls the servers you select. Enter a username and password, keep **This computer only** checked for local use, then select **Start**. **Stop** disables automatic launch until you start the panel again. Generate and copy invites on the host desktop.

### Control player downloads

On a server that shares individual files, open **Content → Resource Packs** or **Content → Shaders**. In **Library**, check **Required** next to any pack players need to download. In the web panel, check **Required download** and select **Save**. New packs start as optional. Players still choose which graphics settings to use in Minecraft. Paired modpacks get their files from the selected client pack.

**Server settings → Overview → Allow downloads from this server** is on by default for new servers and existing settings that predate the switch. You can change it while the server runs. The web panel has the same option under **Server settings → Player downloads**.

- **On** lets invited players choose the server for shared mods, shaders, resource packs and the paired client pack. A server on the same network may be faster. Your upload speed matters.
- **Off** keeps the invite and file list working. Players can use matching local files or get matching versions from Modrinth. The server refuses new file requests, even from players who connected before the change. A file already being sent can finish. If a batch stops because the server refused a later file, the player's previous files stay in place.
- **Content → Show files** filters the current list to shared files without a Modrinth match. Match them on Modrinth, let players supply the exact files, or use **Allow downloads…** to enable direct downloads for all invited players. Disabled and server-only files stay out of this warning.

For a modpack, use **Switch to server** on the client before the download, or choose **Connection → Files & downloads → Shared file downloads**. Both launchers need support for pack sharing and the host needs a saved copy of the paired client archive. The host can also send cached files listed in that client archive. Other files come from their original providers. Switch back to GitHub or Modrinth at any time. Server worlds, private settings and server-only files are never part of this download.

If you turn direct downloads off, an older backup cannot turn them back on. A full restore or modpack rollback also keeps them off if the restored settings disable them or if the current settings were lost or damaged. Review this switch before sharing a restored server.

### Profile folders

**Upgrading a server in a synced folder?** Let sync finish and close any other copy of the world. Choose **Start server** as usual. On Windows, some sync providers block hard links to existing files. For supported Minecraft world upgrades, Core runs Minecraft’s own converter on a temporary local copy, verifies the result and saves the changes in the original folder. The server stays in place.

Core checks the latest eligible pre-upgrade backup against your world. If it can’t reuse it, it creates a world backup under **Backups**. Keep enough free space for the backup and the temporary files. Leave Core open while it works. If the world changes during conversion, Core stops the upgrade. Let sync finish before retrying. Use **Repair** if Core can’t verify the installed server files.

Open the Core Launcher menu and select **Add profile or server** to add another game. Each name suggests a new subfolder under `Clients` or `Servers`. A modpack starts with the pack’s name. Change the name to update the preview. **Change** selects another parent folder. **Default** restores the suggested parent. Core never merges a new game with an existing folder.

| Build | Default game folders |
| --- | --- |
| Installed | `%LOCALAPPDATA%\Core Launcher` |
| Portable alpha | `%LOCALAPPDATA%\Core Launcher Alpha` |
| Preview | `%LOCALAPPDATA%\Core Launcher Preview` |
| Custom `--profile` | An adjacent folder with ` Instances` appended to the launcher folder name |

For example, the installed build suggests `%LOCALAPPDATA%\Core Launcher\Clients\Mindplex` for a profile named Mindplex. Typing the name or testing an invite creates no game folder. A server pack review reserves an empty destination. Leaving the review discards that folder if it still belongs to the wizard and remains empty. Renaming a saved entry changes its display name and keeps its files in place.

To reopen a saved profile, choose **Play Minecraft → Open existing** for a main-menu profile or **Join a server → Open existing** for an invited client. **Settings → Account** and **Game files** are specific to main-menu profiles. Invited clients use **Connection** for their host and shared files.

To move a client, close Minecraft and open **Settings → Game files** for a standalone profile or **Connection → Files & downloads** for an invited client. Select **Move folder…** and choose the new parent folder. Core keeps the current folder name. Check both paths, then select **Move folder**. All versions, saves, mods, settings and screenshots move together. When moving across drives, Core verifies the copy before removing the originals.

### Screenshots

Press **F2** in Minecraft. In Core, select **Screenshots** beside **Content** on a standalone or invited client. The gallery shows the active game folder’s images, newest first. **Open folder** opens the originals in Explorer.

Select a thumbnail to see the whole image. A single screenshot opens directly. Click the picture to zoom and move the pointer to inspect it. Use the left and right arrow keys to browse. **Esc** exits zoom, then returns to the grid.

**Copy image** or **Ctrl+C** copies the original resolution. **Delete** asks before moving that screenshot to the Windows Recycle Bin. If it changed since you opened it, refresh the gallery first.

### Connect and play

If you see **Missing key**, ask the host to select **Copy invite** and send the full link. The address alone cannot connect a player. When you change hosts, an incomplete link leaves your saved connection in place.

**Play** shows the next action. You must sign in and own Java Edition to connect or play. Your Java profile supplies the player name. Download any **Required files** before playing. **Optional files** lists extras you can skip. If Minecraft is already running, **Return to game** requests its window from Windows. Use Alt+Tab if Windows keeps focus elsewhere. **Stop Minecraft** closes this game.

If your host stops sharing a mod, **Disable mods** keeps the old copy on this PC with a `.disabled` extension. Check **Content → Mods → No longer shared** to see those files. **Keep** moves a file into **My Mods** without turning it on. If a mod you still use depends on that file and no other copy supplies it, **Keep dependencies** keeps it active.

When you review a new matching pack with more than 20 mods, check **Max RAM (GB)**. For a new profile, the suggested limit depends on the mod count and the memory on this PC. A saved limit stays in place unless you edit it. The launcher applies changes only if installation succeeds. **Launch options** lets you adjust the limit later. If Minecraft exits with a Java heap error, select **Adjust memory**.

**Connection → Host & player** holds the invite, connection refresh and player settings. **Files & downloads** has file checks, repair and the preferred source for shared files. By default, Core gets individual files from Modrinth and paired packs from their original publisher. If the server message still mentions an older version, check the paired release under **Files & downloads**. Updating a pack keeps the host's custom message.

The picture beside your name comes from your Minecraft skin, including the hat layer. If Core cannot load it, a profile icon appears instead. This does not prevent play.

When Play finds an existing Minecraft version with a missing or incomplete game file, it offers **Repair files**. This includes older imported clients. The quick check covers the game JAR, libraries for Windows, asset index and logging configuration. Repair uses the official game and loader manifests, reuses verified files, and leaves worlds and mods in place. Use **Check files** for a full check of assets and available checksums. A server-managed pack has its own repair review under **Content**.

If **Client pack needs repair** appears, check the filenames marked **Missing** or **Changed**. Choose **Verify files** to check again after fixing a file yourself. **Review repair** compares your files with the paired pack before you decide what to replace. Core recognizes local settings even when a mod moves a JSON configuration to a hidden filename during play.

When a host allows it, use **Switch to server** on **Play** or **Content** to download shared files directly. **Switch to Modrinth** changes the preference back. When only some files have a Modrinth match, **Use both** approves just that selection. The unmatched files come from the host.

If the host turns direct downloads off, the selector disappears and your preference stays saved. **Ask host** marks files that need a source. You can still download the other files from **Content**. If the host changes the setting while you are connected, use **Refresh** to see the change immediately.

During a transfer the launcher shows the source and a measured download rate. The rate disappears when network activity ends. **This PC** marks a local copy being checked. A single archive shows bytes when the size is known. For a group of files, the bar counts completed files in the whole group, including verified copies already on disk.

### Portable alpha

The numbered [Windows alpha](windows-releases.md#portable-alpha) uses `%APPDATA%\Core Launcher Alpha` for settings by default. Its settings, saved accounts and server list are separate from the regular preview and installed release. The suggested folders above keep new test games separate as well.

### Microsoft sign-in

**Live check, December 24, 2026** · Core Launcher signed in with its own registered app ID, verified Java Edition ownership and loaded the player profile. This one-time check saved no account and ended before game launch or a server connection. Server management works independently.

- Choose **Sign in with Microsoft**. Finish in your usual browser, then return to Core Launcher. **Open browser again** resumes the same attempt. **Cancel** closes the local sign-in listener. Never paste a sign-in code or browser address into a bug report.
- **Checking saved login** shows the current step and elapsed time. Choose **Cancel** if it takes too long. **Retry saved login** starts a new check. Cancelling keeps the saved account. Play still requires verification.
- If Minecraft reports **Invalid app registration**, Microsoft and Xbox sign-in succeeded. The launcher needs [Minecraft API access](https://help.minecraft.net/hc/en-us/articles/16254801392141) before it can check your game license. You can leave your account settings alone.
- Core Launcher checks Java Edition ownership and the player profile on sign-in and before launching a game. A server setting cannot grant access. A previous offline name cannot be used to play. To switch a legacy world to **Online Mode**, make a backup first. Player IDs can change, affecting inventories and permissions. Core Launcher leaves that decision to the host.
- For contributors, the desktop uses [authorization code flow with PKCE](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow) and a local browser return address. The public client ID is built in. Forks should register their own public desktop client, set `MINECRAFT_CORE_MS_CLIENT_ID` at build time and request [Mojang approval](https://aka.ms/mce-reviewappid). This setting is a public ID. Never put passwords, secrets or tokens in it.
- Core Launcher protects saved credentials through Windows. Sign in again after upgrading from Minecraft Core. Create a fresh invite when moving a host. Do not copy tokens between config files. Pairing stores a protected copy of the confirmed invite in the app profile. A missing pin or secret in the client folder can be recovered for that same client and host. Use **Connection → Host & player → Change invite** to confirm a changed host.
- In **Play**, a saved connection retries while disconnected. It checks the host once a minute and the matching file requirements every five minutes while visible and idle. A changed host certificate requires a new invite.
- Closing the app asks to stop running games. Use **Force stop** only if normal server shutdown fails. To remove an entry, open its settings or click the trash icon in the profile switcher. **Remove entry** keeps its files in place.
- **Also permanently delete game files** starts unchecked. Core only offers deletion for an unshared folder it can verify it created. Review the path before choosing **Delete permanently**. This deletes all content inside it, including worlds, mods, all versions and local backups. There is no recovery copy. Imported folders stay on disk.

For a disposable profile, launch the EXE from PowerShell with an absolute path. `--profile` takes precedence over `MINECRAFT_CORE_RUST_PROFILE`. A normal double-click shows the window. The installed app honors **Start minimized to tray** when Windows starts it at sign-in. Add `--start-minimized` to an explicit command to start directly in the tray.

```powershell
.\minecraft-core.exe --profile "$env:LOCALAPPDATA\MinecraftCoreQA\Review"
```

## Appearance and logs

**App settings → Appearance** follows the PC’s local clock by default. Light moves across the whole landscape throughout the day and night. The scene updates every second, including the sun from 06:00 to 18:00 and the moon from 18:00 to 06:00. These times are fixed and require no location access. **Preview a day** plays a 24-second cycle. **Daylight**, **Sunset** and **Night** hold the light in place.

**Landscape motion** animates the water, smoke, trees, sky and birds. **Seasonal effects** adds autumn leaves, bats and pumpkins in October, and lights and snow in December. Both switches start on and can be changed independently. Minimized and tray windows stop drawing. Restoring the app reads the current clock. The web panel keeps a still image.

**App settings → Report a bug** opens GitHub Issues. Nothing is attached. Reports are public. Keep contact details, sign-in links, server addresses and invites private.

**Open log** on an error opens the corresponding entry. **Ctrl+L** or **App settings → Diagnostics → Open app log** opens the full application history. Use **Issues** for warnings and errors, **Ctrl+F** to search and **Copy entry** for one event. **Export** saves events matching the current filters. **Clear view** hides earlier entries until you select **Show history**. If saving pauses, export a copy before closing the app. **Retry saving** writes the buffered events once the folder is writable. Older buffered entries can drop out at the selected memory limit.

For a Modrinth error, look for the project, release, loader and number of verified and skipped versions. A malformed older entry is skipped. If no download can be verified, installation stops. Search terms are omitted from these diagnostic fields.

The Minecraft process has its own **Game log**. For server output and commands, open **Console**. The players list scrolls independently of the log. Select a player for moderation actions. Review any log before sharing it. Paths, usernames and server addresses may still be present.

The console and the web panel show two different memory readings. **Java** shows the running process’s [memory use in Windows](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters). **Heap limit** is the [maximum Java heap](https://docs.oracle.com/en/java/javase/21/docs/specs/man/java.html) you configured. The whole process can use more than this limit.

## Manage profiles, content and backups

1. Open **Core Launcher** to switch instances. Hosts have **Server**, **Players**, **Content** and **Backups**. Players have **Play**, **Content** and **Connection**.
2. Try **Content → Mods**. **Browse** opens Modrinth. On a server, choose **Server only**, **Client only**, **Both** or **Unassigned** right on a result. A simple compatible release installs immediately and keeps the search open. Extra dependencies, conflicts and replacements get a review. Select the name or **Versions** to inspect other releases. Shaders and resource packs are in the same section.
   When a mod needs other files, the window names it and counts its required dependencies. **Supports** shows where each mod can run according to Modrinth. **Install on** shows where Core will put each file. On a host, choose **Both** beside a compatible library to add a second copy while keeping the main mod in place. For example, Mod Menu can stay on the client while Fabric API goes to both sides. Choose the original side to undo. Required files always stay with the mod that needs them.

   Changing **Main mod** resets those choices. Core checks the other side for additional requirements and existing files before you confirm. **Not listed** means Core could not confirm support. **Cancel** leaves the files untouched.

   In **Library**, enabled mods appear first. Scroll to **Disabled mods** to turn one back on. On a joined client, **My Mods** counts extra local files separately from identical **Required Mods**. Use **Show required** to manage your existing local copies. A different or disabled copy stays visible.

   On a host, updating one file keeps the remaining offers in **Updates** or **Library**. **Check for updates** starts a fresh check. If a required library is disabled, review the proposed replacement and reactivation before confirming. Optional files are separate choices and can stay unchecked.

   If two active copies in one folder are marked **Duplicate**, expand the version you want in **Content** and choose **Keep this**. Check the filenames before confirming. Core moves the other copies to recovery. On a joined client, **Repair mods** can clear an older copy without downloading the current file again.
3. On a client, review the source of each download, open **Launch options** for memory settings and select **Play** when ready.
4. In **Backups → Saved backups**, choose **World only** or **Full server** and select **Back up now**. Check the scope before restoring. Use **Cleanup** to preview which automatic backups would be removed.

   In **Schedule**, enable **Automatic backups** and choose when to run them. The launcher needs to stay open, including in the system tray. **Only after player activity** skips a scheduled run and its cleanup if nobody played since the previous automatic backup. A player still online counts. **Run on app launch** respects the same rule. **Back up now** and **Run schedule now** always run when you ask.

   New schedules start with the activity check on. Existing active schedules keep their previous behavior until you switch it on. Core uses player connections and player save timestamps. Leave the check off if you want to capture unattended farms, automated edits or changes to server settings during idle periods.
5. Close Core Launcher before using the same folder in another launcher.

## Customize an installed modpack

Open **Content → Mods → Customize mods** on the server. Review **Detach and keep all files** before confirming. Detaching keeps the files, worlds and history, ends pack updates and client pairing, and lets you edit individual mods. Use the restore point if you need to return to the managed pack.

When the host stops offering the pack, open **Content** on a connected client. Choose **Manage mods separately → Keep files and switch**. Minecraft must be closed. The client checks the host again before removing its pack record. It preserves the installed files. Check the shared mods before playing.

The mod list checks each shared file as part of the current refresh. It reuses that result to display matching files. File edits and launches still check the files independently. For [Forge](https://docs.minecraftforge.net/en/1.20.x/gettingstarted/modfiles/) and [NeoForge](https://docs.neoforged.net/docs/1.21.10/gettingstarted/modfiles/), a mod that defers its version to the JAR displays the manifest version when available.

While a pack is managed, the launcher reports local settings separately from changes that require repair. A mod rewriting its options after first launch need not block Play. The next update still checks local changes before replacing anything.

## Protect existing instances

Keep backups outside the game folder. A copied profile can still point to the original files. When testing a copy, register the folder separately and check the path before starting it. Review auto-start and scheduled backups before reopening the app. A host and its matching client each need their own folder.

A restore compares files before replacing them. It skips writing identical copies and still checks them for later edits. For an existing managed server, a rollback checks that the restored server boots privately and again in its final folder.

Keep each modpack restore point's ZIP and JSON file together. Core can track up to 200,000 files and folders in a restore point, with up to 64 MiB for the file list and its checksums. Older builds that limit this file to 8 MiB may hide larger restore points. Use the build that created them or a newer one to roll back.

If **Recent changes may not have saved** appears, choose **View log**. Minecraft reported a shutdown error or returned an unsuccessful exit code during a requested stop. Core cancels a restart or file change waiting for that stop. It keeps the world locked while Java is still running. Wait for Java to exit, keep a copy of the world and its latest log, and check the last save before trying again. **Force stop** can lose unsaved changes.

If the launcher reports an interrupted change, use **Recover files** before resuming. Close any other launcher using the folder. Keep the transaction folder intact until recovery succeeds. The launcher checks the files it is about to replace and stops if another program has changed them. A recovery request may ask to stop the running instance.

Installing an older launcher cannot undo changes made by a newer version of Minecraft. Keep a backup from before the change, including your mods and configuration.

## Build

The development build opens a separate profile in `%APPDATA%\Minecraft Core Rust Preview`. To try the portable build, extract the ZIP and open **minecraft-core.exe**. It keeps updates disabled. Close the installed launcher before testing a copy of an instance.

Run from the repository root in a Windows x64 developer shell with Rust 1.93 or newer. Windows builds also need a JDK 17 or newer. Put `javac` on PATH or set `JAVAC` to the compiler path. Players use the installed server runtime. Install the corresponding C compiler, linker and Windows resource compiler. For MSVC, run inside the Visual Studio developer shell with the Windows SDK. For GNU, put the matching x64 MinGW-w64 tools and `windres.exe` on PATH. Set `RC` to override the resource compiler. Use PowerShell 7 for the scripts.

```powershell
cargo build --release --locked
cargo run --release --locked -- --profile "$env:LOCALAPPDATA\MinecraftCoreQA\Review"
.\scripts\package-rust.ps1
```

Packaging writes the standalone preview folder, its ZIP and its SHA-256 file under Cargo's target directory in `packages`. Use `-OutputDirectory` for a different destination. The script generates dependency notices, checks version resources, hashes the delivered files and compares them with the extracted ZIP entries.

**Distribution builds** use a separate opt-in `distribution` feature. `.\scripts\package-rust.ps1 -Installer -MakeNsis 'C:\path\to\makensis.exe'` packages a per-user Windows installer with a native Core Launcher window. New installs use `%LOCALAPPDATA%\Programs\Core Launcher`. [Updates and removal](windows-releases.md#install-update-and-uninstall) preserve existing game folders by default. The default installed profile is `%APPDATA%\Minecraft Core Rust`. The release check looks for an exact native installer name and digest on a stable project release. The preview does not poll for or run application updates. This script performs no publishing or code signing.

The installed app checks for new releases on startup and every 12 hours. Use **View details** in the notice or **App update** in the title bar. **Remind me later** keeps the update available. **Skip version** hides reminders for that version. You can still find it in **App settings → Updates**.

Core servers require the same launcher version on the host and the player’s PC. Check the host version before installing an update. A regular **Play Minecraft** profile can start independently.

For the pinned NSIS toolchain, local updater tests and the publication procedure, see [Windows releases and updates](windows-releases.md).

## Verify

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo clippy --workspace --all-targets --no-default-features --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --locked --no-default-features
cargo test --workspace --locked --all-features
cargo test --workspace --locked --release
cargo test --workspace --locked --release --all-features --lib --test updates
.\scripts\test-rust-shell.ps1 -Cycles 20 -Measure
.\scripts\test-rust-shell.ps1 -Cycles 5 -Measure -Taskbar
```

The regular tests use temporary profiles and local fixtures. The shell script runs the native window lifecycle test in release mode. It checks launching in the tray, a second invocation's activation signal, first frame, repeated minimization, restore and clean exit. The default test minimizes to the tray. With `-Taskbar` the first minimize must keep the window on the taskbar. Both paths check that the number of rendered frames stays constant until restore. With `-Measure` it samples memory and process CPU time through 57 seconds before opening and again after minimizing. These timings include the Rust test harness. Measure the packaged executable separately.

### Standalone game installs

Run these checks before shipping changes to the downloader or launch arguments. They download official files to temporary folders, verify the installation and prepare the game command. They need no saved account and stop before starting Minecraft.

```powershell
cargo test --locked --all-features --test client -- --ignored --nocapture --test-threads=1 fresh_legacy_install_verifies_named_resources_and_launch_arguments virtual_assets_survive_the_change_from_session_to_access_token
cargo test --locked --all-features --lib -- --ignored --nocapture --test-threads=1 standalone_legacy_install_survives_reopening standalone_current_release_download_and_menu_arguments
cargo test --locked --all-features --lib -- --ignored --nocapture --test-threads=1 version_switch_live_files_and_launch_arguments pack_version_live
```

The first command checks a fresh 1.0 installation, repair after an interrupted download, and the shared virtual assets for 1.6.4 and 1.7.2. The second checks the current default release and reopens a 1.0 profile created from the version picker. The third changes Minecraft versions and personal pack releases from Modrinth and GitHub. It checks that one save directory and its latest contents survive each switch using simulated world headers. For gameplay verification, sign in with a licensed account on a separate test profile, select **Install & play** and confirm the Minecraft title screen appears.

### Catalog and multiplayer

The optional catalog walkthroughs download public files into a temporary folder. They exercise a single-file install on both sides and a client-only mod with two required libraries. Neither test launches Minecraft.

```powershell
cargo test --locked --lib browse_fabric_api_title_versions_and_install -- --ignored --nocapture
cargo test --locked --lib browse_reviews_client_dependencies -- --ignored --nocapture
```

The following tests are opt-in. Each live launcher test copies data into temporary instances. They need the relevant providers to be reachable, disk space for game downloads and an interactive desktop with working graphics for the join tests. They can open Minecraft windows. The reference harness defaults to this repository when its original Node dependencies are installed. The server test requires a **previously accepted Minecraft 1.21.1 EULA** in a QA server folder. Live player tests require a verified account. Set `MC_QA_INTERACTIVE_LOGIN=1` only for a supervised test where you can complete Microsoft sign-in. The client fixture needs a prepared vanilla 1.21.1 instance including Java 21, assets, libraries and versions. Do not use a live game folder for either value.

```powershell
$env:MC_QA_SERVER = 'C:\QA\Server'
$env:MC_QA_CLIENT = 'C:\QA\Client'
cargo test --locked --lib desktop_to_desktop_join -- --ignored --nocapture
cargo test --locked --release --test join -- real_ --ignored --test-threads=1 --nocapture
cargo test --locked --test install --test client --test mods --test remote --test process -- --ignored --test-threads=1 --nocapture
```

The **legacy server** test uses the project's NT-13 fixtures. `MC_QA_LEGACY_FORGE` points to a working Forge 1.20.1 / 47.4.13 folder with Java 17. `MC_QA_LEGACY_SERVERS` contains `forge-1.12.2-missing-assets`, `paper-label-1.21.1` and `snapshot-24w33a`. The latter two folders contain Java 21 and their own previously accepted EULAs. The test checks the original repair error in the first folder and launches copies of the three runnable servers with fresh worlds. Use trusted, isolated fixtures. Java runs code from those folders.

```powershell
$env:MC_QA_LEGACY_FORGE = 'C:\QA\Forge Server'
$env:MC_QA_LEGACY_SERVERS = 'C:\QA\nt13'
cargo test --locked --release --test join -- original_server_folders --ignored --nocapture
```

For a large local library or the live public pack workflow, use the opt-in checks below. The library test generates temporary JARs, scrolls the native list and queries the private host. The pack example uses the real provider, archive, pairing, installation and verification services. With `MC_QA_FRESH_CACHE=1`, the example and desktop walkthrough create empty caches inside each temporary run and remove them with that run. Existing caches stay untouched. Leave the variable unset to reuse downloads across tests in the same QA directory.

```powershell
cargo test --release --locked --lib browse_hover_paint_times -- --ignored --nocapture
cargo test --locked --lib browse_fabric_api_title_versions_and_install -- --ignored --nocapture
cargo test --release --locked --lib large_mod_library_workload -- --ignored --nocapture
cargo test --release --locked --test management four_hundred_shared_mods -- --ignored --nocapture
cargo test --release --locked --lib download_routes_follow_the_host -- --ignored --nocapture
$env:MC_QA_PACK_TEST = 'C:\QA\Pack timing'
$env:MC_QA_SERVER = 'C:\QA\Server'
$env:MC_QA_FRESH_CACHE = '1'
cargo run --release --locked --example pack_timing -- --install
cargo run --release --locked --example pack_timing -- --modrinth --install --separate-player
cargo run --release --locked --example pack_timing -- --modrinth --server-only --ready
cargo run --release --locked --example pack_timing -- --cobblemon --server-only --ready
cargo run --release --locked --example pack_timing -- --better-mc --server-only
cargo run --release --locked --example pack_timing -- --prominence --server-only
cargo run --release --locked --example pack_timing -- --server-only --ready
cargo run --release --locked --example pack_timing -- --rejoin --check-save
cargo test --release --locked --lib github_server_to_player_through_native_views -- --ignored --nocapture
$env:MC_QA_VERSION = 'OdTbhRit'
$env:MC_QA_SHA256 = 'fb1d2265430f65633ed934d1930f2e6135af36fc9e0941f201d683e213dec2d1'
$env:MC_QA_EXPECTED_MODS = '292'
cargo test --release --locked --lib player_download_until_ready -- --ignored --nocapture
```

The default GitHub test uses TerraFirmaGreg 0.13.21 and its MultiMC client export. `--modrinth` selects Adrenaline for Minecraft 1.21.1. `--separate-player` uses an empty player cache. `--install` requires the existing QA server EULA acceptance. For trusted packs, use `--join` or `--rejoin` to boot a temporary loopback server and join once or twice with an authenticated player. These commands run downloaded Java and mod code. The printed network counter is for tracked file transfers and excludes provider metadata and requests made by Java.

The [player installation comparison](testing/player-installation.md) starts when a player requests a download and ends when the client is ready. The native test prepares a separate loopback host before starting the clock. It installs the selected client pack with a new profile and cache, then checks the installed mod count and runtime. It uses an isolated test account fixture for installation only and never clicks **Play**. For a different compatible export, supply the Modrinth version ID, SHA-256 of the archive and expected client mod count.

The [earlier server comparison](testing/server-comparison.md) measured a separate operation through the first successful Minecraft server status response. Some results there used modified server files. The current timing example checks server mod counts and player-only recommendations before installation. Its **Better MC** and **Prominence II** commands above inspect the server files without starting a game. `--ready` starts a private server, waits for its status response, then shuts down and verifies the files. It uses 4 GiB for Adrenaline and 8 GiB for the other packs. Add `--default-ram` to use the desktop default. A successful file review does not guarantee that a publisher’s pack will boot.

Add `--check-save` to a join test to place a lodestone in the disposable world. The guest stays connected for a minute. After shutdown a second server process must find the block in that world and exit cleanly. The check only runs in the temporary test instance.

The GitHub desktop test requires `MC_QA_PACK_TEST` and `MC_QA_SERVER`. It checks the pinned archive digests, uses independent host and player caches and follows **Install and start** through pairing and sharing. It checks that pairing and sharing keep the original server running. The test keeps online authentication enabled and uses a verified player. It uses the copied invite to install the suggested player pack, checks the player list for 60 seconds, shuts down both games and checks the voice settings and installed files. As with the timing example, run this test only if you trust the pinned pack and its Java code.

The managed join test uses two small generated archives with fixture release metadata. It verifies the server boot, HTTPS pairing, rejection of missing and modified client files, game join, live backups, clean shutdown, client uninstall and server rollback. It does not measure download speed for a public pack.

The two-desktop test creates independent host and guest profiles. It sends simulated pointer and keyboard events to the real Rust views, provides the paths that the folder chooser would return and uses an in-memory clipboard. The server and game are real processes. The test checks that the host shows the player online and both processes exit normally.

For the optional cross-implementation checks, install the original application's npm dependencies in a separate checkout of the same reference version. The tests run the reference HTTPS routes and session broker on loopback. They also round-trip generated manifests and pairing records through both file readers. The Node harness in `rust/tests/reference` is never packaged.

```powershell
$env:MC_QA_REFERENCE = 'C:\QA\minecraft-core-reference'
cargo test --locked --test interop -- --ignored --nocapture
```

With all QA paths and the three player test values above set, run the native suite serially with `cargo test --workspace --locked --release -- --include-ignored --test-threads=1`. The account tests use local responses and never ask for Microsoft credentials.

## Source map

| Area | Rust source under `rust/src` |
| --- | --- |
| Window, tray, setup, settings and native views | `desktop.rs` and `desktop/` |
| Profile and instance state, safe file replacement and recovery | `profile.rs`, `storage.rs`, `transaction.rs` |
| Launch, server coordination, Java and game installs | `control.rs`, `process.rs`, `runtime.rs`, `install.rs`, `client.rs` |
| Accounts, invites, host sync and browser controls | `auth.rs`, `management/`, `panel/` and their parent modules |
| Mods, archives, pack ownership, companions and release monitoring | `catalog.rs`, `mods.rs`, `archive.rs`, `packs/` |
| Backups, scheduling, networking, logging and application updates | `backup.rs`, `schedule.rs`, `net.rs`, `diagnostics.rs`, `update.rs` |
