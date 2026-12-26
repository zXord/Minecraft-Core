//! Only visible player heads and catalog icons are requested. Keep this
//! cache separate from the trusted artifact downloader and release it on hide.
use super::*;
use egui::{Rect, TextureHandle, TextureOptions, pos2};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
struct Images(Arc<Mutex<Cache>>);
#[derive(Default)]
struct Cache {
    entries: HashMap<String, (Instant, Image)>,
    loading: usize,
}
enum Image {
    Pending,
    Failed,
    Downloaded(egui::ColorImage),
    Ready(TextureHandle),
}
fn key() -> egui::Id {
    egui::Id::new("catalog-images")
}
pub(crate) fn release(ctx: &Context) {
    ctx.data_mut(|data| data.remove::<Images>(key()));
}

fn image_source(source: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(source).ok()?;
    if source.len() > 2048
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    match url.host_str()? {
        "cdn.modrinth.com" if url.path().starts_with("/data/") => Some(url),
        "minotar.net" => {
            let name = url.path().strip_prefix("/avatar/")?.strip_suffix("/24")?;
            ((1..=16).contains(&name.len())
                && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && url.query().is_none())
            .then_some(url)
        }
        _ => None,
    }
}

fn decode(data: Vec<u8>) -> Option<egui::ColorImage> {
    let mut source = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    source.limits(limits);
    let mut icon = source.decode().ok()?;
    if icon.width() > 160 || icon.height() > 160 {
        icon = icon.thumbnail(160, 160);
    }
    let rgba = icon.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        &rgba,
    ))
}

fn get_bytes(url: reqwest::Url) -> Option<Vec<u8>> {
    static WEB: std::sync::OnceLock<Option<reqwest::blocking::Client>> = std::sync::OnceLock::new();
    let client = WEB
        .get_or_init(|| {
            crate::net::tls_provider();
            reqwest::blocking::Client::builder()
                .https_only(true)
                .user_agent(crate::net::USER_AGENT)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()
                .ok()
        })
        .as_ref()?;
    let response = client.get(url).send().ok()?;
    const MAX: u64 = 2 * 1024 * 1024;
    if !response.status().is_success() || response.content_length().is_some_and(|size| size > MAX) {
        return None;
    }
    let mut bytes = Vec::new();
    response.take(MAX + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX {
        return None;
    }
    Some(bytes)
}

fn fetch(url: reqwest::Url) -> Option<egui::ColorImage> {
    decode(get_bytes(url)?)
}

fn skin_face(skin: &image::RgbaImage) -> Option<egui::ColorImage> {
    if !matches!(skin.dimensions(), (64, 32) | (64, 64)) {
        return None;
    }
    let mut face = image::imageops::crop_imm(skin, 8, 8, 8, 8).to_image();
    let hat = image::imageops::crop_imm(skin, 40, 8, 8, 8).to_image();
    image::imageops::overlay(&mut face, &hat, 0, 0);
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [8, 8],
        face.as_raw(),
    ))
}

/// Saved accounts from earlier builds lack a texture ID. Ask Mojang's
/// public session endpoint for textures only, never an avatar relay.
fn previous_skin(id: uuid::Uuid) -> Option<String> {
    let url = format!(
        "https://sessionserver.mojang.com/session/minecraft/profile/{}",
        id.simple()
    );
    let data = get_bytes(reqwest::Url::parse(&url).ok()?)?;
    skin_for_player(id, &data)
}

fn skin_for_player(id: uuid::Uuid, data: &[u8]) -> Option<String> {
    use base64::Engine;
    let doc: serde_json::Value = serde_json::from_slice(data).ok()?;
    if uuid::Uuid::parse_str(doc["id"].as_str()?).ok()? != id {
        return None;
    }
    let profile = doc["properties"]
        .as_array()?
        .iter()
        .find(|v| v["name"] == "textures")?;
    let json = base64::engine::general_purpose::STANDARD
        .decode(profile["value"].as_str()?)
        .ok()?;
    let textures: serde_json::Value = serde_json::from_slice(&json).ok()?;
    if let Some(profile) = textures.get("profileId")
        && uuid::Uuid::parse_str(profile.as_str()?).ok()? != id
    {
        return None;
    }
    crate::auth::skin_id(textures["textures"]["SKIN"]["url"].as_str()?).map(str::to_owned)
}

