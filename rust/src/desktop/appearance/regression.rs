//! Check the painted output, including clip rectangles for scrollable pages.
//! Keep these independent of exact text widths when a fallback font is used.
use super::*;

impl Capture {
    pub(super) fn shown(&self, label: &str) -> Rect {
        let matching = self
            .labels
            .iter()
            .zip(&self.clips)
            .filter(|((name, _), _)| name == label);
        for ((_, r), clip) in matching.clone() {
            if clip.expand(2.).contains_rect(*r)
                && Rect::from_min_size(Pos2::ZERO, vec2(self.width as f32, self.height as f32))
                    .contains_rect(*r)
            {
                return *r;
            }
        }
        panic!(
            "Missing or clipped {label:?} at {} × {}. Matches: {:?}",
            self.width,
            self.height,
            matching.collect::<Vec<_>>()
        );
    }
    fn count(&self, label: &str) -> usize {
        self.labels.iter().filter(|(name, _)| name == label).count()
    }
    pub(super) fn absent(&self, text: &str) {
        assert!(
            !self.labels.iter().any(|(s, _)| s.contains(text)),
            "Unexpected text: {text}"
        );
    }
    fn vertical(&self, labels: &[&str]) {
        for pair in labels.windows(2) {
            let first = self.label(pair[0]);
            let second = self.label(pair[1]);
            assert!(
                first.bottom() < second.top(),
                "{pair:?} {first:?} {second:?}"
            );
        }
    }
    fn horizontal(&self, labels: &[&str]) {
        for pair in labels.windows(2) {
            let first = self.shown(pair[0]);
            let second = self.shown(pair[1]);
            assert!(
                first.right() < second.left() && (first.center().y - second.center().y).abs() < 6.,
                "{pair:?} {first:?} {second:?}"
            );
        }
    }
    fn dock(&self, client: bool) {
        let y = self.height as f32;
        let mut right = 0.;
        let items: &[&str] = if client {
            &["Play", "Content", "Screenshots", "Connection"]
        } else {
            &["Server", "Players", "Content", "Backups"]
        };
        let wrong_role = if client { "Backups" } else { "Play" };
        assert!(
            !self
                .labels
                .iter()
                .any(|(s, r)| s == wrong_role && r.top() > y * 0.85)
        );
        for &item in items {
            let rect = self
                .labels
                .iter()
                .find(|(text, r)| text == item && r.top() > y * 0.85)
                .unwrap_or_else(|| panic!("Missing dock tab {item}"))
                .1;
            assert!(
                rect.left() > right + 14. && rect.bottom() < y && rect.height() >= 9.,
                "{item}: {rect:?}"
            );
            right = rect.right();
        }
    }
    fn edge_contrast(&self, bounds: Rect) -> u8 {
        (bounds.top().max(0.) as usize..(bounds.bottom() as usize).min(self.height))
            .flat_map(|y| {
                let row = y * self.width;
                self.pixels[row + bounds.left().max(0.) as usize
                    ..row + (bounds.right() as usize).min(self.width)]
                    .windows(2)
                    .map(|pair| pair[0][0].abs_diff(pair[1][0]))
            })
            .max()
            .unwrap()
    }
}

#[test]
fn long_github_asset_labels_keep_the_archive_type_visible() -> Result<()> {
    for (w, h) in [(778, 544), (800, 600), (1200, 800), (1523, 1032)] {
        let v = frame("pack-terrafirmagreg", w, h)?;
        v.dock(false);
        assert!(v.shown("Client only").bottom() + 22. < v.shown("Backups").top());
        v.shown("TerraFirmaGreg-Modern");
        v.shown("Download server pack");
        assert_eq!(v.count("0.13.21"), 1);
        assert_eq!(v.count("Client only"), 1);
        for suffix in [
            "multimc.zip",
            "serverpack.zip",
            "modrinth.mrpack",
            "curseforge.zip",
        ] {
            let (text, _) = v
                .labels
                .iter()
                .find(|(label, _)| label.ends_with(suffix))
                .unwrap_or_else(|| panic!("No {suffix} at {w} × {h}"));
            v.shown(text);
        }
    }
    Ok(())
}

#[test]
fn scheduled_backups_show_the_next_run_and_cleanup_has_an_explicit_review() -> Result<()> {
    let schedule = frame("backups-schedule", 1200, 800)?;
    schedule.horizontal(&["Saved backups", "Schedule", "Cleanup"]);
    schedule.vertical(&[
        "Automatic backups",
        "Frequency",
        "Weekly",
        "Only after player activity",
        "Runs Tuesday at 04:15",
    ]);
    schedule.absent("Review cleanup");
    let v = frame("backup-preview", 1200, 800)?;
    v.horizontal(&["Deletion is permanent.", "Free 300.00 MB"]);
    v.vertical(&[
        "To delete (1)",
        "First World",
        "To keep (2)",
        "Survival",
        "Exploration",
        "Delete 1 backup",
    ]);
    v.horizontal(&["Cancel", "Delete 1 backup"]);
    let small = frame("backup-preview", 778, 544)?;
    small.shown("Deletion is permanent.");
    small.shown("First World");
    small.horizontal(&["Cancel", "Delete 1 backup"]);
    Ok(())
}

#[test]
fn cleanup_suggestions_explain_their_actual_effect_and_all_three_policies() -> Result<()> {
    let v = frame("backup-optimization", 1200, 800)?;
    v.horizontal(&["Suggestions", "3 eligible  ·  600.00 MB  ·  Stable"]);
    v.vertical(&[
        "Over the backup count limit",
        "Raise the limit to keep more of your older backups.",
        "Set to 3 backups",
    ]);
    v.horizontal(&["Keeps all current backups", "Set to 3 backups"]);
    let presets = frame("backup-presets", 1200, 800)?;
    presets.vertical(&[
        "Cleanup presets",
        "Conservative",
        "15 backups",
        "Balanced",
        "8 backups  ·  90 days  ·  8 GB",
        "Aggressive",
        "5 backups  ·  45 days  ·  5 GB",
    ]);
    for (s, a) in [
        ("15 backups", "Use conservative"),
        ("8 backups  ·  90 days  ·  8 GB", "Use balanced"),
        ("5 backups  ·  45 days  ·  5 GB", "Use aggressive"),
    ] {
        presets.horizontal(&[s, a]);
    }
    assert_eq!(presets.count("Keeps all current backups"), 4);
    Ok(())
}

#[test]
fn backup_rename_stays_centered_with_cancel_before_rename() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let v = frame("backups-rename", w, h)?;
        assert!((v.shown("Rename Backup").center().x - w as f32 / 2.).abs() < 6.);
        v.vertical(&["Rename Backup", "New name:", "Rename"]);
        v.horizontal(&["Cancel", "Rename"]);
    }
    Ok(())
}

#[test]
fn watch_interval_and_history_are_available_without_empty_history_boilerplate() -> Result<()> {
    let versions = frame("versions", 1200, 800)?;
    versions.shown("Watched mods");
    versions.absent("Watched mods (0)");
    let empty = frame("watch-empty", 1200, 800)?;
    empty.vertical(&[
        "Watched mods (0)",
        "Use the bell beside a mod to watch for a compatible release.",
        "Minecraft",
    ]);
    empty.absent("Every 12h");
    empty.absent("Clear history");
    let list = frame("watch-list", 1200, 800)?;
    for label in [
        "Watched Example",
        "1.21.1 / neoforge 21.1.1",
        "Available Example",
        "1.2.3",
        "1.20.1 / fabric 0.16.10",
        "Every 12h",
        "Clear watches",
        "Clear history",
    ] {
        list.shown(label);
    }
    assert!(
        list.labels
            .iter()
            .any(|(s, _)| s.starts_with("added ") && s != "added -")
    );
    let edit = frame("watch-settings", 1200, 800)?;
    edit.shown("Interval");
    edit.shown("12 hours");
    edit.horizontal(&["Cancel", "Save"]);
    Ok(())
}

#[test]
fn interrupted_work_displays_one_recovery_view_instead_of_blocked_tabs() -> Result<()> {
    for name in ["pack-pending", "pack-blocked"] {
        let v = frame(name, 800, 600)?;
        v.vertical(&["Recover your server", "Recover files"]);
        v.horizontal(&["Recover files", "Check again"]);
        v.absent("Overview");
        v.absent("Install modpack");
        v.absent("Manual review required");
        v.absent("Back");
    }
    Ok(())
}

#[test]
fn companion_selection_inspection_review_and_pairing_each_have_one_next_action() -> Result<()> {
    let v = frame("companion-selected", 1200, 800)?;
    v.horizontal(&["Test Pack - Client.mrpack", "2.0 MB"]);
    v.horizontal(&["Test Pack - MultiMC.zip", "3.8 MB"]);
    v.vertical(&[
        "Test Pack",
        "GitHub  ·  1.0.0",
        "Client pack",
        "Test Pack - Client.mrpack",
        "Test Pack - MultiMC.zip",
        "Download & check",
    ]);
    v.horizontal(&["Download & check", "From GitHub  ·  2.0 MB"]);
    let active = frame("companion-inspect", 1200, 800)?;
    active.horizontal(&["Inspecting matching client pack", "Cancel request"]);
    active.absent("Refresh list");
    active.absent("Pair client pack");
    for (w, h) in [(778, 544), (800, 600), (1024, 640), (1200, 800)] {
        for (view, action) in [
            ("companion-selected", "Download & check"),
            ("companion-review", "Pair client pack"),
        ] {
            let screen = frame(view, w, h)?;
            let label = screen.shown(action);
            let clip = screen
                .labels
                .iter()
                .zip(&screen.clips)
                .find(|((t, _), _)| t == action)
                .unwrap()
                .1;
            assert!(
                label.bottom() + 17. < clip.bottom(),
                "{view} {w}x{h} {label:?} {clip:?}"
            );
        }
    }
    let review = frame("companion-review", 778, 544)?;
    review.vertical(&[
        "Test Pack - Client",
        "Minecraft 1.21.1  ·  Fabric 0.16.12",
        "1.2 MB extra files, plus the archive and game.",
        "Pair client pack",
    ]);
    review.shown("Pair client pack");
    let mismatch = frame("companion-different", 778, 544)?;
    mismatch.horizontal(&["Choose another", "Pair anyway"]);
    mismatch.absent("Pair client pack");
    mismatch.shown("Pair anyway");
    assert!(mismatch.shown("Pair anyway").bottom() + 10. <= 476.);
    let paired = frame("companion-paired", 1200, 800)?;
    paired.horizontal(&["Client pack paired", "Change pairing"]);
    paired.shown("Original client pack available on GitHub.");
    paired.absent("Download & check");
    paired.absent("Refresh list");
    Ok(())
}

