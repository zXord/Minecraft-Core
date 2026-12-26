//! Shared Alpenglow palette, typography and controls.
pub(super) mod backdrop;
pub(crate) mod icons;
pub use icons::{Icon, emoji, glyph};
mod layout;
pub(crate) mod media;
pub(super) mod scene;
use egui::{
    self, Align, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin,
    Response, RichText, Stroke, TextStyle, Ui, vec2,
};
pub use layout::*;
pub(crate) use media::mod_icon;
pub use media::thumbnail;

pub const BACK: Color32 = rgb(0x091728);
pub const PANEL: Color32 = rgb(0x132c46);
pub const DARK: Color32 = rgb(0x0b1c30);
pub const BUTTON: Color32 = rgb(0x223e5b);
pub const BORDER: Color32 = rgb(0x416383);
pub const CORAL: Color32 = rgb(0xff805a);
pub const NIGHT: Color32 = rgb(0x081524);
pub const BLUE: Color32 = rgb(0x3984af);
pub const PRIMARY: Color32 = rgb(0x265980);
pub const LIGHT: Color32 = rgb(0xa7dcff);
pub const TEXT: Color32 = rgb(0xf7faff);
pub const DIM: Color32 = rgb(0xd3e5f8);
pub const MUTED: Color32 = rgb(0xb0c7df);
pub const GOOD: Color32 = rgb(0x6cf2cc);
pub const STOP: Color32 = rgb(0xb73d48);
pub const ERROR: Color32 = rgb(0xffb3ab);
pub const WARN: Color32 = rgb(0xffd097);

pub fn configure(ctx: &Context) {
    let mut font = FontDefinitions::default();
    #[cfg(windows)]
    if let Some(windows) = std::env::var_os("WINDIR") {
        let dir = std::path::PathBuf::from(windows).join("Fonts");
        for (file, key) in [
            ("segoeui.ttf", "Segoe UI"),
            ("seguisb.ttf", "Segoe Semibold"),
            ("segoeuib.ttf", "Segoe Bold"),
            ("seguisym.ttf", "Segoe Symbols"),
            ("segoeuii.ttf", "Segoe Italic"),
            ("consola.ttf", "Consolas"),
            ("consolai.ttf", "Consolas Italic"),
        ] {
            if let Ok(bytes) = std::fs::read(dir.join(file)) {
                font.font_data.insert(
                    key.to_owned(),
                    std::sync::Arc::new(FontData::from_owned(bytes)),
                );
                if key == "Consolas" {
                    font.families
                        .get_mut(&FontFamily::Monospace)
                        .unwrap()
                        .insert(0, key.to_owned());
                } else if key == "Segoe UI" {
                    font.families
                        .get_mut(&FontFamily::Proportional)
                        .unwrap()
                        .insert(0, key.to_owned());
                } else if key == "Segoe Symbols" {
                    font.families
                        .get_mut(&FontFamily::Proportional)
                        .unwrap()
                        .push(key.to_owned());
                }
            }
        }
    }
    for (name, key) in [
        ("heading", "Segoe Bold"),
        ("display", "Segoe Bold"),
        ("medium", "Segoe Semibold"),
        ("symbol", "Segoe Symbols"),
        ("italic", "Segoe Italic"),
        ("terminal-italic", "Consolas Italic"),
    ] {
        let mut set = font.families[&FontFamily::Proportional].clone();
        if font.font_data.contains_key(key) {
            set.insert(0, key.into());
        }
        font.families.insert(FontFamily::Name(name.into()), set);
    }
    ctx.set_fonts(font);
    let mut visuals = egui::Visuals::dark();
    visuals.text_alpha_from_coverage = egui::epaint::AlphaFromCoverage::Gamma(0.83);
    visuals.panel_fill = BACK;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = DARK;
    visuals.faint_bg_color = Color32::from_white_alpha(8);
    visuals.selection.bg_fill = PRIMARY;
    visuals.window_corner_radius = egui::CornerRadius::same(16);
    visuals.window_shadow = egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(62),
    };
    visuals.selection.stroke = Stroke::new(1_f32, TEXT);
    visuals.hyperlink_color = LIGHT;
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = ERROR;
    visuals.window_stroke = Stroke::new(1_f32, BORDER);
    visuals.override_text_color = Some(Color32::WHITE);
    visuals.widgets.inactive.bg_fill = BUTTON;
    visuals.widgets.inactive.weak_bg_fill = BUTTON;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, BORDER);
    visuals.widgets.hovered.weak_bg_fill = BORDER;
    visuals.widgets.hovered.bg_fill = BORDER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, LIGHT);
    visuals.widgets.active.bg_fill = PRIMARY;
    visuals.widgets.active.weak_bg_fill = PRIMARY;
    for w in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = egui::CornerRadius::same(6);
    }
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = vec2(9., 10.);
        style.spacing.button_padding = vec2(13., 7.);
        style.spacing.interact_size = vec2(34., 32.);
        style.spacing.text_edit_width = 230.;
        style.spacing.combo_width = 150.;
        style.spacing.window_margin = Margin::same(18);
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(15.));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(15.));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(13.));
        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(21., FontFamily::Name("heading".into())),
        );
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(13.));
    });
}