#[test]
fn saved_skin_lookup_is_tied_to_the_signed_in_uuid() {
    use base64::Engine;
    use serde_json::json;
    let id = uuid::Uuid::new_v4();
    let other = uuid::Uuid::new_v4();
    let hash = "e6".repeat(32);
    let url = format!("http://textures.minecraft.net/texture/{hash}");
    let source = |who: uuid::Uuid, from: uuid::Uuid, link: &str| {
        let skin = json!({"profileId":from.simple().to_string(),"textures":{"SKIN":{"url":link}}});
        let encoded = base64::engine::general_purpose::STANDARD.encode(skin.to_string());
        let doc = json!({"id":who.simple().to_string(),"properties":[{"name":"textures","value":encoded}]});
        skin_for_player(id, doc.to_string().as_bytes())
    };
    assert_eq!(source(id, id, &url).as_deref(), Some(hash.as_str()));
    assert_eq!(source(other, id, &url), None);
    assert_eq!(source(id, other, &url), None);
    assert_eq!(source(id, id, "https://example.org/skin.png"), None);
    assert_eq!(skin_for_player(id, b"not json"), None);
}

#[cfg(test)]
pub(crate) fn sample_face(ctx: &egui::Context, id: uuid::Uuid) {
    // Generated test skin, including the headwear layer. A capture must
    // exercise the same crop, texture cache and nearest-neighbor sampler.
    let mut sample = image::RgbaImage::new(64, 64);
    let colors = [
        [42, 29, 45, 255],
        [98, 54, 42, 255],
        [209, 127, 79, 255],
        [251, 179, 113, 255],
        [250, 247, 231, 255],
        [35, 94, 103, 255],
        [134, 78, 59, 255],
        [94, 180, 164, 255],
    ];
    for (y, row) in [
        "01111110", "11111111", "11331331", "13333331", "24533542", "23322332", "12366321",
        "01233210",
    ]
    .iter()
    .enumerate()
    {
        for (x, value) in row.bytes().enumerate() {
            sample.put_pixel(
                8 + x as u32,
                8 + y as u32,
                image::Rgba(colors[(value - b'0') as usize]),
            );
        }
    }
    for x in 40..48 {
        sample.put_pixel(x, 9, image::Rgba(colors[7]));
    }
    let images = ctx.data_mut(|d| d.get_temp_mut_or_default::<Images>(key()).clone());
    images.0.lock().unwrap().entries.insert(
        format!("face/{}/", id.simple()),
        (
            Instant::now(),
            Image::Downloaded(skin_face(&sample).unwrap()),
        ),
    );
}

pub(super) fn player_face(ui: &Ui, bounds: Rect, id: uuid::Uuid, skin: Option<&str>) -> bool {
    if id.is_nil() || !ui.is_rect_visible(bounds) {
        return false;
    }
    let native = ui.input(|i| i.viewport().native_pixels_per_point.is_some());
    let key = format!("face/{}/{}", id.simple(), skin.unwrap_or_default());
    let skin = skin.map(str::to_owned);
    cached_thumbnail(ui, bounds, &key, TextureOptions::NEAREST, move || {
        if !native {
            return None;
        }
        let hash = skin.or_else(|| previous_skin(id))?;
        let url = format!("https://textures.minecraft.net/texture/{hash}");
        crate::auth::skin_id(&url)?;
        let png = get_bytes(reqwest::Url::parse(&url).ok()?)?;
        let mut image = image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(64);
        limits.max_image_height = Some(64);
        limits.max_alloc = Some(1 << 20);
        image.limits(limits);
        skin_face(&image.decode().ok()?.into_rgba8())
    })
}