#[test]
fn restore_point_shows_live_discovery_then_measured_bytes_and_a_cancel_action() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let scan = frame("versions-updating", w, h)?;
        scan.shown("Creating restore point");
        scan.shown("Scanning files  ·  12,480 found");
        scan.shown("Cancel");
        scan.absent("%");
        let writing = frame("versions-writing", w, h)?;
        writing.shown("Creating restore point");
        writing.shown("42%");
        writing.shown("Cancel");
        writing.shown("8.4 of 20.0 GiB  ·  96,312 of 130,352 files");
        let checking = frame("versions-verifying", w, h)?;
        checking.shown("Checking backup");
        checking.shown("80%");
        checking.shown("Cancel");
        checking.shown("12.0 of 15.0 GiB");
    }
    Ok(())
}

#[test]
fn version_compatibility_details_and_receipts_are_progressively_disclosed() -> Result<()> {
    let base = frame("versions-overview", 1200, 800)?;
    base.vertical(&[
        "Check compatibility",
        "Will be disabled (1)",
        "Test One",
        "Mod updates (1)",
        "Test Two",
        "Unchanged mods (1)",
        "Update server",
    ]);
    base.absent("Project: TwoTwo12");
    base.absent("Test Three");
    let expanded = frame("versions-expanded", 1200, 800)?;
    expanded.vertical(&[
        "Test Two",
        "A sample project with a newer version for this server.",
        "Project: TwoTwo12",
        "Unchanged mods (1)",
    ]);
    expanded.horizontal(&[
        "Source: Modrinth",
        "two.jar",
        "Project: TwoTwo12",
        "100K downloads",
        "800 followers",
    ]);
    let summary = frame("versions-summary", 1200, 800)?;
    summary.vertical(&[
        "Server updated",
        "Updated mods (1)",
        "Mods  ·  two.jar → two-2.1.jar",
        "Disabled mods (1)",
        "Mods  ·  one.jar",
        "Unchanged mods (1)",
        "Done",
    ]);
    summary.absent("Update server");
    frame("lower-versions-complete", 778, 544)?.shown("Done");
    Ok(())
}

#[test]
fn one_action_per_asset_type_groups_new_and_changed_files_but_keeps_removal_separate() -> Result<()>
{
    let v = frame("asset-inspection", 1511, 1041)?;
    v.vertical(&[
        "Downloads from your server with your approval",
        "Shaders",
        "New Lights.zip",
        "Rays.zip",
        "Old Lights.zip",
        "Resource Packs",
        "New Textures.zip",
        "Stone.zip",
        "Old Textures.zip",
    ]);
    v.horizontal(&["Rays.zip", "→ 2.0"]);
    v.horizontal(&["Stone.zip", "→ 2.1"]);
    for (w, h) in [(778, 544), (1200, 800)] {
        let v = frame("asset-inspection", w, h)?;
        v.horizontal(&["Shaders", "Remove Shaders (1)", "Sync Shaders (2)"]);
        v.horizontal(&[
            "Resource Packs",
            "Remove Resource Packs (1)",
            "Sync Resource Packs (2)",
        ]);
        v.absent("Update Shaders (1)");
        v.absent("Download Resource Packs (1)");
    }
    Ok(())
}

#[test]
fn saved_login_and_browser_prompts_are_compact_on_both_sign_in_screens() -> Result<()> {
    let loading = frame("checking-login", 800, 600)?;
    loading.shown("Checking saved login…");
    loading.shown("Cancel");
    loading.absent("Sign in with Microsoft");
    let pending = frame("authenticating", 800, 600)?;
    pending.shown("Opening your browser…");
    pending.shown("Cancel");
    for name in ["auth-code", "settings-auth-code"] {
        let v = frame(name, 800, 600)?;
        v.vertical(&[
            "Microsoft sign-in",
            "Finish signing in through your browser.",
            "Open browser again",
        ]);
        v.horizontal(&["Open browser again", "Cancel"]);
        v.absent("Copy code");
        v.absent("Check sign-in");
        v.absent("Offline player name");
    }
    Ok(())
}

#[test]
fn operation_results_offer_only_the_actions_for_the_verified_outcome() -> Result<()> {
    let cancel = frame("pack-cancelled", 1200, 800)?;
    cancel.shown("Cancelled");
    cancel.shown("No server files were replaced.");
    cancel.absent("Open details");
    cancel.horizontal(&["Review again", "Change selection"]);
    cancel.absent("Review restore point");
    let rollback = frame("pack-rolled-back", 1200, 800)?;
    rollback.shown("Update failed. Server restored.");
    rollback.horizontal(&["Modpack overview", "Review restore point"]);
    rollback.absent("Retry");
    let download = frame("download-retained", 1200, 800)?;
    download.horizontal(&["Open folder", "Remove download", "Choose another file"]);
    let removed = frame("pack-removed", 1200, 800)?;
    removed.vertical(&["Downloaded file removed", "Choose another file"]);
    removed.absent("Open folder");
    removed.absent("Remove download");
    let verified = frame("pack-verification", 800, 600)?;
    verified.vertical(&[
        "Differences found",
        "10 files checked  ·  2 differences",
        "mods/gone.jar — missing",
        "config/foo.txt — modified",
        "Modpack overview",
    ]);
    verified.horizontal(&["Review repair", "Modpack overview"]);
    assert_eq!(verified.count("mods/gone.jar — missing"), 1);
    Ok(())
}

#[test]
fn client_review_explains_sources_and_keeps_replacement_choices_explicit() -> Result<()> {
    let offer = frame("match-needed", 800, 600)?;
    offer.vertical(&[
        "Modpack 1.2.0",
        "Download & review",
        "Download from Modrinth · abc",
        "Connection",
    ]);
    offer.shown("Download from Modrinth · abc");
    for (w, h) in [(800, 600), (1200, 800)] {
        let review = frame("match-review", w, h)?;
        review.vertical(&[
            "Review changes",
            "Optional client files",
            "Additions (2)",
            "Choose which files to keep",
            "Keep mine",
            "Install client pack",
        ]);
        review.horizontal(&["config/test.cfg", "Keep mine", "Use pack file"]);
        review.shown("Install client pack");
        review.absent("Keep both");
        review.absent("Remove file");
    }
    for (w, h) in [(778, 544), (800, 600), (1200, 800)] {
        let launch = frame("launch-options", w, h)?;
        launch.horizontal(&["Back to Play", "Launch options", "Server online", "Refresh"]);
        launch.vertical(&[
            "Launch options",
            "A Minecraft Server",
            "Max RAM (GB)",
            "Open game log on launch",
        ]);
        assert_eq!(launch.count("Play"), 2, "Dock and launch action");
        launch.shown("Open game log on launch");
        launch.absent("Optional files");
        let start = frame("client-assets", w, h)?;
        assert_eq!(
            start.count("Play"),
            2,
            "Optional files must not replace Play"
        );
        start.shown("Optional files (6)");
        start.absent("Before you play");
        start.absent("Refresh");
        start.absent("Sync Shaders");
        let mods = frame("play-shared", w, h)?;
        mods.horizontal(&["Review download (2)", "Manage mods"]);
        mods.shown("Required mods");
        mods.horizontal(&["Optional files (4)", "Launch options"]);
        mods.absent("Before you play");
        mods.shown("A Minecraft Server");
        mods.absent("Required by the server");
        mods.absent("2 required mods");
    }
    let private = frame("play-shared", 1200, 800)?;
    private.shown("Downloads from your server with your approval");
    private.shown("Review download (2)");
    private.absent("Downloads from Modrinth");
    let shared = frame("client-missing", 1200, 800)?;
    shared.vertical(&[
        "Only available from your server",
        "Download required (2)",
        "Core Library",
        "Optional Mods",
        "Optional Utilities",
    ]);
    shared.shown("Download required (2)");
    shared.absent("Download optional (1)");
    let mixed = frame("client-mixed", 1200, 800)?;
    mixed.vertical(&[
        "2 from Modrinth  ·  1 from your server",
        "Core Library",
        "Modrinth",
        "Example Mod",
        "Server only",
    ]);
    let up_to_date = frame("client-list", 800, 600)?;
    up_to_date.shown("Shared files are up to date");
    up_to_date.absent("Downloads from Modrinth");
    let empty = frame("mods-connected", 800, 600)?;
    empty.shown("No mods shared by this server");
    empty.absent("Downloads from Modrinth");
    Ok(())
}

#[test]
fn catalog_retries_fit_without_a_second_search_status_over_the_results() -> Result<()> {
    let limit = frame("mods-rate-limit", 800, 600)?;
    limit.horizontal(&["Modrinth paused this search", "Try again"]);
    limit.vertical(&["Search", "Hide installed", "Try again"]);
    let active = frame("mods-searching", 800, 600)?;
    active.horizontal(&["Filters", "Cancel search"]);
    active.absent("Searching for mods...");
    active.absent("Searching Modrinth");
    let offline = frame("client-disconnected", 800, 600)?;
    offline.shown("Reconnect");
    assert!(offline.shown("Server unavailable").right() < offline.shown("Reconnect").left());
    Ok(())
}

