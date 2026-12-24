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

fn fetch(url: reqwest::Url) -> Option<egui::ColorImage> {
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
    decode(bytes)
}

pub fn thumbnail(ui: &Ui, bounds: Rect, source: &str) -> bool {
    // Headless rendering, unit tests and previews use local fixtures.
    if !ui.is_rect_visible(bounds) || ui.input(|i| i.viewport().native_pixels_per_point.is_none()) {
        return false;
    }
    let Some(url) = image_source(source) else {
        return false;
    };
    let ctx = ui.ctx().clone();
    let images = ctx.data_mut(|data| data.get_temp_mut_or_default::<Images>(key()).clone());
    let mut cache = images.0.lock().unwrap();
    let now = Instant::now();
    if let Some((last, image)) = cache.entries.get_mut(source) {
        if matches!(image, Image::Failed) && last.elapsed() > Duration::from_secs(300) {
            cache.entries.remove(source);
        } else {
            if let Image::Downloaded(data) = image {
                let options = if url.host_str() == Some("minotar.net") {
                    TextureOptions::NEAREST
                } else {
                    TextureOptions::LINEAR
                };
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
        let image = fetch(url).map(Image::Downloaded).unwrap_or(Image::Failed);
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