pub fn thumbnail(ui: &Ui, bounds: Rect, source: &str) -> bool {
    // Headless rendering, unit tests and previews use local fixtures.
    if !ui.is_rect_visible(bounds) || ui.input(|i| i.viewport().native_pixels_per_point.is_none()) {
        return false;
    }
    let Some(url) = image_source(source) else {
        return false;
    };
    let options = if url.host_str() == Some("minotar.net") {
        TextureOptions::NEAREST
    } else {
        TextureOptions::LINEAR
    };
    cached_thumbnail(ui, bounds, source, options, move || fetch(url))
}

pub(crate) fn mod_icon(ui: &Ui, bounds: Rect, item: &crate::mods::Item) {
    if !ui.is_rect_visible(bounds) {
        return;
    }
    surface(ui, bounds, 7, DARK, Stroke::NONE);
    if let Some(source) = item.mod_icon()
        && !item.sha256.is_empty()
        && cached_thumbnail(
            ui,
            bounds.shrink(2.),
            &item.sha256,
            TextureOptions::LINEAR,
            move || decode(source.read()?),
        )
    {
        return;
    }
    if let Some(letter) = item.name.chars().find(|c| c.is_alphanumeric()) {
        mid(
            ui,
            bounds.center(),
            letter.to_uppercase().to_string(),
            bold(bounds.height() * 0.49),
            LIGHT,
        );
    } else {
        glyph(ui, bounds.center(), Icon::Box, bounds.height() * 0.6, MUTED);
    }
}

fn cached_thumbnail(
    ui: &Ui,
    bounds: Rect,
    source: &str,
    options: TextureOptions,
    load: impl FnOnce() -> Option<egui::ColorImage> + Send + 'static,
) -> bool {
    let ctx = ui.ctx().clone();
    let images = ctx.data_mut(|data| data.get_temp_mut_or_default::<Images>(key()).clone());
    let mut cache = images.0.lock().unwrap();
    let now = Instant::now();
    if let Some((last, image)) = cache.entries.get_mut(source) {
        if matches!(image, Image::Failed) && last.elapsed() > Duration::from_secs(300) {
            cache.entries.remove(source);
        } else {
            if let Image::Downloaded(data) = image {
                *image = Image::Ready(ctx.load_texture("thumbnail", std::mem::take(data), options));
            }
            if let Image::Ready(handle) = image {
                *last = now;
                ui.painter().image(
                    handle.id(),
                    bounds,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    WHITE,
                );
                return true;
            }
            return false;
        }
    }
    if cache.loading >= 4 {
        return false;
    }
    if cache.entries.len() >= 96 {
        let old = cache
            .entries
            .iter()
            .filter(|(_, (_, img))| !matches!(img, Image::Pending))
            .min_by_key(|(_, (t, _))| *t)
            .map(|(source, _)| source.to_string());
        if let Some(old) = old {
            cache.entries.remove(&old);
        }
    }
    cache.loading += 1;
    cache
        .entries
        .insert(source.to_string(), (now, Image::Pending));
    drop(cache);
    let key = source.to_string();
    let weak = Arc::downgrade(&images.0);
    std::thread::spawn(move || {
        let image = load().map(Image::Downloaded).unwrap_or(Image::Failed);
        if let Some(shared) = weak.upgrade() {
            let mut cache = shared.lock().unwrap();
            cache.entries.insert(key, (Instant::now(), image));
            cache.loading -= 1;
            drop(cache);
            ctx.request_repaint();
        }
    });
    false
}