/// Keep the provider and rate ahead of filenames that may be elided.
pub(super) fn transfer_origin(job: &crate::job::Job) -> String {
    let source = job.active_sources();
    let traffic = job.traffic();
    if traffic.reusing() {
        return "This PC".into();
    }
    let speed = traffic.bytes_per_second;
    if source.is_empty() {
        String::new()
    } else if speed > 0 {
        format!("{source}  ·  {}/s", human_bytes(speed))
    } else {
        format!("Receiving from {source}")
    }
}

/// A batch counts all its files, including those still waiting for a worker.
/// A single transfer can use the actual size of its response.
pub(super) fn transfer_amount(flow: crate::job::Traffic) -> String {
    if let Some((done, total)) = flow.files {
        format!("{} / {} files", number(done), number(total))
    } else if let Some((now, total)) = flow.bytes() {
        format!("{} / {}", human_bytes(now), human_bytes(total))
    } else if flow.active > 0 {
        human_bytes(flow.current)
    } else {
        String::new()
    }
}

pub(super) fn transfer_summary(job: &crate::job::Job) -> String {
    let origin = transfer_origin(job);
    let amount = transfer_amount(job.traffic());
    match (origin.is_empty(), amount.is_empty()) {
        (true, _) => amount,
        (_, true) => origin,
        _ => format!("{origin}  ·  {amount}"),
    }
}

/// Keep backup progress out of provider/download meters. A scan has no total
/// until the last directory has been read.
pub(super) fn backup_summary(p: &crate::job::Progress) -> Option<(&'static str, String)> {
    use crate::job::BackupStep;
    let amount = || {
        let (scale, unit) = match p.total {
            0..1024 => return format!("{} of {} bytes", number(p.completed), number(p.total)),
            1024..1_048_576 => (1024., "KiB"),
            1_048_576..1_073_741_824 => (1048576., "MiB"),
            _ => (1073741824., "GiB"),
        };
        format!(
            "{:.1} of {:.1} {unit}",
            p.completed as f64 / scale,
            p.total as f64 / scale
        )
    };
    Some(match p.backup? {
        BackupStep::Scan => (
            "Creating restore point",
            format!("Scanning files  ·  {} found", number(p.completed)),
        ),
        BackupStep::Write { files, count } => {
            let rows = format!("{} of {} files", number(files as u64), number(count as u64));
            (
                "Creating restore point",
                if p.total == 0 {
                    rows
                } else {
                    format!("{}  ·  {rows}", amount())
                },
            )
        }
        BackupStep::Seal => ("Creating restore point", "Finishing archive…".into()),
        BackupStep::Contents => ("Checking backup files", amount()),
        BackupStep::Extract => ("Extracting backup", amount()),
        BackupStep::Export => ("Copying backup", amount()),
        BackupStep::Verify => ("Checking backup", amount()),
        BackupStep::Ready => ("Backup complete", "All files saved".into()),
    })
}

pub fn human_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    for suffix in ["B", "KB", "MB", "GB", "TB"] {
        if value < 1024. {
            return if suffix == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {suffix}")
            };
        }
        value /= 1024.;
    }
    format!("{value:.1} PB")
}
