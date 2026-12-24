use super::*;
use crate::profile::ownership::FolderId;
use crate::storage::write_json;

struct Fixture {
    _tmp: tempfile::TempDir,
    app: PathBuf,
    game: PathBuf,
    host: PathBuf,
    imported: PathBuf,
}

fn fixture() -> Result<Fixture> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let app = root.dir("Minecraft Core Rust")?;
    let mut profile = Profile::open(app.path())?;
    for name in [
        "accounts",
        "updates",
        "cache",
        "identities",
        "logs",
        "client-packs",
    ] {
        fs::write(app.dir(name)?.child("sample")?, "private")?;
    }
    let mut add = |name: &str, kind: Kind, created: bool| -> Result<PathBuf> {
        let game = root.dir(name)?;
        let config = if kind == Kind::Client {
            CLIENT_CONFIG
        } else {
            SERVER_CONFIG
        };
        write_json(&game.child(config)?, &serde_json::json!({}))?;
        fs::write(game.dir("saves")?.child("world.txt")?, "unique game")?;
        let mut item = Instance::new(kind, name.rsplit('/').next().unwrap(), game.path())?;
        if created {
            item.record_creation(Some(&FolderId::read(game.path())?));
        }
        profile.edit(move |d| d.register(item))?;
        Ok(game.path().to_owned())
    };
    let game = add("Clients/My game", Kind::Client, true)?;
    let host = add("Custom/Sea", Kind::Server, true)?;
    let imported = add("Clients/Original", Kind::Client, false)?;
    fs::write(
        root.dir("Clients/Not registered")?.child("other")?,
        "unrelated",
    )?;
    Ok(Fixture {
        _tmp: tmp,
        app: app.path().into(),
        game,
        host,
        imported,
    })
}

#[test]
fn two_unchecked_choices_keep_everything_and_each_opt_in_has_its_own_scope() -> Result<()> {
    assert_eq!(
        Choices::default(),
        Choices {
            data: false,
            games: false
        }
    );
    for data in [false, true] {
        for games in [false, true] {
            let f = fixture()?;
            let settings = f.app.join("config/minecraft-core-config.json");
            let before = fs::read(&settings)?;
            let review = Review::inspect(&f.app)?;
            assert_eq!(
                review.games.iter().map(|i| &i.path).collect::<Vec<_>>(),
                [&f.game, &f.host]
            );
            assert_eq!(review.kept, 1);
            review.apply(Choices { data, games })?;
            for path in [&f.game, &f.host] {
                assert_eq!(path.exists(), !games);
                if !games {
                    assert_eq!(fs::read(path.join("saves/world.txt"))?, b"unique game");
                }
            }
            assert_eq!(
                fs::read(f.imported.join("saves/world.txt"))?,
                b"unique game"
            );
            assert_eq!(
                fs::read(f.imported.parent().unwrap().join("Not registered/other"))?,
                b"unrelated"
            );
            assert_eq!(f.app.exists(), !data);
            if !data {
                assert_eq!(fs::read(f.app.join("accounts/sample"))?, b"private");
                if !games {
                    assert_eq!(fs::read(&settings)?, before);
                }
                let saved = Profile::open(&f.app)?;
                assert_eq!(saved.data.instances.len(), if games { 1 } else { 3 });
                assert!(saved.data.instances.iter().any(|i| i.path == f.imported));
            }
        }
    }
    Ok(())
}

#[test]
fn replacement_with_copied_receipt_cannot_be_removed() -> Result<()> {
    let f = fixture()?;
    let review = Review::inspect(&f.app)?;
    let old = f.game.with_file_name("original-backup");
    fs::rename(&f.game, &old)?;
    fs::create_dir_all(f.game.join(".minecraft-core-state"))?;
    for name in [CLIENT_CONFIG, ".minecraft-core-state/folder-owner"] {
        fs::copy(old.join(name), f.game.join(name))?;
    }
    assert!(
        review
            .apply(Choices {
                data: true,
                games: true
            })
            .is_err()
    );
    assert!(f.game.exists() && old.exists() && f.host.exists() && f.app.exists());
    let again = Review::inspect(&f.app)?;
    assert_eq!(again.games.len(), 1);
    assert_eq!(again.games[0].path, f.host);
    Ok(())
}

