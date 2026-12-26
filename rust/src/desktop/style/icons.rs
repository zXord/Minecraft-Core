//! White Lucide silhouettes, laid out by enum index in the bundled atlas.
//! Tint and size are applied by egui, with no per-frame SVG or font lookup.
use super::*;
use egui::{Pos2, Rect, pos2};

const ATLAS: &[u8] = include_bytes!("../../../assets/lucide.png");
const BRAND: &str = "launcher-brand";

#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum Icon {
    Box = 0,
    Gamepad2 = 1,
    Server = 2,
    UsersRound = 3,
    Database = 4,
    Settings = 5,
    SlidersHorizontal = 6,
    Play = 7,
    CircleCheck = 8,
    ChevronDown = 9,
    ChevronUp = 10,
    ChevronRight = 11,
    ChevronLeft = 12,
    ArrowLeft = 13,
    X = 14,
    Minus = 15,
    Square = 16,
    Copy = 17,
    Plus = 18,
    UserRound = 20,
    Blocks = 21,
    FolderOpen = 22,
    FileArchive = 23,
    File = 24,
    Github = 25,
    Download = 26,
    Upload = 27,
    LockKeyhole = 28,
    Search = 29,
    Check = 30,
    TriangleAlert = 31,
    RefreshCw = 32,
    RotateCcw = 33,
    Link = 34,
    Trash2 = 35,
    Pencil = 36,
    Wrench = 37,
    CircleStop = 39,
    Power = 40,
    Terminal = 41,
    KeyRound = 44,
    ShieldCheck = 45,
    Network = 46,
    Compass = 47,
    History = 50,
    Undo2 = 51,
    Globe = 52,
    Palette = 53,
    Coffee = 55,
    Rocket = 56,
    Save = 57,
    Bell = 59,
    BellOff = 60,
    MemoryStick = 61,
    HardDrive = 64,
    CircleHelp = 66,
    Sparkles = 67,
    Bug = 68,
    Lightbulb = 69,
    Smartphone = 70,
    TrendingUp = 71,
    TrendingDown = 72,
    Bot = 73,
    Repeat = 74,
    Recycle = 75,
    Zap = 76,
    ArrowUp = 77,
    ArrowRight = 79,
    Keyboard = 80,
    ChartNoAxesCombined = 81,
    Tags = 82,
    CircleAlert = 83,
    CircleX = 84,
    Info = 86,
    Clipboard = 87,
    Folder = 92,
    Camera = 97,
}

pub(crate) fn release(ctx: &Context) {
    scene::release(ctx);
    ctx.data_mut(|d| {
        d.remove::<egui::TextureHandle>(egui::Id::new("lucide"));
        d.remove::<egui::TextureHandle>(egui::Id::new(BRAND));
    });
}

fn texture(ui: &Ui, name: &'static str, png: &[u8]) -> egui::TextureHandle {
    let key = egui::Id::new(name);
    ui.ctx()
        .data(|d| d.get_temp::<egui::TextureHandle>(key))
        .unwrap_or_else(|| {
            let img = image::load_from_memory(png)
                .expect("bundled artwork")
                .to_rgba8();
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            );
            let t = ui
                .ctx()
                .load_texture(name, image, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|d| d.insert_temp(key, t.clone()));
            t
        })
}