#[test]
fn connected_client_can_review_an_update_without_losing_host_version_context() -> Result<()> {
    let warning = format!(
        "This server uses Core {}. You can rejoin when both versions match.",
        env!("CARGO_PKG_VERSION")
    );
    for (w, h) in [(778, 544), (1200, 800)] {
        let toast = frame("client-update-notice", w, h)?;
        toast.shown("View details");
        toast.shown("App update");
        toast.absent("Download update");
        if w == 778 {
            assert!(
                toast.shown("View details").bottom() + 22.
                    < toast.shown("A Minecraft Server").top()
            );
        }
        let dialog = frame("client-update-dialog", w, h)?;
        dialog.shown(&warning);
        dialog.absent("Install and restart Core after download");
        dialog.horizontal(&["Skip version", "Remind me later", "Download update"]);
        let settings = frame("client-update-settings", w, h)?;
        settings.shown(&warning);
    }
    Ok(())
}

#[test]
fn updates_remain_passive_until_opened_and_preview_has_no_install_controls() -> Result<()> {
    let v = frame("update-notification", 800, 600)?;
    assert_eq!(v.count("Update available"), 1);
    assert!(v.shown("Invite players").right() < v.shown("Update available").left());
    v.shown("View details");
    assert!(v.shown("View details").bottom() + 22. < v.shown("Test Server").top());
    v.absent("Remind me later");
    let dialog = frame("update-dialog", 800, 600)?;
    dialog.horizontal(&["Skip version", "Remind me later", "Download update"]);
    dialog.absent("View details");
    let settings = frame("app-updates", 800, 600)?;
    if let Some(n) = ALPHA {
        settings.shown(&format!("Alpha {n}"));
        settings.shown("Download new alpha builds manually from GitHub.");
        assert!(!crate::update::enabled());
        assert_eq!(super::super::native::PROFILE, "Core Launcher Alpha");
    } else {
        settings.shown("Preview builds do not download app updates.");
    }
    settings.shown("Done");
    settings.absent("Save");
    settings.absent("Download update");
    settings.absent("Independent software");
    settings.absent("Unofficial Minecraft launcher");
    Ok(())
}

#[test]
fn client_settings_group_the_host_and_player_and_keep_files_separate() -> Result<()> {
    for (w, h) in [(778, 544), (800, 600), (1200, 800)] {
        let host = frame("settings-connected", w, h)?;
        host.horizontal(&["Host & player", "Files & downloads"]);
        host.horizontal(&["Change invite", "Refresh"]);
        host.absent("Remove client");
        host.absent("Game files");
        host.shown("TestPlayer  ·  Microsoft");
        host.horizontal(&["Sign in again", "Sign out"]);
        host.dock(true);
        let files = frame("client-files", w, h)?;
        files.horizontal(&["Host & player", "Files & downloads"]);
        files.horizontal(&["Check files", "Repair files", "Re-download all files"]);
        files.absent("Change invite");
        if h >= 800 {
            files.vertical(&["Game files", "Shared file downloads", "Remove client…"]);
            files.shown("Your host also allows direct downloads.");
            files.shown("Remove client…");
        }
        let removal = frame("client-remove", w, h)?;
        removal.shown("Back to files");
        removal.shown("Only folders created by Core can be deleted.");
        removal.shown("Also permanently delete game files");
        removal.shown("Remove client");
        removal.absent("Review deletion");
    }
    Ok(())
}

#[test]
fn profiles_and_game_download_offer_one_next_step() -> Result<()> {
    let v = frame("profile", 800, 600)?;
    v.vertical(&[
        "Signed out",
        "Sign in to play Java Edition",
        "Sign in with Microsoft",
        "Connection",
    ]);
    v.absent("Connected");
    v.absent("Disconnected");
    v.absent("Refresh");
    v.absent("Microsoft sign-in is unavailable in this build.");
    v.absent("Offline player name");
    let account = frame("client-settings", 800, 600)?;
    account.shown("Sign in with Microsoft");
    account.absent("Saved accounts");
    let game = frame("download", 778, 544)?;
    game.vertical(&[
        "Minecraft 1.21.1",
        "Get Minecraft",
        "Game files from Mojang",
        "Connection",
    ]);
    game.shown("Game files from Mojang");
    game.absent("DOWNLOAD CLIENT FIRST");
    for (width, height) in [(778, 544), (1200, 800)] {
        let repair = frame("client-repair", width, height)?;
        repair.shown("Repair needed");
        repair.shown("Repair files");
        repair.absent("Ready");
        repair.absent("Get Minecraft");
    }
    Ok(())
}

#[test]
fn about_fits_without_scrolling_and_is_the_only_settings_tab_with_a_notice() -> Result<()> {
    for (w, h) in [(778, 544), (800, 600), (1200, 800)] {
        let about = frame("app-about", w, h)?;
        assert_eq!(about.count(MINECRAFT_NOTICE), 1);
        about.shown("Core Launcher");
        about.shown(MINECRAFT_NOTICE);
        about.shown("zXord/Minecraft-Core");
        about.shown("Done");
        about.absent("Save");
        about.absent("Independent software");
    }
    for name in [
        "settings-modal",
        "app-appearance",
        "app-updates",
        "app-panel",
        "app-middle",
        "app-about",
    ] {
        let tab = frame(name, 778, 544)?;
        if name != "app-about" {
            tab.absent(MINECRAFT_NOTICE);
        }
        for label in [
            "General",
            "Appearance",
            "Updates",
            "Web panel",
            "Diagnostics",
            "About",
        ] {
            tab.shown(label);
            assert!(
                !tab.elided.iter().any(|text| text == label),
                "{name} elides {label}"
            );
        }
    }
    Ok(())
}

#[test]
fn previous_profile_choices_fit_and_the_switcher_stays_clear() -> Result<()> {
    for (width, height) in [(778, 544), (1200, 800)] {
        let prompt = frame("legacy-welcome", width, height)?;
        prompt.shown("We found your previous profiles");
        prompt.shown("Would you like to bring them into Core Launcher?");
        prompt.horizontal(&["Skip", "Review profiles"]);
        prompt.absent("Import from Minecraft Core");
        let settings = frame("legacy-general", width, height)?;
        settings.shown("Import from Minecraft Core");
        settings.vertical(&["Startup and tray", "Import from Minecraft Core", "Done"]);
        let sidebar = frame("solo-legacy", width, height)?;
        sidebar.shown("Add profile or server");
        sidebar.absent("Import from Minecraft Core");
    }
    Ok(())
}

#[test]
fn settings_actions_stay_in_place_and_only_offer_save_when_edited() -> Result<()> {
    let top = frame("settings-modal", 778, 544)?;
    let end = frame("app-window", 778, 544)?;
    top.horizontal(&[
        "General",
        "Appearance",
        "Updates",
        "Web panel",
        "Diagnostics",
        "About",
    ]);
    let sky = frame("sky-883-app-appearance", 778, 544)?;
    sky.shown("Local time  ·  Sunrise 06:00  ·  Sunset 18:00");
    sky.shown("14:43");
    top.shown("Done");
    top.absent("Save");
    end.absent("Done");
    end.shown("Start minimized to tray");
    for label in ["App settings", "Window size", "Startup and tray"] {
        let a = top.shown(label);
        let b = end.shown(label);
        assert!(
            (a.center() - b.center()).length() < 2.5,
            "{label} {a:?} {b:?}"
        );
    }
    // The check icon occupies the left half of the Save caption.
    let offset = end.shown("Save").center() - top.shown("Done").center();
    assert!(offset.y.abs() < 1. && offset.x.abs() < 16.);
    end.horizontal(&["Cancel", "Save"]);
    Ok(())
}

#[test]
fn custom_dimensions_retain_minimums_and_stay_above_save() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let v = frame("app-custom", w, h)?;
        v.horizontal(&["Width  ·  800–2560 px", "Height  ·  600–1440 px"]);
        v.horizontal(&["1200", "800"]);
        v.vertical(&["Custom size", "Width  ·  800–2560 px", "1200", "Save"]);
        for s in [
            "Width  ·  800–2560 px",
            "Height  ·  600–1440 px",
            "1200",
            "800",
            "Save",
        ] {
            v.shown(s);
        }
    }
    Ok(())
}

#[test]
fn log_filters_and_debug_controls_fit_both_minimum_window_sizes() -> Result<()> {
    for (w, h) in [(800, 600), (1200, 800)] {
        let v = frame("logger", w, h)?;
        v.absent("All Levels");
        v.horizontal(&["Search logs", "Issues", "Filters"]);
        v.horizontal(&["Open folder", "Export"]);
        frame("logger-filters", w, h)?.horizontal(&[
            "All Levels",
            "All Instances",
            "All Categories",
            "Date range",
        ]);
        v.horizontal(&["Timestamp", "Level", "Instance", "Category", "Message"]);
        v.vertical(&[
            "App log",
            "Search logs",
            "Timestamp",
            "Server online",
            "1 entry",
        ]);
        v.absent("Start date");
    }
    frame("logger-issues", 800, 600)?.shown("Download paused");
    frame("logger-cleared", 800, 600)?.shown("Show history");
    let buffered = frame("logger-unsaved", 800, 600)?;
    buffered.horizontal(&["Saving paused. Export to keep a copy.", "Retry saving"]);
    buffered.shown("Server online");
    let failure = frame("logger-failure", 800, 600)?;
    failure.horizontal(&["Entry details", "Copy entry"]);
    failure.absent("Context");
    let dates = frame("logger-dates", 800, 600)?;
    dates.horizontal(&["Start date", "End date"]);
    dates.vertical(&["Hide dates", "Start date", "Clear", "Timestamp"]);
    let selected = frame("logger-details", 800, 600)?;
    selected.shown("Server online");
    selected.shown("Entry details");
    assert_eq!(selected.count("Entry details"), 1);
    assert!(selected.shown("Server online").right() < selected.shown("Entry details").left());
    frame("logger-stats", 800, 600)?.shown("Log statistics");
    for (w, h, title) in [
        (650, 300, "Game log"),
        (800, 500, "Game log"),
        (1200, 800, "Game log"),
    ] {
        let v = frame("debug-console", w, h)?;
        v.horizontal(&[title, "Clear view", "Save log"]);
        v.horizontal(&["Auto-scroll", "Find in log"]);
        if w >= 785 {
            v.horizontal(&["Save log", "Auto-scroll"]);
        } else {
            v.vertical(&["Save log", "Find in log"]);
        }
    }
    Ok(())
}

