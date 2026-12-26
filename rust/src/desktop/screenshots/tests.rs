use super::*;
use std::fs;

#[test]
fn actions_use_original_pixels_and_reject_a_different_picture_with_the_same_metadata() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let path = root.dir(files::FOLDER)?.child("mountains.png")?;
    image::RgbImage::from_pixel(3072, 32, image::Rgb([10, 32, 228])).save(&path)?;
    let shot = files::list(&root, None)?.unwrap().shots.remove(0);
    let preview = files::decode(&root, &shot, true)?;
    assert_eq!(preview.image.width(), 2048);
    let digest = preview.digest.unwrap();
    let copy = files::original(&root, &shot, digest)?;
    assert_eq!(copy.size, [3072, 32]);
    assert_eq!(copy[(3000, 24)], Color32::from_rgb(10, 32, 228));
    let mut different = fs::read(&path)?;
    different[20] ^= 1;
    fs::write(&path, &different)?;
    fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(shot.modified)?;
    assert_eq!(
        files::list(&root, None)?.unwrap().shots.first(),
        Some(&shot)
    );
    assert!(files::original(&root, &shot, digest).is_err());
    assert!(files::recycle(&root, &shot, digest).is_err());
    assert_eq!(fs::read(path)?, different);
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "Moves one newly generated, uniquely named PNG to the Windows Recycle Bin"]
fn native_recycle_moves_only_the_previewed_fixture() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let dir = root.dir(files::FOLDER)?;
    let name = format!("CoreLauncherQA-{}.png", uuid::Uuid::new_v4());
    let path = dir.child(&name)?;
    let image = image::RgbImage::from_pixel(37, 23, image::Rgb([19, 83, 233]));
    image.save(&path)?;
    let shot = files::list(&root, None)?.unwrap().shots.remove(0);
    let digest = files::decode(&root, &shot, true)?.digest.unwrap();
    let other = dir.child("untouched.png")?;
    image.save(&other)?;
    eprintln!("Fixture {} SHA256 {}", path.display(), hex::encode(digest));
    files::recycle(&root, &shot, digest)?;
    assert!(!path.try_exists()?);
    assert_eq!(crate::storage::sha256(&other)?, hex::encode(digest));
    Ok(())
}

impl Gallery {
    // Deterministic sample images for the visual checks. No player photos
    // or filesystem activity in the reference renders.
    pub(in crate::desktop) fn fixture(&mut self, ctx: &Context, view: &str) -> Result<()> {
        let count = match view {
            "gallery-empty" => 0,
            "gallery-single" => 1,
            _ => 3,
        };
        let mut album = Album::default();
        let examples: [(&str, &[u8]); 3] = [
            (
                "2026-12-26_21.14.03.png",
                include_bytes!("../../../assets/alpenglow-night.png"),
            ),
            (
                "2026-12-26_17.45.28.png",
                include_bytes!("../../../assets/alpenglow.png"),
            ),
            (
                "2026-12-25_10.20.05.png",
                include_bytes!("../../../assets/alpenglow-day.png"),
            ),
        ];
        for (i, (name, data)) in examples.into_iter().take(count).enumerate() {
            let shot = Shot {
                name: name.into(),
                bytes: data.len() as u64,
                modified: SystemTime::UNIX_EPOCH,
            };
            album.shots.push(shot.clone());
            if view == "gallery-preview" && i != 1 {
                continue;
            }
            let image = image::load_from_memory(data)?;
            let original = (image.width(), image.height());
            let image = if view == "gallery-grid" {
                image.thumbnail(448, 320)
            } else {
                image
            };
            let image = image.into_rgba8();
            let buffer = egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            );
            let preview = Some(Preview::upload(
                ctx,
                Pixels {
                    original,
                    digest: Some([0; 32]),
                    image: buffer,
                },
            ));
            if view == "gallery-grid" {
                self.session.tiles.insert(shot, (1, preview));
            } else {
                if count > 1 {
                    self.selected = Some(name.into());
                }
                self.session.large = Some((shot, preview));
            }
        }
        self.session.album = Some(album);
        Ok(())
    }
}

#[test]
#[ignore = "Read-only screenshot check of MC_QA_PAIRED_FOLDER. Only prints counts and dimensions."]
fn existing_player_screenshots_load_from_the_current_folder() -> Result<()> {
    let folder = std::env::var_os("MC_QA_PAIRED_FOLDER").context("Set MC_QA_PAIRED_FOLDER")?;
    let root = Root::open(Path::new(&folder))?;
    let start = Instant::now();
    let album = files::list(&root, None)?.unwrap();
    eprintln!(
        "Found {} images in {:?}",
        album.shots.len(),
        start.elapsed()
    );
    let shot = album.shots.first().context("No screenshots found")?;
    for large in [false, true] {
        let start = Instant::now();
        let pixels = files::decode(&root, shot, large)?;
        eprintln!(
            "{:?} to {:?} in {:?}",
            pixels.original,
            pixels.image.size,
            start.elapsed()
        );
    }
    Ok(())
}