pub(in crate::desktop) fn brand(ui: &Ui, center: Pos2, size: f32) {
    let tex = texture(
        ui,
        BRAND,
        include_bytes!("../../../../build-resources/icons/compact.png"),
    );
    ui.painter().image(
        tex.id(),
        Rect::from_center_size(center, vec2(size, size)),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}

pub fn glyph(ui: &Ui, center: Pos2, icon: Icon, size: f32, tint: Color32) {
    let r = Rect::from_center_size(center, vec2(size, size));
    if !ui.is_rect_visible(r) {
        return;
    }
    if matches!(icon, Icon::Camera) {
        // Draw the camera at the same scale and stroke weight as the atlas.
        let step = size / 24.;
        let p = |x, y| r.min + vec2(x, y) * step;
        let pen = Stroke::new(1.9 * step, tint);
        let points = [
            (2., 9.),
            (2.6, 7.6),
            (4., 7.),
            (7., 7.),
            (9., 4.),
            (15., 4.),
            (17., 7.),
            (20., 7.),
            (21.4, 7.6),
            (22., 9.),
            (22., 18.),
            (21.4, 19.4),
            (20., 20.),
            (4., 20.),
            (2.6, 19.4),
            (2., 18.),
        ];
        ui.painter().add(egui::Shape::closed_line(
            points.into_iter().map(|(x, y)| p(x, y)).collect(),
            pen,
        ));
        ui.painter().circle_stroke(p(12., 13.), step * 3.5, pen);
        return;
    }
    let tex = texture(ui, "lucide", ATLAS);
    let n = icon as u8;
    let start = pos2(f32::from(n % 10) * 76. + 2., f32::from(n / 10) * 76. + 2.);
    let source = Rect::from_min_size(start, vec2(72., 72.));
    let uv = Rect::from_min_max(
        (source.min.to_vec2() / tex.size_vec2()).to_pos2(),
        (source.max.to_vec2() / tex.size_vec2()).to_pos2(),
    );
    ui.painter().image(tex.id(), r, uv, tint);
}

// Older table definitions store an icon key alongside each action. They all
// use the same atlas as the launcher, including high DPI and tray restores.
pub fn emoji(ui: &Ui, center: Pos2, symbol: &'static str, size: f32) {
    let (mark, ink) = symbol_mark(symbol);
    glyph(ui, center, mark, size * 1.12, ink);
}

pub(in crate::desktop) fn symbol_mark(symbol: &str) -> (Icon, Color32) {
    use Icon::*;
    match symbol.trim_end_matches('\u{fe0f}') {
        "⚙" => (Settings, INK),
        "📦" => (Box, INK),
        "📊" => (ChartNoAxesCombined, INK),
        "🎮" => (Gamepad2, INK),
        "🖥" => (Server, INK),
        "🧩" => (Blocks, INK),
        "💾" => (Save, INK),
        "📁" => (FolderOpen, INK),
        "👤" => (UserRound, INK),
        "👥" => (UsersRound, INK),
        "🔍" => (Search, INK),
        "🔄" | "↻" => (RefreshCw, INK),
        "⚠" => (TriangleAlert, WARN),
        "✅" | "✓" => (CircleCheck, GOOD),
        "❌" => (CircleX, ERROR),
        "📥" | "⬇" => (Download, INK),
        "📤" | "⬆" => (Upload, INK),
        "🗑" => (Trash2, INK),
        "✏" => (Pencil, INK),
        "📋" => (Clipboard, INK),
        "🔧" => (Wrench, INK),
        "🎨" => (Palette, INK),
        "✕" | "✖" | "×" => (X, INK),
        "🔔" => (Bell, INK),
        "🔕" => (BellOff, DULL),
        "🔒" => (LockKeyhole, INK),
        "🔐" => (ShieldCheck, INK),
        "🔑" => (KeyRound, INK),
        "▶" | "►" => (Play, INK),
        "⏹" => (CircleStop, INK),
        "🚀" => (Rocket, INK),
        "🌐" | "🌍" => (Globe, INK),
        "🔗" => (Link, INK),
        "🧠" => (MemoryStick, INK),
        "📱" => (Smartphone, INK),
        "🐛" => (Bug, INK),
        "🤖" => (Bot, INK),
        "🗄" => (HardDrive, INK),
        "📈" => (TrendingUp, INK),
        "📉" => (TrendingDown, INK),
        "💡" => (Lightbulb, WARN),
        "✨" | "🎉" => (Sparkles, GOOD),
        "🏷" => (Tags, INK),
        "☕" => (Coffee, INK),
        "↩" => (Undo2, INK),
        "🔁" => (Repeat, INK),
        "❓" => (CircleHelp, INK),
        "♻" => (Recycle, GOOD),
        "⚡" => (Zap, WARN),
        "➡" => (ArrowRight, INK),
        "⌨" => (Keyboard, INK),
        _ => (Info, INK),
    }
}

#[test]
fn icons_have_transparent_gutters_and_visible_ink() {
    let img = image::load_from_memory(ATLAS).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (760, 760));
    for n in 0..97u32 {
        let (x, y) = (n % 10 * 76, n / 10 * 76);
        assert_eq!(img[(x, y)].0[3], 0);
        assert!((2..74).any(|a| (2..74).any(|b| img[(x + a, y + b)].0[3] > 160)));
    }
}