#[test]
fn log_export_has_a_readable_destination_and_folder_action() -> Result<()> {
    let v = frame("logger-export", 800, 600)?;
    let path = r"C:\Minecraft\Logs\minecraft-core.json";
    v.vertical(&["1 entry exported", path, "Open export folder"]);
    v.shown(path);
    v.horizontal(&["Open export folder", "Done"]);
    Ok(())
}

#[test]
fn installed_content_search_and_version_controls_are_reachable_at_each_size() -> Result<()> {
    for (w, h) in [(800, 600), (1200, 800), (1600, 900)] {
        let v = frame("mods", w, h)?;
        v.dock(false);
        v.horizontal(&["Mods", "Shaders", "Resource Packs", "Modpack"]);
        v.horizontal(&["Library", "Browse", "Updates", "Watchlist"]);
        v.horizontal(&["Browse Modrinth", "Choose files"]);
        v.vertical(&[
            "Library",
            "No mods installed",
            "Drop .jar files here",
            "Choose files",
        ]);
        v.absent("Check for updates");
        v.absent("Search mods ( / )");
        let watch = frame("mods-watch-empty", w, h)?;
        watch.horizontal(&[
            "Install a mod from Modrinth to watch for releases.",
            "Browse Modrinth",
        ]);
        let installed = frame("mods-collapsed", w, h)?;
        installed.horizontal(&[
            "Search mods ( / )",
            "Check for updates",
            "Check compatibility",
            "Choose files",
        ]);
        let search = frame("shaders-find", w, h)?;
        search.horizontal(&["Search Modrinth for shaders…", "Filters", "Search"]);
        search.vertical(&["Browse", "Search", "Hide installed"]);
        search.absent("Apply Filters");
    }
    let selection = frame("mods-selected", 1200, 800)?;
    selection.horizontal(&["Delete selected (4)", "Disable selected (4)"]);
    selection.vertical(&["Delete selected (4)", "Mod Name (4)", "Blue Skies"]);
    selection.shown("Required");
    selection.absent("Drop .jar files here");
    let versions = frame("mods-groups", 1200, 800)?;
    versions.horizontal(&["Blue Skies 1.2.0", "Select"]);
    versions.vertical(&["Minecraft 1.21.1", "Blue Skies 1.2.0", "Modern Blocks"]);
    Ok(())
}

#[test]
fn personal_pack_setup_is_visible_without_host_or_invite_actions() -> Result<()> {
    for (w, h) in [(778, 544), (980, 680), (1200, 800), (1600, 960)] {
        let start = frame("solo-setup", w, h)?;
        start.horizontal(&["Play Minecraft", "Install a modpack"]);
        let review = frame("solo-pack-review", w, h)?;
        review.vertical(&["Profile name", "Change", "Install modpack"]);
        review.shown("Max RAM (GB)");
        review.shown("Optional files  ·  0 of 2");
        for s in ["EULA", "Server", "Open existing", "invite"] {
            review.absent(s);
        }
        let gh = frame("solo-pack-github", w, h)?;
        gh.shown("Download client pack");
        gh.shown("Server only");
        gh.shown("Unsupported");
        gh.absent("Download server pack");
        let installed = frame("solo-pack-installed", w, h)?;
        installed.horizontal(&["Sign in to play Java Edition", "Edit content"]);
        installed.shown("Sign in with Microsoft");
        let play = frame("solo-pack-play", w, h)?;
        play.shown("Modrinth  ·  2.0.2");
        play.shown("Install & play");
        let library = frame("solo-pack-library", w, h)?;
        library.horizontal(&["My Mods", "Check for updates", "Choose files"]);
        library.shown("Search mods ( / )");
        library.shown("74 mods");
        library.shown("Disable");
        library.absent("Required Mods");
        library.absent("Sync required");
    }
    Ok(())
}

#[test]
fn standalone_screens_keep_profiles_and_runtime_actions_visible_without_a_host() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let pack = frame("new-inspection", w, h)?;
        for field in [
            "Server name",
            "Change",
            "Server port",
            "Review installation",
        ] {
            pack.shown(field);
        }
        let custom = frame("solo-custom", w, h)?;
        custom.horizontal(&["Default", "Change"]);
        custom.shown("Create profile");
        for view in ["solo-setup", "solo-fabric", "custom-auto"] {
            let screen = frame(view, w, h)?;
            let local = view.starts_with("solo-");
            screen.shown(if local { "Profile name" } else { "Server name" });
            screen.shown("Change");
            screen.shown(if local {
                "Create profile"
            } else {
                "Install server"
            });
            screen.horizontal(&[
                "Minecraft version",
                if local { "Mod loader" } else { "Server loader" },
            ]);
            if local {
                screen.absent("EULA");
                screen.absent("Invite");
            }
        }
        for (name, action) in [
            ("solo-play", "Install & play"),
            ("solo-ready", "Play"),
            ("solo-signin", "Sign in with Microsoft"),
            ("solo-files", "Check files"),
            ("solo-options", "Back to Play"),
            ("solo-running", "Return to game"),
            ("solo-sidebar", "Add profile or server"),
            ("solo-account", "Sign out"),
            ("solo-content", "Mods"),
            ("solo-resources", "Resource Packs"),
        ] {
            let screen = frame(name, w, h)?;
            screen.shown(action);
            for text in [
                "Server invite",
                "Host & player",
                "Connect to",
                "No server",
                "Add invite",
                "Reconnect",
                "players online",
                "Connection",
                "Shared by",
                "server connection",
                "your host",
            ] {
                screen.absent(text);
            }
            if name == "solo-resources" {
                screen.shown("Add mod support");
                screen.absent("Shaders");
                screen.absent("Mods");
            }
        }
    }
    Ok(())
}

#[test]
fn standalone_versions_world_guidance_fits_both_window_sizes() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let legacy = frame("solo-worlds-legacy", w, h)?;
        legacy.shown("Upgrade older worlds");
        legacy.shown("Use 1.6.4 first");
        legacy.horizontal(&["Cancel", "Continue"]);
        let down = frame("solo-worlds-older", w, h)?;
        down.shown("Switch to an older version?");
        down.horizontal(&["Cancel", "Switch anyway"]);
        down.absent("Use 1.6.4 first");
    }
    Ok(())
}

#[test]
fn standalone_versions_keep_the_active_release_and_switch_back_visible() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let files = frame("solo-files", w, h)?;
        files.shown("Change version");
        files.shown("Add mod support");
        files.absent("Pack versions");
        let loaders = frame("solo-mod-support", w, h)?;
        loaders.horizontal(&["Fabric", "Forge"]);
        loaders.shown("Back to content");
        let ready = frame("solo-mod-ready", w, h)?;
        ready.horizontal(&["Build", "Enable Fabric"]);
        let remove = frame("solo-remove", w, h)?;
        remove.shown("Also permanently delete game files");
        remove.horizontal(&["Cancel", "Remove entry"]);
        let delete = frame("solo-delete", w, h)?;
        delete.horizontal(&["Cancel", "Delete permanently"]);
        let game = frame("solo-switch", w, h)?;
        game.shown("Same worlds. Separate mods and game settings.");
        game.horizontal(&["Minecraft version", "Mod loader", "Fabric version"]);
        game.vertical(&["Minecraft 1.0  ·  Vanilla", "Use version", "Switch back"]);
        game.absent("Pack versions");
        let pack = frame("solo-pack-info", w, h)?;
        pack.absent("Add mod support");
        pack.shown("Pack versions");
        pack.absent("Change version");
        let saved = frame("solo-pack-saved", w, h)?;
        saved.vertical(&["Browse releases", "Switch back"]);
        saved.absent("Use version");
        let review = frame("solo-pack-review-change", w, h)?;
        review.shown("Same worlds. Each release keeps its mod edits.");
        review.vertical(&["Change pack version", "2.0.2  →  2.1.0", "Install version"]);
        review.absent("Profile name");
    }
    Ok(())
}

#[test]
fn tested_invites_stay_masked_and_loader_fields_keep_the_license_visible() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let setup = frame("match-fabric", w, h)?;
        setup.horizontal(&["Minecraft version", "Server loader"]);
        setup.vertical(&[
            "Minecraft version",
            "Fabric version",
            "0.16.12",
            "I accept the Minecraft EULA",
            "Install Fabric server",
        ]);
        setup.horizontal(&["I accept the Minecraft EULA", "Read EULA"]);
        setup.shown("Install Fabric server");
        let v = frame("connection-tested", w, h)?;
        v.absent("secret=");
        v.absent("demo");
        v.vertical(&["Invite link", "Connected  ·  127.0.0.1:8080", "Join server"]);
        v.horizontal(&["Test again", "Join server"]);
        v.horizontal(&["Connected  ·  127.0.0.1:8080", "Show details"]);
        v.shown("Show details");
        v.absent("Connected clients:");
    }
    Ok(())
}

#[test]
fn a_pending_registration_shows_one_progress_message_and_cancel() -> Result<()> {
    let v = frame("connection-saving", 800, 600)?;
    v.vertical(&["Invite link", "Saving the client connection…", "Cancel"]);
    v.shown("Cancel");
    assert_eq!(v.count("Saving the client connection…"), 1);
    v.absent("Setting Up Client...");
    v.absent("Connected  ·  127.0.0.1:8080");
    v.absent("Join server");
    Ok(())
}

#[test]
fn host_version_changes_need_a_safe_local_target_and_the_correct_action() -> Result<()> {
    let newer = frame("newer-host", 1200, 800)?;
    newer.shown(&format!(
        "Download Core Launcher {}",
        updates::future_version(1)
    ));
    newer.absent("Download older version ");
    let older = frame("older-host", 1200, 800)?;
    older.vertical(&[
        "Refresh",
        "The host needs to update",
        "Download older version 26.10.1",
    ]);
    older.shown("Download older version 26.10.1");
    older.absent("Download Core Launcher");
    let blocked = frame("older-blocked", 1200, 800)?;
    blocked.absent("Download older version ");
    blocked.absent("Download Core Launcher");
    assert!(
        blocked
            .labels
            .iter()
            .any(|(s, _)| s.contains("modpack data"))
    );
    Ok(())
}