#[test]
fn skin_face_uses_front_pixels_and_transparent_headwear_on_both_formats() {
    for height in [32, 64] {
        let mut skin = image::RgbaImage::new(64, height);
        for y in 8..16 {
            for x in 8..16 {
                skin.put_pixel(x, y, image::Rgba([20, 100, 35, 255]));
            }
        }
        skin.put_pixel(40, 8, image::Rgba([165, 40, 80, 255]));
        skin.put_pixel(47, 15, image::Rgba([40, 80, 175, 255]));
        let face = skin_face(&skin).unwrap();
        assert_eq!(face.size, [8, 8]);
        assert_eq!(face.pixels[0], egui::Color32::from_rgb(165, 40, 80));
        assert_eq!(face.pixels[1], egui::Color32::from_rgb(20, 100, 35));
        assert_eq!(face.pixels[63], egui::Color32::from_rgb(40, 80, 175));
    }
    assert!(skin_face(&image::RgbaImage::new(32, 32)).is_none());
}

#[test]
fn local_mod_icons_follow_metadata_and_disabled_files_without_extracting_them() -> anyhow::Result<()>
{
    use crate::{
        job::Job,
        mods::{Location, Store},
        profile::Kind,
        storage::Root,
    };
    use std::io::Write;
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let folder = root.dir("mods")?;
    let store = Store::new(&root, Kind::Server);
    let mut png = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(21, 21, image::Rgba([2, 3, 4, 255]))
        .write_to(&mut png, image::ImageFormat::Png)?;
    for (file, member, doc, icon) in [
        (
            "a.jar",
            "fabric.mod.json",
            r#"{"id":"a","icon":{"16":"small.png","64":"assets/good.png","512":"other.png"}}"#,
            "assets/good.png",
        ),
        (
            "b.jar.disabled",
            "quilt.mod.json",
            r#"{"quilt_loader":{"id":"b","metadata":{"icon":"b.png"}}}"#,
            "b.png",
        ),
        (
            "c.jar",
            "META-INF/mods.toml",
            "[[mods]]\nmodId='c'\nlogoFile='c.png'",
            "c.png",
        ),
        (
            "d.jar",
            "META-INF/neoforge.mods.toml",
            "[[mods]]\nmodId='d'\nlogoFile='d.png'",
            "d.png",
        ),
        (
            "e.jar",
            "mcmod.info",
            r#"[{"modid":"e","logoFile":"e.png"}]"#,
            "e.png",
        ),
        (
            "f.jar",
            "fabric.mod.json",
            r#"{"id":"f","icon":"../outside.png"}"#,
            "../outside.png",
        ),
        (
            "g.jar",
            "fabric.mod.json",
            r#"{"id":"g","icon":"big.png"}"#,
            "big.png",
        ),
    ] {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(folder.child(file)?)?);
        zip.start_file(member, zip::write::SimpleFileOptions::default())?;
        zip.write_all(doc.as_bytes())?;
        zip.start_file(icon, zip::write::SimpleFileOptions::default())?;
        zip.write_all(png.get_ref())?;
        if file == "g.jar" {
            zip.write_all(&vec![0; 2 << 20])?;
        }
        zip.finish()?;
    }
    let items = store.list(Location::Mods, &Job::default())?;
    assert_eq!(items.len(), 7);
    for item in items {
        let icon = item.mod_icon().and_then(|source| decode(source.read()?));
        if matches!(item.file.as_str(), "f.jar" | "g.jar") {
            assert!(icon.is_none());
        } else {
            assert_eq!(icon.map(|i| i.size), Some([21, 21]), "{}", item.file);
        }
    }
    assert_eq!(std::fs::read_dir(folder.path())?.count(), 7);
    Ok(())
}

#[test]
fn thumbnail_sources_are_limited_to_avatars_and_catalog_art() {
    for good in [
        "https://minotar.net/avatar/Explorer_1/24",
        "https://cdn.modrinth.com/data/pack/icon.png",
    ] {
        assert!(image_source(good).is_some());
    }
    for invalid in [
        "http://minotar.net/avatar/Explorer_1/24",
        "https://minotar.net/avatar/x%20x/24",
        "https://minotar.net/avatar/../../secret",
        "https://cdn.modrinth.com.evil.invalid/data/icon.png",
        "file:///avatar/guest/24",
    ] {
        assert!(image_source(invalid).is_none());
    }
    assert!(decode(vec![1, 2, 3]).is_none());
}
