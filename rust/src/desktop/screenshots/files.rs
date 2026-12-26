//! Only Minecraft's screenshots subfolder in the active game directory.
//! Listing files never creates a directory or decodes the whole collection.
use crate::storage::{Root, check_open_file, linked, optional_meta, simple_name};
use anyhow::{Context as _, Result, ensure};
use image::{ImageDecoder, ImageFormat, ImageReader};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufReader, Read, Seek},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(super) const FOLDER: &str = "screenshots";

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) struct Shot {
    pub name: String,
    pub modified: SystemTime,
    pub bytes: u64,
}

#[derive(Default)]
pub(super) struct Album {
    pub modified: Option<SystemTime>,
    pub shots: Vec<Shot>,
}

pub(super) struct Pixels {
    pub original: (u32, u32),
    pub digest: Option<[u8; 32]>,
    pub image: egui::ColorImage,
}

fn format(name: &str) -> Option<ImageFormat> {
    let ext = Path::new(name).extension()?.to_str()?;
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::WebP),
        _ => None,
    }
}

pub(super) fn list(root: &Root, since: Option<SystemTime>) -> Result<Option<Album>> {
    let folder = root.child(FOLDER)?;
    let Some(metadata) = optional_meta(&folder)? else {
        return Ok(Some(Album::default()));
    };
    ensure!(metadata.is_dir(), "Expected a screenshots folder");
    let modified = metadata.modified().ok();
    if since.is_some() && modified == since {
        return Ok(None);
    }
    let mut shots = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if format(&name).is_none() || simple_name(&name).is_err() {
            continue;
        }
        let Ok(mut meta) = entry.metadata() else {
            continue;
        };
        if linked(&meta) {
            // A directory listing in a synced folder may show a provider
            // attribute. Recheck the entry itself, rejecting actual links.
            let Ok(Some(checked)) = optional_meta(&entry.path()) else {
                continue;
            };
            meta = checked;
        }
        if meta.is_file() {
            shots.push(Shot {
                name,
                modified: meta.modified()?,
                bytes: meta.len(),
            });
        }
    }
    shots.sort_unstable_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.name.cmp(&a.name))
    });
    Ok(Some(Album { modified, shots }))
}

fn checked(root: &Root, shot: &Shot) -> Result<(PathBuf, fs::File, ImageFormat)> {
    simple_name(&shot.name)?;
    let expected = format(&shot.name).context("Unsupported screenshot format")?;
    let path = root.child(&format!("{FOLDER}/{}", shot.name))?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
    }
    let file = options.open(&path)?;
    check_open_file(&file, &path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() == shot.bytes && meta.modified()? == shot.modified,
        "Screenshot changed"
    );
    ensure!(
        (1..=96 << 20).contains(&shot.bytes),
        "Invalid screenshot size"
    );
    Ok((path, file, expected))
}

// Bind actions to the bytes the player actually previewed. Grid tiles do not
// need an identity check and never read the file a second time.
fn digest(file: &mut fs::File, shot: &Shot) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let count = std::io::copy(&mut file.take(shot.bytes + 1), &mut hash)?;
    ensure!(count == shot.bytes, "Screenshot changed");
    file.rewind()?;
    Ok(hash.finalize().into())
}
pub(super) fn recycle(root: &Root, shot: &Shot, expected: [u8; 32]) -> Result<()> {
    let (path, mut file, _) = checked(root, shot)?;
    ensure!(
        digest(&mut file, shot)? == expected,
        "Screenshot changed. Open it again before deleting."
    );
    super::recycle::send(&path, &file)
}
pub(super) fn original(root: &Root, shot: &Shot, expected: [u8; 32]) -> Result<egui::ColorImage> {
    let (_, mut file, format) = checked(root, shot)?;
    ensure!(
        digest(&mut file, shot)? == expected,
        "Screenshot changed. Open it again before copying."
    );
    Ok(pixels(file, format, None, None)?.image)
}
pub(super) fn decode(root: &Root, shot: &Shot, large: bool) -> Result<Pixels> {
    let (_, mut file, format) = checked(root, shot)?;
    let digest = large.then(|| digest(&mut file, shot)).transpose()?;
    pixels(
        file,
        format,
        Some(if large { (2048, 1440) } else { (448, 320) }),
        digest,
    )
}

fn pixels(
    file: fs::File,
    expected: ImageFormat,
    limit: Option<(u32, u32)>,
    digest: Option<[u8; 32]>,
) -> Result<Pixels> {
    let mut reader = ImageReader::new(BufReader::new(file)).with_guessed_format()?;
    ensure!(reader.format() == Some(expected), "Unexpected image format");
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(192 << 20);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w > 0
            && h > 0
            && u64::from(w) * u64::from(h) <= 36_000_000
            && decoder.total_bytes() <= 144 << 20,
        "Screenshot too large for a preview"
    );
    let image = image::DynamicImage::from_decoder(decoder)?;
    let (width, height) = limit.unwrap_or((w, h));
    let small = if w > width || h > height {
        image.thumbnail(width, height)
    } else {
        image
    }
    .into_rgba8();
    Ok(Pixels {
        original: (w, h),
        digest,
        image: egui::ColorImage::from_rgba_unmultiplied(
            [small.width() as usize, small.height() as usize],
            small.as_raw(),
        ),
    })
}