#[test]
fn archive_progress_displays_the_provider_or_work_count_in_one_meter() -> Result<()> {
    for (name, title, value, percent) in [
        ("pack-resolving", "Finding release", "", ""),
        (
            "pack-downloading",
            "Downloading archive",
            "GitHub  ·  1.5 MB/s  ·  61.5 MB / 184.0 MB",
            "33%",
        ),
        ("pack-preparing", "Checking folder", "", ""),
        ("pack-assembling", "Assembling files", "2 of 8 items", "25%"),
    ] {
        let v = frame(name, 1200, 800)?;
        v.shown(title);
        v.shown("Cancel");
        assert_eq!(v.count("Cancel"), 1);
        if !value.is_empty() {
            assert!(v.shown(value).top() > v.shown(title).bottom());
            v.shown(percent);
        }
        v.absent("Reading release archive");
        v.absent("Reviewing server pack");
    }
    Ok(())
}

#[test]
fn compact_repository_and_disconnected_play_keep_direct_actions_in_view() -> Result<()> {
    for (width, height) in [(778, 544), (800, 600), (1200, 800)] {
        let github = frame("github", width, height)?;
        github.vertical(&[
            "Change source",
            "GitHub releases",
            "Repository or release link",
            "Load releases",
            "Show prereleases",
        ]);
        github.horizontal(&["https://github.com/owner/repository", "Load releases"]);
        let v = frame("play", width, height)?;
        v.dock(true);
        v.vertical(&[
            "No server connected",
            "Test Client",
            "Server invite",
            "Add invite",
            "Connection",
        ]);
        v.shown("Add invite");
        v.absent("Matching pack unavailable");
    }
    Ok(())
}

#[test]
fn welcome_asks_for_intent_before_showing_any_host_tools() -> Result<()> {
    for (screen, w, h) in [("welcome", 1200, 800), ("choose", 778, 544)] {
        let v = frame(screen, w, h)?;
        v.vertical(&[
            "Play or host",
            "Play Minecraft",
            "Join a server",
            "Set up a server",
        ]);
        v.shown("Use a Core Launcher invite");
        v.absent("Independent software");
        v.absent("Unofficial Minecraft launcher");
        v.absent("Sign-in needs Mojang approval");
        assert!((v.shown("Join a server").left() - v.shown("Set up a server").left()).abs() < 4.);
        v.absent("Install a modpack");
        v.absent("Previous server setups");
        let host = frame("method", w, h)?;
        host.vertical(&[
            "Set up a server",
            "Create a server",
            "Install a modpack",
            "Open existing server",
        ]);
        host.absent("Join a server");
        let packs = frame("sources", w, h)?;
        packs.vertical(&["Install a modpack", "Modrinth", "GitHub", "Local archive"]);
        packs.absent("Previous server setups");
        let join = frame("client-setup", w, h)?;
        join.shown("Invite link");
        join.shown("Profile name");
        join.shown("Open existing");
        join.shown("Change");
        join.absent("Install a modpack");
    }
    Ok(())
}

#[test]
fn console_separates_process_memory_from_the_heap_limit() -> Result<()> {
    for (w, h) in [(778, 544), (800, 600), (1200, 800), (1920, 1080)] {
        let v = frame("console-online", w, h)?;
        v.horizontal(&[
            "Java 5.0 GB",
            "Heap limit 4 GB",
            "Up 00:00:00",
            "1 player",
            "Save log",
        ]);
        v.absent("5.0 GB /");
    }
    Ok(())
}

#[test]
fn matching_folder_and_role_appear_once_in_the_title_bar() -> Result<()> {
    for (view, role) in [
        ("console-online", "Server"),
        ("client-connection", "Client"),
    ] {
        let v = frame(&format!("long-release-{view}"), 1511, 1041)?;
        v.absent(&format!("{role}  ·  {role}"));
        assert!(v.labels.iter().any(|(s, r)| s == role && r.top() < 80.));
    }
    Ok(())
}

#[test]
fn server_home_names_the_pack_without_visiting_the_invite_picker() -> Result<()> {
    for (w, h) in [
        (778, 544),
        (800, 600),
        (1200, 800),
        (1511, 1041),
        (1920, 1080),
    ] {
        for (view, pack, status) in [
            (
                "long-release-dashboard",
                "Modpack-Modern 0.13.21",
                "Offline",
            ),
            (
                "long-release-online",
                "TerraFirmaGreg-Modern 0.13.21",
                "Online",
            ),
        ] {
            let screen = frame(view, w, h)?;
            screen.horizontal(&[pack, status]);
            assert!(
                !screen.elided.iter().any(|s| s == pack),
                "{view} at {w} × {h} cut off {pack}"
            );
            assert!(screen.shown(pack).height() >= 14.);
        }
    }
    Ok(())
}

#[test]
fn player_pack_labels_accept_older_hosts_without_duplicating_the_version() {
    use crate::desktop::packs::pack_label;
    use serde_json::json;
    for (title, repo, expected) in [
        (json!(null), json!("Oak"), "Oak 2"),
        (json!("2"), json!("Oak"), "Oak 2"),
        (json!("Oak v2"), json!("Modpack"), "Oak v2"),
        (json!("Oak 12"), json!("Modpack"), "Oak 12 2"),
        (json!("Oak 2"), json!(null), "Oak 2"),
        (json!("bad\nlabel"), json!("Oak"), "Oak 2"),
        (json!("folder/name"), json!(null), "Modpack 2"),
    ] {
        assert_eq!(
            pack_label(&title, &repo, &json!("2")).as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn play_and_return_show_the_full_server_and_pack_versions() -> Result<()> {
    let server = "[TerraFirmaGreg-Modern] Server 0.13.21";
    let pack = "TerraFirmaGreg-Modern 0.13.21";
    for (w, h) in [
        (778, 544),
        (800, 600),
        (1200, 800),
        (1511, 1041),
        (1920, 1080),
    ] {
        for view in ["long-release-alpenglow-play", "long-release-client-running"] {
            let screen = frame(view, w, h)?;
            let heading = screen.shown(server);
            assert!(heading.height() >= 19.);
            if view.ends_with("play") {
                screen.horizontal(&[pack, "Ready"]);
                assert!(screen.shown(pack).height() >= 14.);
            } else {
                screen.vertical(&[server, "Minecraft is running"]);
            }
            assert!(
                !screen.elided.iter().any(|s| s == server || s == pack),
                "{view} at {w} × {h} cut off {:?}",
                screen.elided,
            );
        }
    }
    Ok(())
}

#[test]
fn play_preserves_the_reviewed_world_status_action_and_dock() -> Result<()> {
    let v = frame("alpenglow-play", 1511, 1041)?;
    v.dock(true);
    v.horizontal(&["Core Launcher", "River"]);
    v.vertical(&["3 / 12 players", "Oak Hollow", "Pinevale 2.4.1"]);
    let name = v.shown("Oak Hollow");
    assert!((name.left() - 69.).abs() < 8. && (name.center().y - 426.).abs() < 12.);
    v.horizontal(&["Pinevale 2.4.1", "Ready"]);
    let play = v
        .labels
        .iter()
        .filter(|(s, _)| s == "Play")
        .map(|(_, r)| r)
        .find(|r| r.height() > 30.)
        .unwrap();
    assert_eq!(v.count("Play"), 2);
    assert!((play.center().y - 663.).abs() < 9.);
    assert_eq!(v.pixel(120, 654), [255, 128, 90]);
    // The scenic background contains the aurora and cabin, not a flat fill.
    assert_ne!(v.pixel(865, 140), v.pixel(1228, 599));
    v.absent("Refresh");
    v.absent("Max RAM");
    Ok(())
}

#[test]
fn server_home_has_a_single_primary_action_with_tools_one_click_away() -> Result<()> {
    for (w, h) in [(800, 600), (1200, 800)] {
        let v = frame("dashboard", w, h)?;
        v.dock(false);
        v.horizontal(&["Core Launcher", "Server settings"]);
        v.vertical(&[
            "Minecraft  ·  Port 25565",
            "Test Server",
            "Vanilla 1.21.1",
            "Start server",
            "Console",
        ]);
        v.horizontal(&["Vanilla 1.21.1", "Offline"]);
        v.horizontal(&["Console", "Invite players"]);
        assert_eq!(v.count("Start server"), 1);
        assert!(v.shown("Invite players").bottom() < v.shown("Backups").top() - 32.);
        v.absent("Server Uptime");
    }
    let controls = frame("controls", 1200, 800)?;
    controls.horizontal(&["Server controls", "Invites", "Console"]);
    let invites = frame("invites", 800, 600)?;
    invites.shown("Start sharing");
    invites.absent("Copy invite");
    invites.absent("Regenerate link");
    let live = frame("invites-on", 800, 600)?;
    live.shown("Copy invite");
    live.absent("#secret=");
    let console = frame("console", 800, 600)?;
    console.shown("Start server");
    console.absent("Send");
    let running = frame("console-online", 778, 544)?;
    running.shown("Save log");
    running.shown("Send");
    invites.absent("#secret=");
    Ok(())
}

#[test]
fn github_highlights_the_server_archive_and_keeps_ambiguous_archives_inspectable() -> Result<()> {
    let v = frame("alpenglow-pack", 1523, 1032)?;
    v.dock(false);
    v.vertical(&[
        "Oak Hollow  /  Server pack",
        "Pinevale",
        "Pinevale-Server.zip",
        "GitHub  ·  184 MB",
        "Download server pack",
        "3 other files",
        "Pinevale.zip",
        "Pinevale-MultiMC.zip",
        "Pinevale-Client.mrpack",
    ]);
    v.horizontal(&["Pinevale.zip", "Inspect"]);
    assert_eq!(v.count("Download server pack"), 1);
    assert_eq!(v.count("Client only"), 2);
    assert_eq!(v.pixel(115, 479), [255, 128, 90]);
    for name in ["Pinevale-MultiMC.zip", "Pinevale-Client.mrpack"] {
        let rect = v.shown(name);
        assert!(v.labels.iter().any(|(text, r)| text == "Client only"
            && r.left() > rect.right()
            && (r.center().y - rect.center().y).abs() < 4.));
    }
    Ok(())
}

#[test]
fn player_menu_preserves_every_action_within_the_viewport() -> Result<()> {
    let v = frame("player-menu", 1200, 800)?;
    let actions = ["Op", "Whitelist", "Ban", "Kick", "Ban IP"];
    v.vertical(&actions);
    let guest = v.shown("Guest");
    for action in actions {
        let r = v.shown(action);
        assert!(r.top() > guest.bottom() && (r.left() - guest.left()).abs() < 50.);
    }
    Ok(())
}

#[test]
fn player_lists_wrap_into_two_columns_with_independent_editors() -> Result<()> {
    for (w, h, compact) in [(1200, 800, false), (778, 544, true)] {
        let v = frame("players", w, h)?;
        v.dock(false);
        v.horizontal(&["Whitelist", "Operators"]);
        v.horizontal(&["Banned Players", "IP Bans"]);
        if compact {
            v.vertical(&["Whitelist", "Banned Players"]);
        } else {
            v.horizontal(&["Operators", "Banned Players"]);
        }
        assert_eq!(v.count("Username"), 3);
        v.shown("IP address");
        let mut inputs = v
            .labels
            .iter()
            .filter(|(n, _)| n == "Username" || n == "IP address")
            .map(|(_, r)| *r);
        for title in ["Whitelist", "Operators", "Banned Players", "IP Bans"] {
            let rect = v.shown(title);
            let input = inputs.next().unwrap();
            assert!(input.top() > rect.bottom() && (input.left() - rect.left()).abs() < 16.);
        }
    }
    Ok(())
}

#[test]
fn launch_progress_and_failures_keep_the_active_profile_and_relevant_tools() -> Result<()> {
    for (view, headline, button) in [
        ("client-launch", "Launching Minecraft…", "Cancel launch"),
        ("client-running", "Minecraft is running", "Stop Minecraft"),
        ("client-error", "Couldn’t start Minecraft", "Back to Play"),
        (
            "client-crash",
            "Minecraft closed unexpectedly",
            "Back to Play",
        ),
    ] {
        let v = frame(view, 800, 600)?;
        v.dock(true);
        v.shown("TestPlayer");
        v.vertical(&["Connected", "A Minecraft Server", headline]);
        v.absent("Minecraft ready");
        v.absent("Refresh");
        v.absent("0 required mods");
        if view == "client-running" {
            v.shown("Minecraft 1.21.1  ·  Vanilla");
        }
        v.vertical(&[headline, button]);
        if view == "client-running" && cfg!(windows) {
            v.horizontal(&["Stop Minecraft", "Return to game"]);
        }
        if view == "client-crash" {
            v.horizontal(&["Game log", "Back to Play"]);
            v.absent("Open log");
        }
        if view == "client-error" {
            assert_eq!(v.count("Check your Microsoft sign-in."), 1);
            v.horizontal(&["Open log", "Back to Play"]);
        }
    }
    Ok(())
}

#[test]
fn the_active_transfer_and_the_queue_each_show_their_own_source() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let v = frame("transfers", w, h)?;
        v.horizontal(&["Downloading…", "Modrinth"]);
        v.horizontal(&["Queued · #1", "Your server"]);
        v.horizontal(&["4.2 MB of 10.0 MB", "42%"]);
        v.vertical(&[
            "Downloads",
            "Blue-Skies-1.2.0.jar",
            "Modrinth",
            "1.5 MB/s  ·  4s remaining",
            "Core-Library-1.2.jar",
            "Your server",
        ]);
        assert!(v.shown("Your server").bottom() < v.shown("Backups").top() - 20.);
    }
    let done = frame("transfers-done", 800, 600)?;
    done.horizontal(&["Downloads", "2 files downloaded"]);
    done.absent("Core-Library-1.2.jar");
    let complete = frame("transfers-complete", 800, 600)?;
    complete.horizontal(&["Download completed", "Modrinth"]);
    complete.horizontal(&["Downloading…", "Your server"]);
    Ok(())
}

#[test]
fn shared_downloads_never_round_a_partial_transfer_to_zero_or_complete() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let v = frame("transfers-partial", w, h)?;
        v.horizontal(&["4.0 KB of 2.0 MB", "<1%"]);
        v.horizontal(&["2.1 MB of 2.1 MB", "99%"]);
        assert_eq!(v.count("0%"), 0);
        v.absent("100%");
    }
    Ok(())
}