#[test]
fn busy_or_changed_last_game_cannot_trigger_partial_cleanup() -> Result<()> {
    for busy in [true, false] {
        let f = fixture()?;
        let review = Review::inspect(&f.app)?;
        let _lock = if busy {
            Some(Root::open(&f.host)?.guard(".minecraft-core-runtime.lock")?)
        } else {
            fs::remove_file(f.host.join(".minecraft-core-state/folder-owner"))?;
            None
        };
        assert!(
            review
                .apply(Choices {
                    data: true,
                    games: true
                })
                .is_err()
        );
        assert!(f.game.exists() && f.host.exists() && f.app.exists());
    }
    Ok(())
}

#[test]
fn absent_profile_stays_absent_and_unrelated_folders_are_preserved() -> Result<()> {
    let f = fixture()?;
    let missing = f.app.with_file_name("missing");
    let empty = Review::inspect(&missing)?;
    assert!(empty.games.is_empty() && !missing.exists());
    fs::create_dir(f.app.join("photos"))?;
    fs::write(f.app.join("photos/other.txt"), "keep")?;
    Review::inspect(&f.app)?.apply(Choices {
        data: true,
        games: false,
    })?;
    assert!(!f.app.join("config").exists());
    assert_eq!(fs::read(f.app.join("photos/other.txt"))?, b"keep");
    Ok(())
}

#[cfg(windows)]
#[test]
fn appdata_with_different_casing_still_uses_the_actual_profile() -> Result<()> {
    let f = fixture()?;
    let lower = f.app.with_file_name("minecraft core rust");
    assert!(lower.exists());
    let review = Review::inspect(&lower)?;
    assert_eq!(review.data_path(), Some(f.app.as_path()));
    assert_eq!(review.games.len(), 2);
    Ok(())
}

#[test]
fn opening_the_uninstaller_never_adopts_a_directory_with_a_matching_name() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let app = temp.path().join("Minecraft Core Rust");
    fs::create_dir_all(app.join("logs"))?;
    fs::write(app.join("logs/notes"), "keep")?;
    let review = Review::inspect(&app)?;
    assert!(review.data_path().is_none());
    assert!(!app.join("config").exists());
    assert!(
        review
            .apply(Choices {
                data: true,
                games: false
            })
            .is_err()
    );
    assert_eq!(fs::read(app.join("logs/notes"))?, b"keep");
    Ok(())
}

#[test]
fn host_warning_matches_saved_identities_and_detects_new_ones_after_review() -> Result<()> {
    let f = fixture()?;
    let review = Review::inspect(&f.app)?;
    assert!(!review.host_keys);
    fs::write(f.app.join("identities/host.json"), "{}")?;
    assert!(
        review
            .apply(Choices {
                data: true,
                games: false
            })
            .is_err()
    );
    let review = Review::inspect(&f.app)?;
    assert!(review.host_keys);
    assert!(f.host.exists() && f.game.exists());
    Ok(())
}