#[test]
fn gallery_only_requests_visible_thumbnails_even_for_ten_thousand_files() {
    let ctx = Context::default();
    style::configure(&ctx);
    let mut gallery = Gallery::default();
    let shots = (0..10_000)
        .map(|n| Shot {
            name: format!("capture-{n}.png"),
            modified: SystemTime::UNIX_EPOCH,
            bytes: 4096,
        })
        .collect();
    gallery.session.album = Some(Album {
        modified: None,
        shots,
    });
    let mut requested = 0;
    for _ in 0..TILES {
        let mut request = None;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1200., 800.),
            )),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                request = gallery.show(ui, true).1;
            });
        });
        match request {
            None => break,
            Some(Request::Image(shot, false)) => {
                assert_eq!(shot.name, format!("capture-{requested}.png"));
                gallery.session.tiles.insert(shot, (1, None));
                requested += 1;
            }
            _ => panic!("the grid requested a full image or an unnecessary scan"),
        }
    }
    assert!(
        (3..=12).contains(&requested),
        "{requested} previews for one screen"
    );
}

#[test]
fn minimized_gallery_releases_previews_and_rejects_late_replies() {
    let ctx = Context::default();
    let allocated = || ctx.tex_manager().read().num_allocated();
    let baseline = allocated();
    let mut gallery = Gallery::default();
    let shot = |n| Shot {
        name: format!("sample-{n}.png"),
        modified: SystemTime::UNIX_EPOCH,
        bytes: 24,
    };
    let pixels = || Pixels {
        original: (16, 12),
        digest: None,
        image: egui::ColorImage::filled([16, 12], Color32::BLACK),
    };
    for i in 0..(TILES * 3) {
        let (tx, rx) = mpsc::channel();
        gallery.session.pending = Some(rx);
        assert!(
            tx.send(Reply::Decoded(shot(i), false, Some(pixels())))
                .is_ok()
        );
        gallery.session.receive(&ctx);
        assert!(allocated() <= baseline + TILES);
    }
    assert_eq!(allocated(), baseline + TILES);
    let (tx, rx) = mpsc::channel();
    gallery.session.pending = Some(rx);
    assert!(
        tx.send(Reply::Decoded(shot(0), true, Some(pixels())))
            .is_ok()
    );
    gallery.session.receive(&ctx);
    assert_eq!(allocated(), baseline + TILES + 1);
    let (tx, rx) = mpsc::channel();
    gallery.session.pending = Some(rx);
    gallery.selected = Some(shot(0).name);
    gallery.park();
    assert!(
        tx.send(Reply::Decoded(shot(3), true, Some(pixels())))
            .is_err()
    );
    assert_eq!(allocated(), baseline);
    assert_eq!(gallery.selected.as_deref(), Some("sample-0.png"));
    gallery.clear();
    assert!(gallery.selected.is_none());
}

#[test]
fn a_partial_capture_retries_and_oversize_or_mislabeled_images_are_skipped() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let folder = root.dir("screenshots")?;
    let path = folder.child("writing.png")?;
    fs::write(&path, b"")?;
    let first = files::list(&root, None)?.unwrap();
    let mut session = Session::default();
    let shot = first.shots[0].clone();
    assert!(files::decode(&root, &shot, true).is_err());
    session.large = Some((shot, None));
    session.album = Some(first);
    session.poll = Some(Instant::now());
    image::RgbImage::new(44, 22).save(&path)?;
    let Some(Request::List(since)) = session.next(&Context::default(), None) else {
        panic!("a partial screenshot requires a new index")
    };
    assert_eq!(
        since, None,
        "writing the file may not change the directory timestamp"
    );
    let fresh = files::list(&root, since)?.unwrap();
    assert_eq!(
        files::decode(&root, &fresh.shots[0], true)?.original,
        (44, 22)
    );
    fs::rename(&path, folder.child("wrong.jpg")?)?;
    image::RgbImage::new(16385, 3).save(&path)?;
    let invalid = files::list(&root, None)?.unwrap();
    assert_eq!(invalid.shots.len(), 2);
    for entry in &invalid.shots {
        assert!(files::decode(&root, entry, true).is_err());
    }
    Ok(())
}

#[test]
fn only_direct_images_load_and_changes_invalidate_the_index() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    assert!(files::list(&root, None)?.unwrap().shots.is_empty());
    assert!(!root.child(files::FOLDER)?.exists());
    let dir = root.dir(files::FOLDER)?;
    fs::write(dir.child("info.txt")?, b"private")?;
    dir.dir("folder.png")?;
    let img = image::RgbImage::from_pixel(900, 600, image::Rgb([10, 60, 130]));
    img.save(dir.child("view.PNG")?)?;
    img.save(dir.child("view.jpeg")?)?;
    let album = files::list(&root, None)?.unwrap();
    assert_eq!(album.shots.len(), 2);
    assert!(files::list(&root, album.modified)?.is_none());
    for shot in &album.shots {
        let pixels = files::decode(&root, shot, false)?;
        assert_eq!(pixels.original, (900, 600));
        assert!(pixels.image.width() <= 448);
        assert!(pixels.image.height() <= 320);
        fs::write(dir.child(&shot.name)?, b"changed")?;
        assert!(files::decode(&root, shot, true).is_err());
    }
    let outside = root.child("outside.png")?;
    img.save(&outside)?;
    fs::hard_link(outside, dir.child("linked.png")?)?;
    let album = files::list(&root, None)?.unwrap();
    assert_eq!(album.shots.len(), 3);
    for shot in &album.shots {
        assert!(files::decode(&root, shot, true).is_err());
    }
    let mut forged = album.shots[0].clone();
    forged.name = "../outside.png".into();
    assert!(files::decode(&root, &forged, false).is_err());
    Ok(())
}