#[test]
fn stalled_rows_describe_each_files_current_step_even_on_a_retry() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let v = frame("transfers-slow", w, h)?;
        v.vertical(&[
            "Blue-Skies-1.2.0.jar",
            "Waiting for data…",
            "Core-Library-1.2.jar",
            "Saving file…",
        ]);
        v.horizontal(&["4.0 KB of 2.0 MB", "<1%"]);
        v.horizontal(&["2.1 MB of 2.1 MB", "100%"]);
        assert_eq!(v.count("0%"), 0);
        v.absent("Retrying · attempt 2");
    }
    Ok(())
}

#[test]
fn download_error_dims_the_background_and_offers_retry() -> Result<()> {
    let v = frame("transfers-error", 1200, 800)?;
    let background = v.edge_contrast(v.label("Core Launcher").expand(2.));
    let foreground = v.edge_contrast(v.shown("Connection interrupted").expand(2.));
    assert!(
        background * 2 < foreground && foreground > 100,
        "background {background} vs foreground {foreground}"
    );
    v.vertical(&[
        "Connection interrupted",
        "File",
        "Source",
        "Attempt",
        "Connection closed",
        "Try again",
    ]);
    v.horizontal(&["Copy details", "Open log", "Try again"]);
    assert_eq!(v.count("Connection interrupted"), 1);
    assert_eq!(v.count("Download failed"), 1);
    Ok(())
}

#[test]
fn chimney_smoke_moves_above_the_fire_in_each_light() -> Result<()> {
    // At this size the box is above the fire, left of the tree and outside
    // the controls. Sample the rendered pixels, not the particle positions.
    for minute in [0, 720, 1080] {
        let first = frame(&format!("tick-0-sky-{minute}-welcome"), 1200, 800)?;
        let later = frame(&format!("tick-12-sky-{minute}-welcome"), 1200, 800)?;
        let mut changed = 0;
        for y in 188..246 {
            for x in 1064..1114 {
                let a = first.pixel(x, y);
                let b = later.pixel(x, y);
                if (0..3).any(|c| a[c].abs_diff(b[c]) >= 24) {
                    changed += 1;
                }
            }
        }
        assert!(
            changed > 300,
            "Only {changed} plume pixels moved at minute {minute}"
        );
    }
    Ok(())
}

#[test]
fn local_sky_moves_across_the_landscape_and_does_not_change_actions() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let day = frame("sky-720-welcome", w, h)?;
        let night = frame("sky-0-welcome", w, h)?;
        let dawn = frame("sky-380-welcome", w, h)?;
        for label in [
            "Play Minecraft",
            "Join a server",
            "Set up a server",
            "Play or host",
        ] {
            assert_eq!(day.shown(label), night.shown(label));
            assert_eq!(day.shown(label), dawn.shown(label));
        }
        let sample = |v: &Capture| v.pixel(w / 2, h / 6);
        assert!(sample(&day)[1] > sample(&night)[1] + 40);
        assert_ne!(sample(&dawn), sample(&day));
        let settings = frame("sky-883-app-appearance", w, h)?;
        settings.horizontal(&["Local time", "Daylight", "Sunset", "Night"]);
        settings.shown("Preview a day");
        settings.shown("14:43");
    }
    Ok(())
}

#[test]
fn review_uses_the_operation_label_and_keeps_the_world_warning_in_view() -> Result<()> {
    for name in [
        "pack-restore-empty",
        "pack-restore-world",
        "pack-restore-backups",
    ] {
        let screen = frame(name, 800, 600)?;
        screen.shown("Review server restore");
        screen.absent("restore-point-");
        screen.shown(if name == "pack-restore-backups" {
            "Back to backups"
        } else {
            "Restore points"
        });
        if name == "pack-restore-world" {
            screen.shown("Restore server and worlds");
        } else {
            screen.vertical(&["No saved world found", "Restore without worlds"]);
            screen.shown("Restore without worlds");
        }
    }
    let review = frame("pack-review-remove", 1200, 800)?;
    review.shown("Remove managed pack files");
    review.horizontal(&["Remove", "mods/Snow.jar"]);
    review.horizontal(&["Keep", "config/clouds.toml"]);
    let errors = frame("pack-recovery-error", 778, 544)?;
    errors.horizontal(&["Recover files", "Check again", "Open log"]);
    let active = frame("pack-recovery-running", 778, 544)?;
    active.horizontal(&["Stop and recover", "Check again"]);
    Ok(())
}

#[test]
fn setup_recovery_and_optional_startup_notices_leave_primary_controls_in_view() -> Result<()> {
    for (w, h) in [(778, 544), (800, 600), (1024, 640), (1200, 800)] {
        let installing = frame("installing", w, h)?;
        for label in ["Cancel", "Show details", "Preparing server…"] {
            installing.shown(label);
        }
        let setup = frame("install-error", w, h)?;
        for label in [
            "Back",
            "Edit setup",
            "Try again",
            "Server setup failed",
            "Show details",
            "Open log",
        ] {
            setup.shown(label);
        }
        let start = frame("startup-problem", w, h)?;
        for label in ["Modpack notifications paused", "Review", "Start server"] {
            start.shown(label);
        }
        start.absent("Restart");
        start.absent("Check for updates");
        let detail = frame("startup-details", w, h)?;
        for label in [
            "Modpack notifications paused",
            "Try again",
            "Open log",
            "Copy details",
            "Restart",
        ] {
            detail.shown(label);
        }
    }
    Ok(())
}

#[test]
fn host_tools_keep_their_tabs_and_launch_options_clear_on_wide_screens() -> Result<()> {
    let invites = frame("invites-on", 1920, 1080)?;
    let console = frame("console-online", 1920, 1080)?;
    for label in ["Server controls", "Invites", "Console"] {
        let a = invites.shown(label).center();
        let b = console.shown(label).center();
        assert!(
            (a - b).length() < 2.,
            "{label} changed position from {a:?} to {b:?}"
        );
    }
    let settings = frame("launch-options", 2560, 1440)?;
    settings.horizontal(&["Back to Play", "Launch options", "Server online", "Refresh"]);
    assert!(
        settings.shown("Launch options").left() - settings.shown("Back to Play").right() >= 24.
    );
    Ok(())
}