#[test]
fn settings_cleanup_cannot_delete_a_game_or_a_replaced_data_directory() -> Result<()> {
    for change in ["replaced", "world", "pack in progress"] {
        let f = fixture()?;
        let review = Review::inspect(&f.app)?;
        assert_eq!(review.data_path(), Some(f.app.as_path()));
        match change {
            "replaced" => {
                fs::rename(f.app.join("logs"), f.app.join("old"))?;
                fs::create_dir(f.app.join("logs"))?;
            }
            "world" => fs::write(f.app.join("logs/level.dat"), "keep")?,
            _ => {
                fs::create_dir_all(f.app.join("client-packs/transactions/installing"))?;
            }
        }
        assert!(
            review
                .apply(Choices {
                    data: true,
                    games: true
                })
                .is_err()
        );
        assert!(f.app.join("logs").exists() && f.host.exists() && f.game.exists());
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn junction_inside_a_selected_game_is_never_followed_or_removed() -> Result<()> {
    use std::os::windows::process::CommandExt;
    let f = fixture()?;
    let junction = f.host.join("external");
    let status = std::process::Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe")
    )
    .creation_flags(0x08000000)
    .args(["-NoProfile", "-NonInteractive", "-Command",
        "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_TARGET | Out-Null"])
    .env("TEST_LINK", &junction)
    .env("TEST_TARGET", &f.imported)
    .status()?;
    assert!(status.success());
    let result = Review::inspect(&f.app)?.apply(Choices {
        data: true,
        games: true,
    });
    assert!(result.is_err() && f.game.exists() && f.host.exists());
    assert!(crate::storage::linked(&fs::symlink_metadata(&junction)?));
    fs::remove_dir(junction)?;
    assert_eq!(
        fs::read(f.imported.join("saves/world.txt"))?,
        b"unique game"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn files_locked_against_deletion_prevent_removing_any_folder() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let f = fixture()?;
    let review = Review::inspect(&f.app)?;
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(f.host.join("saves/world.txt"))?;
    assert!(
        review
            .check(Choices {
                data: false,
                games: true
            })
            .is_err()
    );
    assert!(
        review
            .apply(Choices {
                data: false,
                games: true
            })
            .is_err()
    );
    assert!(f.game.exists() && f.host.exists() && Profile::open(&f.app)?.data.instances.len() == 3);
    Ok(())
}

#[test]
fn interrupted_modpack_setup_preserves_the_recovery_record_until_it_is_resolved() -> Result<()> {
    use crate::packs::operations::{Outcome, Purpose, Ticket};
    let f = fixture()?;
    let root = Root::open(&f.app)?;
    let host = Profile::open(&f.app)?.data.instances[1].clone();
    let ticket = Ticket::begin(&root, &host, Purpose::Setup)?;
    let choices = Choices {
        data: true,
        games: false,
    };
    assert!(Review::inspect(&f.app)?.apply(choices).is_err());
    ticket.finish(&root, Outcome::Completed)?;
    Review::inspect(&f.app)?.apply(choices)?;
    assert!(!f.app.exists() && f.host.exists() && f.game.exists());
    Ok(())
}

#[test]
fn game_only_removal_keeps_the_folder_if_a_world_is_playing() -> Result<()> {
    let f = fixture()?;
    let session = File::create_new(f.host.join("saves/session.lock"))?;
    session.try_lock()?;
    let review = Review::inspect(&f.app)?;
    assert!(
        review
            .apply(Choices {
                data: false,
                games: true
            })
            .is_err()
    );
    assert!(f.game.exists() && f.host.exists() && f.app.exists());
    Ok(())
}

#[test]
fn staging_rolls_back_when_a_later_folder_cannot_be_moved() -> Result<()> {
    let f = fixture()?;
    let review = Review::inspect(&f.app)?;
    let first = owned(review.profile.as_ref().unwrap(), &review.games[0])?;
    let last = owned(review.profile.as_ref().unwrap(), &review.games[1])?;
    let unexpected = f.host.with_file_name("moved");
    fs::rename(&f.host, &unexpected)?;
    let stage = || -> Result<()> {
        let _first = Parked::new(&first)?;
        assert!(!f.game.exists());
        let _last = Parked::new(&last)?;
        Ok(())
    };
    assert!(stage().is_err());
    assert_eq!(fs::read(f.game.join("saves/world.txt"))?, b"unique game");
    assert_eq!(
        fs::read(unexpected.join("saves/world.txt"))?,
        b"unique game"
    );
    Ok(())
}

#[test]
fn changed_configuration_and_pending_repairs_preserve_all_data() -> Result<()> {
    for pending in [true, false] {
        let f = fixture()?;
        let review = Review::inspect(&f.app)?;
        if pending {
            fs::write(f.game.join(crate::client::PENDING), b"pending")?;
        } else {
            fs::write(f.app.join("config/minecraft-core-config.json"), b"{}")?;
        }
        assert!(
            review
                .apply(Choices {
                    data: true,
                    games: true
                })
                .is_err()
        );
        assert!(f.game.exists() && f.host.exists() && f.app.exists());
    }
    Ok(())
}