#[test]
fn console_keeps_commands_and_the_latest_line_visible_with_many_players() -> Result<()> {
    for (w, h) in [(778, 544), (800, 600), (1024, 640), (1200, 800)] {
        for view in ["console-online", "console-crowded"] {
            let screen = frame(view, w, h)?;
            let command = screen.shown("Server command");
            let send = screen.shown("Send");
            let bounds = screen.labels.iter().position(|(s, _)| s == "Send").unwrap();
            assert!(
                send.center().y + 23. <= screen.clips[bounds].bottom(),
                "The command bar is cut off in {view} at {w} × {h}"
            );
            if view == "console-crowded" {
                screen.shown("48 players");
                screen.shown("Guest01");
                screen.shown("Load Older Logs (48)");
                let (text, _) = screen
                    .labels
                    .iter()
                    .find(|(s, _)| s.ends_with("Chunk 400 saved"))
                    .expect("Latest output");
                let line = screen.shown(text);
                assert!(line.bottom() < command.top());
            }
        }
    }
    Ok(())
}

#[test]
fn console_entries_start_at_the_command_input_margin() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800), (1920, 1080)] {
        let v = frame("console-online", w, h)?;
        let line = v
            .labels
            .iter()
            .find(|(s, _)| s.ends_with("Guest joined the game"))
            .unwrap()
            .1;
        assert!(
            (line.left() - v.shown("Server command").left()).abs() < 6.,
            "Console row at {line:?}"
        );
    }
    Ok(())
}

#[test]
fn invites_explain_the_private_part_without_printing_it() -> Result<()> {
    for name in ["invites-on", "invites-saved", "invites-settings"] {
        let v = frame(name, 778, 544)?;
        v.shown("Copied links include the invite key");
        v.absent("Private key");
        v.absent("#secret=");
        v.absent("&fp=");
    }
    Ok(())
}

#[test]
fn pasting_just_the_address_explains_how_to_get_the_key_in_both_forms() -> Result<()> {
    let advice = "Missing key. Ask the host to use Copy invite.";
    for form in ["connection-bad", "client-incomplete-invite"] {
        for (w, h) in [(778, 544), (1200, 800)] {
            let v = frame(form, w, h)?;
            v.shown(advice);
            assert!(!v.elided.iter().any(|text| text == advice));
            v.absent("Missing invite secret");
            v.absent("new-host.example");
        }
    }
    Ok(())
}

#[test]
fn active_transfer_rate_is_visible_without_opening_a_detail_view() -> Result<()> {
    for (name, source) in [
        ("client-launch", "Mojang"),
        ("match-downloading", "Modrinth"),
        ("match-queue", "Mojang"),
        ("transfers-mini", "Modrinth"),
        ("pack-downloading", "GitHub"),
        ("update-downloading", "GitHub"),
    ] {
        let v = frame(name, 800, 600)?;
        for marker in [source, "1.5 MB/s"] {
            let text = v
                .labels
                .iter()
                .find(|(s, _)| s.contains(marker))
                .unwrap_or_else(|| panic!("{name} misses {marker}: {:?}", v.labels));
            v.shown(&text.0);
        }
    }
    Ok(())
}

#[test]
fn local_archives_are_distinct_from_the_provider_on_both_sides() -> Result<()> {
    for (name, amount) in [
        ("match-cached", "26.0 MB / 142.0 MB"),
        ("pack-cached", "61.5 MB / 184.0 MB"),
    ] {
        let view = frame(name, 778, 544)?;
        view.shown("Checking local copy");
        assert!(view.labels.iter().any(|(s, _)| s.contains(amount)));
        assert!(view.labels.iter().any(|(s, _)| s.contains("This PC")));
        assert!(
            !view
                .labels
                .iter()
                .any(|(s, _)| s.contains("MB/s") || s.contains("Receiving from"))
        );
        view.absent("Downloading archive");
        view.absent("Downloading client pack");
        view.shown("Cancel");
    }
    Ok(())
}

#[test]
fn active_update_only_offers_available_actions_and_the_pack_size_is_consistent() -> Result<()> {
    for (width, height) in [(778, 544), (1200, 800)] {
        let update = frame("update-downloading", width, height)?;
        for text in [
            "Cancel",
            "Release notes",
            "Install and restart Core after download",
        ] {
            update.shown(text);
        }
        for text in [
            "Skip version",
            "Remind me later",
            "Download update",
            "Downloading…",
        ] {
            update.absent(text);
        }
        let pack = frame("pack-downloading", width, height)?;
        assert!(
            pack.labels
                .iter()
                .any(|(s, _)| s.contains("61.5 MB / 184.0 MB"))
        );
    }
    Ok(())
}

#[test]
fn server_startup_displays_elapsed_time_instead_of_a_percentage_of_the_timeout() -> Result<()> {
    let v = frame("pack-starting", 800, 600)?;
    v.shown("Testing server locally");
    v.shown("1:14 elapsed");
    v.absent("74 / 900");
    Ok(())
}

#[test]
fn client_transfer_card_has_one_action_and_counts_the_complete_queue() -> Result<()> {
    for (width, height) in [(800, 600), (1200, 800)] {
        let v = frame("match-downloading", width, height)?;
        v.absent("Get the client pack");
        v.shown("Downloading client pack");
        v.shown("26.0 MB / 142.0 MB");
        v.shown("Cancel");
        assert_eq!(
            v.labels
                .iter()
                .filter(|(s, _)| s.contains("Modrinth"))
                .count(),
            1
        );
        let v = frame("match-queue", width, height)?;
        v.shown("2,300 / 3,890 files");
        v.shown("26.0 MB received");
        v.absent("26.0 MB / 142.0 MB");
        v.absent("Downloading a-long-file-name.jar");
        let disk = frame("match-disk-wait", width, height)?;
        disk.shown("Saving files locally");
        disk.shown("No progress for 16 s");
        disk.absent("Receiving from Mojang");
        disk.shown("2,300 / 3,890 files");
        let network = frame("match-network-wait", width, height)?;
        network.shown("Waiting for files");
        network.shown("Mojang");
        network.shown("No progress for 16 s");
    }
    Ok(())
}

#[test]
fn mod_updates_show_current_and_new_versions_including_disabled_dependencies() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let simple = frame("mods-replace", w, h)?;
        simple.shown("1.1.0 → 1.2.0");
        simple.shown("Update files");
        let linked = frame("mods-dependencies-disabled", w, h)?;
        linked.shown("1.1.0 → 1.2.0");
        linked.shown("Update & enable  ·  1.0 → 2.0");
        linked.shown("Cloud Textures");
        linked.absent("cloud123");
        linked.shown("Enable and update");
    }
    Ok(())
}

#[test]
fn dependency_review_names_the_parent_and_separates_support_from_destination() -> Result<()> {
    for (w, h) in [(778, 544), (800, 600), (1280, 800), (1920, 1080)] {
        let view = frame("mods-dependencies", w, h)?;
        view.shown("1 required dependency");
        view.shown("Needed by Blue Skies");
        view.shown("Main mod");
        view.shown("Suggested");
        view.shown("Client Only");
        view.horizontal(&["Mod", "Supports", "Install on"]);
        view.shown("Cloud Library");
        view.shown("Both");
        view.shown("Client only");
        view.shown("Optional add-ons");
        view.shown("Cloud-Textures.jar");
        view.horizontal(&["Cancel", "Install 2 mods"]);
        view.absent("Includes required dependencies");
    }
    let both = frame("mods-dependencies-both", 800, 600)?;
    both.shown("1 required dependency");
    both.shown("Client & Server");
    both.shown("Suggested");
    assert_eq!(both.count("Cloud Library"), 1);
    let mismatch = frame("mods-dependencies-mismatch", 778, 544)?;
    mismatch.shown("Cloud Library only runs on the server.");
    mismatch.shown("Use server only");
    mismatch.shown("Install anyway");
    mismatch.shown("Server only");
    let missing = frame("mods-dependencies-missing", 800, 600)?;
    missing.shown("Cloud-Library-2.0.jar");
    missing.shown("Not listed");
    missing.absent("Suggested");
    missing.absent("Install anyway");
    let normal = frame("mods-install", 800, 600)?;
    normal.absent("required dependenc");
    normal.shown("Install");
    Ok(())
}

#[test]
fn disabled_mods_have_a_distinct_section_below_active_rows_even_after_import() -> Result<()> {
    let host = frame("mods-separated", 1240, 900)?;
    host.vertical(&["Ember", "Willow", "Disabled mods (1)", "Alpine"]);
    let client = frame("client-imported-extra", 1240, 900)?;
    client.vertical(&["My Mods", "Willow", "Disabled mods (1)", "Alpine"]);
    client.shown("2 extra mods");
    client.absent("Up to date");
    let solo = frame("manual-mods", 1240, 900)?;
    solo.vertical(&["Blue Skies", "Disabled mods (1)", "Iron Tools"]);
    Ok(())
}

#[test]
fn sorted_mod_headers_and_folded_rows_fit_the_library() -> Result<()> {
    for (width, height) in [(778, 544), (1200, 800), (1920, 1080)] {
        let view = frame("mods-folded", width, height)?;
        view.horizontal(&["Mod Name (4)", "Location", "Current", "Update", "Actions"]);
        view.shown("Enabled mods (3)");
        view.absent("Litematica");
        if width >= 1200 {
            view.vertical(&["Architectury", "Balm", "BlueMap", "Disabled mods (1)"]);
            assert!(view.shown("BlueMap").right() < view.shown("5.30-fabric").left());
        }
    }
    Ok(())
}

#[test]
fn matching_required_files_are_counted_once_in_imported_profiles() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let client = frame("lower-client-imported", w, h)?;
        client.horizontal(&["My Mods", "0 extra mods", "Show required (2)"]);
        assert_eq!(client.count("Core Library"), 1);
        client.absent("Disabled mods (");
    }
    Ok(())
}

#[test]
fn category_badges_sum_to_the_dock_total_and_fit_compact_layouts() -> Result<()> {
    for (w, h) in [(778, 544), (980, 680), (1440, 900)] {
        let notice = frame("overview-pack-update", w, h)?;
        let action = notice.shown("View modpack update");
        let heading = notice.shown("Updates available");
        assert!(!action.intersects(heading));
        notice.shown("1.0.0 → 1.2.3");
        for (name, resources, total) in [
            ("content-badges", "4", "7"),
            ("content-large-badges", "128", "131"),
        ] {
            let v = frame(name, w, h)?;
            v.horizontal(&[
                "Mods",
                "Shaders",
                "2",
                "Resource Packs",
                resources,
                "Modpack",
                "1",
            ]);
            let dock = v.shown("Content");
            let count = v.shown(total);
            assert!(
                count.bottom() < dock.top() && (count.center().x - dock.center().x).abs() < 33.
            );
        }
    }
    Ok(())
}

#[test]
fn managed_mods_explain_how_to_customize_without_offering_an_unsafe_edit() -> Result<()> {
    for (w, h) in [(800, 600), (1200, 800), (1920, 1080)] {
        let view = frame("mods-managed", w, h)?;
        view.shown("Customize mods");
        view.absent("Server Only");
        if h >= 800 {
            view.shown("Both packs");
            view.shown("Files differ");
        }
        view.absent("Choose files");
        view.absent("Drop .jar files here");
        let normal = frame("mods-installed", w, h)?;
        normal.absent("Customize mods");
    }
    Ok(())
}

#[test]
fn online_hosts_can_pair_the_client_from_invites_before_sharing() -> Result<()> {
    for (w, h) in [(800, 600), (1511, 1041)] {
        for (view, action) in [
            ("invites-pair", "Download & check"),
            ("invites-match", "Pair client pack"),
            ("invites-ready", "Start sharing"),
        ] {
            let shot = frame(view, w, h)?;
            shot.shown(action);
            shot.absent("Stop the server to pair");
            shot.absent("Stop Minecraft before changing sharing");
            if view == "invites-ready" {
                shot.absent("Download & check");
                shot.shown("Client pack paired");
                shot.absent("Pair a client pack so players can install it.");
            } else {
                shot.shown("Pair a client pack so players can install it.");
            }
        }
    }
    Ok(())
}

#[test]
fn large_packs_show_a_memory_choice_and_heap_crashes_offer_an_action() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let view = frame("match-memory", w, h)?;
        view.shown("Max RAM (GB)");
        view.shown("274 mods  ·  1 config file");
        view.shown("Suggested 8 GB");
        view.shown("Install client pack");
        let normal = frame("match-review", w, h)?;
        normal.absent("Max RAM (GB)");
        let failed = frame("client-memory", w, h)?;
        failed.shown("Minecraft ran out of memory");
        failed.horizontal(&["Game log", "Adjust memory"]);
        failed.absent("Back to Play");
    }
    Ok(())
}

#[test]
fn player_gallery_and_pack_repairs_fit_compact_and_desktop_layouts() -> Result<()> {
    for (width, height) in [(778, 544), (1200, 800)] {
        let page = |view| frame(view, width, height);
        let gallery = page("gallery-grid")?;
        gallery.dock(true);
        let open = gallery.shown("Open folder");
        assert!(gallery.labels.iter().any(|(name, r)| name == "Screenshots"
            && (r.center().y - open.center().y).abs() < 6.
            && r.right() < open.left()));
        gallery.horizontal(&["2026-12-26_21.14.03.png", "2026-12-26_17.45.28.png"]);
        let single = page("gallery-single")?;
        single.shown("2026-12-26_21.14.03.png");
        single.absent("All screenshots");
        let viewer = page("gallery-preview")?;
        viewer.horizontal(&["All screenshots", "2 of 3", "Open folder"]);
        viewer.shown("2026-12-26_17.45.28.png");
        let empty = page("gallery-empty")?;
        empty.vertical(&["No screenshots yet", "Press F2 in Minecraft to take one."]);
        let damaged = page("paired-repair")?;
        damaged.shown("Client pack needs repair");
        damaged.shown("mods/core-library.jar");
        damaged.shown("resourcepacks/landscape.zip");
        damaged.horizontal(&["Review repair", "Verify files", "Refresh"]);
        damaged.absent("Download & review");
    }
    Ok(())
}

#[test]
fn upgrades_keep_the_main_action_and_download_source_visible() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let host = frame("pack-update-summary", w, h)?;
        host.shown("Review files");
        host.absent("Search files");
        host.horizontal(&["Test startup before updating", "Start server after update"]);
        let action = host.shown("Update modpack");
        assert!(
            action.bottom() + 12. < host.shown("Content").top() - 48.,
            "Server action obscured by the dock: {action:?}"
        );
        let client = frame("paired-update", w, h)?;
        client.shown("Review files");
        client.absent("Search files");
        client.horizontal(&["Back", "Update client pack"]);
        let source = frame("paired-source", w, h)?;
        let select = source.shown("Server");
        let note = source
            .labels
            .iter()
            .find(|(s, _)| s.ends_with("from the publisher."))
            .unwrap()
            .1;
        assert!(
            note.right() + 20. < select.left(),
            "Download note overlaps the selector"
        );
        source.shown("Remove client…");
        for (view, from, switch) in [
            (
                "paired-provider",
                "Download from Modrinth · abc",
                "Switch to server",
            ),
            (
                "paired-download",
                "Download from your server",
                "Switch to Modrinth",
            ),
        ] {
            let page = frame(view, w, h)?;
            page.horizontal(&[from, switch]);
            page.shown("Download & review");
        }
    }
    Ok(())
}

#[test]
fn paired_players_can_see_personal_content_and_the_original_pack_controls() -> Result<()> {
    for (width, height) in [(778, 544), (1200, 800)] {
        let page = |view| frame(view, width, height);
        let mods = page("paired-content")?;
        mods.horizontal(&["Mods", "Shaders", "Resource Packs", "Modpack"]);
        mods.horizontal(&["Library", "Browse", "Updates", "Watchlist"]);
        mods.horizontal(&["Browse Modrinth", "Choose files"]);
        mods.shown("Included in modpack");
        mods.absent("Client pack ready");
        let bundled = page("paired-expanded")?;
        bundled.shown("Search pack files");
        for row in ["Core Library", "Landscape", "World Tools"] {
            bundled.shown(row);
        }
        bundled.absent("Disable");
        let status = page("match-ready")?;
        status.shown("Client pack ready");
        status.horizontal(&["Verify files", "Refresh"]);
        let files = page("paired-files")?;
        files.horizontal(&["Move folder…", "Import data…"]);
        files.shown("Remove client…");
        files.shown("Open Modpack");
        let confirm = page("paired-move")?;
        confirm.shown("Move the entire profile?");
        confirm.horizontal(&["Cancel", "Move folder"]);
    }
    frame("server-downloads-off", 1200, 800)?.absent("Move folder…");
    Ok(())
}

#[test]
fn download_access_is_visible_where_players_and_owners_can_act() -> Result<()> {
    for (w, h) in [(778, 544), (1200, 800)] {
        let server = frame("server-downloads-off", w, h)?;
        server.shown("Allow downloads from this server");
        server.shown("Players need a local copy or a download from the publisher.");
        let host = frame("mods-no-downloads", w, h)?;
        host.shown("2 shared files have no Modrinth match");
        host.horizontal(&["Show files", "Allow downloads…"]);
        let import = frame("mods-local-import", w, h)?;
        import.shown("Players need a Modrinth match or direct downloads.");
        frame("mods-import", w, h)?.absent("Players need a Modrinth match");
        let profile = frame("client-modrinth-only", w, h)?;
        profile.shown("Direct downloads are off for this server.");
        profile.shown("Modrinth only");
        profile.absent("Your host also allows direct downloads.");
        let table = frame("client-restricted", w, h)?;
        table.shown("Download available (1)");
        table.absent("Switch to");
        table.absent("Download required (2)");
        table.absent("Try Server");
        let mixed = frame("client-mixed", w, h)?;
        mixed.horizontal(&[
            "2 from Modrinth  ·  1 from your server",
            "Switch to server",
            "Refresh",
        ]);
        let play = frame("play-catalog", w, h)?;
        play.shown("Downloads from Modrinth");
        play.horizontal(&["Download mods (2)", "Switch to server", "Manage mods"]);
        let blocked = frame("play-restricted", w, h)?;
        blocked.shown("Manage mods");
        blocked.horizontal(&["Example-Mod-1.2.jar", "Ask host"]);
        blocked.horizontal(&["Core-Library-1.2.jar", "Modrinth"]);
        blocked.absent("Switch to server");
        blocked.absent("Review download");
        blocked.absent("Try Server");
        let extras = frame("asset-restricted", w, h)?;
        extras.shown("View Shaders");
        extras.horizontal(&["New Lights.zip", "Ask host"]);
        extras.absent("Sync Shaders");
        extras.absent("Downloads from your server");
    }
    Ok(())
}

#[test]
fn repairing_old_server_copies_never_prompts_for_another_download() -> Result<()> {
    for (w, h) in [(800, 600), (1200, 800)] {
        let view = frame("play-repair-mods", w, h)?;
        view.shown("Repair mods (2)");
        view.shown("Duplicate server mods");
        view.absent("Download mods (2)");
        view.absent("Review download (2)");
        view.absent("Client updates");
        view.absent("Downloads from your server with your approval");
    }
    Ok(())
}

#[test]
fn server_overview_compares_game_and_loader_versions_without_hiding_start() -> Result<()> {
    for (w, h) in [(800, 600), (1200, 800)] {
        let view = frame("server-updates", w, h)?;
        view.shown("Minecraft");
        view.shown("Fabric Loader");
        view.shown("1.21.1 → 1.21.3");
        view.shown("0.16.1 → 0.17.2");
        view.shown("Review versions");
        view.shown("Start server");
        view.shown("Console");
        view.shown("Invite players");
    }
    Ok(())
}
